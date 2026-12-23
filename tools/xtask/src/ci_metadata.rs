use crate::download::{detect_platform, pinned_release};
use crate::release_notes::prepare_release;
use crate::util;
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct BuildTarget {
    pub id: String,
    pub runner: String,
    pub platform: String,
    pub target: String,
    pub bundles: Vec<String>,
}

pub fn build_targets(root: &Path) -> Result<Vec<BuildTarget>> {
    let contents = util::read_string(&root.join(".github/build-targets.json"))?;
    let targets: Vec<BuildTarget> =
        serde_json::from_str(&contents).context("无法解析 .github/build-targets.json")?;
    let release = pinned_release(root)?;
    let id_regex = Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")?;
    let runner_regex = Regex::new(r"^[a-z0-9.-]+$")?;
    let mut ids = std::collections::HashSet::new();
    let mut triples = std::collections::HashSet::new();
    let allowed = ["nsis", "msi", "deb", "rpm", "appimage", "dmg"];
    for item in &targets {
        let binary = format!(
            "caddy-{}{}",
            item.target,
            if item.platform == "windows" {
                ".exe"
            } else {
                ""
            }
        );
        let valid_release_binary = release
            .targets
            .get(&item.platform)
            .map(|target| target.binary == binary)
            .unwrap_or(false);
        if !id_regex.is_match(&item.id)
            || !ids.insert(item.id.clone())
            || !triples.insert(item.target.clone())
            || !runner_regex.is_match(&item.runner)
            || !valid_release_binary
            || item.bundles.is_empty()
            || item
                .bundles
                .iter()
                .any(|kind| !allowed.contains(&kind.as_str()))
        {
            bail!("Invalid build target: {}", item.id);
        }
    }
    if targets.is_empty() {
        bail!("Build matrix must not be empty");
    }
    Ok(targets)
}

pub fn rust_host(root: &Path) -> Result<String> {
    let output = util::command_output(root, "rustc", &["-vV"])?;
    for line in output.lines() {
        if let Some(host) = line.strip_prefix("host: ") {
            return Ok(host.trim().to_string());
        }
    }
    bail!("Could not determine the Rust host")
}

pub fn get_build_target<'a>(targets: &'a [BuildTarget], target: &str) -> Result<&'a BuildTarget> {
    targets
        .iter()
        .find(|item| item.target == target)
        .with_context(|| format!("Unsupported release target: {target}"))
}

pub fn ci_cli(root: &Path, args: &[String]) -> Result<()> {
    let [command] = args else {
        bail!("用法：cargo xtask ci <check-host|metadata>");
    };
    match command.as_str() {
        "check-host" => {
            let targets = build_targets(root)?;
            let requested = std::env::var("BUILD_TARGET").unwrap_or_default();
            let target = get_build_target(&targets, &requested)?;
            let host = rust_host(root)?;
            if host != target.target || detect_platform() != Some(target.platform.as_str()) {
                bail!("Runner architecture does not match {}", target.id);
            }
            println!("Verified native build host: {}", target.id);
            Ok(())
        }
        "metadata" => {
            let release_tag = std::env::var("RELEASE_TAG")
                .ok()
                .filter(|value| !value.is_empty());
            let release = prepare_release(root, release_tag.as_deref())?;
            let targets = build_targets(root)?;
            let checks_event = std::env::var("CHECKS_EVENT").unwrap_or_default();
            let selected: Vec<BuildTarget> = if checks_event == "pull_request" {
                targets
                    .into_iter()
                    .filter(|item| item.id != "macos-x64")
                    .collect()
            } else {
                targets
            };
            let matrix = serde_json::to_string(&serde_json::json!({ "include": selected }))?;
            if let Ok(output_path) = std::env::var("GITHUB_OUTPUT") {
                if !output_path.is_empty() {
                    let mut file = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&output_path)
                        .with_context(|| format!("无法打开 {output_path}"))?;
                    writeln!(file, "version={}", release.version)?;
                    writeln!(file, "matrix={matrix}")?;
                }
            }
            let ids: Vec<&str> = selected.iter().map(|item| item.id.as_str()).collect();
            println!(
                "Verified v{}; build targets: {}",
                release.version,
                ids.join(", ")
            );
            Ok(())
        }
        other => bail!("未知 ci 子命令: {other}"),
    }
}
