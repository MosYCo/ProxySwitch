use std::collections::HashMap;
use std::process::Command;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::AppState;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const RELEASE_PAGE: &str = "https://github.com/MosYCo/ProxySwitch/releases/latest";
const UPDATE_MANIFEST: &str =
    "https://github.com/MosYCo/ProxySwitch/releases/latest/download/latest.json";
const UPDATER_PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEVBMjIzNjYxQzREMDMwRkYKUldUL01OREVZVFl5Nm1ManJLeG5VanBOUlBKUWxtNjFiYUlHUU9UcUNMaTBjY2ZvMWNFY3VCcCsK";

#[derive(Default)]
pub struct UpdateState {
    inner: Mutex<PendingUpdate>,
}

#[derive(Default)]
struct PendingUpdate {
    update: Option<PendingRelease>,
    bytes: Option<Vec<u8>>,
}

#[derive(Clone)]
struct PendingRelease {
    metadata: UpdateMetadata,
    url: String,
    signature: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdaterStatus {
    pub current_version: &'static str,
    pub check_supported: bool,
    pub install_supported: bool,
    pub reason: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateMetadata {
    pub version: String,
    pub notes: String,
    pub published_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Default)]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct LatestManifest {
    version: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    platforms: HashMap<String, PlatformAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct PlatformAsset {
    signature: String,
    url: String,
}

fn install_supported() -> bool {
    !cfg!(debug_assertions)
        && (cfg!(any(windows, target_os = "macos"))
            || (cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some()))
}

pub fn get_updater_status() -> UpdaterStatus {
    UpdaterStatus {
        current_version: env!("CARGO_PKG_VERSION"),
        check_supported: !cfg!(debug_assertions),
        install_supported: install_supported(),
        reason: if cfg!(debug_assertions) {
            Some("开发模式不检查或安装更新，请使用正式安装版。")
        } else if !install_supported() {
            Some("当前安装格式需手动更新，请从发布页下载对应安装包。AppImage 支持应用内更新。")
        } else {
            None
        },
    }
}

fn platform_keys() -> Vec<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => vec!["windows-x86_64-nsis", "windows-x86_64"],
        ("windows", "aarch64") => vec!["windows-aarch64-nsis", "windows-aarch64"],
        ("macos", "aarch64") => vec!["darwin-aarch64"],
        ("macos", "x86_64") => vec!["darwin-x86_64"],
        ("linux", "x86_64") => vec!["linux-x86_64-appimage", "linux-x86_64"],
        ("linux", "aarch64") => vec!["linux-aarch64-appimage", "linux-aarch64"],
        _ => Vec::new(),
    }
}

fn require_update_url(url: &url::Url, version: &str) -> Result<(), String> {
    let expected_prefix = format!("/MosYCo/ProxySwitch/releases/download/v{}/", version);
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || !url.path().starts_with(&expected_prefix)
        || url.username() != ""
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err("更新下载地址不属于本项目的 GitHub Release".into());
    }
    Ok(())
}

