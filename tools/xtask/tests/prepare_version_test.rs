use backswitch_tools::prepare_version::{next_version, plan_version};
use std::collections::BTreeMap;

fn files() -> BTreeMap<String, String> {
    [
        (
            "Cargo.toml",
            "[package]\nname = \"backswitch\"\nversion = \"0.2.1\"\n\n[dependencies]\nother = \"0.2.1\"\n",
        ),
        (
            "Cargo.lock",
            "[[package]]\nname = \"other\"\nversion = \"0.2.1\"\n\n[[package]]\nname = \"backswitch\"\nversion = \"0.2.1\"\ndependencies = []\n",
        ),
        (
            "CHANGELOG.md",
            "# 更新日志\n\n## [未发布]\n\n### 修复\n\n- 修复代理环境切换。\n\n## [0.2.1] - 2026-10-22\n\n- 保留旧版本说明。\n",
        ),
    ]
    .iter()
    .map(|(name, content)| (name.to_string(), content.to_string()))
    .collect()
}

#[test]
fn version_preparation_advances_semver_and_rejects_rollback_duplicates_and_malformed_versions() {
    assert_eq!(next_version("0.2.1", "patch").unwrap(), "0.2.2");
    assert_eq!(next_version("0.2.1", "minor").unwrap(), "0.3.0");
    assert_eq!(next_version("0.2.1", "major").unwrap(), "1.0.0");
    assert_eq!(next_version("0.2.1", "0.2.5").unwrap(), "0.2.5");
    for version in [
        "0.2.1",
        "0.1.9",
        "v0.2.2",
        "0.02.2",
        "0.2.2-beta.1",
        "0.2.9007199254740992",
    ] {
        assert!(
            next_version("0.2.1", version).is_err(),
            "should reject {version}"
        );
    }
}

#[test]
fn version_preparation_changes_only_application_versions_and_preserves_release_notes() {
    let source = files();
    let original = source.clone();
    let plan = plan_version(&source, "patch", "2026-10-23").unwrap();
    assert_eq!(plan.version, "0.2.2");
    assert_eq!(plan.branch, "codex/prepare-0.2.2");
    assert!(plan.files["Cargo.toml"].contains("other = \"0.2.1\""));
    assert!(plan.files["Cargo.lock"].contains("name = \"other\"\nversion = \"0.2.1\""));
    assert!(plan.files["Cargo.lock"]
        .contains("name = \"backswitch\"\nversion = \"0.2.2\"\ndependencies = []"));
    assert!(!plan.files["Cargo.lock"].contains("\"\""));
    assert!(plan.files["CHANGELOG.md"].contains("## [0.2.2] - 2026-10-23"));
    assert!(plan.files["CHANGELOG.md"].contains("## [0.2.1] - 2026-10-22\n\n- 保留旧版本说明。"));
    assert!(!plan.notes.contains("保留旧版本说明"));
    assert_eq!(source, original, "planning does not mutate sources");

    let crlf_source: BTreeMap<String, String> = files()
        .into_iter()
        .map(|(name, content)| (name, content.replace('\n', "\r\n")))
        .collect();
    let crlf = plan_version(&crlf_source, "patch", "2026-10-23").unwrap();
    assert!(crlf.files["Cargo.toml"].contains("version = \"0.2.2\""));
    assert!(crlf.files["Cargo.lock"]
        .contains("name = \"backswitch\"\r\nversion = \"0.2.2\"\r\ndependencies = []"));
    assert!(!crlf.files["Cargo.lock"].contains("\"\""));
}

#[test]
fn version_preparation_refuses_inconsistent_sources_invalid_dates_and_unfinished_notes() {
    let mutations: Vec<fn(&mut BTreeMap<String, String>)> = vec![
        |source| {
            source.insert(
                "Cargo.lock".to_string(),
                source["Cargo.lock"].replace("version = \"0.2.1\"", "version = \"0.2.0\""),
            );
        },
        |source| {
            source.insert(
                "CHANGELOG.md".to_string(),
                source["CHANGELOG.md"].replace("修复代理环境切换。", "TODO"),
            );
        },
        |source| {
            source.insert(
                "CHANGELOG.md".to_string(),
                source["CHANGELOG.md"].replace("## [未发布]", "## [0.2.2] - 2026-10-23"),
            );
        },
        |source| {
            source.insert(
                "CHANGELOG.md".to_string(),
                format!("{}\n## [未发布]\n- 重复记录\n", source["CHANGELOG.md"]),
            );
        },
        |source| {
            source.insert(
                "CHANGELOG.md".to_string(),
                format!(
                    "{}\n## [0.2.2] - 2026-10-23\n- 重复版本\n",
                    source["CHANGELOG.md"]
                ),
            );
        },
    ];
    for mutate in mutations {
        let mut source = files();
        mutate(&mut source);
        assert!(plan_version(&source, "patch", "2026-10-23").is_err());
    }
    assert!(plan_version(&files(), "patch", "2026-02-30").is_err());
}
