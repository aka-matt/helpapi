//! TUI module for the mock API CLI.
//!
//! This module provides a Ratatui-based terminal user interface for
//! monitoring and interacting with the mock API runtime.

mod app;
mod composer;
pub use app::run_client;
mod event_handler;
mod state;
pub mod widgets;

pub use app::App;

mod plan;
pub use plan::run_plan;
