//! Per-core CPU load from `host_processor_info`.
//!
//! The kernel keeps, per logical core, tick counters by state (user,
//! system, idle, nice). Load over a period is the difference between two
//! reads. Unprivileged, one mach call per sample.

use async_trait::async_trait;
use smeltr_core::event::{Payload, Source};
use smeltr_probes_core::sink::SharedSink;
use smeltr_probes_core::{Probe, ProbeError, ProbeHealth};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Same cadence as the footprint probe, so a recording's CPU and memory
/// curves share their resolution.
const DEFAULT_PERIOD: Duration = Duration::from_secs(2);

/// One core's cumulative tick counters. They are 32-bit in the kernel and
/// wrap; only differences mean anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreTicks {
    /// User, system and nice ticks together.
    pub busy: u32,
    pub idle: u32,
}

/// Share of the time between two reads each core was not idle, in
/// thousandths. A core on which no tick elapsed reads 0. Empty when the two
/// reads disagree on the number of cores.
pub fn busy_permille(prev: &[CoreTicks], now: &[CoreTicks]) -> Vec<u16> {
    if prev.len() != now.len() {
        return Vec::new();
    }
    prev.iter()
        .zip(now)
        .map(|(p, n)| {
            let busy = u64::from(n.busy.wrapping_sub(p.busy));
            let total = busy + u64::from(n.idle.wrapping_sub(p.idle));
            if total == 0 {
                return 0;
            }
            u16::try_from((busy * 1000 + total / 2) / total).unwrap_or(1000)
        })
        .collect()
}

/// The tick counters of every logical core, in the kernel's order.
#[cfg(target_os = "macos")]
pub fn read_core_ticks() -> std::io::Result<Vec<CoreTicks>> {
    sys::read_core_ticks()
}

#[cfg(not(target_os = "macos"))]
pub fn read_core_ticks() -> std::io::Result<Vec<CoreTicks>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "per-core CPU load requires macOS",
    ))
}

/// How many of the leading cores are efficiency cores. On Apple Silicon
/// they come first in the kernel's order (measured on an M2 Pro: background
/// QoS work loads cores 0..3, default QoS work cores 4..9). Zero on machines
/// with a single performance level.
pub fn efficiency_core_count() -> u8 {
    #[cfg(target_os = "macos")]
    {
        let read = crate::machine::read_sysctl_u64;
        if read(c"hw.nperflevels").is_some_and(|levels| levels >= 2) {
            return read(c"hw.perflevel1.logicalcpu")
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(0);
        }
    }
    0
}

#[cfg(target_os = "macos")]
mod sys {
    use super::CoreTicks;

    const PROCESSOR_CPU_LOAD_INFO: i32 = 2;
    const CPU_STATE_USER: usize = 0;
    const CPU_STATE_SYSTEM: usize = 1;
    const CPU_STATE_IDLE: usize = 2;
    const CPU_STATE_NICE: usize = 3;
    const CPU_STATE_MAX: usize = 4;

    extern "C" {
        fn mach_host_self() -> u32;
        static mach_task_self_: u32;
        fn host_processor_info(
            host: u32,
            flavor: i32,
            out_processor_count: *mut u32,
            out_processor_info: *mut *mut i32,
            out_processor_info_count: *mut u32,
        ) -> i32;
        fn vm_deallocate(task: u32, address: usize, size: usize) -> i32;
    }

    /// The host port, fetched once: every `mach_host_self` call adds a
    /// reference to the port right, and this runs for the daemon's lifetime.
    fn host() -> u32 {
        static HOST: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        // SAFETY: no arguments; returns a send right to the host port.
        *HOST.get_or_init(|| unsafe { mach_host_self() })
    }

