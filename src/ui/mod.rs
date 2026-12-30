//! The window. `App` holds what is shown and draws it with egui. `host` puts it
//! in a real window, and `examples/shots.rs` draws it straight to image files.

mod activity_view;
mod app;
pub mod host;
mod list;
mod memory;
mod mark;
mod native;
pub mod raster;
mod ports_view;
mod process_control;
mod settings_view;
mod shell;
mod startup;
mod store;
pub mod theme;
mod task_dialog;
mod tray;
mod widgets;

pub use app::{Action, App, Data, Env, View};
pub use list::extension_icon;
