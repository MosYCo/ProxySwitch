pub mod app;
pub mod caddy;
pub mod configuration;
pub mod domain;
pub mod events;
pub mod health;
pub mod logger;
pub mod logs;
pub mod model;
pub mod paths;
pub mod preferences;
pub mod prefs;
pub mod service;
pub mod settings;
pub mod state;
pub mod store;
pub mod switch_history;
pub mod tray;
pub mod ui;
pub mod updater;
pub mod validation;

#[cfg(test)]
mod stability_tests;
#[cfg(test)]
pub mod test_support;

pub use events::{AppEvent, EventHub};
pub use paths::Paths;
pub use state::AppState;
