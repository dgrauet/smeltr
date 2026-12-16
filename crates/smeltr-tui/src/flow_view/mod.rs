//! Drawing the flow view with ratatui. Everything shown comes from
//! `crate::flow`; nothing here computes a figure of its own.

mod cpu_box;
mod lanes;
mod memory_bar;
mod palette;

pub use cpu_box::render_cpu;
pub use lanes::ordinal;
pub use memory_bar::{render_files, render_memory};
pub use palette::{ColorDepth, Palette};

use crate::flow::{CpuNow, FlowModel, FlowSet, MemoryMap};
use crate::render::mmss;
use crate::state::UiState;
use lanes::TimeRange;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use smeltr_core::fmt::{binary_bytes, truncate};

/// What the live view shows: the last two minutes.
const LIVE_WINDOW_NS: u64 = 120_000_000_000;
/// Rows of the memory box: borders, marker, bar, legend, cache bracket.
const MEMORY_BOX_ROWS: u16 = 8;
const GPU_BOX_ROWS: u16 = 3;
/// Below this the traced tree is not loading anything: log lines and
/// bytecode caches read a few kilobytes now and then. Under it the SSD box
/// reads "idle" and the disk lane stays empty.
pub(crate) const DISK_FLOOR_BYTES_PER_S: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowLayout {
    /// The machine map above the lanes.
    Full,
    LanesOnly,
    TooSmall,
}

pub fn layout_for(width: u16, height: u16) -> FlowLayout {
    if width >= 100 && height >= 28 {
        FlowLayout::Full
    } else if width >= 60 && height >= 12 {
        FlowLayout::LanesOnly
    } else {
        FlowLayout::TooSmall
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FlowCtx<'a> {
    pub mode_label: &'static str,
    /// Replay: `Some((position_ns, duration_ns))` relative to the session
    /// start. Live: `None`.
    pub replay: Option<(u64, u64)>,
    /// Replay: a model of the whole session. The lanes are drawn from it,
    /// so the timeline shows what lies ahead of the scrub position; the
    /// boxes and the step card stay at that position.
    pub whole: Option<&'a FlowSet>,
}

fn header(set: &FlowSet, ctx: FlowCtx<'_>) -> String {
    let mut header = format!("flow · {}", ctx.mode_label);
    if let Some(id) = set.followed_id() {
        let short: String = id.simple().to_string().chars().take(8).collect();
        header.push_str(&format!(" · {short}"));
    }
    if set.followed_ended() {
        header.push_str(" · ended");
    }
    if let (Some(index), true) = (set.followed_index(), set.recordings() > 1) {
        header.push_str(&format!(" · {}/{} (n: next)", index + 1, set.recordings()));
    }
    header.push_str(" · f: panels");
    header
}

fn time_range(model: &FlowModel, ctx: FlowCtx<'_>) -> TimeRange {
    match ctx.replay {
        Some((position_ns, duration_ns)) => {
            let from_ns = model.span_ns().map_or(0, |(first, _)| first);
            TimeRange {
                from_ns,
                to_ns: from_ns.saturating_add(duration_ns.max(1)),
                cursor_ns: from_ns.saturating_add(position_ns),
                start_label: mmss(0),
                cursor_label: mmss(position_ns),
            }
        }
        None => {
            // Timestamps count from the start of the recording: a young
            // one spans less than the window, and the label says how much.
            let now = model.now_ns();
            let from_ns = now.saturating_sub(LIVE_WINDOW_NS);
            TimeRange {
                from_ns,
                to_ns: now.max(1),
                cursor_ns: now,
                start_label: format!("-{}", mmss(now - from_ns)),
                cursor_label: "now".to_string(),
            }
        }
    }
}

/// Why a recording shows no disk or CPU figure, in the words drawn in
/// their place.
pub(crate) fn absent_reason(model: &FlowModel) -> &'static str {
    if !model.traced() {
        "no traced process"
    } else if model.host_pending() {
        "waiting for the first sample"
    } else {
        "not recorded"
    }
}

/// The kernel with the most GPU time and its share of all of it, in percent.
fn top_kernel(ui: &UiState) -> Option<(String, u64)> {
    let total: u128 = ui
        .top_hot_kernels(usize::MAX)
        .iter()
        .map(|(_, gpu_ns, _)| u128::from(*gpu_ns))
        .sum();
    let (name, gpu_ns, _) = ui.top_hot_kernels(1).into_iter().next()?;
    if total == 0 {
        return None;
    }
    let percent = (u128::from(gpu_ns) * 100 + total / 2) / total;
    Some((name, percent as u64))
}

