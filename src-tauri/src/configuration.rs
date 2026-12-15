use crate::caddy::{generate_caddy_config, normalize_admin_url, Client};
use crate::model::{Config, Environment, Project};
use crate::store::Store;
use crate::{validation, AppState};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq)]
pub enum Change {
    CreateProject(Project),
    UpdateProject(String, Project),
    SetProjectEnabled(String, bool),
    DeleteProject(String),
    CreateEnvironment(String, String, Environment),
    UpdateEnvironment(String, String, Environment),
    DeleteEnvironment(String, String),
    SwitchEnvironment(String, String),
    SetAdmin(String),
    Settings(String, crate::model::AppSettings),
    Restore(Box<Config>, bool),
    Reload,
    ImportProjects(std::collections::HashMap<String, Project>, bool),
}

impl Change {
    pub fn prepare(self, current: &Config) -> Result<Config> {
        let mut next = current.clone();
        match self {
            Self::CreateProject(project) => {
                if next.projects.contains_key(&project.name) {
                    bail!("项目「{}」已存在，请使用其他名称", project.name);
                }
                next.projects.insert(project.name.clone(), project);
            }
            Self::UpdateProject(name, update) => {
                let project = next.projects.get_mut(&name).context("项目不存在")?;
                // An old edit dialog must not overwrite newer environment changes.
                project.listen = update.listen;
                project.desc = update.desc;
                project.icon = update.icon;
                project.pinned = update.pinned;
                project.path_prefix = update.path_prefix;
                project.strip_prefix = update.strip_prefix;
                project.route_prefix = update.route_prefix;
                project.rewrite_prefix = update.rewrite_prefix;
                project.proxy = update.proxy;
                project.health = update.health;
            }
            Self::DeleteProject(name) => {
                next.projects.remove(&name).context("项目不存在")?;
            }
            Self::SetProjectEnabled(name, enabled) => {
                next.projects.get_mut(&name).context("项目不存在")?.enabled = enabled;
            }
            Self::CreateEnvironment(project, name, env) => {
                let project = next.projects.get_mut(&project).context("项目不存在")?;
                if project.environments.contains_key(&name) {
                    bail!("环境「{}」已存在，请使用其他名称", name);
                }
                if project.current.is_empty() {
                    project.current = name.clone();
                }
                project.environments.insert(name, env);
            }
            Self::UpdateEnvironment(project, name, env) => {
                let project = next.projects.get_mut(&project).context("项目不存在")?;
                *project.environments.get_mut(&name).context("环境不存在")? = env;
            }
            Self::DeleteEnvironment(project, name) => {
                let project = next.projects.get_mut(&project).context("项目不存在")?;
                if project.current == name {
                    bail!("不能删除当前使用的环境，请先切换到其他环境");
                }
                project.environments.remove(&name).context("环境不存在")?;
            }
            Self::SwitchEnvironment(project, name) => {
                let project = next.projects.get_mut(&project).context("项目不存在")?;
                if !project.environments.contains_key(&name) {
                    bail!("环境不存在");
                }
                project.current = name;
            }
            Self::SetAdmin(admin) => next.caddy_admin = admin,
            Self::Settings(admin, settings) => {
                next.caddy_admin = admin;
                next.settings = settings;
            }
            Self::Restore(config, include_settings) => {
                if include_settings {
                    next = *config;
                } else {
                    next.projects = config.projects;
                }
            }
            Self::Reload => {}
            Self::ImportProjects(projects, replace_all) => {
                if replace_all {
                    next.projects.clear();
                }
                next.projects.extend(projects);
            }
        }
        for project in next.projects.values_mut() {
            validation::validate_project(project)?;
            project.listen = format!(
                ":{}",
                project
                    .listen
                    .trim()
                    .strip_prefix(':')
                    .unwrap()
                    .parse::<u16>()?
            );
        }
        validation::validate_config(&next)?;
        Ok(next)
    }
}

impl Change {
    // Consent is bound to the operation kind as well as its before/after state.
    fn operation(&self) -> &'static str {
        match self {
            Self::CreateProject(_) => "创建项目",
            Self::UpdateProject(..) => "更新项目",
            Self::SetProjectEnabled(..) => "启用或停用项目",
            Self::DeleteProject(_) => "删除项目",
            Self::CreateEnvironment(..) => "添加环境",
            Self::UpdateEnvironment(..) => "更新环境",
            Self::DeleteEnvironment(..) => "删除环境",
            Self::SwitchEnvironment(..) => "切换环境",
            Self::SetAdmin(_) => "修改管理地址",
            Self::Settings(..) => "保存设置",
            Self::Restore(..) => "恢复备份",
            Self::Reload => "重载配置",
            Self::ImportProjects(..) => "导入项目",
        }
    }
}

// One write may wait for confirmation at a time. The entry names the exact
// operation, target, saved configuration, prepared configuration and runtime
// snapshot from the preview. Nothing else can consume it.
pub struct PendingWrite {
    token: String,
    operation: &'static str,
    target: String,
    previous: String,
    next: String,
    runtime: String,
    current_admin: String,
    next_admin: String,
    projects: usize,
    confirmed: bool,
    expires: Instant,
}

