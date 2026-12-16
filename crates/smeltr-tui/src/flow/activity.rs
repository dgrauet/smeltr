//! What is running: GPU occupancy from command buffers, the scopes the
//! program is in, the model files it opened.

use super::series::{Merge, Series};
use super::{OPENED_FILES_CAP, SCOPE_SEGMENTS_CAP};
use std::collections::{HashMap, VecDeque};

/// Window of the "busy now" figure.
const GPU_NOW_WINDOW_NS: u64 = 5_000_000_000;
/// Command buffers tracked at once. Far above any real queue depth; only a
/// stream that loses completions gets there.
const OPEN_CBS_CAP: usize = 4_096;
/// A command buffer still open after this long lost its completion (ring
/// drop, daemon reconnect): Metal's own watchdog kills GPU work far sooner.
const CB_STALE_NS: u64 = 60_000_000_000;
/// How often open command buffers are checked for staleness.
const CB_SWEEP_NS: u64 = 5_000_000_000;
/// Top-level scopes open at once.
const OPEN_SCOPES_CAP: usize = 256;
const MARKS_CAP: usize = 1_024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuNow {
    /// Command buffers committed and not yet completed.
    pub in_flight: u32,
    /// Share of the last 5 s with at least one command buffer running.
    pub busy_permille_5s: u16,
}

/// A top-level scope on the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeSegment {
    pub name: String,
    pub start_ns: u64,
    /// `None` while the scope is still open.
    pub end_ns: Option<u64>,
}

/// What the program is doing right now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StepCard {
    /// The most recently opened top-level scope still open.
    pub scope: Option<String>,
    /// The direct child it entered most recently — returned or not: a
    /// module call returns in milliseconds, before the GPU runs what it
    /// built, so the pass it started is still the one under way.
    pub child: Option<String>,
    /// How many direct children of that name the scope has entered so far,
    /// this one included. No event carries a total.
    pub child_occurrence: Option<u32>,
    /// The top-level scope that closed most recently. Module calls return
    /// before the GPU runs what they built, so a program is often between
    /// two scopes.
    pub last_closed: Option<String>,
    /// When the scope named in `scope` was entered.
    pub scope_since_ns: Option<u64>,
}

/// A model file the program opened. MLX loads lazily: this marks the file
/// being opened, not its weights arriving in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedFile {
    pub name: String,
    pub size_bytes: u64,
    pub opened_ns: u64,
}

#[derive(Debug, Clone, Copy)]
struct OpenCb {
    committed_ns: Option<u64>,
    scheduled: bool,
    /// When it was first seen, to age it out if its completion is lost.
    since_ns: u64,
}

/// GPU occupancy: the union of the intervals during which at least one
/// command buffer is running (scheduled and not completed).
#[derive(Debug, Clone)]
pub(super) struct GpuActivity {
    open: HashMap<u64, OpenCb>,
    running: u32,
    busy_since: Option<u64>,
    busy_ns: Series,
    last_sweep_ns: u64,
}

impl Default for GpuActivity {
    fn default() -> Self {
        Self {
            open: HashMap::new(),
            running: 0,
            busy_since: None,
            busy_ns: Series::new(Merge::Sum),
            last_sweep_ns: 0,
        }
    }
}

