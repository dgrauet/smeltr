//! The flow view as drawn: text, colours and proportions on a test backend.

mod flowkit;

use flowkit::*;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::{Frame, Terminal};
use smeltr_core::event::Event;
use smeltr_tui::flow::{
    Cores, CpuNow, DiskNow, FlowModel, FlowSet, FollowMode, MemoryMap, OpenedFile, Role, Scale,
    Tile,
};
use smeltr_tui::flow_view::{
    layout_for, ordinal, render_cpu, render_files, render_flow, render_memory, window_for,
    ColorDepth, FlowCtx, FlowLayout, FlowView, Hits, Palette, Region, Target,
};
use smeltr_tui::render::{render, FlowOverlay, Panel, RenderCtx, RenderOverlay, ReplayGauge};
use smeltr_tui::state::UiState;
use uuid::Uuid;

fn buffer_of(w: u16, h: u16, draw: impl FnOnce(&mut Frame)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(draw).unwrap();
    terminal.backend().buffer().clone()
}

fn dump(buffer: &Buffer) -> String {
    let mut out = String::new();
    let area = buffer.area;
    for y in 0..area.height {
        for x in 0..area.width {
            out.push_str(buffer[(area.x + x, area.y + y)].symbol());
        }
        out.push('\n');
    }
    out
}

/// Set `SMELTR_SHOW=1` and pass `--nocapture` to print every frame a test
/// draws: assertions check content, eyes check layout.
fn dump_of(w: u16, h: u16, draw: impl FnOnce(&mut Frame)) -> String {
    let out = dump(&buffer_of(w, h, draw));
    if std::env::var_os("SMELTR_SHOW").is_some() {
        println!("{out}");
    }
    out
}

/// The colour a cell shows as a block: its background when one is set.
fn fg_or_bg_at(buffer: &Buffer, x: u16, y: u16) -> Color {
    let cell = &buffer[(x, y)];
    if cell.bg != Color::Reset {
        cell.bg
    } else {
        cell.fg
    }
}

fn row_containing_color(buffer: &Buffer, color: Color) -> u16 {
    (0..buffer.area.height)
        .find(|y| (0..buffer.area.width).any(|x| fg_or_bg_at(buffer, x, *y) == color))
        .unwrap_or_else(|| panic!("no cell of colour {color:?} in:\n{}", dump(buffer)))
}

fn count_in_row(buffer: &Buffer, y: u16, color: Color) -> i64 {
    (0..buffer.area.width)
        .filter(|x| fg_or_bg_at(buffer, *x, y) == color)
        .count() as i64
}

fn tc() -> Palette {
    Palette::new(ColorDepth::TrueColor)
}

/// 32 GiB machine: 8 GiB long-lived + 4 GiB working buffers (3 GiB of them
/// reusable cache), 2 GiB of process beyond them, 4 GiB elsewhere, 14 free.
fn mem_32g() -> MemoryMap {
    MemoryMap {
        scale: Scale::PhysicalRam,
        scale_bytes: 32 * GIB,
        budget_bytes: Some(25 * GIB),
        tiles: vec![
            Tile {
                buffer_id: 1,
                bytes: 8 * GIB,
                born_ns: 0,
                role: Role::LongLived,
            },
            Tile {
                buffer_id: 2,
                bytes: 4 * GIB,
                born_ns: 0,
                role: Role::Working,
            },
        ],
        small_count: 0,
        small_bytes: 0,
        small_long_lived_bytes: 0,
        unseen_bytes: 0,
        buffers_bytes: 12 * GIB,
        long_lived_bytes: 8 * GIB,
        cache_bytes: Some(3 * GIB),
        process_rest_bytes: Some(2 * GIB),
        other_bytes: Some(4 * GIB),
    }
}

#[test]
fn memory_box_shows_title_labels_and_the_estimated_marks() {
    let out = dump_of(130, 8, |f| {
        render_memory(f, f.area(), &mem_32g(), 60 * SEC, &tc())
    });
    assert!(out.contains("Unified memory"), "{out}");
    assert!(out.contains("18.00 GiB / 32.00 GiB"), "{out}");
    assert!(out.contains("48 % of GPU budget"), "{out}"); // 12 of 25 GiB
    assert!(out.contains("long-lived~ 8.00 GiB"), "{out}");
    assert!(out.contains("working~ 4.00 GiB"), "{out}");
    assert!(out.contains("process~ 2.00 GiB"), "{out}");
    assert!(out.contains("other 4.00 GiB"), "{out}");
    assert!(out.contains("3.00 GiB reusable (MLX cache)"), "{out}");
    assert!(out.contains('▼'), "{out}");
}

#[test]
fn bar_cells_are_proportional_to_bytes() {
    let p = tc();
    let buf = buffer_of(130, 8, |f| {
        render_memory(f, f.area(), &mem_32g(), 60 * SEC, &p)
    });
    let y = row_containing_color(&buf, p.free());
    let inner = 128i64; // 130 minus the two borders
    let near = |got: i64, want: i64| (got - want).abs() <= 1;
    assert!(near(
        count_in_row(&buf, y, p.tile(Role::LongLived, 60 * SEC)),
        inner * 8 / 32
    ));
    assert!(near(
        count_in_row(&buf, y, p.tile(Role::Working, 60 * SEC)),
        inner * 4 / 32
    ));
    assert!(near(
        count_in_row(&buf, y, p.process_rest()),
        inner * 2 / 32
    ));
    assert!(near(count_in_row(&buf, y, p.other()), inner * 4 / 32));
    assert!(near(count_in_row(&buf, y, p.free()), inner * 14 / 32));
}

#[test]
fn the_budget_marker_sits_above_the_budget_column() {
    let buf = buffer_of(130, 8, |f| {
        render_memory(f, f.area(), &mem_32g(), 60 * SEC, &tc())
    });
    let text = dump(&buf);
    let line = text.lines().find(|l| l.contains('▼')).unwrap();
    let column = line.chars().position(|c| c == '▼').unwrap() as i64;
    // 25 of 32 GiB across 128 inner cells, plus the left border.
    assert!((column - (1 + 128 * 25 / 32)).abs() <= 1, "column {column}");
}

#[test]
fn small_buffers_are_drawn_beside_the_tiles_of_their_role() {
    let p = tc();
    let mut mem = mem_32g();
    mem.small_count = 1200;
    mem.small_bytes = 3 * GIB;
    mem.small_long_lived_bytes = 2 * GIB;
    mem.buffers_bytes = 15 * GIB;
    mem.long_lived_bytes = 10 * GIB;
    let buf = buffer_of(130, 8, |f| render_memory(f, f.area(), &mem, 60 * SEC, &p));
    let y = row_containing_color(&buf, p.free());
    let cells = |c| count_in_row(&buf, y, c);
    assert!((cells(p.small(Role::LongLived)) - 128 * 2 / 32).abs() <= 1);
    assert!((cells(p.small(Role::Working)) - 128 / 32).abs() <= 1);
    // Left to right: long-lived tiles, their small ones, working tiles,
    // their small ones — each colour's area is that role's bytes.
    let first = |c| {
        (0..130)
            .find(|x| fg_or_bg_at(&buf, *x, y) == c)
            .unwrap_or_else(|| panic!("{c:?} missing"))
    };
    let order = [
        first(p.tile(Role::LongLived, 60 * SEC)),
        first(p.small(Role::LongLived)),
        first(p.tile(Role::Working, 60 * SEC)),
        first(p.small(Role::Working)),
        first(p.process_rest()),
    ];
    assert!(order.is_sorted(), "{order:?}");
    let out = dump(&buf);
    assert!(out.contains("long-lived~ 10.00 GiB"), "{out}");
    assert!(out.contains("working~ 5.00 GiB"), "{out}");
    assert!(out.contains("of which 1200 small 3.00 GiB"), "{out}");
}

#[test]
fn buffers_allocated_before_the_tui_attached_are_drawn_and_counted() {
    // Attached mid-run: one 1 GiB buffer seen, while the device reports
    // 11 GiB allocated. The 10 GiB never seen are real memory.
    let p = tc();
    let mut mem = mem_32g();
    mem.tiles.truncate(1);
    mem.tiles[0].bytes = GIB;
    mem.buffers_bytes = GIB;
    mem.long_lived_bytes = GIB;
    mem.unseen_bytes = 10 * GIB;
    mem.cache_bytes = None;
    mem.budget_bytes = Some(24 * GIB);
    let buf = buffer_of(130, 8, |f| render_memory(f, f.area(), &mem, 60 * SEC, &p));
    let out = dump(&buf);
    assert!(out.contains("46 % of GPU budget"), "{out}"); // 11 of 24 GiB
    assert!(out.contains("17.00 GiB / 32.00 GiB"), "{out}"); // 1 + 10 + 2 + 4
    assert!(out.contains("before attach 10.00 GiB"), "{out}");
    let y = row_containing_color(&buf, p.free());
    assert!((count_in_row(&buf, y, p.unseen()) - 128 * 10 / 32).abs() <= 1);
}

#[test]
fn without_a_system_sample_the_title_does_not_pass_the_process_off_as_the_machine() {
    let mut mem = mem_32g();
    mem.other_bytes = None;
    let out = dump_of(130, 8, |f| render_memory(f, f.area(), &mem, 0, &tc()));
    assert!(
        out.contains("Unified memory — process 14.00 GiB / 32.00 GiB"),
        "{out}"
    );
}

#[test]
fn unknown_other_is_never_drawn_as_free() {
    let p = tc();
    let mut mem = mem_32g();
    mem.other_bytes = None;
    let buf = buffer_of(130, 8, |f| render_memory(f, f.area(), &mem, 60 * SEC, &p));
    assert!(dump(&buf).contains("other ?"), "{}", dump(&buf));
    let y = row_containing_color(&buf, p.unknown());
    assert_eq!(count_in_row(&buf, y, p.free()), 0);
    // Everything past the process is unknown: 32 - 12 - 2 = 18 GiB.
    assert!((count_in_row(&buf, y, p.unknown()) - 128 * 18 / 32).abs() <= 1);
}