fn preview(entry: &PendingWrite) -> serde_json::Value {
    serde_json::json!({
        "token": entry.token,
        "operation": entry.operation,
        "target": entry.target,
        "current_admin": entry.current_admin,
        "next_admin": entry.next_admin,
        "projects": entry.projects,
    })
}

fn confirmation_required(entry: &PendingWrite) -> anyhow::Error {
    anyhow::anyhow!("EXTERNAL_WRITE:{}", preview(entry))
}

fn invalidated() -> anyhow::Error {
    anyhow::anyhow!("写入确认已失效：操作、目标、配置或运行状态已变化，请重新执行操作")
}

// A discarded confirmation still guards its operation once: a client that omits
// the identifier after a local change must not turn the retry into a local save.
pub struct StaleWrite {
    operation: &'static str,
    expires: Instant,
}

async fn mark_stale(state: &AppState, operation: &'static str) {
    *state.stale_write.lock().await = Some(StaleWrite {
        operation,
        expires: Instant::now() + Duration::from_secs(120),
    });
}

// The confirmation is only marked usable after re-reading the same saved
// configuration and the same live runtime snapshot. Any change drops it.
pub(crate) async fn resolve(state: &AppState, token: String, confirmed: bool) -> Result<()> {
    let _operation = state.config_operation.lock().await;
    let mut guard = state.pending_write.lock().await;
    let Some(mut entry) = guard.take() else {
        return if confirmed {
            Err(invalidated())
        } else {
            Ok(())
        };
    };
    if entry.token != token || entry.expires <= Instant::now() {
        return Err(invalidated());
    }
    if !confirmed {
        return Ok(());
    }
    if state.caddy_manager.read().await.is_running() {
        return Err(anyhow::anyhow!(
            "管理目标已变为本应用托管的进程，请重新执行操作"
        ));
    }
    let previous = {
        let store = state.store.read().await;
        serde_json::to_string(store.get_config())?
    };
    if previous != entry.previous {
        return Err(invalidated());
    }
    let runtime = state.caddy_client.snapshot(&entry.target).await?;
    let Some(runtime) = runtime else {
        return Err(anyhow::anyhow!(
            "管理接口不可达，请重新执行操作后再确认写入"
        ));
    };
    if serde_json::to_string(&runtime)? != entry.runtime {
        return Err(invalidated());
    }
    entry.confirmed = true;
    *guard = Some(entry);
    Ok(())
}

async fn take_pending(state: &AppState) -> Option<PendingWrite> {
    state.pending_write.lock().await.take()
}

enum Plan {
    Local,
    Commit {
        target: String,
        runtime: Value,
        new_admin_before: Option<Value>,
    },
    Reload {
        target: String,
        runtime: Value,
    },
}

// Every project, environment, setting, import, restore, reload and admin change
// ends here. External instances stay read-only unless this exact operation was
// confirmed against the same target and runtime snapshot.
pub(crate) async fn submit_with_token(
    state: &AppState,
    change: Change,
    token: Option<String>,
) -> Result<(Config, bool)> {
    submit_with_startup(state, change, token, false).await
}

pub(crate) async fn submit_with_startup(
    state: &AppState,
    change: Change,
    token: Option<String>,
    startup_side_effect: bool,
) -> Result<(Config, bool)> {
    let _operation = state.config_operation.lock().await;
    submit_locked(state, change, token, startup_side_effect).await
}

