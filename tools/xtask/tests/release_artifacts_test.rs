mod support;

use backswitch_tools::ci_metadata::{build_targets, BuildTarget};
use backswitch_tools::merge_release::merge_release;
use backswitch_tools::release_artifacts::{
    collect_installers, common_release_files, is_current_installer, public_release_name,
    validate_installer_kinds, write_checksums,
};
use backswitch_tools::release_notes::Release;
use backswitch_tools::updater_artifacts::{
    collect_mac_update, create_update_platforms, mac_update_name, update_manifest,
    verify_update_signature, UPDATER_PUBLIC_KEY,
};
use backswitch_tools::util;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use support::{another_test_signer, create_test_signer, TestSigner};

const VERSION: &str = "0.1.0";

fn release() -> Release {
    Release {
        version: VERSION.to_string(),
        date: "2026-10-21".to_string(),
        markdown: "# Test release\n\n- Update fixture\n".to_string(),
    }
}

fn installers(id: &str) -> Vec<&'static str> {
    match id {
        "windows-x64" => vec!["BackSwitch_0.1.0_x64-setup.exe"],
        "linux-x64" => vec![
            "BackSwitch_0.1.0_amd64.deb",
            "BackSwitch-0.1.0-1.x86_64.rpm",
            "BackSwitch_0.1.0_amd64.AppImage",
        ],
        "macos-arm64" => vec!["BackSwitch_0.1.0_aarch64.dmg"],
        "macos-x64" => vec!["BackSwitch_0.1.0_x64.dmg"],
        _ => Vec::new(),
    }
}

fn published_installers(targets: &[BuildTarget]) -> Vec<String> {
    let mut names = Vec::new();
    for target in targets {
        names.extend(installers(&target.id).into_iter().map(str::to_string));
    }
    names
}

fn published_updater_files(targets: &[BuildTarget]) -> Vec<String> {
    let mut files = Vec::new();
    for name in published_installers(targets) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".msi") || lower.ends_with(".appimage") {
            files.push(format!("{name}.sig"));
        }
    }
    for target in targets {
        if target.platform.starts_with("macos") {
            let name = mac_update_name(VERSION, target).unwrap();
            files.push(name.clone());
            files.push(format!("{name}.sig"));
        }
    }
    files.push("latest.json".to_string());
    files
}

fn published_platform_keys(targets: &[BuildTarget]) -> Vec<String> {
    let mut keys = Vec::new();
    for target in targets {
        match target.id.as_str() {
            "windows-x64" => {
                keys.push("windows-x86_64".to_string());
                keys.push("windows-x86_64-nsis".to_string());
            }
            "linux-x64" => {
                keys.push("linux-x86_64".to_string());
                keys.push("linux-x86_64-appimage".to_string());
            }
            "macos-arm64" => keys.push("darwin-aarch64".to_string()),
            "macos-x64" => keys.push("darwin-x86_64".to_string()),
            other => panic!("unexpected target {other}"),
        }
    }
    keys.sort();
    keys
}

struct Fixture {
    _temp: tempfile::TempDir,
    input: PathBuf,
    output: PathBuf,
}

fn refresh_sums(directory: &Path) {
    let names: Vec<String> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name != "SHA256SUMS.txt")
        .collect();
    write_checksums(directory, &names).unwrap();
}

fn fixture(signer: &TestSigner) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let input = root.join("input");
    let output = root.join("output");
    let targets = build_targets(&util::project_root()).unwrap();
    let release = release();
    for target in &targets {
        let directory = input.join(&target.id);
        fs::create_dir_all(&directory).unwrap();
        let mut names: Vec<String> = Vec::new();
        for name in common_release_files(VERSION) {
            fs::write(directory.join(&name), format!("Common fixture: {name}\n")).unwrap();
            names.push(name);
        }
        for name in installers(&target.id) {
            fs::write(
                directory.join(name),
                format!("Installer fixture: {}/{name}\n", target.id),
            )
            .unwrap();
            names.push(name.to_string());
        }
        if target.platform.starts_with("macos") {
            let name = mac_update_name(VERSION, target).unwrap();
            fs::write(
                directory.join(&name),
                format!("Updater fixture: {}", target.id),
            )
            .unwrap();
            names.push(name);
        }
        for name in &names {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".exe")
                || lower.ends_with(".msi")
                || lower.ends_with(".appimage")
                || lower.ends_with(".app.tar.gz")
            {
                let bytes = fs::read(directory.join(name)).unwrap();
                fs::write(directory.join(format!("{name}.sig")), signer.sign(&bytes)).unwrap();
            }
        }
        let all_names: Vec<String> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        let platforms =
            create_update_platforms(&directory, &all_names, target, VERSION, signer.public_key())
                .unwrap();
        let manifest = update_manifest(&release, platforms);
        fs::write(
            directory.join("latest.json"),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        refresh_sums(&directory);
    }
    Fixture {
        _temp: temp,
        input,
        output,
    }
}

