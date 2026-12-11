//! TUI for smeltr.

pub mod app;
pub mod flow;
pub mod flow_view;
pub mod live;
pub mod models;
pub mod render;
pub mod replay;
pub mod scrub;
pub mod snapshot;
pub mod state;

pub use app::App;
pub use render::{render, Panel, RenderCtx};
pub use state::UiState;

/// Event builders shared with the integration tests.
#[cfg(test)]
#[path = "../tests/flowkit/mod.rs"]
mod flowkit;