    pub(super) fn read_core_ticks() -> std::io::Result<Vec<CoreTicks>> {
        let mut cores: u32 = 0;
        let mut info: *mut i32 = std::ptr::null_mut();
        let mut info_count: u32 = 0;
        // SAFETY: the three out-pointers are valid for writes; on success
        // the kernel maps `info_count` integers at `info` in this task.
        let rc = unsafe {
            host_processor_info(
                host(),
                PROCESSOR_CPU_LOAD_INFO,
                &mut cores,
                &mut info,
                &mut info_count,
            )
        };
        if rc != 0 || info.is_null() {
            return Err(std::io::Error::other(format!(
                "host_processor_info failed (kern_return {rc})"
            )));
        }
        let len = info_count as usize;
        // SAFETY: the kernel just mapped `len` readable integers at `info`.
        let raw = unsafe { std::slice::from_raw_parts(info, len) };
        let ticks = raw
            .as_chunks::<CPU_STATE_MAX>()
            .0
            .iter()
            .take(cores as usize)
            .map(|c| CoreTicks {
                busy: (c[CPU_STATE_USER] as u32)
                    .wrapping_add(c[CPU_STATE_SYSTEM] as u32)
                    .wrapping_add(c[CPU_STATE_NICE] as u32),
                idle: c[CPU_STATE_IDLE] as u32,
            })
            .collect();
        // SAFETY: `info` is the mapping the call above made for us, of
        // `len` integers; it is ours to release and is not used afterwards.
        unsafe {
            vm_deallocate(
                mach_task_self_,
                info as usize,
                len * std::mem::size_of::<i32>(),
            );
        }
        Ok(ticks)
    }
}

/// Samples per-core load. With a pid the samples are emitted under it, so
/// the daemon routes them to that recording and a replay has them; without
/// one they describe the machine in the ambient session.
pub struct CpuProbe {
    pid: Option<u32>,
    period: Duration,
}

impl CpuProbe {
    pub fn new(pid: Option<u32>, period: Duration) -> Self {
        Self { pid, period }
    }

    /// Default cadence, overridable through `SMELTR_CPU_PERIOD_MS`. An
    /// unparseable or zero value falls back to the default.
    pub fn default_period() -> Duration {
        std::env::var("SMELTR_CPU_PERIOD_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|ms| *ms > 0)
            .map(Duration::from_millis)
            .unwrap_or(DEFAULT_PERIOD)
    }
}

#[async_trait]
impl Probe for CpuProbe {
    fn name(&self) -> &'static str {
        "cpu"
    }

    fn health(&self) -> ProbeHealth {
        ProbeHealth::Ok
    }

    async fn run(&mut self, sink: SharedSink, cancel: CancellationToken) -> Result<(), ProbeError> {
        let efficiency_cores = efficiency_core_count();
        let mut prev: Option<Vec<CoreTicks>> = None;
        let mut interval = tokio::time::interval(self.period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = interval.tick() => {}
            }
            let now = match read_core_ticks() {
                Ok(ticks) => ticks,
                Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                    return Err(ProbeError::Unavailable(e.to_string()));
                }
                Err(e) => return Err(ProbeError::Transient(e.to_string())),
            };
            // The first read has nothing to difference against.
            if let Some(prev) = &prev {
                let busy_permille = busy_permille(prev, &now);
                if !busy_permille.is_empty() {
                    sink.emit(
                        Source::Proc,
                        self.pid,
                        Payload::CpuCoreSample {
                            busy_permille,
                            efficiency_cores,
                        },
                    );
                }
            }
            prev = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticks(busy: u32, idle: u32) -> CoreTicks {
        CoreTicks { busy, idle }
    }

    #[test]
    fn busy_permille_is_the_share_of_the_period_not_idle() {
        let prev = [ticks(100, 100), ticks(0, 0), ticks(50, 50)];
        let now = [ticks(175, 125), ticks(0, 200), ticks(50, 50)];
        // core 0: 75 busy of 100; core 1: all idle; core 2: no tick elapsed.
        assert_eq!(busy_permille(&prev, &now), vec![750, 0, 0]);
    }

    #[test]
    fn busy_permille_survives_the_counters_wrapping() {
        let prev = [ticks(u32::MAX - 9, u32::MAX - 29)];
        let now = [ticks(20, 40)]; // +30 busy, +70 idle across the wrap
        assert_eq!(busy_permille(&prev, &now), vec![300]);
    }

