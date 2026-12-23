use backswitch_tools::release_artifacts::is_current_installer;
use backswitch_tools::release_notes::{extract_release, validate_release_tag, validate_versions};

const CARGO: &str = "[package]\nname = \"backswitch\"\nversion = \"2.1.0\"\n\n[dependencies]\n";
const LOCK: &str = "[[package]]\nname = \"backswitch\"\nversion = \"2.1.0\"\n";

#[test]
fn release_tags_must_match_the_exact_application_version() {
    assert!(validate_release_tag("v2.1.1", "2.1.1").is_ok());
    assert!(validate_release_tag("v2.1.0", "2.1.1").is_err());
    assert!(validate_release_tag("2.1.1", "2.1.1").is_err());
}

#[test]
fn release_requires_matching_application_versions_including_cargo_lock() {
    assert_eq!(validate_versions(CARGO, LOCK).unwrap(), "2.1.0");
    let wrong_cargo = CARGO.replace("2.1.0", "2.0.4");
    assert!(validate_versions(&wrong_cargo, LOCK).is_err());
    let wrong_lock = LOCK.replace("2.1.0", "2.0.4");
    assert!(validate_versions(CARGO, &wrong_lock).is_err());
}

#[test]
fn release_notes_contain_only_requested_version_and_preserve_markdown() {
    let changelog = "# 更新日志\n\n## [2.1.0] - 2026-10-20\n\n### 新增\n\n- 项目请求记录\n\n## [2.0.4] - 2026-10-19\n\n- 历史变更\n";
    let result = extract_release(changelog, "2.1.0").unwrap();
    assert!(result.markdown.contains("### 新增\n\n- 项目请求记录"));
    assert!(!result.markdown.contains("历史变更"));
}

#[test]
fn missing_duplicate_unfinished_or_incorrectly_dated_entries_are_rejected() {
    for changelog in [
        "## [2.0.4] - 2026-10-20\n- 旧版本",
        "## [2.1.0] - 2026-10-20\n- TODO\n",
        "## [2.1.0] - 2026-10-20\n",
        "## [2.1.0] - 2026-10-20\n- 新增记录\n## [2.1.0] - 2026-10-20\n- 重复记录\n",
        "## [2.1.0] - 2026-02-30\n- 新增记录\n",
        "## [2.2.0] - 2026-10-20\n- 更新记录\n## [2.1.0] - 2026-10-19\n- 上次记录\n",
    ] {
        assert!(extract_release(changelog, "2.1.0").is_err(), "{changelog}");
    }
}

#[test]
fn old_installers_and_unrelated_executables_are_excluded() {
    assert!(is_current_installer(
        "Caddy Proxy Tools_2.1.0_x64-setup.exe",
        "2.1.0"
    ));
    assert!(is_current_installer(
        "Caddy Proxy Tools_2.1.0_x64_en-US.msi",
        "2.1.0"
    ));
    assert!(!is_current_installer(
        "Caddy Proxy Tools_2.0.4_x64-setup.exe",
        "2.1.0"
    ));
    assert!(!is_current_installer(
        "Caddy Proxy Tools_2.1.0_x64-setup.exe.sig",
        "2.1.0"
    ));
    assert!(!is_current_installer("caddy.exe", "2.1.0"));
}