fn parse_version(value: &str) -> Option<(u64, u64, u64)> {
    let value = value.trim().trim_start_matches('v');
    let mut parts = value.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

pub async fn check_app_update(
    updater: &UpdateState,
    state: &AppState,
) -> Result<Option<UpdateMetadata>, String> {
    if !get_updater_status().check_supported {
        return Err("请在正式安装版中检查更新".into());
    }
    let mut pending = updater.inner.try_lock().map_err(|_| "更新操作正在进行中")?;
    // Do not discard a verified download if a background timer fires later.
    if pending.bytes.is_some() {
        return Ok(pending
            .update
            .as_ref()
            .map(|update| update.metadata.clone()));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(format!("BackSwitch/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(UPDATE_MANIFEST)
        .send()
        .await
        .map_err(|error| {
            state
                .logger
                .warn("system", &format!("检查应用更新失败: {}", error));
            format!(
                "无法获取更新信息，请检查 GitHub 连接或稍后重试。当前 Release 也可能尚未提供更新清单。详情：{}",
                error
            )
        })?;
    if !response.status().is_success() {
        let message = format!("更新清单返回 HTTP {}", response.status());
        state
            .logger
            .warn("system", &format!("检查应用更新失败: {}", message));
        return Err(message);
    }
    let manifest: LatestManifest = response.json().await.map_err(|error| {
        state
            .logger
            .warn("system", &format!("检查应用更新失败: {}", error));
        format!("更新清单格式无效：{}", error)
    })?;
    let current = env!("CARGO_PKG_VERSION");
    if !is_newer(&manifest.version, current) {
        pending.update = None;
        pending.bytes = None;
        return Ok(None);
    }
    let keys = platform_keys();
    let asset = keys
        .iter()
        .find_map(|key| manifest.platforms.get(*key))
        .ok_or_else(|| "更新清单未提供当前平台的安装包".to_string())?;
    let url: url::Url = asset
        .url
        .parse()
        .map_err(|_| "更新下载地址格式无效".to_string())?;
    require_update_url(&url, &manifest.version)?;
    let metadata = UpdateMetadata {
        version: manifest.version.clone(),
        notes: manifest.notes,
        published_at: manifest.pub_date,
    };
    if pending
        .update
        .as_ref()
        .map(|previous| previous.metadata.version.as_str())
        != Some(metadata.version.as_str())
    {
        state
            .logger
            .info("system", &format!("发现新版本 v{}", metadata.version));
    }
    pending.update = Some(PendingRelease {
        metadata: metadata.clone(),
        url: url.to_string(),
        signature: asset.signature.clone(),
    });
    Ok(Some(metadata))
}

pub async fn download_app_update(
    updater: &UpdateState,
    state: &AppState,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<(), String> {
    if !install_supported() {
        return Err("当前运行模式或安装格式不支持应用内更新".into());
    }
    let mut pending = updater.inner.try_lock().map_err(|_| "更新操作正在进行中")?;
    let update = pending.update.clone().ok_or("请先检查更新")?;
    if pending.bytes.is_some() {
        return Ok(());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15 * 60))
        .user_agent(format!("BackSwitch/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(&update.url)
        .send()
        .await
        .map_err(|error| format!("下载更新失败: {}", error))?;
    if !response.status().is_success() {
        return Err(format!("下载更新失败: HTTP {}", response.status()));
    }
    let total = response.content_length();
    let mut bytes = Vec::new();
    let mut downloaded: u64 = 0;
    let mut last_sent = Instant::now() - Duration::from_secs(1);
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|error| format!("下载更新失败: {}", error))?;
        let Some(chunk) = chunk else {
            break;
        };
        downloaded += chunk.len() as u64;
        bytes.extend_from_slice(&chunk);
        if last_sent.elapsed() >= Duration::from_millis(100) || Some(downloaded) == total {
            on_progress(DownloadProgress { downloaded, total });
            last_sent = Instant::now();
        }
    }
    on_progress(DownloadProgress {
        downloaded: bytes.len() as u64,
        total: Some(bytes.len() as u64),
    });
    verify_update_signature(&bytes, &update.signature, UPDATER_PUBLIC_KEY).map_err(|error| {
        let message = format!("下载或签名校验失败，未安装更新，可重试。详情：{}", error);
        message
    })?;
    pending.bytes = Some(bytes);
    state
        .logger
        .info("system", "应用更新已下载并通过签名校验，等待确认安装");
    Ok(())
}

pub async fn install_app_update(
    state: std::sync::Arc<AppState>,
    updater: &UpdateState,
) -> Result<(), String> {
    if !install_supported() {
        return Err("当前运行模式或安装格式不支持应用内更新".into());
    }
    let (metadata, url, bytes) = {
        let pending = updater.inner.try_lock().map_err(|_| "更新操作正在进行中")?;
        let update = pending.update.as_ref().ok_or("请先检查更新")?;
        let bytes = pending.bytes.as_ref().ok_or("请先下载并校验更新")?.clone();
        (update.metadata.clone(), update.url.clone(), bytes)
    };
    let _operation = state.config_operation.lock().await;
    {
        let store = state.store.read().await;
        store
            .create_backup(store.get_config().settings.backup.max_backups)
            .map_err(|error| format!("更新前备份失败，未开始安装: {}", error))?;
    }
    state.cancel_workspace_runs().await;
    state
        .dev_runtime
        .stop_all()
        .await
        .map_err(|error| format!("停止托管的开发任务失败，未开始安装: {}", error))?;
    state
        .dev_docker
        .shutdown_owned()
        .map_err(|error| format!("停止托管的 Docker / Nginx 资源失败，未开始安装: {}", error))?;
    let was_running = state.caddy_manager.read().await.is_running();
    state
        .caddy_manager
        .write()
        .await
        .stop()
        .await
        .map_err(|error| format!("停止托管代理失败，未开始安装: {}", error))?;
    state.logger.info(
        "system",
        &format!("正在安装 v{}，应用即将重启", metadata.version),
    );
    if let Err(error) = install_downloaded(&url, &bytes) {
        let recovery = if was_running {
            crate::service::start_managed_caddy(&state).await.err()
        } else {
            None
        };
        let message = format!(
            "更新安装失败: {}{}",
            error,
            recovery
                .map(|error| format!("；恢复代理失败: {}", error))
                .unwrap_or_default()
        );
        state.logger.error("system", &message);
        return Err(message);
    }
    Ok(())
}

fn install_downloaded(url: &str, bytes: &[u8]) -> Result<(), String> {
    let _ = url;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let name = url
            .rsplit('/')
            .next()
            .filter(|name| name.ends_with(".exe") || name.ends_with(".msi"))
            .ok_or("更新包格式不受支持")?;
        let dir = std::env::temp_dir().join(format!("backswitch-update-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let path = dir.join(name);
        std::fs::write(&path, bytes).map_err(|error| error.to_string())?;
        if name.ends_with(".msi") {
            Command::new("msiexec")
                .creation_flags(CREATE_NO_WINDOW)
                .arg("/i")
                .arg(&path)
                .args(["/passive", "/norestart"])
                .spawn()
                .map_err(|error| error.to_string())?;
        } else {
            Command::new(&path)
                .creation_flags(CREATE_NO_WINDOW)
                .arg("/S")
                .spawn()
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!("backswitch-update-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let archive = dir.join("update.app.tar.gz");
        std::fs::write(&archive, bytes).map_err(|error| error.to_string())?;
        let status = Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&dir)
            .status()
            .map_err(|error| error.to_string())?;
        if !status.success() {
            return Err("无法解压 macOS 更新包".into());
        }
        let new_app = std::fs::read_dir(&dir)
            .map_err(|error| error.to_string())?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .ok_or("更新包中缺少应用包")?;
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let bundle = exe
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .filter(|path| path.extension().is_some_and(|ext| ext == "app"))
            .ok_or("无法确定当前应用包位置")?
            .to_path_buf();
        let backup = bundle.with_extension(format!("app.old-{}", uuid::Uuid::new_v4()));
        std::fs::rename(&bundle, &backup).map_err(|error| error.to_string())?;
        if let Err(error) = std::fs::rename(&new_app, &bundle) {
            let _ = std::fs::rename(&backup, &bundle);
            return Err(error.to_string());
        }
        let _ = Command::new("open").arg("-n").arg(&bundle).spawn();
        let _ = std::fs::remove_dir_all(&backup);
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::path::PathBuf;
        let appimage = std::env::var_os("APPIMAGE").ok_or("当前不是 AppImage，无法应用内更新")?;
        let target = PathBuf::from(appimage);
        let staged = target.with_extension(format!("new-{}", uuid::Uuid::new_v4()));
        std::fs::write(&staged, bytes).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
                .map_err(|error| error.to_string())?;
        }
        if let Err(error) = std::fs::rename(&staged, &target) {
            let _ = std::fs::remove_file(&staged);
            return Err(error.to_string());
        }
        Command::new(&target)
            .args(std::env::args_os().skip(1))
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(())
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (url, bytes);
        Err("当前平台不支持应用内更新".into())
    }
}

pub fn open_release_page() -> Result<(), String> {
    open_url(RELEASE_PAGE)
}

pub fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let spawned = {
        use std::os::windows::process::CommandExt;
        Command::new("cmd")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/C", "start", "", url])
            .spawn()
    };
    #[cfg(target_os = "macos")]
    let spawned = Command::new("open").arg(url).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let spawned = Command::new("xdg-open").arg(url).spawn();
    #[cfg(not(any(unix, windows)))]
    let spawned: std::io::Result<std::process::Child> = Err(std::io::Error::other("unsupported"));
    spawned.map(|_| ()).map_err(|error| error.to_string())
}

/// Verifies a Tauri/minisign update signature, including its trusted comment.
pub fn verify_update_signature(
    bytes: &[u8],
    encoded_signature: &str,
    encoded_public_key: &str,
) -> Result<(), String> {
    let decode = |text: &str, label: &str| {
        BASE64
            .decode(text.trim())
            .map_err(|_| format!("Invalid updater {label}"))
    };
    let public_text = String::from_utf8(decode(encoded_public_key, "signing key")?)
        .map_err(|_| "Invalid updater signing key".to_string())?;
    let key_line = public_text
        .lines()
        .nth(1)
        .ok_or("Invalid updater signing key")?;
    let key = decode(key_line, "signing key")?;
    let signature_text = String::from_utf8(decode(encoded_signature, "signature")?)
        .map_err(|_| "Invalid updater signature".to_string())?;
    let lines: Vec<&str> = signature_text.lines().collect();
    if lines.len() < 4 {
        return Err("Invalid updater signature".into());
    }
    let signature = decode(lines[1], "signature")?;
    let global_signature = decode(lines[3], "global signature")?;
    if key.len() != 42
        || &key[..2] != b"Ed"
        || signature.len() != 74
        || global_signature.len() != 64
        || signature[2..10] != key[2..10]
        || !lines[2].starts_with("trusted comment: ")
    {
        return Err("Invalid updater signature or signing key".into());
    }
    let algorithm =
        std::str::from_utf8(&signature[..2]).map_err(|_| "Invalid updater signature")?;
    if !matches!(algorithm, "ED" | "Ed") {
        return Err("Unsupported updater signature algorithm".into());
    }
    let mut public_key_bytes = [0u8; 32];
    public_key_bytes.copy_from_slice(&key[10..42]);
    let public_key = VerifyingKey::from_bytes(&public_key_bytes)
        .map_err(|_| "Invalid updater signing key".to_string())?;
    let message: Vec<u8> = if algorithm == "ED" {
        let mut hasher = Blake2b512::new();
        hasher.update(bytes);
        hasher.finalize().to_vec()
    } else {
        bytes.to_vec()
    };
    let signature_bytes: [u8; 64] = signature[10..74]
        .try_into()
        .map_err(|_| "Invalid updater signature")?;
    let parsed = Signature::from_bytes(&signature_bytes);
    public_key
        .verify(&message, &parsed)
        .map_err(|_| "Updater signature verification failed".to_string())?;
    let comment = &lines[2][17..];
    let mut global_message = signature[10..74].to_vec();
    global_message.extend_from_slice(comment.as_bytes());
    let global_bytes: [u8; 64] = global_signature
        .as_slice()
        .try_into()
        .map_err(|_| "Invalid updater signature")?;
    public_key
        .verify(&global_message, &Signature::from_bytes(&global_bytes))
        .map_err(|_| "Updater signature verification failed".to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use blake2::Blake2b512;
    use ed25519_dalek::{Signer, SigningKey};

    fn test_signer() -> (SigningKey, String) {
        test_signer_with_seed(7)
    }

    fn test_signer_with_seed(seed: u8) -> (SigningKey, String) {
        let signing = SigningKey::from_bytes(&[seed; 32]);
        let public = signing.verifying_key().to_bytes();
        let mut key_blob = vec![b'E', b'd', 1, 2, 3, 4, 5, 6, 7, 8];
        key_blob.extend_from_slice(&public);
        let text = format!("untrusted comment: test\n{}\n", BASE64.encode(key_blob));
        (signing, BASE64.encode(text))
    }

    fn sign(signing: &SigningKey, bytes: &[u8]) -> String {
        let mut hasher = Blake2b512::new();
        hasher.update(bytes);
        let digest = hasher.finalize();
        let signature = signing.sign(&digest);
        let mut blob = vec![b'E', b'D', 1, 2, 3, 4, 5, 6, 7, 8];
        blob.extend_from_slice(&signature.to_bytes());
        let comment = "timestamp:1";
        let mut global_message = blob[10..].to_vec();
        global_message.extend_from_slice(comment.as_bytes());
        let global = signing.sign(&global_message);
        let text = format!(
            "untrusted comment: test\n{}\ntrusted comment: {}\n{}\n",
            BASE64.encode(&blob),
            comment,
            BASE64.encode(global.to_bytes())
        );
        BASE64.encode(text)
    }

    #[test]
    fn update_downloads_are_limited_to_this_repository_over_https() {
        require_update_url(
            &"https://github.com/MosYCo/ProxySwitch/releases/download/v0.3.0/ProxySwitch.exe"
                .parse()
                .unwrap(),
            "0.3.0",
        )
        .unwrap();
        for url in [
            "http://github.com/MosYCo/ProxySwitch/releases/download/v0.3.0/app.exe",
            "https://github.com/other/repo/releases/download/v0.3.0/app.exe",
            "https://github.com.evil.example/MosYCo/ProxySwitch/releases/download/app.exe",
            "https://user@github.com/MosYCo/ProxySwitch/releases/download/v0.3.0/app.exe",
            "https://github.com:8443/MosYCo/ProxySwitch/releases/download/v0.3.0/app.exe",
            "https://github.com/MosYCo/ProxySwitch/releases/download/v0.2.0/app.exe",
        ] {
            assert!(
                require_update_url(&url.parse().unwrap(), "0.3.0").is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn update_signatures_cover_the_payload_and_trusted_comment() {
        let bytes = b"Update payload";
        let (signing, public) = test_signer();
        let signature = sign(&signing, bytes);
        verify_update_signature(bytes, &signature, &public).unwrap();
        let (_, wrong_key) = test_signer_with_seed(8);
        assert!(verify_update_signature(bytes, &signature, &wrong_key).is_err());
        let changed = BASE64.encode(
            String::from_utf8(BASE64.decode(&signature).unwrap())
                .unwrap()
                .replace("timestamp:1", "timestamp:2"),
        );
        assert!(verify_update_signature(bytes, &changed, &public).is_err());
        assert!(verify_update_signature(b"other", &signature, &public).is_err());
    }

    #[test]
    fn version_ordering_only_offers_newer_releases() {
        assert!(is_newer("0.3.1", "0.3.0"));
        assert!(is_newer("1.0.0", "0.3.9"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("not-a-version", "0.3.0"));
    }
}
