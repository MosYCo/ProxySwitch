use crate::util;
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

struct LicenseFile {
    name: String,
    text: String,
}

struct RustPackage {
    id: String,
    license: String,
    authors: String,
    source: String,
    files: Vec<LicenseFile>,
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

fn read_text(path: &Path) -> Result<String> {
    Ok(normalize(&String::from_utf8_lossy(&util::read_file(path)?)))
}

fn legal_files(directory: &Path) -> Result<Vec<LicenseFile>> {
    let pattern = Regex::new(r"(?i)^(licen[cs]e|copying|notice|copyright)")?;
    let mut files = Vec::new();
    for entry in
        fs::read_dir(directory).with_context(|| format!("无法读取目录 {}", directory.display()))?
    {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if pattern.is_match(&name) {
            files.push(LicenseFile {
                text: read_text(&entry.path())?,
                name,
            });
        }
    }
    files.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(files)
}

fn fallback(root: &Path, expression: &str) -> Result<Vec<LicenseFile>> {
    let pattern = Regex::new(r"[A-Za-z0-9][A-Za-z0-9.+-]*")?;
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for matched in pattern.find_iter(expression) {
        let id = matched.as_str();
        if !seen.insert(id.to_string()) {
            continue;
        }
        let path = root.join("licenses/spdx").join(format!("{id}.txt"));
        if path.is_file() {
            files.push(LicenseFile {
                name: format!(
                    "SPDX {id} (upstream package declares this license without a license file)"
                ),
                text: read_text(&path)?,
            });
        }
    }
    Ok(files)
}

fn normalized(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                output.pop();
            }
            other => output.push(other.as_os_str()),
        }
    }
    output
}

fn rust_packages(root: &Path) -> Result<Vec<RustPackage>> {
    let output = Command::new("cargo")
        .args(["metadata", "--locked", "--format-version", "1"])
        .current_dir(root)
        .output()
        .context("无法运行 cargo metadata")?;
    if !output.status.success() {
        bail!(
            "cargo metadata 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let metadata: Value =
        serde_json::from_slice(&output.stdout).context("无法解析 cargo metadata 输出")?;
    let root_id = metadata["resolve"]["root"].as_str().unwrap_or("");
    let workspace_members: HashSet<&str> = metadata["workspace_members"]
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut packages = Vec::new();
    for item in metadata["packages"]
        .as_array()
        .context("cargo metadata 缺少 packages")?
    {
        let id = item["id"].as_str().unwrap_or("");
        if id == root_id || workspace_members.contains(id) {
            continue;
        }
        let name = item["name"].as_str().unwrap_or("");
        let version = item["version"].as_str().unwrap_or("");
        let license = item["license"]
            .as_str()
            .filter(|value| !value.is_empty())
            .unwrap_or("See upstream license file")
            .to_string();
        let authors = item["authors"]
            .as_array()
            .map(|authors| {
                authors
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        let manifest_path = PathBuf::from(
            item["manifest_path"]
                .as_str()
                .context("cargo metadata 缺少 manifest_path")?,
        );
        let directory = manifest_path
            .parent()
            .context("cargo metadata manifest_path 没有父目录")?
            .to_path_buf();
        let mut files = legal_files(&directory)?;
        if let Some(license_file) = item["license_file"]
            .as_str()
            .filter(|value| !value.is_empty())
        {
            let candidate = normalized(&directory.join(license_file));
            if !candidate.starts_with(&directory) {
                bail!("License file escapes package directory: {name}");
            }
            if candidate.is_file() {
                let relative = candidate
                    .strip_prefix(&directory)
                    .unwrap_or(&candidate)
                    .to_string_lossy()
                    .replace('\\', "/");
                if !files.iter().any(|file| file.name == relative) {
                    files.push(LicenseFile {
                        name: relative,
                        text: read_text(&candidate)?,
                    });
                }
            }
        }
        if files.is_empty() {
            files = fallback(root, &license)?;
        }
        packages.push(RustPackage {
            id: format!("{name}@{version}"),
            license,
            authors,
            source: format!("https://crates.io/crates/{name}/{version}"),
            files,
        });
    }
    packages.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(packages)
}

pub fn generate_dependency_licenses(root: &Path) -> Result<()> {
    let manifest_hash =
        util::sha256_hex(&util::read_file(&root.join("scripts/caddy-release.json"))?);
    let caddy_notices = util::read_string(&root.join("licenses/CADDY_DEPENDENCIES.txt"))?;
    if !caddy_notices.contains(&format!("Release manifest SHA-256: {manifest_hash}")) {
        bail!("Caddy dependency notices are stale; run cargo xtask caddy-licenses");
    }
    let packages = rust_packages(root)?;
    for item in &packages {
        if item.files.is_empty() {
            bail!("No license text found for Rust:{}", item.id);
        }
    }
    let mut sections = Vec::with_capacity(packages.len());
    for item in &packages {
        let mut section = format!(
            "{}\nRust: {}\nDeclared license: {}\nAuthors: {}\nSource: {}\n",
            "=".repeat(72),
            item.id,
            item.license,
            if item.authors.is_empty() {
                "See upstream source copyright notices"
            } else {
                item.authors.as_str()
            },
            item.source
        );
        for file in &item.files {
            section.push_str(&format!("\n--- {} ---\n{}\n", file.name, file.text));
        }
        sections.push(section);
    }
    let output = format!(
        "Third-party dependency licenses\n\nGenerated by cargo xtask licenses from the locked Cargo dependency graph\nacross all platforms. Cargo entries include build and test dependencies. Registry source URLs identify the corresponding sources.\nCaddy and its Go modules are covered separately in Caddy-LICENSE.txt and CADDY_DEPENDENCIES.txt.\nWhen a crate omits license files, its declared SPDX text and author metadata are included.\n\n{}",
        sections.join("\n")
    );
    fs::write(root.join("licenses/DEPENDENCIES.txt"), output)
        .context("无法写入 licenses/DEPENDENCIES.txt")?;
    println!("Wrote license notices for {} Rust packages", packages.len());
    Ok(())
}