#[test]
fn old_sessions_scale_to_the_gpu_budget_and_say_so() {
    let mut mem = mem_32g();
    mem.scale = Scale::GpuBudget;
    mem.scale_bytes = 25 * GIB;
    mem.other_bytes = None;
    let out = dump_of(130, 8, |f| render_memory(f, f.area(), &mem, 0, &tc()));
    assert!(out.contains("GPU budget"), "{out}");
    assert!(out.contains("12.00 GiB / 25.00 GiB"), "{out}");
    assert!(out.contains("machine RAM not recorded"), "{out}");
    assert!(!out.contains("Unified memory"), "{out}");
    // Against the budget only the buffers count: the rest of the bar is
    // headroom, and the process and the machine are not on this scale.
    let p = tc();
    let buf = buffer_of(130, 8, |f| render_memory(f, f.area(), &mem, 0, &p));
    let y = row_containing_color(&buf, p.free());
    assert!((count_in_row(&buf, y, p.free()) - 128 * 13 / 25).abs() <= 1);
    assert_eq!(count_in_row(&buf, y, p.unknown()), 0);
    assert_eq!(count_in_row(&buf, y, p.process_rest()), 0);
    assert!(!out.contains("other") && !out.contains("process"), "{out}");
}

#[test]
fn no_samples_yet_shows_a_waiting_title_and_no_bar() {
    let p = tc();
    let mem = FlowModel::new(None).memory();
    let buf = buffer_of(80, 6, |f| render_memory(f, f.area(), &mem, 0, &p));
    assert!(dump(&buf).contains("waiting for samples"));
    for y in 0..6 {
        assert_eq!(count_in_row(&buf, y, p.free()), 0);
    }
}

#[test]
fn no_cache_figure_means_no_bracket() {
    let mut mem = mem_32g();
    mem.cache_bytes = None;
    let out = dump_of(130, 8, |f| render_memory(f, f.area(), &mem, 0, &tc()));
    assert!(!out.contains("reusable"), "{out}");
    mem.cache_bytes = Some(0);
    let out = dump_of(130, 8, |f| render_memory(f, f.area(), &mem, 0, &tc()));
    assert!(!out.contains("reusable"), "{out}");
}

#[test]
fn rendering_never_panics_at_any_size_or_with_thousands_of_tiles() {
    let mut mem = mem_32g();
    mem.tiles = (0..3500)
        .map(|i| Tile {
            buffer_id: i,
            bytes: 16 * MIB,
            born_ns: i,
            role: Role::Working,
        })
        .collect();
    mem.buffers_bytes = 3500 * 16 * MIB;
    for (w, h) in [
        (1, 1),
        (2, 3),
        (3, 3),
        (10, 4),
        (40, 10),
        (80, 24),
        (300, 80),
    ] {
        for depth in [ColorDepth::TrueColor, ColorDepth::Indexed256] {
            let p = Palette::new(depth);
            let _ = dump_of(w, h, |f| render_memory(f, f.area(), &mem, SEC, &p));
        }
    }
    // Degenerate maps.
    let mut zero = mem_32g();
    zero.scale_bytes = 0;
    let _ = dump_of(80, 8, |f| render_memory(f, f.area(), &zero, SEC, &tc()));
    let mut over = mem_32g();
    over.buffers_bytes = 64 * GIB;
    over.tiles[0].bytes = 60 * GIB;
    let _ = dump_of(80, 8, |f| render_memory(f, f.area(), &over, SEC, &tc()));
}

#[test]
fn recent_tiles_are_brighter_and_256_colour_uses_only_indexed_colours() {
    let p = tc();
    assert_ne!(p.tile(Role::Working, 0), p.tile(Role::Working, 60 * SEC));
    assert_eq!(
        p.tile(Role::Working, 10 * SEC),
        p.tile(Role::Working, 60 * SEC)
    );
    assert_ne!(
        p.tile(Role::LongLived, 60 * SEC),
        p.tile(Role::Working, 60 * SEC)
    );
    assert!(matches!(p.tile(Role::Working, 0), Color::Rgb(..)));
    let q = Palette::new(ColorDepth::Indexed256);
    assert_eq!(q.depth(), ColorDepth::Indexed256);
    for c in [
        q.tile(Role::LongLived, 0),
        q.tile(Role::Working, SEC),
        q.tile(Role::Working, 60 * SEC),
        q.small(Role::LongLived),
        q.small(Role::Working),
        q.other(),
        q.unknown(),
        q.free(),
        q.process_rest(),
    ] {
        assert!(matches!(c, Color::Indexed(_)), "{c:?}");
    }
}

#[test]
fn every_segment_colour_is_distinct() {
    for depth in [ColorDepth::TrueColor, ColorDepth::Indexed256] {
        let p = Palette::new(depth);
        let colours = [
            p.tile(Role::LongLived, 60 * SEC),
            p.tile(Role::Working, 60 * SEC),
            p.small(Role::LongLived),
            p.small(Role::Working),
            p.process_rest(),
            p.other(),
            p.unknown(),
            p.free(),
        ];
        for (i, a) in colours.iter().enumerate() {
            for b in &colours[i + 1..] {
                assert_ne!(a, b, "{depth:?}");
            }
        }
    }
}

#[test]
fn files_box_lists_names_and_survives_non_ascii_and_narrow_widths() {
    let files = vec![
        OpenedFile {
            name: "modèle-très-long-nom-de-fichier-qui-déborde.safetensors".into(),
            size_bytes: 3_924_000_000,
            opened_ns: 2,
        },
        OpenedFile {
            name: "vae.safetensors".into(),
            size_bytes: 2_273_000_000,
            opened_ns: 1,
        },
    ];
    let out = dump_of(40, 6, |f| render_files(f, f.area(), &files, &NO_DISK));
    assert!(out.contains("SSD"), "{out}");
    assert!(out.contains("vae.safetensors"), "{out}");
    assert!(
        out.contains("3.65 GiB") && out.contains("2.12 GiB"),
        "{out}"
    );
    assert!(out.contains('…'), "{out}"); // the long name is cut, not wrapped
    let first = out.lines().position(|l| l.contains("modèle")).unwrap();
    let second = out.lines().position(|l| l.contains("vae")).unwrap();
    assert!(first < second, "most recent first:\n{out}");
    for w in [1, 2, 5, 12] {
        let _ = dump_of(w, 5, |f| render_files(f, f.area(), &files, &NO_DISK));
    }
    let empty = dump_of(40, 6, |f| render_files(f, f.area(), &[], &NO_DISK));
    assert!(empty.contains("no model file opened yet"), "{empty}");
}

// ---- the whole view: layout, header, GPU box, lanes, step card ----

/// One recording, 60 s: two model files opened, memory climbing to 12 GiB
/// of a 24 GiB budget, the GPU busy from 20 s on, a `denoise` scope open
/// since 10 s whose third `UNet` pass is running.
const NO_DISK: DiskNow = DiskNow {
    read_bytes_per_s: None,
    read_total_bytes: None,
};

/// `sample_session` as a 0.33 daemon records it: the traced process reads
/// 300 MiB/s from disk between 2 s and 10 s, and four cores (two of them
/// efficiency cores) are sampled every 2 s, loaded from 20 s on.
fn io_session() -> Vec<Event> {
    let mut events = sample_session();
    let mut read = 0;
    for t in (0..=60u64).step_by(2) {
        if (4..=10).contains(&t) {
            read += 600 * MIB;
        }
        events.push(footprint_io(t * SEC + 7, 100, read, t * SEC * 3 / 2));
        let load: [u16; 4] = if t > 20 {
            [100, 200, 1000, 900]
        } else {
            [0, 0, 100, 0]
        };
        events.push(cores(t * SEC + 8, &load, 2));
    }
    events.sort_by_key(|e| e.ts_mono_ns);
    events
}

fn lane_row(buffer: &Buffer, label: &str) -> String {
    dump(buffer)
        .lines()
        .find(|l| l.starts_with(label))
        .unwrap_or_else(|| panic!("no {label} lane in:\n{}", dump(buffer)))
        .to_string()
}

fn ink(row: &str) -> Vec<usize> {
    row.chars()
        .enumerate()
        .filter(|(_, c)| "▁▂▃▄▅▆▇█".contains(*c))
        .map(|(i, _)| i)
        .collect()
}

fn sample_session() -> Vec<Event> {
    let mut events = vec![
        started(0, S, Some(100)),
        model_load(SEC, "/hub/vae.safetensors", 2 * GIB),
        model_load(2 * SEC, "/hub/unet.safetensors", 4 * GIB),
        alloc(3 * SEC, 1, 8 * GIB),
        alloc(4 * SEC, 2, 2 * GIB),
        entered(5 * SEC, 50, None, "load"),
        returned(9 * SEC, 50),
        entered(10 * SEC, 100, None, "denoise"),
        mark(12 * SEC, "warm"),
    ];
    for t in 0..=60u64 {
        let allocated = (t.min(30) * 12 * GIB) / 30;
        events.push(devmem(t * SEC, allocated, 24 * GIB));
    }
    for (i, call) in [201u64, 202, 203].iter().enumerate() {
        let t = (20 + i as u64 * 10) * SEC;
        events.push(entered(t, *call, Some(100), "UNet"));
        events.push(committed(t + 1, *call));
        events.push(scheduled(t + 2, *call));
        if i < 2 {
            events.push(completed(t + 9 * SEC, *call));
            events.push(returned(t + 9 * SEC + 1, *call));
        }
    }
    events.push(alloc(45 * SEC, 3, 2 * GIB));
    events.push(mlx_poll(50 * SEC, 9 * GIB, 3 * GIB));
    events.push(footprint(55 * SEC, 100, 14 * GIB));
    events.push(mark(60 * SEC, "end of sample"));
    events.sort_by_key(|e| e.ts_mono_ns);
    events
}

fn replay_set() -> FlowSet {
    FlowSet::rebuild(
        FollowMode::Replay,
        Some(machine(32 * GIB)),
        &sample_session(),
    )
}

fn ctx_replay() -> FlowCtx<'static> {
    FlowCtx {
        mode_label: "replay",
        replay: Some((60 * SEC, 60 * SEC)),
        whole: None,
        ..FlowCtx::default()
    }
}

fn ctx_live() -> FlowCtx<'static> {
    FlowCtx {
        mode_label: "live",
        replay: None,
        whole: None,
        ..FlowCtx::default()
    }
}

/// Column of the time cursor on the lanes' ruler.
fn cursor_column(buffer: &Buffer) -> u16 {
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            if buffer[(x, y)].symbol() == "▾" {
                return x;
            }
        }
    }
    panic!("no cursor in:\n{}", dump(buffer));
}

fn flow(w: u16, h: u16, set: &FlowSet, ui: &UiState, ctx: FlowCtx) -> (bool, Buffer) {
    let mut drawn = false;
    let buf = buffer_of(w, h, |f| {
        drawn = render_flow(f, f.area(), set, ui, ctx, &tc()).is_some();
    });
    if std::env::var_os("SMELTR_SHOW").is_some() {
        println!("{}", dump(&buf));
    }
    (drawn, buf)
}

