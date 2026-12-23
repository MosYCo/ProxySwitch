use crate::release_notes::{extract_release, validate_versions};
use crate::util;
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub const VERSION_FILES: [&str; 3] = ["Cargo.toml", "Cargo.lock", "CHANGELOG.md"];
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone)]
pub struct VersionPlan {
    pub current: String,
    pub version: String,
    pub branch: String,
    pub files: BTreeMap<String, String>,
    pub notes: String,
}

fn parts(version: &str) -> Result<[u64; 3]> {
    let regex = Regex::new(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")?;
    if !regex.is_match(version) {
        bail!("版本必须为 major.minor.patch，不接受预发布或前导零");
    }
    let mut result = [0u64; 3];
    for (index, part) in version.split('.').enumerate() {
        let value: u64 = part.parse().context("版本号超出范围")?;
        if value > MAX_SAFE_INTEGER {
            bail!("版本号超出范围");
        }
        result[index] = value;
    }
    Ok(result)
}

pub fn next_version(current: &str, requested: &str) -> Result<String> {
    let previous = parts(current)?;
    let mut next = previous;
    match requested {
        "major" => {
            next[0] += 1;
            next[1] = 0;
            next[2] = 0;
        }
        "minor" => {
            next[1] += 1;
            next[2] = 0;
        }
        "patch" => {
            next[2] += 1;
        }
        _ => next = parts(requested)?,
    }
    let first_difference = (0..3).find(|index| next[*index] != previous[*index]);
    let Some(index) = first_difference else {
        bail!("新版本必须高于当前版本");
    };
    if next[index] < previous[index] {
        bail!("新版本必须高于当前版本");
    }
    let version = format!("{}.{}.{}", next[0], next[1], next[2]);
    parts(&version)?;
    Ok(version)
}

fn replace_package_version(cargo_toml: &str, version: &str) -> Result<String> {
    let mut in_package = false;
    let mut replaced = false;
    let mut output = String::with_capacity(cargo_toml.len());
    for line in cargo_toml.split_inclusive('\n') {
        let (body, ending) = if let Some(body) = line.strip_suffix("\r\n") {
            (body, "\r\n")
        } else if let Some(body) = line.strip_suffix('\n') {
            (body, "\n")
        } else {
            (line, "")
        };
        let trimmed = body.trim_start();
        if trimmed.starts_with('[') {
            if trimmed.trim() == "[package]" {
                in_package = true;
            } else if in_package {
                in_package = false;
            }
        }
        if in_package && !replaced && trimmed.starts_with("version") {
            if let Some(version_index) = body.find("version") {
                if let Some(equals_offset) = body[version_index..].find('=') {
                    let equals_index = version_index + equals_offset;
                    if let Some(open_offset) = body[equals_index..].find('"') {
                        let open_index = equals_index + open_offset;
                        if let Some(close_offset) = body[open_index + 1..].find('"') {
                            let close_index = open_index + 1 + close_offset;
                            output.push_str(&body[..open_index + 1]);
                            output.push_str(version);
                            output.push_str(&body[close_index..]);
                            output.push_str(ending);
                            replaced = true;
                            continue;
                        }
                    }
                }
            }
        }
        output.push_str(body);
        output.push_str(ending);
    }
    if !replaced {
        bail!("无法更新 Cargo.toml 中的版本字段，请检查文件格式");
    }
    Ok(output)
}

fn replace_lock_version(cargo_lock: &str, version: &str) -> Result<String> {
    let regex =
        Regex::new(r#"(?s)(\[\[package\]\]\r?\nname = "backswitch"\r?\nversion = ")[^"]+"#)?;
    let captures = regex
        .captures(cargo_lock)
        .context("无法更新 Cargo.lock 中的 backswitch 版本字段")?;
    let whole = captures
        .get(0)
        .context("无法更新 Cargo.lock 中的 backswitch 版本字段")?;
    let prefix = captures
        .get(1)
        .context("无法更新 Cargo.lock 中的 backswitch 版本字段")?;
    let mut output = String::with_capacity(cargo_lock.len() + version.len());
    output.push_str(&cargo_lock[..whole.start()]);
    output.push_str(prefix.as_str());
    output.push_str(version);
    output.push('"');
    output.push_str(&cargo_lock[whole.end()..]);
    Ok(output)
}

fn replace_unreleased_heading(changelog: &str, version: &str, date: &str) -> Result<String> {
    let regex = Regex::new(r"(?m)^## \[未发布\][ \t]*\r?$")?;
    let Some(found) = regex.find(changelog) else {
        bail!("请先在 CHANGELOG.md 顶部整理唯一的「## [未发布]」中文变更记录");
    };
    let replacement = format!("## [{version}] - {date}");
    let mut output = String::with_capacity(changelog.len() + replacement.len());
    output.push_str(&changelog[..found.start()]);
    output.push_str(&replacement);
    output.push_str(&changelog[found.end()..]);
    Ok(output)
}

fn contains_chinese(text: &str) -> bool {
    text.chars()
        .any(|character| ('\u{3400}'..='\u{9fff}').contains(&character))
}

pub fn plan_version(
    files: &BTreeMap<String, String>,
    requested: &str,
    date: &str,
) -> Result<VersionPlan> {
    let cargo_toml = files.get("Cargo.toml").context("缺少 Cargo.toml")?;
    let cargo_lock = files.get("Cargo.lock").context("缺少 Cargo.lock")?;
    let changelog = files.get("CHANGELOG.md").context("缺少 CHANGELOG.md")?;

    let current = validate_versions(cargo_toml, cargo_lock)?;
    let version = next_version(&current, requested)?;

    let heading_regex = Regex::new(r"(?m)^## \[([^\]]+)\][^\r\n]*\r?$")?;
    let heading_versions: Vec<&str> = heading_regex
        .captures_iter(changelog)
        .map(|captures| captures.get(1).expect("capture 1 exists").as_str())
        .collect();
    if heading_versions.first().copied() != Some("未发布")
        || heading_versions
            .iter()
            .filter(|item| **item == "未发布")
            .count()
            != 1
    {
        bail!("请先在 CHANGELOG.md 顶部整理唯一的「## [未发布]」中文变更记录");
    }
    if heading_versions.contains(&version.as_str()) {
        bail!("新版本已经存在于更新日志");
    }

    let mut updated = files.clone();
    let updated_changelog = replace_unreleased_heading(changelog, &version, date)?;
    updated.insert("CHANGELOG.md".to_string(), updated_changelog);

    let release = extract_release(
        updated
            .get("CHANGELOG.md")
            .expect("CHANGELOG.md was inserted"),
        &version,
    )?;
    let body: String = release
        .markdown
        .split('\n')
        .skip(4)
        .collect::<Vec<_>>()
        .join("\n");
    if !contains_chinese(&body) {
        bail!("请用中文描述实际完成的变更");
    }

    let updated_toml = replace_package_version(cargo_toml, &version)?;
    let updated_lock = replace_lock_version(cargo_lock, &version)?;
    updated.insert("Cargo.toml".to_string(), updated_toml);
    updated.insert("Cargo.lock".to_string(), updated_lock);
    validate_versions(
        updated.get("Cargo.toml").expect("Cargo.toml exists"),
        updated.get("Cargo.lock").expect("Cargo.lock exists"),
    )?;

    Ok(VersionPlan {
        current,
        version: version.clone(),
        branch: format!("codex/prepare-{version}"),
        files: updated,
        notes: release.markdown,
    })
}

pub fn write_plan(
    root: &Path,
    plan: &VersionPlan,
    originals: &BTreeMap<String, String>,
) -> Result<()> {
    let branch = util::command_output(root, "git", &["branch", "--show-current"])?;
    let status = util::command_output(root, "git", &["status", "--porcelain"])?;
    if branch.trim() != plan.branch || !status.trim().is_empty() {
        bail!(
            "写入前请从最新 develop 创建 {}，并保持工作区干净",
            plan.branch
        );
    }
    let mut written: Vec<&str> = Vec::new();
    for file in VERSION_FILES {
        written.push(file);
        let Some(content) = plan.files.get(file) else {
            continue;
        };
        if let Err(error) = fs::write(root.join(file), content) {
            for restored in &written {
                if let Some(original) = originals.get(*restored) {
                    let _ = fs::write(root.join(restored), original);
                }
            }
            return Err(error).with_context(|| format!("无法写入 {file}"));
        }
    }
    Ok(())
}

pub fn default_date() -> String {
    (chrono::Utc::now() + chrono::Duration::hours(8))
        .format("%Y-%m-%d")
        .to_string()
}

#[derive(Serialize)]
struct PlanOutput<'a> {
    current: &'a str,
    version: &'a str,
    branch: &'a str,
    written: bool,
    files: [&'static str; 3],
    notes: &'a str,
}

pub fn prepare_version_cli(root: &Path, args: &[String]) -> Result<()> {
    let mut write = false;
    let mut date: Option<String> = None;
    let mut positionals: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--write" {
            write = true;
        } else if arg == "--date" {
            index += 1;
            let value = args.get(index).context("--date 缺少参数")?;
            date = Some(value.clone());
        } else if let Some(value) = arg.strip_prefix("--date=") {
            date = Some(value.to_string());
        } else if arg.starts_with("--") {
            bail!("未知参数: {arg}");
        } else {
            positionals.push(arg.as_str());
        }
        index += 1;
    }
    if positionals.len() > 1 {
        bail!("用法：cargo xtask release prepare [patch|minor|major|版本号] [--write] [--date YYYY-MM-DD]");
    }
    let mut files = BTreeMap::new();
    for file in VERSION_FILES {
        files.insert(file.to_string(), util::read_string(&root.join(file))?);
    }
    let requested = positionals.first().copied().unwrap_or("patch");
    let date = date.unwrap_or_else(default_date);
    let plan = plan_version(&files, requested, &date)?;
    if write {
        write_plan(root, &plan, &files)?;
    }
    let output = PlanOutput {
        current: &plan.current,
        version: &plan.version,
        branch: &plan.branch,
        written: write,
        files: VERSION_FILES,
        notes: &plan.notes,
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
