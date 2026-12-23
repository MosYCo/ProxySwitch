use crate::ci_metadata::{build_targets, get_build_target, rust_host, BuildTarget};
use crate::license_archive::write_license_archive;
use crate::release_artifacts::{assert_empty_directory, public_release_name, write_checksums};
use crate::release_notes::prepare_release;
use crate::updater_artifacts::{
    create_update_platforms, mac_update_name, update_manifest, UPDATER_PUBLIC_KEY,
};
use crate::util;
use anyhow::{bail, Context, Result};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const APPIMAGE_TOOL_VERSION: &str = "1.9.1";
const APPIMAGE_TOOL_URL: &str =
    "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage";
const APPIMAGE_TOOL_SHA256: &str =
    "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetArch {
    pub rust: &'static str,
    pub x64: &'static str,
    pub deb: &'static str,
    pub rpm: &'static str,
    pub mac: &'static str,
    pub appimage: &'static str,
}

pub fn target_arch(target: &str) -> Result<TargetArch> {
    let arch = target.split('-').next().unwrap_or("");
    match arch {
        "x86_64" => Ok(TargetArch {
            rust: "x86_64",
            x64: "x64",
            deb: "amd64",
            rpm: "x86_64",
            mac: "x64",
            appimage: "x86_64",
        }),
        "aarch64" => Ok(TargetArch {
            rust: "aarch64",
            x64: "arm64",
            deb: "arm64",
            rpm: "aarch64",
            mac: "aarch64",
            appimage: "aarch64",
        }),
        other => bail!("Unsupported release architecture: {other}"),
    }
}

pub fn nsis_script(
    template: &str,
    outfile: &str,
    stage: &str,
    root: &str,
    version: &str,
) -> String {
    template
        .replace("{{OUTFILE}}", outfile)
        .replace("{{STAGE}}", stage)
        .replace("{{ROOT}}", root)
        .replace("{{VERSION}}", version)
}

pub fn info_plist(version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
  <key>CFBundleDisplayName</key><string>BackSwitch</string>
  <key>CFBundleExecutable</key><string>backswitch</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundleIdentifier</key><string>com.backswitch.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>BackSwitch</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#
    )
}

pub fn desktop_entry() -> String {
    r#"[Desktop Entry]
Type=Application
Name=BackSwitch
Comment=Local proxy and backend environment switcher
Exec=/opt/backswitch/backswitch
Icon=backswitch
Terminal=false
Categories=Development;Network;
StartupNotify=true
"#
    .to_string()
}

pub fn app_run_script() -> String {
    r#"#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/backswitch" "$@"
"#
    .to_string()
}

pub fn rpm_spec(version: &str, arch: &str) -> String {
    format!(
        r#"Name: backswitch
Version: {version}
Release: 1
Summary: Local proxy and backend environment switcher
License: MIT
BuildArch: {arch}
Source0: backswitch
%description
BackSwitch keeps one fixed local proxy entry and switches between backend environments.
%install
rm -rf %{{buildroot}}
mkdir -p %{{buildroot}}/opt/backswitch %{{buildroot}}/usr/bin %{{buildroot}}/usr/share/applications %{{buildroot}}/usr/share/icons/hicolor/128x128/apps
cp "%{{stage_dir}}/backswitch" %{{buildroot}}/opt/backswitch/backswitch
cp "%{{stage_dir}}/caddy" %{{buildroot}}/opt/backswitch/caddy
chmod 755 %{{buildroot}}/opt/backswitch/backswitch %{{buildroot}}/opt/backswitch/caddy
ln -s /opt/backswitch/backswitch %{{buildroot}}/usr/bin/backswitch
cp "%{{stage_dir}}/backswitch.desktop" %{{buildroot}}/usr/share/applications/backswitch.desktop
cp "%{{stage_dir}}/backswitch.png" %{{buildroot}}/usr/share/icons/hicolor/128x128/apps/backswitch.png
%files
/opt/backswitch/backswitch
/opt/backswitch/caddy
/usr/bin/backswitch
/usr/share/applications/backswitch.desktop
/usr/share/icons/hicolor/128x128/apps/backswitch.png
"#
    )
}

