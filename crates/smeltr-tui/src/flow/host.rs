//! Disk and CPU activity of the traced process tree, and the load of the
//! machine's cores.
//!
//! The probes report cumulative counters per process. A rate is the
//! difference between two samples of the same process over the time between
//! them. The processes of the first tick the model sees are only baselines;
//! one that appears later was born since the previous tick.

use super::series::{Merge, Series};
use super::FOOTPRINT_STALE_NS;
use std::collections::HashMap;

/// Processes whose counters are remembered at once; past it, those the
/// probe no longer sees are forgotten (short-lived children of a build,
/// say). A live tree larger than this is kept whole.
pub const TRACKED_PIDS_CAP: usize = 256;
/// Samples of one probe tick arrive within microseconds of each other;
/// anything further apart belongs to the next tick (and so does a process
/// coming round again, which is what ends a tick at fast periods).
const TICK_SPREAD_NS: u64 = 500_000_000;

/// Load of the machine's logical cores over the latest sampling period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cores {
    /// Share of the period each core was not idle, 0..=1000, in the
    /// kernel's core order.
    pub busy_permille: Vec<u16>,
    /// How many of the leading entries are efficiency cores.
    pub efficiency_cores: u8,
}

/// Disk reads of the traced tree. Physical reads only: a file served from
/// the page cache reads as no activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskNow {
    /// Over the latest probe tick. `None` when the session has no such
    /// counter, before two samples of a process exist, or once the latest
    /// tick is too old to be called "now".
    pub read_bytes_per_s: Option<u64>,
    /// Read since the model first saw the tree. `None` when the
    /// session has no such counter.
    pub read_total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuNow {
    pub cores: Option<Cores>,
    /// CPU time the traced tree consumed per unit of wall time over the
    /// latest tick, in thousandths of one core: 1500 is a core and a half.
    pub process_permille: Option<u32>,
}

/// What one process did between its two latest samples.
#[derive(Debug, Clone, Copy)]
struct Delta {
    interval_ns: u64,
    read_bytes: Option<u64>,
    cpu_ns: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
struct PidCounters {
    ts_ns: u64,
    disk_read_bytes: Option<u64>,
    cpu_time_ns: Option<u64>,
    /// The probe tick this sample belongs to.
    tick: u64,
    delta: Option<Delta>,
}

#[derive(Debug, Clone)]
pub(super) struct HostActivity {
    pids: HashMap<u32, PidCounters>,
    /// Probe ticks seen so far. A tick is one pass of the probe over the
    /// tree: it ends when a process comes round again, whatever the period.
    tick: u64,
    tick_start_ns: u64,
    prev_tick_ns: Option<u64>,
    disk_recorded: bool,
    read_total_bytes: u64,
    /// Bytes read, spread over the interval they were read in.
    read_bytes: Series,
    cores: Option<(u64, Cores)>,
    /// Mean core load × time (permille·ns), so a column's mean is exact
    /// whatever the sampling period.
    core_load: Series,
}

impl Default for HostActivity {
    fn default() -> Self {
        Self {
            pids: HashMap::new(),
            tick: 0,
            tick_start_ns: 0,
            prev_tick_ns: None,
            disk_recorded: false,
            read_total_bytes: 0,
            read_bytes: Series::new(Merge::Sum),
            cores: None,
            core_load: Series::new(Merge::Sum),
        }
    }
}

impl HostActivity {
    pub(super) fn footprint(
        &mut self,
        pid: u32,
        ts_ns: u64,
        disk_read_bytes: Option<u64>,
        cpu_time_ns: Option<u64>,
    ) {
        if disk_read_bytes.is_none() && cpu_time_ns.is_none() {
            return; // a session recorded before the counters existed
        }
        self.disk_recorded |= disk_read_bytes.is_some();
        let prev = self.pids.get(&pid).copied();
        let comes_round_again = prev.is_some_and(|p| p.tick == self.tick);
        if self.tick == 0
            || comes_round_again
            || ts_ns.saturating_sub(self.tick_start_ns) > TICK_SPREAD_NS
        {
            if self.tick > 0 {
                self.prev_tick_ns = Some(self.tick_start_ns);
            }
            self.tick += 1;
            self.tick_start_ns = ts_ns;
        }
        let delta = match (prev, self.prev_tick_ns) {
            // Known process: what its counters moved by. One going
            // backwards is another process under a reused pid, and then
            // neither counter says anything about this interval.
            (Some(prev), _) => {
                let since = |before: Option<u64>, after: Option<u64>| match (before, after) {
                    (Some(before), Some(after)) => after.checked_sub(before).map(Some),
                    _ => Some(None),
                };
                match (
                    since(prev.disk_read_bytes, disk_read_bytes),
                    since(prev.cpu_time_ns, cpu_time_ns),
                ) {
                    (Some(read_bytes), Some(cpu_ns)) => Some(Delta {
                        interval_ns: ts_ns.saturating_sub(prev.ts_ns),
                        read_bytes,
                        cpu_ns,
                    }),
                    _ => None,
                }
            }
            // A process that appears in a tree already being sampled was
            // born since the previous tick: everything it has done, it did
            // in that time. (`record -- uv run python`: python is one.)
            (None, Some(prev_tick_ns)) => Some(Delta {
                interval_ns: self.tick_start_ns.saturating_sub(prev_tick_ns),
                read_bytes: disk_read_bytes,
                cpu_ns: cpu_time_ns,
            }),
            // The model's first sight of the tree: its past is not ours.
            (None, None) => None,
        }
        .filter(|d| d.interval_ns > 0 && (d.read_bytes.is_some() || d.cpu_ns.is_some()));
        if let Some((read, interval_ns)) = delta.and_then(|d| Some((d.read_bytes?, d.interval_ns)))
        {
            self.read_total_bytes = self.read_total_bytes.saturating_add(read);
            self.read_bytes
                .add_amount(ts_ns.saturating_sub(interval_ns), ts_ns, read);
        }
        self.pids.insert(
            pid,
            PidCounters {
                ts_ns,
                disk_read_bytes,
                cpu_time_ns,
                tick: self.tick,
                delta,
            },
        );
        if self.pids.len() > TRACKED_PIDS_CAP {
            // Only a process the last two ticks did not see can be
            // forgotten: evicting a live one would turn each of its samples
            // into a baseline and silence a large tree altogether.
            let tick = self.tick;
            let gone = self
                .pids
                .iter()
                .filter(|(_, c)| c.tick + 1 < tick)
                .min_by_key(|(other, c)| (c.ts_ns, **other))
                .map(|(other, _)| *other);
            if let Some(gone) = gone {
                self.pids.remove(&gone);
            }
        }
    }

