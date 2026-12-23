use backswitch_tools::download::{ensure_caddy, pinned_release, verify_digest, PinnedRelease};
use backswitch_tools::util;
use std::collections::BTreeMap;
use std::fs;

fn zip(bytes: &[u8]) -> Vec<u8> {
    let name = b"caddy.exe";
    let mut local = vec![0u8; 30];
    local[0..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
    local[18..22].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    local[22..26].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    local[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
    let mut central = vec![0u8; 46];
    central[0..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
    central[20..24].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    central[24..28].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    central[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
    let mut end = vec![0u8; 22];
    end[0..4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
    end[8..10].copy_from_slice(&1u16.to_le_bytes());
    end[10..12].copy_from_slice(&1u16.to_le_bytes());
    end[12..16].copy_from_slice(&((central.len() + name.len()) as u32).to_le_bytes());
    end[16..20].copy_from_slice(&((local.len() + name.len() + bytes.len()) as u32).to_le_bytes());
    let mut archive = Vec::new();
    archive.extend_from_slice(&local);
    archive.extend_from_slice(name);
    archive.extend_from_slice(bytes);
    archive.extend_from_slice(&central);
    archive.extend_from_slice(name);
    archive.extend_from_slice(&end);
    archive
}

fn release(executable: &[u8], archive: &[u8]) -> PinnedRelease {
    let pinned = pinned_release(&util::project_root()).expect("pinned release");
    let mut targets = BTreeMap::new();
    targets.insert(
        "windows".to_string(),
        backswitch_tools::download::CaddyTarget {
            archive: "fixture.zip".to_string(),
            binary: "caddy-test.exe".to_string(),
            archive_sha512: util::sha512_hex(archive),
            archive_sha256: util::sha256_hex(archive),
            binary_sha256: util::sha256_hex(executable),
        },
    );
    PinnedRelease {
        version: pinned.version,
        checksums_url: None,
        targets,
    }
}

#[test]
fn verified_cached_binaries_work_offline_but_modified_cache_is_not_trusted() {
    let directory = tempfile::tempdir().unwrap();
    let bytes = b"verified executable";
    let archive = zip(bytes);
    let spec = release(bytes, &archive);
    fs::write(directory.path().join("caddy-test.exe"), bytes).unwrap();
    let fail_fetch =
        |_: &str| -> anyhow::Result<Vec<u8>> { anyhow::bail!("network should not be used") };
    ensure_caddy("windows", &spec, directory.path(), &fail_fetch).unwrap();

    fs::write(directory.path().join("caddy-test.exe"), b"modified cache").unwrap();
    let downloaded = std::cell::Cell::new(0);
    let fetch = |_: &str| -> anyhow::Result<Vec<u8>> {
        downloaded.set(downloaded.get() + 1);
        Ok(archive.clone())
    };
    ensure_caddy("windows", &spec, directory.path(), &fetch).unwrap();
    assert_eq!(downloaded.get(), 1);
    assert_eq!(
        fs::read(directory.path().join("caddy-test.exe")).unwrap(),
        bytes
    );
}

#[test]
fn bad_archives_and_wrong_executables_preserve_cache_and_cleanup_temporary_files() {
    let directory = tempfile::tempdir().unwrap();
    let bytes = b"expected executable";
    let archive = zip(bytes);
    let spec = release(bytes, &archive);
    let old = b"existing cache";
    fs::write(directory.path().join("caddy-test.exe"), old).unwrap();

    let tampered_fetch = |_: &str| -> anyhow::Result<Vec<u8>> { Ok(b"tampered archive".to_vec()) };
    let error = ensure_caddy("windows", &spec, directory.path(), &tampered_fetch).unwrap_err();
    assert!(error.to_string().contains("SHA512 checksum mismatch"));

    let wrong_bytes = b"unexpected executable";
    let wrong_archive = zip(wrong_bytes);
    let wrong_spec = release(bytes, &wrong_archive);
    let wrong_fetch = |_: &str| -> anyhow::Result<Vec<u8>> { Ok(wrong_archive.clone()) };
    let error = ensure_caddy("windows", &wrong_spec, directory.path(), &wrong_fetch).unwrap_err();
    assert!(error.to_string().contains("SHA256 checksum mismatch"));

    assert_eq!(
        fs::read(directory.path().join("caddy-test.exe")).unwrap(),
        old
    );
    let entries: Vec<String> = fs::read_dir(directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["caddy-test.exe"]);
}

#[test]
fn unsupported_platforms_fail_before_download() {
    let release = pinned_release(&util::project_root()).unwrap();
    let fetch = |_: &str| -> anyhow::Result<Vec<u8>> { anyhow::bail!("unexpected download") };
    let directory = tempfile::tempdir().unwrap();
    let error = ensure_caddy("unknown", &release, directory.path(), &fetch).unwrap_err();
    assert!(error.to_string().contains("unsupported platform"));
    assert!(verify_digest(b"abc", &util::sha256_hex(b"abc"), "sha256").is_ok());
}
