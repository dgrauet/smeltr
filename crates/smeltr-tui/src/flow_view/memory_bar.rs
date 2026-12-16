//! The memory map: one bar for the machine's memory, a tile per large
//! buffer, and the model files opened.

use super::hits::{Hits, Pick, Region, Target};
use super::palette::Palette;
use crate::flow::{DiskNow, MemoryMap, OpenedFile, Role, Scale};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use smeltr_core::fmt::{binary_bytes, truncate};

/// What one cell of the bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cell {
    /// A buffer tile: its index (to mark where one ends and the next
    /// starts) and its colour.
    Tile(usize, Color),
    /// The small buffers of one role, as one block.
    Small(Role),
    /// Buffers the device holds that were allocated before the TUI attached.
    Unseen,
    ProcessRest,
    Other,
    Unknown,
    Free,
}

impl Cell {
    fn is_buffer(self) -> bool {
        matches!(self, Cell::Tile(..) | Cell::Small(_))
    }

    /// What selecting this cell selects.
    fn target(self, mem: &MemoryMap) -> Target {
        match self {
            // The index comes from `mem.tiles` itself.
            Cell::Tile(index, _) => {
                mem.tiles
                    .get(index)
                    .map_or(Target::Region(Region::Free), |t| Target::Tile {
                        id: t.buffer_id,
                        born_ns: t.born_ns,
                    })
            }
            Cell::Small(role) => Target::Small(role),
            Cell::Unseen => Target::Region(Region::BeforeAttach),
            Cell::ProcessRest => Target::Region(Region::ProcessRest),
            Cell::Other => Target::Region(Region::Other),
            Cell::Unknown => Target::Region(Region::Unknown),
            Cell::Free => Target::Region(Region::Free),
        }
    }
}

/// The bar as `width` cells: each cell takes the segment under its centre.
fn cells(mem: &MemoryMap, width: u16, now_ns: u64, palette: &Palette) -> Vec<Cell> {
    // Tiles arrive sorted by role: each role's tiles, then its small
    // buffers, so that a colour's area is that role's bytes.
    let small_long_lived = mem.small_long_lived_bytes.min(mem.small_bytes);
    let mut segments: Vec<(u64, Cell)> = Vec::with_capacity(mem.tiles.len() + 5);
    let tile = |(i, t): (usize, &crate::flow::Tile)| {
        let age = now_ns.saturating_sub(t.born_ns);
        (t.bytes, Cell::Tile(i, palette.tile(t.role, age)))
    };
    let working_from = mem.tiles.partition_point(|t| t.role == Role::LongLived);
    segments.extend(mem.tiles[..working_from].iter().enumerate().map(tile));
    segments.push((small_long_lived, Cell::Small(Role::LongLived)));
    segments.extend(
        mem.tiles[working_from..]
            .iter()
            .enumerate()
            .map(|(i, t)| tile((working_from + i, t))),
    );
    segments.push((
        mem.small_bytes - small_long_lived,
        Cell::Small(Role::Working),
    ));
    segments.push((mem.unseen_bytes, Cell::Unseen));
    // Against the GPU budget only the buffers count: what is left of the
    // bar is headroom. The process and the machine are not on that scale.
    let tail = if mem.scale == Scale::GpuBudget {
        Cell::Free
    } else {
        segments.push((mem.process_rest_bytes.unwrap_or(0), Cell::ProcessRest));
        // Past the process: the rest of the machine when it is known, and
        // otherwise unknown all the way — never free.
        match mem.other_bytes {
            Some(other) => {
                segments.push((other, Cell::Other));
                Cell::Free
            }
            None => Cell::Unknown,
        }
    };

    let scale = u128::from(mem.scale_bytes);
    let mut out = Vec::with_capacity(usize::from(width));
    let mut segment = 0usize;
    let mut segment_end = segments.first().map_or(0, |s| u128::from(s.0));
    for x in 0..u128::from(width) {
        let centre = (2 * x + 1) * scale / (2 * u128::from(width));
        while segment < segments.len() && centre >= segment_end {
            segment += 1;
            if let Some(next) = segments.get(segment) {
                segment_end += u128::from(next.0);
            }
        }
        out.push(segments.get(segment).map_or(tail, |s| s.1));
    }
    out
}

