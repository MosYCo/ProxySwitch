use crate::download::{extract_tar_gz, pinned_release, verify_digest};
use crate::util;
use crate::ziputil::{extract_zip_entry, zip_entries};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoDependency {
    pub module: String,
    pub version: String,
    pub sum: String,
}

fn read_go_string(binary: &[u8], position: &mut usize) -> Result<String> {
    let mut length: u64 = 0;
    let mut shift: u32 = 0;
    loop {
        let byte = *binary
            .get(*position)
            .context("Unsupported Caddy Go build information")?;
        *position += 1;
        length = length
            .checked_add(
                ((byte & 127) as u64)
                    .checked_shl(shift)
                    .context("Go build info string too large")?,
            )
            .context("Go build info string too large")?;
        if byte & 128 == 0 {
            break;
        }
        shift += 7;
        if shift >= 64 {
            bail!("Unsupported Caddy Go build information");
        }
    }
    let length = usize::try_from(length).context("Go build info string too large")?;
    let end = position
        .checked_add(length)
        .context("Go build info string too large")?;
    let text = String::from_utf8_lossy(
        binary
            .get(*position..end)
            .context("Unsupported Caddy Go build information")?,
    )
    .into_owned();
    *position = end;
    Ok(text)
}

pub fn parse_build_info(binary: &[u8]) -> Result<Vec<GoDependency>> {
    let needle = b"\xff Go buildinf:";
    let offset = binary
        .windows(needle.len())
        .position(|window| window == needle)
        .context("Unsupported Caddy Go build information")?;
    if offset + 15 >= binary.len() || binary[offset + 15] & 2 == 0 {
        bail!("Unsupported Caddy Go build information");
    }
    let mut position = offset + 32;
    read_go_string(binary, &mut position)?;
    let module_text = read_go_string(binary, &mut position)?;
    let mut dependencies: Vec<GoDependency> = Vec::new();
    for line in module_text.split('\n') {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.first() == Some(&"dep") && parts.len() >= 4 {
            dependencies.push(GoDependency {
                module: parts[1].to_string(),
                version: parts[2].to_string(),
                sum: parts[3].to_string(),
            });
        } else if parts.first() == Some(&"=>") && parts.len() >= 4 {
            if let Some(last) = dependencies.last_mut() {
                last.module = parts[1].to_string();
                last.version = parts[2].to_string();
                last.sum = parts[3].to_string();
            }
        }
    }
    Ok(dependencies)
}

fn download_cached(client: &reqwest::blocking::Client, url: &str, path: &Path) -> Result<Vec<u8>> {
    if path.is_file() {
        return util::read_file(path);
    }
    let mut last_error: Option<anyhow::Error> = None;
    for _ in 0..3 {
        match util::http_get_bytes(client, url) {
            Ok(bytes) => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(path, &bytes).with_context(|| format!("无法写入 {}", path.display()))?;
                return Ok(bytes);
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("download failed")))
        .with_context(|| format!("Unable to obtain license sources: {url}"))
}

fn go_module_result(
    client: &reqwest::blocking::Client,
    dependency: &GoDependency,
    cache: &Path,
    legal_pattern: &Regex,
) -> Result<String> {
    let escape = |value: &str| {
        value.chars().fold(String::new(), |mut output, character| {
            if character.is_ascii_uppercase() {
                output.push('!');
                output.push(character.to_ascii_lowercase());
            } else {
                output.push(character);
            }
            output
        })
    };
    let url = format!(
        "https://proxy.golang.org/{}/@v/{}.zip",
        escape(&dependency.module),
        escape(&dependency.version)
    );
    let cache_path = cache.join(format!("{}.zip", util::sha256_hex(url.as_bytes())));
    let bytes = download_cached(client, &url, &cache_path)?;
    let files = zip_entries(&bytes)?;
    let mut list = String::new();
    for (name, data) in &files {
        list.push_str(&format!("{}  {name}\n", util::sha256_hex(data)));
    }
    let sum = format!("h1:{}", STANDARD.encode(Sha256::digest(list.as_bytes())));
    if sum != dependency.sum {
        bail!(
            "Go module source checksum mismatch: {}@{}",
            dependency.module,
            dependency.version
        );
    }
    let legal: Vec<&(String, Vec<u8>)> = files
        .iter()
        .filter(|(name, _)| legal_pattern.is_match(name))
        .collect();
    if legal.is_empty() {
        bail!(
            "No license files found: {}@{}",
            dependency.module,
            dependency.version
        );
    }
    let prefix = format!("{}@{}/", dependency.module, dependency.version);
    let mut output = format!(
        "\n{}\n{}@{}\nSource: {}\nGo source checksum: {}\n",
        "=".repeat(72),
        dependency.module,
        dependency.version,
        url,
        sum
    );
    for (name, data) in legal {
        let display = name.strip_prefix(&prefix).unwrap_or(name);
        output.push_str(&format!(
            "\n--- {display} ---\n{}\n",
            String::from_utf8_lossy(data).trim()
        ));
    }
    Ok(output)
}