// The caller must hold `config_operation`. This lets a command inspect the same
// locked snapshot it later writes (for example a protected switch confirmation)
// without a concurrent edit slipping in between the check and the commit.
pub(crate) async fn submit_locked(
    state: &AppState,
    change: Change,
    token: Option<String>,
    startup_side_effect: bool,
) -> Result<(Config, bool)> {
    let store = state.store.write().await;
    let previous = store.get_config().clone();
    let mut next = change.clone().prepare(&previous)?;
    next.caddy_admin = crate::commands::normalize_caddy_admin_listen(&next.caddy_admin)
        .map_err(anyhow::Error::msg)?;
    let reload = matches!(change, Change::Reload);
    let operation = change.operation();
    let runtime_changed = reload
        || crate::caddy::generate_caddy_config(&previous)
            != crate::caddy::generate_caddy_config(&next);
    let target = normalize_admin_url(&state.caddy_client.admin_url());
    // Compute the OS side effect from the locked snapshot, never a stale preview.
    let startup = startup_side_effect
        .then(|| {
            (
                previous.settings.startup.launch_at_login,
                next.settings.startup.launch_at_login,
            )
        })
        .filter(|(before, after)| before != after);

    let previous_json = serde_json::to_string(&previous)?;
    let next_json = serde_json::to_string(&next)?;
    let mut plan = Plan::Local;
    if token.is_none() {
        // A tokenless retry right after an invalidated confirmation is rejected
        // once instead of silently becoming a fresh local save.
        let mut stale = state.stale_write.lock().await;
        if let Some(entry) = stale.take() {
            if entry.operation == operation && entry.expires > Instant::now() {
                return Err(invalidated());
            }
        }
    }
    if let Some(token) = token {
        // A retry presents the identifier issued with its own preview. Any change
        // fails this transaction instead of becoming a fresh offline save.
        let entry = take_pending(state).await.ok_or_else(invalidated)?;
        if entry.token != token
            || entry.expires <= Instant::now()
            || !entry.confirmed
            || entry.operation != operation
            || entry.previous != previous_json
            || entry.next != next_json
            || entry.target != target
            || state.caddy_manager.read().await.is_running()
        {
            mark_stale(state, entry.operation).await;
            return Err(invalidated());
        }
        let runtime = match state.caddy_client.snapshot(&entry.target).await {
            Ok(Some(runtime)) => runtime,
            _ => {
                mark_stale(state, entry.operation).await;
                return Err(invalidated());
            }
        };
        if serde_json::to_string(&runtime)? != entry.runtime {
            mark_stale(state, entry.operation).await;
            return Err(invalidated());
        }
        if reload {
            plan = Plan::Reload {
                target: entry.target,
                runtime,
            };
        } else {
            // Preflight the confirmed new address before the final re-read of
            // the checked target, so an external edit during this read aborts.
            let next_admin = normalize_admin_url(&next.caddy_admin);
            let new_admin_before = if next_admin != entry.target {
                state
                    .caddy_client
                    .snapshot(&next_admin)
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };
            plan = Plan::Commit {
                target: entry.target,
                runtime,
                new_admin_before,
            };
        }
    } else if runtime_changed {
        let pending = take_pending(state).await;
        // Only the retry carrying this preview's token may resume a prepared
        // write. A tokenless duplicate must not consume it or write anything.
        let blocked = pending.as_ref().is_some_and(|entry| {
            entry.expires > Instant::now()
                && entry.operation == operation
                && entry.previous == previous_json
                && entry.next == next_json
        });
        if blocked {
            *state.pending_write.lock().await = pending;
            return Err(anyhow::anyhow!(
                "该操作已有待确认或已确认的写入；请使用确认标识重试，或在确认对话框中取消"
            ));
        }
        if state.caddy_manager.read().await.is_running() {
            if let Some(entry) = &pending {
                mark_stale(state, entry.operation).await;
            }
            let runtime = state
                .caddy_client
                .snapshot(&target)
                .await
                .context("无法读取 Caddy 运行配置，配置未保存")?
                .context("无法读取 Caddy 运行配置，配置未保存")?;
            if reload {
                plan = Plan::Reload { target, runtime };
            } else {
                let next_admin = normalize_admin_url(&next.caddy_admin);
                let new_admin_before = if next_admin != target {
                    state
                        .caddy_client
                        .snapshot(&next_admin)
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                };
                plan = Plan::Commit {
                    target,
                    runtime,
                    new_admin_before,
                };
            }
        } else {
            let snapshot = state.caddy_client.snapshot(&target).await;
            let mut guard = state.pending_write.lock().await;
            match snapshot {
                Err(error) => {
                    if let Some(entry) = &pending {
                        mark_stale(state, entry.operation).await;
                    }
                    return Err(error.context("无法读取外部 Caddy 运行配置，未写入且未保存"));
                }
                Ok(None) => {
                    if let Some(entry) = &pending {
                        mark_stale(state, entry.operation).await;
                    }
                    if reload {
                        return Err(anyhow::anyhow!(
                            "管理接口不可达，无法重载运行配置；未修改本地配置或备份"
                        ));
                    }
                    // The same operation cannot degrade into an offline save even
                    // if the admin address changed meanwhile.
                    if pending
                        .as_ref()
                        .is_some_and(|entry| entry.operation == operation)
                    {
                        return Err(invalidated());
                    }
                    plan = Plan::Local;
                }
                Ok(Some(runtime)) => {
                    let runtime_json = serde_json::to_string(&runtime)?;
                    match pending {
                        Some(entry)
                            if entry.operation == operation
                                && entry.previous == previous_json
                                && entry.next == next_json =>
                        {
                            if entry.target != target
                                || entry.runtime != runtime_json
                                || entry.expires <= Instant::now()
                            {
                                mark_stale(state, entry.operation).await;
                                return Err(invalidated());
                            }
                            if !entry.confirmed {
                                *guard = Some(entry);
                                return Err(confirmation_required(guard.as_ref().unwrap()));
                            }
                            // A confirmed write is only resumed by its token.
                            mark_stale(state, entry.operation).await;
                            return Err(invalidated());
                        }
                        _ => {
                            if let Some(entry) = &pending {
                                mark_stale(state, entry.operation).await;
                            }
                            let entry = PendingWrite {
                                token: uuid::Uuid::new_v4().to_string(),
                                operation,
                                target,
                                previous: previous_json,
                                next: next_json,
                                runtime: runtime_json,
                                current_admin: previous.caddy_admin.clone(),
                                next_admin: next.caddy_admin.clone(),
                                projects: next.projects.values().filter(|p| p.enabled).count(),
                                confirmed: false,
                                expires: Instant::now() + Duration::from_secs(120),
                            };
                            let error = confirmation_required(&entry);
                            *guard = Some(entry);
                            return Err(error);
                        }
                    }
                }
            }
        }
    } else {
        // Local preferences never touch the runtime; any pending preview is stale.
        if let Some(entry) = take_pending(state).await {
            mark_stale(state, entry.operation).await;
        }
    }
    drop(store);

    let startup_applied = if let Some((before, after)) = startup {
        if let Err(error) = crate::settings::set_launch_at_login(after) {
            return Err(anyhow::anyhow!("开机自启设置失败: {:#}", error));
        }
        Some(before)
    } else {
        None
    };
    let mut store = state.store.write().await;
    let outcome = match plan {
        Plan::Local => store
            .replace_config(next.clone())
            .map(|_| (next, false))
            .map_err(anyhow::Error::from),
        Plan::Commit {
            target,
            runtime,
            new_admin_before,
        } => commit_verified(
            &mut store,
            &state.caddy_client,
            next,
            &target,
            &runtime,
            new_admin_before,
        )
        .await
        .map(|config| (config, true)),
        Plan::Reload { target, runtime } => {
            let config = next;
            reload_verified(&state.caddy_client, &config, &target, &runtime)
                .await
                .map(|_| (config, true))
        }
    };
    let outcome = match outcome {
        Ok((config, applied)) => {
            state.caddy_client.set_admin_url(&config.caddy_admin);
            Ok((config, applied))
        }
        Err(error) => {
            let rollback = startup_applied
                .map(crate::settings::set_launch_at_login)
                .transpose();
            Err(anyhow::anyhow!(
                "{:#}{}",
                error,
                rollback
                    .err()
                    .map(|e| format!("；恢复开机自启失败: {:#}", e))
                    .unwrap_or_default()
            ))
        }
    };
    drop(store);
    if let Ok((config, _)) = &outcome {
        state.logger.configure(config.settings.logs.clone());
        // Wake the checker so interval/path/selection changes apply immediately.
        state.health_checker.read().await.wake();
    }
    outcome
}