#[test]
fn layout_thresholds() {
    assert_eq!(layout_for(100, 28), FlowLayout::Full);
    assert_eq!(layout_for(99, 28), FlowLayout::Compact);
    assert_eq!(layout_for(100, 27), FlowLayout::Compact);
    assert_eq!(layout_for(60, 12), FlowLayout::LanesOnly);
    assert_eq!(layout_for(59, 12), FlowLayout::TooSmall);
    assert_eq!(layout_for(60, 11), FlowLayout::TooSmall);
    assert_eq!(layout_for(0, 0), FlowLayout::TooSmall);
}

#[test]
fn ordinals() {
    for (n, s) in [
        (1, "1st"),
        (2, "2nd"),
        (3, "3rd"),
        (4, "4th"),
        (11, "11th"),
        (12, "12th"),
        (13, "13th"),
        (21, "21st"),
        (22, "22nd"),
        (101, "101st"),
        (111, "111th"),
        (112, "112th"),
    ] {
        assert_eq!(ordinal(n), s);
    }
}

#[test]
fn full_layout_shows_every_part_for_a_replayed_recording() {
    let ui = UiState::rebuild(&sample_session());
    let (drawn, buf) = flow(140, 40, &replay_set(), &ui, ctx_replay());
    assert!(drawn);
    let out = dump(&buf);
    for needle in [
        "flow · replay · 00000000",
        "SSD",
        "unet.safetensors",
        "Unified memory",
        "GPU",
        "% busy",
        "in flight",
        "memory",
        "gpu",
        "scopes",
        "load",
        "denoise",
        "▸ denoise · ",
        " · UNet · 3rd pass",
        "3.00 GiB reusable in the MLX cache",
    ] {
        assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
    }
    // This session predates the disk and CPU data: the box is there and
    // says so.
    assert!(out.contains("CPU") && out.contains("not recorded"), "{out}");
}

#[test]
fn lanes_only_layout_drops_the_boxes() {
    let (drawn, buf) = flow(80, 20, &replay_set(), &UiState::default(), ctx_replay());
    assert!(drawn);
    let out = dump(&buf);
    assert!(out.contains("scopes") && out.contains("memory") && out.contains("gpu"));
    assert!(out.contains("▸ denoise"), "{out}");
    assert!(
        !out.contains("Unified memory") && !out.contains("SSD"),
        "{out}"
    );
}

#[test]
fn too_small_draws_nothing_and_returns_false() {
    let (drawn, buf) = flow(40, 10, &replay_set(), &UiState::default(), ctx_replay());
    assert!(!drawn);
    assert!(dump(&buf).trim().is_empty());
}

#[test]
fn an_idle_live_tui_says_it_is_waiting() {
    let mut set = FlowSet::new(FollowMode::Live, Some(machine(32 * GIB)));
    set.ingest(&vm(1, 4 * GIB, 4 * GIB, 0));
    let (drawn, buf) = flow(120, 30, &set, &UiState::default(), ctx_live());
    assert!(drawn);
    let out = dump(&buf);
    assert!(out.contains("Waiting for a recording"), "{out}");
    assert!(out.contains("smeltr record -- <command>"), "{out}");
    assert!(out.contains("8.00 GiB / 32.00 GiB"), "{out}");
    // Nothing known about the machine: no made-up figure.
    let bare = FlowSet::new(FollowMode::Live, None);
    let (_, buf) = flow(120, 30, &bare, &UiState::default(), ctx_live());
    assert!(dump(&buf).contains("Waiting for a recording"));
    assert!(!dump(&buf).contains("in use"));
}

#[test]
fn header_reports_ended_and_several_recordings() {
    let mut set = FlowSet::new(FollowMode::Live, None);
    set.ingest(&started(1, Uuid::from_u128(2), Some(1)));
    let (_, buf) = flow(120, 30, &set, &UiState::default(), ctx_live());
    let out = dump(&buf);
    assert!(out.contains("flow · live · 00000000"), "{out}");
    assert!(!out.contains("ended") && !out.contains("n: next"), "{out}");
    set.ingest(&started(2, Uuid::from_u128(3), Some(2)));
    set.ingest(&ended(3, Uuid::from_u128(3)));
    let (_, buf) = flow(120, 30, &set, &UiState::default(), ctx_live());
    let out = dump(&buf);
    assert!(
        out.contains("· ended") && out.contains("2/2 (n: next)"),
        "{out}"
    );
}

#[test]
fn replay_cursor_sits_at_the_scrub_position_and_live_cursor_at_now() {
    let set = replay_set();
    let at = |pos: u64| {
        let ctx = FlowCtx {
            mode_label: "replay",
            replay: Some((pos, 60 * SEC)),
            whole: None,
            ..FlowCtx::default()
        };
        i64::from(cursor_column(
            &flow(120, 30, &set, &UiState::default(), ctx).1,
        ))
    };
    let (start, quarter, half, end) = (at(0), at(15 * SEC), at(30 * SEC), at(60 * SEC));
    assert!(start < quarter && quarter < half && half < end);
    assert!(((half - start) - (end - half)).abs() <= 1, "linear in time");
    assert!(
        end >= 118,
        "the end of the session is the right edge: {end}"
    );

    let mut live = FlowSet::new(FollowMode::Live, None);
    for e in sample_session() {
        live.ingest(&e);
    }
    let (_, buf) = flow(120, 30, &live, &UiState::default(), ctx_live());
    assert!(dump(&buf).contains("now"), "{}", dump(&buf));
    assert!(cursor_column(&buf) >= 118);
}

#[test]
fn a_live_recording_younger_than_the_window_is_labelled_with_its_own_age() {
    // Timestamps count from the start of the recording: 60 s in, the lanes
    // span one minute, not the two the window allows.
    let mut live = FlowSet::new(FollowMode::Live, None);
    for e in sample_session() {
        live.ingest(&e);
    }
    let (_, buf) = flow(120, 30, &live, &UiState::default(), ctx_live());
    let out = dump(&buf);
    assert!(out.contains("-01:00") && !out.contains("-02:00"), "{out}");
    // Past the window, it is the window.
    live.ingest(&mark(500 * SEC, "later"));
    let (_, buf) = flow(120, 30, &live, &UiState::default(), ctx_live());
    assert!(dump(&buf).contains("-02:00"), "{}", dump(&buf));
}

#[test]
fn in_replay_the_lanes_cover_the_whole_session_not_only_what_was_played() {
    // The model holds the events up to the scrub position; the timeline
    // must still show what lies ahead, or it cannot be used to seek.
    let events = sample_session();
    let upto = events.partition_point(|e| e.ts_mono_ns <= 15 * SEC);
    let played = FlowSet::rebuild(FollowMode::Replay, None, &events[..upto]);
    let whole = replay_set();
    let late_gpu_ink = |ctx: FlowCtx| {
        let (_, buf) = flow(80, 20, &played, &UiState::default(), ctx);
        let text = dump(&buf);
        let row = text
            .lines()
            .find(|l| l.starts_with("gpu"))
            .unwrap()
            .to_string();
        row.chars()
            .skip(60)
            .filter(|c| "▁▂▃▄▅▆▇█".contains(*c))
            .count()
    };
    let at_15s = |whole| FlowCtx {
        mode_label: "replay",
        replay: Some((15 * SEC, 60 * SEC)),
        whole,
        ..FlowCtx::default()
    };
    assert_eq!(late_gpu_ink(at_15s(None)), 0);
    assert!(late_gpu_ink(at_15s(Some(&whole))) > 10);
    // The boxes and the step card still show the scrub position.
    let (_, buf) = flow(80, 20, &played, &UiState::default(), at_15s(Some(&whole)));
    assert!(dump(&buf).contains("▸ denoise"), "{}", dump(&buf));
    assert!(!dump(&buf).contains("UNet"), "no pass has started at 15 s");
}

#[test]
fn the_memory_lane_rises_with_allocation_and_the_gpu_lane_with_work() {
    // Lanes-only at 80x20: find each lane's rows by its gutter label, then
    // compare how much ink the first and second halves carry.
    let (_, buf) = flow(80, 20, &replay_set(), &UiState::default(), ctx_replay());
    let text = dump(&buf);
    let rows: Vec<&str> = text.lines().collect();
    let lane = |label: &str| {
        let top = rows
            .iter()
            .position(|r| r.trim_start().starts_with(label))
            .unwrap();
        let bottom = top
            + 1
            + rows[top + 1..]
                .iter()
                .position(|r| {
                    let t = r.trim_start();
                    t.starts_with("gpu") || t.starts_with("scopes")
                })
                .unwrap();
        let ink = |from: usize, to: usize| {
            rows[top..bottom]
                .iter()
                .flat_map(|r| r.chars().skip(from).take(to - from))
                .filter(|c| "▁▂▃▄▅▆▇█".contains(*c))
                .count()
        };
        (ink(10, 30), ink(60, 80))
    };
    let (early, late) = lane("memory");
    assert!(late > early, "memory: {early} then {late}\n{text}");
    let (early, late) = lane("gpu");
    assert_eq!(early, 0, "the GPU is idle for the first 20 s\n{text}");
    assert!(late > 0, "{text}");
}

#[test]
fn gpu_box_names_the_top_kernel_when_ops_were_recorded() {
    use smeltr_core::event::{OpSample, Payload, Source};
    let mut events = sample_session();
    let op = |name: &str, gpu_ns: u64| OpSample {
        name: name.into(),
        symbol: None,
        gpu_ns,
        count: 1,
        apportioned_ns: None,
    };
    events.push(ev(
        59 * SEC,
        S,
        Source::MetalHook,
        Some(100),
        Payload::MetalCbOps {
            cb_id: 203,
            ops: vec![op("conv2d", 750), op("matmul", 250)],
        },
    ));
    events.sort_by_key(|e| e.ts_mono_ns);
    let ui = UiState::rebuild(&events);
    let (_, buf) = flow(140, 40, &replay_set(), &ui, ctx_replay());
    assert!(dump(&buf).contains("conv2d 75 %"), "{}", dump(&buf));
    // Without op samples the box makes no claim.
    let (_, buf) = flow(140, 40, &replay_set(), &UiState::default(), ctx_replay());
    assert!(!dump(&buf).contains("conv2d"));
}

