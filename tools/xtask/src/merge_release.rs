use crate::ci_metadata::{build_targets, BuildTarget};
use crate::release_artifacts::{
    assert_empty_directory, common_release_files, digest, is_current_installer,
    public_release_name, safe_release_name, validate_installer_kinds, write_checksums,
};
use crate::release_notes::prepare_release;
use crate::updater_artifacts::{
    create_update_platforms, mac_update_name, PlatformEntry, UPDATER_PUBLIC_KEY,
};
use crate::util;
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub fn merge_release(
    input: &Path,
    output: &Path,
    version: &str,
    targets: &[BuildTarget],
    public_key: &str,
) -> Result<Vec<String>> {
    assert_empty_directory(output)?;
    let input_entries: Vec<_> = fs::read_dir(input)
        .with_context(|| format!("无法读取目录 {}", input.display()))?
        .collect::<std::io::Result<Vec<_>>>()?;
    let target_ids: HashSet<&str> = targets.iter().map(|target| target.id.as_str()).collect();
    if input_entries.len() != targets.len()
        || input_entries.iter().any(|entry| {
            !entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
                || !target_ids.contains(entry.file_name().to_string_lossy().as_ref())
        })
    {
        bail!("Missing or unexpected platform artifacts");
    }

    let shared = common_release_files(version);
    let shared_set: HashSet<&str> = shared.iter().map(String::as_str).collect();
    let checksum_regex = Regex::new(r"^([a-f0-9]{64})  (.+)$")?;
    let mut files: BTreeMap<String, (PathBuf, String)> = BTreeMap::new();
    let mut installer_names: HashSet<String> = HashSet::new();
    let mut update_metadata: Option<Value> = None;
    let mut platforms: BTreeMap<String, PlatformEntry> = BTreeMap::new();

    for target in targets {
        let directory = input.join(&target.id);
        let sums = util::read_string(&directory.join("SHA256SUMS.txt"))?;
        let trimmed = sums.trim();
        let lines: Vec<&str> = if trimmed.is_empty() {
            vec![""]
        } else {
            trimmed
                .split('\n')
                .map(|line| line.strip_suffix('\r').unwrap_or(line))
                .collect()
        };
        let mut names: Vec<String> = Vec::new();
        let mut name_set: HashSet<String> = HashSet::new();
        for line in lines {
            let captures = checksum_regex.captures(line);
            let Some(captures) = captures else {
                bail!("Invalid checksums: {}", target.id);
            };
            let hash = captures[1].to_string();
            let name = captures[2].to_string();
            if !safe_release_name(&name)
                || name == "SHA256SUMS.txt"
                || !name_set.insert(name.clone())
            {
                bail!("Invalid checksums: {}", target.id);
            }
            names.push(name.clone());
            let source = directory.join(&name);
            if digest(&util::read_file(&source)?) != hash {
                bail!("Checksum mismatch: {}/{}", target.id, name);
            }
            let output_name = public_release_name(&name)?;
            if name == "latest.json" {
                continue;
            }
            if shared_set.contains(name.as_str()) {
                if let Some((_, existing_hash)) = files.get(&output_name) {
                    if existing_hash != &hash {
                        bail!("Common release file differs: {name}");
                    }
                }
                files.insert(output_name, (source, hash));
            } else {
                let payload = name.strip_suffix(".sig").unwrap_or(&name);
                let mac_update = target.platform.starts_with("macos")
                    && payload == mac_update_name(version, target)?;
                if !is_current_installer(payload, version) && !mac_update {
                    bail!("Unexpected release file: {name}");
                }
                let key = output_name.to_ascii_lowercase();
                if !installer_names.insert(key) {
                    bail!("Duplicate installer name: {name}");
                }
                files.insert(output_name, (source, hash));
            }
        }

        let listed: Vec<_> = fs::read_dir(&directory)
            .with_context(|| format!("无法读取目录 {}", directory.display()))?
            .collect::<std::io::Result<Vec<_>>>()?;
        if listed.len() != name_set.len() + 1
            || listed.iter().any(|entry| {
                let file_type = entry.file_type().ok();
                let name = entry.file_name().to_string_lossy().into_owned();
                !file_type.map(|kind| kind.is_file()).unwrap_or(false)
                    || (name != "SHA256SUMS.txt" && !name_set.contains(&name))
            })
        {
            bail!("Unlisted release files: {}", target.id);
        }
        if shared.iter().any(|name| !name_set.contains(name)) {
            bail!("Missing release documentation: {}", target.id);
        }
        let installer_kinds: Vec<String> = names
            .iter()
            .filter(|name| {
                !shared_set.contains(name.as_str())
                    && name.as_str() != "latest.json"
                    && !name.ends_with(".sig")
                    && !name.ends_with(".app.tar.gz")
            })
            .cloned()
            .collect();
        validate_installer_kinds(&installer_kinds, &target.bundles)?;
        let verified = create_update_platforms(&directory, &names, target, version, public_key)?;
        if !name_set.contains("latest.json") {
            bail!("Missing update manifest: {}", target.id);
        }
        let manifest: Value =
            serde_json::from_str(&util::read_string(&directory.join("latest.json"))?)
                .with_context(|| format!("Invalid update manifest: {}", target.id))?;
        let mut metadata = manifest
            .as_object()
            .cloned()
            .with_context(|| format!("Invalid update manifest: {}", target.id))?;
        let announced = metadata.remove("platforms").unwrap_or(Value::Null);
        let metadata = Value::Object(metadata);
        let expected_announced = serde_json::to_value(&verified)?;
        let pub_date_valid = metadata
            .get("pub_date")
            .and_then(Value::as_str)
            .map(|date| {
                Regex::new(r"^\d{4}-\d{2}-\d{2}T00:00:00Z$")
                    .map(|re| re.is_match(date))
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        let notes_valid = metadata
            .get("notes")
            .and_then(Value::as_str)
            .map(|notes| !notes.is_empty())
            .unwrap_or(false);
        if metadata.get("version").and_then(Value::as_str) != Some(version)
            || !notes_valid
            || !pub_date_valid
            || announced != expected_announced
        {
            bail!("Invalid update manifest: {}", target.id);
        }
        if let Some(existing) = &update_metadata {
            if existing != &metadata {
                bail!("Update metadata differs between platforms");
            }
        } else {
            update_metadata = Some(metadata);
        }
        for (key, value) in verified {
            if platforms.contains_key(&key) {
                bail!("Duplicate update platform: {key}");
            }
            platforms.insert(key, value);
        }
    }

    fs::create_dir_all(output).with_context(|| format!("无法创建目录 {}", output.display()))?;
    for (name, (source, _hash)) in &files {
        util::copy_file_exclusive(source, &output.join(name))?;
    }
    let mut merged = update_metadata
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    merged.insert("platforms".to_string(), serde_json::to_value(&platforms)?);
    let manifest = Value::Object(merged);
    let manifest_text = format!("{}\n", serde_json::to_string_pretty(&manifest)?);
    util::write_new(&output.join("latest.json"), manifest_text.as_bytes())?;

    let mut published: Vec<String> = files.keys().cloned().collect();
    published.push("latest.json".to_string());
    write_checksums(output, &published)?;
    published.sort();
    Ok(published)
}

pub fn merge_cli(root: &Path, args: &[String]) -> Result<()> {
    if args.len() > 2 {
        bail!("用法：cargo xtask release merge [input] [output]");
    }
    let release_tag = std::env::var("RELEASE_TAG").ok();
    let release = prepare_release(root, release_tag.as_deref())?;
    let cwd = std::env::current_dir()?;
    let resolve = |value: Option<&String>, default: &str| -> PathBuf {
        let path = PathBuf::from(value.map(String::as_str).unwrap_or(default));
        if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        }
    };
    let input = resolve(args.first(), "artifacts/release-inputs");
    let output = resolve(args.get(1), "artifacts/release-assets");
    let targets = build_targets(root)?;
    let names = merge_release(
        &input,
        &output,
        &release.version,
        &targets,
        UPDATER_PUBLIC_KEY,
    )?;
    println!(
        "Verified and merged {} platforms: {}, SHA256SUMS.txt",
        targets.len(),
        names.join(", ")
    );
    Ok(())
}
