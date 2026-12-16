//! The flow model: what the flow view shows, derived from events alone.

mod flowkit;

use flowkit::*;
use smeltr_tui::flow::{
    FlowModel, FlowSet, FollowMode, GpuNow, MemoryMap, OpenedFile, Role, Scale, ScopeSegment,
    StepCard, FOOTPRINT_STALE_NS, LONG_LIVED_NS, MAX_MODELS, OPENED_FILES_CAP, SCOPE_SEGMENTS_CAP,
};
use uuid::Uuid;

fn ids(mem: &MemoryMap) -> Vec<u64> {
    mem.tiles.iter().map(|t| t.buffer_id).collect()
}

#[test]
fn buffers_split_into_tiles_and_a_small_aggregate() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(1, 10, 64 * MIB));
    m.ingest(&alloc(2, 11, 16 * MIB)); // exactly the threshold: a tile
    m.ingest(&alloc(3, 12, 16 * MIB - 1)); // just under: aggregated
    m.ingest(&alloc(4, 13, 4096));
    let mem = m.memory();
    assert_eq!(ids(&mem), vec![10, 11]);
    assert_eq!((mem.small_count, mem.small_bytes), (2, 16 * MIB - 1 + 4096));
    assert_eq!(mem.buffers_bytes, 64 * MIB + 16 * MIB + 16 * MIB - 1 + 4096);
}

#[test]
fn free_removes_and_unknown_free_is_ignored() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(1, 10, 64 * MIB));
    m.ingest(&free(2, 999));
    assert_eq!(m.memory().buffers_bytes, 64 * MIB);
    m.ingest(&free(3, 10));
    m.ingest(&free(4, 10));
    assert_eq!(m.memory().buffers_bytes, 0);
    assert!(m.memory().tiles.is_empty());
}

#[test]
fn reallocating_a_live_id_replaces_it() {
    // Metal recycles buffer addresses; a missed free must not double-count.
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(1, 10, 64 * MIB));
    m.ingest(&alloc(2, 10, 32 * MIB));
    let mem = m.memory();
    assert_eq!(mem.buffers_bytes, 32 * MIB);
    assert_eq!(mem.tiles.len(), 1);
    assert_eq!(mem.tiles[0].born_ns, 2);
}

#[test]
fn role_turns_long_lived_after_the_threshold_and_orders_first() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(0, 1, 32 * MIB));
    m.ingest(&alloc(LONG_LIVED_NS - 1, 2, 32 * MIB));
    assert!(m.memory().tiles.iter().all(|t| t.role == Role::Working));
    m.ingest(&alloc(LONG_LIVED_NS, 3, 32 * MIB)); // now_ns == LONG_LIVED_NS
    let mem = m.memory();
    assert_eq!(
        mem.tiles
            .iter()
            .map(|t| (t.buffer_id, t.role))
            .collect::<Vec<_>>(),
        vec![(1, Role::LongLived), (2, Role::Working), (3, Role::Working)]
    );
    assert_eq!(mem.long_lived_bytes, 32 * MIB);
}

#[test]
fn long_lived_tiles_come_first_whatever_their_ids() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(0, 9, 32 * MIB));
    m.ingest(&alloc(0, 3, 32 * MIB)); // same birth: ordered by id
    m.ingest(&alloc(LONG_LIVED_NS + 5, 1, 32 * MIB));
    assert_eq!(ids(&m.memory()), vec![3, 9, 1]);
}

#[test]
fn the_small_aggregate_is_split_by_role() {
    // Weights are mostly small tensors: on a real run a third of the live
    // bytes sat in buffers under 16 MiB, nearly all of them long-lived.
    let mut model = FlowModel::new(None);
    for id in 0..3 {
        model.ingest(&alloc(0, id, MIB));
    }
    model.ingest(&alloc(LONG_LIVED_NS + 5, 10, 2 * MIB));
    model.ingest(&alloc(LONG_LIVED_NS + 5, 11, 64 * MIB));
    let mem = model.memory();
    assert_eq!((mem.small_count, mem.small_bytes), (4, 5 * MIB));
    assert_eq!(mem.small_long_lived_bytes, 3 * MIB);
    assert_eq!(mem.long_lived_bytes, 3 * MIB);
}

#[test]
fn small_long_lived_buffers_count_in_the_long_lived_total() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(0, 1, 4096));
    m.ingest(&alloc(LONG_LIVED_NS, 2, 4096));
    assert_eq!(m.memory().long_lived_bytes, 4096);
}

#[test]
fn an_event_from_the_past_does_not_rewind_the_clock() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(0, 1, 32 * MIB));
    m.ingest(&alloc(LONG_LIVED_NS, 2, 32 * MIB));
    m.ingest(&free(5, 999)); // late, out of order
    assert_eq!(m.now_ns(), LONG_LIVED_NS);
    assert_eq!(m.memory().tiles[0].role, Role::LongLived);
}

#[test]
fn scale_prefers_physical_ram_then_gpu_budget_then_unknown() {
    let fresh = FlowModel::new(None).memory();
    assert_eq!((fresh.scale, fresh.scale_bytes), (Scale::Unknown, 0));
    let mut m = FlowModel::new(None);
    m.ingest(&devmem(1, 0, 26_800_603_136));
    assert_eq!(
        (m.memory().scale, m.memory().scale_bytes),
        (Scale::GpuBudget, 26_800_603_136)
    );
    let mut m = FlowModel::new(Some(machine(32 * GIB)));
    m.ingest(&devmem(1, 0, 26_800_603_136));
    let mem = m.memory();
    assert_eq!(
        (mem.scale, mem.scale_bytes, mem.budget_bytes),
        (Scale::PhysicalRam, 32 * GIB, Some(26_800_603_136))
    );
}

