//! Module-level GPU breakdown computed from a session's events.

use serde::{Deserialize, Serialize};
use smeltr_core::event::{Event, OpSample, Payload};
use smeltr_core::fmt::truncate;
use std::collections::HashMap;

/// Reserved qualname for time not attributable to any module call.
pub const UNSCOPED: &str = "<unscoped>";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct OpAttribution {
    /// The op's identity: its kernel symbol when the hook resolved one, else
    /// the hook's `K_<pso>_<grid>` name (see [`op_key`]).
    pub name: String,
    pub gpu_ns: u64,
    pub count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Part of `gpu_ns` split across kernels by dispatch count rather than
    /// measured (#314). 0 also for sessions recorded before the hook
    /// reported it; [`ApportionedOps::detect`] tells the two apart.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub apportioned_ns: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModuleBreakdown {
    pub qualname: String,
    pub class_name: String,
    pub calls: u64,
    pub gpu_ns_self: u64,
    pub gpu_ns_subtree: u64,
    pub eval_count: u64,
    pub cb_count: u64,
    pub children: Vec<ModuleBreakdown>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<OpAttribution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<Diagnostics>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fields: std::collections::BTreeMap<String, smeltr_core::event::FieldValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Diagnostics {
    pub unscoped_gpu_ns: u64,
    pub unmatched_cb_count: u64,
    pub malformed_returns: u64,
    #[serde(default)]
    pub ops_cbs_without_samples: u64,
    /// CBs attributed via the #131 scope-window fallback (no eval window
    /// contained their commit).
    #[serde(default)]
    pub cbs_scope_attributed: u64,
    /// CBs whose op times were rescaled to their serialization-clamped
    /// window (#146: pipelined encoders over-measure).
    #[serde(default)]
    pub cbs_op_time_clamped: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum BreakdownError {
    #[error("session contains no events")]
    EmptySession,
}

/// Aggregation bucket for ops keyed by [`op_key`].
#[derive(Default, Clone)]
struct OpAgg {
    gpu_ns: u64,
    count: u64,
    apportioned_ns: u64,
    symbol: Option<String>,
}

impl OpAgg {
    fn add(&mut self, op: &OpSample) {
        self.merge(OpAgg {
            gpu_ns: op.gpu_ns,
            count: op.count as u64,
            apportioned_ns: op.apportioned_ns.unwrap_or(0),
            symbol: op.symbol.clone(),
        });
    }

    fn merge(&mut self, other: OpAgg) {
        self.gpu_ns += other.gpu_ns;
        self.count += other.count;
        self.apportioned_ns += other.apportioned_ns;
        if self.symbol.is_none() {
            self.symbol = other.symbol;
        }
    }

    fn into_attribution(self, name: String) -> OpAttribution {
        let kind = self
            .symbol
            .as_deref()
            .and_then(crate::op_kinds::resolve_kind)
            .map(str::to_string);
        OpAttribution {
            name,
            gpu_ns: self.gpu_ns,
            count: self.count,
            symbol: self.symbol,
            kind,
            apportioned_ns: self.apportioned_ns,
        }
    }
}

#[derive(Default)]
struct CallNode {
    qualname: String,
    class_name: String,
    parent: Option<u64>,
    children: Vec<u64>,
    gpu_ns_self: u64,
    eval_count: u64,
    cb_count: u64,
    ops_buf: HashMap<String, OpAgg>,
    fields: std::collections::BTreeMap<String, smeltr_core::event::FieldValue>,
}

/// One completed Metal command buffer with the ops sampled for that
/// lifetime, if any.
pub struct CompletedCb {
    pub commit_ts: u64,
    /// Wall time the CB spent in flight. Only a meaningful GPU figure when
    /// op sampling was off for the whole session — pipelined CBs overlap, so
    /// summing it across CBs over-counts by roughly the queue depth.
    pub in_flight_ns: u64,
    pub ops: Option<Vec<OpSample>>,
}

pub struct CompletedCbs {
    /// In completion order.
    pub completed: Vec<CompletedCb>,
    /// Whether any `MetalCbOps` event appeared at all. When it did, a CB
    /// without ops contributed no GPU work (blit, host copy, empty CB)
    /// rather than an unknown amount.
    pub seen_any_cb_ops: bool,
}

/// Pair `MetalCbCommitted`/`MetalCbCompleted` and attach each `MetalCbOps`
/// to the completion it belongs to.
///
/// Chronologically, never through a session-wide `cb_id` index: `cb_id` is
/// the command buffer *pointer* and Metal recycles those allocations, so one
/// id spans many lifetimes. Indexing by id attributed the last lifetime's
/// ops to every completion sharing the pointer, multiplying op time ~29x on
/// a real run (#127). The hook emits `CbOps` immediately after the matching
/// `CbCompleted`, which is what makes the chronological pairing exact.
/// An op's identity: its kernel symbol when the hook resolved one, else the
/// hook's `K_…` name (#265). The name is not an identity: it came from 16
/// bits of a 256-byte-aligned pipeline-state pointer, so different kernels
/// shared it (a float32 copy and an add on a real run) and aggregating by it
/// merged them under whichever symbol came first.
pub fn op_key(op: &OpSample) -> String {
    op.symbol.clone().unwrap_or_else(|| op.name.clone())
}

/// Heaviest first, ties by name. The ops come out of a `HashMap`, so without
/// the tie-break equal times (common: encoder time is split pro rata) kept
/// that map's per-process order, and `--top-ops` kept a different op from
/// one run to the next (#310).
fn sort_ops(ops: &mut [OpAttribution]) {
    ops.sort_by(|a, b| b.gpu_ns.cmp(&a.gpu_ns).then_with(|| a.name.cmp(&b.name)));
}

pub fn completed_command_buffers(events: &[Event]) -> CompletedCbs {
    pair_command_buffers(events, None)
}

/// [`completed_command_buffers`] with every op time rescaled by the #146
/// clamp, for consumers that only borrow the events (breakdown clamps its
/// own copy in place first). Without it, the lazy-eval rule and origins
/// summed raw op times that exceed wall clock on pipelined runs.
pub fn clamped_command_buffers(events: &[Event]) -> CompletedCbs {
    let scales = crate::op_clamp::compute_op_time_scales(events);
    pair_command_buffers(events, Some(&scales))
}

fn pair_command_buffers(
    events: &[Event],
    scales: Option<&crate::op_clamp::OpTimeScales>,
) -> CompletedCbs {
    let mut cb_commit_ts: HashMap<u64, u64> = HashMap::new();
    let mut completed: Vec<CompletedCb> = Vec::new();
    let mut last_completed_idx: HashMap<u64, usize> = HashMap::new();
    let mut seen_any_cb_ops = false;
    for ev in events {
        match &ev.payload {
            Payload::MetalCbCommitted { cb_id, .. } => {
                cb_commit_ts.insert(*cb_id, ev.ts_mono_ns);
            }
            Payload::MetalCbCompleted {
                cb_id,
                in_flight_ns,
                ..
            } => {
                if let Some(commit_ts) = cb_commit_ts.remove(cb_id) {
                    last_completed_idx.insert(*cb_id, completed.len());
                    completed.push(CompletedCb {
                        commit_ts,
                        in_flight_ns: *in_flight_ns,
                        ops: None,
                    });
                }
            }
            Payload::MetalCbOps { cb_id, ops } => {
                seen_any_cb_ops = true;
                if let Some(&i) = last_completed_idx.get(cb_id) {
                    let mut ops = ops.clone();
                    if let Some(scales) = scales {
                        for op in &mut ops {
                            op.gpu_ns = scales.scaled_gpu_ns(ev.seq, op.gpu_ns);
                        }
                    }
                    completed[i].ops = Some(ops);
                }
            }
            _ => {}
        }
    }
    CompletedCbs {
        completed,
        seen_any_cb_ops,
    }
}

pub fn compute(events: impl IntoIterator<Item = Event>) -> Result<ModuleBreakdown, BreakdownError> {
    let mut events: Vec<Event> = events.into_iter().collect();
    if events.is_empty() {
        return Err(BreakdownError::EmptySession);
    }

    // #146: rescale op times whose sum exceeds their CB's
    // serialization-clamped window before any attribution below.
    let op_scales = crate::op_clamp::compute_op_time_scales(&events);
    let cbs_op_time_clamped = op_scales.clamped_cb_count();
    crate::op_clamp::apply_op_time_scales(&mut events, &op_scales);
    let events = events;

    // 1. Index module calls into the tree. Window boundaries and the
    // malformed-return count come from the shared builder, which every
    // other attribution pass uses too.
    let mut calls: HashMap<u64, CallNode> = HashMap::new();
    for ev in &events {
        if let Payload::ModuleEntered {
            module_call_id,
            qualname,
            class_name,
            parent_call_id,
            fields,
            ..
        } = &ev.payload
        {
            let node = CallNode {
                qualname: qualname.clone(),
                class_name: class_name.clone(),
                parent: *parent_call_id,
                fields: fields.clone(),
                ..Default::default()
            };
            if let Some(p) = parent_call_id {
                if let Some(parent) = calls.get_mut(p) {
                    parent.children.push(*module_call_id);
                }
            }
            calls.insert(*module_call_id, node);
        }
    }
    let crate::windows::ScopeWindows {
        windows: module_windows,
        malformed_returns,
    } = crate::windows::scope_windows(&events);

    // 2. Eval windows, already widened by the async grace: MLX 0.31+
    // returns from mx.eval() within ~10 ms of queuing while the driver
    // commits the Metal CBs up to ~500 ms later.
    let eval_intervals = crate::windows::eval_windows(&events);

    // 3. Pair command buffers with their ops.
    let CompletedCbs {
        completed: cb_completed,
        seen_any_cb_ops,
    } = completed_command_buffers(&events);

    // 4. Attribute each CB to the eval whose interval contains the commit ts.
    let mut unscoped_gpu_ns: u64 = 0;
    let mut unmatched_cb_count: u64 = 0;
    let mut per_eval_gpu_ns: Vec<u64> = vec![0; eval_intervals.len()];
    let mut per_eval_cb_count: Vec<u64> = vec![0; eval_intervals.len()];
    let mut per_eval_ops: Vec<HashMap<String, OpAgg>> =
        (0..eval_intervals.len()).map(|_| HashMap::new()).collect();
    let mut unscoped_ops: HashMap<String, OpAgg> = HashMap::new();
    let mut ops_cbs_without_samples: u64 = 0;
    let mut no_eval_window: Vec<(u64, u64, Option<&Vec<OpSample>>)> = Vec::new();
    for cb in &cb_completed {
        let commit_ts = &cb.commit_ts;
        let idx = crate::windows::eval_at(&eval_intervals, *commit_ts);
        let ops_for_cb = cb.ops.as_ref();
        if seen_any_cb_ops && ops_for_cb.is_none() {
            ops_cbs_without_samples += 1;
        }
        // A CB's GPU contribution is the sum of its op times (exact
        // stage-sampled, or queue-clamped pro-rata) — NOT its in_flight_ns:
        // pipelined CBs overlap, so summing in_flight over-counts by
        // ~queue-depth x (#136: 6402 s shown for a 330 s run). When op
        // capture is on, a CB without ops (blit/host copies, empty CBs)
        // contributes 0 — its overlapped in_flight is exactly the
        // over-count (measured 11x on a real session) and it is already
        // counted in ops_cbs_without_samples. in_flight is the fallback
        // only when op capture is off for the whole session.
        let ns = &match ops_for_cb {
            Some(ops) => ops.iter().map(|o| o.gpu_ns).sum::<u64>(),
            None if seen_any_cb_ops => 0,
            None => cb.in_flight_ns,
        };
        match idx {
            Some(i) => {
                per_eval_gpu_ns[i] += *ns;
                per_eval_cb_count[i] += 1;
                if let Some(ops) = ops_for_cb {
                    for op in ops {
                        per_eval_ops[i].entry(op_key(op)).or_default().add(op);
                    }
                }
            }
            None => {
                no_eval_window.push((*commit_ts, *ns, ops_for_cb));
            }
        }
    }

    // 4.5. Scope fallback (#131): lazy workloads barely call mx.eval (ERNIE:
    // 2 calls in a whole run), leaving almost every CB without an eval
    // window — 99.8 % of GPU time used to land in <unscoped>. Attribute
    // those CBs to the innermost scope/module window open at commit time
    // (same ASYNC_GRACE tail as eval windows); only CBs outside every
    // window stay unscoped. Sweep: windows sorted by t_in, CBs by commit
    // ts, a stack of open windows (module calls nest on the Python side).
    let mut fallback: HashMap<u64, (u64, u64, HashMap<String, OpAgg>)> = HashMap::new();
    let mut cbs_scope_attributed: u64 = 0;
    no_eval_window.sort_by_key(|(ts, _, _)| *ts);
    let mut sweep = crate::windows::ScopeSweep::new(&module_windows);
    for (commit_ts, ns, ops_for_cb) in no_eval_window {
        match sweep.innermost_at(commit_ts) {
            Some(win) => {
                cbs_scope_attributed += 1;
                let slot = fallback.entry(win.call_id).or_default();
                slot.0 += ns;
                slot.1 += 1;
                if let Some(ops) = ops_for_cb {
                    for op in ops {
                        slot.2.entry(op_key(op)).or_default().add(op);
                    }
                }
            }
            None => {
                unscoped_gpu_ns += ns;
                unmatched_cb_count += 1;
                if let Some(ops) = ops_for_cb {
                    for op in ops {
                        unscoped_ops.entry(op_key(op)).or_default().add(op);
                    }
                }
            }
        }
    }

    // 5. Attribute each eval's gpu_ns to the leaf of its module stack.
    let mut unscoped_eval_count: u64 = 0;
    let mut unscoped_cb_count_from_evals: u64 = 0;
    for (i, eval) in eval_intervals.iter().enumerate() {
        let gpu = per_eval_gpu_ns[i];
        let cbs = per_eval_cb_count[i];
        if let Some(leaf) = eval.module_stack.last() {
            if let Some(node) = calls.get_mut(leaf) {
                node.gpu_ns_self += gpu;
                node.eval_count += 1;
                node.cb_count += cbs;
                for (name, agg) in per_eval_ops[i].drain() {
                    node.ops_buf.entry(name).or_default().merge(agg);
                }
                continue;
            }
        }
        unscoped_gpu_ns += gpu;
        unscoped_eval_count += 1;
        unscoped_cb_count_from_evals += cbs;
        for (name, agg) in per_eval_ops[i].drain() {
            unscoped_ops.entry(name).or_default().merge(agg);
        }
    }

    // 5.5. Merge the scope-fallback attributions (#131) into their nodes.
    for (call_id, (gpu, cbs, ops)) in fallback {
        if let Some(node) = calls.get_mut(&call_id) {
            node.gpu_ns_self += gpu;
            node.cb_count += cbs;
            for (name, agg) in ops {
                node.ops_buf.entry(name).or_default().merge(agg);
            }
        } else {
            unscoped_gpu_ns += gpu;
            unmatched_cb_count += cbs;
        }
    }

    // 6. Build the output tree.
    // `None` only for an id missing from `calls`, which the indexing above
    // never produces (children are linked to entered nodes).
    fn build(cid: u64, calls: &HashMap<u64, CallNode>) -> Option<ModuleBreakdown> {
        let n = calls.get(&cid)?;
        let mut children: Vec<ModuleBreakdown> =
            n.children.iter().filter_map(|c| build(*c, calls)).collect();
        let subtree: u64 = n.gpu_ns_self + children.iter().map(|c| c.gpu_ns_subtree).sum::<u64>();
        children.sort_by_key(|b| std::cmp::Reverse(b.gpu_ns_subtree));
        let mut ops: Vec<OpAttribution> = n
            .ops_buf
            .iter()
            .map(|(name, agg)| agg.clone().into_attribution(name.clone()))
            .collect();
        sort_ops(&mut ops);
        Some(ModuleBreakdown {
            qualname: n.qualname.clone(),
            class_name: n.class_name.clone(),
            calls: 1,
            gpu_ns_self: n.gpu_ns_self,
            gpu_ns_subtree: subtree,
            eval_count: n.eval_count,
            cb_count: n.cb_count,
            children,
            ops,
            diagnostics: None,
            fields: n.fields.clone(),
        })
    }

    // A node whose parent never entered (lost `ModuleEntered`: ring drop,
    // sidecar attached mid-run) is a root too — otherwise its time is
    // counted as attributed yet shown nowhere (#243).
    // In call order (the sidecar allocates call ids from a counter), so the
    // stable sort below keeps tied roots chronological rather than in the
    // map's per-process order (#310).
    let mut roots: Vec<u64> = calls
        .iter()
        .filter(|(_, n)| n.parent.is_none_or(|p| !calls.contains_key(&p)))
        .map(|(k, _)| *k)
        .collect();
    roots.sort_unstable();
    let mut root_children: Vec<ModuleBreakdown> =
        roots.iter().filter_map(|r| build(*r, &calls)).collect();
    let total_subtree: u64 = root_children.iter().map(|c| c.gpu_ns_subtree).sum();
    let grand_total = total_subtree + unscoped_gpu_ns;
    if unscoped_gpu_ns > 0 || unscoped_eval_count > 0 || unmatched_cb_count > 0 {
        let mut unscoped_ops_vec: Vec<OpAttribution> = unscoped_ops
            .into_iter()
            .map(|(name, agg)| agg.into_attribution(name))
            .collect();
        sort_ops(&mut unscoped_ops_vec);
        root_children.push(ModuleBreakdown {
            qualname: UNSCOPED.into(),
            class_name: String::new(),
            calls: 0,
            gpu_ns_self: unscoped_gpu_ns,
            gpu_ns_subtree: unscoped_gpu_ns,
            eval_count: unscoped_eval_count,
            cb_count: unmatched_cb_count + unscoped_cb_count_from_evals,
            children: vec![],
            ops: unscoped_ops_vec,
            diagnostics: None,
            fields: Default::default(),
        });
    }
    root_children.sort_by_key(|b| std::cmp::Reverse(b.gpu_ns_subtree));

    Ok(ModuleBreakdown {
        qualname: "<root>".into(),
        class_name: String::new(),
        calls: 0,
        gpu_ns_self: 0,
        gpu_ns_subtree: grand_total,
        eval_count: 0,
        cb_count: 0,
        children: root_children,
        ops: vec![],
        diagnostics: Some(Diagnostics {
            unscoped_gpu_ns,
            unmatched_cb_count,
            malformed_returns,
            ops_cbs_without_samples,
            cbs_scope_attributed,
            cbs_op_time_clamped,
        }),
        fields: Default::default(),
    })
}

/// Everything a breakdown consumer must warn about before showing the tree.
///
/// The CLI and the `get_inference_breakdown` MCP tool each used to assemble
/// this list themselves, and had already drifted: the CLI flagged degraded
/// op sampling (#165) while the MCP tool stayed silent about it, so an agent
/// reading the tool output had no way to know the op numbers were partial.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BreakdownNotices {
    /// Op-timing sampling auto-disabled this many times (#165). Non-zero
    /// means per-op GPU numbers are incomplete over those spans.
    pub sampling_disable_episodes: usize,
    /// How much of the op time was split by dispatch count (#314).
    pub apportioned: Option<ApportionedOps>,
    /// Why the tree is mostly `<unscoped>`, and what to do about it.
    /// The two causes are mutually exclusive — no sidecar implies no eval
    /// windows at all, so the lazy-eval detector cannot fire.
    pub attribution_gap: Option<AttributionGap>,
}

/// Why a breakdown tree is mostly `<unscoped>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributionGap {
    /// #163: a fully-lazy pipeline evaluates its whole graph in one
    /// `mx.eval` made outside any module forward.
    LazyEval(String),
    /// #178: Metal work was captured but the Python sidecar never attached.
    SidecarAbsent(String),
}

