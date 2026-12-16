//! Drawing the flow view with ratatui. Everything shown comes from
//! `crate::flow`; nothing here computes a figure of its own.

mod compact;
mod cpu_box;
mod hits;
mod lanes;
mod memory_bar;
mod palette;

pub use cpu_box::render_cpu;
pub use hits::{detail_line, Hits, Region, Target};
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

/// What the live view shows, by zoom level −3..=3; the default is the last
/// two minutes.
const LIVE_WINDOWS_S: [u64; 7] = [1800, 600, 300, 120, 60, 30, 15];
/// The closest a replay zooms in.
const REPLAY_MIN_WINDOW_NS: u64 = 5_000_000_000;
/// Zoom levels the keys and the wheel move between.
pub const LIVE_ZOOM: (i8, i8) = (-3, 3);
pub const REPLAY_ZOOM: (i8, i8) = (0, 12);
/// Rows of the memory box: borders, marker, bar, legend, cache bracket.
const MEMORY_BOX_ROWS: u16 = 8;
const GPU_BOX_ROWS: u16 = 3;
/// Below this the traced tree is not loading anything: log lines and
/// bytecode caches read a few kilobytes now and then. Under it the SSD box
/// reads "idle" and the disk lane stays empty.
pub(crate) const DISK_FLOOR_BYTES_PER_S: u64 = 1 << 20;
/// Columns between the SSD box and the memory box, where the disk link is.
const LINK_COLS: u16 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowLayout {
    /// The machine map above the lanes.
    Full,
    /// The map on two rows — the bar, then what the boxes say — above the
    /// lanes.
    Compact,
    LanesOnly,
    TooSmall,
}

pub fn layout_for(width: u16, height: u16) -> FlowLayout {
    if width >= 100 && height >= 28 {
        FlowLayout::Full
    } else if width >= 80 && height >= 18 {
        FlowLayout::Compact
    } else if width >= 60 && height >= 12 {
        FlowLayout::LanesOnly
    } else {
        FlowLayout::TooSmall
    }
}

/// How the user is looking at the view: nothing here comes from the
/// recording.
#[derive(Debug, Clone, Copy, Default)]
pub struct FlowView {
    /// 0 is the default span of the lanes; positive is closer.
    pub zoom: i8,
    /// Steps the animation has run; the links are drawn from it, so a
    /// frame is a function of the recording and of this.
    pub phase: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FlowCtx<'a> {
    pub mode_label: &'static str,
    /// Replay: `Some((position_ns, duration_ns))` relative to the session
    /// start. Live: `None`.
    pub replay: Option<(u64, u64)>,
    /// Replay: a model of the whole session. The lanes are drawn from it,
    /// so the timeline shows what lies ahead of the scrub position; the
    /// boxes and the step card stay at that position.
    pub whole: Option<&'a FlowSet>,
    pub view: FlowView,
    /// What the user selected, drawn reversed and described in the step
    /// card.
    pub selected: Option<&'a Target>,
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
    if let Some(zoom) = zoom_label(set, ctx) {
        header.push_str(&format!(" · {zoom}"));
    }
    header.push_str(" · f: panels");
    header
}

/// The span of the lanes: `(from_ns, to_ns)`, never empty.
///
/// Live (`replay` is `None`): a window ending now, its width set by the
/// zoom level. Replay (`Some((position_ns, duration_ns))`): the whole
/// session at level 0, halved per level down to five seconds, centred on
/// the cursor and kept inside the session.
pub fn window_for(replay: Option<(u64, u64)>, first_ns: u64, now_ns: u64, zoom: i8) -> (u64, u64) {
    match replay {
        None => {
            let level = (i16::from(zoom) + 3).clamp(0, 6) as usize;
            let to = now_ns.max(1);
            (to.saturating_sub(LIVE_WINDOWS_S[level] * 1_000_000_000), to)
        }
        Some((position_ns, duration_ns)) => {
            let duration = duration_ns.max(1);
            let halvings = u32::from(zoom.clamp(REPLAY_ZOOM.0, REPLAY_ZOOM.1).unsigned_abs());
            let width = (duration >> halvings)
                .max(REPLAY_MIN_WINDOW_NS)
                .min(duration);
            let from = position_ns
                .min(duration)
                .saturating_sub(width / 2)
                .min(duration - width);
            (
                first_ns.saturating_add(from),
                first_ns.saturating_add(from + width),
            )
        }
    }
}

/// What the header says about the zoom, when it is not the default.
fn zoom_label(set: &FlowSet, ctx: FlowCtx<'_>) -> Option<String> {
    let model = set.followed()?;
    let first = model.span_ns().map_or(0, |(first, _)| first);
    let (from, to) = window_for(ctx.replay, first, model.now_ns(), ctx.view.zoom);
    match ctx.replay {
        None if ctx.view.zoom == 0 => None,
        None => {
            let secs = (i16::from(ctx.view.zoom) + 3).clamp(0, 6) as usize;
            let secs = LIVE_WINDOWS_S[secs];
            Some(if secs < 60 {
                format!("window {secs} s")
            } else {
                format!("window {} min", secs / 60)
            })
        }
        Some((_, duration_ns)) => {
            let width = to.saturating_sub(from).max(1);
            let factor = (duration_ns.max(1) + width / 2) / width;
            (factor > 1).then(|| format!("zoom ×{factor}"))
        }
    }
}