#[test]
fn partition_matches_the_measured_session_shape() {
    // Shape of session 88cdc564 at t=31 s: buffers 8.53, cache 1.10,
    // footprint 10.78 GiB.
    let mut m = FlowModel::new(Some(machine(32 * GIB)));
    m.ingest(&alloc(1, 1, 8 * GIB));
    m.ingest(&mlx_poll(2, 7 * GIB, GIB));
    m.ingest(&footprint(3, 100, 10 * GIB));
    m.set_system_in_use(Some(15 * GIB));
    let mem = m.memory();
    assert_eq!(mem.cache_bytes, Some(GIB));
    assert_eq!(mem.process_rest_bytes, Some(2 * GIB));
    assert_eq!(mem.other_bytes, Some(5 * GIB));
}

#[test]
fn unknown_system_use_is_none_not_zero() {
    let mut m = FlowModel::new(None);
    assert_eq!(m.memory().process_rest_bytes, None);
    assert_eq!(m.memory().cache_bytes, None);
    m.ingest(&footprint(1, 100, GIB));
    assert_eq!(m.memory().process_rest_bytes, Some(GIB));
    assert_eq!(m.memory().other_bytes, None);
    // System use known but no footprint yet: still unknown.
    let mut m = FlowModel::new(None);
    m.set_system_in_use(Some(GIB));
    assert_eq!(m.memory().other_bytes, None);
}

#[test]
fn cache_is_clamped_to_buffers_and_segments_never_exceed_the_bar() {
    let mut m = FlowModel::new(Some(machine(8 * GIB)));
    m.ingest(&alloc(1, 1, 6 * GIB));
    m.ingest(&mlx_poll(2, 0, 9 * GIB));
    m.ingest(&footprint(3, 100, 7 * GIB));
    m.set_system_in_use(Some(20 * GIB));
    let mem = m.memory();
    assert_eq!(mem.cache_bytes, Some(6 * GIB));
    assert_eq!(mem.buffers_bytes, 6 * GIB);
    assert_eq!(mem.process_rest_bytes, Some(GIB));
    assert_eq!(mem.other_bytes, Some(GIB)); // other shrinks first: 8 - 6 - 1
}

#[test]
fn when_buffers_alone_overflow_the_bar_the_rest_shrinks_to_nothing() {
    let mut m = FlowModel::new(Some(machine(4 * GIB)));
    m.ingest(&alloc(1, 1, 6 * GIB));
    m.ingest(&footprint(2, 100, 7 * GIB));
    m.set_system_in_use(Some(9 * GIB));
    let mem = m.memory();
    assert_eq!(mem.buffers_bytes, 6 * GIB); // never altered
    assert_eq!(mem.process_rest_bytes, Some(0));
    assert_eq!(mem.other_bytes, Some(0));
}

#[test]
fn footprint_sums_the_tree_and_drops_stale_pids() {
    let mut m = FlowModel::new(None);
    m.ingest(&footprint(0, 100, GIB));
    m.ingest(&footprint(0, 101, GIB));
    assert_eq!(m.memory().process_rest_bytes, Some(2 * GIB));
    m.ingest(&footprint(FOOTPRINT_STALE_NS, 100, GIB)); // 101 at the limit: kept
    assert_eq!(m.memory().process_rest_bytes, Some(2 * GIB));
    m.ingest(&footprint(FOOTPRINT_STALE_NS + 1, 100, GIB)); // 101 not seen again
    assert_eq!(m.memory().process_rest_bytes, Some(GIB));
}

#[test]
fn rebuild_equals_incremental_ingest() {
    let events = vec![
        alloc(1, 1, 64 * MIB),
        devmem(2, 64 * MIB, 26 * GIB),
        alloc(3, 2, 4096),
        free(4, 1),
        footprint(5, 100, GIB),
        mlx_poll(6, 0, 4096),
        model_load(7, "/hub/unet.safetensors", 3 * GIB),
        entered(SEC, 100, None, "denoise"),
        entered(SEC + 1, 200, Some(100), "UNet"),
        committed(SEC + 2, 1),
        scheduled(SEC + 3, 1),
        mark(2 * SEC, "halfway"),
        completed(3 * SEC, 1),
        scheduled(4 * SEC, 2),
        devmem(5 * SEC, 80 * MIB, 26 * GIB),
        footprint_io(6 * SEC, 100, 10 * MIB, SEC),
        cores(6 * SEC, &[100, 900], 1),
        footprint_io(8 * SEC, 100, 210 * MIB, 4 * SEC),
        cores(8 * SEC, &[500, 700], 1),
    ];
    let mut inc = FlowModel::new(None);
    for e in &events {
        inc.ingest(e);
    }
    let rebuilt = FlowModel::rebuild(None, &events);
    assert_eq!(rebuilt.disk(), inc.disk());
    assert_eq!(rebuilt.cpu(), inc.cpu());
    assert!(inc.disk().read_bytes_per_s.is_some() && inc.cpu().cores.is_some());
    assert_eq!(rebuilt.memory(), inc.memory());
    assert_eq!(rebuilt.now_ns(), inc.now_ns());
    assert_eq!(rebuilt.lanes(0, 10 * SEC, 40), inc.lanes(0, 10 * SEC, 40));
    assert_eq!(rebuilt.gpu(), inc.gpu());
    assert_eq!(rebuilt.step(), inc.step());
    assert_eq!(rebuilt.files(), inc.files());
    assert_eq!(rebuilt.span_ns(), Some((1, 8 * SEC)));
}

// ---- activity: GPU occupancy, scopes, step card, opened files, lanes ----

#[test]
fn gpu_busy_is_the_union_of_overlapping_command_buffers() {
    let mut m = FlowModel::new(None);
    m.ingest(&scheduled(0, 1));
    m.ingest(&scheduled(SEC / 4, 2));
    m.ingest(&completed(SEC / 2, 1));
    m.ingest(&completed(SEC, 2));
    m.ingest(&mark(2 * SEC, "end"));
    // 1 s busy out of the first second, not 1.25 s.
    assert_eq!(m.lanes(0, 2 * SEC, 2).gpu_busy_permille, vec![1000, 0]);
}

