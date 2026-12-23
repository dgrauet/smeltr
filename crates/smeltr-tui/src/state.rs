//! Aggregated UI state. Pure data; no rendering.

use serde::Serialize;
use smeltr_analyzer::op_clamp::OpClampState;
use smeltr_core::event::{Event, Payload, ProbeHealthState, ProcEntry};
use smeltr_core::fmt::{basename, truncate};
use std::collections::{HashMap, HashSet, VecDeque};

const HOT_KERNELS_WINDOW_NS: u64 = 30 * 1_000_000_000;
const HOT_KERNELS_CAP: usize = 4096;
const MODEL_LOADS_CAP: usize = 256;
const GPU_MEM_SAMPLES_CAP: usize = 1024;

#[derive(Debug, Clone, Serialize)]
pub struct ModelLoadSample {
    pub path: String,
    pub size_bytes: u64,
    pub t_start_ns: u64,
    pub t_end_ns: u64,
    pub sha8: Option<String>,
    pub framework: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelUnloadSample {
    pub path: String,
    pub t_ns: u64,
    pub sha8: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UiState {
    pub events_total: u64,
    pub timeline_buckets: VecDeque<(u64, u32)>,
    pub metal_queues: HashMap<u64, MetalQueueState>,
    pub mlx_memory: Option<MlxMemorySample>,
    pub mlx_eval_depth: u32,
    pub mlx_recent_marks: VecDeque<(u64, String)>,
    pub mlx_streams_seen: HashSet<String>,
    pub vm_sample: Option<VmSample>,
    pub proc_top: Vec<ProcEntry>,
    pub log_feed: VecDeque<LogEntry>,
    pub hot_kernels: VecDeque<HotKernelSample>,
    /// #146 serialization clamp, run incrementally so the live panel reports
    /// the same GPU ns as `smeltr breakdown` on the finished session.
    #[serde(skip)]
    pub op_clamp: OpClampState,
    pub model_loads: Vec<ModelLoadSample>,
    pub model_unloads: Vec<ModelUnloadSample>,
    pub gpu_mem_samples: Vec<(u64, u64)>,
    pub session_short: Option<String>,
    pub last_ts_wall_ns: u64,
    pub last_ts_mono_ns: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MetalQueueState {
    pub depth: u32,
    pub in_flight: HashMap<u64, u64>,
    pub oldest_in_flight_cb: Option<(u64, u64)>,
    pub last_completed_status: Option<u32>,
    pub last_completed_error: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MlxMemorySample {
    pub active_bytes: u64,
    pub peak_bytes: u64,
    pub cache_bytes: u64,
    pub ts_mono_ns: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct VmSample {
    pub wired_bytes: u64,
    pub active_bytes: u64,
    pub compressed_bytes: u64,
    pub swap_used_bytes: u64,
    pub page_outs_per_sec: f32,
    pub ts_mono_ns: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HotKernelSample {
    pub ts_mono_ns: u64,
    pub name: String,
    pub gpu_ns: u64,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub ts_mono_ns: u64,
    pub kind: String,
    pub summary: String,
}

const TIMELINE_WINDOW_SEC: u64 = 60;
const RECENT_MARKS: usize = 10;
const LOG_FEED_CAP: usize = 200;

impl UiState {
    /// Rebuilds the aggregate state from scratch by folding `events` in order.
    /// Used by replay scrubbing on backward seeks.
    pub fn rebuild(events: &[Event]) -> UiState {
        let mut s = UiState::default();
        for ev in events {
            s.ingest(ev);
        }
        s
    }

    pub fn ingest(&mut self, ev: &Event) {
        self.events_total += 1;
        self.last_ts_wall_ns = ev.ts_wall_ns;
        self.last_ts_mono_ns = ev.ts_mono_ns;
        if self.session_short.is_none() {
            let s = ev.session_id.as_simple().to_string();
            self.session_short = Some(s[..s.len().min(8)].to_string());
        }
        self.bump_timeline(ev.ts_wall_ns / 1_000_000_000);
        let op_scale = self.op_clamp.observe(ev);
        self.ingest_payload(ev, op_scale);
    }

    fn bump_timeline(&mut self, ts_sec: u64) {
        if let Some(last) = self.timeline_buckets.back_mut() {
            if last.0 == ts_sec {
                last.1 += 1;
                return;
            }
        }
        self.timeline_buckets.push_back((ts_sec, 1));
        let cutoff = ts_sec.saturating_sub(TIMELINE_WINDOW_SEC);
        while let Some(front) = self.timeline_buckets.front() {
            if front.0 < cutoff {
                self.timeline_buckets.pop_front();
            } else {
                break;
            }
        }
    }

    fn ingest_payload(&mut self, ev: &Event, op_scale: Option<f64>) {
        match &ev.payload {
            Payload::MetalCbCommitted {
                cb_id,
                queue_id,
                queue_depth,
                ..
            } => {
                let q = self.metal_queues.entry(*queue_id).or_default();
                q.depth = *queue_depth;
                q.in_flight.insert(*cb_id, ev.ts_mono_ns);
                q.recompute_oldest();
            }
            Payload::MetalCbScheduled { .. } => {}
            Payload::MetalCbCompleted {
                cb_id,
                queue_id,
                status,
                error_code,
                ..
            } => {
                let q = self.metal_queues.entry(*queue_id).or_default();
                q.in_flight.remove(cb_id);
                q.recompute_oldest();
                q.last_completed_status = Some(*status);
                q.last_completed_error = *error_code;
            }
            Payload::MlxMemoryPoll {
                active_bytes,
                peak_bytes,
                cache_bytes,
            } => {
                self.mlx_memory = Some(MlxMemorySample {
                    active_bytes: *active_bytes,
                    peak_bytes: *peak_bytes,
                    cache_bytes: *cache_bytes,
                    ts_mono_ns: ev.ts_mono_ns,
                });
            }
            Payload::MlxEvalEntered { stream, .. } => {
                self.mlx_eval_depth = self.mlx_eval_depth.saturating_add(1);
                self.mlx_streams_seen.insert(stream.clone());
            }
            Payload::MlxEvalReturned { .. } => {
                self.mlx_eval_depth = self.mlx_eval_depth.saturating_sub(1);
            }
            Payload::Mark { label, .. } => {
                self.mlx_recent_marks
                    .push_back((ev.ts_mono_ns, label.clone()));
                while self.mlx_recent_marks.len() > RECENT_MARKS {
                    self.mlx_recent_marks.pop_front();
                }
                self.push_log(ev.ts_mono_ns, "mark".into(), label.clone());
            }
            Payload::VmSample {
                wired_bytes,
                active_bytes,
                compressed_bytes,
                swap_used_bytes,
                page_outs_per_sec,
            } => {
                self.vm_sample = Some(VmSample {
                    wired_bytes: *wired_bytes,
                    active_bytes: *active_bytes,
                    compressed_bytes: *compressed_bytes,
                    swap_used_bytes: *swap_used_bytes,
                    page_outs_per_sec: *page_outs_per_sec,
                    ts_mono_ns: ev.ts_mono_ns,
                });
            }
            Payload::ProcTop { top, .. } => {
                self.proc_top = top.clone();
            }
            Payload::OsLogLine {
                subsystem, message, ..
            } => {
                self.push_log(
                    ev.ts_mono_ns,
                    "oslog".into(),
                    format!("{}: {}", subsystem, truncate(message, 120)),
                );
            }
            Payload::CrashReportEmitted { path, summary, .. } => {
                self.push_log(
                    ev.ts_mono_ns,
                    "crash-rpt".into(),
                    format!("{} {}", basename(path), truncate(summary, 80)),
                );
            }
            Payload::MachException {
                target_pid,
                exception_type,
                ..
            } => {
                self.push_log(
                    ev.ts_mono_ns,
                    "mach-exc".into(),
                    format!("pid={target_pid} type={exception_type}"),
                );
            }
            Payload::PostMortemFlushed {
                reason,
                event_count,
                ..
            } => {
                self.push_log(
                    ev.ts_mono_ns,
                    "post-mortem".into(),
                    format!("{reason} ({event_count} events)"),
                );
            }
            Payload::MetalHookSkipped { reason } => {
                self.push_log(
                    ev.ts_mono_ns,
                    "metal-hook".into(),
                    format!("skipped: {reason}"),
                );
            }
            Payload::ProbeHealth {
                probe,
                state: ProbeHealthState::Degraded,
                reason,
            } => {
                let detail = reason
                    .as_deref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default();
                self.push_log(
                    ev.ts_mono_ns,
                    "probe".into(),
                    format!("{probe} degraded{detail}"),
                );
            }
            Payload::ProbeHealth {
                probe,
                state: ProbeHealthState::Failed,
                reason,
            } => {
                let detail = reason
                    .as_deref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default();
                self.push_log(
                    ev.ts_mono_ns,
                    "probe".into(),
                    format!("{probe} failed{detail}"),
                );
            }
            Payload::MetalCbWarning {
                cb_id,
                queue_id,
                elapsed_ns,
            } => {
                self.push_log(
                    ev.ts_mono_ns,
                    "metal-cb".into(),
                    format!(
                        "cb=0x{cb_id:x} q=0x{queue_id:x} in-flight {:.1}ms",
                        *elapsed_ns as f64 / 1e6
                    ),
                );
            }
            Payload::MlxPanicTriggered { condition } => {
                self.push_log(ev.ts_mono_ns, "mlx-panic".into(), condition.clone());
            }
            Payload::MetalDeviceMemSample {
                allocated_bytes, ..
            } => {
                self.gpu_mem_samples.push((ev.ts_mono_ns, *allocated_bytes));
                if self.gpu_mem_samples.len() > GPU_MEM_SAMPLES_CAP {
                    self.gpu_mem_samples.remove(0);
                }
            }
            Payload::ModelLoad {
                path,
                size_bytes,
                t_start_ns,
                t_end_ns,
                sha8,
                framework,
            } => {
                self.model_loads.push(ModelLoadSample {
                    path: path.clone(),
                    size_bytes: *size_bytes,
                    t_start_ns: *t_start_ns,
                    t_end_ns: *t_end_ns,
                    sha8: sha8.clone(),
                    framework: framework.clone(),
                });
                if self.model_loads.len() > MODEL_LOADS_CAP {
                    self.model_loads.remove(0);
                }
            }
            Payload::ModelUnload {
                path, t_ns, sha8, ..
            } => {
                self.model_unloads.push(ModelUnloadSample {
                    path: path.clone(),
                    t_ns: *t_ns,
                    sha8: sha8.clone(),
                });
                if self.model_unloads.len() > MODEL_LOADS_CAP {
                    self.model_unloads.remove(0);
                }
            }
            Payload::MetalCbOps { ops, .. } => {
                for op in ops {
                    self.hot_kernels.push_back(HotKernelSample {
                        ts_mono_ns: ev.ts_mono_ns,
                        name: op.name.clone(),
                        // Encoder windows overlap on pipelined Apple GPUs, so
                        // a raw sum can exceed the CB's own execution window.
                        gpu_ns: match op_scale {
                            Some(s) => (op.gpu_ns as f64 * s) as u64,
                            None => op.gpu_ns,
                        },
                        count: op.count,
                    });
                }
                let cutoff = ev.ts_mono_ns.saturating_sub(HOT_KERNELS_WINDOW_NS);
                while let Some(front) = self.hot_kernels.front() {
                    if front.ts_mono_ns < cutoff || self.hot_kernels.len() > HOT_KERNELS_CAP {
                        self.hot_kernels.pop_front();
                    } else {
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    /// Aggregate the rolling window by kernel name, sorted by total gpu_ns
    /// descending. Returns `(name, gpu_ns_total, count_total)` tuples.
    pub fn top_hot_kernels(&self, n: usize) -> Vec<(String, u64, u64)> {
        let mut agg: HashMap<&str, (u64, u64)> = HashMap::new();
        for s in self.hot_kernels.iter() {
            let e = agg.entry(s.name.as_str()).or_insert((0, 0));
            e.0 += s.gpu_ns;
            e.1 += s.count as u64;
        }
        let mut v: Vec<(String, u64, u64)> = agg
            .into_iter()
            .map(|(k, (gpu, cnt))| (k.to_string(), gpu, cnt))
            .collect();
        // Ties go by name: the map's order changes from call to call, and
        // equal kernels would swap places on every frame.
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(n);
        v
    }

    fn push_log(&mut self, ts_mono_ns: u64, kind: String, summary: String) {
        self.log_feed.push_back(LogEntry {
            ts_mono_ns,
            kind,
            summary,
        });
        while self.log_feed.len() > LOG_FEED_CAP {
            self.log_feed.pop_front();
        }
    }
}

impl MetalQueueState {
    fn recompute_oldest(&mut self) {
        self.oldest_in_flight_cb = self
            .in_flight
            .iter()
            .min_by_key(|(_, ts)| *ts)
            .map(|(cb, ts)| (*cb, *ts));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smeltr_core::event::{OpSample, Source};
    use uuid::Uuid;

    fn ev(ts: u64, payload: Payload) -> Event {
        Event {
            ts_mono_ns: ts,
            ts_wall_ns: ts,
            session_id: Uuid::nil(),
            source: Source::Mark,
            pid: None,
            seq: ts,
            payload,
        }
    }

    #[test]
    fn ingest_counts_events() {
        let mut s = UiState::default();
        s.ingest(&ev(
            0,
            Payload::Mark {
                label: "a".into(),
                fields: Default::default(),
            },
        ));
        s.ingest(&ev(
            1_000_000_000,
            Payload::Mark {
                label: "b".into(),
                fields: Default::default(),
            },
        ));
        assert_eq!(s.events_total, 2);
        assert_eq!(s.mlx_recent_marks.len(), 2);
    }

    #[test]
    fn metal_cb_lifecycle_tracks_in_flight() {
        let mut s = UiState::default();
        s.ingest(&ev(
            1,
            Payload::MetalCbCommitted {
                cb_id: 100,
                queue_id: 1,
                queue_depth: 5,
                label: None,
            },
        ));
        let q = s.metal_queues.get(&1).unwrap();
        assert_eq!(q.depth, 5);
        assert_eq!(q.in_flight.len(), 1);
        assert!(q.oldest_in_flight_cb.is_some());

        s.ingest(&ev(
            2,
            Payload::MetalCbCompleted {
                cb_id: 100,
                queue_id: 1,
                status: 4,
                error_code: None,
                error_domain: None,
                error_message: None,
                in_flight_ns: 1,
            },
        ));
        let q = s.metal_queues.get(&1).unwrap();
        assert_eq!(q.in_flight.len(), 0);
        assert!(q.oldest_in_flight_cb.is_none());
    }

    #[test]
    fn mlx_eval_depth_tracks_pairs() {
        let mut s = UiState::default();
        s.ingest(&ev(
            1,
            Payload::MlxEvalEntered {
                call_id: 1,
                array_count: 2,
                stream: "gpu".into(),
                module_stack: Vec::new(),
                stack_frames: vec![],
            },
        ));
        s.ingest(&ev(
            2,
            Payload::MlxEvalEntered {
                call_id: 2,
                array_count: 1,
                stream: "gpu".into(),
                module_stack: Vec::new(),
                stack_frames: vec![],
            },
        ));
        assert_eq!(s.mlx_eval_depth, 2);
        s.ingest(&ev(
            3,
            Payload::MlxEvalReturned {
                call_id: 1,
                duration_ns: 100,
                was_async: true,
            },
        ));
        assert_eq!(s.mlx_eval_depth, 1);
    }

    #[test]
    fn timeline_drops_old_buckets() {
        let mut s = UiState::default();
        for i in 0..120 {
            s.ingest(&ev(
                i * 1_000_000_000,
                Payload::Mark {
                    label: "x".into(),
                    fields: Default::default(),
                },
            ));
        }
        assert!(s.timeline_buckets.len() <= 61);
        assert!(s.timeline_buckets.back().unwrap().0 == 119);
    }

    /// #146: encoder GPU windows overlap on pipelined Apple GPUs, so a raw
    /// op sum can exceed the command buffer's own execution window. The
    /// batch analyzer rescales those ops; the live panel must too, or the
    /// TUI reports more GPU time than `smeltr breakdown` for the same run.
    #[test]
    fn hot_kernels_apply_the_serialization_clamp() {
        let mut s = UiState::default();
        // CB window: scheduled at 0, completed at 100 -> 100 ns.
        s.ingest(&ev(
            0,
            Payload::MetalCbScheduled {
                cb_id: 1,
                queue_id: 1,
            },
        ));
        s.ingest(&ev(
            100,
            Payload::MetalCbCompleted {
                cb_id: 1,
                queue_id: 1,
                status: 0,
                error_code: None,
                error_domain: None,
                error_message: None,
                in_flight_ns: 100,
            },
        ));
        // Ops claim 200 ns between them -- twice the window.
        s.ingest(&ev(
            101,
            Payload::MetalCbOps {
                cb_id: 1,
                ops: vec![
                    OpSample {
                        name: "a".into(),
                        gpu_ns: 150,
                        count: 1,
                        symbol: None,
                        apportioned_ns: None,
                    },
                    OpSample {
                        name: "b".into(),
                        gpu_ns: 50,
                        count: 1,
                        symbol: None,
                        apportioned_ns: None,
                    },
                ],
            },
        ));
        let total: u64 = s.top_hot_kernels(10).iter().map(|(_, ns, _)| ns).sum();
        assert_eq!(total, 100, "op sum must be clamped to the CB window");
    }

    #[test]
    fn hot_kernels_aggregates_by_name_sorted_by_gpu_ns() {
        let mut s = UiState::default();
        s.ingest(&ev(
            1,
            Payload::MetalCbOps {
                cb_id: 1,
                ops: vec![
                    OpSample {
                        name: "K_a".into(),
                        symbol: None,
                        gpu_ns: 100,
                        count: 1,
                        apportioned_ns: None,
                    },
                    OpSample {
                        name: "K_b".into(),
                        symbol: None,
                        gpu_ns: 500,
                        count: 2,
                        apportioned_ns: None,
                    },
                ],
            },
        ));
        s.ingest(&ev(
            2,
            Payload::MetalCbOps {
                cb_id: 2,
                ops: vec![OpSample {
                    name: "K_a".into(),
                    symbol: None,
                    gpu_ns: 50,
                    count: 1,
                    apportioned_ns: None,
                }],
            },
        ));
        let top = s.top_hot_kernels(5);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].0, "K_b");
        assert_eq!(top[0].1, 500);
        assert_eq!(top[0].2, 2);
        assert_eq!(top[1].0, "K_a");
        assert_eq!(top[1].1, 150);
        assert_eq!(top[1].2, 2);
    }

    #[test]
    fn kernels_with_equal_gpu_time_keep_one_order() {
        // Seen on a real run: two kernels at exactly 50 % each swapped
        // places from one frame to the next.
        let mut s = UiState::default();
        for name in ["K_b", "K_d", "K_a", "K_c"] {
            s.hot_kernels.push_back(HotKernelSample {
                ts_mono_ns: 1,
                name: name.into(),
                gpu_ns: 1000,
                count: 1,
            });
        }
        for _ in 0..50 {
            let names: Vec<String> = s.top_hot_kernels(4).into_iter().map(|k| k.0).collect();
            assert_eq!(names, ["K_a", "K_b", "K_c", "K_d"]);
        }
    }

    #[test]
    fn hot_kernels_drops_samples_outside_window() {
        let mut s = UiState::default();
        s.ingest(&ev(
            0,
            Payload::MetalCbOps {
                cb_id: 1,
                ops: vec![OpSample {
                    name: "old".into(),
                    symbol: None,
                    gpu_ns: 999,
                    count: 1,
                    apportioned_ns: None,
                }],
            },
        ));
        // 31s later — outside the 30s window, the old sample is evicted.
        s.ingest(&ev(
            31 * 1_000_000_000,
            Payload::MetalCbOps {
                cb_id: 2,
                ops: vec![OpSample {
                    name: "new".into(),
                    symbol: None,
                    gpu_ns: 10,
                    count: 1,
                    apportioned_ns: None,
                }],
            },
        ));
        let top = s.top_hot_kernels(5);
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].0, "new");
    }

    #[test]
    fn ingest_model_load_appends_sample() {
        let mut s = UiState::default();
        assert_eq!(s.model_loads.len(), 0);
        s.ingest(&ev(
            1_000_000_000,
            Payload::ModelLoad {
                path: "/models/gemma-2b/model.safetensors".into(),
                size_bytes: 2_147_483_648,
                t_start_ns: 1_000_000_000,
                t_end_ns: 1_500_000_000,
                sha8: Some("deadbeef".into()),
                framework: Some("safetensors".into()),
            },
        ));
        assert_eq!(s.model_loads.len(), 1);
        assert_eq!(s.model_loads[0].path, "/models/gemma-2b/model.safetensors");
        assert_eq!(s.model_loads[0].size_bytes, 2_147_483_648);
        assert_eq!(s.model_loads[0].sha8.as_deref(), Some("deadbeef"));
        assert_eq!(s.model_loads[0].framework.as_deref(), Some("safetensors"));
        // A second load appends.
        s.ingest(&ev(
            2_000_000_000,
            Payload::ModelLoad {
                path: "/models/other/model.safetensors".into(),
                size_bytes: 1_073_741_824,
                t_start_ns: 2_000_000_000,
                t_end_ns: 2_100_000_000,
                sha8: None,
                framework: None,
            },
        ));
        assert_eq!(s.model_loads.len(), 2);
    }

    #[test]
    fn ingest_model_unload_appends_sample() {
        let mut s = UiState::default();
        assert_eq!(s.model_unloads.len(), 0);
        s.ingest(&ev(
            2_000_000_000,
            Payload::ModelUnload {
                path: "/models/gemma-2b/model.safetensors".into(),
                t_ns: 2_000_000_000,
                sha8: Some("deadbeef".into()),
                tensor_count: None,
                unread_count: None,
                unread_keys: Vec::new(),
                requested_path: None,
            },
        ));
        assert_eq!(s.model_unloads.len(), 1);
        assert_eq!(
            s.model_unloads[0].path,
            "/models/gemma-2b/model.safetensors"
        );
        assert_eq!(s.model_unloads[0].t_ns, 2_000_000_000);
        assert_eq!(s.model_unloads[0].sha8.as_deref(), Some("deadbeef"));
        // A second unload appends.
        s.ingest(&ev(
            3_000_000_000,
            Payload::ModelUnload {
                path: "/models/other/model.safetensors".into(),
                t_ns: 3_000_000_000,
                sha8: None,
                tensor_count: None,
                unread_count: None,
                unread_keys: Vec::new(),
                requested_path: None,
            },
        ));
        assert_eq!(s.model_unloads.len(), 2);
    }

    #[test]
    fn ingest_gpu_mem_sample_appends() {
        let mut s = UiState::default();
        assert_eq!(s.gpu_mem_samples.len(), 0);
        s.ingest(&ev(
            100,
            Payload::MetalDeviceMemSample {
                allocated_bytes: 8_000_000_000,
                recommended_max_bytes: 17_000_000_000,
                at_event: "scope_enter".into(),
            },
        ));
        assert_eq!(s.gpu_mem_samples.len(), 1);
        assert_eq!(s.gpu_mem_samples[0].0, 100);
        assert_eq!(s.gpu_mem_samples[0].1, 8_000_000_000);
    }

    #[test]
    fn log_feed_ring_bounded() {
        let mut s = UiState::default();
        for i in 0..300 {
            s.ingest(&ev(
                i,
                Payload::OsLogLine {
                    ts_wall_ns: i,
                    subsystem: "x".into(),
                    category: "y".into(),
                    message: format!("m-{i}"),
                },
            ));
        }
        assert_eq!(s.log_feed.len(), 200);
    }

    #[test]
    fn rebuild_equals_incremental_ingest() {
        let evs: Vec<Event> = (0..50u64)
            .map(|i| {
                ev(
                    i * 1_000_000,
                    Payload::Mark {
                        label: format!("m{i}"),
                        fields: Default::default(),
                    },
                )
            })
            .collect();
        let mut incremental = UiState::default();
        for e in &evs {
            incremental.ingest(e);
        }
        let rebuilt = UiState::rebuild(&evs);
        // Compare observable aggregates (UiState is not PartialEq): log feed len +
        // last summary + events_total counter
        assert_eq!(rebuilt.log_feed.len(), incremental.log_feed.len());
        assert_eq!(
            rebuilt.log_feed.back().map(|e| e.summary.clone()),
            incremental.log_feed.back().map(|e| e.summary.clone())
        );
        assert_eq!(rebuilt.events_total, incremental.events_total);
    }
}