impl GpuActivity {
    /// Drops command buffers whose completion never came, so one lost
    /// event cannot leave the GPU reading as busy for the rest of the run.
    fn sweep(&mut self, ts: u64) {
        if ts.saturating_sub(self.last_sweep_ns) < CB_SWEEP_NS {
            return;
        }
        self.last_sweep_ns = ts;
        let stale: Vec<u64> = self
            .open
            .iter()
            .filter(|(_, cb)| ts.saturating_sub(cb.since_ns) > CB_STALE_NS)
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            self.forget(id, ts);
        }
    }

    pub(super) fn committed(&mut self, cb: u64, ts: u64) {
        self.sweep(ts);
        // cb_id is a pointer Metal recycles: an id committed again while
        // still open means the earlier buffer's completion was lost.
        self.forget(cb, ts);
        if self.open.len() >= OPEN_CBS_CAP {
            self.reset(ts);
        }
        self.open.insert(
            cb,
            OpenCb {
                committed_ns: Some(ts),
                scheduled: false,
                since_ns: ts,
            },
        );
    }

    pub(super) fn scheduled(&mut self, cb: u64, ts: u64) {
        self.sweep(ts);
        if self.open.len() >= OPEN_CBS_CAP && !self.open.contains_key(&cb) {
            self.reset(ts);
        }
        let entry = self.open.entry(cb).or_insert(OpenCb {
            committed_ns: None,
            scheduled: false,
            since_ns: ts,
        });
        if entry.scheduled {
            return;
        }
        entry.scheduled = true;
        self.running += 1;
        if self.running == 1 {
            self.busy_since = Some(ts);
        }
    }

    pub(super) fn completed(&mut self, cb: u64, ts: u64) {
        let Some(open) = self.open.remove(&cb) else {
            return;
        };
        if open.scheduled {
            self.stop_one(ts);
        } else if let Some(committed) = open.committed_ns {
            // Never seen scheduled (the event was dropped): the best
            // remaining bound on when it ran.
            self.busy_ns.add_span(committed, ts);
        }
    }

    /// Drops `cb` without crediting it as completed work beyond `ts`.
    fn forget(&mut self, cb: u64, ts: u64) {
        if let Some(open) = self.open.remove(&cb) {
            if open.scheduled {
                self.stop_one(ts);
            }
        }
    }

    fn stop_one(&mut self, ts: u64) {
        self.running = self.running.saturating_sub(1);
        if self.running == 0 {
            if let Some(since) = self.busy_since.take() {
                self.busy_ns.add_span(since, ts);
            }
        }
    }

    fn reset(&mut self, ts: u64) {
        self.open.clear();
        self.running = 0;
        if let Some(since) = self.busy_since.take() {
            self.busy_ns.add_span(since, ts);
        }
    }

    /// Nanoseconds busy in `[from_ns, to_ns)`, the interval still open at
    /// `now_ns` included.
    fn busy_in(&self, from_ns: u64, to_ns: u64, now_ns: u64, columns: usize) -> Vec<u64> {
        let mut busy = self.busy_ns.resample(from_ns, to_ns, columns);
        let (Some(since), true) = (self.busy_since, to_ns > from_ns) else {
            return busy;
        };
        let range = u128::from(to_ns - from_ns);
        for (c, slot) in busy.iter_mut().enumerate() {
            let lo = u128::from(from_ns) + range * c as u128 / columns as u128;
            let hi = u128::from(from_ns) + range * (c as u128 + 1) / columns as u128;
            let open = hi
                .min(u128::from(now_ns))
                .saturating_sub(lo.max(u128::from(since)));
            *slot = slot.saturating_add(u64::try_from(open).unwrap_or(u64::MAX));
        }
        busy
    }

    pub(super) fn permille(
        &self,
        from_ns: u64,
        to_ns: u64,
        now_ns: u64,
        columns: usize,
    ) -> Vec<u16> {
        if to_ns <= from_ns || columns == 0 {
            return vec![0; columns];
        }
        let range = u128::from(to_ns - from_ns);
        self.busy_in(from_ns, to_ns, now_ns, columns)
            .into_iter()
            .enumerate()
            .map(|(c, busy)| {
                let lo = range * c as u128 / columns as u128;
                let hi = range * (c as u128 + 1) / columns as u128;
                share_permille(u128::from(busy), hi - lo)
            })
            .collect()
    }

    pub(super) fn now(&self, now_ns: u64) -> GpuNow {
        let from = now_ns.saturating_sub(GPU_NOW_WINDOW_NS);
        let busy_permille_5s = self
            .permille(from, now_ns, now_ns, 1)
            .first()
            .copied()
            .unwrap_or(0);
        GpuNow {
            in_flight: u32::try_from(self.open.len()).unwrap_or(u32::MAX),
            busy_permille_5s,
        }
    }
}

fn share_permille(part: u128, whole: u128) -> u16 {
    if whole == 0 {
        return 0;
    }
    // Rounded, and clamped: a fallback interval may overlap the union.
    ((part * 1000 + whole / 2) / whole).min(1000) as u16
}

#[derive(Debug, Clone)]
struct OpenScope {
    call_id: u64,
    name: String,
    start_ns: u64,
    /// Direct children entered so far, by name.
    entered: HashMap<String, u32>,
    /// The direct child entered most recently, and which pass it was.
    last_child: Option<(String, u32)>,
}

/// Top-level scopes and their direct children. A scope closes the call its
/// return *names*, never whatever was opened last.
#[derive(Debug, Clone, Default)]
pub(super) struct Scopes {
    closed: VecDeque<ScopeSegment>,
    /// In opening order.
    open: Vec<OpenScope>,
    last_closed: Option<String>,
    marks: VecDeque<(u64, String)>,
}

