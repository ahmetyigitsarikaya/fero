//! Ratatui TUI state, event reducer, slash-command parser, and input handling.

pub mod modal;
pub mod widgets;

mod reducer;
mod state;

#[cfg(test)]
mod tests;

pub use state::*;