#[test]
fn a_gap_between_command_buffers_is_idle_time() {
    let mut m = FlowModel::new(None);
    m.ingest(&scheduled(0, 1));
    m.ingest(&completed(SEC / 2, 1));
    m.ingest(&scheduled(SEC, 2));
    m.ingest(&completed(2 * SEC, 2));
    assert_eq!(m.lanes(0, 2 * SEC, 2).gpu_busy_permille, vec![500, 1000]);
}

#[test]
fn a_completed_without_scheduled_falls_back_to_committed_and_unknown_is_ignored() {
    let mut m = FlowModel::new(None);
    m.ingest(&committed(0, 1));
    assert_eq!(m.gpu().in_flight, 1);
    m.ingest(&completed(SEC, 1));
    m.ingest(&completed(SEC, 77));
    m.ingest(&mark(2 * SEC, "end"));
    assert_eq!(m.lanes(0, 2 * SEC, 2).gpu_busy_permille, vec![1000, 0]);
    assert_eq!(m.gpu().in_flight, 0);
}

#[test]
fn committing_is_not_running() {
    // MLX returns from eval before the GPU starts: a buffer waiting in the
    // queue is in flight, but the GPU is not busy with it yet.
    let mut m = FlowModel::new(None);
    m.ingest(&committed(0, 1));
    m.ingest(&scheduled(SEC, 1));
    m.ingest(&completed(2 * SEC, 1));
    assert_eq!(m.lanes(0, 2 * SEC, 2).gpu_busy_permille, vec![0, 1000]);
}

#[test]
fn gpu_now_counts_an_open_interval_up_to_now() {
    let mut m = FlowModel::new(None);
    m.ingest(&mark(0, "start"));
    assert_eq!(
        m.gpu(),
        GpuNow {
            in_flight: 0,
            busy_permille_5s: 0
        }
    );
    m.ingest(&scheduled(5 * SEC, 1));
    m.ingest(&mark(10 * SEC, "tick"));
    assert_eq!(
        m.gpu(),
        GpuNow {
            in_flight: 1,
            busy_permille_5s: 1000
        }
    );
    // The lane shows the still-running buffer too.
    assert_eq!(m.lanes(0, 10 * SEC, 2).gpu_busy_permille, vec![0, 1000]);
}

#[test]
fn a_recycled_command_buffer_id_does_not_leave_the_gpu_busy_forever() {
    // cb_id is a pointer Metal reuses; a lost completion must not pin the
    // busy state.
    let mut m = FlowModel::new(None);
    m.ingest(&committed(0, 1));
    m.ingest(&scheduled(0, 1));
    m.ingest(&committed(SEC, 1)); // same id again: the first one is gone
    m.ingest(&scheduled(SEC, 1));
    m.ingest(&completed(2 * SEC, 1));
    m.ingest(&mark(4 * SEC, "end"));
    assert_eq!(m.gpu().in_flight, 0);
    assert_eq!(m.lanes(2 * SEC, 4 * SEC, 1).gpu_busy_permille, vec![0]);
}

#[test]
fn a_lost_completion_does_not_pin_the_gpu_busy() {
    // Ring drops and daemon reconnects lose events; a command buffer whose
    // completion never arrives must not read as running for ever.
    let mut m = FlowModel::new(None);
    m.ingest(&committed(SEC, 1));
    m.ingest(&scheduled(SEC + 1, 1)); // never completed
    for t in 2..=300u64 {
        m.ingest(&committed(t * SEC, 100 + t));
        m.ingest(&scheduled(t * SEC + 1_000, 100 + t));
        m.ingest(&completed(t * SEC + 1_000_000, 100 + t)); // 1 ms of work
    }
    m.ingest(&mark(300 * SEC + 500_000_000, "now"));
    assert_eq!(m.gpu().in_flight, 0);
    assert!(m.gpu().busy_permille_5s < 20, "{:?}", m.gpu());
}

#[test]
fn a_tui_attached_mid_run_reports_the_buffers_it_never_saw() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(600 * SEC, 1, GIB));
    m.ingest(&devmem(601 * SEC, 11 * GIB, 24 * GIB));
    m.ingest(&footprint(602 * SEC, 100, 12 * GIB));
    let mem = m.memory();
    assert_eq!((mem.buffers_bytes, mem.unseen_bytes), (GIB, 10 * GIB));
    assert_eq!(mem.process_rest_bytes, Some(GIB)); // 12 - (1 + 10)
                                                   // They follow the device: freed without the model seeing which.
    m.ingest(&devmem(610 * SEC, 5 * GIB, 24 * GIB));
    assert_eq!(m.memory().unseen_bytes, 4 * GIB);
    m.ingest(&devmem(620 * SEC, GIB / 2, 24 * GIB));
    assert_eq!(m.memory().unseen_bytes, 0);
}

#[test]
fn a_run_seen_from_its_start_never_reports_unseen_buffers() {
    let mut m = FlowModel::new(None);
    m.ingest(&alloc(SEC, 1, GIB));
    m.ingest(&devmem(SEC + 1, GIB + 10 * MIB, 24 * GIB));
    assert_eq!(m.memory().unseen_bytes, 0);
    // A sample caught between two frees, while gigabytes churn, is skew.
    m.ingest(&devmem(2 * SEC, 3 * GIB, 24 * GIB));
    assert_eq!(m.memory().unseen_bytes, 0);
}

#[test]
fn step_card_names_the_scope_and_counts_repeated_children() {
    let mut m = FlowModel::new(None);
    assert_eq!(m.step(), StepCard::default());
    m.ingest(&entered(1, 100, None, "denoise"));
    assert_eq!(
        m.step(),
        StepCard {
            scope: Some("denoise".into()),
            child: None,
            child_occurrence: None,
            last_closed: None,
            scope_since_ns: Some(1),
        }
    );
    for (i, call) in [201u64, 202, 203].iter().enumerate() {
        m.ingest(&entered(10 + i as u64 * 10, *call, Some(100), "UNet"));
        if i < 2 {
            m.ingest(&returned(15 + i as u64 * 10, *call));
        }
    }
    assert_eq!(
        m.step(),
        StepCard {
            scope: Some("denoise".into()),
            child: Some("UNet".into()),
            child_occurrence: Some(3),
            last_closed: None,
            scope_since_ns: Some(1),
        }
    );
    m.ingest(&returned(40, 203));
    m.ingest(&returned(41, 100));
    assert_eq!(
        m.step(),
        StepCard {
            last_closed: Some("denoise".into()),
            ..StepCard::default()
        }
    );
}

