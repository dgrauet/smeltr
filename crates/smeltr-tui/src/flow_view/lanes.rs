//! The timeline under the map: memory, GPU occupancy and scopes over one
//! time range, plus the GPU box and the step card.

use super::hits::{Pick, Target};
use super::palette::Palette;
use crate::flow::{FlowModel, GpuNow, StepCard};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use smeltr_core::fmt::{binary_bytes, truncate};

/// Width of the gutter holding the lane names.
const GUTTER: u16 = 10;
/// Lower eighths, shortest first.
const EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// What the lanes span and where the cursor is.
#[derive(Debug, Clone)]
pub(super) struct TimeRange {
    pub from_ns: u64,
    pub to_ns: u64,
    pub cursor_ns: u64,
    /// Shown at the left edge of the ruler.
    pub start_label: String,
    /// Shown next to the cursor.
    pub cursor_label: String,
    /// Shown at the right edge when the range ends before the session
    /// does, if the cursor leaves it room.
    pub end_label: Option<String>,
}

impl TimeRange {
    /// The column of `ts` among `width` columns, clamped to the range.
    fn column(&self, ts: u64, width: u16) -> u16 {
        let span = u128::from(self.to_ns.saturating_sub(self.from_ns)).max(1);
        let offset = u128::from(ts.clamp(self.from_ns, self.to_ns) - self.from_ns);
        let last = u128::from(width.saturating_sub(1));
        (offset * last / span).min(last) as u16
    }
}

/// English ordinal: 1st, 2nd, 3rd, 4th, 11th, 21st.
pub fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

fn put(buf: &mut Buffer, x: u16, y: u16, text: &str, style: Style) {
    let area = buf.area;
    for (i, ch) in text.chars().enumerate() {
        let Some(cx) = u16::try_from(i).ok().and_then(|i| x.checked_add(i)) else {
            return;
        };
        if cx >= area.x + area.width || y >= area.y + area.height {
            return;
        }
        let mut utf8 = [0u8; 4];
        buf[(cx, y)]
            .set_symbol(ch.encode_utf8(&mut utf8))
            .set_style(style);
    }
}

/// An area chart, one value per column, `scale` at the top of `area`.
fn draw_area(buf: &mut Buffer, area: Rect, values: &[u64], scale: u64, color: Color) {
    if scale == 0 || area.height == 0 {
        return;
    }
    let levels = u128::from(area.height) * 8;
    for (i, value) in values.iter().take(usize::from(area.width)).enumerate() {
        if *value == 0 {
            continue;
        }
        // Rounded, and never invisible when there is something.
        let filled = ((u128::from(*value) * levels + u128::from(scale) / 2) / u128::from(scale))
            .clamp(1, levels) as u16;
        let (full, part) = (filled / 8, filled % 8);
        let x = area.x + i as u16;
        let bottom = area.y + area.height - 1;
        for row in 0..full {
            buf[(x, bottom - row)].set_symbol("█").set_fg(color);
        }
        if part > 0 && full < area.height {
            buf[(x, bottom - full)]
                .set_symbol(EIGHTHS[usize::from(part) - 1])
                .set_fg(color);
        }
    }
}

/// A level holds until the next sample: columns that fall between two
/// samples repeat the last one instead of dropping to zero.
fn hold_between_samples(values: &mut [u64], upto: usize) {
    let mut last = 0;
    for value in values.iter_mut().take(upto) {
        if *value == 0 {
            *value = last;
        } else {
            last = *value;
        }
    }
}

/// How the rows of the lane area are shared out.
struct Rows {
    ruler: u16,
    disk: Rect,
    memory: Rect,
    gpu: Rect,
    cpu: Rect,
    scopes: u16,
}

fn rows(area: Rect) -> Option<Rows> {
    // Ruler, scopes, and at least one row for each of the four charts.
    if area.height < 6 || area.width <= GUTTER {
        return None;
    }
    let charts = area.height - 2;
    // Disk and CPU are thin lanes: when something happened matters there,
    // more than how much. Memory and GPU share the rest two to one.
    let thin = if charts >= 10 { 2 } else { 1 };
    let rest = charts - 2 * thin;
    let gpu_rows = (rest / 3).max(1);
    let memory_rows = rest - gpu_rows;
    let plot = |y: u16, height: u16| Rect::new(area.x + GUTTER, y, area.width - GUTTER, height);
    let disk = plot(area.y + 1, thin);
    let memory = plot(disk.y + thin, memory_rows);
    let gpu = plot(memory.y + memory_rows, gpu_rows);
    let cpu = plot(gpu.y + gpu_rows, thin);
    Some(Rows {
        ruler: area.y,
        disk,
        memory,
        gpu,
        cpu,
        scopes: cpu.y + thin,
    })
}

