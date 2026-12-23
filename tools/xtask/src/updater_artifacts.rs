use crate::ci_metadata::BuildTarget;
use crate::release_artifacts::public_release_name;
use crate::release_notes::Release;
use crate::util;
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const PRODUCT_NAME: &str = "BackSwitch";
pub const UPDATER_PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEVBMjIzNjYxQzREMDMwRkYKUldUL01OREVZVFl5Nm1ManJLeG5VanBOUlBKUWxtNjFiYUlHUU9UcUNMaTBjY2ZvMWNFY3VCcCsK";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformEntry {
    pub signature: String,
    pub url: String,
}

fn invalid_signature() -> anyhow::Error {
    anyhow!("Invalid updater signature or signing key")
}

fn decode_text(encoded: &str) -> Result<String> {
    let bytes = STANDARD
        .decode(encoded.trim())
        .map_err(|_| invalid_signature())?;
    String::from_utf8(bytes).map_err(|_| invalid_signature())
}

pub fn verify_update_signature(
    bytes: &[u8],
    encoded_signature: &str,
    encoded_public_key: &str,
) -> Result<()> {
    let public_text = decode_text(encoded_public_key)?;
    let public_lines: Vec<&str> = public_text.trim().lines().collect();
    let public_inner = public_lines.get(1).copied().unwrap_or("");
    let key = STANDARD
        .decode(public_inner)
        .map_err(|_| invalid_signature())?;

    let signature_text = decode_text(encoded_signature)?;
    let signature_trimmed = signature_text.trim();
    let lines: Vec<&str> = signature_trimmed.lines().collect();
    let signature_bytes = STANDARD
        .decode(lines.get(1).copied().unwrap_or(""))
        .map_err(|_| invalid_signature())?;
    let global_signature = STANDARD
        .decode(lines.get(3).copied().unwrap_or(""))
        .map_err(|_| invalid_signature())?;
    let trusted_line = lines.get(2).copied().unwrap_or("");

    if key.len() != 42
        || key.get(0..2) != Some(&b"Ed"[..])
        || signature_bytes.len() != 74
        || global_signature.len() != 64
        || signature_bytes.get(2..10) != key.get(2..10)
        || !trusted_line.starts_with("trusted comment: ")
    {
        return Err(invalid_signature());
    }
    let algorithm = &signature_bytes[0..2];
    if algorithm != b"ED" && algorithm != b"Ed" {
        bail!("Unsupported updater signature algorithm");
    }

    let mut public_key_bytes = [0u8; 32];
    public_key_bytes.copy_from_slice(&key[10..42]);
    let verifying_key =
        VerifyingKey::from_bytes(&public_key_bytes).map_err(|_| invalid_signature())?;
    let message: Vec<u8> = if algorithm == b"ED" {
        Blake2b512::digest(bytes).to_vec()
    } else {
        bytes.to_vec()
    };
    let signature =
        Signature::from_slice(&signature_bytes[10..74]).map_err(|_| invalid_signature())?;
    verifying_key
        .verify(&message, &signature)
        .map_err(|_| anyhow!("Updater signature verification failed"))?;

    let trusted_comment = trusted_line
        .strip_prefix("trusted comment: ")
        .ok_or_else(invalid_signature)?;
    let mut global_message = Vec::with_capacity(64 + trusted_comment.len());
    global_message.extend_from_slice(&signature_bytes[10..74]);
    global_message.extend_from_slice(trusted_comment.as_bytes());
    let global_signature =
        Signature::from_slice(&global_signature).map_err(|_| invalid_signature())?;
    verifying_key
        .verify(&global_message, &global_signature)
        .map_err(|_| anyhow!("Updater signature verification failed"))?;
    Ok(())
}

pub fn mac_update_name(version: &str, target: &BuildTarget) -> Result<String> {
    mac_update_name_for(version, target, PRODUCT_NAME)
}

pub fn mac_update_name_for(
    version: &str,
    target: &BuildTarget,
    product_name: &str,
) -> Result<String> {
    let arch = target
        .target
        .split('-')
        .next()
        .context("Invalid macOS target")?;
    public_release_name(&format!("{product_name}_{version}_{arch}.app.tar.gz"))
}