#[test]
fn the_step_card_keeps_the_pass_after_the_module_call_returns() {
    // A module call returns in milliseconds, before the GPU runs what it
    // built: the pass it started is still the one under way.
    let mut m = FlowModel::new(None);
    m.ingest(&entered(1, 100, None, "denoise"));
    for i in 0..5u64 {
        m.ingest(&entered(10 + i * 10, 200 + i, Some(100), "UNet"));
        m.ingest(&returned(11 + i * 10, 200 + i));
    }
    let step = m.step();
    assert_eq!(step.child.as_deref(), Some("UNet"));
    assert_eq!(step.child_occurrence, Some(5));
    // A new top-level scope starts with no pass of its own.
    m.ingest(&returned(100, 100));
    m.ingest(&entered(101, 300, None, "decode"));
    assert_eq!((m.step().child, m.step().child_occurrence), (None, None));
}

#[test]
fn children_are_counted_per_name_and_grandchildren_are_not_children() {
    let mut m = FlowModel::new(None);
    m.ingest(&entered(1, 100, None, "pipeline"));
    m.ingest(&entered(2, 201, Some(100), "Encoder"));
    m.ingest(&returned(3, 201));
    m.ingest(&entered(4, 202, Some(100), "UNet"));
    m.ingest(&entered(5, 301, Some(202), "Conv2d")); // grandchild
    assert_eq!(
        m.step(),
        StepCard {
            scope: Some("pipeline".into()),
            child: Some("UNet".into()),
            child_occurrence: Some(1),
            last_closed: None,
            scope_since_ns: Some(1),
        }
    );
}

#[test]
fn a_return_closes_the_call_it_names_not_the_stack_top() {
    let mut m = FlowModel::new(None);
    m.ingest(&entered(1, 100, None, "a"));
    m.ingest(&entered(2, 200, None, "b"));
    m.ingest(&returned(3, 100));
    m.ingest(&returned(4, 999)); // unknown: ignored
    assert_eq!(
        m.lanes(0, 10, 1).scopes,
        vec![
            ScopeSegment {
                name: "a".into(),
                start_ns: 1,
                end_ns: Some(3)
            },
            ScopeSegment {
                name: "b".into(),
                start_ns: 2,
                end_ns: None
            }
        ]
    );
    assert_eq!(m.step().scope.as_deref(), Some("b"));
}

#[test]
fn lanes_only_list_scopes_and_marks_inside_the_range() {
    let mut m = FlowModel::new(None);
    m.ingest(&entered(SEC, 1, None, "early"));
    m.ingest(&returned(2 * SEC, 1));
    m.ingest(&mark(3 * SEC, "m1"));
    m.ingest(&entered(10 * SEC, 2, None, "late"));
    m.ingest(&mark(11 * SEC, "m2"));
    let lanes = m.lanes(5 * SEC, 12 * SEC, 4);
    assert_eq!(
        lanes
            .scopes
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        vec!["late"]
    );
    assert_eq!(lanes.marks, vec![(11 * SEC, "m2".to_string())]);
}

#[test]
fn opened_files_list_basenames_most_recent_first_and_unload_changes_nothing() {
    let mut m = FlowModel::new(None);
    m.ingest(&model_load(1, "/cache/hub/unet.safetensors", 3_924_000_000));
    m.ingest(&model_load(
        2,
        "/cache/hub/modèle/vae.safetensors",
        2_273_000_000,
    ));
    m.ingest(&model_unload(3, "/cache/hub/unet.safetensors"));
    assert_eq!(
        m.files(),
        &[
            OpenedFile {
                name: "vae.safetensors".into(),
                size_bytes: 2_273_000_000,
                opened_ns: 2
            },
            OpenedFile {
                name: "unet.safetensors".into(),
                size_bytes: 3_924_000_000,
                opened_ns: 1
            }
        ]
    );
}

#[test]
fn a_hash_named_blob_takes_the_name_the_program_asked_for() {
    // The Hugging Face cache resolves a model file to a blob named by its
    // hash; the readable name only arrives with the unload.
    let blob = "/hub/models--x/blobs/8f5c88f40ce1818052a8041de14a9f13";
    let mut model = FlowModel::new(None);
    model.ingest(&model_load(1, blob, 2 * GIB));
    model.ingest(&model_load(2, "/hub/other/blobs/234329cbea9cc73d", GIB));
    assert_eq!(model.files()[1].name, "8f5c88f40ce1818052a8041de14a9f13");
    model.ingest(&model_unload_as(
        3,
        blob,
        Some("/hub/models--x/snapshots/5b1c/paint_dino.safetensors"),
    ));
    let names: Vec<&str> = model.files().iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["234329cbea9cc73d", "paint_dino.safetensors"]);
    assert_eq!(model.files()[1].size_bytes, 2 * GIB);
    // An unload for a file never seen opened changes nothing.
    model.ingest(&model_unload_as(
        4,
        "/elsewhere/blob",
        Some("/elsewhere/x.safetensors"),
    ));
    assert_eq!(model.files().len(), 2);
}

#[test]
fn the_same_file_opened_twice_is_renamed_in_both_entries() {
    let mut model = FlowModel::new(None);
    model.ingest(&model_load(1, "/hub/blobs/abc", GIB));
    model.ingest(&model_load(2, "/hub/blobs/abc", GIB));
    model.ingest(&model_unload_as(
        3,
        "/hub/blobs/abc",
        Some("/hub/snap/vae.safetensors"),
    ));
    assert!(model.files().iter().all(|f| f.name == "vae.safetensors"));
}

