//! Which recording the flow view follows.
//!
//! The live TUI receives every session on the bus — the daemon's ambient
//! session and any number of recordings — while the flow view is about one
//! traced process. The set keeps one model per recording and follows the
//! most recently started one.

use super::{Cores, FlowModel, MAX_MODELS};
use smeltr_core::event::{Event, Payload, Source};
use smeltr_core::session::MachineInfo;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowMode {
    /// The daemon's bus: several sessions, recordings come and go.
    Live,
    /// One session read from disk: every event belongs to it.
    Replay,
}

#[derive(Debug, Clone)]
struct Recording {
    id: Uuid,
    model: FlowModel,
    ended: bool,
}

#[derive(Debug, Clone)]
pub struct FlowSet {
    mode: FollowMode,
    machine: Option<MachineInfo>,
    /// In the order they were detected.
    recordings: Vec<Recording>,
    followed: Option<Uuid>,
    system_in_use: Option<u64>,
    host_cores: Option<Cores>,
}

impl FlowSet {
    pub fn new(mode: FollowMode, machine: Option<MachineInfo>) -> Self {
        Self {
            mode,
            machine,
            recordings: Vec::new(),
            followed: None,
            system_in_use: None,
            host_cores: None,
        }
    }

    /// Folds `events` in order. Used by replay on a backward seek.
    pub fn rebuild(mode: FollowMode, machine: Option<MachineInfo>, events: &[Event]) -> Self {
        let mut set = Self::new(mode, machine);
        for ev in events {
            set.ingest(ev);
        }
        set
    }

    pub fn ingest(&mut self, ev: &Event) {
        // System memory belongs to no recording: every model gets it.
        if let Payload::VmSample {
            wired_bytes,
            active_bytes,
            compressed_bytes,
            ..
        } = &ev.payload
        {
            let in_use = wired_bytes
                .saturating_add(*active_bytes)
                .saturating_add(*compressed_bytes);
            self.system_in_use = Some(in_use);
            // An ended recording keeps its final state: its process is
            // gone, and what the machine does next is not about it.
            for r in self.recordings.iter_mut().filter(|r| !r.ended) {
                r.model.set_system_in_use(Some(in_use));
            }
        }
        // The global probe's core samples carry no pid: they describe the
        // machine, whatever is being recorded.
        if let (
            Payload::CpuCoreSample {
                busy_permille,
                efficiency_cores,
            },
            None,
        ) = (&ev.payload, ev.pid)
        {
            self.host_cores = Some(Cores {
                busy_permille: busy_permille.clone(),
                efficiency_cores: *efficiency_cores,
            });
        }
        let Some(i) = self.recording_for(ev) else {
            return;
        };
        let recording = &mut self.recordings[i];
        recording.model.ingest(ev);
        if matches!(ev.payload, Payload::SessionEnded { .. }) {
            recording.ended = true;
        }
    }

    /// The index of the recording `ev` belongs to, detecting a new one if
    /// this event reveals it. `None`: the event belongs to no recording.
    fn recording_for(&mut self, ev: &Event) -> Option<usize> {
        if self.mode == FollowMode::Replay {
            // One session on disk; whatever it is, it is the one shown.
            if self.recordings.is_empty() {
                self.start(ev.session_id);
            }
            return Some(0);
        }
        if let Some(i) = self.recordings.iter().position(|r| r.id == ev.session_id) {
            return Some(i);
        }
        // A recording announces itself with a SessionStarted carrying the
        // traced pid; the ambient session's carries none. A TUI attached
        // mid-run never saw that event, so anything coming from the traced
        // process itself reveals the recording too.
        let announces = matches!(ev.payload, Payload::SessionStarted { .. }) && ev.pid.is_some();
        let from_traced_process = matches!(ev.source, Source::MetalHook | Source::PythonSidecar);
        if !(announces || from_traced_process) {
            return None;
        }
        Some(self.start(ev.session_id))
    }

    /// Adds a recording and follows it. Returns its index.
    fn start(&mut self, id: Uuid) -> usize {
        if self.recordings.len() >= MAX_MODELS {
            self.evict_one();
        }
        let mut model = FlowModel::new(self.machine.clone());
        model.set_system_in_use(self.system_in_use);
        self.recordings.push(Recording {
            id,
            model,
            ended: false,
        });
        self.followed = Some(id);
        self.recordings.len() - 1
    }

    /// Makes room: the oldest ended recording goes first, a running one
    /// only when nothing has ended. The followed one always stays.
    fn evict_one(&mut self) {
        let followed = self.followed;
        let candidate = |want_ended: bool| {
            self.recordings
                .iter()
                .position(|r| Some(r.id) != followed && r.ended == want_ended)
        };
        if let Some(i) = candidate(true).or_else(|| candidate(false)) {
            self.recordings.remove(i);
        }
    }

    pub fn followed(&self) -> Option<&FlowModel> {
        self.followed_index().map(|i| &self.recordings[i].model)
    }

    pub fn followed_id(&self) -> Option<Uuid> {
        self.followed
    }

    /// Position of the followed recording among those kept.
    pub fn followed_index(&self) -> Option<usize> {
        let id = self.followed?;
        self.recordings.iter().position(|r| r.id == id)
    }

    /// Whether the followed recording has ended; the view then shows its
    /// final state.
    pub fn followed_ended(&self) -> bool {
        self.followed_index()
            .is_some_and(|i| self.recordings[i].ended)
    }

    /// How many recordings are kept.
    pub fn recordings(&self) -> usize {
        self.recordings.len()
    }

    /// Follows the next kept recording, wrapping around.
    pub fn cycle(&mut self) {
        if self.recordings.is_empty() {
            return;
        }
        let next = self
            .followed_index()
            .map_or(0, |i| (i + 1) % self.recordings.len());
        self.followed = Some(self.recordings[next].id);
    }

    /// The machine the recordings run on, when it is known.
    pub fn machine(&self) -> Option<&MachineInfo> {
        self.machine.as_ref()
    }

    /// Memory in use on the whole machine, when a system sample was seen.
    /// Load of the machine's cores, from the latest sample that belongs to
    /// no recording. For the screen shown while nothing is recorded.
    pub fn host_cores(&self) -> Option<&Cores> {
        self.host_cores.as_ref()
    }

    pub fn system_in_use(&self) -> Option<u64> {
        self.system_in_use
    }
}
