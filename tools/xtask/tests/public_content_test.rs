use backswitch_tools::public_content::inspect_public_file;
use backswitch_tools::util;
use std::fs;

#[test]
fn public_content_findings_identify_locations_without_exposing_a_secret() {
    let secret = format!("ghp_{}", "a".repeat(36));
    let content = format!("first line\n{secret}");
    let findings = inspect_public_file("src/example.ts", content.as_bytes(), "");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].rule, "github-token");
    assert_eq!(findings[0].line, 2);
    assert!(!format!("{:?}", findings).contains(&secret));
}

#[test]
fn only_the_exact_documented_tls_fixture_may_contain_a_private_identity() {
    let bytes = [0u8, 1, 2, 3];
    let fixture_hash = util::sha256_hex(&bytes);
    assert!(
        inspect_public_file("tests/fixtures/health-test.p12", &bytes, &fixture_hash).is_empty()
    );
    let changed = inspect_public_file("tests/fixtures/health-test.p12", &[0, 9], &fixture_hash);
    assert_eq!(changed[0].rule, "changed-test-identity");
    let other = inspect_public_file("tests/another.p12", &bytes, &fixture_hash);
    assert_eq!(other[0].rule, "private-file");
    let env = inspect_public_file(".env.production", b"setting=value", &fixture_hash);
    assert_eq!(env[0].rule, "private-file");
    let fixture_path = util::project_root().join("tests/fixtures/health-test.p12");
    if let Ok(bytes) = fs::read(fixture_path) {
        let hash =
            util::read_string(&util::project_root().join("tests/fixtures/health-test.p12.sha256"))
                .unwrap();
        assert!(
            inspect_public_file("tests/fixtures/health-test.p12", &bytes, hash.trim()).is_empty()
        );
    }
}