#[test]
fn with_no_scope_open_the_step_card_remembers_the_last_one() {
    // Module calls build the graph and return before the GPU runs it: on a
    // real run the program is "between scopes" most of the time.
    let mut model = FlowModel::new(None);
    assert_eq!(model.step().last_closed, None);
    model.ingest(&entered(1, 1, None, "load"));
    model.ingest(&entered(2, 2, Some(1), "Linear"));
    model.ingest(&returned(3, 2)); // a child returning is not a scope closing
    assert_eq!(model.step().last_closed, None);
    model.ingest(&returned(4, 1));
    model.ingest(&entered(5, 3, None, "UNet"));
    model.ingest(&returned(6, 3));
    let step = model.step();
    assert_eq!((step.scope, step.last_closed), (None, Some("UNet".into())));
}

#[test]
fn memory_lane_reports_the_peak_per_column() {
    let mut m = FlowModel::new(None);
    m.ingest(&devmem(0, 100, 1000));
    m.ingest(&devmem(SEC / 8, 900, 1000));
    m.ingest(&devmem(SEC, 200, 1000));
    assert_eq!(m.lanes(0, 2 * SEC, 2).memory_bytes, vec![900, 200]);
}

#[test]
fn scope_segments_and_files_are_capped() {
    let mut m = FlowModel::new(None);
    for i in 0..(SCOPE_SEGMENTS_CAP as u64 + 10) {
        m.ingest(&entered(i * 2, i, None, "s"));
        m.ingest(&returned(i * 2 + 1, i));
    }
    let scopes = m.lanes(0, u64::MAX, 1).scopes;
    assert_eq!(scopes.len(), SCOPE_SEGMENTS_CAP);
    assert_eq!(scopes[0].start_ns, 20); // the 10 oldest were dropped
    for i in 0..(OPENED_FILES_CAP as u64 + 10) {
        m.ingest(&model_load(i, "/a/f", 1));
    }
    assert_eq!(m.files().len(), OPENED_FILES_CAP);
    assert_eq!(m.files()[0].opened_ns, OPENED_FILES_CAP as u64 + 9);
}

#[test]
fn scopes_never_returned_do_not_grow_without_bound() {
    let mut m = FlowModel::new(None);
    for i in 0..10_000u64 {
        m.ingest(&entered(i, i, None, "leak"));
    }
    assert!(m.lanes(0, u64::MAX, 1).scopes.len() <= SCOPE_SEGMENTS_CAP);
    assert_eq!(m.step().scope.as_deref(), Some("leak"));
}

#[test]
fn span_is_none_until_the_first_event() {
    assert_eq!(FlowModel::new(None).span_ns(), None);
}

// ---- which recording the view follows ----

const AMBIENT: Uuid = Uuid::from_u128(1);
const A: Uuid = Uuid::from_u128(2);
const B: Uuid = Uuid::from_u128(3);

#[test]
fn live_follows_the_most_recent_recording_and_ignores_the_ambient_session() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    set.ingest(&started(0, AMBIENT, None));
    assert!(set.followed().is_none());
    assert_eq!(set.recordings(), 0);
    set.ingest(&started(1, A, Some(100)));
    assert_eq!(
        (set.followed_id(), set.followed_index()),
        (Some(A), Some(0))
    );
    set.ingest(&started(2, B, Some(200)));
    assert_eq!((set.followed_id(), set.recordings()), (Some(B), 2));
    assert_eq!(set.followed_index(), Some(1));
}

#[test]
fn events_reach_only_the_model_of_their_own_recording() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    set.ingest(&started(1, A, Some(100)));
    set.ingest(&started(2, B, Some(200)));
    set.ingest(&alloc_in(A, 3, 1, 64 * MIB));
    assert_eq!(set.followed().unwrap().memory().buffers_bytes, 0); // B
    set.cycle();
    assert_eq!(set.followed().unwrap().memory().buffers_bytes, 64 * MIB); // A
}

#[test]
fn an_ended_recording_stays_on_screen_until_another_starts() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    set.ingest(&started(1, A, Some(100)));
    set.ingest(&alloc_in(A, 2, 1, 64 * MIB));
    assert!(!set.followed_ended());
    set.ingest(&ended(3, A));
    assert_eq!(set.followed_id(), Some(A));
    assert!(set.followed_ended());
    assert_eq!(set.followed().unwrap().memory().buffers_bytes, 64 * MIB);
    set.ingest(&started(4, B, Some(200)));
    assert_eq!(set.followed_id(), Some(B));
    assert!(!set.followed_ended());
}

#[test]
fn attaching_mid_run_detects_the_recording_from_hook_events() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    set.ingest(&alloc_in(A, 5, 1, 64 * MIB)); // no SessionStarted seen
    assert_eq!(set.followed_id(), Some(A));
    assert_eq!(set.followed().unwrap().memory().buffers_bytes, 64 * MIB);
}

#[test]
fn ambient_system_events_never_create_a_recording() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    set.ingest(&vm(1, GIB, GIB, 0));
    set.ingest(&ev(
        2,
        AMBIENT,
        smeltr_core::event::Source::Mark,
        None,
        smeltr_core::event::Payload::Mark {
            label: "x".into(),
            fields: Default::default(),
        },
    ));
    assert_eq!(set.recordings(), 0);
    assert!(!set.followed_ended());
}

#[test]
fn an_ended_recording_keeps_its_final_state_whatever_the_machine_does_next() {
    let mut set = FlowSet::new(FollowMode::Live, Some(machine(32 * GIB)));
    set.ingest(&started(1, A, Some(100)));
    set.ingest(&footprint_in(A, 2, 100, 2 * GIB));
    set.ingest(&vm(3, 4 * GIB, 4 * GIB, 0));
    set.ingest(&ended(4, A));
    let final_state = set.followed().unwrap().memory();
    assert_eq!(final_state.other_bytes, Some(6 * GIB));
    set.ingest(&vm(5, GIB, GIB, 0)); // the process is gone, the machine relaxes
    assert_eq!(set.followed().unwrap().memory(), final_state);
}