#[test]
fn step_card_without_a_scope_says_so() {
    let set = FlowSet::rebuild(FollowMode::Replay, None, &[alloc(1, 1, 64 * MIB)]);
    let (_, buf) = flow(80, 20, &set, &UiState::default(), ctx_replay());
    assert!(dump(&buf).contains("▸ no scope open"), "{}", dump(&buf));
}

fn scopes_row(buffer: &Buffer) -> String {
    dump(buffer)
        .lines()
        .find(|l| l.starts_with("scopes"))
        .unwrap()
        .to_string()
}

#[test]
fn a_scope_too_short_for_its_name_is_named_in_the_gap_after_it() {
    // Auto-wrapped module calls last milliseconds: narrower than one cell.
    let events = vec![
        entered(10 * SEC, 1, None, "UNet"),
        returned(10 * SEC + 1, 1),
        entered(40 * SEC, 2, None, "Decoder"),
        returned(40 * SEC + 1, 2),
        mark(60 * SEC, "end"),
    ];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let (_, buf) = flow(120, 30, &set, &UiState::default(), ctx_replay());
    let row = scopes_row(&buf);
    assert!(row.contains("┤UNet") && row.contains("┤Decoder"), "{row}");
}

#[test]
fn a_name_in_the_gap_never_runs_into_the_next_scope() {
    let long = "A".repeat(80);
    let events = vec![
        entered(10 * SEC, 1, None, &long),
        returned(10 * SEC + 1, 1),
        entered(13 * SEC, 2, None, "B"),
        returned(13 * SEC + 1, 2),
        entered(30 * SEC, 3, None, "wide-enough"),
        returned(50 * SEC, 3),
        mark(60 * SEC, "end"),
    ];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let (_, buf) = flow(120, 30, &set, &UiState::default(), ctx_replay());
    let row = scopes_row(&buf);
    // 3 s is about five cells: the long name is cut before the next tick.
    assert!(row.matches('A').count() <= 5, "{row}");
    assert!(row.contains("┤B"), "{row}");
    assert!(row.contains("wide-enough─") && row.contains("─┤"), "{row}");
}

#[test]
fn between_scopes_the_step_card_names_the_last_one() {
    let events = vec![
        entered(SEC, 1, None, "UNet"),
        returned(2 * SEC, 1),
        mark(60 * SEC, "end"),
    ];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let (_, buf) = flow(80, 20, &set, &UiState::default(), ctx_replay());
    assert!(
        dump(&buf).contains("▸ no scope open · last: UNet"),
        "{}",
        dump(&buf)
    );
}

fn step_row(buffer: &Buffer) -> String {
    dump(buffer)
        .lines()
        .rfind(|l| l.starts_with('▸'))
        .unwrap()
        .trim_end()
        .to_string()
}

#[test]
fn the_step_card_says_how_long_the_scope_has_run() {
    let events = vec![entered(10 * SEC, 1, None, "denoise"), mark(22 * SEC, "now")];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let (_, buf) = flow(80, 20, &set, &UiState::default(), ctx_replay());
    assert_eq!(step_row(&buf), "▸ denoise · 12 s");
    // Past a minute it reads as a clock.
    let events = vec![
        entered(10 * SEC, 1, None, "denoise"),
        mark(135 * SEC, "now"),
    ];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let (_, buf) = flow(80, 20, &set, &UiState::default(), ctx_replay());
    assert_eq!(step_row(&buf), "▸ denoise · 02:05");
}

fn ui_with_kernels() -> UiState {
    use smeltr_core::event::{OpSample, Payload, Source};
    let op = |name: &str, gpu_ns: u64| OpSample {
        name: name.into(),
        symbol: None,
        gpu_ns,
        count: 1,
        apportioned_ns: None,
    };
    UiState::rebuild(&[ev(
        SEC,
        S,
        Source::MetalHook,
        Some(100),
        Payload::MetalCbOps {
            cb_id: 203,
            ops: vec![op("conv2d", 750), op("matmul", 250)],
        },
    )])
}

#[test]
fn the_step_card_names_the_top_kernel() {
    // The lanes-only layout has no GPU box: the card is where it shows.
    let events = vec![entered(10 * SEC, 1, None, "denoise"), mark(22 * SEC, "now")];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let (_, buf) = flow(80, 20, &set, &ui_with_kernels(), ctx_replay());
    assert_eq!(
        step_row(&buf),
        "▸ denoise · 12 s · 75 % of GPU time in conv2d"
    );
}

#[test]
fn the_step_card_drops_its_tail_before_its_head() {
    let mut events = vec![
        entered(10 * SEC, 1, None, "denoise"),
        entered(11 * SEC, 2, Some(1), "UNet"),
        mark(22 * SEC, "now"),
    ];
    events.push(alloc(5 * SEC, 9, 2 * GIB));
    events.push(mlx_poll(22 * SEC, 4 * GIB, GIB));
    events.sort_by_key(|e| e.ts_mono_ns);
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let ui = ui_with_kernels();
    let wide = step_row(&flow(120, 20, &set, &ui, ctx_replay()).1);
    assert_eq!(
        wide,
        "▸ denoise · 12 s · UNet · 1st pass · 75 % of GPU time in conv2d · 1.00 GiB reusable in the MLX cache"
    );
    // Whole parts go, last first; nothing is cut mid-word.
    let narrow = step_row(&flow(70, 20, &set, &ui, ctx_replay()).1);
    assert_eq!(
        narrow,
        "▸ denoise · 12 s · UNet · 1st pass · 75 % of GPU time in conv2d"
    );
    let narrower = step_row(&flow(60, 20, &set, &ui, ctx_replay()).1);
    assert_eq!(narrower, "▸ denoise · 12 s · UNet · 1st pass");
}

#[test]
fn long_and_non_ascii_scope_names_are_cut_not_overflowed() {
    let name = "étape-de-débruitage-".repeat(20);
    let events = vec![entered(SEC, 1, None, &name), mark(60 * SEC, "end")];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    for (w, h) in [(60, 12), (100, 28), (140, 40)] {
        let (drawn, buf) = flow(w, h, &set, &UiState::default(), ctx_replay());
        assert!(drawn);
        assert!(dump(&buf).contains('…'), "{}", dump(&buf));
    }
}

#[test]
fn flow_view_never_panics_across_sizes() {
    let set = replay_set();
    let ui = UiState::rebuild(&sample_session());
    for w in [1u16, 20, 59, 60, 61, 99, 100, 101, 250] {
        for h in [1u16, 11, 12, 13, 27, 28, 29, 90] {
            let _ = flow(w, h, &set, &ui, ctx_replay());
            let _ = flow(w, h, &set, &ui, ctx_live());
        }
    }
    // An empty replay and a zero-length session.
    let empty = FlowSet::new(FollowMode::Replay, None);
    let zero = FlowCtx {
        mode_label: "replay",
        replay: Some((0, 0)),
        whole: None,
        ..FlowCtx::default()
    };
    let _ = flow(120, 30, &empty, &UiState::default(), zero);
    let one = FlowSet::rebuild(FollowMode::Replay, None, &[mark(5, "only")]);
    let _ = flow(120, 30, &one, &UiState::default(), zero);
}

// ---- disk and CPU ----

#[test]
fn the_ssd_box_says_what_is_being_read_right_now() {
    let files = [OpenedFile {
        name: "unet.safetensors".into(),
        size_bytes: 4 * GIB,
        opened_ns: 0,
    }];
    let title = |disk: DiskNow| dump_of(48, 6, |f| render_files(f, f.area(), &files, &disk));
    let reading = title(DiskNow {
        read_bytes_per_s: Some(300 * MIB),
        read_total_bytes: Some(3 * GIB / 2),
    });
    assert!(reading.contains("SSD — reading 300.0 MiB/s"), "{reading}");
    // What actually came off the disk: against a 4 GiB file it tells a
    // partly cached load from a cold one.
    assert!(reading.contains("read 1.50 GiB from disk"), "{reading}");
    let idle = title(DiskNow {
        read_bytes_per_s: Some(200 * 1024),
        read_total_bytes: Some(3 * GIB / 2),
    });
    assert!(idle.contains("SSD — idle"), "{idle}");
    // A session without the counter claims nothing about the disk.
    let unknown = title(NO_DISK);
    assert!(unknown.contains("SSD — files opened"), "{unknown}");
    assert!(!unknown.contains("idle") && !unknown.contains("from disk"));
}

#[test]
fn the_cpu_box_groups_performance_and_efficiency_cores() {
    let cpu = CpuNow {
        cores: Some(Cores {
            // Kernel order: efficiency cores first.
            busy_permille: vec![100, 1000, 500, 0],
            efficiency_cores: 2,
        }),
        process_permille: Some(1500),
    };
    let out = dump_of(60, 3, |f| {
        render_cpu(f, f.area(), &cpu, "not recorded", &tc())
    });
    assert!(out.contains("CPU"), "{out}");
    // Performance cores are shown first: they are where inference runs.
    assert!(out.contains("P ▄▁  E ▁█"), "{out}");
    assert!(out.contains("process 150 %"), "{out}");
}

#[test]
fn the_cpu_box_without_performance_levels_is_one_group() {
    let cpu = CpuNow {
        cores: Some(Cores {
            busy_permille: vec![1000, 0, 500],
            efficiency_cores: 0,
        }),
        process_permille: None,
    };
    let out = dump_of(60, 3, |f| {
        render_cpu(f, f.area(), &cpu, "not recorded", &tc())
    });
    assert!(out.contains("█▁▄"), "{out}");
    assert!(!out.contains("P ") && !out.contains("E ") && !out.contains("process"));
}

#[test]
fn the_cpu_box_of_an_older_session_says_not_recorded() {
    let cpu = CpuNow {
        cores: None,
        process_permille: None,
    };
    let out = dump_of(60, 3, |f| {
        render_cpu(f, f.area(), &cpu, "not recorded", &tc())
    });
    assert!(out.contains("not recorded"), "{out}");
    for w in [0u16, 1, 2, 5, 12] {
        let _ = dump_of(w, 3, |f| {
            render_cpu(f, f.area(), &cpu, "not recorded", &tc())
        });
    }
}