// Unit and integration tests exercise the low-level committed runtime directly;
// the app always goes through submit, which also enforces external write consent.
#[cfg(test)]
pub async fn set_project_enabled(
    store: &mut Store,
    client: &Client,
    name: &str,
    enabled: bool,
    engine_running: bool,
) -> Result<(Config, bool)> {
    let next = Change::SetProjectEnabled(name.into(), enabled).prepare(store.get_config())?;
    if !engine_running && client.health_check().await.is_err() {
        store.replace_config(next.clone())?;
        Ok((next, false))
    } else {
        let next = commit_change(
            store,
            client,
            Change::SetProjectEnabled(name.into(), enabled),
        )
        .await?;
        Ok((next, true))
    }
}

#[cfg(test)]
pub async fn commit_change(store: &mut Store, client: &Client, change: Change) -> Result<Config> {
    let next = change.prepare(store.get_config())?;
    let target = normalize_admin_url(&client.admin_url());
    let runtime = client
        .get_config()
        .await
        .context("无法读取 Caddy 状态，配置未保存；请确认服务已启动")?;
    let next_admin = normalize_admin_url(&next.caddy_admin);
    let new_admin_before = if next_admin != target {
        client.snapshot(&next_admin).await.ok().flatten()
    } else {
        None
    };
    commit_verified(store, client, next, &target, &runtime, new_admin_before).await
}