#[test]
fn cycle_walks_the_kept_recordings_and_wraps() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    set.ingest(&started(1, A, Some(1)));
    set.ingest(&started(2, B, Some(2)));
    set.cycle();
    assert_eq!(set.followed_id(), Some(A));
    set.cycle();
    assert_eq!(set.followed_id(), Some(B));
    FlowSet::new(FollowMode::Live, None).cycle(); // no recording: no panic
}

#[test]
fn vm_samples_feed_every_model_and_replay_without_them_is_unknown() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    assert_eq!(set.system_in_use(), None);
    set.ingest(&started(1, A, Some(100)));
    set.ingest(&footprint_in(A, 2, 100, GIB));
    set.ingest(&vm(3, GIB, 2 * GIB, GIB));
    assert_eq!(set.system_in_use(), Some(4 * GIB));
    assert_eq!(set.followed().unwrap().memory().other_bytes, Some(3 * GIB));
    // A recording that starts after the sample knows it too.
    set.ingest(&started(4, B, Some(200)));
    set.ingest(&footprint_in(B, 5, 200, GIB));
    assert_eq!(set.followed().unwrap().memory().other_bytes, Some(3 * GIB));

    let replay = FlowSet::rebuild(FollowMode::Replay, None, &[alloc_in(A, 1, 1, 64 * MIB)]);
    assert_eq!(replay.system_in_use(), None);
    assert_eq!(replay.followed().unwrap().memory().other_bytes, None);
}

#[test]
fn replay_follows_its_single_session_even_without_hook_events() {
    let s = Uuid::from_u128(9);
    let set = FlowSet::rebuild(
        FollowMode::Replay,
        None,
        &[started(0, s, None), vm(1, 1, 1, 1)],
    );
    assert!(set.followed().is_some());
    assert_eq!((set.recordings(), set.followed_id()), (1, Some(s)));
}

#[test]
fn replay_marks_the_session_ended_at_its_last_event() {
    let set = FlowSet::rebuild(
        FollowMode::Replay,
        None,
        &[started(0, A, Some(1)), ended(5, A)],
    );
    assert!(set.followed_ended());
}

#[test]
fn at_most_max_models_are_kept_and_the_followed_one_is_never_dropped() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    let id = |i: u128| Uuid::from_u128(10 + i);
    for i in 0..(MAX_MODELS as u128 + 3) {
        set.ingest(&started(i as u64 * 2, id(i), Some(i as u32)));
        set.ingest(&ended(i as u64 * 2 + 1, id(i)));
    }
    assert_eq!(set.recordings(), MAX_MODELS);
    assert_eq!(set.followed_id(), Some(id(MAX_MODELS as u128 + 2)));
}

#[test]
fn a_running_recording_outlives_ended_ones_when_room_is_needed() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    let id = |i: u128| Uuid::from_u128(10 + i);
    set.ingest(&started(0, id(0), Some(1))); // long run, never ends
    set.ingest(&alloc_in(id(0), 1, 1, 64 * MIB));
    for i in 1..=(MAX_MODELS as u128 + 2) {
        set.ingest(&started(i as u64 * 2, id(i), Some(i as u32)));
        set.ingest(&ended(i as u64 * 2 + 1, id(i)));
    }
    // Walk every kept recording: the long run is still among them.
    let mut seen = Vec::new();
    for _ in 0..set.recordings() {
        set.cycle();
        seen.push(set.followed_id().unwrap());
    }
    assert!(seen.contains(&id(0)), "kept: {seen:?}");
}

#[test]
fn set_rebuild_equals_incremental_ingest() {
    let events = vec![
        started(0, A, Some(1)),
        alloc_in(A, 1, 1, 64 * MIB),
        vm(2, GIB, GIB, 0),
        started(3, B, Some(2)),
        alloc_in(B, 4, 7, 32 * MIB),
        ended(5, B),
    ];
    let mut inc = FlowSet::new(FollowMode::Live, None);
    for e in &events {
        inc.ingest(e);
    }
    let rebuilt = FlowSet::rebuild(FollowMode::Live, None, &events);
    assert_eq!(rebuilt.followed_id(), inc.followed_id());
    assert_eq!(rebuilt.recordings(), inc.recordings());
    assert_eq!(rebuilt.followed_ended(), inc.followed_ended());
    assert_eq!(
        rebuilt.followed().unwrap().memory(),
        inc.followed().unwrap().memory()
    );
}

// ---- disk and CPU activity ------------------------------------------------

#[test]
fn a_session_without_the_counters_reports_disk_and_cpu_as_not_recorded() {
    // Sessions recorded by 0.32 and earlier: footprints, no counters, no
    // core samples. "Not recorded" must not read as zero.
    let mut m = FlowModel::new(None);
    m.ingest(&footprint(SEC, 100, GIB));
    m.ingest(&footprint(3 * SEC, 100, GIB));
    assert_eq!(m.disk().read_bytes_per_s, None);
    assert_eq!(m.cpu().process_permille, None);
    assert_eq!(m.cpu().cores, None);
    let lanes = m.lanes(0, 4 * SEC, 8);
    assert_eq!(lanes.disk_read_bytes, None);
    assert_eq!(lanes.cpu_busy_permille, None);
}

#[test]
fn the_first_sample_of_a_process_is_a_baseline_not_a_burst() {
    // The counters are cumulative since the process started: its history
    // before the first sample did not happen during this tick.
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 5 * GIB, 60 * SEC));
    assert_eq!(m.disk().read_bytes_per_s, None);
    assert_eq!(m.cpu().process_permille, None);
    assert_eq!(m.lanes(0, 2 * SEC, 4).disk_read_bytes, Some(vec![0; 4]));
}