pub fn collect_mac_update(
    bundle_directory: &Path,
    started_at: SystemTime,
    product_name: &str,
) -> Result<PathBuf> {
    let directory = bundle_directory.join("macos");
    let expected = format!("{product_name}.app.tar.gz");
    let entries: Vec<String> = fs::read_dir(&directory)
        .with_context(|| format!("无法读取目录 {}", directory.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    let threshold = started_at
        .checked_sub(Duration::from_secs(2))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let archive = directory.join(&expected);
    if !entries.iter().any(|name| name == &expected)
        || fs::metadata(&archive)?.modified()? < threshold
    {
        bail!("Missing fresh macOS updater archive");
    }
    let signature = directory.join(format!("{expected}.sig"));
    if !signature.is_file() || fs::metadata(&signature)?.modified()? < threshold {
        bail!("Missing fresh macOS updater signature");
    }
    Ok(archive)
}

fn unique_updater(names: &[String], extension: &str, target_id: &str) -> Result<String> {
    let lower_extension = extension.to_ascii_lowercase();
    let matches: Vec<&String> = names
        .iter()
        .filter(|name| name.to_ascii_lowercase().ends_with(&lower_extension))
        .collect();
    if matches.len() != 1 {
        bail!("Expected one updater {extension} for {target_id}");
    }
    let name = matches[0].clone();
    if !names.iter().any(|item| item == &format!("{name}.sig")) {
        bail!("Missing updater signature: {name}");
    }
    Ok(name)
}

pub fn updater_entries(
    names: &[String],
    target: &BuildTarget,
    version: &str,
) -> Result<Vec<(String, String)>> {
    let unique = |extension: &str| unique_updater(names, extension, &target.id);
    if target.platform == "windows" {
        let nsis = if target.bundles.iter().any(|bundle| bundle == "nsis") {
            Some(unique(".exe")?)
        } else {
            None
        };
        let msi = if target.bundles.iter().any(|bundle| bundle == "msi") {
            Some(unique(".msi")?)
        } else {
            None
        };
        let base = match (&nsis, &msi) {
            (Some(name), _) => name.clone(),
            (_, Some(name)) => name.clone(),
            _ => bail!("Missing updater installer for {}", target.id),
        };
        let mut entries = vec![("windows-x86_64".to_string(), base)];
        if let Some(name) = nsis {
            entries.push(("windows-x86_64-nsis".to_string(), name));
        }
        if let Some(name) = msi {
            entries.push(("windows-x86_64-msi".to_string(), name));
        }
        return Ok(entries);
    }
    if target.platform == "linux" {
        if !target.bundles.iter().any(|bundle| bundle == "appimage") {
            return Ok(Vec::new());
        }
        let appimage = unique(".appimage")?;
        return Ok(vec![
            ("linux-x86_64".to_string(), appimage.clone()),
            ("linux-x86_64-appimage".to_string(), appimage),
        ]);
    }
    let name = unique(".app.tar.gz")?;
    if name != mac_update_name(version, target)? {
        bail!("Unexpected macOS updater archive: {name}");
    }
    let arch = target
        .target
        .split('-')
        .next()
        .context("Invalid macOS target")?;
    Ok(vec![(format!("darwin-{arch}"), name)])
}

pub fn create_update_platforms(
    directory: &Path,
    names: &[String],
    target: &BuildTarget,
    version: &str,
    public_key: &str,
) -> Result<BTreeMap<String, PlatformEntry>> {
    let entries = updater_entries(names, target, version)?;
    let mut payloads: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for (_, file) in &entries {
        if seen.insert(file.clone()) {
            payloads.push(file.clone());
        }
    }
    let mut platforms = BTreeMap::new();
    for name in &payloads {
        let signature = util::read_string(&directory.join(format!("{name}.sig")))?;
        let signature = signature.trim().to_string();
        let bytes = util::read_file(&directory.join(name))?;
        verify_update_signature(&bytes, &signature, public_key)?;
        let url_name = public_release_name(name)?;
        for (key, file) in &entries {
            if file == name {
                platforms.insert(
                    key.clone(),
                    PlatformEntry {
                        signature: signature.clone(),
                        url: format!(
                            "https://github.com/MosYCo/ProxySwitch/releases/download/v{version}/{url_name}"
                        ),
                    },
                );
            }
        }
    }
    let expected_signatures: HashSet<String> =
        payloads.iter().map(|name| format!("{name}.sig")).collect();
    if names
        .iter()
        .any(|name| name.ends_with(".sig") && !expected_signatures.contains(name))
    {
        bail!("Unexpected updater signature");
    }
    Ok(platforms)
}

pub fn update_manifest(release: &Release, platforms: BTreeMap<String, PlatformEntry>) -> Value {
    json!({
        "version": release.version,
        "notes": release.markdown,
        "pub_date": format!("{}T00:00:00Z", release.date),
        "platforms": platforms,
    })
}
