use backswitch_tools::verify_source::verify_release_source;
use std::path::Path;
use std::process::Command;

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

struct Repo {
    _directory: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Repo {
    fn git(&self, args: &[&str]) -> String {
        git(&self.path, args)
    }

    fn check(&self, revision: &str) -> anyhow::Result<String> {
        verify_release_source(&self.path, revision, "refs/heads/master")
    }
}

fn repository() -> Repo {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_path_buf();
    let run = |args: &[&str]| git(&path, args);
    run(&["init", "--initial-branch=master"]);
    run(&["config", "user.name", "Release Policy Test"]);
    run(&["config", "user.email", "release-test@example.invalid"]);
    run(&["config", "commit.gpgsign", "false"]);
    run(&["config", "tag.gpgsign", "false"]);
    run(&[
        "config",
        "core.hooksPath",
        &directory.path().join(".git/no-hooks").to_string_lossy(),
    ]);
    run(&["commit", "--allow-empty", "-m", "stable baseline"]);
    Repo {
        _directory: directory,
        path,
    }
}

#[test]
fn release_source_rejects_development_commits_until_merged_into_master() {
    let repo = repository();
    let baseline = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["switch", "-c", "develop"]);
    repo.git(&["commit", "--allow-empty", "-m", "unreleased work"]);
    let development = repo.git(&["rev-parse", "HEAD"]);
    assert_eq!(repo.check(&baseline).unwrap(), baseline);
    let error = repo.check(&development).unwrap_err();
    assert!(error.to_string().contains("already merged into master"));
    repo.git(&["switch", "master"]);
    repo.git(&["merge", "--no-ff", "--no-edit", "develop"]);
    assert_eq!(repo.check(&development).unwrap(), development);
    assert_eq!(
        repo.check("HEAD").unwrap(),
        repo.git(&["rev-parse", "HEAD"])
    );
}

#[test]
fn release_source_peels_annotated_tags_and_rejects_missing_or_unmerged_targets() {
    let repo = repository();
    let stable = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["tag", "-a", "v0.1.0", "-m", "stable release"]);
    assert_eq!(repo.check("v0.1.0").unwrap(), stable);
    repo.git(&["switch", "-c", "develop"]);
    repo.git(&["commit", "--allow-empty", "-m", "unreleased work"]);
    repo.git(&["tag", "v0.2.0"]);
    let error = repo.check("v0.2.0").unwrap_err();
    assert!(error.to_string().contains("already merged into master"));
    let error = repo.check("missing-tag").unwrap_err();
    assert!(error.to_string().contains("Cannot resolve release source"));
    let error = verify_release_source(&repo.path, "HEAD", "refs/heads/missing").unwrap_err();
    assert!(error.to_string().contains("Cannot resolve release source"));
}
