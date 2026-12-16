//! What the flow view drew where, so that a key or a click can name it, and
//! what the step card says about the thing selected.

use super::lanes::elapsed;
use crate::flow::{FlowModel, MemoryMap, Role, Scale, TILE_MIN_BYTES};
use crate::render::mmss;
use ratatui::layout::Rect;
use smeltr_core::fmt::{binary_bytes, truncate};

/// Something on screen that can be selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A buffer large enough to have its own tile. Metal recycles buffer
    /// addresses, so the id alone would come to name another buffer: the
    /// time it was allocated makes it this one.
    Tile {
        id: u64,
        born_ns: u64,
    },
    /// The small buffers of one role, drawn as one block.
    Small(Role),
    Region(Region),
    Scope {
        name: String,
        start_ns: u64,
    },
}

/// The parts of the memory bar that are not buffers the TUI saw allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    BeforeAttach,
    ProcessRest,
    Other,
    Unknown,
    Free,
}

/// The regions of one drawn frame. Recomputed on every frame: positions
/// from an earlier one mean nothing after a resize.
#[derive(Debug, Clone, Default)]
pub struct Hits {
    pub targets: Vec<(Rect, Target)>,
    /// Where the lanes are: the wheel zooms there.
    pub lanes: Option<Rect>,
}

/// What a drawing function needs to take part in selection: what is
/// selected, and where to report what it draws.
pub(super) struct Pick<'a> {
    pub selected: Option<&'a Target>,
    pub hits: &'a mut Hits,
}

impl Hits {
    pub fn at(&self, column: u16, row: u16) -> Option<&Target> {
        self.targets
            .iter()
            .find(|(r, _)| {
                column >= r.x && column - r.x < r.width && row >= r.y && row - r.y < r.height
            })
            .map(|(_, target)| target)
    }

    /// The target after (or before) `current` in screen order — rows, then
    /// columns — wrapping around. From nothing, or from something that is
    /// no longer drawn, the first (or last).
    pub fn next(&self, current: Option<&Target>, forward: bool) -> Option<&Target> {
        let mut order: Vec<&(Rect, Target)> = self.targets.iter().collect();
        order.sort_by_key(|(r, _)| (r.y, r.x));
        let len = order.len();
        let at = current.and_then(|c| order.iter().position(|(_, t)| t == c));
        let index = match (at, forward) {
            (Some(i), true) => (i + 1) % len.max(1),
            (Some(i), false) => (i + len - 1) % len.max(1),
            (None, true) => 0,
            (None, false) => len.saturating_sub(1),
        };
        order.get(index).map(|(_, target)| target)
    }
}

/// A length of time with one decimal under a minute, then a clock.
fn duration(ns: u64) -> String {
    if ns < 60_000_000_000 {
        format!("{:.1} s", ns as f64 / 1e9)
    } else {
        mmss(ns)
    }
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::LongLived => "long-lived~",
        Role::Working => "working~",
    }
}

/// The step card's line for a selected target. `mem` is the memory map as
/// drawn, `source` the model the lanes were drawn from, and `now_ns` the
/// instant shown — in replay the cursor, which `source` may be far past.
pub fn detail_line(
    mem: &MemoryMap,
    source: &FlowModel,
    now_ns: u64,
    target: &Target,
    width: usize,
) -> String {
    let line = match target {
        Target::Tile { id, born_ns } => match mem
            .tiles
            .iter()
            .find(|t| t.buffer_id == *id && t.born_ns == *born_ns)
        {
            Some(tile) => format!(
                "▸ buffer · {} · {} · allocated {} ago",
                binary_bytes(tile.bytes),
                role_label(tile.role),
                elapsed(now_ns.saturating_sub(tile.born_ns))
            ),
            None => "▸ buffer freed".to_string(),
        },
        Target::Small(role) => {
            let long_lived = mem.small_long_lived_bytes.min(mem.small_bytes);
            let bytes = match role {
                Role::LongLived => long_lived,
                Role::Working => mem.small_bytes - long_lived,
            };
            format!(
                "▸ small buffers, {} · {} · each under {}",
                role_label(*role),
                binary_bytes(bytes),
                binary_bytes(TILE_MIN_BYTES)
            )
        }
        Target::Region(Region::BeforeAttach) => format!(
            "▸ before attach · {} · allocated before the TUI was watching",
            binary_bytes(mem.unseen_bytes)
        ),
        Target::Region(Region::ProcessRest) => format!(
            "▸ process~ · {} · the traced process outside its Metal buffers",
            binary_bytes(mem.process_rest_bytes.unwrap_or(0))
        ),
        Target::Region(Region::Other) if mem.other_bytes.is_some() => format!(
            "▸ other · {} · the rest of the machine",
            binary_bytes(mem.other_bytes.unwrap_or(0))
        ),
        Target::Region(Region::Other | Region::Unknown) => {
            "▸ unknown · no system-wide sample in this session".to_string()
        }
        Target::Region(Region::Free) => {
            let mut used = mem.buffers_bytes.saturating_add(mem.unseen_bytes);
            if mem.scale != Scale::GpuBudget {
                used = used
                    .saturating_add(mem.process_rest_bytes.unwrap_or(0))
                    .saturating_add(mem.other_bytes.unwrap_or(0));
            }
            format!(
                "▸ free · {}",
                binary_bytes(mem.scale_bytes.saturating_sub(used))
            )
        }
        Target::Scope { name, start_ns } => {
            let (first, last) = source.span_ns().unwrap_or((0, now_ns));
            let lanes = source.lanes(first, last.saturating_add(1), 1);
            let found = lanes
                .scopes
                .iter()
                .find(|s| s.name == *name && s.start_ns == *start_ns);
            let since = mmss(start_ns.saturating_sub(first));
            match found {
                None => "▸ scope no longer in view".to_string(),
                // A scope that ends after the instant shown is still
                // running there; one that starts after it is told whole.
                Some(scope) => match scope
                    .end_ns
                    .filter(|end| *end <= now_ns || *start_ns > now_ns)
                {
                    Some(end) => format!(
                        "▸ {name} · {since} → {} · {}",
                        mmss(end.saturating_sub(first)),
                        duration(end.saturating_sub(*start_ns))
                    ),
                    None => format!(
                        "▸ {name} · since {since} · running for {}",
                        elapsed(now_ns.saturating_sub(*start_ns))
                    ),
                },
            }
        }
    };
    truncate(&line, width)
}