fn title(mem: &MemoryMap) -> String {
    let name = match mem.scale {
        Scale::GpuBudget => "GPU budget",
        Scale::Unknown | Scale::PhysicalRam => "Unified memory",
    };
    format!("{name} — {}", figures(mem))
}

/// What the bar adds up to, against what: the title after its name.
pub(super) fn figures(mem: &MemoryMap) -> String {
    // Everything the device holds, seen allocated or not.
    let held = mem.buffers_bytes.saturating_add(mem.unseen_bytes);
    match mem.scale {
        Scale::Unknown => "waiting for samples".to_string(),
        Scale::GpuBudget => format!(
            "{} / {} (machine RAM not recorded)",
            binary_bytes(held),
            binary_bytes(mem.scale_bytes)
        ),
        Scale::PhysicalRam => {
            let process = held.saturating_add(mem.process_rest_bytes.unwrap_or(0));
            // Without a system sample only the traced process is known:
            // say so rather than pass it off as the machine's usage.
            let in_use = match mem.other_bytes {
                Some(other) => binary_bytes(process.saturating_add(other)),
                None => format!("process {}", binary_bytes(process)),
            };
            let mut title = format!("{in_use} / {}", binary_bytes(mem.scale_bytes));
            if let Some(budget) = mem.budget_bytes.filter(|b| *b > 0) {
                let pct = (u128::from(held) * 100 + u128::from(budget) / 2) / u128::from(budget);
                title.push_str(&format!(" — {pct} % of GPU budget"));
            }
            title
        }
    }
}

fn legend(mem: &MemoryMap, palette: &Palette) -> Line<'static> {
    let chip = |color: Color| Span::styled("■ ", Style::default().fg(color));
    let dim = Style::default().fg(palette.dim());
    // Nothing of a traced process is known (the machine at rest): no
    // buffer figures to give, not even zeros.
    let traced = mem.buffers_bytes > 0 || mem.unseen_bytes > 0 || mem.process_rest_bytes.is_some();
    let mut spans = vec![
        chip(palette.tile(Role::LongLived, u64::MAX)),
        // `~`: estimated from how long buffers have been alive.
        Span::raw(format!(
            "long-lived~ {}  ",
            binary_bytes(mem.long_lived_bytes)
        )),
        chip(palette.tile(Role::Working, u64::MAX)),
        Span::raw(format!(
            "working~ {}  ",
            binary_bytes(mem.buffers_bytes.saturating_sub(mem.long_lived_bytes))
        )),
    ];
    if !traced {
        spans.clear();
    }
    if mem.small_count > 0 {
        // Small buffers are counted in the two figures above.
        spans.push(Span::styled(
            "■",
            Style::default().fg(palette.small(Role::LongLived)),
        ));
        spans.push(chip(palette.small(Role::Working)));
        spans.push(Span::styled(
            format!(
                "of which {} small {}  ",
                mem.small_count,
                binary_bytes(mem.small_bytes)
            ),
            dim,
        ));
    }
    if mem.unseen_bytes > 0 {
        spans.push(chip(palette.unseen()));
        spans.push(Span::raw(format!(
            "before attach {}  ",
            binary_bytes(mem.unseen_bytes)
        )));
    }
    if mem.scale == Scale::GpuBudget {
        return Line::from(spans);
    }
    if let Some(rest) = mem.process_rest_bytes {
        spans.push(chip(palette.process_rest()));
        // `~`: the footprint minus the buffers, which assumes every buffer
        // byte is resident; an untouched buffer is not.
        spans.push(Span::raw(format!("process~ {}  ", binary_bytes(rest))));
    }
    match mem.other_bytes {
        Some(other) => {
            spans.push(chip(palette.other()));
            // With nothing traced there is no "rest": it is the machine.
            let label = if traced { "other" } else { "in use" };
            spans.push(Span::raw(format!("{label} {}", binary_bytes(other))));
        }
        None => {
            spans.push(chip(palette.unknown()));
            spans.push(Span::styled("other ?", dim));
        }
    }
    Line::from(spans)
}