    #[test]
    fn a_changed_core_count_yields_nothing() {
        assert!(busy_permille(&[ticks(1, 1)], &[ticks(2, 2), ticks(2, 2)]).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reads_one_entry_per_logical_core() {
        let cores = read_core_ticks().unwrap();
        let logical = std::thread::available_parallelism().unwrap().get();
        assert_eq!(cores.len(), logical);
        assert!(cores.iter().any(|c| c.idle > 0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn efficiency_cores_never_exceed_the_core_count() {
        let cores = read_core_ticks().unwrap().len();
        assert!(usize::from(efficiency_core_count()) <= cores);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_spinning_thread_shows_up_as_load() {
        let before = read_core_ticks().unwrap();
        let start = std::time::Instant::now();
        let mut x = 0u64;
        while start.elapsed() < std::time::Duration::from_millis(300) {
            x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
        }
        let load = busy_permille(&before, &read_core_ticks().unwrap());
        // One thread for 300 ms is 300 core-ms spread over the cores.
        let total: u32 = load.iter().map(|p| u32::from(*p)).sum();
        assert!(total >= 500, "summed load {total} permille: {load:?}");
        assert!(load.iter().all(|p| *p <= 1000));
    }

    /// Measurement, not a check: `cargo test -p smeltr-probes-vm
    /// cost_of_one_sample -- --ignored --nocapture`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "prints the cost of one sample"]
    fn cost_of_one_sample() {
        const N: u32 = 20_000;
        let mut prev = read_core_ticks().unwrap();
        let start = std::time::Instant::now();
        for _ in 0..N {
            let now = read_core_ticks().unwrap();
            std::hint::black_box(busy_permille(&prev, &now));
            prev = now;
        }
        let per_sample = start.elapsed() / N;
        println!(
            "one sample: {per_sample:?} -> {:.5} % of one core at a 2 s period",
            per_sample.as_secs_f64() / 2.0 * 100.0
        );
    }

    #[test]
    #[serial_test::serial]
    fn the_period_defaults_to_two_seconds_and_follows_the_env_var() {
        use std::time::Duration;
        std::env::remove_var("SMELTR_CPU_PERIOD_MS");
        assert_eq!(CpuProbe::default_period(), Duration::from_secs(2));
        std::env::set_var("SMELTR_CPU_PERIOD_MS", "500");
        assert_eq!(CpuProbe::default_period(), Duration::from_millis(500));
        std::env::set_var("SMELTR_CPU_PERIOD_MS", "0");
        assert_eq!(CpuProbe::default_period(), Duration::from_secs(2));
        std::env::remove_var("SMELTR_CPU_PERIOD_MS");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_probe_emits_core_samples_under_its_pid_after_the_first_tick() {
        use smeltr_core::event::{Payload, Source};
        use smeltr_probes_core::sink::test_util::CapturingSink;
        use smeltr_probes_core::{Probe, SharedSink};
        use std::sync::Arc;
        use std::time::Duration;
        let sink = Arc::new(CapturingSink::default());
        let token = tokio_util::sync::CancellationToken::new();
        let stop = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(450)).await;
            stop.cancel();
        });
        let mut probe = CpuProbe::new(Some(4242), Duration::from_millis(100));
        let sink_dyn: SharedSink = sink.clone();
        probe.run(sink_dyn, token).await.unwrap();
        let events = sink.events.lock().unwrap();
        // Ticks at 0, 100, 200, 300, 400 ms: the first has nothing to
        // difference against.
        assert!((2..=4).contains(&events.len()), "{} samples", events.len());
        let logical = std::thread::available_parallelism().unwrap().get();
        for (source, pid, payload) in events.iter() {
            assert_eq!((*source, *pid), (Source::Proc, Some(4242)));
            let Payload::CpuCoreSample {
                busy_permille,
                efficiency_cores,
            } = payload
            else {
                panic!("unexpected payload {payload:?}");
            };
            assert_eq!(busy_permille.len(), logical);
            assert_eq!(*efficiency_cores, efficiency_core_count());
        }
    }
}