// Writes run against the target and snapshot checked for this transaction.
// Rollback never guesses an address: it inspects the address that should hold
// the applied configuration before sending anything back.
async fn commit_verified(
    store: &mut Store,
    client: &Client,
    next: Config,
    target: &str,
    runtime: &Value,
    next_admin_before: Option<Value>,
) -> Result<Config> {
    let next_admin = normalize_admin_url(&next.caddy_admin);
    let applied = generate_caddy_config(&next);
    // The new-address preflight already happened. Re-read the checked target
    // immediately before the write: another manager may have changed it.
    match client.snapshot(target).await {
        Ok(Some(actual)) if actual == *runtime => {}
        _ => bail!("运行配置在提交前已发生变化，未写入任何实例；请重新执行操作"),
    }
    if let Err(apply_error) = client.post_config(target, &applied).await {
        // A failed submit never commits local state. Only a verifiable applied
        // copy of this write may be restored, and an unchanged checked address
        // stops immediately without touching any other address.
        let inspected = client.snapshot(target).await;
        if matches!(&inspected, Ok(Some(actual)) if actual == runtime) {
            bail!("Caddy 拒绝配置，原配置未保存：{}", apply_error);
        }
        let restore_at = match &inspected {
            Ok(Some(actual)) if actual == &applied => Some(target.to_string()),
            // A visible but different configuration cannot be attributed to us.
            Ok(Some(_)) => None,
            // Only a lost or unreadable checked address leaves the confirmed new
            // address as the possible holder of this write.
            Ok(None) | Err(_) if next_admin != target => {
                if next_admin_before.as_ref() == Some(&applied) {
                    None
                } else {
                    match client.snapshot(&next_admin).await {
                        Ok(Some(actual)) if actual == applied => Some(next_admin.clone()),
                        _ => None,
                    }
                }
            }
            _ => None,
        };
        if let Some(address) = restore_at {
            return Err(restore_failed_write(&client, &address, runtime, &apply_error).await);
        }
        bail!(
            "Caddy 提交结果无法确认，已核查原地址与本次确认的新地址；未向未核实实例发送回滚，本地配置未保存：{}",
            apply_error
        );
    }
    if let Err(save_error) = store.replace_config(next.clone()) {
        // The runtime may now live at next_admin. Restore only a verified copy of
        // the applied configuration that this write can be credited for.
        let verified = match client.snapshot(&next_admin).await {
            Ok(Some(actual)) if actual == applied => {
                next_admin == target || next_admin_before.as_ref() != Some(&applied)
            }
            _ => false,
        };
        let restored = if verified {
            client.post_config(&next_admin, runtime).await
        } else {
            Err(anyhow::anyhow!("无法核实该地址由本次提交写入"))
        };
        match restored {
            Ok(()) => bail!(
                "本地配置保存失败，运行配置已恢复；客户端保持已保存的管理地址：{}",
                save_error
            ),
            Err(rollback_error) => bail!(
                "本地配置保存失败，运行状态待确认；客户端保持已保存的管理地址。保存错误：{}；恢复错误：{:#}",
                save_error,
                rollback_error
            ),
        }
    }
    // Only durable local state and a successful apply activate a new admin target.
    client.set_admin_url(&next.caddy_admin);
    Ok(next)
}

async fn restore_failed_write(
    client: &Client,
    address: &str,
    runtime: &Value,
    apply_error: &anyhow::Error,
) -> anyhow::Error {
    match client.post_config(address, runtime).await {
        Ok(()) => anyhow::anyhow!(
            "Caddy 提交失败，运行配置已恢复，原配置未保存：{}",
            apply_error
        ),
        Err(rollback_error) => anyhow::anyhow!(
            "Caddy 提交失败且恢复失败，本地配置未保存，运行状态待确认：{}；{}",
            apply_error,
            rollback_error
        ),
    }
}

