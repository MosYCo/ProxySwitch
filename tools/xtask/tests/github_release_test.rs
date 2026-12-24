use backswitch_tools::github_release::{
    assert_checks, assert_merge_ready, github_repository, merge_method,
};
use serde_json::{json, Value};

fn head() -> String {
    "a".repeat(40)
}

fn base() -> String {
    "b".repeat(40)
}

fn repository() -> &'static str {
    "example/ProxySwitch"
}

fn job(name: &str, conclusion: &str) -> Value {
    json!({ "name": name, "status": "completed", "conclusion": conclusion })
}

fn ready() -> Value {
    let jobs: Vec<Value> = [
        "plan",
        "Check (windows-x64)",
        "Check (linux-x64)",
        "Checks passed",
    ]
    .iter()
    .map(|name| job(name, "success"))
    .collect();
    json!({
        "pr": {
            "number": 12,
            "state": "open",
            "draft": false,
            "head": { "ref": "develop", "sha": head(), "repo": { "full_name": repository() } },
            "base": { "ref": "master", "sha": base() },
            "mergeable": true,
            "mergeable_state": "clean"
        },
        "run": {
            "event": "push",
            "head_branch": "develop",
            "repository": { "full_name": repository() },
            "head_sha": head(),
            "pull_requests": [],
            "status": "completed",
            "conclusion": "success"
        },
        "jobs": jobs,
        "statuses": { "statuses": [], "state": "pending" },
        "reviews": [],
        "threads": { "pageInfo": { "hasNextPage": false }, "nodes": [] },
        "target": { "commit": { "sha": base() } }
    })
}

fn check(snapshot: &Value) -> anyhow::Result<()> {
    assert_merge_ready(snapshot, &head(), &base(), repository())
}

fn check_snapshot(snapshot: &Value) -> anyhow::Result<()> {
    assert_checks(
        snapshot.get("run"),
        snapshot["jobs"].as_array().unwrap(),
        snapshot.get("pr"),
        snapshot
            .get("files")
            .and_then(Value::as_array)
            .map(Vec::as_slice),
    )
}

fn docs() -> Value {
    let mut data = ready();
    data["pr"]["head"]["ref"] = json!("codex/docs");
    data["pr"]["base"]["ref"] = json!("develop");
    data["run"] = json!({
        "event": "pull_request",
        "head_sha": head(),
        "pull_requests": [{ "number": 12 }],
        "status": "completed",
        "conclusion": "success"
    });
    data["files"] = json!([
        { "filename": "docs/USAGE.md" },
        { "filename": "README.md" },
        { "filename": "LICENSE" }
    ]);
    data["pr"]["changed_files"] = json!(3);
    data["jobs"] = json!([job("plan", "success"), job("Checks passed", "success")]);
    data
}

fn version_prep() -> Value {
    let mut data = ready();
    data["pr"]["number"] = json!(13);
    data["pr"]["head"]["ref"] = json!("codex/prepare-0.4.2");
    data["pr"]["base"]["ref"] = json!("develop");
    data["pr"]["changed_files"] = json!(5);
    data["run"] = json!({
        "event": "pull_request",
        "head_sha": head(),
        "pull_requests": [{ "number": 13 }],
        "status": "completed",
        "conclusion": "success"
    });
    data["files"] = json!([
        { "filename": "Cargo.toml" },
        { "filename": "Cargo.lock" },
        { "filename": "CHANGELOG.md" },
        { "filename": "docs/releases/0.4.2.md" },
        { "filename": "docs/releases/RELEASE_NOTES.md" }
    ]);
    data["jobs"] = json!([
        job("plan", "success"),
        job("Check (${{ matrix.id }})", "skipped"),
        job("Checks passed", "success")
    ]);
    data
}

fn assert_ok(result: anyhow::Result<()>, label: &str) {
    assert!(result.is_ok(), "{label}: {:?}", result.err());
}

fn assert_err(result: anyhow::Result<()>, label: &str) {
    assert!(result.is_err(), "{label} should fail");
}