pub fn collect_caddy_licenses(root: &Path) -> Result<()> {
    let release = pinned_release(root)?;
    let cache = root.join("artifacts/caddy-upstream");
    fs::create_dir_all(&cache)?;
    let client = util::http_client(120, "backswitch")?;
    let mut modules: BTreeMap<String, GoDependency> = BTreeMap::new();
    for target in release.targets.values() {
        let archive_path = cache.join(&target.archive);
        let url = format!(
            "https://github.com/caddyserver/caddy/releases/download/v{}/{}",
            release.version, target.archive
        );
        let archive = download_cached(&client, &url, &archive_path)?;
        verify_digest(&archive, &target.archive_sha512, "sha512")?;
        verify_digest(&archive, &target.archive_sha256, "sha256")?;
        let executable = if target.archive.ends_with(".zip") {
            extract_zip_entry(&archive, "caddy.exe")?
        } else {
            extract_tar_gz(&archive, "caddy")?
        };
        verify_digest(&executable, &target.binary_sha256, "sha256")?;
        for dependency in parse_build_info(&executable)? {
            let key = format!("{}@{}", dependency.module, dependency.version);
            if let Some(existing) = modules.get(&key) {
                if existing.sum != dependency.sum {
                    bail!("Conflicting Go module checksum: {key}");
                }
            } else {
                modules.insert(key, dependency);
            }
        }
    }
    let sorted: Vec<GoDependency> = modules.into_values().collect();
    let legal_pattern =
        Regex::new(r"(?i)(?:^|/)(?:licen[cs]e[^/]*|copying[^/]*|notice[^/]*|copyright[^/]*)$")?;
    let next = AtomicUsize::new(0);
    let completed = AtomicUsize::new(0);
    let failure: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let results: Mutex<Vec<Option<String>>> = Mutex::new(vec![None; sorted.len()]);
    let worker = || -> Result<()> {
        loop {
            if failure.lock().map(|guard| guard.is_some()).unwrap_or(true) {
                return Ok(());
            }
            let index = next.fetch_add(1, Ordering::SeqCst);
            if index >= sorted.len() {
                return Ok(());
            }
            match go_module_result(&client, &sorted[index], &cache, &legal_pattern) {
                Ok(result) => {
                    if let Ok(mut guard) = results.lock() {
                        guard[index] = Some(result);
                    }
                    let done = completed.fetch_add(1, Ordering::SeqCst) + 1;
                    if done % 10 == 0 {
                        println!("Caddy dependency licenses: {done}/{}", sorted.len());
                    }
                }
                Err(error) => {
                    if let Ok(mut guard) = failure.lock() {
                        if guard.is_none() {
                            *guard = Some(error);
                        }
                    }
                    return Ok(());
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let _ = worker();
            });
        }
    });
    if let Some(error) = failure.lock().ok().and_then(|mut guard| guard.take()) {
        return Err(error);
    }
    let results: Vec<String> = results
        .into_inner()
        .map_err(|_| anyhow::anyhow!("license worker panicked"))?
        .into_iter()
        .map(|result| result.unwrap_or_default())
        .collect();
    let manifest_hash =
        util::sha256_hex(&util::read_file(&root.join("scripts/caddy-release.json"))?);
    let notices = format!(
        "Caddy {} dependency notices\nRelease manifest SHA-256: {manifest_hash}\n\nGenerated from the Go module information in all four verified official binaries.\nModule archives are checked against the Go h1 checksums embedded in those binaries.\nThe following files retain the upstream license and copyright notices.\n{}",
        release.version,
        results.join("")
    );
    fs::write(root.join("licenses/CADDY_DEPENDENCIES.txt"), notices)
        .context("无法写入 licenses/CADDY_DEPENDENCIES.txt")?;
    println!("Wrote notices for {} Caddy Go modules", sorted.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_string(output: &mut Vec<u8>, value: &str) {
        let mut length = value.len() as u64;
        loop {
            let mut byte = (length & 127) as u8;
            length >>= 7;
            if length != 0 {
                byte |= 128;
            }
            output.push(byte);
            if length == 0 {
                break;
            }
        }
        output.extend_from_slice(value.as_bytes());
    }

    #[test]
    fn parses_go_build_info_and_replaced_dependencies() {
        let mut binary = vec![0u8; 32];
        binary[..b"\xff Go buildinf:".len()].copy_from_slice(b"\xff Go buildinf:");
        binary[15] = 2;
        write_string(&mut binary, "go1.24.0");
        write_string(
            &mut binary,
            "path\texample.com/app\nmod\texample.com/app\tv1.0.0\th1:self\ndep\texample.com/old\tv1.0.0\th1:old\n=>\texample.com/new\tv1.2.0\th1:new\n",
        );
        let dependencies = parse_build_info(&binary).unwrap();
        assert_eq!(
            dependencies,
            vec![GoDependency {
                module: "example.com/new".to_string(),
                version: "v1.2.0".to_string(),
                sum: "h1:new".to_string(),
            }]
        );
    }
}
