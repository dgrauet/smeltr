//! The CPU box: one glyph per core, performance cores first, and the share
//! of CPU the traced tree is using.

use super::palette::Palette;
use crate::flow::{Cores, CpuNow};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

const EIGHTHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// One glyph per core; an idle core keeps the lowest one so the core count
/// stays readable.
fn glyphs(busy_permille: &[u16]) -> String {
    busy_permille
        .iter()
        .map(|p| {
            let level = (usize::from((*p).min(1000)) * 8 + 500) / 1000;
            EIGHTHS[level.clamp(1, 8) - 1]
        })
        .collect()
}

fn core_spans(cores: &Cores, palette: &Palette) -> Vec<Span<'static>> {
    let load = Style::default().fg(palette.cpu());
    let dim = Style::default().fg(palette.dim());
    // Efficiency cores come first in the data; performance cores are shown
    // first because that is where inference runs.
    let split = usize::from(cores.efficiency_cores).min(cores.busy_permille.len());
    let (efficiency, performance) = cores.busy_permille.split_at(split);
    if efficiency.is_empty() || performance.is_empty() {
        return vec![Span::styled(glyphs(&cores.busy_permille), load)];
    }
    vec![
        Span::styled("P ", dim),
        Span::styled(glyphs(performance), load),
        Span::styled("  E ", dim),
        Span::styled(glyphs(efficiency), load),
    ]
}

pub fn render_cpu(frame: &mut Frame, area: Rect, cpu: &CpuNow, absent: &str, palette: &Palette) {
    let block = Block::default().borders(Borders::ALL).title("CPU");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    frame.render_widget(
        Paragraph::new(Line::from(cpu_spans(cpu, absent, palette))),
        inner,
    );
}

/// The cores and the traced tree's share, or `absent` when neither is
/// known.
pub(super) fn cpu_spans(cpu: &CpuNow, absent: &str, palette: &Palette) -> Vec<Span<'static>> {
    let mut spans = cpu
        .cores
        .as_ref()
        .map(|cores| core_spans(cores, palette))
        .unwrap_or_default();
    if let Some(permille) = cpu.process_permille {
        let gap = if spans.is_empty() { "" } else { "   " };
        // Of one core: 150 % is a core and a half.
        spans.push(Span::raw(format!(
            "{gap}process {} %",
            (permille.saturating_add(5)) / 10
        )));
    }
    if spans.is_empty() {
        spans.push(Span::styled(
            absent.to_string(),
            Style::default().fg(palette.dim()),
        ));
    }
    spans
}
