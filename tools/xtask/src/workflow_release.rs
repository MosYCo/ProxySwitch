use crate::util;
use anyhow::{bail, Context, Result};
use reqwest::blocking::Client;
use reqwest::Method;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::time::Duration;

fn required_env(name: &str) -> Result<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .with_context(|| format!("缺少环境变量 {name}"))
}

fn repository() -> Result<String> {
    required_env("GITHUB_REPOSITORY")
}

fn token() -> Result<String> {
    if let Ok(value) = std::env::var("GH_TOKEN") {
        if !value.is_empty() {
            return Ok(value);
        }
    }
    required_env("GITHUB_TOKEN")
}

fn client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("BackSwitch-release")
        .build()
        .context("无法创建 GitHub API 客户端")
}

fn request(
    client: &Client,
    token: &str,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<(u16, Value)> {
    let url = format!("https://api.github.com{path}");
    let mut request = client
        .request(method, &url)
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(body) = body {
        request = request
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(body)?);
    }
    let response = request.send()?;
    let status = response.status().as_u16();
    let text = response.text().unwrap_or_default();
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    Ok((status, value))
}

pub fn validate_release_draft(status: u16, release: &Value) -> Result<()> {
    if status == 404 {
        return Ok(());
    }
    if !(200..300).contains(&status) {
        bail!("Cannot check existing release ({status})");
    }
    if release.get("draft").and_then(Value::as_bool) != Some(true) {
        bail!("This version is already public; publish a new version instead of replacing it");
    }
    Ok(())
}

pub fn validate_published_assets(assets: &[Value], directory: &Path) -> Result<()> {
    let names: Vec<String> = fs::read_dir(directory)
        .with_context(|| format!("无法读取目录 {}", directory.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    if assets.len() != names.len() {
        bail!("Release upload is incomplete; leaving the release as a draft");
    }
    for name in names {
        let asset = assets
            .iter()
            .find(|asset| asset.get("name").and_then(Value::as_str) == Some(name.as_str()));
        let bytes = util::read_file(&directory.join(&name))?;
        let digest = format!("sha256:{}", util::sha256_hex(&bytes));
        let state_ok = asset
            .and_then(|asset| asset.get("state"))
            .and_then(Value::as_str)
            == Some("uploaded");
        let size_ok = asset
            .and_then(|asset| asset.get("size"))
            .and_then(Value::as_u64)
            == Some(bytes.len() as u64);
        let digest_ok = match asset.and_then(|asset| asset.get("digest")) {
            Some(Value::String(existing)) if !existing.is_empty() => existing == &digest,
            _ => true,
        };
        if !state_ok || !size_ok || !digest_ok {
            bail!("Invalid uploaded release asset: {name}");
        }
    }
    Ok(())
}

pub fn check_existing_release(tag: &str) -> Result<()> {
    let repo = repository()?;
    let token = token()?;
    let client = client()?;
    let path = format!("/repos/{repo}/releases/tags/{tag}");
    let (status, release) = request(&client, &token, Method::GET, &path, None)?;
    validate_release_draft(status, &release)
}

pub fn verify_and_publish_release(release_id: &str, directory: &Path) -> Result<()> {
    if release_id.is_empty() || !release_id.bytes().all(|byte| byte.is_ascii_digit()) {
        bail!("需要有效的 release id");
    }
    let repo = repository()?;
    let token = token()?;
    let client = client()?;
    let assets_path = format!("/repos/{repo}/releases/{release_id}/assets?per_page=100");
    let (status, response) = request(&client, &token, Method::GET, &assets_path, None)?;
    if !(200..300).contains(&status) {
        bail!("Cannot verify release assets ({status})");
    }
    let assets = response
        .as_array()
        .context("Cannot verify release assets")?;
    validate_published_assets(assets, directory)?;
    let publish_path = format!("/repos/{repo}/releases/{release_id}");
    let body = serde_json::json!({
        "draft": false,
        "prerelease": false,
        "make_latest": "true",
    });
    let (status, _) = request(&client, &token, Method::PATCH, &publish_path, Some(&body))?;
    if !(200..300).contains(&status) {
        bail!("Cannot publish completed release ({status})");
    }
    println!("All installers, signed updates and latest.json verified; release published.");
    Ok(())
}