fn run(cwd: &Path, program: &str, args: &[&str]) -> Result<()> {
    util::run_inherit(cwd, OsStr::new(program), args)
}

fn run_path(cwd: &Path, program: &Path, args: &[&str]) -> Result<()> {
    util::run_inherit(cwd, program.as_os_str(), args)
}

fn require_tools(commands: &[&str]) -> Result<()> {
    let probe = if cfg!(windows) { "where" } else { "which" };
    for command in commands {
        let found = Command::new(probe)
            .arg(command)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if !found {
            bail!("缺少打包工具 {command}，请先在构建环境安装");
        }
    }
    Ok(())
}

fn signing_key_present() -> bool {
    std::env::var("BACKSWITCH_SIGNING_PRIVATE_KEY")
        .map(|value| !value.is_empty())
        .unwrap_or(false)
        || std::env::var("TAURI_SIGNING_PRIVATE_KEY")
            .map(|value| !value.is_empty())
            .unwrap_or(false)
}

fn resolve_path(root: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

fn build_signer(root: &Path) -> Result<PathBuf> {
    let manifest = root.join("tools/signer/Cargo.toml");
    run(
        root,
        "cargo",
        &[
            "build",
            "--release",
            "--locked",
            "--manifest-path",
            manifest.to_string_lossy().as_ref(),
        ],
    )?;
    let target_root = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| resolve_path(root, &value))
        .unwrap_or_else(|| root.join("tools/signer/target"));
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    Ok(target_root
        .join("release")
        .join(format!("backswitch-updater-signer{suffix}")))
}

fn sign_artifact(root: &Path, signer: &Path, file: &Path, version: &str) -> Result<()> {
    run_path(
        root,
        signer,
        &[
            "--file",
            file.to_string_lossy().as_ref(),
            "--app-version",
            version,
        ],
    )
}

fn sha256_file(path: &Path) -> Result<String> {
    Ok(util::sha256_hex(&util::read_file(path)?))
}

fn app_image_tool() -> Result<PathBuf> {
    if let Ok(value) = std::env::var("APPIMAGETOOL") {
        if !value.is_empty() {
            return Ok(PathBuf::from(value));
        }
    }
    let cached =
        std::env::temp_dir().join(format!("backswitch-appimagetool-{APPIMAGE_TOOL_VERSION}"));
    if cached.is_file() {
        if let Ok(hash) = sha256_file(&cached) {
            if hash == APPIMAGE_TOOL_SHA256 {
                return Ok(cached);
            }
        }
    }
    println!("Downloading appimagetool {APPIMAGE_TOOL_VERSION}…");
    let client = util::http_client(120, "backswitch-packager")?;
    let response = client
        .get(APPIMAGE_TOOL_URL)
        .send()
        .context("无法下载 appimagetool")?;
    let status = response.status();
    if !status.is_success() {
        bail!("无法下载 appimagetool：HTTP {status}");
    }
    let bytes = response.bytes().context("无法读取 appimagetool")?.to_vec();
    if util::sha256_hex(&bytes) != APPIMAGE_TOOL_SHA256 {
        bail!("appimagetool SHA-256 校验失败");
    }
    fs::write(&cached, &bytes).with_context(|| format!("无法写入 {}", cached.display()))?;
    util::set_executable(&cached)?;
    Ok(cached)
}

fn copy_docs(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for name in ["LICENSE", "THIRD_PARTY_NOTICES.md", "CHANGELOG.md"] {
        let from = source.join(name);
        let to = destination.join(name);
        fs::copy(&from, &to).with_context(|| format!("无法复制 {}", from.display()))?;
    }
    util::copy_dir_all(&source.join("licenses"), &destination.join("licenses"))?;
    let release_notes = source.join("docs/releases/RELEASE_NOTES.md");
    if release_notes.is_file() {
        fs::copy(&release_notes, destination.join("RELEASE_NOTES.md"))
            .with_context(|| format!("无法复制 {}", release_notes.display()))?;
    }
    Ok(())
}

