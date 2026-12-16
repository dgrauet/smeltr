//! The machine map on a terminal too small for the boxes: the memory bar on
//! one row and what the SSD, CPU and GPU boxes say on another.

use super::cpu_box::cpu_spans;
use super::hits::Pick;
use super::memory_bar::{draw_bar, figures, ssd_status};
use super::palette::Palette;
use crate::flow::{FlowModel, MemoryMap, Scale};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use smeltr_core::fmt::truncate;

/// Rows the compact map takes above the lanes.
pub(super) const ROWS: u16 = 2;
/// The lanes' label column: the bar starts where their plots do.
const GUTTER: u16 = 10;
const BAR_MIN_CELLS: u16 = 20;

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    memory: &MemoryMap,
    model: &FlowModel,
    palette: &Palette,
    pick: Pick<'_>,
) {
    if area.height < ROWS || area.width <= GUTTER + BAR_MIN_CELLS {
        return;
    }
    let room = area.width - GUTTER;

    // Memory: the bar, then its figures in what the bar leaves.
    // One label for both rows: this is the machine now, the lanes below
    // are the same things over time.
    frame.render_widget(Paragraph::new("now"), Rect::new(area.x, area.y, GUTTER, 1));
    let text = figures(memory);
    let text_cells = (text.chars().count() as u16 + 2).min(room - BAR_MIN_CELLS);
    let bar = Rect::new(area.x + GUTTER, area.y, room - text_cells, 1);
    if memory.scale != Scale::Unknown && memory.scale_bytes > 0 {
        draw_bar(
            frame.buffer_mut(),
            bar,
            memory,
            model.now_ns(),
            palette,
            pick,
        );
    }
    frame.render_widget(
        Paragraph::new(truncate(&text, usize::from(text_cells.saturating_sub(2)))),
        Rect::new(
            bar.x + bar.width + 2,
            area.y,
            text_cells.saturating_sub(2),
            1,
        ),
    );

    // Now: what each box would say, in the boxes' own words.
    let absent = super::absent_reason(model);
    let dim = Style::default().fg(palette.dim());
    let separator = || Span::styled(" · ", dim);
    let mut spans = Vec::new();
    if model.traced() {
        let disk = model.disk();
        let status = if disk.read_bytes_per_s.is_none() && disk.read_total_bytes.is_none() {
            absent.to_string()
        } else {
            ssd_status(&disk)
        };
        spans.push(Span::raw(format!("ssd {status}")));
        spans.push(separator());
    }
    spans.push(Span::raw("cpu "));
    spans.extend(cpu_spans(&model.cpu(), absent, palette));
    if model.traced() {
        spans.push(separator());
        spans.push(Span::raw(format!(
            "gpu {}",
            super::lanes::gpu_status(&model.gpu())
        )));
    }
    let y = area.y + 1;
    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(area.x + GUTTER, y, room, 1),
    );
}
