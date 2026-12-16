//! Opt-in check of the flow model against a recorded session.
//!
//! `SMELTR_FLOW_SESSION_DIR=<session dir> cargo test -p smeltr-tui --test
//! flow_real_session -- --ignored --nocapture`
//!
//! The directory is only read. Point it at a copy all the same.

use smeltr_core::event::Payload;
use smeltr_core::fmt::binary_bytes;
use smeltr_core::reader::{read_events, read_metadata};
use smeltr_tui::flow::{FlowSet, FollowMode, LONG_LIVED_NS};
use std::path::PathBuf;
use std::time::Instant;

const MIB: u64 = 1 << 20;

#[test]
#[ignore = "needs SMELTR_FLOW_SESSION_DIR"]
fn the_flow_model_holds_on_a_recorded_session() {
    let dir = PathBuf::from(
        std::env::var("SMELTR_FLOW_SESSION_DIR").expect("set SMELTR_FLOW_SESSION_DIR"),
    );
    let machine = read_metadata(&dir).unwrap().machine;
    let events = read_events(&dir).unwrap();
    assert!(!events.is_empty());

    let started = Instant::now();
    let rebuilt = FlowSet::rebuild(FollowMode::Replay, machine.clone(), &events);
    let rebuild_time = started.elapsed();

    // Incremental ingest, checking the allocator identity on the way:
    // the live Metal buffers are MLX's active plus cached memory.
    let mut set = FlowSet::new(FollowMode::Replay, machine);
    let (first, last) = (events[0].ts_mono_ns, events[events.len() - 1].ts_mono_ns);
    let midpoint = first + (last - first) / 2;
    let (mut polls, mut worst, mut peak_tiles, mut peak_buffers) = (0u64, 0u64, 0usize, 0u64);
    let mut mid_report = None;
    let mut gaps: Vec<(u64, u64, u64)> = Vec::new();
    // Nothing is allocated before the first buffer event.
    let mut totals: Vec<(u64, u64)> = vec![(0, 0)];
    let mut polls_at: Vec<(u64, u64)> = Vec::new();
    let mut role_report = Vec::new();
    let mut next_report = first;
    for ev in &events {
        set.ingest(ev);
        let model = set.followed().unwrap();
        // A session seen from its first event has no buffer the model
        // missed: nothing may be reported as allocated before attach.
        if matches!(ev.payload, Payload::MetalDeviceMemSample { .. }) {
            assert_eq!(model.memory().unseen_bytes, 0, "at {} ns", ev.ts_mono_ns);
        }
        if matches!(
            ev.payload,
            Payload::MetalBufferAlloc { .. } | Payload::MetalBufferFree { .. }
        ) {
            totals.push((ev.ts_mono_ns, model.memory().buffers_bytes));
        }
        if ev.ts_mono_ns >= next_report {
            next_report += (last - first) / 12;
            let memory = model.memory();
            let small = memory.small_bytes;
            let shares = [5u64, 10, 30, 60].map(|secs| {
                let old: u64 = memory
                    .tiles
                    .iter()
                    .filter(|t| ev.ts_mono_ns.saturating_sub(t.born_ns) >= secs * 1_000_000_000)
                    .map(|t| t.bytes)
                    .sum();
                old * 100 / (memory.buffers_bytes - small).max(1)
            });
            role_report.push((ev.ts_mono_ns - first, memory.buffers_bytes, shares));
        }
        if let Payload::MlxMemoryPoll {
            active_bytes,
            cache_bytes,
            ..
        } = &ev.payload
        {
            let memory = model.memory();
            let gap = memory.buffers_bytes.abs_diff(active_bytes + cache_bytes);
            polls += 1;
            worst = worst.max(gap);
            peak_tiles = peak_tiles.max(memory.tiles.len());
            peak_buffers = peak_buffers.max(memory.buffers_bytes);
            gaps.push((ev.ts_mono_ns - first, gap, memory.buffers_bytes));
            polls_at.push((ev.ts_mono_ns, active_bytes + cache_bytes));
        }
        if mid_report.is_none() && ev.ts_mono_ns >= midpoint {
            let memory = model.memory();
            let long_lived = memory.long_lived_bytes;
            mid_report = Some((long_lived, memory.buffers_bytes, memory.tiles.len()));
        }
    }

    let (a, b) = (rebuilt.followed().unwrap(), set.followed().unwrap());
    assert_eq!(a.memory(), b.memory());
    assert_eq!(a.gpu(), b.gpu());
    assert_eq!(a.step(), b.step());
    assert_eq!(a.files(), b.files());
    let span = a.span_ns().unwrap();
    assert_eq!(span, (first, last));
    assert_eq!(a.lanes(span.0, span.1, 200), b.lanes(span.0, span.1, 200));

    // The poll and the buffer events come from two clocks' worth of code
    // (sidecar thread, hook), and the allocator moves gigabytes per second:
    // a poll must match the buffer total at some instant within 500 ms.
    let mut unexplained = 0;
    for (t, wanted) in &polls_at {
        // The total holds between two buffer events: the window starts
        // with the level in force when it opens.
        let from = totals.partition_point(|(ts, _)| *ts + 500_000_000 < *t);
        let to = totals.partition_point(|(ts, _)| *ts <= *t + 500_000_000);
        let near = totals[from.saturating_sub(1)..to].iter().map(|(_, v)| *v);
        let (lo, hi) = near.fold((u64::MAX, 0), |(lo, hi), v| (lo.min(v), hi.max(v)));
        if *wanted + 64 * MIB < lo || *wanted > hi + 64 * MIB {
            unexplained += 1;
            println!(
                "  t={:.2}s MLX {} outside buffers [{} .. {}]",
                (*t - first) as f64 / 1e9,
                binary_bytes(*wanted),
                binary_bytes(lo),
                binary_bytes(hi)
            );
        }
    }
    let exact = gaps.iter().filter(|g| g.1 <= 64 * MIB).count();
    println!(
        "identity          {exact} of {} polls within 64 MiB at the poll's own instant",
        gaps.len()
    );
    assert_eq!(unexplained, 0, "polls no nearby buffer total explains");
    // And no drift: the last poll of the session agrees.
    assert!(gaps.last().unwrap().1 <= 64 * MIB);

    // Role threshold: what share of the buffers each candidate calls
    // long-lived, through the session.
    println!("tiles older than   t      buffers    5 s   10 s   30 s   60 s");
    for (t, buffers, shares) in &role_report {
        println!(
            "                 {:>5.0}s {:>10} {:>5} % {:>4} % {:>4} % {:>4} %",
            *t as f64 / 1e9,
            binary_bytes(*buffers),
            shares[0],
            shares[1],
            shares[2],
            shares[3]
        );
    }
    let (long_lived, buffers, tiles) = mid_report.unwrap();
    println!("events            {}", events.len());
    println!("rebuild           {rebuild_time:?}");
    println!(
        "MLX polls checked {polls}, worst gap {}",
        binary_bytes(worst)
    );
    println!(
        "peak              {} tiles, {} in buffers",
        peak_tiles,
        binary_bytes(peak_buffers)
    );
    println!(
        "midpoint          {} of {} long-lived ({} %), {} tiles, threshold {} s",
        binary_bytes(long_lived),
        binary_bytes(buffers),
        long_lived * 100 / buffers.max(1),
        tiles,
        LONG_LIVED_NS / 1_000_000_000
    );
    println!("files opened      {}", a.files().len());
    for file in a.files() {
        println!("  {} {}", binary_bytes(file.size_bytes), file.name);
    }
    // The memory lane in 30 s buckets, in decimal GB, to set beside
    // `smeltr memory <session> --timeline --bucket 30` (DEVICE ALLOC).
    let buckets = ((last - first) / 30_000_000_000 + 1) as usize;
    let lane = a.lanes(first, first + buckets as u64 * 30_000_000_000, buckets);
    let budget = a.memory().budget_bytes.unwrap_or(0);
    println!("memory lane       bucket      peak   budget%");
    for (i, peak) in lane.memory_bytes.iter().enumerate() {
        println!(
            "                  t+{:<4}s {:>6.2} GB   {:>3.0}%",
            i * 30,
            smeltr_core::fmt::decimal_gb(*peak),
            *peak as f64 * 100.0 / budget.max(1) as f64
        );
    }

    // A frame at the midpoint, for eyes: SMELTR_SHOW=1.
    if std::env::var_os("SMELTR_SHOW").is_some() {
        use ratatui::{backend::TestBackend, Terminal};
        use smeltr_tui::flow_view::{render_flow, ColorDepth, FlowCtx, Palette};
        let upto = events.partition_point(|e| e.ts_mono_ns <= midpoint);
        let machine = read_metadata(&dir).unwrap().machine;
        let at_mid = FlowSet::rebuild(FollowMode::Replay, machine, &events[..upto]);
        let ui = smeltr_tui::UiState::rebuild(&events[..upto]);
        let ctx = FlowCtx {
            mode_label: "replay",
            replay: Some((midpoint - first, last - first)),
            whole: None,
            ..FlowCtx::default()
        };
        for (w, h) in [(150, 41), (80, 20)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|f| {
                    render_flow(
                        f,
                        f.area(),
                        &at_mid,
                        &ui,
                        ctx,
                        &Palette::new(ColorDepth::TrueColor),
                    );
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            for y in 0..h {
                let line: String = (0..w).map(|x| buffer[(x, y)].symbol()).collect();
                println!("{}", line.trim_end());
            }
        }
    }
    println!("final step        {:?}", a.step());
    println!("final gpu         {:?}", a.gpu());
}

/// Disk and CPU of a session recorded by 0.33 or later, printed tick by
/// tick. With `SMELTR_FLOW_EXPECT_READ_BYTES`, the total read must be within
/// 5 % of it (a cold load of a file of that size).
///
/// `SMELTR_FLOW_SESSION_DIR=<dir> cargo test -p smeltr-tui --test
/// flow_real_session disk_and_cpu -- --ignored --nocapture`
#[test]
#[ignore = "needs SMELTR_FLOW_SESSION_DIR"]
fn disk_and_cpu_of_a_recorded_session() {
    let dir = PathBuf::from(
        std::env::var("SMELTR_FLOW_SESSION_DIR").expect("set SMELTR_FLOW_SESSION_DIR"),
    );
    let events = read_events(&dir).unwrap();
    let machine = read_metadata(&dir).ok().and_then(|m| m.machine);
    let mut set = FlowSet::new(FollowMode::Replay, machine);
    let mut core_samples = 0;
    for ev in &events {
        set.ingest(ev);
        let model = set.followed().unwrap();
        match &ev.payload {
            Payload::CpuCoreSample { .. } => core_samples += 1,
            Payload::ProcFootprint { name, .. } => {
                let (disk, cpu) = (model.disk(), model.cpu());
                println!(
                    "{:>7.2} s  {name:<10} read {:>12}/s  total {:>10}  process {:>5} permille",
                    ev.ts_mono_ns as f64 / 1e9,
                    disk.read_bytes_per_s.map_or("-".into(), binary_bytes),
                    disk.read_total_bytes.map_or("-".into(), binary_bytes),
                    cpu.process_permille.map_or("-".into(), |p| p.to_string()),
                );
            }
            _ => {}
        }
    }
    let model = set.followed().unwrap();
    let (first, last) = model.span_ns().unwrap();
    let lanes = model.lanes(first, last + 1, 60);
    let read = lanes
        .disk_read_bytes
        .expect("the session has disk counters");
    let total = model.disk().read_total_bytes.unwrap();
    println!("core samples      {core_samples}");
    println!("disk lane         {read:?}");
    println!("cpu lane          {:?}", lanes.cpu_busy_permille.unwrap());
    // The lane and the total are the same bytes, spread differently.
    assert!(read.iter().sum::<u64>().abs_diff(total) <= 60);
    assert!(core_samples >= 2);
    if let Ok(expected) = std::env::var("SMELTR_FLOW_EXPECT_READ_BYTES") {
        let expected: u64 = expected.parse().unwrap();
        assert!(
            total.abs_diff(expected) <= expected / 20,
            "read {total} bytes, expected about {expected}"
        );
    }
}