#[test]
fn a_rate_is_what_was_read_between_two_samples_over_the_time_between_them() {
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 0, 0));
    m.ingest(&footprint_io(3 * SEC, 100, 200 * MIB, 3 * SEC));
    let disk = m.disk();
    assert_eq!(disk.read_bytes_per_s, Some(100 * MIB));
    assert_eq!(disk.read_total_bytes, Some(200 * MIB));
    // 3 CPU-seconds in 2 s of wall time: one and a half cores.
    assert_eq!(m.cpu().process_permille, Some(1500));
    // The bytes are spread over the interval they were read in, not piled
    // on the instant the sample arrived.
    let lane = m.lanes(SEC, 3 * SEC, 4).disk_read_bytes.unwrap();
    assert_eq!(lane, vec![50 * MIB; 4]);
    let all = m.lanes(0, 4 * SEC, 4).disk_read_bytes.unwrap();
    assert_eq!(all, vec![0, 100 * MIB, 100 * MIB, 0]);
}

#[test]
fn the_tree_rate_sums_its_processes() {
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 0, 0));
    m.ingest(&footprint_io(SEC + 1_000, 101, 0, 0));
    m.ingest(&footprint_io(3 * SEC, 100, 100 * MIB, SEC));
    m.ingest(&footprint_io(3 * SEC + 1_000, 101, 60 * MIB, SEC));
    assert_eq!(m.disk().read_bytes_per_s, Some(80 * MIB));
    assert_eq!(m.cpu().process_permille, Some(1000));
    // The next tick replaces the figure, it does not add to it.
    m.ingest(&footprint_io(5 * SEC, 100, 100 * MIB, SEC));
    m.ingest(&footprint_io(5 * SEC, 101, 60 * MIB, SEC));
    assert_eq!(m.disk().read_bytes_per_s, Some(0));
    assert_eq!(m.disk().read_total_bytes, Some(160 * MIB));
}

#[test]
fn a_counter_going_backwards_is_a_new_process_not_a_negative_rate() {
    // The kernel reuses pid numbers: the newcomer's counters start over.
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 9 * GIB, 50 * SEC));
    m.ingest(&footprint_io(3 * SEC, 100, MIB, SEC / 10));
    assert_eq!(m.disk().read_bytes_per_s, None);
    assert_eq!(m.disk().read_total_bytes, Some(0));
    m.ingest(&footprint_io(5 * SEC, 100, 3 * MIB, SEC / 10));
    assert_eq!(m.disk().read_bytes_per_s, Some(MIB));
}

#[test]
fn a_process_that_left_the_tree_stops_counting() {
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 0, 0));
    m.ingest(&footprint_io(3 * SEC, 100, 200 * MIB, 2 * SEC));
    assert!(m.disk().read_bytes_per_s.is_some());
    // No sample for 7 s: the last figure is no longer "now".
    m.ingest(&mark(10 * SEC, "later"));
    assert_eq!(m.disk().read_bytes_per_s, None);
    assert_eq!(m.cpu().process_permille, None);
    assert_eq!(m.disk().read_total_bytes, Some(200 * MIB));
}

#[test]
fn cores_are_the_latest_sample_and_go_stale() {
    let mut m = FlowModel::new(None);
    m.ingest(&cores(2 * SEC, &[100, 200, 900, 1000], 2));
    m.ingest(&cores(4 * SEC, &[0, 400, 800, 400], 2));
    let now = m.cpu().cores.unwrap();
    assert_eq!(now.busy_permille, vec![0, 400, 800, 400]);
    assert_eq!(now.efficiency_cores, 2);
    m.ingest(&mark(11 * SEC, "later"));
    assert_eq!(m.cpu().cores, None);
}

#[test]
fn the_cpu_lane_is_the_mean_load_of_the_cores_over_each_column() {
    let mut m = FlowModel::new(None);
    m.ingest(&cores(2 * SEC, &[0, 0], 0)); // baseline: its period is unknown
    m.ingest(&cores(4 * SEC, &[1000, 0], 0)); // mean 500 over 2 s..4 s
    m.ingest(&cores(6 * SEC, &[1000, 1000], 0)); // mean 1000 over 4 s..6 s
    let lane = m.lanes(0, 8 * SEC, 4).cpu_busy_permille.unwrap();
    assert_eq!(lane, vec![0, 500, 1000, 0]);
}

#[test]
fn tracked_processes_are_capped() {
    // A build system forking thousands of short-lived children must not
    // grow the model without bound; the long-lived root keeps its baseline.
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 0, 0));
    for i in 0..5_000u32 {
        let t = 2 * SEC + u64::from(i) * 1_000_000;
        m.ingest(&footprint_io(t, 100, u64::from(i) * MIB, 0));
        m.ingest(&footprint_io(t, 1_000 + i, 0, 0));
    }
    assert!(m.tracked_processes() <= 256);
    assert_eq!(m.disk().read_total_bytes, Some(4_999 * MIB));
}

#[test]
fn the_machine_s_cores_are_known_without_any_recording() {
    // The global probe samples into the ambient session: that is what the
    // waiting screen shows, and it must not pass for a recording.
    let ambient = Uuid::from_u128(0xa3b1);
    let mut set = FlowSet::new(FollowMode::Live, None);
    assert!(set.host_cores().is_none());
    set.ingest(&cores_in(ambient, None, SEC, &[100, 900], 1));
    assert_eq!(set.recordings(), 0);
    assert_eq!(set.host_cores().unwrap().busy_permille, vec![100, 900]);
    // A recording has its own samples; the machine's stay the machine's.
    set.ingest(&started(2 * SEC, A, Some(100)));
    set.ingest(&cores_in(A, Some(100), 3 * SEC, &[500, 500], 1));
    set.ingest(&cores_in(ambient, None, 4 * SEC, &[0, 0], 1));
    let followed = set.followed().unwrap().cpu().cores.unwrap();
    assert_eq!(followed.busy_permille, vec![500, 500]);
    assert_eq!(set.host_cores().unwrap().busy_permille, vec![0, 0]);
}

