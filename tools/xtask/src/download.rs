use crate::util;
use crate::ziputil;
use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const BASE_URL: &str = "https://github.com/caddyserver/caddy/releases/download";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CaddyTarget {
    pub archive: String,
    pub binary: String,
    pub archive_sha256: String,
    pub archive_sha512: String,
    pub binary_sha256: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PinnedRelease {
    pub version: String,
    #[serde(default)]
    pub checksums_url: Option<String>,
    pub targets: BTreeMap<String, CaddyTarget>,
}

pub type Fetcher<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>>;

pub fn detect_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux"),
        ("macos", "aarch64") => Some("macos-arm"),
        ("macos", "x86_64") => Some("macos-intel"),
        ("windows", "x86_64") => Some("windows"),
        _ => None,
    }
}

pub fn pinned_release(root: &Path) -> Result<PinnedRelease> {
    let path = root.join("scripts/caddy-release.json");
    let contents = util::read_string(&path)?;
    serde_json::from_str(&contents).with_context(|| format!("无法解析 {}", path.display()))
}

pub fn verify_digest(bytes: &[u8], expected: &str, algorithm: &str) -> Result<()> {
    let actual = match algorithm {
        "sha256" => util::sha256_hex(bytes),
        "sha512" => util::sha512_hex(bytes),
        _ => bail!("Unsupported checksum algorithm: {algorithm}"),
    };
    if !actual.eq_ignore_ascii_case(expected) {
        bail!("Caddy {} checksum mismatch", algorithm.to_uppercase());
    }
    Ok(())
}

pub fn extract_tar_gz(bytes: &[u8], target_name: &str) -> Result<Vec<u8>> {
    let mut decoder = GzDecoder::new(bytes);
    let mut tar = Vec::new();
    decoder
        .read_to_end(&mut tar)
        .context("无法解压 Caddy tar.gz 归档")?;
    let mut offset = 0usize;
    while offset + 512 <= tar.len() {
        let header = &tar[offset..offset + 512];
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let name_end = header[..100]
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(100);
        let name = String::from_utf8_lossy(&header[..name_end]);
        let size_end = header[124..136]
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(12);
        let size_text = String::from_utf8_lossy(&header[124..124 + size_end]);
        let size = u64::from_str_radix(size_text.trim(), 8).unwrap_or(0);
        let kind = header[156];
        if (kind == b'0' || kind == 0) && name.ends_with(target_name) {
            let start = offset + 512;
            let size = usize::try_from(size).context("Caddy archive entry too large")?;
            let end = start
                .checked_add(size)
                .context("Caddy archive entry size overflow")?;
            if end > tar.len() {
                bail!("File \"{target_name}\" is truncated in tar.gz archive");
            }
            return Ok(tar[start..end].to_vec());
        }
        let padded = size
            .checked_add(511)
            .context("Caddy archive entry size overflow")?
            / 512
            * 512;
        let padded = usize::try_from(padded).context("Caddy archive entry too large")?;
        offset = offset
            .checked_add(512)
            .and_then(|value| value.checked_add(padded))
            .context("Caddy archive offset overflow")?;
    }
    bail!("File \"{target_name}\" not found in tar.gz archive")
}

fn safe_filename(name: &str) -> bool {
    !name.is_empty()
        && Path::new(name).file_name().and_then(|value| value.to_str()) == Some(name)
        && !name.contains(['/', '\\'])
}

fn valid_release_version(version: &str) -> bool {
    Regex::new(r"^\d+\.\d+\.\d+$")
        .map(|regex| regex.is_match(version))
        .unwrap_or(false)
}

pub fn ensure_caddy(
    platform: &str,
    release: &PinnedRelease,
    directory: &Path,
    fetcher: Fetcher<'_>,
) -> Result<PathBuf> {
    let target = release
        .targets
        .get(platform)
        .with_context(|| format!("Unknown or unsupported platform: {platform}"))?;
    if !valid_release_version(&release.version)
        || !safe_filename(&target.binary)
        || !safe_filename(&target.archive)
    {
        bail!("Invalid pinned Caddy release");
    }

    let target_path = directory.join(&target.binary);
    if target_path.is_file() {
        let cached = fs::read(&target_path)
            .with_context(|| format!("无法读取 Caddy 缓存 {}", target_path.display()))?;
        if verify_digest(&cached, &target.binary_sha256, "sha256").is_ok() {
            println!(
                "Verified cached Caddy {}: {}",
                release.version, target.binary
            );
            return Ok(target_path);
        }
        println!("Replacing an unverified Caddy cache: {}", target.binary);
    }

    fs::create_dir_all(directory)
        .with_context(|| format!("无法创建目录 {}", directory.display()))?;
    let work = tempfile::Builder::new()
        .prefix(".caddy-")
        .tempdir_in(directory)
        .with_context(|| format!("无法创建临时目录于 {}", directory.display()))?;
    let archive_path = work.path().join("archive");
    let executable_path = work.path().join("executable");

    let url = format!("{BASE_URL}/v{}/{}", release.version, target.archive);
    let archive = fetcher(&url)?;
    verify_digest(&archive, &target.archive_sha512, "sha512")?;
    verify_digest(&archive, &target.archive_sha256, "sha256")?;
    fs::write(&archive_path, &archive)
        .with_context(|| format!("无法写入 {}", archive_path.display()))?;
    let executable = if target.archive.ends_with(".zip") {
        ziputil::extract_zip_entry(&archive, "caddy.exe")?
    } else {
        extract_tar_gz(&archive, "caddy")?
    };
    verify_digest(&executable, &target.binary_sha256, "sha256")?;
    fs::write(&executable_path, &executable)
        .with_context(|| format!("无法写入 {}", executable_path.display()))?;
    util::set_executable(&executable_path)?;
    fs::rename(&executable_path, &target_path)
        .with_context(|| format!("无法安装 Caddy 到 {}", target_path.display()))?;
    println!(
        "Verified and installed Caddy {}: {}",
        release.version, target.binary
    );
    Ok(target_path)
}

pub fn download_caddy_cli(root: &Path, args: &[String]) -> Result<()> {
    let arg_version = args.first().map(String::as_str).unwrap_or("");
    let arg_platform = args.get(1).map(String::as_str).unwrap_or("");
    let release = pinned_release(root)?;
    if !arg_version.is_empty() && arg_version.trim_start_matches('v') != release.version {
        bail!(
            "This source tree pins Caddy {}; update scripts/caddy-release.json and third-party notices before changing versions",
            release.version
        );
    }
    let platforms: Vec<String> = if !arg_platform.is_empty() {
        if arg_platform == "all" {
            release.targets.keys().cloned().collect()
        } else {
            vec![arg_platform.to_string()]
        }
    } else {
        vec![detect_platform().unwrap_or("unknown").to_string()]
    };
    let directory = root.join("binaries");
    let client = util::http_client(120, "backswitch")?;
    let fetch = |url: &str| -> Result<Vec<u8>> {
        let response = client
            .get(url)
            .send()
            .with_context(|| format!("无法请求 {url}"))?;
        let status = response.status();
        if !status.is_success() {
            bail!("HTTP {status} downloading {url}");
        }
        Ok(response.bytes()?.to_vec())
    };
    for platform in platforms {
        ensure_caddy(&platform, &release, &directory, &fetch)?;
    }
    println!("\nAll done! Binaries in: {}", directory.display());
    Ok(())
}