/// A lane the session has no data for: said in words, so that an empty
/// chart is not read as a quiet disk or an idle machine.
fn not_recorded(buf: &mut Buffer, plot: Rect, why: &str, palette: &Palette) {
    let dim = Style::default().fg(palette.dim());
    let y = plot.y;
    let label = format!(" {why} ");
    put(buf, plot.x, y, &"·".repeat(usize::from(plot.width)), dim);
    if usize::from(plot.width) > label.len() {
        put(buf, plot.x + 1, y, &label, dim);
    }
}

pub(super) fn render_lanes(
    frame: &mut Frame,
    area: Rect,
    model: &FlowModel,
    whole: Option<&FlowModel>,
    range: &TimeRange,
    palette: &Palette,
    pick: Pick<'_>,
) {
    let Pick { selected, hits } = pick;
    let Some(rows) = rows(area) else {
        return;
    };
    hits.lanes = Some(Rect::new(
        rows.memory.x,
        area.y,
        rows.memory.width,
        area.height,
    ));
    let width = rows.memory.width;
    // In replay the lanes come from the whole session, so the timeline
    // shows what lies ahead of the cursor.
    let source = whole.unwrap_or(model);
    let absent = super::absent_reason(source);
    let lanes = source.lanes(range.from_ns, range.to_ns, usize::from(width));
    let budget = model.memory().budget_bytes.filter(|b| *b > 0);
    let cursor = range.column(range.cursor_ns, width);
    let dim = Style::default().fg(palette.dim());
    let buf = frame.buffer_mut();

    // Ruler: marks, where the range starts, and the cursor.
    put(buf, rows.memory.x, rows.ruler, &range.start_label, dim);
    for (ts, _) in &lanes.marks {
        let x = rows.memory.x + range.column(*ts, width);
        put(buf, x, rows.ruler, "▏", Style::default().fg(palette.mark()));
    }
    let label_len = range.cursor_label.chars().count() as u16;
    if let Some(end) = &range.end_label {
        let len = end.chars().count() as u16;
        // Clear of the cursor and of its label, whichever side that is on.
        if width > len && width - len > cursor + label_len + 3 {
            put(buf, rows.memory.x + width - len, rows.ruler, end, dim);
        }
    }
    if label_len > 0 && cursor > label_len {
        let x = rows.memory.x + cursor - label_len - 1;
        put(buf, x, rows.ruler, &range.cursor_label, dim);
    } else if label_len > 0 && cursor + 2 + label_len <= width {
        let x = rows.memory.x + cursor + 2;
        put(buf, x, rows.ruler, &range.cursor_label, dim);
    }
    let cursor_style = Style::default().fg(palette.cursor());
    put(buf, rows.memory.x + cursor, rows.ruler, "▾", cursor_style);

    // Memory, scaled to the GPU budget when it is known.
    let mut memory = lanes.memory_bytes;
    // Nothing is known past the cursor unless the whole session is.
    let known = if whole.is_some() { width } else { cursor + 1 };
    hold_between_samples(&mut memory, usize::from(known));
    let peak = memory.iter().copied().max().unwrap_or(0);
    let scale = budget.map_or(peak, |b| b.max(peak));
    put(buf, area.x, rows.memory.y, "memory", Style::default());
    if rows.memory.height >= 2 && scale > 0 {
        put(buf, area.x, rows.memory.y + 1, &binary_bytes(scale), dim);
    }
    if let (Some(budget), true) = (budget, scale > 0) {
        // The budget as a line across the lane, under the chart.
        let levels = u128::from(rows.memory.height) * 8;
        let level = (u128::from(budget) * levels / u128::from(scale)).min(levels);
        let row = (level.saturating_sub(1) / 8) as u16;
        let y = rows.memory.y + rows.memory.height - 1 - row.min(rows.memory.height - 1);
        let style = Style::default().fg(palette.budget());
        for x in rows.memory.x..rows.memory.x + width {
            put(buf, x, y, "┄", style);
        }
    }
    draw_area(buf, rows.memory, &memory, scale, palette.memory_lane());

    // Disk reads, scaled to the busiest column of the range.
    put(buf, area.x, rows.disk.y, "disk", Style::default());
    match &lanes.disk_read_bytes {
        Some(read) => {
            // A column under the floor rate is background noise, and the
            // chart never draws "something" as nothing: leave it out.
            let column_ns =
                u128::from(range.to_ns.saturating_sub(range.from_ns)) / u128::from(width.max(1));
            let floor = u128::from(super::DISK_FLOOR_BYTES_PER_S) * column_ns / 1_000_000_000;
            let read: Vec<u64> = read
                .iter()
                .map(|bytes| {
                    if u128::from(*bytes) < floor {
                        0
                    } else {
                        *bytes
                    }
                })
                .collect();
            let peak = read.iter().copied().max().unwrap_or(0);
            draw_area(buf, rows.disk, &read, peak, palette.disk());
        }
        None => not_recorded(buf, rows.disk, absent, palette),
    }

    // GPU occupancy, 0 to 100 %.
    put(buf, area.x, rows.gpu.y, "gpu", Style::default());
    if rows.gpu.height >= 2 {
        put(buf, area.x, rows.gpu.y + 1, "0–100 %", dim);
    }
    let busy: Vec<u64> = lanes
        .gpu_busy_permille
        .iter()
        .map(|p| u64::from(*p))
        .collect();
    draw_area(buf, rows.gpu, &busy, 1000, palette.gpu());

    // Mean load of the machine's cores, 0 to 100 %.
    put(buf, area.x, rows.cpu.y, "cpu", Style::default());
    match &lanes.cpu_busy_permille {
        Some(load) => {
            let load: Vec<u64> = load.iter().map(|p| u64::from(*p)).collect();
            draw_area(buf, rows.cpu, &load, 1000, palette.cpu());
        }
        None => not_recorded(buf, rows.cpu, absent, palette),
    }

    // Scopes: `name ───┤`, an open one running up to now. A scope too
    // short to hold its name is named in the gap that follows it.
    put(buf, area.x, rows.scopes, "scopes", Style::default());
    let spans: Vec<(u16, u16)> = lanes
        .scopes
        .iter()
        .map(|scope| {
            let first = range.column(scope.start_ns, width);
            let end = scope.end_ns.unwrap_or_else(|| source.now_ns());
            (first, range.column(end, width).max(first))
        })
        .collect();
    for (i, scope) in lanes.scopes.iter().enumerate() {
        let (first, last) = spans[i];
        let x = rows.memory.x + first;
        let cells = usize::from(last - first) + 1;
        let target = Target::Scope {
            name: scope.name.clone(),
            start_ns: scope.start_ns,
        };
        let mut style = Style::default().fg(palette.scope(i));
        if selected == Some(&target) {
            style = style.add_modifier(Modifier::REVERSED);
        }
        // One target per cell: a later scope takes over from where it
        // starts, since it is the one drawn there.
        if let Some((prev, Target::Scope { .. })) = hits.targets.last_mut() {
            if prev.y == rows.scopes && prev.x + prev.width > x {
                prev.width = x.saturating_sub(prev.x);
                if prev.width == 0 {
                    hits.targets.pop();
                }
            }
        }
        hits.targets
            .push((Rect::new(x, rows.scopes, cells as u16, 1), target));
        if scope.end_ns.is_none() {
            let name = truncate(&scope.name, cells);
            let rule = "─".repeat(cells - name.chars().count());
            put(buf, x, rows.scopes, &format!("{name}{rule}"), style);
            continue;
        }
        let inside = cells - 1;
        let name_len = scope.name.chars().count();
        let next = spans.get(i + 1).map_or(width, |(first, _)| *first);
        let gap = usize::from(next.saturating_sub(last + 1));
        if name_len > inside && gap > inside {
            put(
                buf,
                x,
                rows.scopes,
                &format!("{}┤", "─".repeat(inside)),
                style,
            );
            let name = truncate(&scope.name, gap);
            put(buf, x + cells as u16, rows.scopes, &name, style);
        } else {
            let name = truncate(&scope.name, inside);
            let rule = "─".repeat(inside - name.chars().count());
            put(buf, x, rows.scopes, &format!("{name}{rule}┤"), style);
        }
    }
}

