//! Build, packaging, release, and repository maintenance tools for BackSwitch.

pub mod caddy_licenses;
pub mod ci_metadata;
pub mod cli;
pub mod dependency_licenses;
pub mod download;
pub mod github_release;
pub mod license_archive;
pub mod merge_release;
pub mod package_release;
pub mod prepare_version;
pub mod public_content;
pub mod release_artifacts;
pub mod release_notes;
pub mod updater_artifacts;
pub mod util;
pub mod verify_source;
pub mod workflow_release;
pub mod ziputil;
