//! `compare_sessions` tool: side-by-side stats of two sessions.

use crate::types::{resolve_session, ToolError};
use serde::{Deserialize, Serialize};
use smeltr_analyzer::diff::{
    diff_memory, diff_origins, diff_sessions, MemoryDelta, OpDelta, OriginDelta, ScopeAggregate,
    ScopeDelta,
};
use smeltr_core::event::{Event, Source};
use std::collections::HashMap;

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Params {
    pub session_a: String,
    pub session_b: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub a: SessionStats,
    pub b: SessionStats,
    pub delta: DeltaStats,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_deltas: Vec<ScopeDelta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub op_deltas: Vec<OpDelta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes_only_in_a: Vec<ScopeAggregate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes_only_in_b: Vec<ScopeAggregate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_deltas: Vec<MemoryDelta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origin_deltas: Vec<OriginDelta>,
    /// Set when the two sessions were measured differently (one recorded
    /// before smeltr 0.28.9, whose Metal GPU times read ~35 % low) — #270.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing_caveat: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SessionStats {
    pub session_id: String,
    pub event_count: usize,
    pub duration_ns: u64,
    pub source_counts: HashMap<String, usize>,
    pub root_cause_title: Option<String>,
    /// Set when op-timing sampling auto-disabled during the run (#165):
    /// this side's op deltas are partial over those spans. Same
    /// wording as `get_inference_breakdown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<String>,
    /// Set when this side's op times were mostly split between kernels by
    /// dispatch count (#314): its op-kind deltas can be artefacts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op_times_estimated: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DeltaStats {
    pub event_count_diff: i64,
    pub duration_diff_ns: i64,
    pub root_cause_match: bool,
}

pub fn run(params: Params) -> Result<Response, ToolError> {
    let (a, a_events, a_dir) = stats(&params.session_a)?;
    let (b, b_events, b_dir) = stats(&params.session_b)?;
    let meta = |d: &std::path::Path| smeltr_core::reader::read_metadata(d).ok();
    let timing_caveat = match (meta(&a_dir), meta(&b_dir)) {
        (Some(ma), Some(mb)) => smeltr_analyzer::diff::timing_caveat(&ma, &mb),
        _ => None,
    };
    let event_count_diff = b.event_count as i64 - a.event_count as i64;
    let duration_diff_ns = b.duration_ns as i64 - a.duration_ns as i64;
    let root_cause_match = a.root_cause_title == b.root_cause_title;
    let diff = diff_sessions(&a_events, &b_events);
    let memory_deltas = diff_memory(&a_events, &b_events);
    let origin_deltas = diff_origins(&a_events, &b_events);
    Ok(Response {
        a,
        b,
        delta: DeltaStats {
            event_count_diff,
            duration_diff_ns,
            root_cause_match,
        },
        scope_deltas: diff.scope_deltas,
        op_deltas: diff.op_deltas,
        scopes_only_in_a: diff.scopes_only_in_a,
        scopes_only_in_b: diff.scopes_only_in_b,
        memory_deltas,
        origin_deltas,
        timing_caveat,
    })
}

type Loaded = (SessionStats, std::sync::Arc<Vec<Event>>, std::path::PathBuf);

fn stats(arg: &str) -> Result<Loaded, ToolError> {
    let dir = resolve_session(arg)?;
    let events = crate::session_cache::events(&dir)?;
    let stats = stats_from_events(&dir, &events);
    Ok((stats, events, dir))
}

fn stats_from_events(dir: &std::path::Path, events: &[Event]) -> SessionStats {
    let duration_ns = smeltr_core::event::time_span_ns(events);
    let mut counts: HashMap<String, usize> = HashMap::new();
    for ev in events {
        *counts.entry(source_str(&ev.source).into()).or_insert(0) += 1;
    }
    let report = smeltr_analyzer::analyze_session(dir, events);
    let root_cause_title = report.root_cause().map(|f| f.title.clone());
    SessionStats {
        session_id: dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_string(),
        event_count: events.len(),
        duration_ns,
        source_counts: counts,
        root_cause_title,
        degraded: smeltr_analyzer::degraded_advice(
            smeltr_analyzer::diff::sampling_disable_episodes(events),
        ),
        op_times_estimated: smeltr_analyzer::apportioned_advice(events),
    }
}

