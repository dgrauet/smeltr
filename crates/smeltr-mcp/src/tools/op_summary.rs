//! `get_op_summary` MCP tool: flat cross-module aggregation of GPU ops.

use crate::session_cache::events as read_events;
use crate::types::{bounded_count, resolve_session, ToolError};
use serde::{Deserialize, Serialize};
use smeltr_analyzer::compute_breakdown;

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema, Default)]
pub struct Params {
    pub session: String,
    /// Max rows returned (default 20, like `smeltr breakdown --ops-flat`; 1..=200).
    pub top_n: Option<u32>,
    /// Aggregate by `"name"` (default) or `"kind"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OpSummary {
    /// The op's identity: kernel symbol when resolved, else the hook's
    /// `K_<pso>_<grid>` name (#265: `K_` names used to collide).
    pub name: String,
    pub gpu_ns: u64,
    pub count: u64,
    pub pct: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Part of `gpu_ns` split across kernels by dispatch count rather than
    /// measured (#314). Absent when fully measured or unknown.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub apportioned_ns: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub ops: Vec<OpSummary>,
    /// Set when op-timing sampling auto-disabled during the run (#165):
    /// the per-op `gpu_ns` below are incomplete over those spans. Same
    /// wording as the CLI and `get_inference_breakdown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<String>,
    /// Set when a large share of op time was split between kernels by
    /// dispatch count rather than measured (#314): per-kernel and per-kind
    /// shares can then be off by an order of magnitude. Same wording as the
    /// CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op_times_estimated: Option<String>,
}