/// The GPU's share of the last 5 s spent working and what is in flight.
pub(super) fn gpu_status(gpu: &GpuNow) -> String {
    format!(
        "{} % busy · {} in flight",
        (u32::from(gpu.busy_permille_5s) + 5) / 10,
        gpu.in_flight
    )
}

/// Bytes on their way from storage to memory: one arrow crossing the gap
/// between the two boxes.
pub(super) fn render_disk_link(frame: &mut Frame, area: Rect, phase: u32, palette: &Palette) {
    let buf = frame.buffer_mut();
    let at = (phase % u32::from(area.width.max(1))) as u16;
    for i in 0..area.width {
        let (symbol, color) = if i == at {
            ("▸", palette.disk())
        } else {
            ("·", palette.dim())
        };
        put(buf, area.x + i, area.y, symbol, Style::default().fg(color));
    }
}

/// Work on its way to the GPU: three marks after the box's title, on its
/// top border under the memory box, lit in turn.
pub(super) fn render_gpu_link(frame: &mut Frame, border: Rect, phase: u32, palette: &Palette) {
    const AFTER_TITLE: u16 = 5; // corner, "GPU", one border cell
    const MARKS: u16 = 3;
    if border.width < AFTER_TITLE + MARKS + 1 {
        return;
    }
    let buf = frame.buffer_mut();
    for i in 0..MARKS {
        let color = if u32::from(i) == phase % u32::from(MARKS) {
            palette.gpu()
        } else {
            palette.dim()
        };
        let x = border.x + AFTER_TITLE + i;
        put(buf, x, border.y, "↓", Style::default().fg(color));
    }
}