fn source_str(s: &Source) -> &'static str {
    match s {
        Source::Mark => "Mark",
        Source::System => "System",
        Source::IoReport => "IoReport",
        Source::Vm => "Vm",
        Source::Proc => "Proc",
        Source::OsLog => "OsLog",
        Source::Thermal => "Thermal",
        Source::MachExc => "MachExc",
        Source::CrashReport => "CrashReport",
        Source::MetalHook => "MetalHook",
        Source::PythonSidecar => "PythonSidecar",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smeltr_core::event::{Event, OpSample, Payload};
    use smeltr_core::session::{SessionId, SessionMetadata};
    use smeltr_core::writer::SessionWriter;
    use uuid::Uuid;

    fn make_session(label: &str) -> SessionId {
        let id = SessionId::new();
        let meta = SessionMetadata::now_starting(id);
        let mut w = SessionWriter::create(meta).unwrap();
        w.write_event(&Event {
            ts_mono_ns: 1_000_000_000,
            ts_wall_ns: 0,
            session_id: Uuid::nil(),
            source: Source::Mark,
            pid: None,
            seq: 1,
            payload: Payload::Mark {
                label: label.into(),
                fields: Default::default(),
            },
        })
        .unwrap();
        w.finalize(Some(0), "x".into()).unwrap();
        id
    }

    #[test]
    #[serial_test::serial]
    fn compares_two_sessions() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let a = make_session("a");
        let b = make_session("b");
        let resp = run(Params {
            session_a: a.short(),
            session_b: b.short(),
        })
        .unwrap();
        assert!(resp.a.event_count >= 1);
        assert!(resp.b.event_count >= 1);
        assert!(resp.delta.root_cause_match); // Both have no root cause -> match.
    }

    fn ev(seq: u64, ts: u64, source: Source, payload: Payload) -> Event {
        Event {
            ts_mono_ns: ts,
            ts_wall_ns: ts,
            session_id: Uuid::nil(),
            source,
            pid: None,
            seq,
            payload,
        }
    }

    fn write_session_with_scope(qualname: &str, in_flight_ns: u64, op_gpu_ns: u64) -> SessionId {
        let id = SessionId::new();
        let meta = SessionMetadata::now_starting(id);
        let mut w = SessionWriter::create(meta).unwrap();
        let evs = vec![
            ev(
                1,
                1,
                Source::PythonSidecar,
                Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: qualname.into(),
                    class_name: "Scope".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
            ),
            ev(
                2,
                10,
                Source::PythonSidecar,
                Payload::MlxEvalEntered {
                    call_id: 1,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1],
                    stack_frames: vec![],
                },
            ),
            ev(
                3,
                20,
                Source::MetalHook,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
            ),
            ev(
                4,
                30,
                Source::MetalHook,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns,
                },
            ),
            ev(
                5,
                31,
                Source::MetalHook,
                Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![OpSample {
                        name: "K_abcd_64x64x1".into(),
                        symbol: Some("gemm_t_n_bf16_64".into()),
                        gpu_ns: op_gpu_ns,
                        count: 1,
                        apportioned_ns: None,
                    }],
                },
            ),
            ev(
                6,
                40,
                Source::PythonSidecar,
                Payload::MlxEvalReturned {
                    call_id: 1,
                    duration_ns: 30,
                    was_async: false,
                },
            ),
            ev(
                7,
                50,
                Source::PythonSidecar,
                Payload::ModuleReturned { module_call_id: 1 },
            ),
        ];
        for e in &evs {
            w.write_event(e).unwrap();
        }
        w.finalize(Some(0), "x".into()).unwrap();
        id
    }

    #[test]
    #[serial_test::serial]
    fn compare_includes_scope_deltas() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        std::env::remove_var("SMELTR_SESSION_NAME");
        let a = write_session_with_scope("denoise.pass:cond", 1_000, 800);
        let b = write_session_with_scope("denoise.pass:cond", 500, 400);

        let resp = run(Params {
            session_a: a.short(),
            session_b: b.short(),
        })
        .unwrap();

        let scope = resp
            .scope_deltas
            .iter()
            .find(|s| s.qualname == "denoise.pass:cond")
            .expect("scope present");
        assert!(scope.delta_ns < 0, "B is faster than A");
        // Window gpu = sum of op times (#136), not the CB's in_flight_ns.
        assert_eq!(scope.a_gpu_ns, 800);
        assert_eq!(scope.b_gpu_ns, 400);
    }

    #[test]
    #[serial_test::serial]
    fn compare_includes_op_deltas() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        std::env::remove_var("SMELTR_SESSION_NAME");
        let a = write_session_with_scope("scope", 1_000, 800);
        let b = write_session_with_scope("scope", 500, 400);

        let resp = run(Params {
            session_a: a.short(),
            session_b: b.short(),
        })
        .unwrap();

        let mm = resp
            .op_deltas
            .iter()
            .find(|o| o.kind == "Matmul")
            .expect("Matmul present");
        assert_eq!(mm.a_gpu_ns, 800);
        assert_eq!(mm.b_gpu_ns, 400);
    }

    #[test]
    #[serial_test::serial]
    fn compare_handles_only_in_a_scopes() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        std::env::remove_var("SMELTR_SESSION_NAME");
        let a = write_session_with_scope("denoise.pass:uncond", 5_000, 4_000);
        let b = write_session_with_scope("denoise.pass:dpo_warmup", 5_000, 4_000);

        let resp = run(Params {
            session_a: a.short(),
            session_b: b.short(),
        })
        .unwrap();

        assert!(resp
            .scopes_only_in_a
            .iter()
            .any(|s| s.qualname == "denoise.pass:uncond"));
        assert!(resp
            .scopes_only_in_b
            .iter()
            .any(|s| s.qualname == "denoise.pass:dpo_warmup"));
    }

    #[test]
    #[serial_test::serial]
    fn compare_backward_compat_existing_fields_still_populated() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        std::env::remove_var("SMELTR_SESSION_NAME");
        let a = write_session_with_scope("scope", 1_000, 800);
        let b = write_session_with_scope("scope", 1_000, 800);

        let resp = run(Params {
            session_a: a.short(),
            session_b: b.short(),
        })
        .unwrap();

        assert!(!resp.a.session_id.is_empty());
        assert!(!resp.b.session_id.is_empty());
        assert!(resp.delta.event_count_diff.abs() <= 1);
    }

    #[test]
    #[serial_test::serial]
    fn compare_includes_memory_deltas() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        std::env::remove_var("SMELTR_SESSION_NAME");

        let mk = |peak: u64| -> SessionId {
            let id = SessionId::new();
            let meta = SessionMetadata::now_starting(id);
            let mut w = SessionWriter::create(meta).unwrap();
            let evs = vec![
                ev(
                    1,
                    1,
                    Source::PythonSidecar,
                    Payload::ModuleEntered {
                        module_call_id: 1,
                        module_def_id: 0,
                        qualname: "denoise.pass:cond".into(),
                        class_name: "Scope".into(),
                        parent_call_id: None,
                        depth: 0,
                        fields: Default::default(),
                    },
                ),
                ev(
                    2,
                    2,
                    Source::MetalHook,
                    Payload::MetalDeviceMemSample {
                        allocated_bytes: peak,
                        recommended_max_bytes: 16_000_000_000,
                        at_event: "cb_committed".into(),
                    },
                ),
                ev(
                    3,
                    3,
                    Source::PythonSidecar,
                    Payload::ModuleReturned { module_call_id: 1 },
                ),
            ];
            for e in &evs {
                w.write_event(e).unwrap();
            }
            w.finalize(Some(0), "ok".into()).unwrap();
            id
        };

        let a = mk(2_000_000_000);
        let b = mk(1_000_000_000);
        let resp = run(Params {
            session_a: a.short(),
            session_b: b.short(),
        })
        .unwrap();

        let mem = resp
            .memory_deltas
            .iter()
            .find(|m| m.qualname == "denoise.pass:cond")
            .expect("memory delta present");
        assert!(mem.delta_bytes < 0, "B uses less memory");
        assert_eq!(mem.a_peak_bytes, 2_000_000_000);
        assert_eq!(mem.b_peak_bytes, 1_000_000_000);
    }

    #[test]
    #[serial_test::serial]
    fn compare_includes_origin_deltas() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        std::env::remove_var("SMELTR_SESSION_NAME");

        let mk = |gpu: u64| -> SessionId {
            let id = SessionId::new();
            let meta = SessionMetadata::now_starting(id);
            let mut w = SessionWriter::create(meta).unwrap();
            let evs = vec![
                ev(
                    1,
                    10,
                    Source::PythonSidecar,
                    Payload::MlxEvalEntered {
                        call_id: 1,
                        array_count: 1,
                        stream: "gpu".into(),
                        module_stack: vec![],
                        stack_frames: vec![smeltr_core::event::StackFrame {
                            filename: "/work/attention.py".into(),
                            lineno: 127,
                            funcname: "f".into(),
                        }],
                    },
                ),
                // The lifecycle the hook emits before the ops: origins keys on
                // the commit (#243).
                ev(
                    100,
                    14,
                    Source::MetalHook,
                    Payload::MetalCbCommitted {
                        cb_id: 9,
                        queue_id: 1,
                        queue_depth: 1,
                        label: None,
                    },
                ),
                ev(
                    101,
                    15,
                    Source::MetalHook,
                    Payload::MetalCbCompleted {
                        cb_id: 9,
                        queue_id: 1,
                        status: 4,
                        error_code: None,
                        error_domain: None,
                        error_message: None,
                        in_flight_ns: 1,
                    },
                ),
                ev(
                    2,
                    15,
                    Source::MetalHook,
                    Payload::MetalCbOps {
                        cb_id: 9,
                        ops: vec![OpSample {
                            name: "K_x".into(),
                            symbol: Some("gemm_bf16".into()),
                            gpu_ns: gpu,
                            count: 1,
                            apportioned_ns: None,
                        }],
                    },
                ),
                ev(
                    3,
                    20,
                    Source::PythonSidecar,
                    Payload::MlxEvalReturned {
                        call_id: 1,
                        duration_ns: 10,
                        was_async: false,
                    },
                ),
            ];
            for e in &evs {
                w.write_event(e).unwrap();
            }
            w.finalize(Some(0), "ok".into()).unwrap();
            id
        };

        let a = mk(2_000_000_000);
        let b = mk(1_000_000_000);
        let resp = run(Params {
            session_a: a.short(),
            session_b: b.short(),
        })
        .unwrap();

        let origin = resp
            .origin_deltas
            .iter()
            .find(|o| o.kind == "Matmul" && o.file_line == "attention.py:127")
            .expect("origin delta present");
        assert!(origin.delta_ns < 0);
        assert_eq!(origin.a_gpu_ns, 2_000_000_000);
        assert_eq!(origin.b_gpu_ns, 1_000_000_000);
    }

    /// A recorded run (the fixture's pid) that crashed, with its report in
    /// the test DiagnosticReports directory.
    fn crashed_run(reports: &std::path::Path) -> String {
        let id = SessionId::new();
        let mut meta = SessionMetadata::now_starting(id);
        meta.kind = smeltr_core::session::SessionKind::Scoped {
            pid: 11672,
            argv: vec!["python".into()],
        };
        drop(SessionWriter::create(meta).unwrap());
        std::fs::write(
            reports.join("python-2026-07-16.ips"),
            include_str!(
                "../../../smeltr-probes-crash-reports/tests/fixtures/sample_multiline.ips"
            ),
        )
        .unwrap();
        id.short()
    }

    /// #242: `root_cause_title` / `root_cause_match` must see the joined
    /// crash report, like `get_session_summary`.
    #[test]
    #[serial_test::serial]
    fn root_cause_includes_the_joined_crash_report() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let reports = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_DIAGNOSTIC_REPORTS_DIR", reports.path());
        let crashed = crashed_run(reports.path());
        let resp = run(Params {
            session_a: crashed.clone(),
            session_b: crashed,
        });
        std::env::remove_var("SMELTR_DIAGNOSTIC_REPORTS_DIR");
        let title = resp.unwrap().a.root_cause_title;
        assert!(
            title
                .as_deref()
                .is_some_and(|t| t.starts_with("Recorded process crashed")),
            "got {title:?}"
        );
    }

    /// #165 parity (#243): `smeltr compare` banners each degraded side;
    /// the tool did not, so phantom deltas passed as regressions.
    #[test]
    #[serial_test::serial]
    fn degraded_side_is_flagged() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let degraded = crate::test_util::sampling_disabled_session();
        let clean = SessionId::new();
        SessionWriter::create(SessionMetadata::now_starting(clean))
            .unwrap()
            .finalize(Some(0), "ok".into())
            .unwrap();
        let resp = run(Params {
            session_a: clean.short(),
            session_b: degraded,
        })
        .unwrap();
        assert_eq!(resp.a.degraded, None);
        crate::test_util::assert_degraded(resp.b.degraded);
    }

    /// #314: op-kind deltas between estimated splits can be artefacts.
    #[test]
    #[serial_test::serial]
    fn apportioned_side_is_flagged() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let estimated = crate::test_util::apportioned_session();
        let clean = SessionId::new();
        SessionWriter::create(SessionMetadata::now_starting(clean))
            .unwrap()
            .finalize(Some(0), "ok".into())
            .unwrap();
        let resp = run(Params {
            session_a: clean.short(),
            session_b: estimated,
        })
        .unwrap();
        assert_eq!(resp.a.op_times_estimated, None);
        crate::test_util::assert_apportioned(resp.b.op_times_estimated);
    }
}
