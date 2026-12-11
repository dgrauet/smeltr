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

mod memory;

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

/// The state of one recording, as the flow view draws it.
#[derive(Debug, Clone)]
pub struct FlowModel {
    machine: Option<MachineInfo>,
    now_ns: u64,
    memory: memory::MemoryState,
}

impl FlowModel {
    /// `machine` is the recording machine, when known: it sets the scale of
    /// the memory map.
    pub fn new(machine: Option<MachineInfo>) -> Self {
        Self {
            machine,
            now_ns: 0,
            memory: memory::MemoryState::default(),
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
        match &ev.payload {
            Payload::MetalBufferAlloc {
                buffer_id,
                size_bytes,
                ..
            } => self.memory.alloc(*buffer_id, *size_bytes, ts),
            Payload::MetalBufferFree { buffer_id } => self.memory.free(*buffer_id),
            Payload::MetalDeviceMemSample {
                recommended_max_bytes,
                ..
            } => self.memory.set_budget(*recommended_max_bytes),
            Payload::MlxMemoryPoll { cache_bytes, .. } => self.memory.set_cache(*cache_bytes),
            Payload::ProcFootprint {
                pid,
                phys_footprint_bytes,
                ..
            } => self.memory.footprint(*pid, *phys_footprint_bytes, ts),
            _ => {}
        }
    }

    /// The latest instant the model has seen (monotonic clock).
    pub fn now_ns(&self) -> u64 {
        self.now_ns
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
