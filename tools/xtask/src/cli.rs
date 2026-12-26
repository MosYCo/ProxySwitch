use crate::{
    caddy_licenses, ci_metadata, dependency_licenses, download, github_release, merge_release,
    package_release, prepare_version, public_content, release_notes, util, verify_source,
    workflow_release,
};
use anyhow::{bail, Context, Result};
use std::ffi::OsStr;
use std::fs;
use std::path::Path;

pub fn run() -> Result<()> {
    let root = util::project_root();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        print_help();
        return Ok(());
    };
    match command {
        "-h" | "--help" | "help" => {
            print_help();
            Ok(())
        }
        "download-caddy" => download::download_caddy_cli(&root, &args[1..]),
        "build-dev-helper" => build_dev_helper(&root),
        "caddy-licenses" => caddy_licenses::collect_caddy_licenses(&root),
        "licenses" => dependency_licenses::generate_dependency_licenses(&root),
        "check-public" => {
            if public_content::check_public_cli(&root, &args[1..])? {
                Ok(())
            } else {
                std::process::exit(1);
            }
        }
        "generate-health-fixture" => generate_health_fixture(&root),
        "ci" => ci_metadata::ci_cli(&root, &args[1..]),
        "release" => release_cli(&root, &args[1..]),
        other => bail!("未知命令: {other}（运行 cargo xtask --help 查看用法）"),
    }
}

fn release_cli(root: &Path, args: &[String]) -> Result<()> {
    let Some(command) = args.first().map(String::as_str) else {
        bail!("用法：cargo xtask release <notes|prepare|package|merge|github|verify-source>");
    };
    match command {
        "notes" => release_notes::release_notes_cli(root, &args[1..]),
        "prepare" => prepare_version::prepare_version_cli(root, &args[1..]),
        "package" => package_release::package_cli(root, &args[1..]),
        "merge" => merge_release::merge_cli(root, &args[1..]),
        "github" => github_release::github_cli(root, &args[1..]),
        "verify-source" => verify_source::verify_source_cli(root),
        "check-existing" => {
            let tag = option_value(&args[1..], "--tag").context("--tag 缺少参数")?;
            workflow_release::check_existing_release(&tag)
        }
        "verify-publish" => {
            let release_id =
                option_value(&args[1..], "--release-id").context("--release-id 缺少参数")?;
            let directory =
                option_value(&args[1..], "--directory").context("--directory 缺少参数")?;
            workflow_release::verify_and_publish_release(&release_id, Path::new(&directory))
        }
        other => bail!("未知 release 子命令: {other}"),
    }
}

fn option_value(args: &[String], name: &str) -> Option<String> {
    let mut index = 0;
    while index < args.len() {
        if args[index] == name {
            return args.get(index + 1).cloned();
        }
        if let Some(value) = args[index].strip_prefix(&format!("{name}=")) {
            return Some(value.to_string());
        }
        index += 1;
    }
    None
}

fn print_help() {
    println!(
        "BackSwitch 构建与发布工具\n\n\
         用法：cargo xtask <命令> [参数]\n\n\
         命令：\n\
           download-caddy [版本] [平台]        下载并校验固定版本的 Caddy\n\
           build-dev-helper                  构建静态 Linux WSL helper 并放入 binaries\n\
           caddy-licenses                     重新生成 Caddy Go 模块许可证声明\n\
           licenses                           重新生成 Cargo 依赖许可证声明\n\
           check-public [--history]           扫描公开内容中的常见密钥和个人路径\n\
           generate-health-fixture            重新生成公开 TLS 测试夹具\n\
           ci check-host                      校验当前 runner 与构建目标匹配\n\
           ci metadata                        校验版本并输出 CI 构建矩阵\n\
           release notes [--tag <标签>]       校验版本与更新日志\n\
           release prepare [版本] [--write]   预览或写入下一版本\n\
           release package [--target] [--bundles] 构建本地平台安装包\n\
           release merge [输入] [输出]        校验并合并多平台发布产物\n\
           release github <命令> [参数]        GitHub PR、标签与发布辅助操作\n\
           release verify-source              校验发布标签来自稳定分支"
    );
}

fn generate_health_fixture(root: &Path) -> Result<()> {
    let output = root.join("tests/fixtures");
    fs::create_dir_all(&output)?;
    let temporary = tempfile::tempdir().context("无法创建临时目录")?;
    let key = temporary.path().join("identity.key");
    let certificate = temporary.path().join("identity.pem");
    let key_text = key.to_string_lossy().into_owned();
    let certificate_text = certificate.to_string_lossy().into_owned();
    util::run_inherit(
        temporary.path(),
        OsStr::new("openssl"),
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-sha256",
            "-days",
            "3650",
            "-keyout",
            &key_text,
            "-out",
            &certificate_text,
            "-subj",
            "/CN=caddy-local-test",
            "-addext",
            "subjectAltName=DNS:localhost,IP:127.0.0.1",
        ],
    )?;
    let archive = output.join("health-test.p12");
    util::run_inherit(
        temporary.path(),
        OsStr::new("openssl"),
        &[
            "pkcs12",
            "-export",
            "-out",
            &archive.to_string_lossy(),
            "-inkey",
            &key_text,
            "-in",
            &certificate_text,
            "-passout",
            "pass:caddy-test-only",
        ],
    )?;
    let bytes = util::read_file(&archive)?;
    fs::write(
        output.join("health-test.p12.sha256"),
        format!("{}\n", util::sha256_hex(&bytes)),
    )?;
    println!("Generated {}", archive.display());
    Ok(())
}

fn build_dev_helper(root: &Path) -> Result<()> {
    let host = ci_metadata::rust_host(root)?;
    if !host.starts_with("x86_64-unknown-linux-") {
        bail!("build-dev-helper 需要在 x86_64 Linux 环境运行，当前宿主为 {host}");
    }
    let manifest = root.join("tools/dev-helper/Cargo.toml");
    let mut command = std::process::Command::new("cargo");
    command
        .current_dir(root)
        .arg("build")
        .arg("--release")
        .arg("--locked")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--target")
        .arg(&host);
    let rustflags = std::env::var("RUSTFLAGS").unwrap_or_default();
    let combined = if rustflags.trim().is_empty() {
        "-C target-feature=+crt-static".to_string()
    } else {
        format!("{rustflags} -C target-feature=+crt-static")
    };
    command.env("RUSTFLAGS", combined);
    let status = command.status().context("无法运行 cargo 构建 dev helper")?;
    if !status.success() {
        bail!("dev helper 构建失败");
    }
    let target_root = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                root.join(path)
            }
        })
        .unwrap_or_else(|| root.join("target"));
    let built = target_root
        .join(&host)
        .join("release/backswitch-dev-helper");
    if !built.is_file() {
        bail!("找不到 helper 构建产物 {}", built.display());
    }
    let binaries = root.join("binaries");
    fs::create_dir_all(&binaries)?;
    let destination = binaries.join(format!("backswitch-dev-helper-{host}"));
    fs::copy(&built, &destination)
        .with_context(|| format!("无法复制 helper 到 {}", destination.display()))?;
    util::set_executable(&destination)?;
    println!("Built {}", destination.display());
    Ok(())
}