    pub(super) fn core_sample(&mut self, ts_ns: u64, busy_permille: &[u16], efficiency_cores: u8) {
        if busy_permille.is_empty() {
            return;
        }
        // A sample describes the period that ends with it; the first one's
        // period is unknown, so it draws nothing.
        if let Some((prev_ns, _)) = &self.cores {
            let sum: u64 = busy_permille.iter().map(|p| u64::from(*p)).sum();
            let mean = sum / busy_permille.len() as u64;
            let span = ts_ns.saturating_sub(*prev_ns);
            self.core_load
                .add_amount(*prev_ns, ts_ns, mean.saturating_mul(span));
        }
        self.cores = Some((
            ts_ns,
            Cores {
                busy_permille: busy_permille.to_vec(),
                efficiency_cores,
            },
        ));
    }

    /// The deltas of the processes sampled in the latest tick, unless that
    /// tick is too old to be called "now": three of its own periods, and
    /// never less than the default staleness.
    fn current(&self, now_ns: u64) -> Vec<Delta> {
        let deltas: Vec<Delta> = self
            .pids
            .values()
            .filter(|c| c.tick == self.tick)
            .filter_map(|c| c.delta)
            .collect();
        let period = deltas.iter().map(|d| d.interval_ns).max().unwrap_or(0);
        let fresh_for = FOOTPRINT_STALE_NS.max(period.saturating_mul(3));
        if now_ns.saturating_sub(self.tick_start_ns) > fresh_for {
            return Vec::new();
        }
        deltas
    }

    /// Sum of per-process rates: each over its own interval, so neither the
    /// probe period nor a process sampled after a gap distorts the others.
    fn rate(deltas: &[Delta], amount: impl Fn(&Delta) -> Option<u64>, unit: u128) -> Option<u64> {
        let mut total: Option<u128> = None;
        for d in deltas {
            if let Some(amount) = amount(d) {
                let rate = u128::from(amount) * unit / u128::from(d.interval_ns.max(1));
                total = Some(total.unwrap_or(0) + rate);
            }
        }
        total.map(|t| u64::try_from(t).unwrap_or(u64::MAX))
    }

    pub(super) fn disk(&self, now_ns: u64) -> DiskNow {
        DiskNow {
            read_bytes_per_s: Self::rate(&self.current(now_ns), |d| d.read_bytes, 1_000_000_000),
            read_total_bytes: self.disk_recorded.then_some(self.read_total_bytes),
        }
    }

    pub(super) fn cpu(&self, now_ns: u64) -> CpuNow {
        CpuNow {
            cores: self
                .cores
                .as_ref()
                .filter(|(ts, _)| now_ns.saturating_sub(*ts) <= FOOTPRINT_STALE_NS)
                .map(|(_, cores)| cores.clone()),
            process_permille: Self::rate(&self.current(now_ns), |d| d.cpu_ns, 1000)
                .map(|p| u32::try_from(p).unwrap_or(u32::MAX)),
        }
    }

    /// Whether any disk, CPU or core sample was ever seen.
    pub(super) fn seen(&self) -> bool {
        self.tick > 0 || self.cores.is_some()
    }

    /// Bytes read per column; `None` when the session has no disk counter.
    pub(super) fn disk_lane(&self, from_ns: u64, to_ns: u64, columns: usize) -> Option<Vec<u64>> {
        self.disk_recorded
            .then(|| self.read_bytes.resample(from_ns, to_ns, columns))
    }

    /// Mean core load per column, 0..=1000; `None` without core samples.
    pub(super) fn cpu_lane(&self, from_ns: u64, to_ns: u64, columns: usize) -> Option<Vec<u16>> {
        self.cores.as_ref()?;
        let column_ns = u128::from(to_ns.saturating_sub(from_ns)) / columns.max(1) as u128;
        Some(
            self.core_load
                .resample(from_ns, to_ns, columns)
                .into_iter()
                .map(|load| {
                    if column_ns == 0 {
                        return 0;
                    }
                    (u128::from(load) / column_ns).min(1000) as u16
                })
                .collect(),
        )
    }

    pub(super) fn tracked_processes(&self) -> usize {
        self.pids.len()
    }
}
