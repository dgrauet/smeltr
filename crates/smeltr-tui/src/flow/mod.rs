//! The flow model: what the flow view shows, derived from events alone.
//!
//! Pure and incremental. It imports nothing from the terminal layer, so a
//! second front end can be built on it, and it keeps one invariant the
//! replay scrubber relies on: rebuilding from a list of events gives the
//! same model as ingesting them one by one.
//!
//! It answers "what occupies memory, what is running, what was opened",
//! never "which scope spent this GPU time" — attribution needs the eval and
//! scope windows of `smeltr_analyzer::windows` and their grace tail.

mod activity;
mod follow;
mod host;
mod memory;
mod series;

pub use activity::{GpuNow, OpenedFile, ScopeSegment, StepCard};
pub use follow::{FlowSet, FollowMode};
pub use host::{Cores, CpuNow, DiskNow, TRACKED_PIDS_CAP};
pub use series::{Merge, Series};

pub use memory::{MemoryMap, Role, Scale, Tile};

use smeltr_core::event::{Event, Payload};
use smeltr_core::session::MachineInfo;

/// A Metal buffer at least this large gets its own tile; smaller ones are
/// drawn as one aggregate. On real sessions half of all buffers are under
/// 384 KiB while 97 % of the bytes sit in buffers of 16 MiB or more.
pub const TILE_MIN_BYTES: u64 = 16 * 1024 * 1024;
/// A buffer alive at least this long is drawn as long-lived (in practice
/// weights and persistent state). An estimate, shown with a `~`.
pub const LONG_LIVED_NS: u64 = 10_000_000_000;
/// A process whose last footprint sample is older than this, relative to
/// the newest sample, has left the traced tree (3 × the 2 s probe period).
pub const FOOTPRINT_STALE_NS: u64 = 6_000_000_000;
/// Initial resolution of a lane.
pub const SERIES_BUCKET_NS: u64 = 250_000_000;
/// A lane never holds more buckets than this; past it, its resolution
/// halves. About 68 minutes at the initial resolution.
pub const SERIES_MAX_BUCKETS: usize = 16_384;
/// Closed top-level scopes kept for the scope lane (the most recent ones).
pub const SCOPE_SEGMENTS_CAP: usize = 4_096;
/// Model files kept for the files box (the most recent ones).
pub const OPENED_FILES_CAP: usize = 64;
/// Recordings a `FlowSet` keeps at once.
pub const MAX_MODELS: usize = 4;

/// The lanes of the flow view over a time range, one value per column.
#[derive(Debug, Clone, PartialEq)]
pub struct Lanes {
    /// Device-allocated bytes: the peak of each column.
    pub memory_bytes: Vec<u64>,
    /// Share of each column's time with a command buffer running, 0..=1000.
    pub gpu_busy_permille: Vec<u16>,
    /// Top-level scopes intersecting the range, by start time.
    pub scopes: Vec<ScopeSegment>,
    pub marks: Vec<(u64, String)>,
    /// Bytes the traced tree physically read during each column. `None`
    /// when the session carries no disk counter: not recorded, not zero.
    pub disk_read_bytes: Option<Vec<u64>>,
    /// Mean load of the machine's cores over each column, 0..=1000. `None`
    /// when the session carries no core sample.
    pub cpu_busy_permille: Option<Vec<u16>>,
}

/// The state of one recording, as the flow view draws it.
#[derive(Debug, Clone)]
pub struct FlowModel {
    machine: Option<MachineInfo>,
    now_ns: u64,
    first_ns: Option<u64>,
    memory: memory::MemoryState,
    device_bytes: Series,
    gpu: activity::GpuActivity,
    scopes: activity::Scopes,
    files: activity::Files,
    host: host::HostActivity,
    traced: bool,
}

impl FlowModel {
    /// `machine` is the recording machine, when known: it sets the scale of
    /// the memory map.
    pub fn new(machine: Option<MachineInfo>) -> Self {
        Self {
            machine,
            now_ns: 0,
            first_ns: None,
            memory: memory::MemoryState::default(),
            device_bytes: Series::new(Merge::Max),
            gpu: activity::GpuActivity::default(),
            scopes: activity::Scopes::default(),
            files: activity::Files::default(),
            host: host::HostActivity::default(),
            traced: false,
        }
    }

    /// Folds `events` in order. Used by replay on a backward seek.
    pub fn rebuild(machine: Option<MachineInfo>, events: &[Event]) -> Self {
        let mut model = Self::new(machine);
        for ev in events {
            model.ingest(ev);
        }
        model
    }