#[test]
fn disk_and_cpu_lanes_show_when_the_work_happened() {
    let events = io_session();
    let whole = FlowSet::rebuild(FollowMode::Replay, None, &events);
    // Scrubbed to 15 s: the lanes still show the rest of the session.
    let upto = events.partition_point(|e| e.ts_mono_ns <= 15 * SEC);
    let played = FlowSet::rebuild(FollowMode::Replay, None, &events[..upto]);
    let ctx = FlowCtx {
        mode_label: "replay",
        replay: Some((15 * SEC, 60 * SEC)),
        whole: Some(&whole),
        ..FlowCtx::default()
    };
    let (_, buf) = flow(110, 30, &played, &UiState::default(), ctx);
    // 100 plot columns for 60 s: reads from 2 s to 10 s, load after 20 s.
    let disk = ink(&lane_row(&buf, "disk"));
    assert!(!disk.is_empty(), "{}", dump(&buf));
    assert!(
        disk.iter().all(|c| (10 + 2..=10 + 19).contains(c)),
        "{disk:?}"
    );
    let cpu = lane_row(&buf, "cpu");
    let loaded = ink(&cpu).into_iter().filter(|c| *c > 10 + 40).count();
    assert!(loaded > 50, "{cpu}");
    // Every lane is there, in the order the data flows.
    let labels: Vec<usize> = ["disk", "memory", "gpu", "cpu", "scopes"]
        .iter()
        .map(|label| {
            let at = dump(&buf).lines().position(|l| l.starts_with(label));
            at.unwrap_or_else(|| panic!("no {label} lane"))
        })
        .collect();
    assert!(labels.windows(2).all(|w| w[0] < w[1]), "{labels:?}");
}

#[test]
fn background_reads_under_the_floor_leave_the_disk_lane_empty() {
    // Seen on a real run: bytecode caches and logs read tens of KiB/s all
    // along, and the lane showed the disk as busy during pure GPU work.
    let mut events = vec![started(0, S, Some(100)), footprint_io(7, 100, 0, 0)];
    let mut read = 0;
    for t in (2..=60u64).step_by(2) {
        // 64 KiB/s throughout, plus a 400 MiB/s load between 20 s and 30 s.
        read += 128 * 1024 + if (22..=30).contains(&t) { 800 * MIB } else { 0 };
        events.push(footprint_io(t * SEC + 7, 100, read, 0));
    }
    events.push(mark(60 * SEC, "end"));
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let (_, buf) = flow(110, 30, &set, &UiState::default(), ctx_replay());
    // The lane is two rows high here; the faintest glyphs sit on the lower.
    let text = dump(&buf);
    let top = text.lines().position(|l| l.starts_with("disk")).unwrap();
    let disk: Vec<usize> = text.lines().skip(top).take(2).flat_map(ink).collect();
    assert!(!disk.is_empty(), "{text}");
    // 100 plot columns for 60 s: the load spans columns 33..=50.
    assert!(
        disk.iter().all(|c| (10 + 32..=10 + 51).contains(c)),
        "{disk:?}"
    );
}

#[test]
fn lanes_of_a_session_without_the_data_say_not_recorded() {
    // Sessions recorded by 0.32 and earlier: an empty lane would read as
    // "the disk was idle", which nobody measured.
    let set = replay_set();
    for (w, h) in [(110u16, 30u16), (60, 12)] {
        let (_, buf) = flow(w, h, &set, &UiState::default(), ctx_replay());
        for label in ["disk", "cpu"] {
            let row = lane_row(&buf, label);
            assert!(row.contains("not recorded"), "{w}x{h}: {row}");
            assert!(ink(&row).is_empty(), "{row}");
        }
    }
    let io = FlowSet::rebuild(FollowMode::Replay, None, &io_session());
    let (_, buf) = flow(110, 30, &io, &UiState::default(), ctx_replay());
    for label in ["disk", "cpu"] {
        assert!(!lane_row(&buf, label).contains("not recorded"));
    }
}

#[test]
fn the_full_layout_has_the_cpu_box_beside_the_gpu_box() {
    let io = FlowSet::rebuild(FollowMode::Replay, None, &io_session());
    let (_, buf) = flow(120, 30, &io, &UiState::default(), ctx_replay());
    let out = dump(&buf);
    let row = out
        .lines()
        .find(|l| l.contains("CPU") && l.contains("GPU"))
        .unwrap_or_else(|| panic!("CPU and GPU boxes not on one row:\n{out}"));
    assert!(row.find("CPU") < row.find("GPU"));
    assert!(out.contains("P ") && out.contains("E "), "{out}");
    assert!(out.contains("SSD — idle"), "{out}"); // at 60 s nothing is read
    assert!(out.contains("f: panels"), "{out}");
}

#[test]
fn with_no_recording_the_machine_at_rest_is_drawn() {
    let ambient = Uuid::from_u128(0xa3b1);
    let mut set = FlowSet::new(FollowMode::Live, Some(machine(32 * GIB)));
    set.ingest(&vm(1, 4 * GIB, 4 * GIB, 0));
    set.ingest(&cores_in(ambient, None, 2, &[100, 100, 900, 300], 2));
    let (_, buf) = flow(120, 30, &set, &UiState::default(), ctx_live());
    let out = dump(&buf);
    assert!(out.contains("Waiting for a recording"), "{out}");
    assert!(
        out.contains("Unified memory — 8.00 GiB / 32.00 GiB"),
        "{out}"
    );
    assert!(out.contains("P ▇▂  E ▁▁"), "{out}");
    // Nothing is traced, so there is no "other": it is simply what is in use.
    assert!(
        out.contains("in use 8.00 GiB") && !out.contains("other"),
        "{out}"
    );
    // No process is traced: nothing may be labelled as one.
    assert!(
        !out.contains("process") && !out.contains("long-lived"),
        "{out}"
    );
}

#[test]
fn replaying_a_session_with_no_traced_process_shows_the_machine() {
    // `smeltr sessions open <ambient>` now lands on the flow view: it must
    // not show a traced process of 0 B and call the machine unknown.
    let mut events = vec![started(0, S, None)];
    for t in (0..=20u64).step_by(2) {
        events.push(vm(t * SEC + 1, 5 * GIB, 4 * GIB, 0));
        events.push(cores_in(S, None, t * SEC + 2, &[100, 100, 900, 300], 2));
    }
    let set = FlowSet::rebuild(FollowMode::Replay, Some(machine(32 * GIB)), &events);
    let ctx = FlowCtx {
        mode_label: "replay",
        replay: Some((20 * SEC, 20 * SEC)),
        whole: None,
        ..FlowCtx::default()
    };
    let (_, buf) = flow(120, 30, &set, &UiState::default(), ctx);
    let out = dump(&buf);
    assert!(
        out.contains("Unified memory — 9.00 GiB / 32.00 GiB"),
        "{out}"
    );
    assert!(out.contains("in use 9.00 GiB"), "{out}");
    assert!(out.contains("P ▇▂  E ▁▁"), "{out}");
    assert!(out.contains("no traced process"), "{out}");
    for wrong in [
        "process 0 B",
        "other ?",
        "not recorded",
        "long-lived",
        "SSD",
    ] {
        assert!(!out.contains(wrong), "{wrong} in:\n{out}");
    }
}

#[test]
fn a_recording_in_its_first_seconds_says_it_is_waiting_for_samples() {
    // Every recording starts with two seconds before the first sample:
    // "not recorded" there would be false on every single run.
    let set = FlowSet::rebuild(
        FollowMode::Live,
        None,
        &[started(0, S, Some(100)), alloc(SEC, 1, 64 * MIB)],
    );
    let (_, buf) = flow(120, 30, &set, &UiState::default(), ctx_live());
    let out = dump(&buf);
    assert!(out.contains("waiting for the first sample"), "{out}");
    assert!(!out.contains("not recorded"), "{out}");
}

#[test]
fn the_new_parts_never_panic_across_sizes() {
    let io = FlowSet::rebuild(FollowMode::Replay, None, &io_session());
    let mut idle = FlowSet::new(FollowMode::Live, Some(machine(32 * GIB)));
    idle.ingest(&vm(1, 4 * GIB, 4 * GIB, 0));
    idle.ingest(&cores_in(Uuid::from_u128(9), None, 2, &[1000; 64], 200));
    for w in [1u16, 20, 59, 60, 61, 99, 100, 101, 250] {
        for h in [1u16, 11, 12, 13, 27, 28, 29, 90] {
            let _ = flow(w, h, &io, &UiState::default(), ctx_replay());
            let _ = flow(w, h, &idle, &UiState::default(), ctx_live());
        }
    }
}

// ---- through the app's top-level render ----

fn app_frame(w: u16, h: u16, flow: bool, status: Option<&str>) -> String {
    let set = replay_set();
    let ui = UiState::rebuild(&sample_session());
    let palette = tc();
    let ctx = RenderCtx {
        focus: Panel::Timeline,
        paused: false,
        mode_label: "replay",
        show_hot_kernels: false,
        show_models: false,
    };
    let overlay = RenderOverlay {
        status,
        replay: Some(ReplayGauge {
            playing: true,
            at_end: false,
            position_ns: 30 * SEC,
            duration_ns: 60 * SEC,
        }),
        flow: flow.then_some(FlowOverlay {
            set: &set,
            whole: None,
            palette: &palette,
            view: FlowView::default(),
            selected: None,
        }),
        ..Default::default()
    };
    dump_of(w, h, |f| render(f, &ui, ctx, overlay))
}

#[test]
fn the_app_draws_the_flow_view_under_its_usual_header() {
    let out = app_frame(140, 44, true, None);
    assert!(out.contains("smeltr · replay"), "{out}");
    assert!(out.contains("▶ 00:30 / 01:00"), "the replay gauge:\n{out}");
    assert!(out.contains("flow · replay · 00000000"), "{out}");
    assert!(
        out.contains("Unified memory") && out.contains("▸ denoise"),
        "{out}"
    );
    assert!(!out.contains("Metal CBs"), "{out}");
    assert!(!out.contains("too small"), "{out}");
}

#[test]
fn without_the_flow_overlay_the_classic_panels_are_unchanged() {
    let out = app_frame(140, 44, false, None);
    assert!(
        out.contains("Metal CBs") && !out.contains("flow · replay"),
        "{out}"
    );
}

#[test]
fn a_terminal_too_small_for_the_flow_view_keeps_the_classic_panels_and_says_why() {
    let out = app_frame(110, 14, true, None);
    assert!(out.contains("Metal CBs"), "{out}");
    assert!(
        out.contains("terminal too small for the flow view (needs 60x15)"),
        "{out}"
    );
    assert!(!out.contains("flow · replay"), "{out}");
    // A status already on screen stays in the title.
    let out = app_frame(140, 14, true, Some("snapshot saved"));
    assert!(
        out.contains("snapshot saved") && out.contains("too small"),
        "{out}"
    );
}

