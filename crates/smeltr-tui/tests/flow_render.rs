//! The flow view as drawn: text, colours and proportions on a test backend.

mod flowkit;

use flowkit::*;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use ratatui::{Frame, Terminal};
use smeltr_tui::flow::{FlowModel, MemoryMap, OpenedFile, Role, Scale, Tile};
use smeltr_tui::flow_view::{render_files, render_memory, ColorDepth, Palette};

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
    assert!(out.contains("process 2.00 GiB"), "{out}");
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
fn small_buffers_get_their_own_segment_and_label() {
    let p = tc();
    let mut mem = mem_32g();
    mem.small_count = 1200;
    mem.small_bytes = 2 * GIB;
    mem.buffers_bytes = 14 * GIB;
    let buf = buffer_of(130, 8, |f| render_memory(f, f.area(), &mem, 60 * SEC, &p));
    let y = row_containing_color(&buf, p.free());
    assert!((count_in_row(&buf, y, p.small()) - 128 * 2 / 32).abs() <= 1);
    assert!(dump(&buf).contains("1200 small"), "{}", dump(&buf));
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
        q.small(),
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
            p.small(),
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
    let out = dump_of(40, 6, |f| render_files(f, f.area(), &files));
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
        let _ = dump_of(w, 5, |f| render_files(f, f.area(), &files));
    }
    let empty = dump_of(40, 6, |f| render_files(f, f.area(), &[]));
    assert!(empty.contains("no model file opened yet"), "{empty}");
}