/// No recording to follow: the machine at rest, and how to start one.
fn render_waiting(frame: &mut Frame, area: Rect, set: &FlowSet, full: bool, palette: &Palette) {
    let width = usize::from(area.width);
    let waiting = "Waiting for a recording — start one with: smeltr record -- <command>";
    let at_rest = set.system_in_use().zip(set.machine());
    if let (Some((in_use, machine)), true) = (at_rest, full) {
        let memory = MemoryMap::machine_at_rest(machine.ram_bytes, in_use);
        render_memory(
            frame,
            Rect::new(area.x, area.y, area.width, MEMORY_BOX_ROWS),
            &memory,
            0,
            palette,
        );
        let cpu = CpuNow {
            cores: set.host_cores().cloned(),
            process_permille: None,
        };
        let y = area.y + MEMORY_BOX_ROWS;
        render_cpu(
            frame,
            Rect::new(area.x, y, area.width, GPU_BOX_ROWS),
            &cpu,
            "waiting for the first sample",
            palette,
        );
        let below = y + GPU_BOX_ROWS;
        let rest = (area.y + area.height).saturating_sub(below);
        let rect = Rect::new(area.x, below + rest / 2, area.width, rest - rest / 2);
        frame.render_widget(
            Paragraph::new(truncate(waiting, width)).alignment(Alignment::Center),
            rect,
        );
        return;
    }
    let mut lines = vec![Line::from(truncate(waiting, width))];
    if let Some((in_use, machine)) = at_rest {
        lines.push(Line::from(truncate(
            &format!(
                "Machine: {} / {} in use",
                binary_bytes(in_use),
                binary_bytes(machine.ram_bytes)
            ),
            width,
        )));
    }
    let top = area.height.saturating_sub(lines.len() as u16) / 2;
    let rect = Rect::new(
        area.x,
        area.y + top,
        area.width,
        area.height.saturating_sub(top),
    );
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), rect);
}

/// too small for it: the caller then draws the classic panels.
pub fn render_flow(
    frame: &mut Frame,
    area: Rect,
    set: &FlowSet,
    ui: &UiState,
    ctx: FlowCtx<'_>,
    palette: &Palette,
) -> bool {
    let layout = layout_for(area.width, area.height);
    if layout == FlowLayout::TooSmall {
        return false;
    }
    let width = usize::from(area.width);
    let row = |y: u16, height: u16| Rect::new(area.x, y, area.width, height);
    frame.render_widget(
        Paragraph::new(truncate(&header(set, ctx), width))
            .style(Style::default().fg(palette.dim())),
        row(area.y, 1),
    );
    let body = row(area.y + 1, area.height - 1);
    let Some(model) = set.followed() else {
        render_waiting(frame, body, set, layout == FlowLayout::Full, palette);
        return true;
    };

    let mut memory = model.memory();
    let mut y = body.y;
    // The ambient session and post-mortems hold machine samples only: show
    // the machine, not a traced process of 0 B.
    let machine_only = !model.traced();
    if let (true, Some((in_use, machine))) = (machine_only, set.system_in_use().zip(set.machine()))
    {
        memory = MemoryMap::machine_at_rest(machine.ram_bytes, in_use);
    }
    if layout == FlowLayout::Full && machine_only {
        render_memory(
            frame,
            row(y, MEMORY_BOX_ROWS),
            &memory,
            model.now_ns(),
            palette,
        );
        y += MEMORY_BOX_ROWS;
        render_cpu(
            frame,
            row(y, GPU_BOX_ROWS),
            &model.cpu(),
            absent_reason(model),
            palette,
        );
        y += GPU_BOX_ROWS;
    } else if layout == FlowLayout::Full {
        let files_width = (area.width / 4).max(24);
        render_files(
            frame,
            Rect::new(area.x, y, files_width, MEMORY_BOX_ROWS),
            model.files(),
            &model.disk(),
        );
        render_memory(
            frame,
            Rect::new(
                area.x + files_width,
                y,
                area.width - files_width,
                MEMORY_BOX_ROWS,
            ),
            &memory,
            model.now_ns(),
            palette,
        );
        y += MEMORY_BOX_ROWS;
        let cpu_width = area.width / 2;
        render_cpu(
            frame,
            Rect::new(area.x, y, cpu_width, GPU_BOX_ROWS),
            &model.cpu(),
            absent_reason(model),
            palette,
        );
        lanes::render_gpu(
            frame,
            Rect::new(area.x + cpu_width, y, area.width - cpu_width, GPU_BOX_ROWS),
            &model.gpu(),
            top_kernel(ui),
            palette,
        );
        y += GPU_BOX_ROWS;
    }
    let step_row = area.y + area.height - 1;
    lanes::render_lanes(
        frame,
        row(y, step_row - y),
        model,
        ctx.whole.and_then(FlowSet::followed),
        &time_range(model, ctx),
        palette,
    );
    let step = if machine_only {
        truncate(
            "▸ no traced process — this session holds machine samples only",
            width,
        )
    } else {
        lanes::step_line(
            &model.step(),
            model.now_ns(),
            top_kernel(ui).as_ref(),
            memory.cache_bytes,
            width,
        )
    };
    frame.render_widget(Paragraph::new(step), row(step_row, 1));
    true
}