/// The GPU right now: a bar for the share of the last 5 s spent working,
/// what is in flight, and the kernel taking the most GPU time.
pub(super) fn render_gpu(
    frame: &mut Frame,
    area: Rect,
    gpu: &GpuNow,
    top_kernel: Option<(String, u64)>,
    palette: &Palette,
) {
    let block = Block::default().borders(Borders::ALL).title("GPU");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let bar = (inner.width / 3).min(40);
    let filled = (u32::from(gpu.busy_permille_5s) * u32::from(bar) + 500) / 1000;
    let mut spans = vec![
        Span::styled(
            " ".repeat(filled as usize),
            Style::default().bg(palette.gpu()),
        ),
        Span::styled(
            " ".repeat(usize::from(bar) - filled as usize),
            Style::default().bg(palette.free()),
        ),
        Span::raw(format!(" {}", gpu_status(gpu))),
    ];
    if let Some((name, percent)) = top_kernel {
        spans.push(Span::styled(
            format!(" · {name} {percent} %"),
            Style::default().fg(palette.dim()),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), inner);
}

/// A duration as the step card says it: seconds under a minute, then a
/// clock.
pub(super) fn elapsed(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    if secs < 60 {
        format!("{secs} s")
    } else {
        crate::render::mmss(ns)
    }
}

/// One line: the scope the program is in and for how long, its current
/// child and which pass of it this is, where the GPU time goes, and how
/// much memory MLX could reuse. Parts that do not fit are dropped whole,
/// last first; only the head is ever cut.
pub(super) fn step_line(
    step: &StepCard,
    now_ns: u64,
    top_kernel: Option<&(String, u64)>,
    cache_bytes: Option<u64>,
    width: usize,
) -> String {
    let mut parts = Vec::new();
    match &step.scope {
        None => parts.push(match &step.last_closed {
            Some(last) => format!("▸ no scope open · last: {last}"),
            None => "▸ no scope open".to_string(),
        }),
        Some(scope) => {
            parts.push(format!("▸ {scope}"));
            if let Some(since) = step.scope_since_ns {
                parts.push(elapsed(now_ns.saturating_sub(since)));
            }
            if let Some(child) = &step.child {
                parts.push(child.clone());
                if let Some(n) = step.child_occurrence {
                    parts.push(format!("{} pass", ordinal(n)));
                }
            }
        }
    }
    if let Some((name, percent)) = top_kernel {
        parts.push(format!("{percent} % of GPU time in {name}"));
    }
    if let Some(cache) = cache_bytes.filter(|c| *c > 0) {
        parts.push(format!("{} reusable in the MLX cache", binary_bytes(cache)));
    }
    while parts.len() > 1 && parts.join(" · ").chars().count() > width {
        parts.pop();
    }
    truncate(&parts.join(" · "), width)
}
