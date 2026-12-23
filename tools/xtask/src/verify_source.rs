use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;

fn resolve_commit(cwd: &Path, reference: &str) -> Result<String> {
    let spec = format!("{reference}^{{commit}}");
    let output = Command::new("git")
        .args(["rev-parse", "--verify", "--end-of-options", &spec])
        .current_dir(cwd)
        .output()
        .with_context(|| format!("Cannot resolve release source {reference}; fetch the stable branch with full history"))?;
    if !output.status.success() {
        bail!(
            "Cannot resolve release source {reference}; fetch the stable branch with full history"
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub fn verify_release_source(cwd: &Path, revision: &str, stable_ref: &str) -> Result<String> {
    let release_commit = resolve_commit(cwd, revision)?;
    let stable_commit = resolve_commit(cwd, stable_ref)?;
    let status = Command::new("git")
        .args([
            "merge-base",
            "--is-ancestor",
            &release_commit,
            &stable_commit,
        ])
        .current_dir(cwd)
        .status()
        .context("Cannot verify release ancestry; fetch the stable branch with full history")?;
    if status.code() == Some(1) {
        bail!("Release tags must point to a commit already merged into master");
    }
    if !status.success() {
        bail!("Cannot verify release ancestry; fetch the stable branch with full history");
    }
    Ok(release_commit)
}

pub fn verify_source_cli(root: &Path) -> Result<()> {
    let revision = std::env::var("GITHUB_SHA")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "HEAD".to_string());
    let commit = verify_release_source(root, &revision, "refs/remotes/origin/master")?;
    println!("Verified stable release source: {commit}");
    Ok(())
}
