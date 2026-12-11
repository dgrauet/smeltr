//! The flow model: what the flow view shows, derived from events alone.

mod flowkit;

use flowkit::*;
use smeltr_tui::flow::{FlowModel, MemoryMap, Role, Scale, FOOTPRINT_STALE_NS, LONG_LIVED_NS};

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
    ];
    let mut inc = FlowModel::new(None);
    for e in &events {
        inc.ingest(e);
    }
    let rebuilt = FlowModel::rebuild(None, &events);
    assert_eq!(rebuilt.memory(), inc.memory());
    assert_eq!(rebuilt.now_ns(), inc.now_ns());
}