// Reload replaces the runtime only. It must not rewrite the saved configuration
// or rotate backups when the desired configuration did not change.
async fn reload_verified(
    client: &Client,
    config: &Config,
    target: &str,
    runtime: &Value,
) -> Result<()> {
    let applied = generate_caddy_config(config);
    match client.snapshot(target).await {
        Ok(Some(actual)) if actual == *runtime => {}
        _ => bail!("运行配置在重载前已发生变化，未写入；请重新执行操作"),
    }
    if let Err(apply_error) = client.post_config(target, &applied).await {
        match client.snapshot(target).await {
            Ok(Some(actual)) if actual == *runtime => {
                bail!("重载失败，运行配置未改变：{}", apply_error);
            }
            Ok(Some(actual)) if actual == applied => {
                match client.post_config(target, runtime).await {
                    Ok(()) => bail!("重载失败，运行配置已恢复：{}", apply_error),
                    Err(rollback_error) => bail!(
                        "重载失败且恢复失败，运行状态待确认：{}；{}",
                        apply_error,
                        rollback_error
                    ),
                }
            }
            _ => bail!("重载结果无法确认，未发送回滚：{}", apply_error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caddy::generator::tests::project;
    use crate::test_support::server;
    use serde_json::json;
    struct File(
        std::path::PathBuf,
        #[allow(dead_code)] crate::test_support::Directory,
    );
    impl Drop for File {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            if self.0.is_dir() {
                let _ = std::fs::remove_dir(&self.0);
            }
        }
    }
    fn store() -> (Store, File) {
        let directory = crate::test_support::Directory::new();
        let file = File(directory.0.join("config.json"), directory);
        (Store::new(file.0.to_str().unwrap()).unwrap(), file)
    }
    fn config() -> Config {
        let p = project("demo", false, "http://127.0.0.1:3000");
        Config {
            projects: std::collections::HashMap::from([("demo".into(), p)]),
            ..Config::default()
        }
    }
    #[test]
    fn duplicate_creates_and_missing_updates_are_rejected() {
        let config = config();
        assert!(Change::CreateProject(config.projects["demo"].clone())
            .prepare(&config)
            .is_err());
        let env = config.projects["demo"].environments["dev"].clone();
        assert!(
            Change::CreateEnvironment("demo".into(), "dev".into(), env.clone())
                .prepare(&config)
                .is_err()
        );
        assert!(
            Change::UpdateEnvironment("demo".into(), "missing".into(), env)
                .prepare(&config)
                .is_err()
        );
        assert_eq!(config.projects["demo"].environments.len(), 1);
    }
    #[test]
    fn project_import_preserves_local_preferences_and_rejects_conflicts_atomically() {
        let mut current = config();
        current.settings.logs.entries_per_source = 2000;
        current.caddy_admin = "localhost:22222".into();
        let imported = std::collections::HashMap::from([(
            "two".into(),
            project("two", false, "http://127.0.0.1:3001"),
        )]);
        assert!(Change::ImportProjects(imported.clone(), false)
            .prepare(&current)
            .is_err());
        assert_eq!(current.projects.len(), 1);
        let next = Change::ImportProjects(imported, true)
            .prepare(&current)
            .unwrap();
        assert_eq!(next.projects.len(), 1);
        assert!(next.projects.contains_key("two"));
        assert_eq!(next.settings.logs.entries_per_source, 2000);
        assert_eq!(next.caddy_admin, "localhost:22222");
    }
    #[tokio::test]
    async fn rejected_settings_change_keeps_disk_memory_and_runtime_settings() {
        let endpoint = server(|request| {
            if request.method == "GET" {
                (200, json!({"unchanged": true}))
            } else {
                (400, json!({"error":"rejected"}))
            }
        })
        .await;
        let (mut store, file) = store();
        let mut initial = config();
        initial.caddy_admin = endpoint.address.clone();
        store.replace_config(initial.clone()).unwrap();
        let disk = std::fs::read(&file.0).unwrap();
        let mut settings = initial.settings.clone();
        settings.logs.caddy_level = "ERROR".into();
        assert!(commit_change(
            &mut store,
            &Client::new(&endpoint.address),
            Change::Settings(endpoint.address.clone(), settings)
        )
        .await
        .is_err());
        assert_eq!(store.get_config().settings, initial.settings);
        assert_eq!(std::fs::read(&file.0).unwrap(), disk);
    }
    #[test]
    fn shared_ports_require_explicit_prefixes_including_equivalent_port_strings() {
        let config = config();
        let mut second = project("second", true, "http://127.0.0.1:3001");
        second.listen = ":08080".into();
        assert!(Change::CreateProject(second.clone())
            .prepare(&config)
            .is_err());
        let mut prefixed = config.clone();
        prefixed.projects.get_mut("demo").unwrap().path_prefix = true;
        let shared = Change::CreateProject(second).prepare(&prefixed).unwrap();
        assert_eq!(shared.projects["second"].listen, ":8080");
        let remaining = Change::DeleteProject("second".into())
            .prepare(&shared)
            .unwrap();
        assert!(remaining.projects["demo"].path_prefix);
    }
    #[test]
    fn stale_project_edit_preserves_newer_environments_and_current_selection() {
        let mut current = config();
        let mut update = current.projects["demo"].clone();
        update.icon = Some("shopping-bag".into());
        let p = current.projects.get_mut("demo").unwrap();
        p.environments
            .insert("prod".into(), p.environments["dev"].clone());
        p.current = "prod".into();
        p.enabled = false;
        p.environments.get_mut("dev").unwrap().icon = Some("emoji:🌱".into());
        let next = Change::UpdateProject("demo".into(), update)
            .prepare(&current)
            .unwrap();
        assert_eq!(next.projects["demo"].current, "prod");
        assert!(next.projects["demo"].environments.contains_key("prod"));
        assert!(!next.projects["demo"].enabled);
        assert_eq!(next.projects["demo"].icon.as_deref(), Some("shopping-bag"));
        assert_eq!(
            next.projects["demo"].environments["dev"].icon.as_deref(),
            Some("emoji:🌱")
        );
    }

    #[test]
    fn inactive_projects_do_not_reserve_ports_and_conflicting_activation_is_rejected() {
        let initial = config();
        let mut second = project("second", false, "http://127.0.0.1:3001");
        second.enabled = false;
        let next = Change::CreateProject(second).prepare(&initial).unwrap();
        assert!(Change::SetProjectEnabled("second".into(), true)
            .prepare(&next)
            .is_err());
        let stopped = Change::SetProjectEnabled("demo".into(), false)
            .prepare(&next)
            .unwrap();
        let switched = Change::SetProjectEnabled("second".into(), true)
            .prepare(&stopped)
            .unwrap();
        assert!(!switched.projects["demo"].enabled);
        assert!(switched.projects["second"].enabled);
        assert!(Change::SetProjectEnabled("missing".into(), true)
            .prepare(&switched)
            .is_err());
        let mut empty = project("empty", false, "http://127.0.0.1:3002");
        empty.environments.clear();
        empty.current.clear();
        assert!(Change::CreateProject(empty).prepare(&initial).is_ok());
    }

    #[tokio::test]
    async fn project_toggle_is_persisted_without_losing_environment_selection() {
        let endpoint = server(|_| (200, json!({}))).await;
        let client = Client::new(&endpoint.address);
        let (mut store, file) = store();
        let mut initial = config();
        initial.caddy_admin = endpoint.address.clone();
        let p = initial.projects.get_mut("demo").unwrap();
        p.environments
            .insert("prod".into(), p.environments["dev"].clone());
        p.current = "prod".into();
        store.replace_config(initial).unwrap();
        let (_, applied) = set_project_enabled(&mut store, &client, "demo", false, true)
            .await
            .unwrap();
        assert!(applied);
        let reopened = Store::new(file.0.to_str().unwrap()).unwrap();
        let p = reopened.get_project("demo").unwrap();
        assert!(!p.enabled);
        assert_eq!(p.current, "prod");
        assert_eq!(p.environments.len(), 2);
        assert_eq!(
            endpoint.requests.lock().unwrap()[2].body["apps"]["http"]["servers"],
            json!({})
        );
        set_project_enabled(&mut store, &client, "demo", true, true)
            .await
            .unwrap();
        assert!(store.get_project("demo").unwrap().has_proxy_route());
        assert_eq!(store.get_project("demo").unwrap().current, "prod");
    }

    #[tokio::test]
    async fn rejected_project_activation_preserves_memory_and_disk() {
        let endpoint = server(|request| {
            if request.method == "GET" {
                (200, json!({"original": true}))
            } else {
                (400, json!({"error": "port occupied"}))
            }
        })
        .await;
        let client = Client::new(&endpoint.address);
        let (mut store, file) = store();
        let mut initial = config();
        initial.caddy_admin = endpoint.address.clone();
        initial.projects.get_mut("demo").unwrap().enabled = false;
        store.replace_config(initial).unwrap();
        let before = std::fs::read(&file.0).unwrap();
        assert!(set_project_enabled(&mut store, &client, "demo", true, true)
            .await
            .is_err());
        assert!(!store.get_project("demo").unwrap().enabled);
        assert_eq!(std::fs::read(&file.0).unwrap(), before);
    }

    #[tokio::test]
    async fn stopped_engine_can_save_startup_selection_but_a_live_child_cannot_skip_reload() {
        let endpoint = server(|_| (503, json!({"error": "admin unavailable"}))).await;
        let client = Client::new(&endpoint.address);
        let (mut store, file) = store();
        let mut initial = config();
        initial.caddy_admin = endpoint.address.clone();
        store.replace_config(initial).unwrap();
        assert!(
            set_project_enabled(&mut store, &client, "demo", false, true)
                .await
                .is_err()
        );
        assert!(store.get_project("demo").unwrap().enabled);
        let (_, applied) = set_project_enabled(&mut store, &client, "demo", false, false)
            .await
            .unwrap();
        assert!(!applied);
        let reopened = Store::new(file.0.to_str().unwrap()).unwrap();
        assert!(!reopened.get_project("demo").unwrap().enabled);
        assert!(endpoint
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|request| request.method == "GET"));
    }
    #[tokio::test]
    async fn rejected_reload_preserves_memory_and_disk_and_uses_only_selected_endpoint() {
        let runtime = json!({"old_runtime": true});
        let old_runtime = runtime.clone();
        let endpoint = server(move |request| {
            if request.method == "GET" {
                (200, old_runtime.clone())
            } else {
                (400, json!({"error": "port occupied"}))
            }
        })
        .await;
        let client = Client::new(&endpoint.address);
        let (mut store, file) = store();
        let mut original = config();
        original.caddy_admin = endpoint.address.clone();
        original
            .projects
            .get_mut("demo")
            .unwrap()
            .environments
            .insert(
                "prod".into(),
                Environment {
                    icon: None,
                    proxy: Default::default(),
                    health: Default::default(),
                    addr: "http://127.0.0.1:4000".into(),
                    desc: String::new(),
                    insecure_skip_verify: false,
                    protected: false,
                },
            );
        store.replace_config(original).unwrap();
        let disk = std::fs::read(&file.0).unwrap();
        let error = commit_change(
            &mut store,
            &client,
            Change::SwitchEnvironment("demo".into(), "prod".into()),
        )
        .await
        .unwrap_err();
        assert!(format!("{:#}", error).contains("port occupied"));
        assert_eq!(store.get_project("demo").unwrap().current, "dev");
        assert_eq!(std::fs::read(&file.0).unwrap(), disk);
        assert_eq!(endpoint.requests.lock().unwrap().len(), 4);
        assert_eq!(client.admin_url(), format!("http://{}", endpoint.address));
    }
    #[tokio::test]
    async fn successful_reload_is_persisted_and_survives_reopening_store() {
        let endpoint = server(|_| (200, json!({}))).await;
        let client = Client::new(&endpoint.address);
        let (mut store, file) = store();
        let mut p = project("demo", false, "http://127.0.0.1:3000");
        let mut initial = Config::default();
        initial.caddy_admin = endpoint.address.clone();
        store.replace_config(initial).unwrap();
        p.desc = "saved".into();
        commit_change(&mut store, &client, Change::CreateProject(p))
            .await
            .unwrap();
        let reopened = Store::new(file.0.to_str().unwrap()).unwrap();
        assert_eq!(reopened.get_project("demo").unwrap().desc, "saved");
        let requests = endpoint.requests.lock().unwrap();
        assert_eq!(requests[2].path, "/load");
        assert!(requests[2].body["apps"]["http"]["servers"].is_object());
    }
    #[tokio::test]
    async fn failed_disk_save_restores_the_actual_previous_runtime() {
        let previous_runtime =
            json!({"apps": {"http": {"servers": {"external": {"listen": [":19000"]}}}}});
        let runtime = std::sync::Arc::new(std::sync::Mutex::new(previous_runtime.clone()));
        let current = runtime.clone();
        let endpoint = server(move |request| {
            if request.method == "GET" {
                (200, current.lock().unwrap().clone())
            } else {
                *current.lock().unwrap() = request.body.clone();
                (200, json!({}))
            }
        })
        .await;
        let client = Client::new(&endpoint.address);
        let (mut store, file) = store();
        let mut initial = config();
        initial.caddy_admin = endpoint.address.clone();
        store.replace_config(initial).unwrap();
        // A directory at the destination deterministically rejects atomic replacement.
        std::fs::remove_file(&file.0).unwrap();
        std::fs::create_dir(&file.0).unwrap();
        let error = commit_change(&mut store, &client, Change::DeleteProject("demo".into()))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("运行配置已恢复"));
        assert!(store.get_project("demo").is_some());
        let requests = endpoint.requests.lock().unwrap();
        assert_eq!(requests.len(), 5);
        assert_eq!(requests[4].body, previous_runtime);
    }
}