impl AttributionGap {
    pub fn advice(&self) -> &str {
        match self {
            Self::LazyEval(a) | Self::SidecarAbsent(a) => a,
        }
    }
}

impl BreakdownNotices {
    pub fn detect(events: &[Event]) -> Self {
        Self {
            sampling_disable_episodes: crate::diff::sampling_disable_episodes(events),
            apportioned: ApportionedOps::detect(events),
            attribution_gap: crate::rules::lazy_eval_attribution::detect(events)
                .map(|gap| AttributionGap::LazyEval(gap.advice()))
                .or_else(|| {
                    crate::rules::sidecar_absent::detect(events)
                        .map(|absent| AttributionGap::SidecarAbsent(absent.advice()))
                }),
        }
    }

    /// One-line warning that per-op numbers are partial, when they are.
    pub fn degraded_advice(&self) -> Option<String> {
        degraded_advice(self.sampling_disable_episodes)
    }

    /// One-line warning that per-op numbers are estimates, when enough are.
    pub fn apportioned_advice(&self) -> Option<String> {
        self.apportioned.and_then(|a| a.advice())
    }
}

/// One-line warning that per-op numbers are partial over `episodes` spans
/// where op-timing sampling auto-disabled (#165). `None` when it never did.
pub fn degraded_advice(episodes: usize) -> Option<String> {
    (episodes > 0).then(|| {
        format!(
            "op-level numbers partial: sampling disabled {episodes} time(s) after \
             sustained alloc failures (GPU op timing degraded)"
        )
    })
}

/// Below this share of estimated op time, no conclusion drawn from per-kernel
/// figures changes; saying nothing beats a warning on every session.
const APPORTIONED_ADVICE_MIN_SHARE: f64 = 0.05;

/// How much of a session's op-level GPU time was split across different
/// kernels by dispatch count instead of measured (#314).
///
/// Stage-boundary sampling (every Apple GPU by default, the only mode before
/// M3) timestamps an encoder, not each dispatch. MLX puts dozens of kernels
/// in one encoder, so a large GEMM and thirty elementwise dispatches got
/// equal shares: on a real run elementwise read 41 % of GPU time for about
/// 3 % of the cost, and GEMM + SDPA 22 % for most of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApportionedOps {
    pub apportioned_ns: u64,
    pub total_ns: u64,
}

impl ApportionedOps {
    /// `None` when no op carries the figure (sessions recorded before the
    /// hook reported it): unknown, not zero. Op times are clamped first
    /// (#146), like every other consumer of them.
    pub fn detect(events: &[Event]) -> Option<Self> {
        let scales = crate::op_clamp::compute_op_time_scales(events);
        let mut known = false;
        let mut est = Self {
            apportioned_ns: 0,
            total_ns: 0,
        };
        for ev in events {
            let Payload::MetalCbOps { ops, .. } = &ev.payload else {
                continue;
            };
            for op in ops {
                est.total_ns += scales.scaled_gpu_ns(ev.seq, op.gpu_ns);
                if let Some(a) = op.apportioned_ns {
                    known = true;
                    est.apportioned_ns += scales.scaled_gpu_ns(ev.seq, a);
                }
            }
        }
        (known && est.total_ns > 0).then_some(est)
    }

    pub fn share(&self) -> f64 {
        self.apportioned_ns as f64 / self.total_ns as f64
    }

    /// One-line warning, worded once for every surface (CLI, MCP, analyze).
    /// `None` below [`APPORTIONED_ADVICE_MIN_SHARE`].
    pub fn advice(&self) -> Option<String> {
        let share = self.share();
        (share >= APPORTIONED_ADVICE_MIN_SHARE).then(|| {
            format!(
                "op times estimated: {:.0}% of op-level GPU time was split between \
                 different kernels of the same encoder by dispatch count, not measured \
                 (the GPU timestamps encoders, not dispatches). Per-kernel and per-kind \
                 shares can be off by an order of magnitude: a GEMM and an elementwise \
                 kernel get the same share. For measured per-kernel times, record with \
                 `smeltr record --exact-ops` (MLX: one op per command buffer); on M3 and \
                 later, SMELTR_HOOK_DISPATCH_BOUNDARY=1 times each dispatch instead",
                share * 100.0
            )
        })
    }
}

/// [`ApportionedOps::advice`] for `events`, for surfaces that need nothing
/// else from [`BreakdownNotices`].
pub fn apportioned_advice(events: &[Event]) -> Option<String> {
    ApportionedOps::detect(events).and_then(|a| a.advice())
}

