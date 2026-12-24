use crate::ci_metadata::build_targets;
use crate::release_notes::{extract_release, validate_versions};
use crate::util;
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn get_path<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    Some(current)
}

fn get_str<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    get_path(value, path).and_then(Value::as_str)
}

fn documentation_path(path: &str) -> bool {
    path.starts_with("docs/") || path.ends_with(".md") || path == "LICENSE"
}

fn version_segment(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|character| character.is_ascii_digit())
}

fn version_prepare_path(path: &str) -> bool {
    if matches!(
        path,
        "Cargo.toml" | "Cargo.lock" | "CHANGELOG.md" | "docs/releases/RELEASE_NOTES.md"
    ) {
        return true;
    }
    let Some(name) = path.strip_prefix("docs/releases/") else {
        return false;
    };
    let Some(version) = name.strip_suffix(".md") else {
        return false;
    };
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| version_segment(part))
}

fn pull_request_run(run: &Value, pr: &Value) -> bool {
    if get_str(run, &["event"]) != Some("pull_request") {
        return false;
    }
    if get_str(run, &["head_sha"]) != get_str(pr, &["head", "sha"]) {
        return false;
    }
    let source = get_str(run, &["head_repository", "full_name"]);
    let target_repo = get_str(pr, &["head", "repo", "full_name"]);
    if source.is_some() && target_repo.is_some() && source != target_repo {
        return false;
    }
    let associated = run
        .get("pull_requests")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty());
    match associated {
        Some(items) => {
            let number = pr.get("number").and_then(Value::as_u64);
            number.is_some()
                && items
                    .iter()
                    .any(|pull| pull.get("number").and_then(Value::as_u64) == number)
        }
        None => {
            get_str(run, &["head_branch"]) == get_str(pr, &["head", "ref"])
                && get_str(run, &["repository", "full_name"])
                    == get_str(pr, &["head", "repo", "full_name"])
        }
    }
}

fn changed_files_match(
    pr: &Value,
    files: Option<&[Value]>,
    allowed: impl Fn(&str) -> bool,
) -> bool {
    let Some(files) = files else {
        return false;
    };
    if files.is_empty() {
        return false;
    }
    let Some(changed_files) = pr.get("changed_files").and_then(Value::as_u64) else {
        return false;
    };
    if files.len() as u64 != changed_files {
        return false;
    }
    let mut seen = HashSet::new();
    for file in files {
        let Some(name) = file.get("filename").and_then(Value::as_str) else {
            return false;
        };
        if !seen.insert(name) || !allowed(name) {
            return false;
        }
        if let Some(previous) = file.get("previous_filename") {
            if !previous.is_null() {
                let Some(previous) = previous.as_str() else {
                    return false;
                };
                if previous.is_empty() || !allowed(previous) {
                    return false;
                }
            }
        }
        if file.get("status").and_then(Value::as_str) == Some("renamed")
            && file
                .get("previous_filename")
                .and_then(Value::as_str)
                .is_none()
        {
            return false;
        }
    }
    true
}

fn documentation_only(run: &Value, pr: Option<&Value>, files: Option<&[Value]>) -> bool {
    let Some(pr) = pr else {
        return false;
    };
    pull_request_run(run, pr) && changed_files_match(pr, files, documentation_path)
}

fn version_prepare_pr(run: &Value, pr: Option<&Value>, files: Option<&[Value]>) -> bool {
    let Some(pr) = pr else {
        return false;
    };
    if !pull_request_run(run, pr) || get_str(pr, &["base", "ref"]) != Some("develop") {
        return false;
    }
    let Some(branch) = get_str(pr, &["head", "ref"]) else {
        return false;
    };
    if !branch
        .strip_prefix("codex/prepare-")
        .is_some_and(|suffix| !suffix.is_empty())
    {
        return false;
    }
    changed_files_match(pr, files, version_prepare_path)
}

fn release_pr(run: &Value, pr: Option<&Value>) -> bool {
    let Some(pr) = pr else {
        return false;
    };
    pull_request_run(run, pr)
        && get_str(pr, &["head", "ref"]) == Some("develop")
        && get_str(pr, &["base", "ref"]) == Some("master")
}

pub fn merge_method(pr: &Value) -> Result<&'static str> {
    let head = get_str(pr, &["head", "ref"]).unwrap_or("");
    let base = get_str(pr, &["base", "ref"]).unwrap_or("");
    if head == "develop" && base == "master" {
        Ok("merge")
    } else if head.starts_with("codex/") && base == "develop" {
        Ok("squash")
    } else {
        bail!("仅支持 codex/* → develop 和 develop → master，不自动合并其他分支组合")
    }
}