fn common_stage(source: &Path, target: &BuildTarget, binary: &Path, stage: &Path) -> Result<()> {
    fs::create_dir_all(stage)?;
    let binary_name = if target.platform == "windows" {
        "backswitch.exe"
    } else {
        "backswitch"
    };
    fs::copy(binary, stage.join(binary_name))?;
    let caddy_name = format!(
        "caddy-{}{}",
        target.target,
        if target.platform == "windows" {
            ".exe"
        } else {
            ""
        }
    );
    let caddy = source.join("binaries").join(&caddy_name);
    if !caddy.is_file() {
        bail!("缺少 Caddy 二进制 {caddy_name}，请先运行 cargo xtask download-caddy");
    }
    fs::copy(
        &caddy,
        stage.join(if target.platform == "windows" {
            "caddy.exe"
        } else {
            "caddy"
        }),
    )?;
    copy_docs(source, stage)
}

fn package_windows(
    source: &Path,
    target: &BuildTarget,
    release: &crate::release_notes::Release,
    binary: &Path,
    work: &Path,
    output: &Path,
    files: &mut Vec<String>,
    signer: &Path,
) -> Result<()> {
    require_tools(&["makensis"])?;
    let arch = target_arch(&target.target)?;
    let stage = work.join("stage");
    common_stage(source, target, binary, &stage)?;
    let name = public_release_name(&format!(
        "BackSwitch_{}_{}-setup.exe",
        release.version, arch.x64
    ))?;
    let outfile = work.join(&name);
    let template = util::read_string(&source.join("packaging/windows/installer.nsi"))?;
    let root = source.to_string_lossy().replace('/', "\\");
    let script = nsis_script(
        &template,
        &outfile.to_string_lossy(),
        &stage.to_string_lossy(),
        &root,
        &release.version,
    );
    let script_path = work.join("installer.nsi");
    fs::write(&script_path, script)?;
    run(
        source,
        "makensis",
        &["/V2", script_path.to_string_lossy().as_ref()],
    )?;
    util::copy_file_exclusive(&outfile, &output.join(&name))?;
    files.push(name.clone());
    sign_artifact(source, signer, &output.join(&name), &release.version)?;
    files.push(format!("{name}.sig"));
    Ok(())
}

fn prepare_linux_stage(
    source: &Path,
    target: &BuildTarget,
    binary: &Path,
    work: &Path,
) -> Result<PathBuf> {
    let stage = work.join("stage");
    common_stage(source, target, binary, &stage)?;
    fs::copy(
        source.join("assets/icons/128x128.png"),
        stage.join("backswitch.png"),
    )?;
    fs::write(stage.join("backswitch.desktop"), desktop_entry())?;
    Ok(stage)
}

