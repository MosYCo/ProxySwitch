mod client;
pub(crate) mod generator;
mod manager;
pub(crate) mod status;

pub(crate) use client::normalize_admin_url;
pub use client::Client;
pub use generator::generate_caddy_config;
pub use manager::Manager;