pub fn assert_checks(
    run: Option<&Value>,
    jobs: &[Value],
    pr: Option<&Value>,
    files: Option<&[Value]>,
) -> Result<()> {
    let failure = || anyhow!("完整 CI 尚未成功，不能合并或创建发布标签");
    let Some(run) = run else {
        return Err(failure());
    };
    if get_str(run, &["status"]) != Some("completed")
        || get_str(run, &["conclusion"]) != Some("success")
    {
        return Err(failure());
    }
    let lightweight = documentation_only(run, pr, files)
        || version_prepare_pr(run, pr, files)
        || release_pr(run, pr);
    let mut required: Vec<(String, &'static str)> = vec![
        ("plan".to_string(), "success"),
        ("Checks passed".to_string(), "success"),
    ];
    if !lightweight {
        let targets = build_targets(&util::project_root())?;
        for target in targets {
            required.push((format!("Check ({})", target.id), "success"));
        }
    }
    for job in jobs {
        let name = job.get("name").and_then(Value::as_str).unwrap_or("");
        if let Some(index) = required
            .iter()
            .position(|(expected_name, _)| expected_name == name)
        {
            let (_, expected) = required.remove(index);
            if job.get("status").and_then(Value::as_str) != Some("completed")
                || job.get("conclusion").and_then(Value::as_str) != Some(expected)
            {
                return Err(failure());
            }
        } else if lightweight && (name.starts_with("Check (") || name == "Check (${{ matrix.id }})")
        {
            if job.get("status").and_then(Value::as_str) != Some("completed")
                || job.get("conclusion").and_then(Value::as_str) != Some("skipped")
            {
                return Err(failure());
            }
        } else {
            return Err(failure());
        }
    }
    if !required.is_empty() {
        return Err(failure());
    }
    Ok(())
}

fn require_sha(value: Option<&str>) -> Result<String> {
    let Some(value) = value else {
        bail!("需要完整的已审查提交 SHA");
    };
    if value.len() != 40
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("需要完整的已审查提交 SHA");
    }
    Ok(value.to_string())
}