#[test]
fn each_view_names_the_key_that_leads_to_the_other() {
    let panels = app_frame(140, 40, false, None);
    assert!(
        panels.contains("f: flow") && !panels.contains("f: panels"),
        "{panels}"
    );
    let flow = app_frame(140, 40, true, None);
    assert!(
        flow.contains("f: panels") && !flow.contains("f: flow"),
        "{flow}"
    );
}

#[test]
fn the_too_small_notice_is_readable_on_the_narrow_terminal_that_causes_it() {
    // The title is cut long before a status at its end: the notice has a
    // line of its own.
    let out = app_frame(58, 20, true, None);
    assert!(
        out.contains("terminal too small for the flow view (needs 60x15)"),
        "{out}"
    );
    let out = app_frame(40, 20, true, None);
    assert!(
        out.contains("terminal too small for the flow view"),
        "{out}"
    );
    // Without the flow view asked for, nothing is said.
    assert!(!app_frame(58, 20, false, None).contains("too small"));
}

// ---- step 3: zoom ---------------------------------------------------------

#[test]
fn the_live_window_follows_the_zoom_level() {
    let now = 3_600 * SEC;
    let width = |zoom| {
        let (from, to) = window_for(None, 0, now, zoom);
        assert_eq!(to, now);
        (to - from) / SEC
    };
    assert_eq!(
        [-3, -2, -1, 0, 1, 2, 3].map(width),
        [1800, 600, 300, 120, 60, 30, 15]
    );
    // Out-of-range levels are the nearest one; a young recording starts at 0.
    assert_eq!((width(-9), width(9)), (1800, 15));
    assert_eq!(window_for(None, 0, 10 * SEC, 0), (0, 10 * SEC));
    assert_eq!(window_for(None, 0, 0, 0), (0, 1));
}

#[test]
fn a_zoomed_replay_window_stays_around_the_cursor_and_inside_the_session() {
    let first = 7 * SEC; // sessions do not start at zero
    let at = |position, zoom| {
        let (from, to) = window_for(Some((position, 60 * SEC)), first, 0, zoom);
        (from - first, to - first)
    };
    assert_eq!(at(30 * SEC, 0), (0, 60 * SEC));
    assert_eq!(at(30 * SEC, -2), (0, 60 * SEC));
    assert_eq!(at(30 * SEC, 2), (22 * SEC + SEC / 2, 37 * SEC + SEC / 2));
    assert_eq!(at(0, 2), (0, 15 * SEC));
    assert_eq!(at(60 * SEC, 2), (45 * SEC, 60 * SEC));
    // Never closer than five seconds, never wider than the session.
    assert_eq!(at(30 * SEC, 12), (27 * SEC + SEC / 2, 32 * SEC + SEC / 2));
    assert_eq!(
        window_for(Some((SEC, 3 * SEC)), first, 0, 5),
        (first, first + 3 * SEC)
    );
    let (from, to) = window_for(Some((0, 0)), first, 0, 3);
    assert!(to > from);
}

/// Columns holding ink anywhere in the lane that starts at `label` and
/// ends where the lane `next` starts.
fn lane_columns(buffer: &Buffer, label: &str, next: &str) -> std::collections::BTreeSet<usize> {
    let text = dump(buffer);
    text.lines()
        .skip_while(|l| !l.starts_with(label))
        .take_while(|l| !l.starts_with(next))
        .flat_map(ink)
        .collect()
}

fn zoomed(zoom: i8, position: u64) -> FlowCtx<'static> {
    FlowCtx {
        mode_label: "replay",
        replay: Some((position, 60 * SEC)),
        view: FlowView {
            zoom,
            ..FlowView::default()
        },
        ..FlowCtx::default()
    }
}

#[test]
fn zooming_in_spreads_the_same_activity_over_more_columns() {
    // One command buffer running from 28 s to 32 s of a 60 s session.
    let events = vec![
        started(0, S, Some(100)),
        committed(28 * SEC, 1),
        scheduled(28 * SEC + 1, 1),
        completed(32 * SEC, 1),
        mark(60 * SEC, "end"),
    ];
    let set = FlowSet::rebuild(FollowMode::Replay, None, &events);
    let ui = UiState::default();
    let cols = |zoom| {
        let (_, buf) = flow(110, 30, &set, &ui, zoomed(zoom, 30 * SEC));
        lane_columns(&buf, "gpu", "cpu").len()
    };
    let (whole, closer) = (cols(0), cols(2));
    // 100 plot columns: 4 s of 60 is about 7 of them, 4 s of 15 about 27.
    assert!((6..=8).contains(&whole), "{whole}");
    assert!((25..=28).contains(&closer), "{closer}");
}

#[test]
fn a_zoomed_replay_labels_both_ends_of_its_ruler_and_says_so() {
    let set = FlowSet::rebuild(FollowMode::Replay, None, &sample_session());
    let ui = UiState::default();
    let (_, buf) = flow(110, 30, &set, &ui, zoomed(2, 30 * SEC));
    let out = dump(&buf);
    let ruler = out.lines().find(|l| l.contains('▾')).unwrap();
    assert!(
        ruler.contains("00:22") && ruler.contains("00:30"),
        "{ruler}"
    );
    assert!(ruler.trim_end().ends_with("00:37"), "{ruler}");
    assert!(out.lines().next().unwrap().contains("· zoom ×4"), "{out}");
    // Unzoomed: no claim, and the ruler ends at the cursor label as before.
    let (_, buf) = flow(110, 30, &set, &ui, zoomed(0, 30 * SEC));
    assert!(!dump(&buf).contains("zoom"), "{}", dump(&buf));
}

#[test]
fn a_live_view_says_which_window_it_shows_when_not_the_default() {
    let set = FlowSet::rebuild(FollowMode::Live, None, &sample_session());
    let ui = UiState::default();
    let ctx = |zoom| FlowCtx {
        view: FlowView {
            zoom,
            ..FlowView::default()
        },
        ..ctx_live()
    };
    let header = |zoom| {
        let (_, buf) = flow(110, 30, &set, &ui, ctx(zoom));
        dump(&buf).lines().next().unwrap().to_string()
    };
    assert!(header(2).contains("· window 30 s"), "{}", header(2));
    assert!(header(-1).contains("· window 5 min"), "{}", header(-1));
    assert!(!header(0).contains("window"), "{}", header(0));
}

// ---- step 3: selection ----------------------------------------------------

fn flow_hits(w: u16, h: u16, set: &FlowSet, ctx: FlowCtx) -> (Hits, Buffer) {
    let mut hits = None;
    let buf = buffer_of(w, h, |f| {
        hits = render_flow(f, f.area(), set, &UiState::default(), ctx, &tc());
    });
    if std::env::var_os("SMELTR_SHOW").is_some() {
        println!("{}", dump(&buf));
    }
    (hits.expect("the view fits"), buf)
}

fn selecting<'a>(target: &'a Target, ctx: FlowCtx<'a>) -> FlowCtx<'a> {
    FlowCtx {
        selected: Some(target),
        ..ctx
    }
}

fn scope(name: &str, start_ns: u64) -> Target {
    Target::Scope {
        name: name.into(),
        start_ns,
    }
}

#[test]
fn hits_find_the_target_under_a_cell_and_walk_them_in_screen_order() {
    let hits = Hits {
        // Pushed out of order: the walk goes by row, then by column.
        targets: vec![
            (Rect::new(10, 9, 5, 1), scope("b", 2)),
            (Rect::new(4, 2, 6, 3), Target::Tile { id: 7, born_ns: 0 }),
            (Rect::new(10, 2, 2, 3), Target::Region(Region::Free)),
        ],
        lanes: Some(Rect::new(0, 6, 40, 5)),
    };
    assert_eq!(hits.at(4, 2), Some(&Target::Tile { id: 7, born_ns: 0 }));
    assert_eq!(hits.at(9, 4), Some(&Target::Tile { id: 7, born_ns: 0 }));
    assert_eq!(hits.at(10, 4), Some(&Target::Region(Region::Free)));
    assert_eq!(hits.at(9, 5), None);
    assert_eq!(hits.at(14, 9), Some(&scope("b", 2)));
    assert_eq!(hits.at(15, 9), None);
    let free = Target::Region(Region::Free);
    assert_eq!(
        hits.next(None, true),
        Some(&Target::Tile { id: 7, born_ns: 0 })
    );
    assert_eq!(
        hits.next(Some(&Target::Tile { id: 7, born_ns: 0 }), true),
        Some(&free)
    );
    assert_eq!(hits.next(Some(&free), true), Some(&scope("b", 2)));
    assert_eq!(
        hits.next(Some(&scope("b", 2)), true),
        Some(&Target::Tile { id: 7, born_ns: 0 })
    );
    assert_eq!(hits.next(None, false), Some(&scope("b", 2)));
    assert_eq!(
        hits.next(Some(&Target::Tile { id: 7, born_ns: 0 }), false),
        Some(&scope("b", 2))
    );
    // Something no longer on screen: start over.
    assert_eq!(
        hits.next(Some(&Target::Tile { id: 99, born_ns: 0 }), true),
        Some(&Target::Tile { id: 7, born_ns: 0 })
    );
    assert_eq!(Hits::default().next(None, true), None);
}

#[test]
fn every_cell_of_the_memory_bar_belongs_to_one_region() {
    let (hits, _) = flow_hits(140, 40, &replay_set(), ctx_replay());
    let mut bar: Vec<Rect> = hits
        .targets
        .iter()
        .filter(|(_, t)| !matches!(t, Target::Scope { .. }))
        .map(|(r, _)| *r)
        .collect();
    bar.sort_by_key(|r| r.x);
    assert!(bar.len() >= 3, "{bar:?}");
    // The SSD box takes 35 columns, the link 4: the memory box is 101
    // wide, 99 inside.
    assert_eq!(bar[0].x, 40);
    for pair in bar.windows(2) {
        assert_eq!(pair[0].x + pair[0].width, pair[1].x, "{bar:?}");
    }
    assert_eq!(bar.iter().map(|r| r.width).sum::<u16>(), 99);
    assert!(bar
        .iter()
        .all(|r| r.y == bar[0].y && r.height == bar[0].height));
    // The lanes report where the wheel applies.
    let lanes = hits.lanes.unwrap();
    assert!(lanes.y > bar[0].y && lanes.width > 100, "{lanes:?}");
}