    pub fn ingest(&mut self, ev: &Event) {
        // The clock only moves forward: a late event must not make a
        // long-lived buffer look young again.
        self.now_ns = self.now_ns.max(ev.ts_mono_ns);
        let ts = ev.ts_mono_ns;
        self.traced |= ev.pid.is_some()
            || matches!(
                ev.source,
                smeltr_core::event::Source::MetalHook | smeltr_core::event::Source::PythonSidecar
            );
        self.first_ns = Some(self.first_ns.map_or(ts, |first| first.min(ts)));
        match &ev.payload {
            Payload::MetalBufferAlloc {
                buffer_id,
                size_bytes,
                ..
            } => self.memory.alloc(*buffer_id, *size_bytes, ts),
            Payload::MetalBufferFree { buffer_id } => self.memory.free(*buffer_id),
            Payload::MetalDeviceMemSample {
                allocated_bytes,
                recommended_max_bytes,
                ..
            } => {
                self.memory.set_budget(*recommended_max_bytes);
                self.memory.device_sample(*allocated_bytes);
                self.device_bytes.record(ts, *allocated_bytes);
            }
            Payload::MetalCbCommitted { cb_id, .. } => self.gpu.committed(*cb_id, ts),
            Payload::MetalCbScheduled { cb_id, .. } => self.gpu.scheduled(*cb_id, ts),
            Payload::MetalCbCompleted { cb_id, .. } => self.gpu.completed(*cb_id, ts),
            Payload::ModuleEntered {
                module_call_id,
                parent_call_id,
                qualname,
                ..
            } => self
                .scopes
                .entered(*module_call_id, *parent_call_id, qualname, ts),
            Payload::ModuleReturned { module_call_id } => self.scopes.returned(*module_call_id, ts),
            Payload::Mark { label, .. } => self.scopes.mark(ts, label),
            // An unload means the file handle was closed, not that memory
            // was released: the file stays listed. It only brings its name.
            Payload::ModelUnload {
                path,
                requested_path: Some(requested),
                ..
            } => self.files.requested_as(path, requested),
            Payload::ModelLoad {
                path, size_bytes, ..
            } => self.files.opened(path, *size_bytes, ts),
            Payload::MlxMemoryPoll { cache_bytes, .. } => self.memory.set_cache(*cache_bytes),
            Payload::ProcFootprint {
                pid,
                phys_footprint_bytes,
                disk_read_bytes,
                cpu_time_ns,
                ..
            } => {
                self.memory.footprint(*pid, *phys_footprint_bytes, ts);
                self.host
                    .footprint(*pid, ts, *disk_read_bytes, *cpu_time_ns);
            }
            Payload::CpuCoreSample {
                busy_permille,
                efficiency_cores,
            } => self.host.core_sample(ts, busy_permille, *efficiency_cores),
            _ => {}
        }
    }

    /// The latest instant the model has seen (monotonic clock).
    pub fn now_ns(&self) -> u64 {
        self.now_ns
    }

    /// The first and the latest instant seen; `None` before any event.
    pub fn span_ns(&self) -> Option<(u64, u64)> {
        self.first_ns.map(|first| (first, self.now_ns))
    }

    /// The lanes over `[from_ns, to_ns)`, resampled to `columns` values.
    pub fn lanes(&self, from_ns: u64, to_ns: u64, columns: usize) -> Lanes {
        Lanes {
            memory_bytes: self.device_bytes.resample(from_ns, to_ns, columns),
            gpu_busy_permille: self.gpu.permille(from_ns, to_ns, self.now_ns, columns),
            scopes: self.scopes.segments(from_ns, to_ns),
            marks: self.scopes.marks(from_ns, to_ns),
            disk_read_bytes: self.host.disk_lane(from_ns, to_ns, columns),
            cpu_busy_permille: self.host.cpu_lane(from_ns, to_ns, columns),
        }
    }

    pub fn gpu(&self) -> GpuNow {
        self.gpu.now(self.now_ns)
    }

    pub fn step(&self) -> StepCard {
        self.scopes.step()
    }

    /// Disk reads of the traced tree.
    pub fn disk(&self) -> DiskNow {
        self.host.disk(self.now_ns)
    }

    /// Load of the machine's cores and CPU use of the traced tree.
    pub fn cpu(&self) -> CpuNow {
        self.host.cpu(self.now_ns)
    }

    /// Whether anything came from a traced process. The daemon's ambient
    /// session and post-mortems hold machine samples only.
    pub fn traced(&self) -> bool {
        self.traced
    }

    /// True while no disk, CPU or core sample has been seen but the first
    /// one may simply not have arrived yet: the probes tick every 2 s. Past
    /// that the session is one recorded before they existed.
    pub fn host_pending(&self) -> bool {
        let age = self
            .now_ns
            .saturating_sub(self.first_ns.unwrap_or(self.now_ns));
        !self.host.seen() && age <= FOOTPRINT_STALE_NS
    }

    /// Processes whose counters the model currently remembers.
    pub fn tracked_processes(&self) -> usize {
        self.host.tracked_processes()
    }

    /// Model files opened, most recent first.
    pub fn files(&self) -> &[OpenedFile] {
        self.files.list()
    }

    pub fn memory(&self) -> MemoryMap {
        self.memory.map(self.now_ns, self.machine.as_ref())
    }

    /// Memory in use on the whole machine, when a system sample exists.
    /// Fed from outside: system samples belong to no recording.
    pub fn set_system_in_use(&mut self, bytes: Option<u64>) {
        self.memory.set_system_in_use(bytes);
    }
}
