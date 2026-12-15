//! Disk and CPU activity of the traced process tree, and the load of the
//! machine's cores.
//!
//! The probes report cumulative counters per process. A rate is the
//! difference between two samples of the same process over the time between
//! them; the first sample of a process is only a baseline.

use super::series::{Merge, Series};
use super::FOOTPRINT_STALE_NS;
use std::collections::HashMap;

/// Processes whose counters are remembered at once; past it the one sampled
/// longest ago is forgotten (short-lived children of a build, say).
pub const TRACKED_PIDS_CAP: usize = 256;
/// Samples of one probe tick arrive within microseconds of each other;
/// anything further apart belongs to the next tick.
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
    /// Read since the model first saw each process. `None` when the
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

#[derive(Debug, Clone, Copy)]
struct PidCounters {
    ts_ns: u64,
    disk_read_bytes: Option<u64>,
    cpu_time_ns: Option<u64>,
}

/// What the processes sampled in one probe tick did since their previous
/// samples.
#[derive(Debug, Clone, Copy, Default)]
struct Tick {
    start_ns: u64,
    /// Longest interval a delta of this tick was measured over.
    interval_ns: u64,
    read_bytes: u64,
    cpu_ns: u64,
    has_disk: bool,
    has_cpu: bool,
}

#[derive(Debug, Clone)]
pub(super) struct HostActivity {
    pids: HashMap<u32, PidCounters>,
    tick: Option<Tick>,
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
            tick: None,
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
        let tick = match &mut self.tick {
            Some(tick) if ts_ns.saturating_sub(tick.start_ns) <= TICK_SPREAD_NS => tick,
            slot => slot.insert(Tick {
                start_ns: ts_ns,
                ..Tick::default()
            }),
        };
        let now = PidCounters {
            ts_ns,
            disk_read_bytes,
            cpu_time_ns,
        };
        if let Some(prev) = self.pids.insert(pid, now) {
            let interval_ns = ts_ns.saturating_sub(prev.ts_ns);
            // A counter that went backwards is another process under a
            // reused pid: its sample is a new baseline.
            let delta = |before: Option<u64>, after: Option<u64>| after?.checked_sub(before?);
            let read = delta(prev.disk_read_bytes, disk_read_bytes);
            let cpu = delta(prev.cpu_time_ns, cpu_time_ns);
            if interval_ns > 0 && (read.is_some() || cpu.is_some()) {
                tick.interval_ns = tick.interval_ns.max(interval_ns);
            }
            if let (Some(read), true) = (read, interval_ns > 0) {
                tick.has_disk = true;
                tick.read_bytes = tick.read_bytes.saturating_add(read);
                self.read_total_bytes = self.read_total_bytes.saturating_add(read);
                self.read_bytes.add_amount(prev.ts_ns, ts_ns, read);
            }
            if let (Some(cpu), true) = (cpu, interval_ns > 0) {
                tick.has_cpu = true;
                tick.cpu_ns = tick.cpu_ns.saturating_add(cpu);
            }
        } else if self.pids.len() > TRACKED_PIDS_CAP {
            let oldest = self
                .pids
                .iter()
                .filter(|(other, _)| **other != pid)
                .min_by_key(|(other, counters)| (counters.ts_ns, **other))
                .map(|(other, _)| *other);
            if let Some(oldest) = oldest {
                self.pids.remove(&oldest);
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

    fn fresh_tick(&self, now_ns: u64) -> Option<&Tick> {
        self.tick.as_ref().filter(|t| {
            now_ns.saturating_sub(t.start_ns) <= FOOTPRINT_STALE_NS && t.interval_ns > 0
        })
    }

    pub(super) fn disk(&self, now_ns: u64) -> DiskNow {
        let per_second = |amount: u64, interval_ns: u64| {
            u64::try_from(u128::from(amount) * 1_000_000_000 / u128::from(interval_ns))
                .unwrap_or(u64::MAX)
        };
        DiskNow {
            read_bytes_per_s: self
                .fresh_tick(now_ns)
                .filter(|t| t.has_disk)
                .map(|t| per_second(t.read_bytes, t.interval_ns)),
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
            process_permille: self.fresh_tick(now_ns).filter(|t| t.has_cpu).map(|t| {
                u32::try_from(u128::from(t.cpu_ns) * 1000 / u128::from(t.interval_ns))
                    .unwrap_or(u32::MAX)
            }),
        }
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