// ---- findings of the step-2 review ----------------------------------------

#[test]
fn a_fast_probe_period_does_not_multiply_the_rates() {
    // SMELTR_FOOTPRINT_PERIOD_MS=250: successive samples of one process
    // must not be added up as if they were several processes of one tick.
    let mut m = FlowModel::new(None);
    for i in 0..=40u64 {
        let t = SEC + i * SEC / 4;
        m.ingest(&footprint_io(t, 100, i * 25 * MIB, i * SEC / 4));
        if i > 0 {
            assert_eq!(m.disk().read_bytes_per_s, Some(100 * MIB), "tick {i}");
            assert_eq!(m.cpu().process_permille, Some(1000), "tick {i}");
        }
    }
}

#[test]
fn a_slow_probe_period_does_not_make_the_figures_blink() {
    // With a 10 s period the latest figure is still the current one 8 s on.
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 0, 0));
    m.ingest(&footprint_io(11 * SEC, 100, 1000 * MIB, 5 * SEC));
    m.ingest(&mark(19 * SEC, "between two samples"));
    assert_eq!(m.disk().read_bytes_per_s, Some(100 * MIB));
    assert_eq!(m.cpu().process_permille, Some(500));
    m.ingest(&mark(45 * SEC, "three periods on"));
    assert_eq!(m.disk().read_bytes_per_s, None);
}

#[test]
fn what_a_child_read_before_its_first_sample_is_counted() {
    // `smeltr record -- uv run python …`: python is a child, first sampled
    // up to one period after it started. A cold load in that window is
    // measured by its first sample and must not vanish.
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(SEC, 100, 0, 0)); // the launcher
    m.ingest(&footprint_io(3 * SEC, 100, 0, 0));
    m.ingest(&footprint_io(5 * SEC, 100, 0, 0));
    m.ingest(&footprint_io(5 * SEC, 101, 2 * GIB, 3 * SEC)); // born after 3 s
    assert_eq!(m.disk().read_total_bytes, Some(2 * GIB));
    assert_eq!(m.disk().read_bytes_per_s, Some(GIB));
    assert_eq!(m.cpu().process_permille, Some(1500));
    m.ingest(&footprint_io(7 * SEC, 100, 0, 0));
    m.ingest(&footprint_io(7 * SEC, 101, 2 * GIB + 100 * MIB, 3 * SEC));
    assert_eq!(m.disk().read_total_bytes, Some(2 * GIB + 100 * MIB));
    // Drawn in the period it was read in.
    let lane = m.lanes(SEC, 9 * SEC, 4).disk_read_bytes.unwrap();
    assert_eq!(lane, vec![0, 2 * GIB, 100 * MIB, 0]);
}

#[test]
fn processes_already_running_when_the_model_starts_are_only_baselines() {
    // A TUI attached mid-run: what the tree read before is not this tick's.
    let mut m = FlowModel::new(None);
    m.ingest(&footprint_io(600 * SEC, 100, 9 * GIB, 500 * SEC));
    m.ingest(&footprint_io(600 * SEC + 1_000, 101, 5 * GIB, 400 * SEC));
    assert_eq!(m.disk().read_total_bytes, Some(0));
    assert_eq!(m.disk().read_bytes_per_s, None);
}

#[test]
fn a_tree_larger_than_the_cap_still_reports_its_activity() {
    // Dataloader workers, `record -- make -j`: every live process must keep
    // its baseline, or the whole tree reads as silent.
    let mut m = FlowModel::new(None);
    for tick in 0..5u64 {
        for pid in 0..300u32 {
            let t = SEC + tick * 2 * SEC + u64::from(pid) * 1_000;
            m.ingest(&footprint_io(t, 1_000 + pid, tick * 2 * MIB, 0));
        }
    }
    assert_eq!(m.disk().read_total_bytes, Some(300 * 4 * 2 * MIB));
    assert_eq!(m.disk().read_bytes_per_s, Some(300 * MIB));
}

#[test]
fn before_the_first_sample_can_have_arrived_the_data_is_pending_not_missing() {
    let mut m = FlowModel::new(None);
    m.ingest(&started(0, S, Some(100)));
    m.ingest(&mark(SEC, "one second in"));
    assert!(m.host_pending(), "the probe has not ticked yet");
    m.ingest(&cores(2 * SEC, &[100, 200], 1));
    assert!(!m.host_pending());
    // An older session never gets any: after a few periods it is missing.
    let mut old = FlowModel::new(None);
    old.ingest(&started(0, S, Some(100)));
    old.ingest(&mark(20 * SEC, "later"));
    assert!(!old.host_pending());
}

#[test]
fn a_session_with_no_traced_process_is_told_apart() {
    // The ambient session and post-mortems: machine samples only.
    let mut ambient = FlowModel::new(None);
    ambient.ingest(&cores_in(S, None, SEC, &[100, 200], 1));
    ambient.ingest(&vm(2 * SEC, GIB, GIB, 0));
    assert!(!ambient.traced());
    let mut recording = FlowModel::new(None);
    recording.ingest(&footprint(SEC, 100, GIB));
    assert!(recording.traced());
    let mut hooked = FlowModel::new(None);
    hooked.ingest(&alloc(SEC, 1, MIB));
    assert!(hooked.traced());
}

// ---- step 3: the step card ------------------------------------------------

#[test]
fn the_step_card_says_since_when_the_scope_has_run() {
    let mut m = FlowModel::new(None);
    m.ingest(&entered(10 * SEC, 100, None, "denoise"));
    m.ingest(&entered(12 * SEC, 201, Some(100), "UNet"));
    m.ingest(&mark(22 * SEC, "later"));
    assert_eq!(m.step().scope_since_ns, Some(10 * SEC));
    m.ingest(&returned(23 * SEC, 201));
    m.ingest(&returned(24 * SEC, 100));
    assert_eq!(m.step().scope_since_ns, None);
}