fn package_linux(
    source: &Path,
    target: &BuildTarget,
    release: &crate::release_notes::Release,
    binary: &Path,
    work: &Path,
    output: &Path,
    files: &mut Vec<String>,
    signer: &Path,
    bundles: &[String],
) -> Result<()> {
    let arch = target_arch(&target.target)?;
    let stage = prepare_linux_stage(source, target, binary, work)?;

    if bundles.iter().any(|bundle| bundle == "deb") {
        require_tools(&["dpkg-deb"])?;
        let root = work.join("deb-root");
        fs::create_dir_all(root.join("opt/backswitch"))?;
        fs::copy(
            stage.join("backswitch"),
            root.join("opt/backswitch/backswitch"),
        )?;
        fs::copy(stage.join("caddy"), root.join("opt/backswitch/caddy"))?;
        util::set_executable(&root.join("opt/backswitch/backswitch"))?;
        util::set_executable(&root.join("opt/backswitch/caddy"))?;
        fs::create_dir_all(root.join("usr/bin"))?;
        util::symlink_dir(
            Path::new("/opt/backswitch/backswitch"),
            &root.join("usr/bin/backswitch"),
        )?;
        fs::create_dir_all(root.join("usr/share/applications"))?;
        fs::write(
            root.join("usr/share/applications/backswitch.desktop"),
            desktop_entry(),
        )?;
        fs::create_dir_all(root.join("usr/share/icons/hicolor/128x128/apps"))?;
        fs::copy(
            stage.join("backswitch.png"),
            root.join("usr/share/icons/hicolor/128x128/apps/backswitch.png"),
        )?;
        fs::create_dir_all(root.join("usr/share/doc/backswitch"))?;
        copy_docs(source, &root.join("usr/share/doc/backswitch"))?;
        fs::create_dir_all(root.join("DEBIAN"))?;
        fs::write(
            root.join("DEBIAN/control"),
            format!(
                "Package: backswitch\nVersion: {}\nSection: net\nPriority: optional\nArchitecture: {}\nMaintainer: BackSwitch\nInstalled-Size: 16000\nDepends: libc6 (>= 2.28), libgcc-s1, libx11-6, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libfontconfig1, libdbus-1-3\nDescription: Local proxy and backend environment switcher\n BackSwitch keeps one fixed local proxy entry and switches between backend environments.\n",
                release.version, arch.deb
            ),
        )?;
        let name =
            public_release_name(&format!("BackSwitch_{}_{}.deb", release.version, arch.deb))?;
        let destination = output.join(&name);
        run(
            source,
            "dpkg-deb",
            &[
                "--build",
                "--root-owner-group",
                root.to_string_lossy().as_ref(),
                destination.to_string_lossy().as_ref(),
            ],
        )?;
        files.push(name);
    }

    if bundles.iter().any(|bundle| bundle == "rpm") {
        require_tools(&["rpmbuild"])?;
        let topdir = work.join("rpmbuild");
        fs::create_dir_all(topdir.join("SPECS"))?;
        let spec = topdir.join("SPECS/backswitch.spec");
        fs::write(&spec, rpm_spec(&release.version, arch.rpm))?;
        let topdir_define = format!("_topdir {}", topdir.display());
        let stage_define = format!("stage_dir {}", stage.display());
        run(
            source,
            "rpmbuild",
            &[
                "-bb",
                "--define",
                &topdir_define,
                "--define",
                &stage_define,
                spec.to_string_lossy().as_ref(),
            ],
        )?;
        let rpm_dir = topdir.join("RPMS").join(arch.rpm);
        let rpm_file = fs::read_dir(&rpm_dir)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .find(|name| name.ends_with(".rpm"));
        let Some(rpm_file) = rpm_file else {
            bail!("rpmbuild 未生成 RPM 安装包");
        };
        let name = public_release_name(&format!(
            "BackSwitch-{}-1.{}.rpm",
            release.version, arch.rpm
        ))?;
        util::copy_file_exclusive(&rpm_dir.join(rpm_file), &output.join(&name))?;
        files.push(name);
    }

    if bundles.iter().any(|bundle| bundle == "appimage") {
        let tool = app_image_tool()?;
        let app_dir = work.join("BackSwitch.AppDir");
        fs::create_dir_all(app_dir.join("usr/bin"))?;
        fs::copy(stage.join("backswitch"), app_dir.join("usr/bin/backswitch"))?;
        fs::copy(stage.join("caddy"), app_dir.join("usr/bin/caddy"))?;
        util::set_executable(&app_dir.join("usr/bin/backswitch"))?;
        util::set_executable(&app_dir.join("usr/bin/caddy"))?;
        let app_run = app_dir.join("AppRun");
        fs::write(&app_run, app_run_script())?;
        util::set_executable(&app_run)?;
        fs::write(
            app_dir.join("backswitch.desktop"),
            desktop_entry().replace("Exec=/opt/backswitch/backswitch", "Exec=backswitch"),
        )?;
        fs::copy(stage.join("backswitch.png"), app_dir.join("backswitch.png"))?;
        util::symlink_file(Path::new("backswitch.png"), &app_dir.join(".DirIcon"))?;
        let docs = app_dir.join("usr/share/doc/backswitch");
        fs::create_dir_all(&docs)?;
        copy_docs(source, &docs)?;
        let name = public_release_name(&format!(
            "BackSwitch_{}_{}.AppImage",
            release.version, arch.deb
        ))?;
        let destination = output.join(&name);
        let app_dir_text = app_dir.to_string_lossy().into_owned();
        let destination_text = destination.to_string_lossy().into_owned();
        util::run_inherit_env(
            source,
            tool.as_os_str(),
            &[&app_dir_text, &destination_text],
            &[("ARCH", arch.appimage), ("APPIMAGE_EXTRACT_AND_RUN", "1")],
        )?;
        files.push(name.clone());
        sign_artifact(source, signer, &destination, &release.version)?;
        files.push(format!("{name}.sig"));
    }
    Ok(())
}