#[cfg(test)]
mod response_recovery_tests {
    use super::*;
    use crate::test_support::server;
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    };
    #[tokio::test]
    async fn error_response_after_runtime_changed_restores_snapshot_without_saving() {
        let original_runtime = json!({"apps": {"http": {"servers": {}}}, "unchanged": true});
        let runtime = Arc::new(Mutex::new(original_runtime.clone()));
        let posts = Arc::new(AtomicUsize::new(0));
        let (server_runtime, server_posts) = (runtime.clone(), posts.clone());
        let endpoint = server(move |request| {
            if request.method == "GET" {
                return (200, server_runtime.lock().unwrap().clone());
            }
            *server_runtime.lock().unwrap() = request.body.clone();
            let code = if server_posts.fetch_add(1, Ordering::SeqCst) == 0 {
                500
            } else {
                200
            };
            (code, json!({}))
        })
        .await;
        let directory = crate::test_support::Directory::new();
        let file = directory.0.join("config.json");
        let mut store = Store::new(file.to_str().unwrap()).unwrap();
        let p = crate::caddy::generator::tests::project("demo", false, "http://127.0.0.1:3000");
        store
            .replace_config(Config {
                caddy_admin: endpoint.address.clone(),
                projects: std::collections::HashMap::from([("demo".into(), p)]),
                ..Config::default()
            })
            .unwrap();
        let disk = std::fs::read(&file).unwrap();
        let error = commit_change(
            &mut store,
            &Client::new(&endpoint.address),
            Change::DeleteProject("demo".into()),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("运行配置已恢复"));
        assert_eq!(*runtime.lock().unwrap(), original_runtime);
        assert!(store.get_project("demo").is_some());
        assert_eq!(std::fs::read(file).unwrap(), disk);
    }

    #[tokio::test]
    async fn an_unverifiable_runtime_change_is_not_overwritten() {
        let original_runtime = json!({"apps": {"http": {"servers": {}}}, "unchanged": true});
        let runtime = Arc::new(Mutex::new(original_runtime.clone()));
        let posts = Arc::new(AtomicUsize::new(0));
        let (server_runtime, server_posts) = (runtime.clone(), posts.clone());
        let endpoint = server(move |request| {
            if request.method == "GET" {
                return (200, server_runtime.lock().unwrap().clone());
            }
            if server_posts.fetch_add(1, Ordering::SeqCst) == 0 {
                *server_runtime.lock().unwrap() = json!({"partial": true});
                return (500, json!({}));
            }
            *server_runtime.lock().unwrap() = request.body.clone();
            (200, json!({}))
        })
        .await;
        let directory = crate::test_support::Directory::new();
        let file = directory.0.join("config.json");
        let mut store = Store::new(file.to_str().unwrap()).unwrap();
        let p = crate::caddy::generator::tests::project("demo", false, "http://127.0.0.1:3000");
        store
            .replace_config(Config {
                caddy_admin: endpoint.address.clone(),
                projects: std::collections::HashMap::from([("demo".into(), p)]),
                ..Config::default()
            })
            .unwrap();
        let disk = std::fs::read(&file).unwrap();
        let error = commit_change(
            &mut store,
            &Client::new(&endpoint.address),
            Change::DeleteProject("demo".into()),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("无法确认"), "{:#}", error);
        assert_eq!(*runtime.lock().unwrap(), json!({"partial": true}));
        assert!(store.get_project("demo").is_some());
        assert_eq!(std::fs::read(&file).unwrap(), disk);
        assert_eq!(endpoint.requests.lock().unwrap().len(), 4);
    }
}