/// Prune every node whose own `fields` do not match `filter` and whose
/// descendants do not either. A node matches when its `fields` map is a
/// superset of `filter` (every key present with an equal value); ancestors
/// of a match are retained so the tree stays connected.
///
/// Returns whether the node itself, or anything beneath it, matched.
pub fn prune_by_field_filter(
    node: &mut ModuleBreakdown,
    filter: &std::collections::BTreeMap<String, smeltr_core::event::FieldValue>,
) -> bool {
    // Recurse first so child match info is up-to-date.
    let mut any_child_matches = false;
    let mut kept = Vec::with_capacity(node.children.len());
    for mut child in std::mem::take(&mut node.children) {
        if prune_by_field_filter(&mut child, filter) {
            any_child_matches = true;
            kept.push(child);
        }
    }
    node.children = kept;

    let self_matches = filter.iter().all(|(k, v)| node.fields.get(k) == Some(v));
    self_matches || any_child_matches
}

/// Render a flat table sorted by gpu_ns_subtree descending.
pub fn render_table(
    root: &ModuleBreakdown,
    top: usize,
    max_depth: u16,
    top_ops: usize,
    show_ops: bool,
) -> String {
    let total = root.gpu_ns_subtree.max(1);
    // (depth, node, parent row index) in tree order (children are already
    // sorted by subtree time).
    let mut tree: Vec<(u16, &ModuleBreakdown, Option<usize>)> = Vec::new();
    fn walk<'a>(
        n: &'a ModuleBreakdown,
        depth: u16,
        max_depth: u16,
        parent: Option<usize>,
        out: &mut Vec<(u16, &'a ModuleBreakdown, Option<usize>)>,
    ) {
        if depth > max_depth {
            return;
        }
        out.push((depth, n, parent));
        let me = out.len() - 1;
        for c in &n.children {
            walk(c, depth + 1, max_depth, Some(me), out);
        }
    }
    for c in &root.children {
        walk(c, 0, max_depth, None, &mut tree);
    }
    // The `top` heaviest rows, plus their ancestors so every row prints
    // under its real parent, in tree order. Sorting all rows globally and
    // indenting by depth put a heavy parent's children after the next
    // parent, where they read as its children (#270).
    let mut by_weight: Vec<usize> = (0..tree.len()).collect();
    by_weight.sort_by_key(|&i| std::cmp::Reverse(tree[i].1.gpu_ns_subtree));
    let mut keep = vec![false; tree.len()];
    for &i in by_weight.iter().take(top) {
        let mut at = Some(i);
        while let Some(j) = at {
            if keep[j] {
                break;
            }
            keep[j] = true;
            at = tree[j].2;
        }
    }
    let rows: Vec<(u16, &ModuleBreakdown)> = tree
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|((d, n, _), _)| (*d, *n))
        .collect();

    let mut out = String::new();
    out.push_str(&format!(
        "{:<48} {:>8} {:>14} {:>14} {:>6}\n",
        "qualname", "calls", "gpu_self_us", "gpu_subtree_us", "pct"
    ));
    out.push_str(&"-".repeat(94));
    out.push('\n');
    for (depth, n) in rows {
        let indent = "  ".repeat(depth as usize);
        let name = format!("{indent}{}", n.qualname);
        let pct = (n.gpu_ns_subtree as f64 / total as f64) * 100.0;
        out.push_str(&format!(
            "{:<48} {:>8} {:>14.3} {:>14.3} {:>5.1}%\n",
            truncate(&name, 48),
            n.calls,
            n.gpu_ns_self as f64 / 1000.0,
            n.gpu_ns_subtree as f64 / 1000.0,
            pct,
        ));
        if show_ops && !n.ops.is_empty() {
            for op in n.ops.iter().take(top_ops) {
                let op_indent = "  ".repeat((depth as usize) + 1);
                let display = op.symbol.as_deref().unwrap_or(&op.name);
                out.push_str(&format!(
                    "{:<48} {:>8} {:>14.3} {:>14} {:>5}\n",
                    truncate(&format!("{op_indent}\u{2514} op:{display}"), 48),
                    op.count,
                    op.gpu_ns as f64 / 1000.0,
                    "",
                    "",
                ));
            }
        }
    }
    if let Some(d) = &root.diagnostics {
        out.push_str(&format!(
            "\ndiagnostics: unscoped_gpu_us={:.3} unmatched_cb={} malformed_returns={} cbs_op_time_clamped={}\n",
            d.unscoped_gpu_ns as f64 / 1000.0,
            d.unmatched_cb_count,
            d.malformed_returns,
            d.cbs_op_time_clamped,
        ));
    }
    out
}

/// Chrome Trace Event Format: array of "complete" (ph=X) events.
/// Time unit: microseconds. Hierarchy is encoded via `tid`=depth.
pub fn render_chrome_trace(root: &ModuleBreakdown) -> String {
    let mut events: Vec<serde_json::Value> = Vec::new();
    let mut cursor_us: u64 = 0;
    fn walk(
        n: &ModuleBreakdown,
        depth: u16,
        cursor_us: &mut u64,
        events: &mut Vec<serde_json::Value>,
    ) {
        if n.qualname == "<root>" {
            for c in &n.children {
                walk(c, depth, cursor_us, events);
            }
            return;
        }
        let dur_us = (n.gpu_ns_subtree / 1000).max(1);
        let start = *cursor_us;
        let slot = events.len();
        events.push(serde_json::Value::Null); // this node, filled in below
                                              // Children first, then the node's own ops (its self time) after
                                              // them: both sit on track depth + 1, and starting both at `start`
                                              // made them overlap, which viewers nest wrongly (#243).
        let mut next = start;
        for c in &n.children {
            walk(c, depth + 1, &mut next, events);
        }
        for op in &n.ops {
            let op_dur = (op.gpu_ns / 1000).max(1);
            events.push(serde_json::json!({
                "name": op.name,
                "cat": "op",
                "ph": "X",
                "ts": next,
                "dur": op_dur,
                "pid": 0,
                "tid": depth + 1,
                "args": { "count": op.count, "gpu_ns": op.gpu_ns },
            }));
            next += op_dur;
        }
        // Rounding each slice up to 1 µs can outgrow the node; keep it
        // enclosing what it contains.
        let dur_us = dur_us.max(next - start);
        events[slot] = serde_json::json!({
            "name": n.qualname,
            "cat": n.class_name,
            "ph": "X",
            "ts": start,
            "dur": dur_us,
            "pid": 0,
            "tid": depth,
            "args": {
                "calls": n.calls,
                "gpu_self_us": n.gpu_ns_self / 1000,
                "eval_count": n.eval_count,
                "cb_count": n.cb_count,
            }
        });
        *cursor_us = start + dur_us;
    }
    walk(root, 0, &mut cursor_us, &mut events);
    serde_json::json!({
        "traceEvents": events,
        "displayTimeUnit": "us",
    })
    .to_string()
}

/// Re-aggregate one node's ops by resolved kind, falling back to the symbol
/// then the op name when `kind` is None. `symbol` is dropped (a kind row spans many kernels);
/// `kind` is the first non-None in the bucket. Sorted by gpu_ns desc, tie by name.
fn regroup_ops_by_kind(ops: &[OpAttribution]) -> Vec<OpAttribution> {
    let mut agg: HashMap<String, (u64, u64, u64, Option<String>)> = HashMap::new();
    for op in ops {
        let key = op
            .kind
            .clone()
            .or_else(|| op.symbol.clone())
            .unwrap_or_else(|| op.name.clone());
        let e = agg.entry(key).or_insert((0, 0, 0, None));
        e.0 += op.gpu_ns;
        e.1 += op.count;
        e.2 += op.apportioned_ns;
        if e.3.is_none() {
            e.3 = op.kind.clone();
        }
    }
    let mut rows: Vec<OpAttribution> = agg
        .into_iter()
        .map(
            |(name, (gpu_ns, count, apportioned_ns, kind))| OpAttribution {
                name,
                gpu_ns,
                count,
                symbol: None,
                kind,
                apportioned_ns,
            },
        )
        .collect();
    rows.sort_by(|a, b| b.gpu_ns.cmp(&a.gpu_ns).then(a.name.cmp(&b.name)));
    rows
}

/// Walk the tree; for `OpGroupBy::Kind`, replace every node's `ops` with the
/// per-node kind-regrouped version. No-op for `OpGroupBy::Name`.
pub fn apply_op_group_by(node: &mut ModuleBreakdown, group_by: OpGroupBy) {
    if let OpGroupBy::Kind = group_by {
        node.ops = regroup_ops_by_kind(&node.ops);
        for c in &mut node.children {
            apply_op_group_by(c, group_by);
        }
    }
}

/// Controls how ops are grouped in the flat summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpGroupBy {
    /// Group by op name (original behavior).
    Name,
    /// Group by resolved kind (falls back to op name when kind is None).
    Kind,
}

/// A single row in the flat op summary.
///
/// In Kind mode (`OpGroupBy::Kind`), `symbol` is always `None` because a kind
/// row spans many kernels with no single representative symbol. A kernel that
/// has no resolved kind falls back to using its own name as the key; in that
/// case `key == op name` and `kind == None`.
#[derive(Debug, Clone)]
pub struct OpFlatRow {
    pub key: String,
    pub gpu_ns: u64,
    pub count: u64,
    /// Representative kernel symbol (Name mode only; None in Kind mode).
    pub symbol: Option<String>,
    pub kind: Option<String>,
    /// See [`OpAttribution::apportioned_ns`].
    pub apportioned_ns: u64,
}

// key -> (gpu_ns, count, symbol, kind, apportioned_ns)
type OpAggMap = HashMap<String, (u64, u64, Option<String>, Option<String>, u64)>;

/// Flatten all ops in the module tree into rows keyed by op name or resolved
/// kind. Returns ALL rows sorted by gpu_ns desc (no truncation — callers
/// compute totals over the full set, then truncate, so percentages stay
/// correct).
pub fn aggregate_ops_flat(root: &ModuleBreakdown, group_by: OpGroupBy) -> Vec<OpFlatRow> {
    let mut agg: OpAggMap = HashMap::new();
    fn walk(n: &ModuleBreakdown, group_by: OpGroupBy, agg: &mut OpAggMap) {
        for op in &n.ops {
            let key = match group_by {
                OpGroupBy::Name => op.name.clone(),
                OpGroupBy::Kind => op
                    .kind
                    .clone()
                    .or_else(|| op.symbol.clone())
                    .unwrap_or_else(|| op.name.clone()),
            };
            let e = agg.entry(key).or_insert((0, 0, None, None, 0));
            e.0 += op.gpu_ns;
            e.1 += op.count;
            e.4 += op.apportioned_ns;
            if e.2.is_none() {
                e.2 = op.symbol.clone();
            }
            if e.3.is_none() {
                e.3 = op.kind.clone();
            }
        }
        for c in &n.children {
            walk(c, group_by, agg);
        }
    }
    walk(root, group_by, &mut agg);

    let mut rows: Vec<OpFlatRow> = agg
        .into_iter()
        .map(
            |(key, (gpu_ns, count, symbol, kind, apportioned_ns))| OpFlatRow {
                key,
                gpu_ns,
                count,
                apportioned_ns,
                // A kind row spans many kernels: no single representative symbol.
                symbol: match group_by {
                    OpGroupBy::Name => symbol,
                    OpGroupBy::Kind => None,
                },
                kind,
            },
        )
        .collect();
    rows.sort_by(|a, b| b.gpu_ns.cmp(&a.gpu_ns).then(a.key.cmp(&b.key)));
    rows
}

