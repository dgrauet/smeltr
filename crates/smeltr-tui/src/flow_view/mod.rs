//! Drawing the flow view with ratatui. Everything shown comes from
//! `crate::flow`; nothing here computes a figure of its own.

mod memory_bar;
mod palette;

pub use memory_bar::{render_files, render_memory};
pub use palette::{ColorDepth, Palette};
