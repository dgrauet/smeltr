//! Colours of the flow view, in 24-bit when the terminal has it and in the
//! 256-colour cube otherwise.

use crate::flow::Role;
use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorDepth {
    TrueColor,
    Indexed256,
}

/// A tile allocated less than this long ago is drawn at full brightness.
const FRESH_NS: u64 = 2_000_000_000;
/// From this age on a tile has its resting colour.
const SETTLED_NS: u64 = 10_000_000_000;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    depth: ColorDepth,
}

impl Palette {
    pub fn new(depth: ColorDepth) -> Self {
        Self { depth }
    }

    /// 24-bit when `COLORTERM` announces it (`truecolor` or `24bit`), the
    /// 256-colour cube otherwise: Terminal.app sets neither.
    pub fn detect() -> Self {
        let truecolor = std::env::var("COLORTERM")
            .map(|v| matches!(v.as_str(), "truecolor" | "24bit"))
            .unwrap_or(false);
        Self::new(if truecolor {
            ColorDepth::TrueColor
        } else {
            ColorDepth::Indexed256
        })
    }

    pub fn depth(&self) -> ColorDepth {
        self.depth
    }

    /// A buffer tile: hue by role, brightness by how recently it was
    /// allocated, so churn shows as a shimmer and settled memory stays calm.
    pub fn tile(&self, role: Role, age_ns: u64) -> Color {
        let (fresh, settled, fresh_index, settled_index) = match role {
            Role::LongLived => ((255, 200, 110), (196, 140, 60), 215, 172),
            Role::Working => ((150, 215, 255), (70, 150, 200), 117, 67),
        };
        match self.depth {
            ColorDepth::Indexed256 => Color::Indexed(if age_ns < FRESH_NS {
                fresh_index
            } else {
                settled_index
            }),
            ColorDepth::TrueColor => {
                // 1000 = fresh, 0 = settled.
                let t = if age_ns <= FRESH_NS {
                    1000
                } else if age_ns >= SETTLED_NS {
                    0
                } else {
                    (SETTLED_NS - age_ns) * 1000 / (SETTLED_NS - FRESH_NS)
                };
                let mix =
                    |a: u8, b: u8| ((u64::from(a) * t + u64::from(b) * (1000 - t)) / 1000) as u8;
                Color::Rgb(
                    mix(fresh.0, settled.0),
                    mix(fresh.1, settled.1),
                    mix(fresh.2, settled.2),
                )
            }
        }
    }

    /// The aggregate of buffers too small for a tile of their own: a
    /// muted shade of their role's colour.
    pub fn small(&self, role: Role) -> Color {
        match role {
            Role::LongLived => self.pick((150, 112, 62), 137),
            Role::Working => self.pick((62, 112, 150), 60),
        }
    }

    /// Buffers allocated before the TUI attached: real, but never seen.
    pub fn unseen(&self) -> Color {
        self.pick((70, 112, 112), 66)
    }

    /// The traced process beyond its Metal buffers.
    pub fn process_rest(&self) -> Color {
        self.pick((132, 96, 160), 97)
    }

    /// The rest of the machine in use.
    pub fn other(&self) -> Color {
        self.pick((96, 96, 100), 242)
    }

    /// Memory nothing recorded tells us about: neither in use nor free.
    pub fn unknown(&self) -> Color {
        self.pick((72, 62, 48), 58)
    }

    pub fn free(&self) -> Color {
        self.pick((36, 36, 42), 235)
    }

    /// Text and marks drawn over a coloured cell.
    pub fn ink(&self) -> Color {
        self.pick((16, 16, 20), 233)
    }

    /// Secondary text: legends, hints.
    pub fn dim(&self) -> Color {
        self.pick((140, 140, 150), 245)
    }

    /// The GPU budget marker.
    pub fn budget(&self) -> Color {
        self.pick((240, 90, 90), 203)
    }

    /// The GPU lane and the GPU box's bar.
    pub fn gpu(&self) -> Color {
        self.pick((120, 200, 130), 114)
    }

    /// Disk reads: the lane and the SSD box.
    pub fn disk(&self) -> Color {
        self.pick((205, 150, 90), 173)
    }

    /// CPU load: the lane and the cores of the CPU box.
    pub fn cpu(&self) -> Color {
        self.pick((185, 140, 215), 140)
    }

    /// The memory lane.
    pub fn memory_lane(&self) -> Color {
        self.pick((90, 165, 215), 74)
    }

    /// Scope segments alternate between two tints so neighbours read apart.
    pub fn scope(&self, index: usize) -> Color {
        if index.is_multiple_of(2) {
            self.pick((215, 190, 130), 180)
        } else {
            self.pick((170, 150, 205), 140)
        }
    }

    pub fn mark(&self) -> Color {
        self.pick((235, 215, 90), 221)
    }

    /// The time cursor.
    pub fn cursor(&self) -> Color {
        self.pick((245, 245, 245), 255)
    }

    fn pick(&self, rgb: (u8, u8, u8), index: u8) -> Color {
        match self.depth {
            ColorDepth::TrueColor => Color::Rgb(rgb.0, rgb.1, rgb.2),
            ColorDepth::Indexed256 => Color::Indexed(index),
        }
    }
}
