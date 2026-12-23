use crate::util;
use anyhow::{bail, Context, Result};
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub fn digest(bytes: &[u8]) -> String {
    util::sha256_hex(bytes)
}

pub fn bundle_extension(kind: &str) -> Option<&'static str> {
    match kind {
        "nsis" => Some(".exe"),
        "msi" => Some(".msi"),
        "deb" => Some(".deb"),
        "rpm" => Some(".rpm"),
        "appimage" => Some(".appimage"),
        "dmg" => Some(".dmg"),
        _ => None,
    }
}

pub fn common_release_files(version: &str) -> Vec<String> {
    vec![
        format!("RELEASE_NOTES_{version}.md"),
        "CHANGELOG.md".to_string(),
        "LICENSE".to_string(),
        "THIRD_PARTY_NOTICES.md".to_string(),
        "THIRD_PARTY_LICENSES.zip".to_string(),
    ]
}

pub fn safe_release_name(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.contains(['/', '\\', '\r', '\n', '\0']) {
        return false;
    }
    if Path::new(name).file_name().and_then(|value| value.to_str()) != Some(name) {
        return false;
    }
    true
}

pub fn public_release_name(name: &str) -> Result<String> {
    if !safe_release_name(name) {
        bail!("Unsafe public release filename: {name}");
    }
    let normalized = name.replace(' ', ".");
    let valid = Regex::new(r"^[A-Za-z0-9_][A-Za-z0-9._-]*$")?;
    if !valid.is_match(&normalized) || normalized.ends_with('.') {
        bail!("Unsafe public release filename: {name}");
    }
    Ok(normalized)
}

pub fn is_current_installer(name: &str, version: &str) -> bool {
    if !safe_release_name(name) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let valid_extension = [".exe", ".msi", ".deb", ".rpm", ".appimage", ".dmg"]
        .iter()
        .any(|extension| lower.ends_with(extension));
    if !valid_extension {
        return false;
    }
    let bytes = name.as_bytes();
    let mut search_from = 0usize;
    while let Some(offset) = name[search_from..].find(version) {
        let start = search_from + offset;
        let end = start + version.len();
        let before = start == 0 || matches!(bytes[start - 1], b'_' | b'-');
        let after = end == name.len() || matches!(bytes[end], b'_' | b'-');
        if before && after {
            return true;
        }
        search_from = start + 1;
        if search_from > name.len() {
            break;
        }
    }
    false
}

pub fn collect_installers(
    directory: &Path,
    version: &str,
    started_at: SystemTime,
) -> Result<Vec<PathBuf>> {
    let threshold = started_at
        .checked_sub(Duration::from_secs(2))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut artifacts = Vec::new();
    collect_installers_inner(directory, version, threshold, &mut artifacts)?;
    Ok(artifacts)
}

fn collect_installers_inner(
    directory: &Path,
    version: &str,
    threshold: SystemTime,
    artifacts: &mut Vec<PathBuf>,
) -> Result<()> {
    for entry in
        fs::read_dir(directory).with_context(|| format!("无法读取目录 {}", directory.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_installers_inner(&path, version, threshold, artifacts)?;
        } else if file_type.is_file() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if is_current_installer(&name, version) {
                let modified = entry.metadata()?.modified()?;
                if modified >= threshold {
                    artifacts.push(path);
                }
            }
        }
    }
    Ok(())
}

pub fn validate_installer_kinds(names: &[String], bundles: &[String]) -> Result<()> {
    for kind in bundles {
        let Some(extension) = bundle_extension(kind) else {
            bail!("Missing installer format: {kind}");
        };
        let extension = extension.to_ascii_lowercase();
        if !names
            .iter()
            .any(|name| name.to_ascii_lowercase().ends_with(&extension))
        {
            bail!("Missing installer format: {kind}");
        }
    }
    let all_extensions: Vec<String> = bundles
        .iter()
        .filter_map(|kind| bundle_extension(kind))
        .map(|extension| extension.to_ascii_lowercase())
        .collect();
    if names.iter().any(|name| {
        let lower = name.to_ascii_lowercase();
        !all_extensions
            .iter()
            .any(|extension| lower.ends_with(extension))
    }) {
        bail!("Unexpected installer format");
    }
    Ok(())
}

pub fn assert_empty_directory(directory: &Path) -> Result<()> {
    match fs::read_dir(directory) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                bail!("发布目录已有产物，不会覆盖：{}", directory.display());
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("无法读取目录 {}", directory.display())),
    }
}

pub fn write_checksums(directory: &Path, names: &[String]) -> Result<()> {
    let mut seen = HashSet::new();
    for name in names {
        if !safe_release_name(name) || !seen.insert(name.to_ascii_lowercase()) {
            bail!("Invalid or duplicate release filename");
        }
    }
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort();
    let mut lines = Vec::with_capacity(sorted.len());
    for name in sorted {
        let bytes = util::read_file(&directory.join(name))?;
        lines.push(format!("{}  {name}", digest(&bytes)));
    }
    fs::write(
        directory.join("SHA256SUMS.txt"),
        format!("{}\n", lines.join("\n")),
    )
    .with_context(|| format!("无法写入 {}", directory.join("SHA256SUMS.txt").display()))
}