/// The cache bracket: as wide as the cache's share of the buffer cells,
/// ending where they end. It gives a size, not a place — which buffers the
/// cache holds is not known.
fn cache_bracket(mem: &MemoryMap, buffer_cells: usize, width: usize) -> Option<String> {
    let cache = mem.cache_bytes.filter(|c| *c > 0)?;
    if mem.buffers_bytes == 0 || width == 0 {
        return None;
    }
    let label = format!("{} reusable (MLX cache)", binary_bytes(cache));
    let span = (u128::from(cache) * buffer_cells as u128 / u128::from(mem.buffers_bytes)) as usize;
    let text = if span >= label.chars().count() + 6 {
        let dashes = span - label.chars().count() - 4;
        format!(
            "└{} {label} {}┘",
            "─".repeat(dashes / 2),
            "─".repeat(dashes - dashes / 2)
        )
    } else {
        format!("└─ {label} ─┘")
    };
    let len = text.chars().count();
    // Right-aligned under the buffers, pulled back inside the box if the
    // text is wider than the room to its left.
    let start = buffer_cells
        .saturating_sub(len.min(buffer_cells.max(span)))
        .min(width.saturating_sub(len));
    Some(format!("{}{text}", " ".repeat(start)))
}

/// Draws the bar over `area`, one segment per cell column, `pick.selected`
/// reversed, and reports each run of cells of one target. Returns the
/// cells drawn.
pub(super) fn draw_bar(
    buf: &mut ratatui::buffer::Buffer,
    area: Rect,
    mem: &MemoryMap,
    now_ns: u64,
    palette: &Palette,
    pick: Pick<'_>,
) -> Vec<Cell> {
    let Pick { selected, hits } = pick;
    let cells = cells(mem, area.width, now_ns, palette);
    for (i, cell) in cells.iter().enumerate() {
        let x = area.x + i as u16;
        let previous = i.checked_sub(1).map(|p| cells[p]);
        let (bg, symbol) = match *cell {
            // A thin rule where one tile ends and the next begins.
            Cell::Tile(index, color) => match previous {
                Some(Cell::Tile(prev, _)) if prev != index => (color, "▏"),
                _ => (color, " "),
            },
            Cell::Small(role) => (palette.small(role), " "),
            Cell::Unseen => (palette.unseen(), " "),
            Cell::ProcessRest => (palette.process_rest(), " "),
            Cell::Other => (palette.other(), " "),
            Cell::Unknown => (palette.unknown(), if i % 4 == 2 { "?" } else { " " }),
            Cell::Free => (palette.free(), " "),
        };
        let fg = if *cell == Cell::Unknown {
            palette.dim()
        } else {
            palette.ink()
        };
        let target = cell.target(mem);
        let style = if selected == Some(&target) {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        for y in area.y..area.y + area.height {
            buf[(x, y)]
                .set_symbol(symbol)
                .set_bg(bg)
                .set_fg(fg)
                .set_style(style);
        }
        match hits.targets.last_mut() {
            Some((rect, last)) if *last == target && rect.y == area.y => rect.width += 1,
            _ => hits
                .targets
                .push((Rect::new(x, area.y, 1, area.height), target)),
        }
    }
    cells
}

pub fn render_memory(
    frame: &mut Frame,
    area: Rect,
    mem: &MemoryMap,
    now_ns: u64,
    palette: &Palette,
) {
    render_memory_with(
        frame,
        area,
        mem,
        now_ns,
        palette,
        None,
        &mut Hits::default(),
    );
}

/// `render_memory`, drawing `selected` reversed and reporting each run of
/// cells of one target in `hits`.
pub(super) fn render_memory_with(
    frame: &mut Frame,
    area: Rect,
    mem: &MemoryMap,
    now_ns: u64,
    palette: &Palette,
    selected: Option<&Target>,
    hits: &mut Hits,
) {
    let block = Block::default().borders(Borders::ALL).title(title(mem));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 || mem.scale == Scale::Unknown || mem.scale_bytes == 0
    {
        return;
    }

    // Rows, by priority as the box shrinks: bar, legend, marker, bracket.
    let h = inner.height;
    let marker_row = (h >= 3).then_some(inner.y);
    let bar_top = inner.y + u16::from(h >= 3);
    let bar_height = match h {
        0..=4 => 1,
        5 => 2,
        _ => 3,
    };
    let legend_row = (h >= 2).then_some(bar_top + bar_height);
    let bracket_row = (h >= 4).then_some(bar_top + bar_height + 1);

    let bar = Rect::new(inner.x, bar_top, inner.width, bar_height);
    let cells = draw_bar(
        frame.buffer_mut(),
        bar,
        mem,
        now_ns,
        palette,
        Pick { selected, hits },
    );
    let buf = frame.buffer_mut();
    if let (Some(y), Some(budget)) = (marker_row, mem.budget_bytes) {
        let x = u128::from(budget) * u128::from(inner.width) / u128::from(mem.scale_bytes);
        if x < u128::from(inner.width) {
            buf[(inner.x + x as u16, y)]
                .set_symbol("▼")
                .set_fg(palette.budget());
        }
    }

    if let Some(y) = legend_row {
        frame.render_widget(
            Paragraph::new(legend(mem, palette)),
            Rect::new(inner.x, y, inner.width, 1),
        );
    }
    if let Some(y) = bracket_row {
        let buffer_cells = cells.iter().filter(|c| c.is_buffer()).count();
        if let Some(text) = cache_bracket(mem, buffer_cells, usize::from(inner.width)) {
            frame.render_widget(
                Paragraph::new(text).style(Style::default().fg(palette.dim())),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
    }
}

/// The model files the program opened, most recent first. MLX loads lazily,
/// so this is what was opened, not what has arrived in memory.
use super::DISK_FLOOR_BYTES_PER_S;

/// What the traced tree is doing with storage right now.
pub(super) fn ssd_status(disk: &DiskNow) -> String {
    match disk.read_bytes_per_s {
        Some(rate) if rate >= DISK_FLOOR_BYTES_PER_S => {
            format!("reading {}/s", binary_bytes(rate))
        }
        Some(_) => "idle".to_string(),
        None => "files opened".to_string(),
    }
}

pub fn render_files(frame: &mut Frame, area: Rect, files: &[OpenedFile], disk: &DiskNow) {
    // The rate is measured (physical reads of the traced tree); without the
    // counter the box only lists files and claims nothing about the disk.
    let title = format!("SSD — {}", ssd_status(disk));
    let mut block = Block::default().borders(Borders::ALL).title(title);
    if let Some(total) = disk.read_total_bytes {
        block = block.title_bottom(format!("read {} from disk", binary_bytes(total)));
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = usize::from(inner.width);
    let lines: Vec<Line> = if files.is_empty() {
        vec![Line::from(truncate("no model file opened yet", width))]
    } else {
        files
            .iter()
            .take(usize::from(inner.height))
            .map(|file| {
                let size = binary_bytes(file.size_bytes);
                // The size keeps its column when there is room for both.
                let room = width.saturating_sub(size.chars().count() + 1);
                if room < 4 {
                    return Line::from(truncate(&file.name, width));
                }
                let name = truncate(&file.name, room);
                let pad = width - size.chars().count() - name.chars().count();
                Line::from(format!("{name}{}{size}", " ".repeat(pad)))
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(lines), inner);
}