/// One 512 MiB buffer allocated at 1 s on a 32 GiB machine, a 2 GiB
/// process, 9 GiB in use machine-wide; now is 200 s.
fn one_buffer() -> Vec<Event> {
    vec![
        started(0, S, Some(100)),
        alloc(SEC, 1, 512 * MIB),
        devmem(2 * SEC, 512 * MIB, 24 * GIB),
        footprint(3 * SEC, 100, 2 * GIB),
        vm(4 * SEC, 5 * GIB, 4 * GIB, 0),
        mark(200 * SEC, "now"),
    ]
}

fn replay_of(events: &[Event]) -> FlowSet {
    FlowSet::rebuild(FollowMode::Replay, Some(machine(32 * GIB)), events)
}

fn detail(set: &FlowSet, target: &Target) -> String {
    let (_, buf) = flow_hits(130, 30, set, selecting(target, ctx_replay()));
    step_row(&buf)
}

#[test]
fn the_selected_tile_is_drawn_reversed_and_described() {
    let set = replay_of(&one_buffer());
    let (hits, plain) = flow_hits(130, 30, &set, ctx_replay());
    let (rect, tile) = hits
        .targets
        .iter()
        .find(|(_, t)| matches!(t, Target::Tile { .. }))
        .unwrap();
    assert_eq!(
        tile,
        &Target::Tile {
            id: 1,
            born_ns: SEC
        }
    );
    let (_, buf) = flow_hits(130, 30, &set, selecting(tile, ctx_replay()));
    let reversed = |b: &Buffer, x, y| b[(x, y)].modifier.contains(Modifier::REVERSED);
    assert!(reversed(&buf, rect.x, rect.y));
    assert!(!reversed(&plain, rect.x, rect.y));
    // Only the selection is.
    assert!(!reversed(&buf, rect.x + rect.width, rect.y));
    assert_eq!(
        step_row(&buf),
        "▸ buffer · 512.0 MiB · long-lived~ · allocated 03:19 ago"
    );
}

#[test]
fn each_region_of_the_bar_has_its_detail() {
    let set = replay_of(&one_buffer());
    assert_eq!(
        detail(&set, &Target::Region(Region::ProcessRest)),
        "▸ process~ · 1.50 GiB · the traced process outside its Metal buffers"
    );
    assert_eq!(
        detail(&set, &Target::Region(Region::Other)),
        "▸ other · 7.00 GiB · the rest of the machine"
    );
    assert_eq!(
        detail(&set, &Target::Region(Region::Free)),
        "▸ free · 23.00 GiB"
    );
    // Small buffers, by role: three of 1 MiB, just allocated.
    let mut events = one_buffer();
    for id in 2..5 {
        events.push(alloc(199 * SEC, id, MIB));
    }
    // And two that have been there all along.
    events.push(alloc(SEC, 10, MIB));
    events.push(alloc(SEC, 11, MIB));
    events.sort_by_key(|e| e.ts_mono_ns);
    assert_eq!(
        detail(&replay_of(&events), &Target::Small(Role::Working)),
        "▸ small buffers, working~ · 3.0 MiB · each under 16.0 MiB"
    );
    assert_eq!(
        detail(&replay_of(&events), &Target::Small(Role::LongLived)),
        "▸ small buffers, long-lived~ · 2.0 MiB · each under 16.0 MiB"
    );
    // The device holds more than was seen allocated.
    // (A TUI attached mid-run: its first event is far from the start.)
    let events = vec![
        alloc(600 * SEC, 1, 512 * MIB),
        devmem(601 * SEC, 4 * GIB, 24 * GIB),
        mark(700 * SEC, "now"),
    ];
    assert_eq!(
        detail(&replay_of(&events), &Target::Region(Region::BeforeAttach)),
        "▸ before attach · 3.50 GiB · allocated before the TUI was watching"
    );
    // No system-wide sample.
    let events: Vec<Event> = one_buffer()
        .into_iter()
        .filter(|e| e.source != smeltr_core::event::Source::Vm)
        .collect();
    assert_eq!(
        detail(&replay_of(&events), &Target::Region(Region::Unknown)),
        "▸ unknown · no system-wide sample in this session"
    );
}

#[test]
fn a_selected_scope_gives_its_times() {
    let events = vec![
        mark(0, "start"),
        entered(14 * SEC, 1, None, "denoise"),
        returned(22 * SEC + SEC / 2, 1),
        entered(40 * SEC, 2, None, "decode"),
        mark(60 * SEC, "now"),
    ];
    let set = replay_of(&events);
    let (hits, _) = flow_hits(130, 30, &set, ctx_replay());
    let scopes: Vec<&Target> = hits
        .targets
        .iter()
        .map(|(_, t)| t)
        .filter(|t| matches!(t, Target::Scope { .. }))
        .collect();
    assert_eq!(
        scopes,
        [&scope("denoise", 14 * SEC), &scope("decode", 40 * SEC)]
    );
    assert_eq!(detail(&set, scopes[0]), "▸ denoise · 00:14 → 00:22 · 8.5 s");
    assert_eq!(
        detail(&set, scopes[1]),
        "▸ decode · since 00:40 · running for 20 s"
    );
    // Its cells are the ones reversed.
    let (rect, _) = hits.targets.iter().find(|(_, t)| t == scopes[0]).unwrap();
    let (_, buf) = flow_hits(130, 30, &set, selecting(scopes[0], ctx_replay()));
    assert!(buf[(rect.x, rect.y)].modifier.contains(Modifier::REVERSED));
    assert_eq!(buf[(rect.x, rect.y)].symbol(), "d");
}

#[test]
fn a_selection_that_is_gone_says_so() {
    let mut events = one_buffer();
    events.push(free(150 * SEC, 1));
    events.sort_by_key(|e| e.ts_mono_ns);
    let set = replay_of(&events);
    assert_eq!(
        detail(
            &set,
            &Target::Tile {
                id: 1,
                born_ns: SEC
            }
        ),
        "▸ buffer freed"
    );
    assert_eq!(detail(&set, &scope("gone", 5)), "▸ scope no longer in view");
    // A region the bar no longer has reads as empty, not as stale figures.
    assert_eq!(
        detail(&set, &Target::Region(Region::BeforeAttach)),
        "▸ before attach · 0 B · allocated before the TUI was watching"
    );
}

// ---- step 3: links ---------------------------------------------------------

fn at_phase(phase: u32) -> FlowCtx<'static> {
    FlowCtx {
        view: FlowView {
            phase,
            ..FlowView::default()
        },
        ..ctx_live()
    }
}

/// The cells that differ between two frames.
fn changed(a: &Buffer, b: &Buffer) -> Vec<(u16, u16)> {
    let area = a.area;
    let mut out = vec![];
    for y in 0..area.height {
        for x in 0..area.width {
            if a[(x, y)] != b[(x, y)] {
                out.push((x, y));
            }
        }
    }
    out
}

/// A process that read `mib` MiB over the last two seconds; now is 3.5 s.
fn reading(mib: u64) -> Vec<Event> {
    vec![
        started(0, S, Some(100)),
        footprint_io(SEC, 100, 0, 0),
        footprint_io(3 * SEC, 100, mib * MIB, 0),
        mark(3 * SEC + SEC / 2, "now"),
    ]
}

#[test]
fn the_disk_link_moves_only_while_bytes_flow() {
    let live = |events: &[Event]| FlowSet::rebuild(FollowMode::Live, None, events);
    let ui = UiState::default();
    let frame = |set: &FlowSet, phase| flow(120, 30, set, &ui, at_phase(phase)).1;
    // 120 columns: the SSD box takes 30, the link the next four, on the
    // middle row of the bar.
    let link = |buf: &Buffer| -> String { (30..34).map(|x| buf[(x, 4)].symbol()).collect() };

    let set = live(&reading(800));
    let frames: Vec<Buffer> = (0..5).map(|p| frame(&set, p)).collect();
    assert_eq!(
        frames.iter().map(link).collect::<Vec<_>>(),
        ["▸···", "·▸··", "··▸·", "···▸", "▸···"]
    );
    // Nothing else on screen moves with the phase.
    let moved = changed(&frames[0], &frames[1]);
    assert!(!moved.is_empty() && moved.iter().all(|(x, y)| (30..34).contains(x) && *y == 4));

    // Under the floor, with no counter at all, or once the recording has
    // ended: no link, and the phase changes nothing.
    let mut ended_events = reading(800);
    ended_events.push(ended(3 * SEC + SEC / 2 + 1, S));
    for events in [
        reading(1),
        vec![started(0, S, Some(100)), mark(SEC, "now")],
        ended_events,
    ] {
        let set = live(&events);
        let (a, b) = (frame(&set, 0), frame(&set, 1));
        assert_eq!(link(&a), "    ", "{}", dump(&a));
        assert!(changed(&a, &b).is_empty());
    }
}

#[test]
fn the_gpu_link_pulses_only_with_buffers_in_flight() {
    let ui = UiState::default();
    let busy = FlowSet::rebuild(
        FollowMode::Live,
        None,
        &[
            started(0, S, Some(100)),
            committed(SEC, 1),
            scheduled(SEC + 1, 1),
            mark(2 * SEC, "now"),
        ],
    );
    let frame = |set: &FlowSet, phase| flow(120, 30, set, &ui, at_phase(phase)).1;
    // The GPU box is the right half, under the memory box: its top border
    // is row 9, and the link follows its title.
    let cells = |buf: &Buffer| -> Vec<(String, Color)> {
        (65..68)
            .map(|x| (buf[(x, 9)].symbol().to_string(), buf[(x, 9)].fg))
            .collect()
    };
    let bright = |buf: &Buffer| -> Vec<usize> {
        cells(buf)
            .iter()
            .enumerate()
            .filter(|(_, (_, fg))| *fg == tc().gpu())
            .map(|(i, _)| i)
            .collect()
    };
    for phase in 0..4u32 {
        let buf = frame(&busy, phase);
        assert!(cells(&buf).iter().all(|(s, _)| s == "↓"), "{}", dump(&buf));
        assert_eq!(bright(&buf), [phase as usize % 3]);
    }
    let moved = changed(&frame(&busy, 0), &frame(&busy, 1));
    assert!(
        moved.iter().all(|(x, y)| (65..68).contains(x) && *y == 9),
        "{moved:?}"
    );

    let idle = FlowSet::rebuild(
        FollowMode::Live,
        None,
        &[
            started(0, S, Some(100)),
            committed(SEC, 1),
            scheduled(SEC + 1, 1),
            completed(SEC + 5, 1),
            mark(2 * SEC, "now"),
        ],
    );
    let (a, b) = (frame(&idle, 0), frame(&idle, 1));
    assert!(cells(&a).iter().all(|(s, _)| s == "─"), "{}", dump(&a));
    assert!(changed(&a, &b).is_empty());
}