fn merge(fixture: &Fixture, signer: &TestSigner) -> anyhow::Result<Vec<String>> {
    let targets = build_targets(&util::project_root()).unwrap();
    merge_release(
        &fixture.input,
        &fixture.output,
        VERSION,
        &targets,
        signer.public_key(),
    )
}

#[test]
fn installer_names_cover_windows_macos_and_linux_including_rpm() {
    for name in [
        "BackSwitch_0.1.0_x64-setup.exe",
        "BackSwitch_0.1.0_amd64.deb",
        "BackSwitch-0.1.0-1.x86_64.rpm",
        "BackSwitch_0.1.0_amd64.AppImage",
        "BackSwitch_0.1.0_aarch64.dmg",
        "BackSwitch_0.1.0_x64.dmg",
    ] {
        assert!(is_current_installer(name, VERSION), "{name}");
    }
    for name in [
        "BackSwitch_0.1.01_x64.dmg",
        "BackSwitch_0.1.0.1_x64.exe",
        "BackSwitch_0.1.0_x64.exe.sig",
        "backswitch-0.1.1-1.x86_64.rpm",
        "../ProxySwitch_0.1.0_x64.dmg",
        "caddy.exe",
    ] {
        assert!(!is_current_installer(name, VERSION), "{name}");
    }
}

#[test]
fn public_filenames_match_github_download_names_and_reject_renamed_characters() {
    let targets = build_targets(&util::project_root()).unwrap();
    let installer_names = published_installers(&targets);
    let published: Vec<String> = installer_names
        .iter()
        .map(|name| public_release_name(name).unwrap())
        .collect();
    assert_eq!(published, installer_names);
    for name in common_release_files(VERSION) {
        assert_eq!(public_release_name(&name).unwrap(), name);
    }
    for name in [
        "../outside.exe",
        ".hidden.exe",
        "BackSwitch#BackSwitch.exe",
        "BackSwitch\tBackSwitch.exe",
        "BackSwitch.exe.",
    ] {
        assert!(
            public_release_name(name)
                .unwrap_err()
                .to_string()
                .contains("Unsafe public release filename"),
            "{name}"
        );
    }
}

#[test]
fn collection_ignores_stale_bundles_other_versions_and_unrelated_executables() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let nested = root.join("rpm");
    fs::create_dir_all(&nested).unwrap();
    let current = nested.join("BackSwitch-0.1.0-1.x86_64.rpm");
    let stale = root.join("BackSwitch_0.1.0_x64-setup.exe");
    fs::write(&current, b"fixture").unwrap();
    fs::write(&stale, b"fixture").unwrap();
    fs::write(root.join("BackSwitch_0.0.9_x64.dmg"), b"fixture").unwrap();
    fs::write(root.join("caddy.exe"), b"fixture").unwrap();
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    let collected = collect_installers(root, VERSION, SystemTime::now()).unwrap();
    let names: Vec<String> = collected
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["BackSwitch-0.1.0-1.x86_64.rpm"]);
    let error = validate_installer_kinds(
        &["BackSwitch-0.1.0-1.x86_64.rpm".to_string()],
        &["deb".to_string(), "rpm".to_string(), "appimage".to_string()],
    )
    .unwrap_err();
    assert!(error.to_string().contains("Missing installer format"));
}