fn package_macos(
    source: &Path,
    target: &BuildTarget,
    release: &crate::release_notes::Release,
    binary: &Path,
    work: &Path,
    output: &Path,
    files: &mut Vec<String>,
    signer: &Path,
    bundles: &[String],
) -> Result<()> {
    let arch = target_arch(&target.target)?;
    require_tools(&["codesign", "hdiutil", "tar"])?;
    let app_parent = work.join("app");
    let app = app_parent.join("BackSwitch.app");
    fs::create_dir_all(app.join("Contents/MacOS"))?;
    fs::create_dir_all(app.join("Contents/Resources"))?;
    fs::copy(binary, app.join("Contents/MacOS/backswitch"))?;
    util::set_executable(&app.join("Contents/MacOS/backswitch"))?;
    let caddy_name = format!("caddy-{}", target.target);
    let caddy = source.join("binaries").join(&caddy_name);
    if !caddy.is_file() {
        bail!("缺少 Caddy 二进制 {caddy_name}，请先运行 cargo xtask download-caddy");
    }
    fs::copy(&caddy, app.join("Contents/MacOS/caddy"))?;
    util::set_executable(&app.join("Contents/MacOS/caddy"))?;
    fs::copy(
        source.join("assets/icons/icon.icns"),
        app.join("Contents/Resources/icon.icns"),
    )?;
    fs::write(
        app.join("Contents/Info.plist"),
        info_plist(&release.version),
    )?;
    copy_docs(source, &app.join("Contents/Resources"))?;
    let identity = std::env::var("APPLE_SIGNING_IDENTITY")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "-".to_string());
    let app_text = app.to_string_lossy().into_owned();
    run(
        source,
        "codesign",
        &["--force", "--deep", "--sign", &identity, &app_text],
    )?;

    let update_name = mac_update_name(&release.version, target)?;
    let update_path = output.join(&update_name);
    // tar must run from the directory containing BackSwitch.app.
    util::run_inherit(
        &app_parent,
        OsStr::new("tar"),
        &[
            "-czf",
            update_path.to_string_lossy().as_ref(),
            "BackSwitch.app",
        ],
    )?;
    files.push(update_name.clone());
    sign_artifact(source, signer, &update_path, &release.version)?;
    files.push(format!("{update_name}.sig"));

    if bundles.iter().any(|bundle| bundle == "dmg") {
        let dmg_stage = work.join("dmg");
        fs::create_dir_all(&dmg_stage)?;
        util::copy_dir_all(&app, &dmg_stage.join("BackSwitch.app"))?;
        util::symlink_dir(Path::new("/Applications"), &dmg_stage.join("Applications"))?;
        let name =
            public_release_name(&format!("BackSwitch_{}_{}.dmg", release.version, arch.mac))?;
        run(
            source,
            "hdiutil",
            &[
                "create",
                "-volname",
                "BackSwitch",
                "-srcfolder",
                dmg_stage.to_string_lossy().as_ref(),
                "-ov",
                "-format",
                "UDZO",
                output.join(&name).to_string_lossy().as_ref(),
            ],
        )?;
        files.push(name);
    }
    Ok(())
}

