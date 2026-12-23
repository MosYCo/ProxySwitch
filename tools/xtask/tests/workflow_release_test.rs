use backswitch_tools::util;
use backswitch_tools::workflow_release::{validate_published_assets, validate_release_draft};
use serde_json::json;
use std::fs;

#[test]
fn existing_release_check_allows_only_missing_or_draft_releases() {
    assert!(validate_release_draft(404, &serde_json::Value::Null).is_ok());
    assert!(validate_release_draft(200, &json!({ "draft": true })).is_ok());
    let error = validate_release_draft(200, &json!({ "draft": false })).unwrap_err();
    assert!(error.to_string().contains("already public"));
    let error = validate_release_draft(500, &serde_json::Value::Null).unwrap_err();
    assert!(error
        .to_string()
        .contains("Cannot check existing release (500)"));
}

#[test]
fn uploaded_assets_must_match_files_bytes_state_size_and_digest() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("a.bin"), b"alpha").unwrap();
    fs::write(directory.path().join("b.txt"), b"beta").unwrap();
    let asset = |name: &str, bytes: &[u8]| {
        json!({
            "name": name,
            "size": bytes.len(),
            "state": "uploaded",
            "digest": format!("sha256:{}", util::sha256_hex(bytes)),
        })
    };
    let assets = vec![asset("a.bin", b"alpha"), asset("b.txt", b"beta")];
    validate_published_assets(&assets, directory.path()).unwrap();

    let incomplete = vec![asset("a.bin", b"alpha")];
    let error = validate_published_assets(&incomplete, directory.path()).unwrap_err();
    assert!(error.to_string().contains("incomplete"));

    let mut missing = assets.clone();
    missing[1]["name"] = json!("other.txt");
    let error = validate_published_assets(&missing, directory.path()).unwrap_err();
    assert!(error
        .to_string()
        .contains("Invalid uploaded release asset: b.txt"));

    let mut wrong_state = assets.clone();
    wrong_state[0]["state"] = json!("starter");
    let error = validate_published_assets(&wrong_state, directory.path()).unwrap_err();
    assert!(error
        .to_string()
        .contains("Invalid uploaded release asset: a.bin"));

    let mut wrong_size = assets.clone();
    wrong_size[0]["size"] = json!(1);
    let error = validate_published_assets(&wrong_size, directory.path()).unwrap_err();
    assert!(error
        .to_string()
        .contains("Invalid uploaded release asset: a.bin"));

    let mut wrong_digest = assets.clone();
    wrong_digest[0]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
    let error = validate_published_assets(&wrong_digest, directory.path()).unwrap_err();
    assert!(error
        .to_string()
        .contains("Invalid uploaded release asset: a.bin"));

    let mut no_digest = assets;
    no_digest[0].as_object_mut().unwrap().remove("digest");
    validate_published_assets(&no_digest, directory.path()).unwrap();
}
