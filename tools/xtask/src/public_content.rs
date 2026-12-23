use crate::util;
use anyhow::{bail, Context, Result};
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

const FIXTURE_PATH: &str = "tests/fixtures/health-test.p12";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub rule: &'static str,
    pub line: usize,
}

fn token_rules() -> &'static [(&'static str, Regex)] {
    static RULES: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            (
                "private-key",
                Regex::new(r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |ENCRYPTED )?PRIVATE KEY-----")
                    .expect("valid private key regex"),
            ),
            (
                "github-token",
                Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,})\b")
                    .expect("valid GitHub token regex"),
            ),
            (
                "gitlab-token",
                Regex::new(r"\bglpat-[A-Za-z0-9_-]{20,}\b").expect("valid GitLab token regex"),
            ),
            (
                "aws-access-key",
                Regex::new(r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b").expect("valid AWS access key regex"),
            ),
            (
                "openai-token",
                Regex::new(r"\bsk-(?:proj-)?[A-Za-z0-9_-]{32,}\b")
                    .expect("valid OpenAI token regex"),
            ),
            (
                "slack-token",
                Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{24,}\b").expect("valid Slack token regex"),
            ),
            (
                "personal-path",
                Regex::new(r"[A-Z]:[\\/]+Users[\\/]+[A-Za-z0-9._-]+[\\/]")
                    .expect("valid personal path regex"),
            ),
        ]
    })
}

fn line_number(text: &str, byte_offset: usize) -> usize {
    text.as_bytes()[..byte_offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

pub fn inspect_public_file(path: &str, bytes: &[u8], fixture_hash: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    if path == FIXTURE_PATH {
        if util::sha256_hex(bytes) != fixture_hash.trim() {
            findings.push(Finding {
                rule: "changed-test-identity",
                line: 1,
            });
        }
        return findings;
    }
    let env_pattern = Regex::new(r"(?:^|/)\.env(?:\.|$)").expect("valid env regex");
    let private_extensions =
        Regex::new(r"(?i)\.(?:pem|key|pfx|p12|keystore|jks)$").expect("valid extension regex");
    let config_pattern = Regex::new(r"(?:^|/)config\.json$").expect("valid config regex");
    if (env_pattern.is_match(path) && !path.ends_with(".env.example"))
        || private_extensions.is_match(path)
        || config_pattern.is_match(path)
    {
        findings.push(Finding {
            rule: "private-file",
            line: 1,
        });
    }
    let image_pattern = Regex::new(r"(?i)\.(?:png|ico|icns)$").expect("valid image regex");
    if bytes.contains(&0) || image_pattern.is_match(path) {
        return findings;
    }
    let text = String::from_utf8_lossy(bytes);
    for (rule, regex) in token_rules() {
        for matched in regex.find_iter(&text) {
            findings.push(Finding {
                rule,
                line: line_number(&text, matched.start()),
            });
        }
    }
    findings
}

#[derive(Debug, Clone)]
pub struct PathFinding {
    pub path: String,
    pub object: Option<String>,
    pub rule: &'static str,
    pub line: usize,
}

#[derive(Debug, Default)]
pub struct ScanResult {
    pub current_paths: usize,
    pub historical_blobs: usize,
    pub findings: Vec<PathFinding>,
}

fn git_output(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .context("无法运行 git")?;
    if !output.status.success() {
        bail!(
            "git {} 失败：{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

pub fn scan_public_content(root: &Path, history: bool) -> Result<ScanResult> {
    let fixture_hash = util::read_string(&root.join("tests/fixtures/health-test.p12.sha256"))?;
    let listed = git_output(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for raw in listed.split(|byte| *byte == 0) {
        if raw.is_empty() {
            continue;
        }
        let path = String::from_utf8_lossy(raw).into_owned();
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    let mut result = ScanResult {
        current_paths: paths.len(),
        ..ScanResult::default()
    };
    for path in &paths {
        let full_path = root.join(path);
        if !full_path.exists() {
            continue;
        }
        let bytes =
            fs::read(&full_path).with_context(|| format!("无法读取 {}", full_path.display()))?;
        for finding in inspect_public_file(path, &bytes, &fixture_hash) {
            result.findings.push(PathFinding {
                path: path.clone(),
                object: None,
                rule: finding.rule,
                line: finding.line,
            });
        }
    }
    if history {
        let objects = git_output(root, &["rev-list", "--objects", "--all"])?;
        let text = String::from_utf8_lossy(&objects);
        for line in text.lines() {
            let Some(separator) = line.find(' ') else {
                continue;
            };
            let oid = &line[..separator];
            let path = &line[separator + 1..];
            let kind = git_output(root, &["cat-file", "-t", oid])?;
            if String::from_utf8_lossy(&kind).trim() != "blob" {
                continue;
            }
            result.historical_blobs += 1;
            let bytes = git_output(root, &["cat-file", "blob", oid])?;
            for finding in inspect_public_file(path, &bytes, &fixture_hash) {
                result.findings.push(PathFinding {
                    path: path.to_string(),
                    object: Some(oid.chars().take(12).collect()),
                    rule: finding.rule,
                    line: finding.line,
                });
            }
        }
    }
    Ok(result)
}

pub fn check_public_cli(root: &Path, args: &[String]) -> Result<bool> {
    let history = args.iter().any(|arg| arg == "--history");
    let result = scan_public_content(root, history)?;
    if result.findings.is_empty() {
        println!(
            "Public-content checks passed: {} current paths, {} historical blobs. This is a pattern scan, not a guarantee that all sensitive data is absent.",
            result.current_paths, result.historical_blobs
        );
        Ok(true)
    } else {
        for finding in &result.findings {
            let object = finding
                .object
                .as_ref()
                .map(|object| format!(" (Git object {object})"))
                .unwrap_or_default();
            eprintln!(
                "{}:{} {}{}",
                finding.path, finding.line, finding.rule, object
            );
        }
        Ok(false)
    }
}