fn time_range(model: &FlowModel, ctx: FlowCtx<'_>) -> TimeRange {
    match ctx.replay {
        Some((position_ns, duration_ns)) => {
            let first = model.span_ns().map_or(0, |(first, _)| first);
            let (from_ns, to_ns) = window_for(ctx.replay, first, model.now_ns(), ctx.view.zoom);
            let zoomed = to_ns - from_ns < duration_ns;
            TimeRange {
                from_ns,
                to_ns,
                cursor_ns: first.saturating_add(position_ns),
                start_label: mmss(from_ns - first),
                cursor_label: mmss(position_ns),
                end_label: zoomed.then(|| mmss(to_ns - first)),
            }
        }
        None => {
            // Timestamps count from the start of the recording: a young
            // one spans less than the window, and the label says how much.
            let now = model.now_ns();
            let (from_ns, to_ns) = window_for(None, 0, now, ctx.view.zoom);
            TimeRange {
                from_ns,
                to_ns,
                cursor_ns: now,
                start_label: format!("-{}", mmss(now - from_ns)),
                cursor_label: "now".to_string(),
                end_label: None,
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
    // One pass: this runs on every frame, over a few thousand samples.
    let kernels = ui.top_hot_kernels(usize::MAX);
    let total: u128 = kernels
        .iter()
        .map(|(_, gpu_ns, _)| u128::from(*gpu_ns))
        .sum();
    let (name, gpu_ns, _) = kernels.into_iter().next()?;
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

/// Draws the flow view and returns what it drew where. `None`: the area is
/// too small for it, and the caller draws the classic panels.
pub fn render_flow(
    frame: &mut Frame,
    area: Rect,
    set: &FlowSet,
    ui: &UiState,
    ctx: FlowCtx<'_>,
    palette: &Palette,
) -> Option<Hits> {
    let layout = layout_for(area.width, area.height);
    if layout == FlowLayout::TooSmall {
        return None;
    }
    let mut hits = Hits::default();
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
        return Some(hits);
    };

    let mut memory = model.memory();
    let mut y = body.y;
    let top_kernel = top_kernel(ui);
    // The instant shown: in replay the cursor, which the last event played
    // may be seconds short of.
    let now_ns = match ctx.replay {
        Some((position_ns, _)) => model
            .span_ns()
            .map_or(0, |(first, _)| first)
            .saturating_add(position_ns)
            .min(
                ctx.whole
                    .and_then(FlowSet::followed)
                    .unwrap_or(model)
                    .now_ns(),
            )
            .max(model.now_ns()),
        None => model.now_ns(),
    };
    // The ambient session and post-mortems hold machine samples only: show
    // the machine, not a traced process of 0 B.
    let machine_only = !model.traced();
    if let (true, Some((in_use, machine))) = (machine_only, set.system_in_use().zip(set.machine()))
    {
        memory = MemoryMap::machine_at_rest(machine.ram_bytes, in_use);
    }
    if layout == FlowLayout::Compact {
        compact::render(
            frame,
            row(y, compact::ROWS),
            &memory,
            model,
            palette,
            hits::Pick {
                selected: ctx.selected,
                hits: &mut hits,
            },
        );
        y += compact::ROWS;
    } else if layout == FlowLayout::Full && machine_only {
        memory_bar::render_memory_with(
            frame,
            row(y, MEMORY_BOX_ROWS),
            &memory,
            model.now_ns(),
            palette,
            ctx.selected,
            &mut hits,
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
        memory_bar::render_memory_with(
            frame,
            Rect::new(
                area.x + files_width + LINK_COLS,
                y,
                area.width - files_width - LINK_COLS,
                MEMORY_BOX_ROWS,
            ),
            &memory,
            model.now_ns(),
            palette,
            ctx.selected,
            &mut hits,
        );
        // A link moves only while something measured flows on it, and
        // nothing flows from a recording that has ended.
        let live = !set.followed_ended();
        let reading = model
            .disk()
            .read_bytes_per_s
            .is_some_and(|rate| rate >= DISK_FLOOR_BYTES_PER_S);
        if live && reading {
            lanes::render_disk_link(
                frame,
                Rect::new(area.x + files_width, y + 3, LINK_COLS, 1),
                ctx.view.phase,
                palette,
            );
        }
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
            top_kernel.clone(),
            palette,
        );
        if live && model.gpu().in_flight > 0 {
            lanes::render_gpu_link(
                frame,
                Rect::new(area.x + cpu_width, y, area.width - cpu_width, 1),
                ctx.view.phase,
                palette,
            );
        }
        y += GPU_BOX_ROWS;
    }
    let step_row = area.y + area.height - 1;
    let whole = ctx.whole.and_then(FlowSet::followed);
    lanes::render_lanes(
        frame,
        row(y, step_row - y),
        model,
        whole,
        &time_range(model, ctx),
        palette,
        hits::Pick {
            selected: ctx.selected,
            hits: &mut hits,
        },
    );
    let step = if let Some(target) = ctx.selected {
        detail_line(&memory, whole.unwrap_or(model), now_ns, target, width)
    } else if machine_only {
        truncate(
            "▸ no traced process — this session holds machine samples only",
            width,
        )
    } else {
        lanes::step_line(
            &model.step(),
            now_ns,
            top_kernel.as_ref(),
            memory.cache_bytes,
            width,
        )
    };
    frame.render_widget(Paragraph::new(step), row(step_row, 1));
    Some(hits)
}