impl Scopes {
    pub(super) fn entered(&mut self, call_id: u64, parent: Option<u64>, name: &str, ts: u64) {
        match parent {
            None => {
                if self.open.len() >= OPEN_SCOPES_CAP {
                    // Returns were lost; the oldest open scope ends here.
                    let stale = self.open.remove(0);
                    self.close(stale, ts);
                }
                self.open.push(OpenScope {
                    call_id,
                    name: name.to_string(),
                    start_ns: ts,
                    entered: HashMap::new(),
                    last_child: None,
                });
            }
            Some(parent) => {
                let Some(scope) = self.open.iter_mut().find(|s| s.call_id == parent) else {
                    return; // a deeper frame: not a direct child of a top-level scope
                };
                let count = scope.entered.entry(name.to_string()).or_insert(0);
                *count = count.saturating_add(1);
                scope.last_child = Some((name.to_string(), *count));
            }
        }
    }

    pub(super) fn returned(&mut self, call_id: u64, ts: u64) {
        // Only top-level scopes are tracked as open; any other call id
        // (a child, a deeper frame, an unknown one) closes nothing.
        if let Some(i) = self.open.iter().position(|s| s.call_id == call_id) {
            let scope = self.open.remove(i);
            self.close(scope, ts);
        }
    }

    fn close(&mut self, scope: OpenScope, ts: u64) {
        if self.closed.len() >= SCOPE_SEGMENTS_CAP {
            self.closed.pop_front();
        }
        self.last_closed = Some(scope.name.clone());
        self.closed.push_back(ScopeSegment {
            name: scope.name,
            start_ns: scope.start_ns,
            end_ns: Some(ts),
        });
    }

    pub(super) fn mark(&mut self, ts: u64, label: &str) {
        if self.marks.len() >= MARKS_CAP {
            self.marks.pop_front();
        }
        self.marks.push_back((ts, label.to_string()));
    }

    pub(super) fn step(&self) -> StepCard {
        let scope = self.open.last();
        let child = scope.and_then(|s| s.last_child.as_ref());
        StepCard {
            scope: scope.map(|s| s.name.clone()),
            child: child.map(|(name, _)| name.clone()),
            child_occurrence: child.map(|(_, occurrence)| *occurrence),
            last_closed: self.last_closed.clone(),
            scope_since_ns: scope.map(|s| s.start_ns),
        }
    }

    /// Segments intersecting `[from_ns, to_ns]`, by start time, never more
    /// than `SCOPE_SEGMENTS_CAP` (the most recent ones).
    pub(super) fn segments(&self, from_ns: u64, to_ns: u64) -> Vec<ScopeSegment> {
        let open = self.open.iter().map(|s| ScopeSegment {
            name: s.name.clone(),
            start_ns: s.start_ns,
            end_ns: None,
        });
        let mut out: Vec<ScopeSegment> = self
            .closed
            .iter()
            .cloned()
            .chain(open)
            .filter(|s| s.start_ns <= to_ns && s.end_ns.unwrap_or(u64::MAX) >= from_ns)
            .collect();
        out.sort_by_key(|s| s.start_ns);
        let excess = out.len().saturating_sub(SCOPE_SEGMENTS_CAP);
        out.drain(..excess);
        out
    }

    pub(super) fn marks(&self, from_ns: u64, to_ns: u64) -> Vec<(u64, String)> {
        self.marks
            .iter()
            .filter(|(ts, _)| (from_ns..=to_ns).contains(ts))
            .cloned()
            .collect()
    }
}

/// Most recent first.
#[derive(Debug, Clone, Default)]
pub(super) struct Files {
    list: Vec<OpenedFile>,
    /// The canonical path of each entry of `list`, to join an unload on.
    paths: Vec<String>,
}

impl Files {
    pub(super) fn opened(&mut self, path: &str, size_bytes: u64, ts: u64) {
        self.list.insert(
            0,
            OpenedFile {
                name: smeltr_core::fmt::basename(path).to_string(),
                size_bytes,
                opened_ns: ts,
            },
        );
        self.paths.insert(0, path.to_string());
        self.list.truncate(OPENED_FILES_CAP);
        self.paths.truncate(OPENED_FILES_CAP);
    }

    /// The Hugging Face cache resolves a model file to a blob named by its
    /// hash; the name the program asked for only arrives with the unload.
    pub(super) fn requested_as(&mut self, path: &str, requested: &str) {
        let name = smeltr_core::fmt::basename(requested);
        for (file, canonical) in self.list.iter_mut().zip(&self.paths) {
            if canonical == path {
                file.name = name.to_string();
            }
        }
    }

    pub(super) fn list(&self) -> &[OpenedFile] {
        &self.list
    }
}