pub fn assert_merge_ready(
    snapshot: &Value,
    head: &str,
    base: &str,
    repository: &str,
) -> Result<()> {
    require_sha(Some(head))?;
    require_sha(Some(base))?;
    let pr = snapshot
        .get("pr")
        .context("PR 或目标分支已变化，请重新审查")?;
    merge_method(pr)?;
    let draft = pr.get("draft").and_then(Value::as_bool).unwrap_or(false);
    if get_str(pr, &["state"]) != Some("open")
        || draft
        || get_str(pr, &["head", "repo", "full_name"]) != Some(repository)
        || get_str(pr, &["head", "sha"]) != Some(head)
        || get_str(pr, &["base", "sha"]) != Some(base)
        || get_str(snapshot, &["target", "commit", "sha"]) != Some(base)
    {
        bail!("PR 或目标分支已变化，请重新审查");
    }
    let mergeable = pr.get("mergeable").and_then(Value::as_bool) == Some(true);
    let mergeable_state = pr
        .get("mergeable_state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if !mergeable || mergeable_state != "clean" {
        bail!("PR 尚不满足分支保护：{mergeable_state}");
    }
    let run = snapshot.get("run").filter(|value| !value.is_null());
    let release_pr = get_str(pr, &["head", "ref"]) == Some("develop")
        && get_str(pr, &["base", "ref"]) == Some("master");
    if release_pr {
        if run.and_then(|value| get_str(value, &["event"])) != Some("push")
            || run.and_then(|value| get_str(value, &["head_sha"])) != Some(head)
            || run.and_then(|value| get_str(value, &["head_branch"])) != Some("develop")
            || run.and_then(|value| get_str(value, &["repository", "full_name"]))
                != Some(repository)
        {
            bail!("发布 PR 必须复用 develop 推送 CI");
        }
    } else if run.and_then(|value| get_str(value, &["event"])) != Some("pull_request")
        || run.and_then(|value| get_str(value, &["head_sha"])) != Some(head)
    {
        bail!("CI 与已审查的 PR 提交不一致");
    }
    let jobs: Vec<Value> = snapshot
        .get("jobs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let files = snapshot
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice);
    assert_checks(run, &jobs, Some(pr), files)?;

    if let Some(statuses) = snapshot.get("statuses") {
        let count = statuses
            .get("statuses")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        if count > 0 && get_str(statuses, &["state"]) != Some("success") {
            bail!("存在未通过的提交状态");
        }
    }
    let reviews = snapshot
        .get("reviews")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut latest: HashMap<String, String> = HashMap::new();
    for review in &reviews {
        let state = review.get("state").and_then(Value::as_str).unwrap_or("");
        if ["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&state) {
            let login = get_str(review, &["user", "login"]).unwrap_or("");
            latest.insert(login.to_string(), state.to_string());
        }
    }
    if latest.values().any(|state| state == "CHANGES_REQUESTED")
        || reviews
            .iter()
            .any(|review| review.get("state").and_then(Value::as_str) == Some("PENDING"))
    {
        bail!("存在需要处理的审查意见");
    }
    let threads = snapshot
        .get("threads")
        .filter(|value| !value.is_null())
        .context("存在未解决的审查讨论")?;
    let has_next = threads
        .get("pageInfo")
        .and_then(|page| page.get("hasNextPage"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let nodes = threads
        .get("nodes")
        .and_then(Value::as_array)
        .context("存在未解决的审查讨论")?;
    if has_next
        || nodes
            .iter()
            .any(|node| node.get("isResolved").and_then(Value::as_bool) != Some(true))
    {
        bail!("存在未解决的审查讨论");
    }
    Ok(())
}

pub fn github_repository(remote_url: &str) -> Result<String> {
    let regex = Regex::new(
        r"^(?:https://github\.com/|git@github\.com:)([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git)?$",
    )?;
    let captures = regex
        .captures(remote_url)
        .context("发布远程必须是 github.com 仓库，不接受带凭据的 URL")?;
    Ok(captures[1].to_string())
}

fn require_version(value: Option<&str>) -> Result<String> {
    let Some(value) = value else {
        bail!("需要不带 v 的正式版本号");
    };
    let regex = Regex::new(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")?;
    if !regex.is_match(value) {
        bail!("需要不带 v 的正式版本号");
    }
    Ok(value.to_string())
}

fn require_number(value: Option<&str>) -> Result<u64> {
    let Some(value) = value else {
        bail!("需要有效的 PR 编号");
    };
    let number: u64 = value.parse().map_err(|_| anyhow!("需要有效的 PR 编号"))?;
    if number == 0 || number > 9_007_199_254_740_991 {
        bail!("需要有效的 PR 编号");
    }
    Ok(number)
}

fn encode_uri_component(value: &str) -> String {
    let mut output = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

fn git_stdout(root: &Path, args: &[&str]) -> Result<String> {
    Ok(util::command_output(root, "git", args)?.trim().to_string())
}

fn credential(root: &Path, repository: &str) -> Result<String> {
    if let Ok(token) = std::env::var("GH_TOKEN") {
        if !token.is_empty() {
            return Ok(token);
        }
    }
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        if !token.is_empty() {
            return Ok(token);
        }
    }
    let mut child = Command::new("git")
        .args(["credential", "fill"])
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("无法运行 git credential fill")?;
    let owner = repository.split('/').next().unwrap_or("");
    let input = format!("protocol=https\nhost=github.com\nusername={owner}\n\n");
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    let output = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let token = stdout
        .lines()
        .find_map(|line| line.strip_prefix("password=").map(str::to_string));
    if !output.status.success() || token.is_none() {
        bail!("无法读取现有 GitHub 凭据；请配置 Git Credential Manager 或 GH_TOKEN，不要将令牌写入文件");
    }
    Ok(token.unwrap())
}

struct Api {
    client: Client,
    repository: String,
    token: String,
}

impl Api {
    fn new(repository: &str, token: &str) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .user_agent("BackSwitch-release")
            .build()
            .context("无法创建 GitHub API 客户端")?;
        Ok(Self {
            client,
            repository: repository.to_string(),
            token: token.to_string(),
        })
    }

    fn request(
        &self,
        path: &str,
        method: Method,
        body: Option<&Value>,
        optional: bool,
    ) -> Result<Value> {
        let url = format!("https://api.github.com{path}");
        let mut request = self
            .client
            .request(method.clone(), &url)
            .header("Accept", "application/vnd.github+json")
            .header("Authorization", format!("Bearer {}", self.token))
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(serde_json::to_vec(body)?);
        }
        let response = request.send()?;
        let status = response.status();
        if optional && status.as_u16() == 404 {
            return Ok(Value::Null);
        }
        let text = response.text().unwrap_or_default();
        let value: Value =
            serde_json::from_str(&text).unwrap_or_else(|_| json!({ "message": text }));
        if !status.is_success() {
            bail!(
                "GitHub {} {}: HTTP {}",
                method.as_str(),
                path,
                status.as_u16()
            );
        }
        Ok(value)
    }

    fn get(&self, path: &str, optional: bool) -> Result<Value> {
        self.request(path, Method::GET, None, optional)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.request(path, Method::POST, Some(body), false)
    }

    fn put(&self, path: &str, body: &Value) -> Result<Value> {
        self.request(path, Method::PUT, Some(body), false)
    }

    fn runs_at(&self, workflow: &str, sha: &str, event: &str) -> Result<Vec<Value>> {
        let path = format!(
            "/repos/{}/actions/workflows/{workflow}/runs?head_sha={sha}&event={event}&per_page=100",
            self.repository
        );
        let response = self.get(&path, false)?;
        Ok(response
            .get("workflow_runs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    fn jobs_at(&self, run: Option<&Value>) -> Result<Vec<Value>> {
        let Some(run) = run else {
            return Ok(Vec::new());
        };
        let Some(run_id) = run.get("id").and_then(Value::as_u64) else {
            return Ok(Vec::new());
        };
        let path = format!(
            "/repos/{}/actions/runs/{run_id}/jobs?per_page=100",
            self.repository
        );
        let response = self.get(&path, false)?;
        Ok(response
            .get("jobs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }
}

fn job_statuses(jobs: &[Value]) -> Vec<Value> {
    jobs.iter()
        .map(|job| {
            json!({
                "id": job.get("id").cloned().unwrap_or(Value::Null),
                "name": job.get("name").cloned().unwrap_or(Value::Null),
                "status": job.get("status").cloned().unwrap_or(Value::Null),
                "conclusion": job.get("conclusion").cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}

fn run_summary(run: Option<&Value>) -> Value {
    match run {
        Some(run) => json!({
            "id": run.get("id").cloned().unwrap_or(Value::Null),
            "status": run.get("status").cloned().unwrap_or(Value::Null),
            "conclusion": run.get("conclusion").cloned().unwrap_or(Value::Null),
            "url": run.get("html_url").cloned().unwrap_or(Value::Null),
        }),
        None => Value::Null,
    }
}

fn summary(snapshot: &Value) -> Value {
    let pr = snapshot.get("pr").cloned().unwrap_or(Value::Null);
    let jobs: Vec<Value> = snapshot
        .get("jobs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|job| {
            let active: Vec<Value> = job
                .get("steps")
                .and_then(Value::as_array)
                .map(|steps| {
                    steps
                        .iter()
                        .filter(|step| {
                            matches!(
                                step.get("status").and_then(Value::as_str),
                                Some("in_progress")
                            ) || step.get("conclusion").and_then(Value::as_str) == Some("failure")
                        })
                        .map(|step| step.get("name").cloned().unwrap_or(Value::Null))
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "name": job.get("name").cloned().unwrap_or(Value::Null),
                "status": job.get("status").cloned().unwrap_or(Value::Null),
                "conclusion": job.get("conclusion").cloned().unwrap_or(Value::Null),
                "active": active,
            })
        })
        .collect();
    let run = snapshot.get("run").filter(|value| !value.is_null());
    json!({
        "number": get_path(&pr, &["number"]).cloned().unwrap_or(Value::Null),
        "url": get_path(&pr, &["html_url"]).cloned().unwrap_or(Value::Null),
        "state": get_path(&pr, &["state"]).cloned().unwrap_or(Value::Null),
        "merged": get_path(&pr, &["merged"]).cloned().unwrap_or(Value::Null),
        "head": get_path(&pr, &["head", "sha"]).cloned().unwrap_or(Value::Null),
        "base": get_path(&pr, &["base", "sha"]).cloned().unwrap_or(Value::Null),
        "mergeable": get_path(&pr, &["mergeable_state"]).cloned().unwrap_or(Value::Null),
        "run": run_summary(run),
        "jobs": jobs,
    })
}

fn inspect(api: &Api, number: u64) -> Result<Value> {
    let root = format!("/repos/{}", api.repository);
    let pr = api.get(&format!("{root}/pulls/{number}"), false)?;
    let head_sha = get_str(&pr, &["head", "sha"]).unwrap_or("").to_string();
    let head_ref = get_str(&pr, &["head", "ref"]).unwrap_or("").to_string();
    let base_ref = get_str(&pr, &["base", "ref"]).unwrap_or("").to_string();
    let release_pr = head_ref == "develop" && base_ref == "master";
    let runs = api.runs_at(
        "ci.yml",
        &head_sha,
        if release_pr { "push" } else { "pull_request" },
    )?;
    let statuses = api.get(
        &format!("{root}/commits/{head_sha}/status?per_page=100"),
        false,
    )?;
    let reviews = api.get(
        &format!("{root}/pulls/{number}/reviews?per_page=100"),
        false,
    )?;
    let target = api.get(&format!("{root}/branches/{base_ref}"), false)?;
    let owner = api.repository.split('/').next().unwrap_or("");
    let name = api.repository.split('/').nth(1).unwrap_or("");
    let graph = api.post(
        "/graphql",
        &json!({
            "query": "query($owner:String!,$name:String!,$number:Int!) { repository(owner:$owner,name:$name) { pullRequest(number:$number) { reviewThreads(first:100) { pageInfo { hasNextPage } nodes { isResolved } } } } }",
            "variables": { "owner": owner, "name": name, "number": number }
        }),
    )?;
    let review_array = reviews.as_array().cloned().unwrap_or_default();
    let status_total = statuses
        .get("total_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let graph_errors = graph
        .get("errors")
        .map(|value| !value.is_null())
        .unwrap_or(false);
    if graph_errors || review_array.len() >= 100 || status_total > 100 {
        bail!("无法完整读取审查记录或状态，需要人工核查");
    }

    let matches_head = |item: &Value| {
        get_str(item, &["head_sha"]) == Some(head_sha.as_str())
            && get_str(item, &["head_branch"]) == Some(head_ref.as_str())
            && get_str(item, &["repository", "full_name"]) == Some(api.repository.as_str())
    };
    let pr_number = pr.get("number").and_then(Value::as_u64);
    let associated = |item: &Value| -> Vec<Value> {
        item.get("pull_requests")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let run = if release_pr {
        runs.iter().find(|item| matches_head(item)).cloned()
    } else {
        runs.iter()
            .find(|item| {
                matches_head(item)
                    && pr_number.is_some()
                    && associated(item)
                        .iter()
                        .any(|pull| pull.get("number").and_then(Value::as_u64) == pr_number)
            })
            .or_else(|| {
                runs.iter()
                    .find(|item| matches_head(item) && associated(item).is_empty())
            })
            .cloned()
    };
    let jobs = api.jobs_at(run.as_ref())?;
    let mut files: Vec<Value> = Vec::new();
    let has_successful_check = jobs.iter().any(|job| {
        job.get("name")
            .and_then(Value::as_str)
            .map(|name| name.starts_with("Check ("))
            .unwrap_or(false)
            && job.get("status").and_then(Value::as_str) == Some("completed")
            && job.get("conclusion").and_then(Value::as_str) == Some("success")
    });
    if !has_successful_check {
        if let Some(changed_files) = pr.get("changed_files").and_then(Value::as_u64) {
            if changed_files <= 3000 {
                let pages = changed_files.div_ceil(100);
                for page in 1..=pages {
                    let page_files = api.get(
                        &format!("{root}/pulls/{number}/files?per_page=100&page={page}"),
                        false,
                    )?;
                    if let Some(items) = page_files.as_array() {
                        files.extend(items.iter().cloned());
                    }
                }
            }
        }
    }
    let threads = get_path(
        &graph,
        &["data", "repository", "pullRequest", "reviewThreads"],
    )
    .cloned()
    .unwrap_or(Value::Null);
    Ok(json!({
        "pr": pr,
        "run": run.unwrap_or(Value::Null),
        "jobs": jobs,
        "files": files,
        "statuses": statuses,
        "reviews": reviews,
        "target": target,
        "threads": threads,
    }))
}

fn read_contents_text(api: &Api, path: &str, sha: &str) -> Result<String> {
    let response = api.get(
        &format!("/repos/{}/contents/{path}?ref={sha}", api.repository),
        false,
    )?;
    if response.get("encoding").and_then(Value::as_str) != Some("base64") {
        bail!("无法读取版本文件：{path}");
    }
    let Some(content) = response.get("content").and_then(Value::as_str) else {
        bail!("无法读取版本文件：{path}");
    };
    let cleaned: String = content
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let bytes = STANDARD
        .decode(cleaned)
        .with_context(|| format!("无法解码版本文件：{path}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn peel_tag(api: &Api, mut object: Value) -> Result<Value> {
    for _ in 0..5 {
        if object.get("type").and_then(Value::as_str) != Some("tag") {
            break;
        }
        let Some(sha) = object.get("sha").and_then(Value::as_str) else {
            break;
        };
        let tag = api.get(&format!("/repos/{}/git/tags/{sha}", api.repository), false)?;
        let Some(next) = tag.get("object").cloned() else {
            break;
        };
        object = next;
    }
    Ok(object)
}

pub fn github_cli(root: &Path, args: &[String]) -> Result<()> {
    const FLAGS: [&str; 10] = [
        "remote",
        "head",
        "base",
        "title",
        "body-file",
        "pr",
        "head-sha",
        "base-sha",
        "sha",
        "version",
    ];
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    let mut positionals: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            positionals.extend(args[index + 1..].iter().cloned());
            break;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let (name, inline_value) = match rest.split_once('=') {
                Some((name, value)) => (name, Some(value.to_string())),
                None => (rest, None),
            };
            if !FLAGS.contains(&name) {
                bail!("Unknown option '--{name}'");
            }
            let value = match inline_value {
                Some(value) => value,
                None => {
                    index += 1;
                    args.get(index)
                        .with_context(|| format!("Option '--{name} <value>' argument missing"))?
                        .clone()
                }
            };
            values.insert(name.to_string(), value);
        } else {
            positionals.push(arg.clone());
        }
        index += 1;
    }
    if positionals.len() != 1
        || ![
            "open-pr",
            "inspect-pr",
            "merge-pr",
            "branch-ci",
            "tag",
            "status",
        ]
        .contains(&positionals[0].as_str())
    {
        bail!("命令：open-pr / inspect-pr / merge-pr / branch-ci / tag / status，详见 docs/DEVELOPMENT.md");
    }
    let command = positionals[0].as_str();
    let remote = values.get("remote").map(String::as_str).unwrap_or("github");
    let repository = github_repository(&git_stdout(root, &["remote", "get-url", remote])?)?;
    let token = credential(root, &repository)?;
    let api = Api::new(&repository, &token)?;
    let root_path = format!("/repos/{repository}");
    let value = |name: &str| values.get(name).map(String::as_str);

    let output: Value = match command {
        "open-pr" => {
            let head = value("head").unwrap_or("");
            let base = value("base").unwrap_or("");
            merge_method(&json!({ "head": { "ref": head }, "base": { "ref": base } }))?;
            let title = values
                .get("title")
                .filter(|value| !value.is_empty())
                .context("需要 --title 和 --body-file")?;
            let body_file = values
                .get("body-file")
                .filter(|value| !value.is_empty())
                .context("需要 --title 和 --body-file")?;
            let branch = git_stdout(root, &["branch", "--show-current"])?;
            let status = git_stdout(root, &["status", "--porcelain"])?;
            if branch != head || !status.is_empty() {
                bail!("请检出干净的 PR 来源分支");
            }
            let branch_info = api.get(
                &format!("{root_path}/branches/{}", encode_uri_component(head)),
                false,
            )?;
            let local_head = git_stdout(root, &["rev-parse", "HEAD"])?;
            if get_str(&branch_info, &["commit", "sha"]) != Some(local_head.as_str()) {
                bail!("请先推送并核对本地与远程提交");
            }
            let owner = repository.split('/').next().unwrap_or("");
            let existing = api.get(
                &format!(
                    "{root_path}/pulls?state=open&head={}&base={}",
                    encode_uri_component(&format!("{owner}:{head}")),
                    base
                ),
                false,
            )?;
            let pr = if let Some(existing) = existing.as_array().and_then(|items| items.first()) {
                existing.clone()
            } else {
                let body_path = Path::new(body_file);
                let body_path = if body_path.is_absolute() {
                    body_path.to_path_buf()
                } else {
                    std::env::current_dir()?.join(body_path)
                };
                let body = util::read_string(&body_path)?;
                api.post(
                    &format!("{root_path}/pulls"),
                    &json!({ "head": head, "base": base, "title": title, "body": body }),
                )?
            };
            json!({
                "number": pr.get("number").cloned().unwrap_or(Value::Null),
                "url": pr.get("html_url").cloned().unwrap_or(Value::Null),
                "head": get_path(&pr, &["head", "sha"]).cloned().unwrap_or(Value::Null),
                "base": get_path(&pr, &["base", "sha"]).cloned().unwrap_or(Value::Null),
            })
        }
        "inspect-pr" => {
            let number = require_number(value("pr"))?;
            summary(&inspect(&api, number)?)
        }
        "merge-pr" => {
            let number = require_number(value("pr"))?;
            let head_sha = require_sha(value("head-sha"))?;
            let base_sha = require_sha(value("base-sha"))?;
            let snapshot = inspect(&api, number)?;
            assert_merge_ready(&snapshot, &head_sha, &base_sha, &repository)?;
            let pr_now = api.get(&format!("{root_path}/pulls/{number}"), false)?;
            let base_ref = get_str(&snapshot, &["pr", "base", "ref"]).unwrap_or("");
            let target_now = api.get(&format!("{root_path}/branches/{base_ref}"), false)?;
            let mut updated = snapshot.clone();
            updated["pr"] = pr_now;
            updated["target"] = target_now;
            assert_merge_ready(&updated, &head_sha, &base_sha, &repository)?;
            let method = merge_method(updated.get("pr").context("PR missing")?)?;
            let title = get_str(updated.get("pr").unwrap(), &["title"]).unwrap_or("");
            let result = api.put(
                &format!("{root_path}/pulls/{number}/merge"),
                &json!({
                    "sha": head_sha,
                    "merge_method": method,
                    "commit_title": format!("{title} (#{number})"),
                }),
            )?;
            if result.get("merged").and_then(Value::as_bool) != Some(true) {
                bail!("PR 未合并");
            }
            let result_sha = result
                .get("sha")
                .and_then(Value::as_str)
                .context("无法确认合并结果")?;
            let confirmation = api.get(&format!("{root_path}/pulls/{number}"), false)?;
            if confirmation.get("merged").and_then(Value::as_bool) != Some(true)
                || confirmation.get("merge_commit_sha").and_then(Value::as_str) != Some(result_sha)
            {
                bail!("无法确认合并结果");
            }
            if method == "merge" {
                let commit = api.get(&format!("{root_path}/git/commits/{result_sha}"), false)?;
                let parents = commit
                    .get("parents")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if parents.len() != 2
                    || parents[0].get("sha").and_then(Value::as_str) != Some(base_sha.as_str())
                    || parents[1].get("sha").and_then(Value::as_str) != Some(head_sha.as_str())
                {
                    bail!("发布合并未保留预期父提交");
                }
            }
            json!({
                "number": number,
                "url": confirmation.get("html_url").cloned().unwrap_or(Value::Null),
                "merged": true,
                "sha": result.get("sha").cloned().unwrap_or(Value::Null),
                "method": method,
            })
        }
        "branch-ci" => {
            let base = value("base").unwrap_or("");
            if base != "develop" && base != "master" {
                bail!("需要 --base develop 或 master");
            }
            let branch = api.get(&format!("{root_path}/branches/{base}"), false)?;
            let sha = get_str(&branch, &["commit", "sha"])
                .unwrap_or("")
                .to_string();
            if let Some(expected) = value("sha") {
                let expected = require_sha(Some(expected))?;
                if expected != sha {
                    bail!("分支已变化，请重新核对范围");
                }
            }
            let runs = api.runs_at("ci.yml", &sha, "push")?;
            let run = runs
                .iter()
                .find(|item| get_str(item, &["head_branch"]) == Some(base))
                .cloned();
            let jobs = api.jobs_at(run.as_ref())?;
            json!({
                "branch": base,
                "sha": sha,
                "run": run_summary(run.as_ref()),
                "jobs": job_statuses(&jobs),
            })
        }
        "tag" => {
            if std::env::var("GITHUB_ACTIONS")
                .map(|value| value == "true")
                .unwrap_or(false)
            {
                bail!("请从本地使用用户授权创建标签；GITHUB_TOKEN 创建的标签不会触发另一个工作流");
            }
            let version = require_version(value("version"))?;
            let sha = require_sha(value("sha"))?;
            let number = require_number(value("pr"))?;
            let tag = format!("v{version}");
            let pr = api.get(&format!("{root_path}/pulls/{number}"), false)?;
            if pr.get("merged").and_then(Value::as_bool) != Some(true)
                || get_str(&pr, &["head", "repo", "full_name"]) != Some(repository.as_str())
                || get_str(&pr, &["head", "ref"]) != Some("develop")
                || get_str(&pr, &["base", "ref"]) != Some("master")
                || pr.get("merge_commit_sha").and_then(Value::as_str) != Some(sha.as_str())
            {
                bail!("标签必须对应已合并的 develop → master 发布 PR");
            }
            let master = api.get(&format!("{root_path}/branches/master"), false)?;
            if get_str(&master, &["commit", "sha"]) != Some(sha.as_str()) {
                bail!("master 已变化，请重新核对发布范围");
            }
            let cargo_toml = read_contents_text(&api, "Cargo.toml", &sha)?;
            let cargo_lock = read_contents_text(&api, "Cargo.lock", &sha)?;
            let changelog = read_contents_text(&api, "CHANGELOG.md", &sha)?;
            if validate_versions(&cargo_toml, &cargo_lock)? != version {
                bail!("版本号与已合并源码不一致");
            }
            if Regex::new(r"(?m)^## \[未发布\]")?.is_match(&changelog) {
                bail!("发布记录仍有「未发布」内容，请先完成版本准备");
            }
            extract_release(&changelog, &version)?;
            let commit = api.get(&format!("{root_path}/git/commits/{sha}"), false)?;
            let parents = commit
                .get("parents")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if parents.len() != 2
                || parents[1].get("sha").and_then(Value::as_str) != get_str(&pr, &["head", "sha"])
            {
                bail!("发布 PR 必须使用 merge commit");
            }
            let runs = api.runs_at("ci.yml", &sha, "push")?;
            let run = runs
                .iter()
                .find(|item| get_str(item, &["head_branch"]) == Some("master"))
                .cloned();
            let jobs = api.jobs_at(run.as_ref())?;
            assert_checks(run.as_ref(), &jobs, None, None)?;
            let existing = api.get(&format!("{root_path}/git/ref/tags/{tag}"), true)?;
            if !existing.is_null() {
                let object = existing
                    .get("object")
                    .cloned()
                    .context("无法读取标签对象")?;
                let object = peel_tag(&api, object)?;
                if object.get("type").and_then(Value::as_str) != Some("commit")
                    || object.get("sha").and_then(Value::as_str) != Some(sha.as_str())
                {
                    bail!("已有标签指向其他提交，禁止移动或覆盖");
                }
                json!({
                    "tag": tag,
                    "sha": sha,
                    "created": false,
                    "message": "标签已存在，使用 status 查看结果，不重复触发",
                })
            } else {
                let master = api.get(&format!("{root_path}/branches/master"), false)?;
                if get_str(&master, &["commit", "sha"]) != Some(sha.as_str()) {
                    bail!("master 已变化");
                }
                let object = api.post(
                    &format!("{root_path}/git/tags"),
                    &json!({
                        "tag": tag,
                        "message": format!("BackSwitch {version}"),
                        "object": sha,
                        "type": "commit",
                    }),
                )?;
                let object_sha = object
                    .get("sha")
                    .and_then(Value::as_str)
                    .context("无法创建标签对象")?;
                api.post(
                    &format!("{root_path}/git/refs"),
                    &json!({ "ref": format!("refs/tags/{tag}"), "sha": object_sha }),
                )?;
                json!({
                    "tag": tag,
                    "sha": sha,
                    "created": true,
                    "message": "已创建标签，Release CI 将自动生成多平台安装包",
                })
            }
        }
        "status" => {
            let version = require_version(value("version"))?;
            let tag = format!("v{version}");
            let reference = api.get(&format!("{root_path}/git/ref/tags/{tag}"), true)?;
            let object = if reference.is_null() {
                None
            } else {
                let object = reference
                    .get("object")
                    .cloned()
                    .context("无法读取标签对象")?;
                Some(peel_tag(&api, object)?)
            };
            let run = match &object {
                Some(object) if object.get("type").and_then(Value::as_str) == Some("commit") => {
                    let sha = object.get("sha").and_then(Value::as_str).unwrap_or("");
                    let runs = api.runs_at("release.yml", sha, "push")?;
                    runs.iter()
                        .find(|item| get_str(item, &["head_branch"]) == Some(tag.as_str()))
                        .cloned()
                }
                _ => None,
            };
            let release = api.get(&format!("{root_path}/releases/tags/{tag}"), true)?;
            let jobs = api.jobs_at(run.as_ref())?;
            let release_value = if release.is_null() {
                Value::Null
            } else {
                let assets = release
                    .get("assets")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|asset| {
                        json!({
                            "name": asset.get("name").cloned().unwrap_or(Value::Null),
                            "size": asset.get("size").cloned().unwrap_or(Value::Null),
                            "state": asset.get("state").cloned().unwrap_or(Value::Null),
                            "digest": asset.get("digest").cloned().unwrap_or(Value::Null),
                            "url": asset.get("browser_download_url").cloned().unwrap_or(Value::Null),
                        })
                    })
                    .collect::<Vec<_>>();
                json!({
                    "url": release.get("html_url").cloned().unwrap_or(Value::Null),
                    "draft": release.get("draft").cloned().unwrap_or(Value::Null),
                    "prerelease": release.get("prerelease").cloned().unwrap_or(Value::Null),
                    "assets": assets,
                })
            };
            let sha_value = object
                .as_ref()
                .and_then(|value| value.get("sha").cloned())
                .unwrap_or(Value::Null);
            json!({
                "tag": tag,
                "sha": sha_value,
                "run": run_summary(run.as_ref()),
                "jobs": job_statuses(&jobs),
                "release": release_value,
            })
        }
        _ => unreachable!(),
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