#[test]
fn release_tooling_uses_github_remotes_without_embedded_credentials() {
    assert_eq!(
        github_repository("https://github.com/example/ProxySwitch.git").unwrap(),
        repository()
    );
    assert_eq!(
        github_repository("git@github.com:example/ProxySwitch.git").unwrap(),
        repository()
    );
    for remote in [
        "https://gitlab.example.com/example/ProxySwitch.git",
        "https://user:secret@github.com/example/ProxySwitch.git",
        "https://github.com/example/ProxySwitch/tree/master",
    ] {
        assert!(github_repository(remote).is_err(), "{remote}");
    }
    let ready = ready();
    assert_eq!(merge_method(&ready["pr"]).unwrap(), "merge");
    assert_eq!(
        merge_method(
            &json!({ "head": { "ref": "codex/prepare-0.2.2" }, "base": { "ref": "develop" } })
        )
        .unwrap(),
        "squash"
    );
    assert!(merge_method(
        &json!({ "head": { "ref": "codex/something" }, "base": { "ref": "master" } })
    )
    .is_err());
}

#[test]
fn verified_documentation_pr_may_omit_skipped_matrix_jobs_or_report_placeholder() {
    let docs = docs();
    assert_ok(check_snapshot(&docs), "docs only");
    let mut placeholder = docs.clone();
    placeholder["jobs"] = json!([
        job("plan", "success"),
        job("Check (${{ matrix.id }})", "skipped"),
        job("Check (windows-x64)", "skipped"),
        job("Checks passed", "success")
    ]);
    assert_ok(check_snapshot(&placeholder), "placeholder");
}

#[test]
fn skipped_jobs_are_not_evidence_that_a_pr_changes_only_documentation() {
    let mutations: Vec<fn(&mut Value)> = vec![
        |data| {
            data.as_object_mut().unwrap().remove("files");
        },
        |data| {
            data["pr"].as_object_mut().unwrap().remove("changed_files");
        },
        |data| data["run"]["event"] = json!("push"),
        |data| {
            data["files"] = json!([]);
            data["pr"]["changed_files"] = json!(0);
        },
        |data| {
            data["files"].as_array_mut().unwrap().pop();
        },
        |data| data["run"]["pull_requests"][0]["number"] = json!(13),
        |data| data["run"]["head_sha"] = json!("c".repeat(40)),
        |data| data["files"][1] = data["files"][0].clone(),
        |data| data["files"][0]["previous_filename"] = json!("src/app.rs"),
        |data| data["files"][0]["filename"] = json!("src/main.rs"),
        |data| data["files"][0]["filename"] = json!("docs-other/config.json"),
        |data| data["files"][0]["filename"] = json!("src/LICENSE"),
        |data| data["files"][0]["filename"] = json!("README.md.js"),
    ];
    for (index, mutate) in mutations.iter().enumerate() {
        let mut data = docs();
        mutate(&mut data);
        let label = format!("mutation {index}");
        assert_err(check_snapshot(&data), &label);
        data["jobs"] = json!([
            job("plan", "success"),
            job("Check (windows-x64)", "skipped"),
            job("Checks passed", "success")
        ]);
        assert_err(check_snapshot(&data), &label);
    }
}

#[test]
fn renamed_files_require_complete_original_path_and_matching_run_source() {
    let mut renamed = docs();
    renamed["files"][0] = json!({ "filename": "docs/USAGE.md", "previous_filename": "src/app.rs" });
    assert_err(check_snapshot(&renamed), "declared source path");

    let mut renamed = docs();
    renamed["files"][0] = json!({ "status": "renamed", "filename": "docs/USAGE.md" });
    assert_err(check_snapshot(&renamed), "missing previous filename");
    renamed["files"][0]["previous_filename"] = json!("");
    assert_err(check_snapshot(&renamed), "empty previous filename");
    renamed["files"][0]["previous_filename"] = json!("src/app.rs");
    assert_err(check_snapshot(&renamed), "source path is not docs");
    renamed["files"][0]["previous_filename"] = json!("docs/old-USAGE.md");
    assert_ok(check_snapshot(&renamed), "documentation rename");
    renamed["files"][0]
        .as_object_mut()
        .unwrap()
        .remove("status");
    assert_ok(
        check_snapshot(&renamed),
        "declared docs source remains docs",
    );

    let mut fallback = docs();
    fallback["run"]["pull_requests"] = json!([]);
    fallback["run"]["head_branch"] = json!("codex/docs");
    fallback["run"]["repository"] = json!({ "full_name": repository() });
    assert_ok(check_snapshot(&fallback), "fallback branch");
    fallback["run"]["head_repository"] = json!({ "full_name": "stranger/ProxySwitch" });
    assert_err(check_snapshot(&fallback), "contradictory head repository");
    fallback["run"]["head_repository"] = json!({ "full_name": repository() });
    assert_ok(check_snapshot(&fallback), "matching fallback");

    let mut associated = docs();
    associated["run"]["head_repository"] = json!({ "full_name": "stranger/ProxySwitch" });
    assert_err(
        check_snapshot(&associated),
        "associated run from another repository",
    );
}