/// Aggregate ops across all module leaves and return a flat table sorted by gpu_ns desc.
pub fn render_ops_flat(root: &ModuleBreakdown, group_by: OpGroupBy, top: usize) -> String {
    let rows = aggregate_ops_flat(root, group_by);
    let total: u64 = rows.iter().map(|r| r.gpu_ns).sum::<u64>().max(1);

    let mut out = String::new();
    out.push_str(&format!(
        "{:<32} {:>8} {:>14} {:>6}\n",
        "op", "count", "gpu_us", "pct"
    ));
    out.push_str(&"-".repeat(64));
    out.push('\n');
    for r in rows.iter().take(top) {
        let pct = (r.gpu_ns as f64 / total as f64) * 100.0;
        let display = r.symbol.as_deref().unwrap_or(&r.key);
        out.push_str(&format!(
            "{:<32} {:>8} {:>14.3} {:>5.1}%\n",
            display,
            r.count,
            r.gpu_ns as f64 / 1000.0,
            pct,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use smeltr_core::event::{OpSample, Payload, Source};
    use uuid::Uuid;

    fn ev(seq: u64, ts: u64, payload: Payload, source: Source) -> Event {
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

    fn op_sample(name: &str, gpu_ns: u64, count: u32) -> OpSample {
        OpSample {
            name: name.into(),
            symbol: None,
            gpu_ns,
            count,
            apportioned_ns: None,
        }
    }

    /// #127: Metal recycles CB allocations, so the same cb_id (pointer) is
    /// reused by successive CBs. Each lifetime's MetalCbOps must be
    /// attributed exactly once, to its own eval window — not the last
    /// lifetime's ops to every completion sharing the pointer.
    #[test]
    fn recycled_cb_ids_attribute_each_lifetime_once() {
        let mk_eval = |seq: u64, call_id: u64, t_in: u64, t_out: u64| {
            vec![
                ev(
                    seq,
                    t_in,
                    Payload::MlxEvalEntered {
                        call_id,
                        array_count: 1,
                        stream: "gpu".into(),
                        module_stack: vec![1],
                        stack_frames: vec![],
                    },
                    Source::PythonSidecar,
                ),
                ev(
                    seq + 1,
                    t_out,
                    Payload::MlxEvalReturned {
                        call_id,
                        duration_ns: t_out - t_in,
                        was_async: false,
                    },
                    Source::PythonSidecar,
                ),
            ]
        };
        let mk_cb = |seq: u64, ts: u64, cb_id: u64, op: &str, gpu_ns: u64| {
            vec![
                ev(
                    seq,
                    ts,
                    Payload::MetalCbCommitted {
                        cb_id,
                        queue_id: 1,
                        queue_depth: 1,
                        label: None,
                    },
                    Source::MetalHook,
                ),
                ev(
                    seq + 1,
                    ts + 5,
                    Payload::MetalCbCompleted {
                        cb_id,
                        queue_id: 1,
                        status: 4,
                        error_code: None,
                        error_domain: None,
                        error_message: None,
                        in_flight_ns: 5,
                    },
                    Source::MetalHook,
                ),
                ev(
                    seq + 2,
                    ts + 6,
                    Payload::MetalCbOps {
                        cb_id,
                        ops: vec![op_sample(op, gpu_ns, 1)],
                    },
                    Source::MetalHook,
                ),
            ]
        };
        let mut events = vec![ev(
            1,
            0,
            Payload::ModuleEntered {
                module_call_id: 1,
                module_def_id: 1,
                qualname: "m".into(),
                class_name: "M".into(),
                parent_call_id: None,
                depth: 0,
                fields: Default::default(),
            },
            Source::PythonSidecar,
        )];
        // Two eval windows; ONE cb_id (0x9) recycled across both, with
        // different ops in each lifetime.
        events.extend(mk_eval(10, 7, 100, 200));
        events.extend(mk_cb(20, 110, 0x9, "OpFirst", 111));
        events.extend(mk_eval(30, 8, 300, 400));
        events.extend(mk_cb(40, 310, 0x9, "OpSecond", 222));
        events.push(ev(
            50,
            500,
            Payload::ModuleReturned { module_call_id: 1 },
            Source::PythonSidecar,
        ));

        let root = compute(events).unwrap();
        let m = find_child(&root, "m");
        let first = m.ops.iter().find(|o| o.name == "OpFirst");
        let second = m.ops.iter().find(|o| o.name == "OpSecond");
        assert!(
            first.is_some_and(|o| o.gpu_ns == 111 && o.count == 1),
            "first lifetime's ops must be attributed once: {:?}",
            m.ops
        );
        assert!(
            second.is_some_and(|o| o.gpu_ns == 222 && o.count == 1),
            "second lifetime's ops must be attributed once: {:?}",
            m.ops
        );
    }

    /// #131: lazy workloads (ERNIE: 2 mx.eval calls in a whole run) have
    /// almost no eval windows, so 99.8 % of GPU time fell to <unscoped>.
    /// CBs whose commit matches no eval window must fall back to the
    /// innermost open scope/module window instead.
    #[test]
    fn cb_without_eval_window_attributes_to_innermost_scope() {
        let mut events = vec![
            ev(
                1,
                10_000_000_000,
                Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "generate".into(),
                    class_name: "scope".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                20_000_000_000,
                Payload::ModuleEntered {
                    module_call_id: 2,
                    module_def_id: 2,
                    qualname: "DiT".into(),
                    class_name: "M".into(),
                    parent_call_id: Some(1),
                    depth: 1,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                3,
                21_000_000_000,
                Payload::ModuleReturned { module_call_id: 2 },
                Source::PythonSidecar,
            ),
        ];
        // CB A commits inside the inner DiT window.
        events.extend(cb_lifecycle(10, 20_500_000_000, 0xa, "OpInner", 111));
        // CB B commits later, only the outer scope is open.
        events.extend(cb_lifecycle(20, 50_000_000_000, 0xb, "OpOuter", 222));
        events.push(ev(
            30,
            100_000_000_000,
            Payload::ModuleReturned { module_call_id: 1 },
            Source::PythonSidecar,
        ));
        // CB C commits after every window (+ grace): stays unscoped.
        events.extend(cb_lifecycle(40, 200_000_000_000, 0xc, "OpNowhere", 333));

        let root = compute(events).unwrap();
        let scope = find_child(&root, "generate");
        let dit = find_child(scope, "DiT");
        assert!(
            dit.ops
                .iter()
                .any(|o| o.name == "OpInner" && o.gpu_ns == 111),
            "inner CB must land on the innermost window: {:?}",
            dit.ops
        );
        assert!(
            scope
                .ops
                .iter()
                .any(|o| o.name == "OpOuter" && o.gpu_ns == 222),
            "outer CB must land on the enclosing scope: {:?}",
            scope.ops
        );
        let diag = root.diagnostics.as_ref().unwrap();
        assert_eq!(diag.unmatched_cb_count, 1, "only CB C stays unscoped");
    }

    /// Eval windows keep priority: a CB inside both an eval window and a
    /// scope window is attributed once, via the eval path.
    #[test]
    fn eval_window_takes_priority_over_scope_fallback() {
        let mut events = vec![ev(
            1,
            10_000_000_000,
            Payload::ModuleEntered {
                module_call_id: 1,
                module_def_id: 1,
                qualname: "generate".into(),
                class_name: "scope".into(),
                parent_call_id: None,
                depth: 0,
                fields: Default::default(),
            },
            Source::PythonSidecar,
        )];
        events.push(ev(
            2,
            30_000_000_000,
            Payload::MlxEvalEntered {
                call_id: 7,
                array_count: 1,
                stream: "gpu".into(),
                module_stack: vec![1],
                stack_frames: vec![],
            },
            Source::PythonSidecar,
        ));
        events.extend(cb_lifecycle(10, 30_500_000_000, 0xa, "OpEval", 111));
        events.push(ev(
            20,
            31_000_000_000,
            Payload::MlxEvalReturned {
                call_id: 7,
                duration_ns: 1_000_000_000,
                was_async: false,
            },
            Source::PythonSidecar,
        ));
        events.push(ev(
            30,
            100_000_000_000,
            Payload::ModuleReturned { module_call_id: 1 },
            Source::PythonSidecar,
        ));

        let root = compute(events).unwrap();
        let scope = find_child(&root, "generate");
        let total: u64 = scope.ops.iter().map(|o| o.gpu_ns).sum();
        assert_eq!(total, 111, "attributed exactly once: {:?}", scope.ops);
        assert_eq!(
            scope.eval_count, 1,
            "attribution went through the eval path"
        );
    }

    /// #136: a window's gpu_ns must be the sum of its CBs' op times (exact
    /// since #124/#126), not of their in_flight_ns — overlapping pipelined
    /// CBs each count the same wall seconds (6402 s shown for a 330 s run).
    #[test]
    fn window_gpu_ns_sums_op_times_not_overlapping_in_flight() {
        let mut events = vec![
            ev(
                1,
                50,
                Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "m".into(),
                    class_name: "M".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                100,
                Payload::MlxEvalEntered {
                    call_id: 7,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
        ];
        // Two deeply-pipelined CBs: in_flight 1000 each (overlapping), but
        // actual op time 111 and 222.
        for (i, (cb_id, op, gpu)) in [(0xa_u64, "OpA", 111_u64), (0xb, "OpB", 222)]
            .into_iter()
            .enumerate()
        {
            let seq = 10 + 10 * i as u64;
            let ts = 110 + i as u64;
            events.push(ev(
                seq,
                ts,
                Payload::MetalCbCommitted {
                    cb_id,
                    queue_id: 1,
                    queue_depth: 2,
                    label: None,
                },
                Source::MetalHook,
            ));
            events.push(ev(
                seq + 1,
                ts + 1000,
                Payload::MetalCbCompleted {
                    cb_id,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 1000,
                },
                Source::MetalHook,
            ));
            events.push(ev(
                seq + 2,
                ts + 1001,
                Payload::MetalCbOps {
                    cb_id,
                    ops: vec![op_sample(op, gpu, 1)],
                },
                Source::MetalHook,
            ));
        }
        events.push(ev(
            40,
            2000,
            Payload::MlxEvalReturned {
                call_id: 7,
                duration_ns: 1900,
                was_async: false,
            },
            Source::PythonSidecar,
        ));
        events.push(ev(
            41,
            2100,
            Payload::ModuleReturned { module_call_id: 1 },
            Source::PythonSidecar,
        ));

        // A third CB with no CbOps (e.g. a blit) in the same window: its
        // overlapped in_flight must not count either.
        events.insert(
            events.len() - 2,
            ev(
                30,
                115,
                Payload::MetalCbCommitted {
                    cb_id: 0xc,
                    queue_id: 1,
                    queue_depth: 3,
                    label: None,
                },
                Source::MetalHook,
            ),
        );
        events.insert(
            events.len() - 2,
            ev(
                31,
                1300,
                Payload::MetalCbCompleted {
                    cb_id: 0xc,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 1185,
                },
                Source::MetalHook,
            ),
        );

        let root = compute(events).unwrap();
        let m = find_child(&root, "m");
        assert_eq!(
            m.gpu_ns_self, 333,
            "window gpu must sum op times (111+222), not in_flight"
        );
        assert_eq!(m.cb_count, 3);
    }

    fn cb_lifecycle(seq: u64, ts: u64, cb_id: u64, op: &str, gpu_ns: u64) -> Vec<Event> {
        vec![
            ev(
                seq,
                ts,
                Payload::MetalCbCommitted {
                    cb_id,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                seq + 1,
                ts + 5,
                Payload::MetalCbCompleted {
                    cb_id,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 5,
                },
                Source::MetalHook,
            ),
            ev(
                seq + 2,
                ts + 6,
                Payload::MetalCbOps {
                    cb_id,
                    ops: vec![op_sample(op, gpu_ns, 1)],
                },
                Source::MetalHook,
            ),
        ]
    }

    fn find_child<'a>(root: &'a ModuleBreakdown, qualname: &str) -> &'a ModuleBreakdown {
        root.children
            .iter()
            .find(|c| c.qualname == qualname)
            .unwrap_or_else(|| panic!("missing child {qualname}"))
    }

    fn module_entered(seq: u64, ts: u64, id: u64, name: &str, parent: Option<u64>) -> Event {
        ev(
            seq,
            ts,
            Payload::ModuleEntered {
                module_call_id: id,
                module_def_id: id,
                qualname: name.into(),
                class_name: name.into(),
                parent_call_id: parent,
                depth: 0,
                fields: Default::default(),
            },
            Source::PythonSidecar,
        )
    }

    fn eval_pair(seq: u64, t_in: u64, t_ret: u64, call_id: u64, module: u64) -> Vec<Event> {
        vec![
            ev(
                seq,
                t_in,
                Payload::MlxEvalEntered {
                    call_id,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![module],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                seq + 1,
                t_ret,
                Payload::MlxEvalReturned {
                    call_id,
                    duration_ns: t_ret - t_in,
                    was_async: true,
                },
                Source::PythonSidecar,
            ),
        ]
    }

    /// #243: a CB committed while two async grace tails overlap goes to the
    /// latest eval — the rule `origins` and the lazy-eval rule share.
    #[test]
    fn overlapping_evals_attribute_to_the_latest() {
        let mut events = vec![
            module_entered(1, 10, 1, "first", None),
            module_entered(2, 11, 2, "second", None),
        ];
        events.extend(eval_pair(3, 100, 105, 7, 1));
        events.extend(eval_pair(5, 110, 115, 8, 2));
        events.extend(cb_lifecycle(10, 120, 0xa, "Op", 50));
        let root = compute(events).unwrap();
        assert_eq!(find_child(&root, "second").gpu_ns_subtree, 50);
        assert_eq!(find_child(&root, "first").gpu_ns_subtree, 0);
    }

    /// #243: a scope whose parent's `ModuleEntered` was lost (ring drop,
    /// sidecar attached mid-run) was neither a root nor a child: its GPU
    /// time counted as attributed yet appeared nowhere in the tree.
    #[test]
    fn scope_with_a_lost_parent_stays_in_the_tree() {
        let mut events = vec![module_entered(1, 10, 2, "orphan", Some(99))];
        events.extend(eval_pair(2, 100, 105, 7, 2));
        events.extend(cb_lifecycle(10, 101, 0xa, "Op", 1_000));
        let root = compute(events).unwrap();
        assert_eq!(root.gpu_ns_subtree, 1_000, "tree: {root:#?}");
        assert_eq!(find_child(&root, "orphan").gpu_ns_subtree, 1_000);
    }

    #[test]
    fn empty_events_errors() {
        let r = compute(Vec::<Event>::new());
        assert!(matches!(r, Err(BreakdownError::EmptySession)));
    }

    #[test]
    fn top_level_call_goes_to_unscoped() {
        let evs = vec![
            ev(
                1,
                100,
                Payload::MlxEvalEntered {
                    call_id: 1,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                110,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                3,
                120,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 500,
                },
                Source::MetalHook,
            ),
            ev(
                4,
                200,
                Payload::MlxEvalReturned {
                    call_id: 1,
                    duration_ns: 100,
                    was_async: false,
                },
                Source::PythonSidecar,
            ),
        ];
        let r = compute(evs).unwrap();
        let unscoped = find_child(&r, UNSCOPED);
        assert_eq!(unscoped.gpu_ns_self, 500);
        assert_eq!(r.diagnostics.as_ref().unwrap().unscoped_gpu_ns, 500);
        assert_eq!(unscoped.cb_count, 1);
        assert_eq!(unscoped.eval_count, 1);
    }

    /// #265: the hook named ops from 16 bits of a 256-byte-aligned PSO
    /// pointer, so different kernels shared a name (`K_ed00_0x0x0` was both a
    /// float32 copy and an add on a real Matrix-Game run). Aggregating by
    /// that name merged them under the first symbol seen and mislabelled
    /// their kind; the symbol, when present, is the kernel's identity.
    #[test]
    fn kernels_sharing_an_op_name_stay_apart() {
        let sym = |name: &str, symbol: &str, gpu_ns| OpSample {
            name: name.into(),
            symbol: Some(symbol.into()),
            gpu_ns,
            count: 1,
            apportioned_ns: None,
        };
        let evs = vec![
            ev(
                1,
                100,
                Payload::MlxEvalEntered {
                    call_id: 1,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                105,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                3,
                310,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 205,
                },
                Source::MetalHook,
            ),
            ev(
                4,
                311,
                Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![
                        sym("K_ed00_0x0x0", "gg1_copyfloat32float32", 120),
                        sym("K_ed00_0x0x0", "g2_Addfloat32", 80),
                    ],
                },
                Source::MetalHook,
            ),
            ev(
                5,
                400,
                Payload::MlxEvalReturned {
                    call_id: 1,
                    duration_ns: 300,
                    was_async: false,
                },
                Source::PythonSidecar,
            ),
        ];
        let r = compute(evs).unwrap();
        let mut ops: Vec<(Option<String>, Option<String>, u64)> = find_child(&r, UNSCOPED)
            .ops
            .iter()
            .map(|o| (o.symbol.clone(), o.kind.clone(), o.gpu_ns))
            .collect();
        ops.sort();
        assert_eq!(
            ops,
            vec![
                (Some("g2_Addfloat32".into()), Some("Elementwise".into()), 80),
                (
                    Some("gg1_copyfloat32float32".into()),
                    Some("Copy".into()),
                    120
                ),
            ]
        );
    }

    #[test]
    fn op_times_exceeding_cb_window_are_clamped() {
        // Eval window [100, 400] contains one CB: scheduled t=110,
        // completed t=210 -> serialization window = 100 ns. Its ops sum
        // to 400 ns (pipelined-encoder over-measure, #146) and must be
        // rescaled to the window.
        let mut evs = vec![ev(
            1,
            100,
            Payload::MlxEvalEntered {
                call_id: 1,
                array_count: 1,
                stream: "gpu".into(),
                module_stack: vec![],
                stack_frames: vec![],
            },
            Source::PythonSidecar,
        )];
        evs.push(ev(
            2,
            105,
            Payload::MetalCbCommitted {
                cb_id: 9,
                queue_id: 1,
                queue_depth: 1,
                label: None,
            },
            Source::MetalHook,
        ));
        evs.push(ev(
            6,
            110,
            Payload::MetalCbScheduled {
                cb_id: 9,
                queue_id: 1,
            },
            Source::MetalHook,
        ));
        evs.push(ev(
            3,
            210,
            Payload::MetalCbCompleted {
                cb_id: 9,
                queue_id: 1,
                status: 4,
                error_code: None,
                error_domain: None,
                error_message: None,
                in_flight_ns: 100,
            },
            Source::MetalHook,
        ));
        evs.push(ev(
            4,
            211,
            Payload::MetalCbOps {
                cb_id: 9,
                ops: vec![op_sample("K_1", 300, 1), op_sample("K_2", 100, 1)],
            },
            Source::MetalHook,
        ));
        evs.push(ev(
            5,
            400,
            Payload::MlxEvalReturned {
                call_id: 1,
                duration_ns: 300,
                was_async: false,
            },
            Source::PythonSidecar,
        ));
        let r = compute(evs).unwrap();
        let unscoped = find_child(&r, UNSCOPED);
        // 400 raw -> clamped to the 100 ns window (75 + 25).
        assert_eq!(unscoped.gpu_ns_self, 100);
        let ops = &unscoped.ops;
        assert_eq!(ops.iter().map(|o| o.gpu_ns).sum::<u64>(), 100);
        assert_eq!(r.diagnostics.as_ref().unwrap().cbs_op_time_clamped, 1);
    }

    #[test]
    fn single_module_attributes_its_gpu_ns() {
        let evs = vec![
            ev(
                1,
                50,
                Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "Linear".into(),
                    class_name: "Linear".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                100,
                Payload::MlxEvalEntered {
                    call_id: 7,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                3,
                110,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                4,
                120,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 700,
                },
                Source::MetalHook,
            ),
            ev(
                5,
                200,
                Payload::MlxEvalReturned {
                    call_id: 7,
                    duration_ns: 100,
                    was_async: false,
                },
                Source::PythonSidecar,
            ),
            ev(
                6,
                210,
                Payload::ModuleReturned { module_call_id: 1 },
                Source::PythonSidecar,
            ),
        ];
        let r = compute(evs).unwrap();
        let lin = find_child(&r, "Linear");
        assert_eq!(lin.gpu_ns_self, 700);
        assert_eq!(lin.gpu_ns_subtree, 700);
        assert_eq!(lin.eval_count, 1);
        assert_eq!(lin.cb_count, 1);
    }

    #[test]
    fn hierarchy_sums_subtree() {
        let evs = vec![
            ev(
                1,
                10,
                Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "Block".into(),
                    class_name: "Block".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                20,
                Payload::ModuleEntered {
                    module_call_id: 2,
                    module_def_id: 2,
                    qualname: "Linear".into(),
                    class_name: "Linear".into(),
                    parent_call_id: Some(1),
                    depth: 1,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                3,
                100,
                Payload::MlxEvalEntered {
                    call_id: 7,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1, 2],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                4,
                110,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                5,
                120,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 1000,
                },
                Source::MetalHook,
            ),
            ev(
                6,
                200,
                Payload::MlxEvalReturned {
                    call_id: 7,
                    duration_ns: 100,
                    was_async: false,
                },
                Source::PythonSidecar,
            ),
            ev(
                7,
                210,
                Payload::ModuleReturned { module_call_id: 2 },
                Source::PythonSidecar,
            ),
            ev(
                8,
                220,
                Payload::ModuleReturned { module_call_id: 1 },
                Source::PythonSidecar,
            ),
        ];
        let r = compute(evs).unwrap();
        let block = find_child(&r, "Block");
        assert_eq!(block.gpu_ns_self, 0);
        assert_eq!(block.gpu_ns_subtree, 1000);
        let lin = block
            .children
            .iter()
            .find(|c| c.qualname == "Linear")
            .unwrap();
        assert_eq!(lin.gpu_ns_self, 1000);
    }

    #[test]
    fn unmatched_cb_is_unscoped() {
        let evs = vec![
            ev(
                1,
                100,
                Payload::MetalCbCommitted {
                    cb_id: 1,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                2,
                110,
                Payload::MetalCbCompleted {
                    cb_id: 1,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 42,
                },
                Source::MetalHook,
            ),
        ];
        let r = compute(evs).unwrap();
        let d = r.diagnostics.as_ref().unwrap();
        assert_eq!(d.unmatched_cb_count, 1);
        assert_eq!(d.unscoped_gpu_ns, 42);
    }

    #[test]
    fn returned_without_entered_is_malformed() {
        let evs = vec![ev(
            1,
            1,
            Payload::ModuleReturned { module_call_id: 99 },
            Source::PythonSidecar,
        )];
        let r = compute(evs).unwrap();
        assert_eq!(r.diagnostics.as_ref().unwrap().malformed_returns, 1);
    }

    #[test]
    fn entered_without_returned_is_malformed() {
        let evs = vec![ev(
            1,
            1,
            Payload::ModuleEntered {
                module_call_id: 1,
                module_def_id: 1,
                qualname: "X".into(),
                class_name: "X".into(),
                parent_call_id: None,
                depth: 0,
                fields: Default::default(),
            },
            Source::PythonSidecar,
        )];
        let r = compute(evs).unwrap();
        assert_eq!(r.diagnostics.as_ref().unwrap().malformed_returns, 1);
    }

    #[test]
    fn ops_attribution_to_module_leaf() {
        let evs = vec![
            ev(
                1,
                50,
                Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "Block".into(),
                    class_name: "Block".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                60,
                Payload::ModuleEntered {
                    module_call_id: 2,
                    module_def_id: 2,
                    qualname: "Linear".into(),
                    class_name: "Linear".into(),
                    parent_call_id: Some(1),
                    depth: 1,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                3,
                100,
                Payload::MlxEvalEntered {
                    call_id: 7,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1, 2],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                4,
                110,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                5,
                120,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 1000,
                },
                Source::MetalHook,
            ),
            ev(
                6,
                121,
                Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![op_sample("Matmul", 700, 1), op_sample("Softmax", 200, 1)],
                },
                Source::MetalHook,
            ),
            ev(
                7,
                200,
                Payload::MlxEvalReturned {
                    call_id: 7,
                    duration_ns: 100,
                    was_async: false,
                },
                Source::PythonSidecar,
            ),
            ev(
                8,
                210,
                Payload::ModuleReturned { module_call_id: 2 },
                Source::PythonSidecar,
            ),
            ev(
                9,
                220,
                Payload::ModuleReturned { module_call_id: 1 },
                Source::PythonSidecar,
            ),
        ];
        let r = compute(evs).unwrap();
        let block = find_child(&r, "Block");
        let lin = block
            .children
            .iter()
            .find(|c| c.qualname == "Linear")
            .unwrap();
        assert_eq!(lin.ops.len(), 2);
        assert_eq!(lin.ops[0].name, "Matmul");
        assert_eq!(lin.ops[0].gpu_ns, 700);
        assert_eq!(lin.ops[1].name, "Softmax");
        assert!(block.ops.is_empty(), "ops should not propagate to parent");
    }

    #[test]
    fn ops_under_unscoped() {
        let evs = vec![
            ev(
                1,
                100,
                Payload::MlxEvalEntered {
                    call_id: 1,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                110,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                3,
                120,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 500,
                },
                Source::MetalHook,
            ),
            ev(
                4,
                121,
                Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![op_sample("Matmul", 400, 1), op_sample("Cast", 100, 2)],
                },
                Source::MetalHook,
            ),
            ev(
                5,
                200,
                Payload::MlxEvalReturned {
                    call_id: 1,
                    duration_ns: 100,
                    was_async: false,
                },
                Source::PythonSidecar,
            ),
        ];
        let r = compute(evs).unwrap();
        let u = find_child(&r, UNSCOPED);
        assert_eq!(u.ops.len(), 2);
        assert_eq!(u.ops[0].name, "Matmul");
    }

    /// Names deliberately out of alphabetical order, all at the same time:
    /// encoder time split pro rata gives exact ties on real runs (#310).
    const TIED_OPS: [&str; 8] = ["Hh", "Cc", "Ff", "Aa", "Gg", "Bb", "Ee", "Dd"];

    fn cb_with_ops(seq: u64, ts: u64, cb_id: u64, ops: Vec<OpSample>) -> Vec<Event> {
        let mut evs = cb_lifecycle(seq, ts, cb_id, "unused", 0);
        evs[1] = ev(
            seq + 1,
            ts + 5,
            Payload::MetalCbCompleted {
                cb_id,
                queue_id: 1,
                status: 4,
                error_code: None,
                error_domain: None,
                error_message: None,
                in_flight_ns: 1_000_000,
            },
            Source::MetalHook,
        );
        evs[2] = ev(
            seq + 2,
            ts + 6,
            Payload::MetalCbOps { cb_id, ops },
            Source::MetalHook,
        );
        evs
    }

    fn tied_ops() -> Vec<OpSample> {
        let mut ops = vec![op_sample("Big", 500, 1)];
        ops.extend(TIED_OPS.iter().map(|n| op_sample(n, 100, 1)));
        ops
    }

    fn op_names(ops: &[OpAttribution]) -> Vec<&str> {
        ops.iter().map(|o| o.name.as_str()).collect()
    }

    const TIED_OPS_SORTED: [&str; 9] = ["Big", "Aa", "Bb", "Cc", "Dd", "Ee", "Ff", "Gg", "Hh"];

    /// #310: ops come out of a HashMap; sorting by time alone left tied ops
    /// in that map's per-process order, so the table, and which op survived
    /// `--top-ops`, changed from run to run.
    #[test]
    fn tied_module_ops_sort_by_name() {
        let mut events = vec![module_entered(1, 10, 1, "Linear", None)];
        events.extend(eval_pair(2, 100, 105, 7, 1));
        events.extend(cb_with_ops(10, 101, 0xa, tied_ops()));
        let root = compute(events).unwrap();
        let lin = find_child(&root, "Linear");
        assert_eq!(op_names(&lin.ops), TIED_OPS_SORTED);
    }

    fn apportioned(mut op: OpSample, ns: u64) -> OpSample {
        op.apportioned_ns = Some(ns);
        op
    }

    /// #314: per-op apportioned time survives aggregation across CBs and
    /// into the module leaf.
    #[test]
    fn module_ops_sum_their_apportioned_time() {
        let mut events = vec![module_entered(1, 10, 1, "Linear", None)];
        events.extend(eval_pair(2, 100, 105, 7, 1));
        events.extend(cb_with_ops(
            10,
            101,
            0xa,
            vec![
                apportioned(op_sample("Gemm", 600, 1), 600),
                apportioned(op_sample("Add", 400, 1), 400),
            ],
        ));
        events.extend(cb_with_ops(
            20,
            102,
            0xb,
            vec![apportioned(op_sample("Gemm", 500, 1), 0)],
        ));
        let root = compute(events).unwrap();
        let lin = find_child(&root, "Linear");
        let gemm = lin.ops.iter().find(|o| o.name == "Gemm").unwrap();
        assert_eq!((gemm.gpu_ns, gemm.apportioned_ns), (1100, 600));
        let add = lin.ops.iter().find(|o| o.name == "Add").unwrap();
        assert_eq!((add.gpu_ns, add.apportioned_ns), (400, 400));
    }

    #[test]
    fn apportioned_ops_measure_the_session_share() {
        let mut events = cb_with_ops(
            10,
            101,
            0xa,
            vec![
                apportioned(op_sample("Gemm", 600, 1), 600),
                apportioned(op_sample("Add", 200, 1), 200),
            ],
        );
        events.extend(cb_with_ops(
            20,
            102,
            0xb,
            vec![apportioned(op_sample("Gemm", 1200, 1), 0)],
        ));
        let est = ApportionedOps::detect(&events).unwrap();
        assert_eq!((est.apportioned_ns, est.total_ns), (800, 2000));
        let advice = est.advice().unwrap();
        assert!(advice.contains("40%"), "{advice}");
        assert!(advice.contains("--exact-ops"), "{advice}");
    }

    /// Sessions recorded before the hook reported it: unknown, so silent.
    #[test]
    fn legacy_ops_have_no_apportioned_estimate() {
        let events = cb_with_ops(10, 101, 0xa, vec![op_sample("Gemm", 600, 1)]);
        assert_eq!(ApportionedOps::detect(&events), None);
    }

    /// A few percent estimated does not change any conclusion; say nothing.
    #[test]
    fn small_apportioned_share_gives_no_advice() {
        let events = cb_with_ops(
            10,
            101,
            0xa,
            vec![
                apportioned(op_sample("Gemm", 990, 1), 0),
                apportioned(op_sample("Add", 10, 1), 10),
            ],
        );
        let est = ApportionedOps::detect(&events).unwrap();
        assert_eq!(est.advice(), None);
    }

    #[test]
    fn tied_unscoped_ops_sort_by_name() {
        let events = cb_with_ops(10, 101, 0xa, tied_ops());
        let root = compute(events).unwrap();
        let u = find_child(&root, UNSCOPED);
        assert_eq!(op_names(&u.ops), TIED_OPS_SORTED);
    }

    /// #310: roots were collected by iterating the call map. Repeated
    /// top-level calls with the same GPU time (one per denoise step) must
    /// stay in the order they ran.
    #[test]
    fn tied_roots_keep_call_order() {
        let mut events = Vec::new();
        for i in 0..8u64 {
            let t = 1_000 + i * 2_000_000;
            events.push(module_entered(
                10 * i + 1,
                t,
                i + 1,
                &format!("step{i}"),
                None,
            ));
            events.extend(eval_pair(10 * i + 2, t + 10, t + 15, 100 + i, i + 1));
            events.extend(cb_lifecycle(10 * i + 4, t + 11, 0xa0 + i, "Op", 50));
        }
        let root = compute(events).unwrap();
        let names: Vec<&str> = root.children.iter().map(|c| c.qualname.as_str()).collect();
        assert_eq!(
            names,
            (0..8).map(|i| format!("step{i}")).collect::<Vec<_>>(),
            "tree: {root:#?}"
        );
    }

    #[test]
    fn ops_merge_dedup_by_name_across_cbs() {
        let evs = vec![
            ev(
                1,
                50,
                Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 1,
                    qualname: "Linear".into(),
                    class_name: "Linear".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields: Default::default(),
                },
                Source::PythonSidecar,
            ),
            ev(
                2,
                100,
                Payload::MlxEvalEntered {
                    call_id: 7,
                    array_count: 1,
                    stream: "gpu".into(),
                    module_stack: vec![1],
                    stack_frames: vec![],
                },
                Source::PythonSidecar,
            ),
            ev(
                3,
                110,
                Payload::MetalCbCommitted {
                    cb_id: 9,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                4,
                120,
                Payload::MetalCbCompleted {
                    cb_id: 9,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 500,
                },
                Source::MetalHook,
            ),
            ev(
                5,
                121,
                Payload::MetalCbOps {
                    cb_id: 9,
                    ops: vec![op_sample("Matmul", 300, 1)],
                },
                Source::MetalHook,
            ),
            ev(
                6,
                130,
                Payload::MetalCbCommitted {
                    cb_id: 10,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                7,
                140,
                Payload::MetalCbCompleted {
                    cb_id: 10,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 200,
                },
                Source::MetalHook,
            ),
            ev(
                8,
                141,
                Payload::MetalCbOps {
                    cb_id: 10,
                    ops: vec![op_sample("Matmul", 300, 2)],
                },
                Source::MetalHook,
            ),
            ev(
                9,
                200,
                Payload::MlxEvalReturned {
                    call_id: 7,
                    duration_ns: 100,
                    was_async: false,
                },
                Source::PythonSidecar,
            ),
            ev(
                10,
                210,
                Payload::ModuleReturned { module_call_id: 1 },
                Source::PythonSidecar,
            ),
        ];
        let r = compute(evs).unwrap();
        let lin = find_child(&r, "Linear");
        assert_eq!(lin.ops.len(), 1);
        assert_eq!(lin.ops[0].gpu_ns, 600);
        assert_eq!(lin.ops[0].count, 3);
    }

    #[test]
    fn cb_without_ops_partial_increments_diagnostic() {
        let evs = vec![
            ev(
                1,
                100,
                Payload::MetalCbCommitted {
                    cb_id: 1,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                2,
                110,
                Payload::MetalCbCompleted {
                    cb_id: 1,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 100,
                },
                Source::MetalHook,
            ),
            ev(
                3,
                111,
                Payload::MetalCbOps {
                    cb_id: 1,
                    ops: vec![op_sample("Matmul", 80, 1)],
                },
                Source::MetalHook,
            ),
            ev(
                4,
                120,
                Payload::MetalCbCommitted {
                    cb_id: 2,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                5,
                130,
                Payload::MetalCbCompleted {
                    cb_id: 2,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 50,
                },
                Source::MetalHook,
            ),
            // cb_id 2 has NO MetalCbOps — should be counted
        ];
        let r = compute(evs).unwrap();
        assert_eq!(r.diagnostics.as_ref().unwrap().ops_cbs_without_samples, 1);
    }

    #[test]
    fn cb_without_ops_legacy_mode_silent() {
        let evs = vec![
            ev(
                1,
                100,
                Payload::MetalCbCommitted {
                    cb_id: 1,
                    queue_id: 1,
                    queue_depth: 1,
                    label: None,
                },
                Source::MetalHook,
            ),
            ev(
                2,
                110,
                Payload::MetalCbCompleted {
                    cb_id: 1,
                    queue_id: 1,
                    status: 4,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 100,
                },
                Source::MetalHook,
            ),
        ];
        let r = compute(evs).unwrap();
        assert_eq!(r.diagnostics.as_ref().unwrap().ops_cbs_without_samples, 0);
    }

    fn sample_breakdown() -> ModuleBreakdown {
        ModuleBreakdown {
            qualname: "<root>".into(),
            class_name: "".into(),
            calls: 0,
            gpu_ns_self: 0,
            gpu_ns_subtree: 1500,
            eval_count: 0,
            cb_count: 0,
            children: vec![ModuleBreakdown {
                qualname: "Block".into(),
                class_name: "Block".into(),
                calls: 1,
                gpu_ns_self: 0,
                gpu_ns_subtree: 1500,
                eval_count: 0,
                cb_count: 0,
                children: vec![ModuleBreakdown {
                    qualname: "Linear".into(),
                    class_name: "Linear".into(),
                    calls: 1,
                    gpu_ns_self: 1500,
                    gpu_ns_subtree: 1500,
                    eval_count: 1,
                    cb_count: 1,
                    children: vec![],
                    ops: vec![],
                    diagnostics: None,
                    fields: Default::default(),
                }],
                ops: vec![],
                diagnostics: None,
                fields: Default::default(),
            }],
            ops: vec![],
            diagnostics: Some(Diagnostics::default()),
            fields: Default::default(),
        }
    }

    fn fixture_with_ops(ops: Vec<OpAttribution>) -> ModuleBreakdown {
        ModuleBreakdown {
            qualname: "<root>".into(),
            class_name: "".into(),
            calls: 0,
            gpu_ns_self: 0,
            gpu_ns_subtree: 1500,
            eval_count: 0,
            cb_count: 0,
            children: vec![ModuleBreakdown {
                qualname: "Linear".into(),
                class_name: "Linear".into(),
                calls: 1,
                gpu_ns_self: 1500,
                gpu_ns_subtree: 1500,
                eval_count: 1,
                cb_count: 1,
                children: vec![],
                ops,
                diagnostics: None,
                fields: Default::default(),
            }],
            ops: vec![],
            diagnostics: Some(Diagnostics::default()),
            fields: Default::default(),
        }
    }

    #[test]
    fn render_table_shows_qualnames_and_durations() {
        let s = render_table(&sample_breakdown(), 10, 6, 5, true);
        assert!(s.contains("Block"));
        assert!(s.contains("Linear"));
        assert!(s.contains("1.500")); // 1500 ns formatted as us
    }

    #[test]
    fn render_table_includes_op_lines_by_default() {
        let r = fixture_with_ops(vec![
            OpAttribution {
                name: "Matmul".into(),
                gpu_ns: 1200,
                count: 1,
                symbol: None,
                kind: None,
                apportioned_ns: 0,
            },
            OpAttribution {
                name: "Softmax".into(),
                gpu_ns: 300,
                count: 1,
                symbol: None,
                kind: None,
                apportioned_ns: 0,
            },
        ]);
        let s = render_table(&r, 10, 6, 5, true);
        assert!(s.contains("Matmul"));
        assert!(s.contains("Softmax"));
        assert!(s.contains("op:"));
    }

    #[test]
    fn render_table_prefers_symbol_over_fingerprint() {
        let r = fixture_with_ops(vec![
            OpAttribution {
                name: "K_7300_0x0x0".into(),
                gpu_ns: 1200,
                count: 1,
                symbol: Some("v_copyint32float32".into()),
                kind: None,
                apportioned_ns: 0,
            },
            OpAttribution {
                name: "K_6400_32x129x1".into(),
                gpu_ns: 300,
                count: 1,
                symbol: None,
                kind: None,
                apportioned_ns: 0,
            },
        ]);
        let s = render_table(&r, 10, 6, 5, true);
        assert!(s.contains("op:v_copyint32float32"));
        assert!(!s.contains("op:K_7300_0x0x0"));
        // Fingerprint stays as fallback when no symbol resolved.
        assert!(s.contains("op:K_6400_32x129x1"));
    }

    #[test]
    fn render_ops_flat_prefers_symbol_in_name_mode() {
        let r = fixture_with_ops(vec![OpAttribution {
            name: "K_7300_0x0x0".into(),
            gpu_ns: 1200,
            count: 1,
            symbol: Some("v_copyint32float32".into()),
            kind: None,
            apportioned_ns: 0,
        }]);
        let s = render_ops_flat(&r, OpGroupBy::Name, 10);
        assert!(s.contains("v_copyint32float32"));
        assert!(!s.contains("K_7300_0x0x0"));
    }

    #[test]
    fn render_table_no_ops_flag_hides_them() {
        let r = fixture_with_ops(vec![OpAttribution {
            name: "Matmul".into(),
            gpu_ns: 1200,
            count: 1,
            symbol: None,
            kind: None,
            apportioned_ns: 0,
        }]);
        let s = render_table(&r, 10, 6, 5, false);
        assert!(!s.contains("Matmul"));
    }

    #[test]
    fn render_table_top_ops_caps_at_n() {
        let mut ops = Vec::new();
        for i in 0..10u64 {
            ops.push(OpAttribution {
                name: format!("Op{i}"),
                gpu_ns: 1000 - i * 10,
                count: 1,
                symbol: None,
                kind: None,
                apportioned_ns: 0,
            });
        }
        let r = fixture_with_ops(ops);
        let s = render_table(&r, 10, 6, 3, true);
        assert!(s.contains("Op0"));
        assert!(s.contains("Op2"));
        assert!(!s.contains("Op3"));
    }

    #[test]
    fn render_chrome_trace_is_valid_json_with_complete_events() {
        let json = render_chrome_trace(&sample_breakdown());
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let arr = parsed["traceEvents"].as_array().unwrap();
        assert!(arr.iter().any(|e| e["name"] == "Linear" && e["ph"] == "X"));
        assert_eq!(parsed["displayTimeUnit"], "us");
    }

    /// #243: a node's op slices and its children share the child track
    /// (`tid = depth + 1`); both started at the node's start, so viewers
    /// nested them wrongly. Slices on one track must never overlap.
    #[test]
    fn render_chrome_trace_slices_on_a_track_do_not_overlap() {
        let node = |name: &str, self_ns: u64, children: Vec<ModuleBreakdown>, ops| {
            let subtree = self_ns
                + children
                    .iter()
                    .map(|c: &ModuleBreakdown| c.gpu_ns_subtree)
                    .sum::<u64>();
            ModuleBreakdown {
                qualname: name.into(),
                class_name: String::new(),
                calls: 1,
                gpu_ns_self: self_ns,
                gpu_ns_subtree: subtree,
                eval_count: 0,
                cb_count: 0,
                children,
                ops,
                diagnostics: None,
                fields: Default::default(),
            }
        };
        let op = OpAttribution {
            name: "Matmul".into(),
            gpu_ns: 1_000_000,
            count: 1,
            symbol: None,
            kind: None,
            apportioned_ns: 0,
        };
        let child = node("Child", 2_000_000, vec![], vec![]);
        let parent = node("Parent", 1_000_000, vec![child], vec![op]);
        let root = node("<root>", 0, vec![parent], vec![]);

        let json = render_chrome_trace(&root);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let mut track: Vec<(u64, u64)> = parsed["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["tid"] == 1)
            .map(|e| (e["ts"].as_u64().unwrap(), e["dur"].as_u64().unwrap()))
            .collect();
        track.sort();
        assert_eq!(track.len(), 2, "child slice + op slice: {track:?}");
        assert!(track[0].0 + track[0].1 <= track[1].0, "overlap: {track:?}");
    }

    #[test]
    fn render_chrome_trace_includes_op_events() {
        let r = fixture_with_ops(vec![OpAttribution {
            name: "Matmul".into(),
            gpu_ns: 1000,
            count: 1,
            symbol: None,
            kind: None,
            apportioned_ns: 0,
        }]);
        let json = render_chrome_trace(&r);
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let arr = parsed["traceEvents"].as_array().unwrap();
        assert!(arr
            .iter()
            .any(|e| e["name"] == "Matmul" && e["cat"] == "op"));
    }

    #[test]
    fn render_ops_flat_groups_by_name() {
        let root = ModuleBreakdown {
            qualname: "<root>".into(),
            class_name: "".into(),
            calls: 0,
            gpu_ns_self: 0,
            gpu_ns_subtree: 3000,
            eval_count: 0,
            cb_count: 0,
            children: vec![
                ModuleBreakdown {
                    qualname: "A".into(),
                    class_name: "A".into(),
                    calls: 1,
                    gpu_ns_self: 1500,
                    gpu_ns_subtree: 1500,
                    eval_count: 1,
                    cb_count: 1,
                    children: vec![],
                    ops: vec![OpAttribution {
                        name: "Matmul".into(),
                        gpu_ns: 1000,
                        count: 1,
                        symbol: None,
                        kind: None,
                        apportioned_ns: 0,
                    }],
                    diagnostics: None,
                    fields: Default::default(),
                },
                ModuleBreakdown {
                    qualname: "B".into(),
                    class_name: "B".into(),
                    calls: 1,
                    gpu_ns_self: 1500,
                    gpu_ns_subtree: 1500,
                    eval_count: 1,
                    cb_count: 1,
                    children: vec![],
                    ops: vec![
                        OpAttribution {
                            name: "Matmul".into(),
                            gpu_ns: 500,
                            count: 2,
                            symbol: None,
                            kind: None,
                            apportioned_ns: 0,
                        },
                        OpAttribution {
                            name: "Softmax".into(),
                            gpu_ns: 200,
                            count: 1,
                            symbol: None,
                            kind: None,
                            apportioned_ns: 0,
                        },
                    ],
                    diagnostics: None,
                    fields: Default::default(),
                },
            ],
            ops: vec![],
            diagnostics: Some(Diagnostics::default()),
            fields: Default::default(),
        };
        let s = render_ops_flat(&root, OpGroupBy::Name, 10);
        assert!(s.contains("Matmul"));
        assert!(s.contains("1.500")); // 1500 ns formatted as us → "1.500"
        assert!(s.contains("Softmax"));
    }

    fn node(name: &str, self_ns: u64, children: Vec<ModuleBreakdown>) -> ModuleBreakdown {
        let subtree = self_ns + children.iter().map(|c| c.gpu_ns_subtree).sum::<u64>();
        ModuleBreakdown {
            qualname: name.into(),
            class_name: name.into(),
            calls: 1,
            gpu_ns_self: self_ns,
            gpu_ns_subtree: subtree,
            eval_count: 0,
            cb_count: 0,
            children,
            ops: vec![],
            diagnostics: None,
            fields: Default::default(),
        }
    }

    /// #270: rows were sorted globally by subtree time but indented by
    /// depth, so a strong parent's children printed after the next parent
    /// and read as its children (`HunYuanDiTPlain` under `stage2-texture`).
    #[test]
    fn render_table_keeps_children_under_their_parent() {
        let root = node(
            "<root>",
            0,
            vec![
                node(
                    "stage1",
                    0,
                    vec![node("dit_a", 30, vec![]), node("dit_b", 20, vec![])],
                ),
                node("stage2", 40, vec![]),
            ],
        );
        let out = render_table(&root, 4, 6, 0, false);
        let names: Vec<&str> = out
            .lines()
            .skip(2)
            .map(|l| l.split_whitespace().next().unwrap_or(""))
            .filter(|n| !n.is_empty() && *n != "diagnostics:")
            .collect();
        assert_eq!(names, vec!["stage1", "dit_a", "dit_b", "stage2"]);
    }

    #[test]
    fn render_ops_flat_groups_by_kind() {
        // Two ops with different kernel names but the same kind "Matmul".
        // In Kind mode they should collapse into a single "Matmul" row and
        // the individual kernel names must not appear in the output.
        let root = ModuleBreakdown {
            qualname: "<root>".into(),
            class_name: "".into(),
            calls: 0,
            gpu_ns_self: 0,
            gpu_ns_subtree: 1500,
            eval_count: 0,
            cb_count: 0,
            children: vec![
                ModuleBreakdown {
                    qualname: "A".into(),
                    class_name: "A".into(),
                    calls: 1,
                    gpu_ns_self: 800,
                    gpu_ns_subtree: 800,
                    eval_count: 1,
                    cb_count: 1,
                    children: vec![],
                    ops: vec![OpAttribution {
                        name: "gemm_kernel_0".into(),
                        gpu_ns: 800,
                        count: 1,
                        symbol: Some("gemm_kernel_0".into()),
                        kind: Some("Matmul".into()),
                        apportioned_ns: 0,
                    }],
                    diagnostics: None,
                    fields: Default::default(),
                },
                ModuleBreakdown {
                    qualname: "B".into(),
                    class_name: "B".into(),
                    calls: 1,
                    gpu_ns_self: 700,
                    gpu_ns_subtree: 700,
                    eval_count: 1,
                    cb_count: 1,
                    children: vec![],
                    ops: vec![OpAttribution {
                        name: "gemm_kernel_1".into(),
                        gpu_ns: 700,
                        count: 2,
                        symbol: Some("gemm_kernel_1".into()),
                        kind: Some("Matmul".into()),
                        apportioned_ns: 0,
                    }],
                    diagnostics: None,
                    fields: Default::default(),
                },
            ],
            ops: vec![],
            diagnostics: Some(Diagnostics::default()),
            fields: Default::default(),
        };
        let s = render_ops_flat(&root, OpGroupBy::Kind, 10);
        assert!(s.contains("Matmul"), "Kind row 'Matmul' must appear");
        assert!(
            !s.contains("gemm_kernel_0"),
            "individual kernel name must not appear in Kind mode"
        );
        assert!(
            !s.contains("gemm_kernel_1"),
            "individual kernel name must not appear in Kind mode"
        );
    }

    #[test]
    fn aggregate_ops_flat_by_kind_collapses_kernels() {
        // Build a root with two matmul-kind ops (different names/symbols) + one other.
        let root = ModuleBreakdown {
            qualname: "root".into(),
            class_name: String::new(),
            calls: 0,
            gpu_ns_self: 0,
            gpu_ns_subtree: 0,
            eval_count: 0,
            cb_count: 0,
            ops: vec![
                OpAttribution {
                    name: "gemm_a".into(),
                    gpu_ns: 100,
                    count: 1,
                    symbol: Some("gemm_a".into()),
                    kind: Some("Matmul".into()),
                    apportioned_ns: 0,
                },
                OpAttribution {
                    name: "gemm_b".into(),
                    gpu_ns: 50,
                    count: 2,
                    symbol: Some("gemm_b".into()),
                    kind: Some("Matmul".into()),
                    apportioned_ns: 0,
                },
                OpAttribution {
                    name: "K_ff00".into(),
                    gpu_ns: 30,
                    count: 1,
                    symbol: None,
                    kind: None,
                    apportioned_ns: 0,
                },
            ],
            children: vec![],
            diagnostics: None,
            fields: Default::default(),
        };

        let kind_rows = aggregate_ops_flat(&root, OpGroupBy::Kind);
        let mm = kind_rows
            .iter()
            .find(|r| r.key == "Matmul")
            .expect("Matmul row");
        assert_eq!(mm.gpu_ns, 150);
        assert_eq!(mm.count, 3);
        assert!(mm.symbol.is_none(), "kind mode drops symbol");
        // unresolved kernel falls back to its name as its own row
        assert!(kind_rows.iter().any(|r| r.key == "K_ff00"));

        let by_name = aggregate_ops_flat(&root, OpGroupBy::Name);
        assert!(by_name.iter().any(|r| r.key == "gemm_a"));
        assert!(by_name.iter().any(|r| r.key == "gemm_b"));
        // sorted desc by gpu_ns
        assert!(by_name.windows(2).all(|w| w[0].gpu_ns >= w[1].gpu_ns));
    }

    #[test]
    fn aggregate_ops_flat_by_kind_falls_back_to_symbol_before_name() {
        // Unresolved-kind op WITH a symbol: the kind row must use the
        // human-readable symbol, not the raw K_<addr> name (issue #193).
        let root = ModuleBreakdown {
            qualname: "root".into(),
            class_name: String::new(),
            calls: 0,
            gpu_ns_self: 0,
            gpu_ns_subtree: 0,
            eval_count: 0,
            cb_count: 0,
            ops: vec![OpAttribution {
                name: "K_4000_0x0x0".into(),
                gpu_ns: 100,
                count: 1,
                symbol: Some("weird_new_kernel_bf16".into()),
                kind: None,
                apportioned_ns: 0,
            }],
            children: vec![],
            diagnostics: None,
            fields: Default::default(),
        };
        let kind_rows = aggregate_ops_flat(&root, OpGroupBy::Kind);
        assert_eq!(kind_rows.len(), 1);
        assert_eq!(kind_rows[0].key, "weird_new_kernel_bf16");

        let mut node = root;
        apply_op_group_by(&mut node, OpGroupBy::Kind);
        assert_eq!(node.ops.len(), 1);
        assert_eq!(node.ops[0].name, "weird_new_kernel_bf16");
    }

    #[test]
    fn compute_propagates_fields_into_module_breakdown() {
        use smeltr_core::event::{Event, FieldValue, Payload, Source};
        use std::collections::BTreeMap;
        use uuid::Uuid;

        let mut fields = BTreeMap::new();
        fields.insert("layer".into(), FieldValue::Int(3));
        fields.insert("kind".into(), FieldValue::String("matmul".into()));

        let events = vec![
            Event {
                ts_mono_ns: 1_000_000,
                ts_wall_ns: 0,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 1,
                payload: Payload::ModuleEntered {
                    module_call_id: 1,
                    module_def_id: 0,
                    qualname: "forward".into(),
                    class_name: "Scope".into(),
                    parent_call_id: None,
                    depth: 0,
                    fields,
                },
            },
            Event {
                ts_mono_ns: 2_000_000,
                ts_wall_ns: 0,
                session_id: Uuid::nil(),
                source: Source::PythonSidecar,
                pid: None,
                seq: 2,
                payload: Payload::ModuleReturned { module_call_id: 1 },
            },
        ];
        let root = compute(events).unwrap();
        let forward = root
            .children
            .iter()
            .find(|c| c.qualname == "forward")
            .expect("forward child");
        assert_eq!(forward.fields.get("layer"), Some(&FieldValue::Int(3)));
        assert_eq!(
            forward.fields.get("kind"),
            Some(&FieldValue::String("matmul".into()))
        );
    }

    fn leaf_with_ops(qualname: &str, ops: Vec<OpAttribution>) -> ModuleBreakdown {
        ModuleBreakdown {
            qualname: qualname.into(),
            class_name: String::new(),
            calls: 1,
            gpu_ns_self: 0,
            gpu_ns_subtree: 0,
            eval_count: 0,
            cb_count: 0,
            children: vec![],
            ops,
            diagnostics: None,
            fields: Default::default(),
        }
    }

    #[test]
    fn apply_op_group_by_kind_regroups_each_node() {
        // Build a parent with a child; both have matmul kernels + one unresolved.
        let mut root = leaf_with_ops(
            "root",
            vec![
                OpAttribution {
                    name: "gemm_a".into(),
                    gpu_ns: 100,
                    count: 1,
                    symbol: Some("gemm_a".into()),
                    kind: Some("Matmul".into()),
                    apportioned_ns: 0,
                },
                OpAttribution {
                    name: "gemm_b".into(),
                    gpu_ns: 50,
                    count: 2,
                    symbol: Some("gemm_b".into()),
                    kind: Some("Matmul".into()),
                    apportioned_ns: 0,
                },
                OpAttribution {
                    name: "K_ff00".into(),
                    gpu_ns: 30,
                    count: 1,
                    symbol: None,
                    kind: None,
                    apportioned_ns: 0,
                },
            ],
        );
        let child = leaf_with_ops(
            "child",
            vec![OpAttribution {
                name: "gemm_c".into(),
                gpu_ns: 10,
                count: 1,
                symbol: Some("gemm_c".into()),
                kind: Some("Matmul".into()),
                apportioned_ns: 0,
            }],
        );
        root.children.push(child);

        apply_op_group_by(&mut root, OpGroupBy::Kind);

        let mm = root
            .ops
            .iter()
            .find(|o| o.name == "Matmul")
            .expect("Matmul row");
        assert_eq!(mm.gpu_ns, 150);
        assert_eq!(mm.count, 3);
        assert!(mm.symbol.is_none());
        assert!(root.ops.iter().any(|o| o.name == "K_ff00")); // fallback row kept
                                                              // descending sort: Matmul (150) before K_ff00 (30)
        assert!(root.ops[0].gpu_ns >= root.ops[root.ops.len() - 1].gpu_ns);
        // child node regrouped too
        assert_eq!(root.children[0].ops.len(), 1);
        assert_eq!(root.children[0].ops[0].name, "Matmul");
    }

    #[test]
    fn apply_op_group_by_name_is_noop() {
        let mut root = leaf_with_ops(
            "root",
            vec![OpAttribution {
                name: "gemm_a".into(),
                gpu_ns: 100,
                count: 1,
                symbol: Some("gemm_a".into()),
                kind: Some("Matmul".into()),
                apportioned_ns: 0,
            }],
        );
        let before = root.ops.clone();
        apply_op_group_by(&mut root, OpGroupBy::Name);
        assert_eq!(root.ops, before);
    }

    #[test]
    fn compute_distinguishes_siblings_by_fields() {
        use smeltr_core::event::{Event, FieldValue, Payload, Source};
        use std::collections::BTreeMap;
        use uuid::Uuid;

        let make_pass = |seq: u64, ts: u64, cid: u64, idx: i64| Event {
            ts_mono_ns: ts,
            ts_wall_ns: 0,
            session_id: Uuid::nil(),
            source: Source::PythonSidecar,
            pid: None,
            seq,
            payload: Payload::ModuleEntered {
                module_call_id: cid,
                module_def_id: 0,
                qualname: "inner.pass".into(),
                class_name: "Scope".into(),
                parent_call_id: None,
                depth: 0,
                fields: {
                    let mut m = BTreeMap::new();
                    m.insert("pass_idx".into(), FieldValue::Int(idx));
                    m
                },
            },
        };
        let ret = |seq: u64, ts: u64, cid: u64| Event {
            ts_mono_ns: ts,
            ts_wall_ns: 0,
            session_id: Uuid::nil(),
            source: Source::PythonSidecar,
            pid: None,
            seq,
            payload: Payload::ModuleReturned {
                module_call_id: cid,
            },
        };

        let events = vec![
            make_pass(1, 100, 1, 0),
            ret(2, 200, 1),
            make_pass(3, 300, 2, 1),
            ret(4, 400, 2),
            make_pass(5, 500, 3, 2),
            ret(6, 600, 3),
        ];
        let root = compute(events).unwrap();
        let passes: Vec<&ModuleBreakdown> = root
            .children
            .iter()
            .filter(|c| c.qualname == "inner.pass")
            .collect();
        assert_eq!(passes.len(), 3, "three sibling inner.pass nodes");
        let idxs: Vec<&FieldValue> = passes
            .iter()
            .map(|p| p.fields.get("pass_idx").expect("pass_idx present"))
            .collect();
        assert!(idxs.contains(&&FieldValue::Int(0)));
        assert!(idxs.contains(&&FieldValue::Int(1)));
        assert!(idxs.contains(&&FieldValue::Int(2)));
    }

    /// #127: Metal recycles command-buffer allocations, so one `cb_id` spans
    /// many lifetimes. Each completion must get the ops sampled for ITS
    /// lifetime; indexing by id alone gave every completion the last
    /// lifetime's ops, multiplying op time ~29x on a real run.
    #[test]
    fn recycled_cb_id_does_not_share_ops_across_lifetimes() {
        let op = |ns: u64| OpSample {
            name: "k".into(),
            gpu_ns: ns,
            count: 1,
            symbol: None,
            apportioned_ns: None,
        };
        let evs = vec![
            ev(
                1,
                10,
                Payload::MetalCbCommitted {
                    cb_id: 7,
                    queue_id: 1,
                    label: None,
                    queue_depth: 0,
                },
                Source::MetalHook,
            ),
            ev(
                2,
                20,
                Payload::MetalCbCompleted {
                    cb_id: 7,
                    queue_id: 1,
                    status: 0,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 10,
                },
                Source::MetalHook,
            ),
            ev(
                3,
                21,
                Payload::MetalCbOps {
                    cb_id: 7,
                    ops: vec![op(100)],
                },
                Source::MetalHook,
            ),
            // Same pointer, reused for a second command buffer.
            ev(
                4,
                30,
                Payload::MetalCbCommitted {
                    cb_id: 7,
                    queue_id: 1,
                    label: None,
                    queue_depth: 0,
                },
                Source::MetalHook,
            ),
            ev(
                5,
                40,
                Payload::MetalCbCompleted {
                    cb_id: 7,
                    queue_id: 1,
                    status: 0,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 10,
                },
                Source::MetalHook,
            ),
            ev(
                6,
                41,
                Payload::MetalCbOps {
                    cb_id: 7,
                    ops: vec![op(5)],
                },
                Source::MetalHook,
            ),
        ];
        let r = completed_command_buffers(&evs);
        assert!(r.seen_any_cb_ops);
        assert_eq!(r.completed.len(), 2);
        let ns: Vec<u64> = r
            .completed
            .iter()
            .map(|cb| cb.ops.as_ref().map(|o| o[0].gpu_ns).unwrap_or(0))
            .collect();
        assert_eq!(ns, vec![100, 5], "each lifetime keeps its own ops");
    }

    /// A CB that completed without any `MetalCbOps` keeps `None`, which the
    /// caller reads as "no GPU work" once any CB in the session carried ops.
    #[test]
    fn completion_without_ops_stays_none() {
        let evs = vec![
            ev(
                1,
                10,
                Payload::MetalCbCommitted {
                    cb_id: 1,
                    queue_id: 1,
                    label: None,
                    queue_depth: 0,
                },
                Source::MetalHook,
            ),
            ev(
                2,
                20,
                Payload::MetalCbCompleted {
                    cb_id: 1,
                    queue_id: 1,
                    status: 0,
                    error_code: None,
                    error_domain: None,
                    error_message: None,
                    in_flight_ns: 10,
                },
                Source::MetalHook,
            ),
        ];
        let r = completed_command_buffers(&evs);
        assert_eq!(r.completed.len(), 1);
        assert!(r.completed[0].ops.is_none());
        assert!(!r.seen_any_cb_ops);
    }
}