// ---- step 3: the compact layout --------------------------------------------

#[test]
fn mid_size_terminals_get_the_compact_layout() {
    use FlowLayout::*;
    for (w, h, expected) in [
        (100, 28, Full),
        (99, 28, Compact),
        (100, 27, Compact),
        (80, 18, Compact),
        (79, 18, LanesOnly),
        (80, 17, LanesOnly),
        (60, 12, LanesOnly),
        (59, 12, TooSmall),
        (60, 11, TooSmall),
    ] {
        assert_eq!(layout_for(w, h), expected, "{w}x{h}");
    }
}

#[test]
fn the_compact_layout_keeps_the_machine_figures() {
    let set = FlowSet::rebuild(FollowMode::Replay, Some(machine(32 * GIB)), &io_session());
    let ui = UiState::default();
    let full = dump(&flow(140, 40, &set, &ui, ctx_replay()).1);
    let compact = dump(&flow(96, 24, &set, &ui, ctx_replay()).1);
    // What the memory box's title says after its name.
    let figures = full
        .split("Unified memory — ")
        .nth(1)
        .unwrap()
        .split('─')
        .next()
        .unwrap()
        .to_string();
    // Two rows labelled "now": the bar with its figures, then the rest.
    let mut rows = compact.lines().skip_while(|l| !l.starts_with("now"));
    let memory = rows.next().unwrap();
    assert!(memory.contains(&figures), "{figures:?} not in {memory:?}");
    let now = rows.next().unwrap();
    assert!(now.starts_with("     "), "{now:?}");
    // The lane keeps the name "memory" to itself.
    assert_eq!(
        compact.lines().filter(|l| l.starts_with("memory")).count(),
        1
    );
    // The same words as the boxes: SSD title, CPU box, GPU box.
    for part in [
        "ssd idle",
        "cpu P ",
        "  E ",
        "process 150 %",
        "gpu ",
        " % busy",
    ] {
        assert!(now.contains(part), "{part:?} not in {now:?}");
    }
    assert!(
        full.contains("SSD — idle") && full.contains("process 150 %"),
        "{full}"
    );
    // No boxes, and the lanes and the step card are still there.
    assert!(!compact.contains('┌') && compact.contains("scopes") && compact.contains('▸'));
}

#[test]
fn the_compact_bar_is_the_same_bar_and_can_be_selected() {
    let set = replay_of(&one_buffer());
    let (hits, buf) = flow_hits(96, 24, &set, ctx_replay());
    let bar: Vec<&(Rect, Target)> = hits
        .targets
        .iter()
        .filter(|(_, t)| !matches!(t, Target::Scope { .. }))
        .collect();
    let width: u16 = bar.iter().map(|(r, _)| r.width).sum();
    assert!(width >= 20, "{bar:?}");
    assert!(bar.iter().all(|(r, _)| r.height == 1 && r.y == bar[0].0.y));
    // 512 MiB of 32 GiB: at least one cell is the buffer's.
    let (rect, tile) = bar
        .iter()
        .find(|(_, t)| {
            *t == Target::Tile {
                id: 1,
                born_ns: SEC,
            }
        })
        .unwrap();
    assert_eq!(buf[(rect.x, rect.y)].symbol(), " ");
    let (_, buf) = flow_hits(96, 24, &set, selecting(tile, ctx_replay()));
    assert!(buf[(rect.x, rect.y)].modifier.contains(Modifier::REVERSED));
    assert!(step_row(&buf).starts_with("▸ buffer · 512.0 MiB"));
}

#[test]
fn the_compact_layout_never_panics_across_sizes_and_states() {
    let ambient = vec![
        started(0, S, None),
        vm(SEC, 5 * GIB, 4 * GIB, 0),
        cores_in(S, None, 2 * SEC, &[100, 900], 1),
    ];
    let name = "étape-de-débruitage-".repeat(20);
    let long = vec![entered(SEC, 1, None, &name), mark(60 * SEC, "end")];
    let sets = [
        FlowSet::rebuild(FollowMode::Replay, Some(machine(32 * GIB)), &io_session()),
        FlowSet::rebuild(FollowMode::Replay, None, &sample_session()),
        FlowSet::rebuild(FollowMode::Replay, Some(machine(32 * GIB)), &ambient),
        FlowSet::rebuild(FollowMode::Replay, None, &long),
        FlowSet::new(FollowMode::Live, Some(machine(32 * GIB))),
    ];
    let ui = UiState::default();
    for set in &sets {
        for w in 80..=99 {
            for h in 18..=27 {
                let (drawn, _) = flow(w, h, set, &ui, ctx_replay());
                assert!(drawn, "{w}x{h}");
            }
        }
    }
}

// ---- findings of the step-3 review ----------------------------------------

fn tile(id: u64, born_ns: u64) -> Target {
    Target::Tile { id, born_ns }
}

#[test]
fn in_a_replay_the_detail_is_told_at_the_cursor_not_at_the_end() {
    // The app always passes the whole session for the lanes: ages must
    // still be counted from the scrub position.
    let events = vec![
        started(0, S, Some(100)),
        alloc(SEC, 1, 512 * MIB),
        devmem(2 * SEC, 512 * MIB, 24 * GIB),
        entered(3 * SEC, 9, None, "denoise"),
        returned(40 * SEC, 9),
        mark(60 * SEC, "end"),
    ];
    let played: Vec<Event> = events
        .iter()
        .filter(|e| e.ts_mono_ns <= 10 * SEC)
        .cloned()
        .collect();
    let whole = replay_of(&events);
    let set = replay_of(&played);
    let card = |selected: Option<Target>| {
        let ctx = FlowCtx {
            mode_label: "replay",
            replay: Some((10 * SEC, 60 * SEC)),
            whole: Some(&whole),
            selected: selected.as_ref(),
            ..FlowCtx::default()
        };
        step_row(&flow_hits(130, 30, &set, ctx).1)
    };
    assert_eq!(
        card(Some(tile(1, SEC))),
        "▸ buffer · 512.0 MiB · working~ · allocated 9 s ago"
    );
    // The scope ends at 40 s in the whole session: at 10 s it is running.
    assert_eq!(
        card(Some(scope("denoise", 3 * SEC))),
        "▸ denoise · since 00:03 · running for 7 s"
    );
    // And with nothing selected the step card counts to the cursor too,
    // not to the last event before it (4 s here).
    assert_eq!(card(None), "▸ denoise · 7 s");
}

#[test]
fn a_reused_buffer_address_is_not_the_buffer_that_was_selected() {
    // Metal recycles addresses: the id alone would describe the newcomer.
    let mut events = one_buffer();
    events.push(free(150 * SEC, 1));
    events.push(alloc(151 * SEC, 1, 64 * MIB));
    events.sort_by_key(|e| e.ts_mono_ns);
    let set = replay_of(&events);
    assert_eq!(detail(&set, &tile(1, SEC)), "▸ buffer freed");
    assert!(detail(&set, &tile(1, 151 * SEC)).starts_with("▸ buffer · 64.0 MiB"));
}

#[test]
fn scopes_too_many_for_the_columns_give_one_target_per_column() {
    // A module-only session: thousands of millisecond scopes. Tab must not
    // need one press per scope, and what is selected is what is drawn.
    let mut events = vec![mark(0, "start")];
    for i in 0..600u64 {
        events.push(entered(i * SEC / 10, i + 1, None, &format!("m{i}")));
        events.push(returned(i * SEC / 10 + 1_000_000, i + 1));
    }
    events.push(mark(60 * SEC, "end"));
    let set = replay_of(&events);
    let (hits, buf) = flow_hits(130, 30, &set, ctx_replay());
    let scopes: Vec<&(Rect, Target)> = hits
        .targets
        .iter()
        .filter(|(_, t)| matches!(t, Target::Scope { .. }))
        .collect();
    assert!(scopes.len() <= 120, "{}", scopes.len());
    for pair in scopes.windows(2) {
        assert!(pair[0].0.x + pair[0].0.width <= pair[1].0.x, "{pair:?}");
    }
    // Selecting one lights the cell it reports.
    let (rect, target) = scopes[scopes.len() / 2];
    assert!(!buf[(rect.x, rect.y)].modifier.contains(Modifier::REVERSED));
    let (_, buf) = flow_hits(130, 30, &set, selecting(target, ctx_replay()));
    assert!(buf[(rect.x, rect.y)].modifier.contains(Modifier::REVERSED));
}

#[test]
fn the_compact_rows_fit_a_busy_twelve_core_machine_at_every_width() {
    let mut events = vec![
        started(0, S, Some(100)),
        alloc(SEC, 1, 20 * GIB),
        devmem(SEC + 1, 20 * GIB, 24 * GIB),
        footprint_io(SEC + 2, 100, 0, 0),
        footprint_io(3 * SEC, 100, 2400 * MIB, 6 * SEC),
        cores(3 * SEC + 1, &[900; 12], 4),
        committed(3 * SEC + 2, 1),
        scheduled(3 * SEC + 3, 1),
        committed(3 * SEC + 4, 2),
        scheduled(3 * SEC + 5, 2),
        mark(3 * SEC + SEC / 2, "now"),
    ];
    events.insert(1, cores(SEC, &[900; 12], 4));
    let set = FlowSet::rebuild(FollowMode::Live, Some(machine(32 * GIB)), &events);
    let ui = UiState::default();
    for w in [80u16, 84, 90, 99] {
        let out = dump(&flow(w, 24, &set, &ui, ctx_live()).1);
        let mut rows = out.lines().skip_while(|l| !l.starts_with("now"));
        let (memory, now) = (
            rows.next().unwrap().trim_end(),
            rows.next().unwrap().trim_end(),
        );
        // Every figure is whole: nothing is cut mid-word at the edge.
        assert!(memory.ends_with("% of GPU budget"), "{w}: {memory:?}");
        assert!(
            now.contains("ssd ") && now.contains("GiB/s"),
            "{w}: {now:?}"
        );
        assert!(now.contains("300 %"), "{w}: {now:?}");
        assert!(
            now.ends_with(" %") || now.ends_with("busy") || now.ends_with("in flight"),
            "{w}: {now:?}"
        );
        assert!(now.contains("gpu "), "{w}: {now:?}");
    }
    // With room, nothing is shortened.
    let out = dump(&flow(99, 24, &set, &ui, ctx_live()).1);
    assert!(
        out.contains("ssd reading 1.17 GiB/s") || out.contains("ssd reading 1.2"),
        "{out}"
    );
}
