mod app_view;
mod dialogs;
mod field;
mod files;
pub use files::load_project;
mod chrome;
mod interaction;
mod keys;
mod paint;
pub use keys::{register_keys, register_menus};
#[cfg(test)]
mod interaction_tests;
mod preview_canvas;
#[cfg(test)]
mod scene_tests;
mod track_canvas;
#[cfg(test)]
mod workflow_tests;
pub use app_view::Editor;