#[test]
fn publication_preserves_every_installer_and_emits_complete_sha256_manifest() {
    let signer = create_test_signer();
    let fixture = fixture(&signer);
    let names = merge(&fixture, &signer).unwrap();
    let targets = build_targets(&util::project_root()).unwrap();
    let mut expected = Vec::new();
    expected.extend(published_installers(&targets));
    expected.extend(published_updater_files(&targets));
    expected.extend(common_release_files(VERSION));
    expected.sort();

    assert_eq!(names, expected);
    let mut output_entries: Vec<String> = fs::read_dir(&fixture.output)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    output_entries.sort();
    let mut expected_entries = expected.clone();
    expected_entries.push("SHA256SUMS.txt".to_string());
    expected_entries.sort();
    assert_eq!(output_entries, expected_entries);

    let sums = fs::read_to_string(fixture.output.join("SHA256SUMS.txt")).unwrap();
    let lines: Vec<&str> = sums.trim().lines().collect();
    assert_eq!(lines.len(), expected.len());
    for line in lines {
        let (hash, name) = line.split_once("  ").unwrap();
        let bytes = fs::read(fixture.output.join(name)).unwrap();
        assert_eq!(hash, util::sha256_hex(&bytes));
    }

    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.output.join("latest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["version"], VERSION);
    let platforms = manifest["platforms"].as_object().unwrap();
    let mut keys: Vec<String> = platforms.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, published_platform_keys(&targets));
    for entry in platforms.values() {
        let url = entry["url"].as_str().unwrap();
        let name = url.rsplit('/').next().unwrap();
        assert!(expected.iter().any(|item| item == name), "{name}");
        let bytes = fs::read(fixture.output.join(name)).unwrap();
        let signature = entry["signature"].as_str().unwrap();
        verify_update_signature(&bytes, signature, signer.public_key()).unwrap();
        let signature_file =
            fs::read_to_string(fixture.output.join(format!("{name}.sig"))).unwrap();
        assert_eq!(signature, signature_file.trim());
    }
}

#[test]
fn publication_rejects_incomplete_inconsistent_altered_or_ambiguous_artifacts() {
    let signer = create_test_signer();
    let cases: Vec<(&str, fn(&Path), &str)> = vec![
        (
            "missing platform",
            |input| fs::remove_dir_all(input.join("windows-x64")).unwrap(),
            "Missing or unexpected platform",
        ),
        (
            "changed installer",
            |input| {
                fs::write(
                    input.join("linux-x64/BackSwitch_0.1.0_amd64.deb"),
                    b"altered",
                )
                .unwrap();
            },
            "Checksum mismatch",
        ),
        (
            "different common notices",
            |input| {
                let directory = input.join("linux-x64");
                fs::write(directory.join("LICENSE"), b"different").unwrap();
                refresh_sums(&directory);
            },
            "Common release file differs",
        ),
        (
            "missing RPM",
            |input| {
                let directory = input.join("linux-x64");
                fs::remove_file(directory.join("BackSwitch-0.1.0-1.x86_64.rpm")).unwrap();
                refresh_sums(&directory);
            },
            "Missing installer format: rpm",
        ),
        (
            "path traversal",
            |input| {
                fs::write(
                    input.join("windows-x64/SHA256SUMS.txt"),
                    format!("{}  ../outside.txt\n", "0".repeat(64)),
                )
                .unwrap();
            },
            "Invalid checksums",
        ),
        (
            "unsigned updater",
            |input| {
                let directory = input.join("windows-x64");
                fs::remove_file(directory.join("BackSwitch_0.1.0_x64-setup.exe.sig")).unwrap();
                refresh_sums(&directory);
            },
            "Missing updater signature",
        ),
        (
            "signed payload changed with checksums regenerated",
            |input| {
                let directory = input.join("windows-x64");
                fs::write(
                    directory.join("BackSwitch_0.1.0_x64-setup.exe"),
                    b"altered but hashed",
                )
                .unwrap();
                refresh_sums(&directory);
            },
            "Updater signature verification failed",
        ),
        (
            "update URL points outside release assets",
            |input| {
                let directory = input.join("windows-x64");
                let path = directory.join("latest.json");
                let mut manifest: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
                manifest["platforms"]["windows-x86_64"]["url"] =
                    serde_json::json!("https://example.com/unsigned.exe");
                fs::write(&path, serde_json::to_string(&manifest).unwrap()).unwrap();
                refresh_sums(&directory);
            },
            "Invalid update manifest",
        ),
    ];
    for (name, mutate, expected_error) in cases {
        let fixture = fixture(&signer);
        mutate(&fixture.input);
        let error = merge(&fixture, &signer).unwrap_err();
        assert!(
            error.to_string().contains(expected_error),
            "{name}: {error:#}"
        );
        assert!(!fixture.output.exists(), "{name}: output should not exist");
    }
}