pub fn package_cli(root: &Path, args: &[String]) -> Result<()> {
    let mut explicit_target: Option<String> = None;
    let mut selected_bundles: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let option = if arg == "--target" || arg == "--bundles" {
            index += 1;
            let value = args.get(index).with_context(|| format!("{arg} 缺少参数"))?;
            if value.is_empty() || value.starts_with('-') {
                bail!("{arg} 缺少参数");
            }
            Some((arg.as_str(), value.clone()))
        } else if let Some(value) = arg.strip_prefix("--target=") {
            if value.is_empty() {
                bail!("--target 缺少参数");
            }
            Some(("--target", value.to_string()))
        } else if let Some(value) = arg.strip_prefix("--bundles=") {
            if value.is_empty() {
                bail!("--bundles 缺少参数");
            }
            Some(("--bundles", value.to_string()))
        } else {
            bail!("未知参数: {arg}（用法：cargo xtask release package [--target <triple>] [--bundles nsis,deb,rpm,appimage,dmg]）");
        };
        if let Some((name, value)) = option {
            if name == "--target" {
                explicit_target = Some(value);
            } else {
                selected_bundles = Some(value);
            }
        }
        index += 1;
    }

    if !signing_key_present() {
        bail!("缺少更新签名私钥：请设置 BACKSWITCH_SIGNING_PRIVATE_KEY（兼容旧名 TAURI_SIGNING_PRIVATE_KEY）");
    }
    let targets = build_targets(root)?;
    let host = rust_host(root)?;
    let explicit = explicit_target.or_else(|| {
        std::env::var("BUILD_TARGET")
            .ok()
            .filter(|value| !value.is_empty())
    });
    let target = match explicit {
        Some(target) => get_build_target(&targets, &target)?.clone(),
        None => get_build_target(&targets, &host)?.clone(),
    };
    if host != target.target {
        bail!(
            "需要在目标主机构建 {}（当前 Rust host 为 {host}）",
            target.id
        );
    }
    let bundles: Vec<String> = match selected_bundles {
        Some(selected) => selected.split(',').map(str::to_string).collect(),
        None => target.bundles.clone(),
    };
    if bundles
        .iter()
        .any(|kind| !target.bundles.iter().any(|allowed| allowed == kind))
    {
        bail!("平台 {} 不支持指定的安装包格式", target.id);
    }

    let release = prepare_release(root, None)?;
    let version_directory = root.join("artifacts").join(&release.version);
    let output = version_directory.join(&target.id);
    match fs::read_dir(&version_directory) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                if !entry.file_type()?.is_dir() {
                    bail!(
                        "版本 {} 已有旧格式发布产物，请升级版本后再打包；不会覆盖旧安装包",
                        release.version
                    );
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("无法读取目录 {}", version_directory.display()))
        }
    }
    assert_empty_directory(&output)?;

    let target_root = std::env::var("CARGO_TARGET_DIR")
        .ok()
        .filter(|value| !value.is_empty())
        .map(|value| resolve_path(root, &value))
        .unwrap_or_else(|| root.join("target"));
    println!(
        "Building BackSwitch {} for {}…",
        release.version, target.target
    );
    run(
        root,
        "cargo",
        &[
            "build",
            "--release",
            "--locked",
            "--bin",
            "backswitch",
            "--target",
            &target.target,
        ],
    )?;
    let suffix = if target.platform == "windows" {
        ".exe"
    } else {
        ""
    };
    let binary = target_root
        .join(&target.target)
        .join("release")
        .join(format!("backswitch{suffix}"));
    if !binary.is_file() {
        bail!("找不到构建产物 {}", binary.display());
    }

    let signer = build_signer(root)?;
    let work = tempfile::Builder::new()
        .prefix("backswitch-package-")
        .tempdir_in(std::env::temp_dir())?;
    let result = (|| -> Result<()> {
        fs::create_dir_all(&output)?;
        let mut files: Vec<String> = Vec::new();
        let notes_name = format!("RELEASE_NOTES_{}.md", release.version);
        util::write_new(&output.join(&notes_name), release.markdown.as_bytes())?;
        files.push(notes_name);
        util::copy_file_exclusive(&root.join("CHANGELOG.md"), &output.join("CHANGELOG.md"))?;
        files.push("CHANGELOG.md".to_string());
        for name in ["LICENSE", "THIRD_PARTY_NOTICES.md"] {
            util::copy_file_exclusive(&root.join(name), &output.join(name))?;
            files.push(name.to_string());
        }
        write_license_archive(root, &output.join("THIRD_PARTY_LICENSES.zip"))?;
        files.push("THIRD_PARTY_LICENSES.zip".to_string());

        if target.platform == "windows" {
            package_windows(
                root,
                &target,
                &release,
                &binary,
                work.path(),
                &output,
                &mut files,
                &signer,
            )?;
        } else if target.platform == "linux" {
            package_linux(
                root,
                &target,
                &release,
                &binary,
                work.path(),
                &output,
                &mut files,
                &signer,
                &bundles,
            )?;
        } else if target.platform.starts_with("macos") {
            package_macos(
                root,
                &target,
                &release,
                &binary,
                work.path(),
                &output,
                &mut files,
                &signer,
                &bundles,
            )?;
        } else {
            bail!("Unsupported platform: {}", target.platform);
        }

        let update_target = BuildTarget {
            bundles: bundles.clone(),
            ..target.clone()
        };
        let platforms = create_update_platforms(
            &output,
            &files,
            &update_target,
            &release.version,
            UPDATER_PUBLIC_KEY,
        )?;
        let manifest = update_manifest(&release, platforms);
        let text = format!("{}\n", serde_json::to_string_pretty(&manifest)?);
        util::write_new(&output.join("latest.json"), text.as_bytes())?;
        files.push("latest.json".to_string());
        write_checksums(&output, &files)?;
        let mut display_files = files.clone();
        display_files.push("SHA256SUMS.txt".to_string());
        display_files.sort();
        println!(
            "\n发布目录：{}\n{}",
            output.display(),
            display_files.join("\n")
        );
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&output);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_rpm_stage_provides_desktop_file_icon_and_binaries() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir_all(source.join("licenses")).unwrap();
        fs::create_dir_all(source.join("assets/icons")).unwrap();
        fs::create_dir_all(source.join("binaries")).unwrap();
        for name in ["LICENSE", "THIRD_PARTY_NOTICES.md", "CHANGELOG.md"] {
            fs::write(source.join(name), name).unwrap();
        }
        fs::write(source.join("licenses/CPUI-NOTICE.txt"), "notice").unwrap();
        fs::write(source.join("assets/icons/128x128.png"), b"icon").unwrap();
        fs::write(
            source.join("binaries/caddy-x86_64-unknown-linux-gnu"),
            b"caddy",
        )
        .unwrap();
        let binary = root.path().join("backswitch");
        fs::write(&binary, b"app").unwrap();
        let target = BuildTarget {
            id: "linux-x64".to_string(),
            runner: "ubuntu-22.04".to_string(),
            platform: "linux".to_string(),
            target: "x86_64-unknown-linux-gnu".to_string(),
            bundles: vec!["rpm".to_string()],
        };
        let work = root.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let stage = prepare_linux_stage(&source, &target, &binary, &work).unwrap();
        assert_eq!(
            fs::read_to_string(stage.join("backswitch.desktop")).unwrap(),
            desktop_entry()
        );
        assert_eq!(fs::read(stage.join("backswitch.png")).unwrap(), b"icon");
        assert!(stage.join("backswitch").is_file());
        assert!(stage.join("caddy").is_file());
        assert!(rpm_spec("0.4.0", "x86_64").contains("%{stage_dir}/backswitch.desktop"));
        assert!(rpm_spec("0.4.0", "x86_64").contains("%{stage_dir}/backswitch.png"));
    }
}