#[test]
fn documentation_skips_require_completed_jobs_successful_plan_and_gate() {
    for name in ["plan", "Checks passed"] {
        for patch in [
            json!({ "status": "in_progress" }),
            json!({ "conclusion": "failure" }),
            json!({ "conclusion": "cancelled" }),
        ] {
            let mut data = docs();
            let jobs = data["jobs"].as_array_mut().unwrap();
            let target = jobs
                .iter_mut()
                .find(|candidate| candidate["name"] == json!(name))
                .unwrap();
            for (key, value) in patch.as_object().unwrap() {
                target[key] = value.clone();
            }
            assert_err(check_snapshot(&data), &format!("{name}: {patch}"));
        }
        let mut missing = docs();
        missing["jobs"]
            .as_array_mut()
            .unwrap()
            .retain(|candidate| candidate["name"] != json!(name));
        assert_err(check_snapshot(&missing), name);
    }
    for extra in [
        job("Check (windows-x64)", "success"),
        job("Check (linux-x64)", "failure"),
        job("unexpected", "success"),
    ] {
        let mut data = docs();
        data["jobs"] = json!([
            job("plan", "success"),
            extra,
            job("Checks passed", "success")
        ]);
        assert_err(check_snapshot(&data), "unexpected docs job");
    }
}

#[test]
fn version_preparation_pr_is_lightweight_only_for_version_files() {
    let data = version_prep();
    assert_ok(check_snapshot(&data), "version preparation");

    let mut placeholder = data.clone();
    placeholder["jobs"] = json!([
        job("plan", "success"),
        job("Check (windows-x64)", "skipped"),
        job("Check (linux-x64)", "skipped"),
        job("Checks passed", "success")
    ]);
    assert_ok(check_snapshot(&placeholder), "explicit skipped jobs");

    let mutations: Vec<fn(&mut Value)> = vec![
        |data| data["files"][0]["filename"] = json!("src/main.rs"),
        |data| data["files"][3]["filename"] = json!("docs/releases/notes.md"),
        |data| data["files"][3]["previous_filename"] = json!("src/main.rs"),
        |data| {
            data["files"].as_array_mut().unwrap().pop();
        },
        |data| {
            data["files"] = json!([]);
            data["pr"]["changed_files"] = json!(0);
        },
        |data| data["pr"]["head"]["ref"] = json!("codex/feature"),
        |data| data["pr"]["base"]["ref"] = json!("master"),
        |data| data["run"]["event"] = json!("push"),
        |data| data["run"]["head_sha"] = json!("c".repeat(40)),
        |data| data["jobs"][1] = job("Check (windows-x64)", "success"),
        |data| data["jobs"][1] = job("Check (windows-x64)", "failure"),
    ];
    for (index, mutate) in mutations.iter().enumerate() {
        let mut candidate = data.clone();
        mutate(&mut candidate);
        assert_err(
            check_snapshot(&candidate),
            &format!("version prep mutation {index}"),
        );
    }
}

#[test]
fn release_pr_reuses_develop_push_ci_and_accepts_lightweight_pr_check() {
    let ready = ready();
    assert_ok(check(&ready), "reused develop push CI");
    assert_ok(check_snapshot(&ready), "full push CI");

    let mut lightweight = ready.clone();
    lightweight["run"] = json!({
        "event": "pull_request",
        "head_sha": head(),
        "pull_requests": [{ "number": 12 }],
        "status": "completed",
        "conclusion": "success"
    });
    lightweight["jobs"] = json!([
        job("plan", "success"),
        job("Check (windows-x64)", "skipped"),
        job("Checks passed", "success")
    ]);
    assert_ok(check_snapshot(&lightweight), "lightweight release PR check");
}