#[test]
fn publication_does_not_overwrite_existing_output_directory() {
    let signer = create_test_signer();
    let fixture = fixture(&signer);
    fs::create_dir_all(&fixture.output).unwrap();
    fs::write(fixture.output.join("existing.txt"), b"preserve").unwrap();
    let error = merge(&fixture, &signer).unwrap_err();
    assert!(error.to_string().contains("不会覆盖"));
    assert_eq!(
        fs::read(fixture.output.join("existing.txt")).unwrap(),
        b"preserve"
    );
}

#[test]
fn updater_rejects_another_signing_key_and_altered_trusted_comments() {
    let signer = create_test_signer();
    let bytes = b"Update payload";
    let signature = signer.sign(bytes);
    verify_update_signature(bytes, &signature, signer.public_key()).unwrap();
    let error =
        verify_update_signature(bytes, &signature, another_test_signer().public_key()).unwrap_err();
    assert!(error.to_string().contains("Invalid updater signature"));

    let text = String::from_utf8(STANDARD.decode(signature.trim()).unwrap()).unwrap();
    let changed_text = text.replace("timestamp:1", "timestamp:2");
    let changed = STANDARD.encode(changed_text.as_bytes());
    let error = verify_update_signature(bytes, &changed, signer.public_key()).unwrap_err();
    assert!(error
        .to_string()
        .contains("Updater signature verification failed"));
    assert!(!UPDATER_PUBLIC_KEY.is_empty());
}

#[test]
fn macos_collection_rejects_stale_archives_and_absent_signatures() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("macos");
    fs::create_dir_all(&directory).unwrap();
    let archive = directory.join("BackSwitch.app.tar.gz");
    fs::write(&archive, b"fixture").unwrap();
    let started_at = SystemTime::now();
    let error = collect_mac_update(temp.path(), started_at, "BackSwitch").unwrap_err();
    assert!(error.to_string().contains("Missing fresh macOS updater"));
    fs::write(
        directory.join("BackSwitch.app.tar.gz.sig"),
        b"fixture signature",
    )
    .unwrap();
    assert_eq!(
        collect_mac_update(temp.path(), started_at, "BackSwitch").unwrap(),
        archive
    );
    fs::File::options()
        .write(true)
        .open(&archive)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    let error = collect_mac_update(temp.path(), SystemTime::now(), "BackSwitch").unwrap_err();
    assert!(error
        .to_string()
        .contains("Missing fresh macOS updater archive"));
}

#[test]
fn local_windows_builds_may_select_one_installer_without_announcing_nonexistent_format() {
    let signer = create_test_signer();
    let fixture = fixture(&signer);
    let targets = build_targets(&util::project_root()).unwrap();
    let target = targets
        .iter()
        .find(|target| target.id == "windows-x64")
        .unwrap();
    let directory = fixture.input.join(&target.id);
    let msi = "BackSwitch_0.1.0_x64_en-US.msi";
    fs::write(directory.join(msi), b"MSI fixture").unwrap();
    fs::write(
        directory.join(format!("{msi}.sig")),
        signer.sign(b"MSI fixture"),
    )
    .unwrap();
    let msi_target = BuildTarget {
        bundles: vec!["msi".to_string()],
        ..target.clone()
    };
    let platforms = create_update_platforms(
        &directory,
        &[msi.to_string(), format!("{msi}.sig")],
        &msi_target,
        VERSION,
        signer.public_key(),
    )
    .unwrap();
    let keys: Vec<&String> = platforms.keys().collect();
    assert_eq!(keys, vec!["windows-x86_64", "windows-x86_64-msi"]);
    assert!(platforms["windows-x86_64"].url.ends_with(".msi"));
}
