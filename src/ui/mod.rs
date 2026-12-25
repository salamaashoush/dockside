pub mod activity;
pub mod command_palette;
pub mod components;
pub mod dashboard;
pub mod destructive;
pub mod dialogs;
pub mod docker;
pub mod global_search;
pub mod k8s;
pub mod machines;
pub mod models;
pub mod prompt;
pub mod prune;
pub mod resource;
pub mod settings;
pub mod setup_dialog;
pub mod theme;

pub use prune::{PruneOptions, PruneView};