#[test]
fn push_or_tag_cannot_use_documentation_shortcut() {
    let run = json!({
        "event": "push",
        "head_branch": "master",
        "status": "completed",
        "conclusion": "success"
    });
    let docs = docs();
    let jobs = vec![job("plan", "success"), job("Checks passed", "success")];
    assert!(assert_checks(
        Some(&run),
        &jobs,
        Some(&docs["pr"]),
        docs["files"].as_array().map(Vec::as_slice)
    )
    .is_err());
    let all: Vec<Value> = [
        "plan",
        "Check (windows-x64)",
        "Check (linux-x64)",
        "Checks passed",
    ]
    .iter()
    .map(|name| job(name, "success"))
    .collect();
    assert!(assert_checks(Some(&run), &all, None, None).is_ok());
}

#[test]
fn normal_prs_and_pushes_require_all_configured_targets() {
    for (event, branch) in [
        ("pull_request", "develop"),
        ("push", "master"),
        ("push", "v1.2.3"),
    ] {
        let run = json!({
            "event": event,
            "head_branch": branch,
            "status": "completed",
            "conclusion": "success"
        });
        let required = [
            "plan",
            "Check (windows-x64)",
            "Check (linux-x64)",
            "Checks passed",
        ];
        let jobs: Vec<Value> = required.iter().map(|name| job(name, "success")).collect();
        assert_ok(assert_checks(Some(&run), &jobs, None, None), branch);
        let mut in_progress = run.clone();
        in_progress["status"] = json!("in_progress");
        assert_err(assert_checks(Some(&in_progress), &jobs, None, None), branch);
        let mut failed = run.clone();
        failed["conclusion"] = json!("failure");
        assert_err(assert_checks(Some(&failed), &jobs, None, None), branch);
        for name in &required {
            let others: Vec<Value> = jobs
                .iter()
                .filter(|item| item["name"] != json!(name))
                .cloned()
                .collect();
            assert_err(assert_checks(Some(&run), &others, None, None), name);
            for invalid in [
                job(name, "skipped"),
                job(name, "failure"),
                job(name, "cancelled"),
                json!({ "name": name, "status": "in_progress", "conclusion": "success" }),
            ] {
                let mut candidate = others.clone();
                candidate.push(invalid);
                assert_err(assert_checks(Some(&run), &candidate, None, None), name);
            }
        }
    }
}

#[test]
fn protected_release_merge_refuses_stale_reviews_changed_branches_incomplete_ci_and_unresolved_discussions(
) {
    assert_ok(check(&ready()), "ready");
    let mutations: Vec<fn(&mut Value)> = vec![
        |data| data["pr"]["head"]["sha"] = json!("c".repeat(40)),
        |data| data["pr"]["base"]["sha"] = json!("c".repeat(40)),
        |data| data["target"]["commit"]["sha"] = json!("c".repeat(40)),
        |data| data["pr"]["head"]["repo"]["full_name"] = json!("stranger/ProxySwitch"),
        |data| data["pr"]["draft"] = json!(true),
        |data| data["pr"]["state"] = json!("closed"),
        |data| data["pr"]["mergeable_state"] = json!("behind"),
        |data| data["run"]["event"] = json!("pull_request"),
        |data| data["run"]["head_branch"] = json!("master"),
        |data| data["run"]["repository"]["full_name"] = json!("stranger/ProxySwitch"),
        |data| data["run"]["conclusion"] = json!("failure"),
        |data| {
            data["jobs"].as_array_mut().unwrap().pop();
        },
        |data| data["jobs"][0]["conclusion"] = json!("skipped"),
        |data| data["statuses"] = json!({ "statuses": [{}], "state": "failure" }),
        |data| {
            data["threads"]["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "isResolved": false }));
        },
        |data| data["threads"]["pageInfo"]["hasNextPage"] = json!(true),
        |data| {
            data["reviews"].as_array_mut().unwrap().push(json!({
                "user": { "login": "reviewer" },
                "state": "CHANGES_REQUESTED"
            }));
        },
    ];
    for (index, mutate) in mutations.iter().enumerate() {
        let mut data = ready();
        mutate(&mut data);
        assert_err(check(&data), &format!("mutation {index}"));
    }
    let mut resolved = ready();
    resolved["reviews"] = json!([
        { "user": { "login": "reviewer" }, "state": "CHANGES_REQUESTED" },
        { "user": { "login": "reviewer" }, "state": "APPROVED" }
    ]);
    assert_ok(check(&resolved), "resolved review");
    assert!(assert_checks(None, &[], None, None).is_err());
}
