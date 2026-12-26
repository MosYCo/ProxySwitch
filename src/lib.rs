pub mod app;
pub mod caddy;
pub mod configuration;
pub mod dev;
#[cfg(windows)]
pub mod dev_daemon;
pub mod dev_docker;
pub mod dev_nginx;
pub mod dev_ports;
pub mod dev_runtime;
pub mod dev_scan;
pub mod dev_tools;
pub mod dev_workspace;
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
