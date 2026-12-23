use crate::util;
use anyhow::{bail, Context, Result};
use chrono::NaiveDate;
use regex::Regex;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub date: String,
    pub markdown: String,
}

#[derive(Debug, Clone)]
struct Heading {
    start: usize,
    end: usize,
    version: String,
    date: String,
}

fn headings(changelog: &str) -> Result<Vec<Heading>> {
    let regex = Regex::new(r"(?m)^## \[([^\]]+)\] - (\d{4}-\d{2}-\d{2})[ \t\r]*$")?;
    Ok(regex
        .captures_iter(changelog)
        .map(|captures| {
            let whole = captures.get(0).expect("capture 0 exists");
            Heading {
                start: whole.start(),
                end: whole.end(),
                version: captures[1].to_string(),
                date: captures[2].to_string(),
            }
        })
        .collect())
}

fn valid_iso_date(date: &str) -> bool {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map(|parsed| parsed.format("%Y-%m-%d").to_string() == date)
        .unwrap_or(false)
}

pub fn extract_release(changelog: &str, version: &str) -> Result<Release> {
    extract_release_named(changelog, version, "BackSwitch")
}

pub fn extract_release_named(
    changelog: &str,
    version: &str,
    product_name: &str,
) -> Result<Release> {
    let all = headings(changelog)?;
    let matches: Vec<&Heading> = all
        .iter()
        .filter(|heading| heading.version == version)
        .collect();
    if matches.len() != 1 {
        bail!("请在 CHANGELOG.md 中为 {version} 添加唯一的「## [{version}] - YYYY-MM-DD」更新日志");
    }
    let heading = matches[0];
    let first = all.first().context("CHANGELOG.md 中没有版本记录")?;
    if first.start != heading.start {
        bail!("当前版本的更新日志必须位于 CHANGELOG.md 最前面");
    }
    let next = all.iter().find(|item| item.start > heading.start);
    let body =
        changelog[heading.end..next.map(|item| item.start).unwrap_or(changelog.len())].trim();
    let bullet = Regex::new(r"(?m)^[-*] \S.+$")?;
    let unfinished = Regex::new(r"(?i)待补充|TODO|TBD")?;
    if !bullet.is_match(body) || unfinished.is_match(body) {
        bail!("{version} 的更新日志尚未完成，请描述本次实际变更");
    }
    if !valid_iso_date(&heading.date) {
        bail!("更新日志日期无效");
    }
    Ok(Release {
        version: version.to_string(),
        date: heading.date.clone(),
        markdown: format!(
            "# {product_name} {version}\n\n发布日期：{}\n\n{body}\n",
            heading.date
        ),
    })
}

fn cargo_package_version(cargo_toml: &str) -> Option<String> {
    let mut in_package = false;
    for raw_line in cargo_toml.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            if in_package {
                break;
            }
            if trimmed.trim() == "[package]" {
                in_package = true;
            }
            continue;
        }
        if !in_package {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("version") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let Some(value) = value.strip_prefix('"') else {
            continue;
        };
        let end = value.find('"')?;
        return Some(value[..end].to_string());
    }
    None
}

fn cargo_lock_version(cargo_lock: &str) -> Option<String> {
    let regex =
        Regex::new(r#"(?s)\[\[package\]\]\r?\nname = "backswitch"\r?\nversion = "([^"]+)""#)
            .ok()?;
    regex
        .captures(cargo_lock)
        .map(|captures| captures[1].to_string())
}

pub fn validate_versions(cargo_toml: &str, cargo_lock: &str) -> Result<String> {
    let version =
        cargo_package_version(cargo_toml).context("Cargo.toml 中缺少 [package] version")?;
    if !Regex::new(r"^\d+\.\d+\.\d+$")?.is_match(&version) {
        bail!("发布版本须为 major.minor.patch 格式");
    }
    let lock_version = cargo_lock_version(cargo_lock);
    if Some(version.clone()) != lock_version {
        bail!("Cargo.toml、Cargo.lock 的应用版本必须一致");
    }
    Ok(version)
}

pub fn validate_release_tag(tag: &str, version: &str) -> Result<()> {
    let expected = format!("v{version}");
    if tag != expected {
        bail!("发布标签 {tag} 与应用版本 {version} 不一致，应使用 {expected}");
    }
    Ok(())
}

pub fn prepare_release(root: &Path, tag: Option<&str>) -> Result<Release> {
    let cargo_toml = util::read_string(&root.join("Cargo.toml"))?;
    let cargo_lock = util::read_string(&root.join("Cargo.lock"))?;
    let changelog = util::read_string(&root.join("CHANGELOG.md"))?;
    let version = validate_versions(&cargo_toml, &cargo_lock)?;
    if let Some(tag) = tag {
        validate_release_tag(tag, &version)?;
    }
    let release = extract_release(&changelog, &version)?;
    let directory = root.join("docs/releases");
    fs::create_dir_all(&directory)
        .with_context(|| format!("无法创建目录 {}", directory.display()))?;
    fs::write(directory.join(format!("{}.md", version)), &release.markdown)?;
    fs::write(directory.join("RELEASE_NOTES.md"), &release.markdown)?;
    Ok(release)
}

pub fn release_notes_cli(root: &Path, args: &[String]) -> Result<()> {
    let mut tag: Option<&str> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--tag" {
            index += 1;
            let value = args.get(index).context("--tag 需要指定版本标签")?;
            tag = Some(value);
        } else if let Some(value) = arg.strip_prefix("--tag=") {
            if value.is_empty() {
                bail!("--tag 需要指定版本标签");
            }
            tag = Some(value);
        } else {
            bail!("未知参数: {arg}");
        }
        index += 1;
    }
    let release = prepare_release(root, tag)?;
    println!(
        "已校验版本与更新日志：v{}（{}）",
        release.version, release.date
    );
    Ok(())
}