pub fn run(params: Params) -> Result<Response, ToolError> {
    let group_by = match params.group_by.as_deref() {
        None | Some("name") => smeltr_analyzer::OpGroupBy::Name,
        Some("kind") => smeltr_analyzer::OpGroupBy::Kind,
        Some(other) => {
            return Err(ToolError::BadArgs(format!(
                "group_by must be \"name\" or \"kind\", got {other:?}"
            )))
        }
    };
    // Same default as `smeltr breakdown --ops-flat --top` (#243).
    let top = bounded_count("top_n", params.top_n, 20, 200)? as usize;

    let dir = resolve_session(&params.session)?;
    let events = read_events(&dir)?;
    let degraded =
        smeltr_analyzer::degraded_advice(smeltr_analyzer::diff::sampling_disable_episodes(&events));
    let op_times_estimated = smeltr_analyzer::apportioned_advice(&events);
    let root = compute_breakdown(events.iter().cloned())
        .map_err(|e| ToolError::BadArgs(format!("breakdown: {e}")))?;

    let rows = smeltr_analyzer::aggregate_ops_flat(&root, group_by);
    let total: u64 = rows.iter().map(|r| r.gpu_ns).sum::<u64>().max(1);
    let mut ops: Vec<OpSummary> = rows
        .into_iter()
        .map(|r| OpSummary {
            name: r.key,
            gpu_ns: r.gpu_ns,
            count: r.count,
            pct: (r.gpu_ns as f64 / total as f64) * 100.0,
            symbol: r.symbol,
            kind: r.kind,
            apportioned_ns: r.apportioned_ns,
        })
        .collect();
    ops.truncate(top);
    Ok(Response {
        ops,
        degraded,
        op_times_estimated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use smeltr_core::event::{Event, Payload, Source};
    use smeltr_core::session::{SessionId, SessionMetadata};
    use smeltr_core::writer::SessionWriter;
    use uuid::Uuid;

    #[test]
    #[serial_test::serial]
    fn returns_sorted_ops() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let id = SessionId::new();
        let meta = SessionMetadata::now_starting(id);
        let mut w = SessionWriter::create(meta).unwrap();
        let evs: Vec<Event> = vec![
            Event {
                ts_mono_ns: 1,
                ts_wall_ns: 1,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 1,
                payload: Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "A".into(),
                    class_name: "A".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
            },
            Event {
                ts_mono_ns: 10,
                ts_wall_ns: 10,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 2,
                payload: Payload::MlxEvalEntered {
                    call_id: 1,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1],
                    stack_frames: vec![],
                },
            },
            Event {
                ts_mono_ns: 20,
                ts_wall_ns: 20,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 3,
                payload: Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
            },
            Event {
                ts_mono_ns: 30,
                ts_wall_ns: 30,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 4,
                payload: Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 200,
                },
            },
            Event {
                ts_mono_ns: 31,
                ts_wall_ns: 31,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 5,
                payload: Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![
                        smeltr_core::event::OpSample {
                            name: "Matmul".into(),
                            symbol: None,
                            gpu_ns: 150,
                            count: 1,
                            apportioned_ns: None,
                        },
                        smeltr_core::event::OpSample {
                            name: "Softmax".into(),
                            symbol: None,
                            gpu_ns: 50,
                            count: 2,
                            apportioned_ns: None,
                        },
                    ],
                },
            },
            Event {
                ts_mono_ns: 40,
                ts_wall_ns: 40,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 6,
                payload: Payload::MlxEvalReturned {
                    call_id: 1,
                    duration_ns: 30,
                    was_async: false,
                },
            },
            Event {
                ts_mono_ns: 50,
                ts_wall_ns: 50,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 7,
                payload: Payload::ModuleReturned { module_call_id: 1 },
            },
        ];
        for e in &evs {
            w.write_event(e).unwrap();
        }
        w.finalize(Some(0), "x".into()).unwrap();

        let resp = run(Params {
            session: id.short(),
            top_n: None,
            group_by: None,
        })
        .unwrap();
        assert_eq!(resp.ops.len(), 2);
        assert_eq!(resp.ops[0].name, "Matmul"); // gpu_ns 150 > 50, sorted desc
        assert_eq!(resp.ops[0].count, 1);
        assert_eq!(resp.ops[1].name, "Softmax");
        assert!(resp.ops[0].pct > resp.ops[1].pct);
    }

    #[test]
    #[serial_test::serial]
    fn group_by_kind_collapses_matmuls() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let id = SessionId::new();
        let meta = SessionMetadata::now_starting(id);
        let mut w = SessionWriter::create(meta).unwrap();
        // Two distinct op names with gemm_* symbols → both resolve to Matmul kind.
        let evs: Vec<Event> = vec![
            Event {
                ts_mono_ns: 1,
                ts_wall_ns: 1,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 1,
                payload: Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "A".into(),
                    class_name: "A".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
            },
            Event {
                ts_mono_ns: 10,
                ts_wall_ns: 10,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 2,
                payload: Payload::MlxEvalEntered {
                    call_id: 1,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1],
                    stack_frames: vec![],
                },
            },
            Event {
                ts_mono_ns: 20,
                ts_wall_ns: 20,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 3,
                payload: Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
            },
            Event {
                ts_mono_ns: 30,
                ts_wall_ns: 30,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 4,
                payload: Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 200,
                },
            },
            Event {
                ts_mono_ns: 31,
                ts_wall_ns: 31,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 5,
                payload: Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![
                        smeltr_core::event::OpSample {
                            name: "K_gemm_1".into(),
                            symbol: Some("gemm_nn_batchedstrided_128x128x8_2stage".into()),
                            gpu_ns: 100,
                            count: 1,
                            apportioned_ns: None,
                        },
                        smeltr_core::event::OpSample {
                            name: "K_gemm_2".into(),
                            symbol: Some("gemm_tn_batchedstrided_128x64x8_2stage".into()),
                            gpu_ns: 80,
                            count: 1,
                            apportioned_ns: None,
                        },
                    ],
                },
            },
            Event {
                ts_mono_ns: 40,
                ts_wall_ns: 40,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 6,
                payload: Payload::MlxEvalReturned {
                    call_id: 1,
                    duration_ns: 30,
                    was_async: false,
                },
            },
            Event {
                ts_mono_ns: 50,
                ts_wall_ns: 50,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 7,
                payload: Payload::ModuleReturned { module_call_id: 1 },
            },
        ];
        for e in &evs {
            w.write_event(e).unwrap();
        }
        w.finalize(Some(0), "x".into()).unwrap();

        let resp = run(Params {
            session: id.short(),
            group_by: Some("kind".into()),
            top_n: None,
        })
        .unwrap();
        // Both gemm ops collapse into a single "Matmul" kind row.
        assert!(
            resp.ops.iter().any(|o| o.name == "Matmul"),
            "expected a Matmul row; got {:?}",
            resp.ops.iter().map(|o| &o.name).collect::<Vec<_>>()
        );
        let matmul = resp.ops.iter().find(|o| o.name == "Matmul").unwrap();
        // Kind mode: no representative symbol.
        assert!(matmul.symbol.is_none());
    }

    /// #271: every count argument is bounded; 0 is refused, not served.
    #[test]
    #[serial_test::serial]
    fn out_of_range_top_n_is_bad_args() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        for top_n in [0, 201, u32::MAX] {
            let r = run(Params {
                session: "deadbeef".into(),
                group_by: None,
                top_n: Some(top_n),
            });
            assert!(
                matches!(&r, Err(ToolError::BadArgs(m)) if m.contains("200")),
                "top_n {top_n}: {r:?}"
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn unknown_group_by_is_bad_args() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let r = run(Params {
            session: "x".into(),
            group_by: Some("nope".into()),
            top_n: None,
        });
        assert!(matches!(r, Err(ToolError::BadArgs(_))));
    }

    #[test]
    #[serial_test::serial]
    fn op_with_symbol_gets_kind_resolved() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let id = SessionId::new();
        let meta = SessionMetadata::now_starting(id);
        let mut w = SessionWriter::create(meta).unwrap();
        let evs: Vec<Event> = vec![
            Event {
                ts_mono_ns: 1,
                ts_wall_ns: 1,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 1,
                payload: Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "A".into(),
                    class_name: "A".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
            },
            Event {
                ts_mono_ns: 10,
                ts_wall_ns: 10,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 2,
                payload: Payload::MlxEvalEntered {
                    call_id: 1,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1],
                    stack_frames: vec![],
                },
            },
            Event {
                ts_mono_ns: 20,
                ts_wall_ns: 20,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 3,
                payload: Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
            },
            Event {
                ts_mono_ns: 30,
                ts_wall_ns: 30,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 4,
                payload: Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 200,
                },
            },
            Event {
                ts_mono_ns: 31,
                ts_wall_ns: 31,
                session_id: Uuid::nil(),
                source: Source::MetalHook,
                pid: None,
                seq: 5,
                payload: Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![smeltr_core::event::OpSample {
                        name: "K_attn_1".into(),
                        symbol: Some("sdpa_vector_2pass_1_float16_64".into()),
                        gpu_ns: 200,
                        count: 1,
                        apportioned_ns: None,
                    }],
                },
            },
            Event {
                ts_mono_ns: 40,
                ts_wall_ns: 40,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 6,
                payload: Payload::MlxEvalReturned {
                    call_id: 1,
                    duration_ns: 30,
                    was_async: false,
                },
            },
            Event {
                ts_mono_ns: 50,
                ts_wall_ns: 50,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 7,
                payload: Payload::ModuleReturned { module_call_id: 1 },
            },
        ];
        for e in &evs {
            w.write_event(e).unwrap();
        }
        w.finalize(Some(0), "x".into()).unwrap();

        let resp = run(Params {
            session: id.short(),
            top_n: None,
            group_by: None,
        })
        .unwrap();
        let row = resp
            .ops
            .iter()
            .find(|r| r.name == "sdpa_vector_2pass_1_float16_64")
            .expect("row present");
        assert_eq!(
            row.symbol.as_deref(),
            Some("sdpa_vector_2pass_1_float16_64")
        );
        assert_eq!(row.kind.as_deref(), Some("ScaledDotProductAttention"));
    }

    /// #165 parity (#243): the CLI's `--ops-flat` warns; the tool did not.
    #[test]
    #[serial_test::serial]
    fn sampling_disabled_session_surfaces_degraded_notice() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let session = crate::test_util::sampling_disabled_session();
        let resp = run(Params {
            session,
            ..Default::default()
        })
        .unwrap();
        crate::test_util::assert_degraded(resp.degraded);
    }

    /// #314: per-kernel times split by dispatch count must say so, per row
    /// and for the session.
    #[test]
    #[serial_test::serial]
    fn apportioned_session_is_flagged() {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let session = crate::test_util::apportioned_session();
        let resp = run(Params {
            session,
            ..Default::default()
        })
        .unwrap();
        crate::test_util::assert_apportioned(resp.op_times_estimated);
        assert!(resp
            .ops
            .iter()
            .all(|r| r.apportioned_ns == r.gpu_ns && r.gpu_ns > 0));
    }

    /// #243: same default row cap as `smeltr breakdown --ops-flat` (20).
    #[test]
    #[serial_test::serial]
    fn default_row_cap_matches_the_cli() {
        use smeltr_core::event::{Event, OpSample, Payload, Source};
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("SMELTR_HOME", home.path());
        let id = smeltr_core::session::SessionId::new();
        let mut w = smeltr_core::writer::SessionWriter::create(
            smeltr_core::session::SessionMetadata::now_starting(id),
        )
        .unwrap();
        let ev = |seq: u64, payload: Payload| Event {
            ts_mono_ns: seq,
            ts_wall_ns: seq,
            session_id: uuid::Uuid::nil(),
            source: Source::MetalHook,
            pid: None,
            seq,
            payload,
        };
        w.write_event(&ev(
            1,
            Payload::MetalCbCommitted {
                cb_id: 1,
                queue_id: 1,
                queue_depth: 1,
                label: None,
            },
        ))
        .unwrap();
        w.write_event(&ev(
            2,
            Payload::MetalCbCompleted {
                cb_id: 1,
                queue_id: 1,
                status: 4,
                error_code: None,
                error_domain: None,
                error_message: None,
                in_flight_ns: 1,
            },
        ))
        .unwrap();
        let ops = (0..15)
            .map(|i| OpSample {
                name: format!("K_{i}"),
                symbol: None,
                gpu_ns: 100 + i,
                count: 1,
                apportioned_ns: None,
            })
            .collect();
        w.write_event(&ev(3, Payload::MetalCbOps { cb_id: 1, ops }))
            .unwrap();
        w.finalize(Some(0), "ok".into()).unwrap();

        let resp = run(Params {
            session: id.short(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(resp.ops.len(), 15);
    }
}
