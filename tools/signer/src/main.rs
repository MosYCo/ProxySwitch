//! Signs release update artifacts with a minisign/rsign Ed25519 key.
//!
//! The private key is read from `--private-key-file`, or from a base64-encoded
//! key string (the format used by Tauri-generated `.key` files) in
//! `--private-key`, `BACKSWITCH_SIGNING_PRIVATE_KEY`, or the legacy
//! `TAURI_SIGNING_PRIVATE_KEY`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use minisign::{SecretKey, SecretKeyBox};
use std::env;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    if let Err(error) = run() {
        eprintln!("签名失败: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut file: Option<PathBuf> = None;
    let mut private_key: Option<String> = None;
    let mut private_key_file: Option<PathBuf> = None;
    let mut password: Option<String> = None;
    let mut app_version: Option<String> = None;
    let args: Vec<String> = env::args().skip(1).collect();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let mut next = |name: &str| -> Result<String, String> {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{name} 缺少参数"))
        };
        match arg.as_str() {
            "--file" => file = Some(PathBuf::from(next("--file")?)),
            "--private-key" => private_key = Some(next("--private-key")?),
            "--private-key-file" => {
                private_key_file = Some(PathBuf::from(next("--private-key-file")?))
            }
            "--password" => password = Some(next("--password")?),
            "--app-version" => app_version = Some(next("--app-version")?),
            "-h" | "--help" => {
                println!(
                    "用法: backswitch-updater-signer --file <文件> --app-version <版本> \
                     [--private-key <base64 密钥> | --private-key-file <路径>] [--password <密码>]"
                );
                return Ok(());
            }
            other => return Err(format!("未知参数: {other}")),
        }
        index += 1;
    }
    let file = file.ok_or("缺少 --file")?;
    let app_version = app_version.ok_or("缺少 --app-version")?;
    let password = password
        .or_else(|| env::var("BACKSWITCH_SIGNING_PRIVATE_KEY_PASSWORD").ok())
        .or_else(|| env::var("TAURI_SIGNING_PRIVATE_KEY_PASSWORD").ok())
        .unwrap_or_default();
    let raw_key = match (private_key, private_key_file) {
        (Some(key), _) => key,
        (None, Some(path)) => fs::read_to_string(&path)
            .map_err(|error| format!("无法读取私钥文件 {}: {error}", path.display()))?,
        (None, None) => env::var("BACKSWITCH_SIGNING_PRIVATE_KEY")
            .or_else(|_| env::var("TAURI_SIGNING_PRIVATE_KEY"))
            .map_err(|_| {
                "缺少更新签名私钥：请设置 BACKSWITCH_SIGNING_PRIVATE_KEY 或传入 --private-key-file"
                    .to_string()
            })?,
    };
    let secret = decode_secret_key(raw_key.trim())?;
    let secret = secret
        .into_secret_key(Some(password))
        .map_err(|error| format!("无法解密更新签名私钥：{error}"))?;
    let bytes = fs::read(&file).map_err(|error| format!("无法读取 {}: {error}", file.display()))?;
    let file_name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "update".into());
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let trusted_comment = format!(
        "timestamp:{timestamp}\tfile:{file_name}\tversion:{app_version}"
    );
    let signature = minisign::sign(
        None,
        &secret,
        Cursor::new(bytes),
        Some(&trusted_comment),
        Some("signature from backswitch secret key"),
    )
    .map_err(|error| format!("无法生成签名：{error}"))?;
    let encoded = STANDARD.encode(signature.into_string().as_bytes());
    let output = format!("{}.sig", file.display());
    fs::write(&output, format!("{encoded}\n"))
        .map_err(|error| format!("无法写入 {output}: {error}"))?;
    println!("{output}");
    Ok(())
}

fn decode_secret_key(raw: &str) -> Result<SecretKeyBox, String> {
    let candidate = if raw.contains('\n') && raw.starts_with("untrusted comment:") {
        raw.to_string()
    } else {
        let decoded = STANDARD
            .decode(raw)
            .map_err(|_| "更新签名私钥不是有效的 base64".to_string())?;
        String::from_utf8(decoded).map_err(|_| "更新签名私钥解码后不是文本".to_string())?
    };
    let text = candidate.trim();
    SecretKeyBox::from_string(&format!("{text}\n"))
        .map_err(|error| format!("更新签名私钥格式无效：{error}"))
}

#[allow(dead_code)]
fn _assert_secret_key(_: SecretKey) {}
