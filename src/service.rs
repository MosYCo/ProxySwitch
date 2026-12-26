use crate::configuration::{self, Change};
use crate::events::AppEvent;
use crate::health::HealthChecker;
use crate::model::*;
use crate::{validation, AppState};
use std::collections::HashMap;

pub(crate) fn notify_config_changed(state: &AppState) {
    state.events.emit(AppEvent::ConfigChanged);
    let checker = state.health_checker.clone();
    tokio::spawn(async move {
        checker.read().await.wake();
    });
}

async fn commit_apply(
    state: &AppState,
    change: Change,
    token: Option<String>,
) -> Result<(Config, bool), String> {
    match configuration::submit_with_token(state, change, token).await {
        Ok(result) => {
            notify_config_changed(state);
            Ok(result)
        }
        Err(error) => {
            let message = format!("{:#}", error);
            state.logger.warn("system", &message);
            Err(message)
        }
    }
}

async fn commit(state: &AppState, change: Change, token: Option<String>) -> Result<Config, String> {
    commit_apply(state, change, token)
        .await
        .map(|(config, _)| config)
}

pub async fn list_projects(state: &AppState) -> Result<Vec<Project>, String> {
    let store = state.store.read().await;
    let mut projects: Vec<_> = store.get_config().projects.values().cloned().collect();
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(projects)
}
pub async fn get_project(state: &AppState, name: String) -> Result<Project, String> {
    state
        .store
        .read()
        .await
        .get_project(&name)
        .cloned()
        .ok_or_else(|| format!("项目「{}」不存在", name))
}
pub fn preview_route(project: Project, path: String) -> Result<RoutePreview, String> {
    let path = path.trim();
    if !path.starts_with('/') || path.contains([' ', '?', '#']) {
        return Err("请求路径须以 / 开头，且不能包含空格、查询参数或片段".into());
    }
    crate::caddy::generator::preview_project_route(&project, path)
        .ok_or_else(|| "项目尚未选择有效环境".into())
}

pub async fn create_project(
    state: &AppState,
    project: Project,
    external_write_token: Option<String>,
) -> Result<Project, String> {
    let name = project.name.clone();
    let config = commit(state, Change::CreateProject(project), external_write_token).await?;
    state
        .logger
        .info("system", &format!("项目已创建: {}", name));
    Ok(config.projects[&name].clone())
}
pub async fn update_project(
    state: &AppState,
    name: String,
    project: Project,
    external_write_token: Option<String>,
) -> Result<Project, String> {
    let config = commit(
        state,
        Change::UpdateProject(name.clone(), project),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("项目已更新: {}", name));
    Ok(config.projects[&name].clone())
}
pub async fn delete_project(
    state: &AppState,
    name: String,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        state,
        Change::DeleteProject(name.clone()),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("项目已删除: {}", name));
    Ok(())
}

pub async fn set_project_enabled(
    state: &AppState,
    name: String,
    enabled: bool,
    external_write_token: Option<String>,
) -> Result<ProjectActivation, String> {
    let (config, applied) = commit_apply(
        state,
        configuration::Change::SetProjectEnabled(name.clone(), enabled),
        external_write_token,
    )
    .await
    .map_err(|message| {
        state.logger.warn("proxy", &message);
        message
    })?;
    state.logger.info(
        "proxy",
        &format!(
            "项目{}{}: {}",
            if enabled { "已启用" } else { "已停用" },
            if applied {
                ""
            } else {
                "（下次启动引擎时生效）"
            },
            name
        ),
    );
    notify_config_changed(state);
    Ok(ProjectActivation {
        project: config.projects[&name].clone(),
        applied,
    })
}
pub async fn list_environments(
    state: &AppState,
    project_name: String,
) -> Result<HashMap<String, Environment>, String> {
    state
        .store
        .read()
        .await
        .get_project(&project_name)
        .map(|p| p.environments.clone())
        .ok_or_else(|| "项目不存在".into())
}
pub async fn get_environment(
    state: &AppState,
    project: String,
    name: String,
) -> Result<Environment, String> {
    state
        .store
        .read()
        .await
        .get_environment(&project, &name)
        .cloned()
        .ok_or_else(|| format!("环境「{}/{}」不存在", project, name))
}
pub async fn create_environment(
    state: &AppState,
    project: String,
    name: String,
    env: Environment,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        state,
        Change::CreateEnvironment(project.clone(), name.clone(), env),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("环境已添加: {}/{}", project, name));
    Ok(())
}
pub async fn update_environment(
    state: &AppState,
    project: String,
    name: String,
    env: Environment,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        state,
        Change::UpdateEnvironment(project.clone(), name.clone(), env),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("环境已更新: {}/{}", project, name));
    Ok(())
}
pub async fn delete_environment(
    state: &AppState,
    project: String,
    name: String,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        state,
        Change::DeleteEnvironment(project.clone(), name.clone()),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("环境已删除: {}/{}", project, name));
    Ok(())
}
pub async fn switch_environment(
    state: &AppState,
    project: String,
    environment: String,
    confirmed_protected_addr: Option<String>,
    external_write_token: Option<String>,
) -> Result<SwitchOutcome, String> {
    perform_switch(
        state,
        &project,
        &environment,
        confirmed_protected_addr.as_deref(),
        external_write_token,
    )
    .await
}

// Shared by the command and the tray. A protected environment is never written
// on a bare request: the caller must repeat the exact backend address it showed
// in the confirmation, so a stale or skipped dialog cannot switch.
pub(crate) async fn perform_switch(
    state: &AppState,
    project: &str,
    environment: &str,
    confirmed_protected_addr: Option<&str>,
    external_write_token: Option<String>,
) -> Result<SwitchOutcome, String> {
    // The confirmation check and the commit share one config-operation lock, so
    // an environment edit cannot change the protected flag or backend address
    // between the check and the switch. The history "from" is equally exact.
    let operation_guard = state.config_operation.lock().await;
    let (from, addr, protected) = {
        let store = state.store.read().await;
        let project_config = store
            .get_project(project)
            .ok_or_else(|| "项目不存在".to_string())?;
        let target = project_config
            .environments
            .get(environment)
            .ok_or_else(|| "环境不存在".to_string())?;
        (
            project_config.current.clone(),
            target.addr.clone(),
            target.protected,
        )
    };
    if protected && confirmed_protected_addr != Some(addr.as_str()) {
        return Err(protected_switch_marker(project, environment, &from, &addr));
    }
    // A switch only changes the selected target. Emitting the generic
    // config-changed event here made the window refetch every setting and
    // health map in addition to environment-switched; the checker is already
    // woken by submit, so the dedicated event is the single refresh trigger.
    let (config, applied) = configuration::submit_locked(
        state,
        Change::SwitchEnvironment(project.to_string(), environment.to_string()),
        external_write_token,
        false,
    )
    .await
    .map_err(|error| {
        let message = format!("{:#}", error);
        state.logger.warn("system", &message);
        message
    })?;
    drop(operation_guard);
    let project_config = &config.projects[project];
    let backend = project_config.environments[environment].addr.clone();
    state.logger.info(
        "proxy",
        &format!(
            "{} 已{}至 {} → {}",
            project,
            if project_config.enabled {
                "切换"
            } else {
                "选择环境"
            },
            environment,
            backend
        ),
    );
    state.events.emit(AppEvent::EnvironmentSwitched {
        project: project.to_string(),
        environment: environment.to_string(),
        from: from.clone(),
        applied,
    });
    // A failed or cancelled switch returns before this point, so history only
    // ever contains selections that were actually saved.
    if from != environment {
        let record = SwitchRecord {
            project: project.to_string(),
            from: from.clone(),
            to: environment.to_string(),
            at: chrono::Utc::now(),
            result: if applied {
                SwitchResult::Applied
            } else {
                SwitchResult::Saved
            },
        };
        if let Err(error) = state.switch_history.write().await.record(record) {
            state
                .logger
                .warn("system", &format!("保存切换历史失败: {:#}", error));
        }
        state.events.emit(AppEvent::SwitchHistoryChanged);
    }
    Ok(SwitchOutcome {
        project: project.to_string(),
        from,
        to: environment.to_string(),
        applied,
    })
}

fn protected_switch_marker(project: &str, environment: &str, from: &str, addr: &str) -> String {
    format!(
        "PROTECTED_SWITCH:{}",
        serde_json::json!({
            "project": project,
            "environment": environment,
            "from": from,
            "to": environment,
            "addr": addr,
        })
    )
}

pub async fn list_switch_history(
    state: &AppState,
    project: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<SwitchRecord>, String> {
    let history = state.switch_history.read().await;
    Ok(history
        .records()
        .iter()
        .filter(|record| project.as_ref().is_none_or(|name| &record.project == name))
        .take(limit.unwrap_or(crate::switch_history::HISTORY_LIMIT))
        .cloned()
        .collect())
}
pub async fn restart_proxy(
    state: &AppState,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit_apply(state, configuration::Change::Reload, external_write_token)
        .await
        .map_err(|message| {
            state
                .logger
                .error("proxy", &format!("重载代理配置失败: {}", message));
            format!("重载代理配置失败: {}", message)
        })?;
    state.logger.info("proxy", "代理配置已重载");
    state.events.emit(AppEvent::ProxyRestarted);
    Ok(())
}
pub async fn resolve_external_write(
    state: &AppState,
    token: String,
    confirmed: bool,
) -> Result<(), String> {
    configuration::resolve(state, token, confirmed)
        .await
        .map_err(|error| format!("{:#}", error))
}
pub async fn get_proxy_status(state: &AppState) -> Result<Vec<ProxyStatus>, String> {
    let config = state.store.read().await.get_config().clone();
    let target = crate::caddy::normalize_admin_url(&state.caddy_client.admin_url());
    // A failed or unreadable read is unknown, never a confirmed route.
    let runtime = state.caddy_client.snapshot(&target).await.ok().flatten();
    Ok(config
        .projects
        .values()
        .map(|p| {
            let route_path = p.route_path();
            ProxyStatus {
                name: p.name.clone(),
                listen: p.listen.clone(),
                enabled: p.enabled,
                current_env: p.current.clone(),
                backend_addr: p
                    .environments
                    .get(&p.current)
                    .map(|e| e.addr.clone())
                    .unwrap_or_default(),
                strip_prefix: route_path.is_some()
                    && (p.strip_prefix || p.rewrite_prefix.is_some()),
                rewrite_prefix: p.rewrite_prefix.clone(),
                route_path,
                route_status: crate::caddy::status::route_status(&config, p, runtime.as_ref()),
            }
        })
        .collect())
}
pub async fn get_health_status(
    state: &AppState,
) -> Result<HashMap<String, HashMap<String, HealthStatus>>, String> {
    Ok(state.health_checker.read().await.get_status().clone())
}
pub async fn force_health_check(state: &AppState) -> Result<(), String> {
    HealthChecker::force_check_shared(
        state.health_checker.clone(),
        &state.store,
        &state.logger,
        &state.events,
    )
    .await;
    Ok(())
}
pub async fn get_logs(state: &AppState, limit: Option<usize>) -> Result<Vec<LogEntry>, String> {
    Ok(state
        .logger
        .get_recent(limit.unwrap_or_else(|| state.logger.capacity())))
}
pub async fn get_logs_page(
    state: &AppState,
    after_id: Option<u64>,
    limit: Option<usize>,
) -> Result<LogPage, String> {
    Ok(state.logger.page(after_id.unwrap_or(0), limit))
}
pub async fn get_logs_by_level(state: &AppState, level: String) -> Result<Vec<LogEntry>, String> {
    Ok(state.logger.get_by_level(&level))
}
pub async fn get_logs_by_category(
    state: &AppState,
    category: String,
) -> Result<Vec<LogEntry>, String> {
    Ok(state.logger.get_by_category(&category))
}
pub async fn clear_logs(
    state: &AppState,
    source: Option<LogSource>,
) -> Result<LogClearResult, String> {
    let result = state.logger.clear(source);
    state.events.emit(AppEvent::LogsCleared(result.clone()));
    Ok(result)
}
pub async fn get_caddy_status(state: &AppState) -> Result<CaddyStatus, String> {
    let (running, managed, pid, uptime_secs) = {
        let mgr = state.caddy_manager.read().await;
        (
            mgr.is_running(),
            mgr.managed(),
            mgr.pid(),
            mgr.uptime_secs(),
        )
    };
    let (reachable, error) = match state.caddy_client.health_check().await {
        Ok(()) => (true, None),
        Err(e) => (false, Some(format!("{:#}", e))),
    };
    Ok(CaddyStatus {
        running,
        managed,
        pid,
        uptime_secs,
        reachable,
        error,
    })
}
pub async fn get_caddy_settings(state: &AppState) -> Result<CaddySettings, String> {
    let admin = state.store.read().await.get_config().caddy_admin.clone();
    Ok(CaddySettings {
        admin,
        applied: state.caddy_client.health_check().await.is_ok(),
    })
}
pub async fn update_caddy_settings(
    state: &AppState,
    admin: String,
    external_write_token: Option<String>,
) -> Result<CaddySettings, String> {
    let admin = normalize_caddy_admin_listen(&admin)?;
    let (_, applied) = configuration::submit_with_token(
        state,
        Change::SetAdmin(admin.clone()),
        external_write_token,
    )
    .await
    .map_err(|e| format!("{:#}", e))?;
    state.logger.info(
        "system",
        &format!(
            "管理地址已保存{}: {}",
            if applied {
                "并生效"
            } else {
                "，下次启动生效"
            },
            admin
        ),
    );
    Ok(CaddySettings { admin, applied })
}

pub async fn start_managed_caddy(state: &AppState) -> Result<(), String> {
    let _operation = state.config_operation.lock().await;
    let config = state.store.read().await.get_config().clone();
    validation::validate_config(&config).map_err(|e| e.to_string())?;
    let mut mgr = state.caddy_manager.write().await;
    if mgr.is_running() {
        return Ok(());
    }
    if state.caddy_client.health_check().await.is_ok() {
        return Err("管理地址已有外部 Caddy 服务，本应用未启动或覆盖该实例".into());
    }
    mgr.start(state.logger.clone(), &config)
        .await
        .map_err(|e| e.to_string())?;
    state.caddy_client.set_admin_url(&config.caddy_admin);
    state.logger.info(
        "system",
        &format!(
            "Caddy 已启动（PID: {}），{} 个项目的代理配置已生效",
            mgr.pid(),
            config
                .projects
                .values()
                .filter(|project| project.has_proxy_route())
                .count()
        ),
    );
    state.events.emit(AppEvent::CaddyStatusChanged);
    Ok(())
}
pub async fn start_caddy(state: &AppState) -> Result<(), String> {
    start_managed_caddy(state).await.map_err(|message| {
        state
            .logger
            .error("system", &format!("启动 Caddy 失败: {}", message));
        message
    })
}
pub async fn stop_caddy(state: &AppState) -> Result<(), String> {
    let _operation = state.config_operation.lock().await;
    state
        .caddy_manager
        .write()
        .await
        .stop()
        .await
        .map_err(|e| {
            let message = format!("停止 Caddy 失败: {:#}", e);
            state.logger.error("system", &message);
            message
        })?;
    state
        .logger
        .info("system", "Caddy 已停止，所有代理入口暂停服务");
    state.events.emit(AppEvent::CaddyStatusChanged);
    Ok(())
}
pub async fn restart_caddy(state: &AppState) -> Result<(), String> {
    let _operation = state.config_operation.lock().await;
    let config = state.store.read().await.get_config().clone();
    validation::validate_config(&config).map_err(|e| e.to_string())?;
    let mut mgr = state.caddy_manager.write().await;
    if !mgr.is_running() && state.caddy_client.health_check().await.is_ok() {
        return Err("不能重启未由本应用托管的 Caddy 服务".into());
    }
    mgr.restart(state.logger.clone(), &config)
        .await
        .map_err(|e| {
            let message = format!("重启 Caddy 失败: {:#}", e);
            state.logger.error("system", &message);
            message
        })?;
    state.caddy_client.set_admin_url(&config.caddy_admin);
    state.logger.info(
        "system",
        &format!("Caddy 已重启（PID: {}），代理配置已生效", mgr.pid()),
    );
    state.events.emit(AppEvent::CaddyStatusChanged);
    Ok(())
}
pub async fn list_dev_projects(state: &AppState) -> Result<crate::dev::DevProjectsView, String> {
    let mut store = state.dev_services.lock().await;
    if store.load_error().is_some() {
        store.reload();
    }
    let mut projects = store.config().projects.clone();
    crate::dev::sort_projects(&mut projects);
    Ok(crate::dev::DevProjectsView {
        projects,
        warning: store.load_error().map(str::to_string),
    })
}

pub async fn create_dev_project(
    state: &AppState,
    draft: crate::dev::DevProjectDraft,
) -> Result<crate::dev::DevProject, String> {
    let mut store = state.dev_services.lock().await;
    let (next, project) = crate::dev::apply_create(store.config(), draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("开发项目已创建: {}", project.name));
    Ok(project)
}

pub async fn update_dev_project(
    state: &AppState,
    id: String,
    draft: crate::dev::DevProjectDraft,
) -> Result<crate::dev::DevProject, String> {
    let active_runs: Vec<_> = state
        .dev_runtime
        .list()
        .await
        .into_iter()
        .filter(|run| run.project_id == id && run.phase.is_active())
        .collect();
    for run in active_runs {
        if !draft.tasks.iter().any(|task| task.id == run.task_id) {
            return Err(format!(
                "启动任务正在运行{}，请先停止后再删除该任务",
                run.pid
                    .map(|pid| format!("（PID: {pid}）"))
                    .unwrap_or_default()
            ));
        }
    }
    let mut store = state.dev_services.lock().await;
    let (next, project) = crate::dev::apply_update(store.config(), &id, draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("开发项目已更新: {}", project.name));
    Ok(project)
}

pub async fn delete_dev_project(state: &AppState, id: String) -> Result<(), String> {
    state.dev_runtime.stop_project(&id).await?;
    let mut store = state.dev_services.lock().await;
    let next = crate::dev::apply_delete(store.config(), &id)?;
    store.replace_config(next)?;
    state.logger.info("system", "开发项目已删除");
    Ok(())
}

pub async fn set_dev_project_favorite(
    state: &AppState,
    id: String,
    favorite: bool,
) -> Result<crate::dev::DevProject, String> {
    let mut store = state.dev_services.lock().await;
    let (next, project) = crate::dev::apply_favorite(store.config(), &id, favorite)?;
    store.replace_config(next)?;
    Ok(project)
}

async fn dev_project_task(
    state: &AppState,
    project_id: &str,
    task_id: &str,
) -> Result<(crate::dev::DevProject, crate::dev::DevTask), String> {
    let store = state.dev_services.lock().await;
    if let Some(error) = store.load_error() {
        return Err(format!("开发服务配置未载入：{error}"));
    }
    let project = store
        .config()
        .projects
        .iter()
        .find(|project| project.id == project_id)
        .cloned()
        .ok_or_else(|| "开发项目不存在".to_string())?;
    let task = project
        .task(task_id)
        .cloned()
        .ok_or_else(|| "启动任务不存在".to_string())?;
    Ok((project, task))
}

pub async fn list_dev_runs(state: &AppState) -> Vec<crate::dev_runtime::DevTaskSnapshot> {
    state.dev_runtime.list().await
}

pub async fn start_dev_task(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> Result<crate::dev_runtime::DevTaskSnapshot, String> {
    let (project, task) = dev_project_task(state, &project_id, &task_id).await?;
    state.dev_runtime.start(&project, &task).await
}

pub async fn stop_dev_task(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> Result<crate::dev_runtime::DevTaskSnapshot, String> {
    state.dev_runtime.stop(&project_id, &task_id).await
}

pub async fn restart_dev_task(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> Result<crate::dev_runtime::DevTaskSnapshot, String> {
    let (project, task) = dev_project_task(state, &project_id, &task_id).await?;
    state.dev_runtime.restart(&project, &task).await
}

pub async fn get_dev_task_logs(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> Result<crate::dev_runtime::DevTaskLogView, String> {
    Ok(state.dev_runtime.logs(&project_id, &task_id))
}

pub async fn clear_dev_task_logs(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> Result<(), String> {
    state.dev_runtime.clear_logs(&project_id, &task_id);
    Ok(())
}

async fn dev_docker_config(state: &AppState) -> Result<crate::dev::DevConfig, String> {
    let store = state.dev_services.lock().await;
    if let Some(error) = store.load_error() {
        return Err(format!("开发服务配置未载入：{error}"));
    }
    Ok(store.config().clone())
}

async fn dev_container_binding(
    state: &AppState,
    id: &str,
) -> Result<crate::dev::DevContainerBinding, String> {
    dev_docker_config(state)
        .await?
        .containers
        .into_iter()
        .find(|binding| binding.id == id)
        .ok_or_else(|| "容器绑定不存在".to_string())
}

async fn dev_compose_binding(
    state: &AppState,
    id: &str,
) -> Result<crate::dev::DevComposeBinding, String> {
    dev_docker_config(state)
        .await?
        .compose_projects
        .into_iter()
        .find(|binding| binding.id == id)
        .ok_or_else(|| "Compose 项目不存在".to_string())
}

async fn dev_nginx_site_with_refs(
    state: &AppState,
    id: &str,
) -> Result<
    (
        crate::dev::DevNginxSite,
        Option<crate::dev::DevContainerBinding>,
        Option<crate::dev::DevComposeBinding>,
    ),
    String,
> {
    let config = dev_docker_config(state).await?;
    let site = config
        .nginx_sites
        .iter()
        .find(|site| site.id == id)
        .cloned()
        .ok_or_else(|| "Nginx 站点不存在".to_string())?;
    let container_id = site.container_binding_id.trim();
    let compose_id = site.compose_binding_id.trim();
    let container = if container_id.is_empty() {
        None
    } else {
        Some(
            config
                .containers
                .iter()
                .find(|binding| binding.id == container_id)
                .cloned()
                .ok_or_else(|| "Nginx 站点引用的容器绑定不存在".to_string())?,
        )
    };
    let compose = if compose_id.is_empty() {
        None
    } else {
        Some(
            config
                .compose_projects
                .iter()
                .find(|binding| binding.id == compose_id)
                .cloned()
                .ok_or_else(|| "Nginx 站点引用的 Compose 项目不存在".to_string())?,
        )
    };
    Ok((site, container, compose))
}

async fn upstream_task_running(state: &AppState, site: &crate::dev::DevNginxSite) -> Option<bool> {
    let project_id = site.upstream_project_id.trim();
    let task_id = site.upstream_task_id.trim();
    if project_id.is_empty() && task_id.is_empty() {
        return None;
    }
    let runs = state.dev_runtime.list().await;
    Some(runs.iter().any(|run| {
        run.project_id == project_id
            && run.task_id == task_id
            && run.phase == crate::dev_runtime::DevRunPhase::Running
    }))
}

pub async fn list_dev_docker_resources(state: &AppState) -> crate::dev::DevDockerResources {
    let mut store = state.dev_services.lock().await;
    if store.load_error().is_some() {
        store.reload();
    }
    crate::dev::DevDockerResources {
        containers: store.config().containers.clone(),
        compose_projects: store.config().compose_projects.clone(),
        nginx_sites: store.config().nginx_sites.clone(),
        warning: store.load_error().map(str::to_string),
    }
}

pub async fn create_dev_container(
    state: &AppState,
    mut draft: crate::dev::DevContainerDraft,
) -> Result<crate::dev::DevContainerBinding, String> {
    let selector = draft.container_id.trim().to_string();
    if selector.is_empty() {
        return Err("请选择或填写容器名称或完整 ID".into());
    }
    let runtime = state.dev_docker.clone();
    let host = draft.host.clone();
    let detail = tokio::task::spawn_blocking(move || runtime.inspect_reference(&host, &selector))
        .await
        .map_err(|error| format!("检查 Docker 容器的后台线程异常：{error}"))?
        .map_err(|error| format!("无法解析 Docker 容器：{error}"))?;
    draft.container_id = detail.id;
    draft.container_name = detail.name;
    let mut store = state.dev_services.lock().await;
    let (next, binding) = crate::dev::apply_create_container(store.config(), draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("容器绑定已创建: {}", binding.name));
    Ok(binding)
}

pub async fn update_dev_container(
    state: &AppState,
    id: String,
    mut draft: crate::dev::DevContainerDraft,
) -> Result<crate::dev::DevContainerBinding, String> {
    if let Some(message) = state.dev_docker.container_binding_in_use(&id) {
        return Err(format!("无法修改容器绑定：{message}"));
    }
    let selector = draft.container_id.trim().to_string();
    if selector.is_empty() {
        return Err("请选择或填写容器名称或完整 ID".into());
    }
    let runtime = state.dev_docker.clone();
    let host = draft.host.clone();
    let detail = tokio::task::spawn_blocking(move || runtime.inspect_reference(&host, &selector))
        .await
        .map_err(|error| format!("检查 Docker 容器的后台线程异常：{error}"))?
        .map_err(|error| format!("无法解析 Docker 容器：{error}"))?;
    draft.container_id = detail.id;
    draft.container_name = detail.name;
    let mut store = state.dev_services.lock().await;
    let (next, binding) = crate::dev::apply_update_container(store.config(), &id, draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("容器绑定已更新: {}", binding.name));
    Ok(binding)
}

pub async fn delete_dev_container(state: &AppState, id: String) -> Result<(), String> {
    if let Some(message) = state.dev_docker.container_binding_in_use(&id) {
        return Err(format!("无法删除容器绑定：{message}"));
    }
    let mut store = state.dev_services.lock().await;
    let next = crate::dev::apply_delete_container(store.config(), &id)?;
    store.replace_config(next)?;
    state.logger.info("system", "容器绑定已删除");
    Ok(())
}

pub async fn create_dev_compose(
    state: &AppState,
    draft: crate::dev::DevComposeDraft,
) -> Result<crate::dev::DevComposeBinding, String> {
    let mut store = state.dev_services.lock().await;
    let (next, binding) = crate::dev::apply_create_compose(store.config(), draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("Compose 项目已创建: {}", binding.name));
    Ok(binding)
}

pub async fn update_dev_compose(
    state: &AppState,
    id: String,
    draft: crate::dev::DevComposeDraft,
) -> Result<crate::dev::DevComposeBinding, String> {
    if let Some(message) = state.dev_docker.compose_binding_in_use(&id) {
        return Err(format!("无法修改 Compose 项目：{message}"));
    }
    let mut store = state.dev_services.lock().await;
    let (next, binding) = crate::dev::apply_update_compose(store.config(), &id, draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("Compose 项目已更新: {}", binding.name));
    Ok(binding)
}

pub async fn delete_dev_compose(state: &AppState, id: String) -> Result<(), String> {
    if let Some(message) = state.dev_docker.compose_binding_in_use(&id) {
        return Err(format!("无法删除 Compose 项目：{message}"));
    }
    let mut store = state.dev_services.lock().await;
    let next = crate::dev::apply_delete_compose(store.config(), &id)?;
    store.replace_config(next)?;
    state.logger.info("system", "Compose 项目已删除");
    Ok(())
}

pub async fn create_dev_nginx_site(
    state: &AppState,
    draft: crate::dev::DevNginxSiteDraft,
) -> Result<crate::dev::DevNginxSite, String> {
    let mut store = state.dev_services.lock().await;
    let (next, site) = crate::dev::apply_create_nginx_site(store.config(), draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("Nginx 站点已创建: {}", site.name));
    Ok(site)
}

pub async fn update_dev_nginx_site(
    state: &AppState,
    id: String,
    draft: crate::dev::DevNginxSiteDraft,
) -> Result<crate::dev::DevNginxSite, String> {
    let config = dev_docker_config(state).await?;
    if let Some(site) = config.nginx_sites.iter().find(|site| site.id == id) {
        if state.dev_docker.site_snapshot(site).active {
            return Err("Nginx 站点正在运行，请先停止后再修改".into());
        }
    }
    let mut store = state.dev_services.lock().await;
    let (next, site) = crate::dev::apply_update_nginx_site(store.config(), &id, draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("Nginx 站点已更新: {}", site.name));
    Ok(site)
}

pub async fn delete_dev_nginx_site(state: &AppState, id: String) -> Result<(), String> {
    let config = dev_docker_config(state).await?;
    if let Some(site) = config.nginx_sites.iter().find(|site| site.id == id) {
        if state.dev_docker.site_snapshot(site).active {
            return Err("Nginx 站点正在运行，请先停止后再删除".into());
        }
    }
    let mut store = state.dev_services.lock().await;
    let next = crate::dev::apply_delete_nginx_site(store.config(), &id)?;
    store.replace_config(next)?;
    state.logger.info("system", "Nginx 站点已删除");
    Ok(())
}

pub async fn discover_dev_docker(
    state: &AppState,
    host: crate::dev::DockerHost,
) -> Result<crate::dev_docker::DockerDiscovery, String> {
    let runtime = state.dev_docker.clone();
    tokio::task::spawn_blocking(move || runtime.discover(&host))
        .await
        .map_err(|error| format!("Docker 发现后台线程异常：{error}"))?
}

pub async fn get_dev_docker_view(
    state: &AppState,
) -> Result<crate::dev_docker::DockerRuntimeView, String> {
    let config = dev_docker_config(state).await?;
    Ok(state.dev_docker.view(&config))
}

pub async fn refresh_dev_docker_view(
    state: &AppState,
) -> Result<crate::dev_docker::DockerRuntimeView, String> {
    let config = dev_docker_config(state).await?;
    let runtime = state.dev_docker.clone();
    let refresh_config = config.clone();
    tokio::task::spawn_blocking(move || {
        for binding in &refresh_config.containers {
            let _ = runtime.refresh_container(binding);
        }
        for binding in &refresh_config.compose_projects {
            let _ = runtime.refresh_compose(binding);
        }
        runtime.view(&refresh_config)
    })
    .await
    .map_err(|error| format!("刷新 Docker 状态的后台线程异常：{error}"))
}

pub async fn start_dev_container(
    state: &AppState,
    id: String,
) -> Result<crate::dev_docker::ContainerSnapshot, String> {
    let binding = dev_container_binding(state, &id).await?;
    let runtime = state.dev_docker.clone();
    let snapshot = tokio::task::spawn_blocking(move || runtime.start_container(&binding))
        .await
        .map_err(|error| format!("启动容器后台线程异常：{error}"))??;
    state
        .logger
        .info("system", &format!("容器绑定 {}: {}", id, snapshot.message));
    Ok(snapshot)
}

pub async fn stop_dev_container(
    state: &AppState,
    id: String,
) -> Result<crate::dev_docker::ContainerSnapshot, String> {
    let binding = dev_container_binding(state, &id).await?;
    let runtime = state.dev_docker.clone();
    let snapshot = tokio::task::spawn_blocking(move || runtime.stop_container(&binding))
        .await
        .map_err(|error| format!("停止容器后台线程异常：{error}"))??;
    state
        .logger
        .info("system", &format!("容器绑定 {}: {}", id, snapshot.message));
    Ok(snapshot)
}

pub async fn get_dev_container_logs(state: &AppState, id: String) -> Result<String, String> {
    let binding = dev_container_binding(state, &id).await?;
    let runtime = state.dev_docker.clone();
    tokio::task::spawn_blocking(move || runtime.container_logs(&binding))
        .await
        .map_err(|error| format!("读取容器日志后台线程异常：{error}"))?
}

pub async fn plan_dev_compose(
    state: &AppState,
    id: String,
) -> Result<crate::dev_docker::ComposeStartPlan, String> {
    let binding = dev_compose_binding(state, &id).await?;
    let runtime = state.dev_docker.clone();
    tokio::task::spawn_blocking(move || runtime.compose_plan(&binding))
        .await
        .map_err(|error| format!("Compose 启动计划后台线程异常：{error}"))?
}

pub async fn start_dev_compose(
    state: &AppState,
    id: String,
    confirm_create: bool,
) -> Result<crate::dev_docker::ComposeStartOutcome, String> {
    let binding = dev_compose_binding(state, &id).await?;
    let runtime = state.dev_docker.clone();
    let outcome =
        tokio::task::spawn_blocking(move || runtime.start_compose(&binding, confirm_create))
            .await
            .map_err(|error| format!("启动 Compose 后台线程异常：{error}"))??;
    if let crate::dev_docker::ComposeStartOutcome::Started(snapshot) = &outcome {
        state
            .logger
            .info("system", &format!("Compose {}: {}", id, snapshot.message));
    }
    Ok(outcome)
}

pub async fn stop_dev_compose(
    state: &AppState,
    id: String,
) -> Result<crate::dev_docker::ComposeSnapshot, String> {
    let binding = dev_compose_binding(state, &id).await?;
    let runtime = state.dev_docker.clone();
    let snapshot = tokio::task::spawn_blocking(move || runtime.stop_compose(&binding))
        .await
        .map_err(|error| format!("停止 Compose 后台线程异常：{error}"))??;
    state
        .logger
        .info("system", &format!("Compose {}: {}", id, snapshot.message));
    Ok(snapshot)
}

pub async fn get_dev_compose_logs(state: &AppState, id: String) -> Result<String, String> {
    let binding = dev_compose_binding(state, &id).await?;
    let runtime = state.dev_docker.clone();
    tokio::task::spawn_blocking(move || runtime.compose_logs(&binding))
        .await
        .map_err(|error| format!("读取 Compose 日志后台线程异常：{error}"))?
}

pub async fn start_dev_nginx_site(
    state: &AppState,
    id: String,
    confirm_compose_create: bool,
) -> Result<crate::dev_docker::SiteStartOutcome, String> {
    let (site, container, compose) = dev_nginx_site_with_refs(state, &id).await?;
    let upstream = upstream_task_running(state, &site).await;
    let outcome = state
        .dev_docker
        .start_site(
            &site,
            container.as_ref(),
            compose.as_ref(),
            upstream,
            confirm_compose_create,
        )
        .await?;
    Ok(outcome)
}

pub async fn stop_dev_nginx_site(
    state: &AppState,
    id: String,
) -> Result<crate::dev_docker::NginxSiteSnapshot, String> {
    let (site, container, compose) = dev_nginx_site_with_refs(state, &id).await?;
    let snapshot = state
        .dev_docker
        .stop_site(&site, container.as_ref(), compose.as_ref())
        .await?;
    state.logger.info(
        "system",
        &format!("Nginx 站点 {}: {}", id, snapshot.message),
    );
    Ok(snapshot)
}

pub async fn check_dev_nginx_site(
    state: &AppState,
    id: String,
) -> Result<crate::dev_docker::NginxSiteSnapshot, String> {
    let (site, container, compose) = dev_nginx_site_with_refs(state, &id).await?;
    let upstream = upstream_task_running(state, &site).await;
    state
        .dev_docker
        .check_site(&site, container.as_ref(), compose.as_ref(), upstream)
        .await
}

pub async fn test_dev_nginx_container(
    state: &AppState,
    binding_id: String,
) -> Result<crate::dev_nginx::DevNginxTestResult, String> {
    let binding = dev_container_binding(state, &binding_id).await?;
    let config = dev_docker_config(state).await?;
    let runtime = state.dev_docker.clone();
    let binding_for_task = binding.clone();
    let (config_dump, test_output) = tokio::task::spawn_blocking(move || {
        let config_dump = runtime.nginx_exec(&binding_for_task, "config")?;
        let test_output = runtime.nginx_exec(&binding_for_task, "test")?;
        Ok::<_, String>((config_dump, test_output))
    })
    .await
    .map_err(|error| format!("Nginx 配置检查后台线程异常：{error}"))??;
    let report = crate::dev_nginx::parse_nginx_dump(&config_dump);
    let (affected_sites, unmatched_sites) =
        crate::dev_nginx::match_nginx_sites(&report, &config, &binding.id);
    let tested_unix_ms = crate::dev_scan::now_unix_ms();
    let config_fingerprint = crate::dev_nginx::nginx_config_fingerprint(&config_dump);
    let token = crate::dev_nginx::nginx_test_token(
        &binding.id,
        &binding.container_id,
        &config_fingerprint,
        &test_output,
        tested_unix_ms,
    );
    let result = crate::dev_nginx::DevNginxTestResult {
        binding_id: binding.id.clone(),
        binding_name: binding.name.clone(),
        container_id: binding.container_id.clone(),
        container_name: binding.container_name.clone(),
        token: token.clone(),
        report,
        affected_sites: affected_sites.clone(),
        unmatched_sites: unmatched_sites.clone(),
        test_output: test_output.trim().to_string(),
        tested_unix_ms,
    };
    {
        let mut nginx = state.dev_nginx.lock().await;
        if nginx.pending.len() >= 64 {
            nginx.pending.clear();
        }
        nginx.pending.insert(
            binding.id.clone(),
            crate::dev_nginx::PendingNginxTest {
                token,
                container_id: binding.container_id.clone(),
                config_fingerprint,
                affected_sites,
                unmatched_sites,
                tested_unix_ms,
            },
        );
    }
    state.logger.info(
        "system",
        &format!(
            "Nginx 配置检查通过: {}（{} 个受影响站点）",
            binding.name,
            result.affected_sites.len()
        ),
    );
    Ok(result)
}

pub async fn reload_dev_nginx_container(
    state: &AppState,
    binding_id: String,
    token: String,
    confirm: bool,
) -> Result<crate::dev_nginx::DevNginxReloadOutcome, String> {
    if !confirm {
        return Err("需要明确确认后才能重载 Nginx 容器".into());
    }
    let binding = dev_container_binding(state, &binding_id).await?;
    let pending = {
        let nginx = state.dev_nginx.lock().await;
        nginx.pending.get(&binding_id).cloned()
    }
    .ok_or_else(|| "尚未完成 Nginx 配置检查，或检查结果已失效，请重新检查".to_string())?;
    if pending.token != token {
        return Err("Nginx 重载确认已失效，请重新检查并确认".into());
    }
    if pending.container_id != binding.container_id {
        state.dev_nginx.lock().await.pending.remove(&binding_id);
        return Err("容器绑定在检查后发生变化，请重新检查并确认".into());
    }
    let now = crate::dev_scan::now_unix_ms();
    if now.saturating_sub(pending.tested_unix_ms) > 10 * 60 * 1000 {
        state.dev_nginx.lock().await.pending.remove(&binding_id);
        return Err("Nginx 配置检查已超过 10 分钟，请重新检查并确认".into());
    }
    let runtime = state.dev_docker.clone();
    let binding_for_config = binding.clone();
    let config_dump = match tokio::task::spawn_blocking(move || {
        runtime.nginx_exec(&binding_for_config, "config")
    })
    .await
    .map_err(|error| format!("Nginx 配置复核后台线程异常：{error}"))?
    {
        Ok(output) => output,
        Err(error) => {
            state.dev_nginx.lock().await.pending.remove(&binding_id);
            return Err(format!("重新读取 Nginx 配置失败：{error}"));
        }
    };
    let config_fingerprint = crate::dev_nginx::nginx_config_fingerprint(&config_dump);
    if config_fingerprint != pending.config_fingerprint {
        state.dev_nginx.lock().await.pending.remove(&binding_id);
        return Err("Nginx 配置在检查后已发生变化，请重新检查并确认".into());
    }
    let config = dev_docker_config(state).await?;
    let report = crate::dev_nginx::parse_nginx_dump(&config_dump);
    let (affected_sites, unmatched_sites) =
        crate::dev_nginx::match_nginx_sites(&report, &config, &binding.id);
    let runtime = state.dev_docker.clone();
    let binding_for_reload = binding.clone();
    let reload_result =
        tokio::task::spawn_blocking(move || runtime.nginx_exec(&binding_for_reload, "reload"))
            .await
            .map_err(|error| format!("Nginx 重载后台线程异常：{error}"))?;
    state.dev_nginx.lock().await.pending.remove(&binding_id);
    let reload_output = reload_result?;
    let reloaded_unix_ms = crate::dev_scan::now_unix_ms();
    state.logger.info(
        "system",
        &format!(
            "Nginx 已确认重载: {}（{} 个受影响站点）",
            binding.name,
            affected_sites.len()
        ),
    );
    Ok(crate::dev_nginx::DevNginxReloadOutcome {
        binding_id: binding.id,
        binding_name: binding.name,
        container_id: binding.container_id,
        container_name: binding.container_name,
        reload_output: reload_output.trim().to_string(),
        affected_sites,
        unmatched_sites,
        reloaded_unix_ms,
    })
}

// ---- Development workspaces: config, preflight, orchestration and reverse release ----

async fn workspace_config(state: &AppState) -> Result<crate::dev::DevConfig, String> {
    dev_docker_config(state).await
}

pub async fn list_dev_workspaces(state: &AppState) -> crate::dev_workspace::DevWorkspacesView {
    let mut store = state.dev_services.lock().await;
    if store.load_error().is_some() {
        store.reload();
    }
    let warning = store.load_error().map(str::to_string);
    let mut workspaces = store.config().workspaces.clone();
    drop(store);
    workspaces.sort_by(|a, b| {
        b.favorite
            .cmp(&a.favorite)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut runs: Vec<_> = state
        .dev_workspaces
        .lock()
        .await
        .runs
        .values()
        .cloned()
        .collect();
    runs.sort_by(|a, b| a.workspace_name.cmp(&b.workspace_name));
    crate::dev_workspace::DevWorkspacesView {
        workspaces,
        runs,
        warning,
    }
}

async fn ensure_workspace_config_editable(
    state: &AppState,
    workspace_id: &str,
) -> Result<(), String> {
    let manager = state.dev_workspaces.lock().await;
    if manager.is_active(workspace_id) {
        return Err("工作空间正在启动中，请先取消并释放本次运行".into());
    }
    if manager.workspace_has_leases(workspace_id)
        || manager
            .runs
            .get(workspace_id)
            .is_some_and(|run| run.phase != crate::dev_workspace::WorkspaceRunPhase::Released)
    {
        return Err("工作空间存在未释放的运行结果，请先停止并释放本次运行".into());
    }
    Ok(())
}

pub async fn create_dev_workspace(
    state: &AppState,
    draft: crate::dev::DevWorkspaceDraft,
) -> Result<crate::dev::DevWorkspace, String> {
    let mut store = state.dev_services.lock().await;
    if let Some(error) = store.load_error() {
        return Err(format!("开发服务配置未载入：{error}"));
    }
    let (next, workspace) = crate::dev::apply_create_workspace(store.config(), draft)?;
    store.replace_config(next)?;
    drop(store);
    state
        .logger
        .info("system", &format!("工作空间已创建: {}", workspace.name));
    Ok(workspace)
}

pub async fn update_dev_workspace(
    state: &AppState,
    id: String,
    draft: crate::dev::DevWorkspaceDraft,
) -> Result<crate::dev::DevWorkspace, String> {
    ensure_workspace_config_editable(state, &id).await?;
    let mut store = state.dev_services.lock().await;
    if let Some(error) = store.load_error() {
        return Err(format!("开发服务配置未载入：{error}"));
    }
    let (next, workspace) = crate::dev::apply_update_workspace(store.config(), &id, draft)?;
    store.replace_config(next)?;
    drop(store);
    state
        .logger
        .info("system", &format!("工作空间已更新: {}", workspace.name));
    Ok(workspace)
}

pub async fn delete_dev_workspace(state: &AppState, id: String) -> Result<(), String> {
    ensure_workspace_config_editable(state, &id).await?;
    let mut store = state.dev_services.lock().await;
    if let Some(error) = store.load_error() {
        return Err(format!("开发服务配置未载入：{error}"));
    }
    let next = crate::dev::apply_delete_workspace(store.config(), &id)?;
    store.replace_config(next)?;
    drop(store);
    state.dev_workspaces.lock().await.runs.remove(&id);
    state.logger.info("system", "工作空间已删除");
    Ok(())
}

pub async fn preview_dev_workspace_start(
    state: &AppState,
    workspace_id: &str,
) -> Result<crate::dev_workspace::WorkspacePreflight, String> {
    use std::sync::atomic::Ordering;
    let config = workspace_config(state).await?;
    let workspace = config
        .workspaces
        .iter()
        .find(|workspace| workspace.id == workspace_id)
        .cloned()
        .ok_or_else(|| "工作空间不存在".to_string())?;
    let runs = state.dev_runtime.list().await;
    let running: Vec<crate::dev::DevTaskRef> = runs
        .iter()
        .filter(|snapshot| snapshot.phase == crate::dev_runtime::DevRunPhase::Running)
        .map(|snapshot| crate::dev::DevTaskRef {
            project_id: snapshot.project_id.clone(),
            task_id: snapshot.task_id.clone(),
        })
        .collect();
    let needs_ports = workspace.tasks.iter().any(|task| {
        matches!(
            task.readiness,
            crate::dev::DevReadiness::Tcp { .. } | crate::dev::DevReadiness::Http { .. }
        )
    });
    let occupied_ports = if needs_ports {
        get_dev_ports_view(state)
            .await
            .map(|view| view.locations)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let _ = Ordering::Acquire;
    crate::dev_workspace::preflight_workspace(&config, workspace_id, &running, &occupied_ports)
}

pub async fn start_dev_workspace(
    state: &std::sync::Arc<AppState>,
    workspace_id: String,
) -> Result<crate::dev_workspace::WorkspacePreflight, String> {
    use crate::dev_workspace::{
        ActiveWorkspaceRun, WorkspaceRunPhase, WorkspaceRunState, WorkspaceTaskPhase,
        WorkspaceTaskRun,
    };
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    let preflight = preview_dev_workspace_start(state, &workspace_id).await?;
    if !preflight.can_start {
        return Err(format!(
            "工作空间预检未通过：{}",
            preflight.issues.join("；")
        ));
    }
    let config = workspace_config(state).await?;
    let workspace = config
        .workspaces
        .iter()
        .find(|workspace| workspace.id == workspace_id)
        .cloned()
        .ok_or_else(|| "工作空间不存在".to_string())?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut manager = state.dev_workspaces.lock().await;
        if manager.is_active(&workspace_id) {
            return Err("工作空间正在启动中".into());
        }
        if manager
            .runs
            .get(&workspace_id)
            .is_some_and(|run| run.phase != WorkspaceRunPhase::Released)
        {
            return Err("上一次工作空间运行尚未释放，请先停止并释放，或重试失败分支".into());
        }
        manager.next_run_id = manager.next_run_id.wrapping_add(1).max(1);
        let run_id = manager.next_run_id;
        let now = crate::dev_scan::now_unix_ms();
        let tasks = preflight
            .tasks
            .iter()
            .map(|task| WorkspaceTaskRun {
                project_id: task.project_id.clone(),
                task_id: task.task_id.clone(),
                display_name: task.display_name.clone(),
                phase: WorkspaceTaskPhase::Pending,
                message: "等待调度".into(),
                attempts: 0,
                readiness_label: task.readiness_label.clone(),
                owned: false,
                started_unix_ms: None,
                ready_unix_ms: None,
            })
            .collect();
        manager.runs.insert(
            workspace_id.clone(),
            WorkspaceRunState {
                run_id,
                workspace_id: workspace_id.clone(),
                workspace_name: workspace.name.clone(),
                phase: WorkspaceRunPhase::Running,
                message: "正在启动工作空间…".into(),
                tasks,
                layers: preflight.layers.clone(),
                started_unix_ms: now,
                finished_unix_ms: None,
            },
        );
        manager.active.insert(
            workspace_id.clone(),
            ActiveWorkspaceRun {
                run_id,
                cancel: cancel.clone(),
            },
        );
    }
    state
        .events
        .emit(crate::events::AppEvent::DevWorkspaceChanged);
    let state_for_task = state.clone();
    let workspace_for_task = workspace_id.clone();
    let preflight_for_task = preflight.clone();
    tokio::spawn(async move {
        run_workspace_orchestration(
            state_for_task,
            workspace_for_task,
            preflight_for_task,
            cancel,
        )
        .await;
    });
    let _ = workspace;
    Ok(preflight)
}

pub async fn retry_dev_workspace(
    state: &std::sync::Arc<AppState>,
    workspace_id: String,
) -> Result<(), String> {
    use crate::dev_workspace::{ActiveWorkspaceRun, WorkspaceRunPhase, WorkspaceTaskPhase};
    let preflight = preview_dev_workspace_start(state, &workspace_id).await?;
    if !preflight.can_start {
        return Err(format!(
            "工作空间预检未通过：{}",
            preflight.issues.join("；")
        ));
    }
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let mut manager = state.dev_workspaces.lock().await;
        if manager.is_active(&workspace_id) {
            return Err("工作空间正在运行中，无法重试".into());
        }
        let Some(run) = manager.runs.get_mut(&workspace_id) else {
            return Err("没有可重试的工作空间运行".into());
        };
        if run.phase != WorkspaceRunPhase::Failed {
            return Err("只有部分失败的工作空间运行可以重试失败分支".into());
        }
        for task in &mut run.tasks {
            if !task.phase.is_ready() {
                task.phase = WorkspaceTaskPhase::Pending;
                task.message = "等待重试".into();
                task.attempts = 0;
                task.owned = false;
                task.started_unix_ms = None;
                task.ready_unix_ms = None;
            }
        }
        let run_id = run.run_id;
        run.phase = WorkspaceRunPhase::Running;
        run.finished_unix_ms = None;
        run.message = "正在重试失败分支；已就绪任务继续复用…".into();
        run.layers = preflight.layers.clone();
        manager.active.insert(
            workspace_id.clone(),
            ActiveWorkspaceRun {
                run_id,
                cancel: cancel.clone(),
            },
        );
    }
    state
        .events
        .emit(crate::events::AppEvent::DevWorkspaceChanged);
    let state_for_task = state.clone();
    let workspace_for_task = workspace_id.clone();
    tokio::spawn(async move {
        run_workspace_orchestration(state_for_task, workspace_for_task, preflight, cancel).await;
    });
    Ok(())
}

pub async fn stop_dev_workspace(
    state: &std::sync::Arc<AppState>,
    workspace_id: String,
) -> Result<crate::dev_workspace::WorkspaceRunState, String> {
    use crate::dev_workspace::{release_order_from_layers, WorkspaceRunPhase, WorkspaceTaskPhase};
    use std::sync::atomic::Ordering;
    let cancel = state
        .dev_workspaces
        .lock()
        .await
        .active
        .get(&workspace_id)
        .map(|active| active.cancel.clone());
    if let Some(cancel) = cancel {
        cancel.store(true, Ordering::Release);
        state
            .events
            .emit(crate::events::AppEvent::DevWorkspaceChanged);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            if !state.dev_workspaces.lock().await.is_active(&workspace_id) {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err("等待工作空间取消超时，请稍后重试释放".into());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
    let config = workspace_config(state).await?;
    let (run_snapshot, order) = {
        let manager = state.dev_workspaces.lock().await;
        let Some(run) = manager.runs.get(&workspace_id).cloned() else {
            return Err("工作空间没有可释放的运行".into());
        };
        let order = config
            .workspaces
            .iter()
            .find(|workspace| workspace.id == workspace_id)
            .map(|workspace| release_order_from_layers(&run.layers, &workspace.tasks))
            .unwrap_or_else(|| run.tasks.iter().rev().map(|task| task.key()).collect());
        (run, order)
    };
    let _ = run_snapshot;
    let mut stopped = 0usize;
    let mut released = 0usize;
    let mut failures = Vec::new();
    for key in order {
        let inspection = {
            let manager = state.dev_workspaces.lock().await;
            manager.inspect_lease_release(&key, &workspace_id)
        };
        if !inspection.removed {
            continue;
        }
        let display_name = standalone_task_display(&config, &key);
        if inspection.last_lease && inspection.owned {
            let target = config.projects.iter().find_map(|project| {
                if project.id != key.project_id {
                    return None;
                }
                project
                    .tasks
                    .iter()
                    .find(|task| task.id == key.task_id)
                    .map(|task| (project, task))
            });
            if target.is_some() {
                match state.dev_runtime.stop(&key.project_id, &key.task_id).await {
                    Ok(snapshot) if !snapshot.phase.is_active() => {
                        let mut manager = state.dev_workspaces.lock().await;
                        manager.remove_lease(&key, &workspace_id);
                        if let Some(run) = manager.runs.get_mut(&workspace_id) {
                            if let Some(task) = run.task_mut(&key) {
                                task.phase = WorkspaceTaskPhase::Stopped;
                                task.message = "已停止（无其他使用方，且由工作空间启动）".into();
                            }
                        }
                        stopped += 1;
                    }
                    Ok(snapshot) => {
                        failures.push(format!(
                            "{display_name}：任务仍处于活动状态（{}）",
                            snapshot.phase.label()
                        ));
                    }
                    Err(error) => {
                        failures.push(format!("{display_name}：{error}"));
                    }
                }
            } else {
                let mut manager = state.dev_workspaces.lock().await;
                manager.remove_lease(&key, &workspace_id);
                if let Some(run) = manager.runs.get_mut(&workspace_id) {
                    if let Some(task) = run.task_mut(&key) {
                        task.phase = WorkspaceTaskPhase::Released;
                        task.message = "任务配置已缺失，仅释放引用".into();
                    }
                }
                released += 1;
            }
        } else {
            let mut manager = state.dev_workspaces.lock().await;
            manager.remove_lease(&key, &workspace_id);
            if let Some(run) = manager.runs.get_mut(&workspace_id) {
                if let Some(task) = run.task_mut(&key) {
                    task.phase = WorkspaceTaskPhase::Released;
                    task.message = if inspection.last_lease {
                        "已释放引用（外部或手动启动，未停止）".into()
                    } else {
                        "已释放引用（仍由其他工作空间使用）".into()
                    };
                }
            }
            released += 1;
        }
    }
    let result = {
        let mut manager = state.dev_workspaces.lock().await;
        let Some(run) = manager.runs.get_mut(&workspace_id) else {
            return Err("工作空间运行记录丢失".into());
        };
        if failures.is_empty() {
            run.phase = WorkspaceRunPhase::Released;
            run.finished_unix_ms = Some(crate::dev_scan::now_unix_ms());
            run.message = format!(
                "已按依赖逆序释放引用：停止 {stopped} 个本应用启动任务，释放/保留 {released} 个共享或外部任务"
            );
        } else {
            run.phase = WorkspaceRunPhase::Failed;
            run.message = format!("释放部分任务失败：{}", failures.join("；"));
        }
        run.clone()
    };
    state
        .events
        .emit(crate::events::AppEvent::DevWorkspaceChanged);
    if failures.is_empty() {
        state.logger.info(
            "system",
            &format!(
                "工作空间已释放: {}（{}）",
                result.workspace_name, result.message
            ),
        );
        Ok(result)
    } else {
        Err(format!(
            "释放部分任务失败，已保留租约便于重试：{}",
            failures.join("；")
        ))
    }
}

fn standalone_task_display(config: &crate::dev::DevConfig, key: &crate::dev::DevTaskRef) -> String {
    config
        .projects
        .iter()
        .find(|project| project.id == key.project_id)
        .and_then(|project| {
            project
                .tasks
                .iter()
                .find(|task| task.id == key.task_id)
                .map(|task| format!("{} / {}", project.name, task.name))
        })
        .unwrap_or_else(|| format!("{} / {}", key.project_id, key.task_id))
}

async fn workspace_update_task(
    state: &AppState,
    workspace_id: &str,
    key: &crate::dev::DevTaskRef,
    update: impl FnOnce(&mut crate::dev_workspace::WorkspaceTaskRun),
) {
    {
        let mut manager = state.dev_workspaces.lock().await;
        if let Some(run) = manager.runs.get_mut(workspace_id) {
            if let Some(task) = run.task_mut(key) {
                update(task);
            }
        }
    }
    state
        .events
        .emit(crate::events::AppEvent::DevWorkspaceChanged);
}

fn workspace_http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_millis(1200))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

async fn tcp_ready(host: &str, port: u16) -> bool {
    let host = host.trim();
    let address = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    matches!(
        tokio::time::timeout(
            std::time::Duration::from_millis(400),
            tokio::net::TcpStream::connect(address),
        )
        .await,
        Ok(Ok(_))
    )
}

async fn http_ready(url: &str, expected: &[u16]) -> (bool, String) {
    match workspace_http_client().get(url).send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            let ok = if expected.is_empty() {
                (200..400).contains(&status)
            } else {
                expected.contains(&status)
            };
            (ok, format!("HTTP {status}"))
        }
        Err(error) => (false, format!("HTTP 请求失败：{error}")),
    }
}

async fn sleep_or_cancel(milliseconds: u64, cancel: &std::sync::atomic::AtomicBool) -> bool {
    use std::sync::atomic::Ordering;
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_millis(milliseconds.max(1));
    while tokio::time::Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        tokio::time::sleep(remaining.min(std::time::Duration::from_millis(50))).await;
    }
    !cancel.load(Ordering::Acquire)
}

enum WorkspaceWaitOutcome {
    Ready(String),
    Failed(String),
    Cancelled,
}

async fn wait_workspace_task_ready(
    state: &AppState,
    project: &crate::dev::DevProject,
    task: &crate::dev::DevTask,
    readiness: &crate::dev::DevReadiness,
    timeout_ms: u64,
    cancel: &std::sync::atomic::AtomicBool,
    workspace_id: &str,
    key: &crate::dev::DevTaskRef,
) -> WorkspaceWaitOutcome {
    use crate::dev::DevReadiness;
    use crate::dev_runtime::{format_exit_code, DevRunPhase};
    use std::sync::atomic::Ordering;
    let timeout_ms = if timeout_ms == 0 { 30_000 } else { timeout_ms };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    let mut last_reason = "等待任务就绪".to_string();
    let _ = project;
    loop {
        if cancel.load(Ordering::Acquire) {
            return WorkspaceWaitOutcome::Cancelled;
        }
        let snapshot = state.dev_runtime.list().await.into_iter().find(|snapshot| {
            snapshot.project_id == key.project_id && snapshot.task_id == key.task_id
        });
        let Some(snapshot) = snapshot else {
            return WorkspaceWaitOutcome::Failed("任务运行记录不存在".into());
        };
        match snapshot.phase {
            DevRunPhase::Failed => {
                return WorkspaceWaitOutcome::Failed(format!("任务失败：{}", snapshot.message));
            }
            DevRunPhase::Stopped => {
                return WorkspaceWaitOutcome::Failed(format!(
                    "任务在就绪前已停止：{}",
                    snapshot.message
                ));
            }
            DevRunPhase::Completed if task.persistent => {
                return WorkspaceWaitOutcome::Failed(format!(
                    "常驻任务在就绪前退出（退出码 {}）",
                    snapshot
                        .exit_code
                        .map(format_exit_code)
                        .unwrap_or_else(|| "未知".into())
                ));
            }
            _ => {}
        }
        let effective = match readiness {
            DevReadiness::Auto => {
                if task.persistent {
                    DevReadiness::ProcessAlive
                } else {
                    DevReadiness::OneShotSuccess
                }
            }
            other => other.clone(),
        };
        let ready = match &effective {
            DevReadiness::Auto => false,
            DevReadiness::ProcessAlive => {
                last_reason = format!("进程阶段：{}", snapshot.phase.label());
                snapshot.phase == DevRunPhase::Running
            }
            DevReadiness::OneShotSuccess => match snapshot.phase {
                DevRunPhase::Completed => match snapshot.exit_code {
                    Some(0) => true,
                    Some(code) => {
                        return WorkspaceWaitOutcome::Failed(format!(
                            "一次性任务退出码 {}",
                            format_exit_code(code)
                        ));
                    }
                    None => {
                        return WorkspaceWaitOutcome::Failed("一次性任务未返回退出码".into());
                    }
                },
                _ => {
                    last_reason = format!("一次性任务阶段：{}", snapshot.phase.label());
                    false
                }
            },
            DevReadiness::Tcp { host, port } => {
                let ok = tcp_ready(host, *port).await;
                last_reason = format!("等待 TCP {host}:{port}");
                ok
            }
            DevReadiness::Http {
                url,
                expected_statuses,
            } => {
                let (ok, reason) = http_ready(url, expected_statuses).await;
                last_reason = format!("{url}：{reason}");
                ok
            }
            DevReadiness::NginxSite { site_id } => {
                match check_dev_nginx_site(state, site_id.clone()).await {
                    Ok(site) if site.ready => {
                        last_reason = site.message;
                        true
                    }
                    Ok(site) => {
                        last_reason = format!("Nginx 站点未就绪：{}", site.message);
                        false
                    }
                    Err(error) => {
                        last_reason = format!("检查 Nginx 站点失败：{error}");
                        false
                    }
                }
            }
        };
        if ready {
            let message = match &effective {
                DevReadiness::Auto => "就绪".into(),
                DevReadiness::ProcessAlive => "进程运行中".into(),
                DevReadiness::OneShotSuccess => "一次性任务成功退出".into(),
                DevReadiness::Tcp { host, port } => format!("TCP {host}:{port} 可连接"),
                DevReadiness::Http {
                    url: _,
                    expected_statuses,
                } => format!(
                    "{}（{}）",
                    last_reason,
                    if expected_statuses.is_empty() {
                        "2xx/3xx"
                    } else {
                        "预期状态"
                    }
                ),
                DevReadiness::NginxSite { .. } => last_reason.clone(),
            };
            return WorkspaceWaitOutcome::Ready(message);
        }
        if tokio::time::Instant::now() >= deadline {
            return WorkspaceWaitOutcome::Failed(format!(
                "等待就绪超时（{timeout_ms} ms）：{last_reason}"
            ));
        }
        if !sleep_or_cancel(200, cancel).await {
            return WorkspaceWaitOutcome::Cancelled;
        }
        let _ = workspace_id;
    }
}

async fn cleanup_started_workspace_task(
    state: &AppState,
    project: &crate::dev::DevProject,
    task: &crate::dev::DevTask,
) -> (bool, String) {
    match state.dev_runtime.stop(&project.id, &task.id).await {
        Ok(snapshot) if !snapshot.phase.is_active() => {
            (true, "；已停止本次启动但未就绪的任务".to_string())
        }
        Ok(snapshot) => (
            false,
            format!(
                "；本次启动但未就绪的任务仍处于活动状态（{}），保留租约待释放",
                snapshot.phase.label()
            ),
        ),
        Err(error) => (
            false,
            format!("；本次启动但未就绪的任务停止失败（{error}），保留租约待释放"),
        ),
    }
}

struct WorkspaceTaskOutcome {
    key: crate::dev::DevTaskRef,
    phase: crate::dev_workspace::WorkspaceTaskPhase,
    message: String,
    attempts: u8,
    lease: bool,
    owned: bool,
    started_unix_ms: Option<i64>,
    ready_unix_ms: Option<i64>,
}

async fn run_workspace_task_attempt(
    state: &AppState,
    workspace_id: &str,
    project: &crate::dev::DevProject,
    task: &crate::dev::DevTask,
    def: &crate::dev::DevWorkspaceTask,
    key: &crate::dev::DevTaskRef,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> WorkspaceTaskOutcome {
    use crate::dev_runtime::DevRunPhase;
    use crate::dev_workspace::WorkspaceTaskPhase;
    use std::sync::atomic::Ordering;
    let max_attempts = usize::from(def.retry_count.min(10)) + 1;
    let retry_interval = if def.retry_interval_ms == 0 {
        1000
    } else {
        def.retry_interval_ms
    };
    let initial =
        state.dev_runtime.list().await.into_iter().find(|snapshot| {
            snapshot.project_id == key.project_id && snapshot.task_id == key.task_id
        });
    let initially_running = initial.as_ref().is_some_and(|snapshot| {
        matches!(snapshot.phase, DevRunPhase::Running | DevRunPhase::Starting)
    });
    if initial.as_ref().is_some_and(|snapshot| {
        !task.persistent
            && snapshot.phase == DevRunPhase::Completed
            && snapshot.exit_code == Some(0)
    }) && matches!(
        def.readiness,
        crate::dev::DevReadiness::Auto | crate::dev::DevReadiness::OneShotSuccess
    ) {
        return WorkspaceTaskOutcome {
            key: key.clone(),
            phase: WorkspaceTaskPhase::Reused,
            message: "一次性任务此前已成功完成，复用结果".into(),
            attempts: 0,
            lease: true,
            owned: false,
            started_unix_ms: None,
            ready_unix_ms: Some(crate::dev_scan::now_unix_ms()),
        };
    }
    let mut attempts = 0u8;
    for attempt_index in 0..max_attempts {
        if cancel.load(Ordering::Acquire) {
            return WorkspaceTaskOutcome {
                key: key.clone(),
                phase: WorkspaceTaskPhase::Cancelled,
                message: "在启动前已取消".into(),
                attempts,
                lease: false,
                owned: false,
                started_unix_ms: None,
                ready_unix_ms: None,
            };
        }
        attempts = (attempt_index + 1) as u8;
        let reuse_initial = attempt_index == 0 && initially_running;
        workspace_update_task(state, workspace_id, key, |run| {
            run.attempts = attempts;
            run.phase = WorkspaceTaskPhase::Starting;
            run.message = if reuse_initial {
                "复用已运行任务并等待就绪".into()
            } else {
                format!("第 {attempts} 次启动")
            };
        })
        .await;
        let mut reuse = reuse_initial;
        let mut started_now = false;
        let mut started_unix_ms = None;
        if !reuse {
            match state.dev_runtime.start(project, task).await {
                Ok(_) => {
                    started_now = true;
                    started_unix_ms = Some(crate::dev_scan::now_unix_ms());
                }
                Err(error) => {
                    let current = state.dev_runtime.list().await.into_iter().find(|snapshot| {
                        snapshot.project_id == key.project_id && snapshot.task_id == key.task_id
                    });
                    if current.as_ref().is_some_and(|snapshot| {
                        matches!(snapshot.phase, DevRunPhase::Running | DevRunPhase::Starting)
                    }) {
                        reuse = true;
                        started_now = false;
                    } else {
                        let message = format!("启动失败：{error}");
                        if attempt_index + 1 < max_attempts {
                            workspace_update_task(state, workspace_id, key, |run| {
                                run.message = format!(
                                    "{message}；{retry_interval}ms 后第 {} 次重试",
                                    attempts + 1
                                );
                            })
                            .await;
                            if !sleep_or_cancel(retry_interval, &cancel).await {
                                return WorkspaceTaskOutcome {
                                    key: key.clone(),
                                    phase: WorkspaceTaskPhase::Cancelled,
                                    message: "重试等待期间已取消".into(),
                                    attempts,
                                    lease: false,
                                    owned: false,
                                    started_unix_ms,
                                    ready_unix_ms: None,
                                };
                            }
                            continue;
                        }
                        return WorkspaceTaskOutcome {
                            key: key.clone(),
                            phase: WorkspaceTaskPhase::Failed,
                            message: if max_attempts > 1 {
                                format!("{message}（已重试 {} 次）", max_attempts - 1)
                            } else {
                                message
                            },
                            attempts,
                            lease: false,
                            owned: false,
                            started_unix_ms,
                            ready_unix_ms: None,
                        };
                    }
                }
            }
        }
        workspace_update_task(state, workspace_id, key, |run| {
            run.phase = WorkspaceTaskPhase::WaitingReady;
            run.message = format!(
                "{}，等待就绪：{}",
                if reuse {
                    "已复用运行中任务"
                } else {
                    "已启动"
                },
                run.readiness_label
            );
        })
        .await;
        match wait_workspace_task_ready(
            state,
            project,
            task,
            &def.readiness,
            def.timeout_ms,
            &cancel,
            workspace_id,
            key,
        )
        .await
        {
            WorkspaceWaitOutcome::Ready(message) => {
                let now = crate::dev_scan::now_unix_ms();
                return WorkspaceTaskOutcome {
                    key: key.clone(),
                    phase: if reuse {
                        WorkspaceTaskPhase::Reused
                    } else {
                        WorkspaceTaskPhase::Ready
                    },
                    message: if reuse {
                        format!("复用已运行任务；{message}")
                    } else {
                        message
                    },
                    attempts,
                    lease: true,
                    owned: !reuse,
                    started_unix_ms: if reuse { None } else { started_unix_ms },
                    ready_unix_ms: Some(now),
                };
            }
            WorkspaceWaitOutcome::Cancelled => {
                if started_now {
                    let (clean, note) = cleanup_started_workspace_task(state, project, task).await;
                    return WorkspaceTaskOutcome {
                        key: key.clone(),
                        phase: WorkspaceTaskPhase::Cancelled,
                        message: format!("等待就绪期间已取消{note}"),
                        attempts,
                        lease: !clean,
                        owned: !clean,
                        started_unix_ms,
                        ready_unix_ms: None,
                    };
                }
                return WorkspaceTaskOutcome {
                    key: key.clone(),
                    phase: WorkspaceTaskPhase::Cancelled,
                    message: "等待就绪期间已取消".into(),
                    attempts,
                    lease: false,
                    owned: false,
                    started_unix_ms: None,
                    ready_unix_ms: None,
                };
            }
            WorkspaceWaitOutcome::Failed(message) => {
                let mut residual = false;
                let mut cleanup_note = String::new();
                if started_now {
                    let (clean, note) = cleanup_started_workspace_task(state, project, task).await;
                    residual = !clean;
                    cleanup_note = note;
                }
                if residual {
                    return WorkspaceTaskOutcome {
                        key: key.clone(),
                        phase: WorkspaceTaskPhase::Failed,
                        message: format!("{message}{cleanup_note}"),
                        attempts,
                        lease: true,
                        owned: true,
                        started_unix_ms,
                        ready_unix_ms: None,
                    };
                }
                if cancel.load(Ordering::Acquire) {
                    return WorkspaceTaskOutcome {
                        key: key.clone(),
                        phase: WorkspaceTaskPhase::Cancelled,
                        message: format!("{message}{cleanup_note}"),
                        attempts,
                        lease: false,
                        owned: false,
                        started_unix_ms,
                        ready_unix_ms: None,
                    };
                }
                if attempt_index + 1 < max_attempts {
                    workspace_update_task(state, workspace_id, key, |run| {
                        run.message = format!(
                            "{message}{cleanup_note}；{retry_interval}ms 后第 {} 次重试",
                            attempts + 1
                        );
                    })
                    .await;
                    if !sleep_or_cancel(retry_interval, &cancel).await {
                        return WorkspaceTaskOutcome {
                            key: key.clone(),
                            phase: WorkspaceTaskPhase::Cancelled,
                            message: "重试等待期间已取消".into(),
                            attempts,
                            lease: false,
                            owned: false,
                            started_unix_ms,
                            ready_unix_ms: None,
                        };
                    }
                    continue;
                }
                return WorkspaceTaskOutcome {
                    key: key.clone(),
                    phase: WorkspaceTaskPhase::Failed,
                    message: if max_attempts > 1 {
                        format!("{message}{cleanup_note}（已重试 {} 次）", max_attempts - 1)
                    } else {
                        format!("{message}{cleanup_note}")
                    },
                    attempts,
                    lease: false,
                    owned: false,
                    started_unix_ms,
                    ready_unix_ms: None,
                };
            }
        }
    }
    WorkspaceTaskOutcome {
        key: key.clone(),
        phase: WorkspaceTaskPhase::Failed,
        message: "未能完成启动".into(),
        attempts,
        lease: false,
        owned: false,
        started_unix_ms: None,
        ready_unix_ms: None,
    }
}

async fn run_workspace_orchestration(
    state: std::sync::Arc<AppState>,
    workspace_id: String,
    preflight: crate::dev_workspace::WorkspacePreflight,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use crate::dev_workspace::{WorkspaceRunPhase, WorkspaceTaskPhase};
    use std::sync::atomic::Ordering;
    let config = match workspace_config(&state).await {
        Ok(config) => config,
        Err(error) => {
            let mut manager = state.dev_workspaces.lock().await;
            if let Some(run) = manager.runs.get_mut(&workspace_id) {
                run.phase = WorkspaceRunPhase::Failed;
                run.message = format!("无法读取工作空间配置：{error}");
                run.finished_unix_ms = Some(crate::dev_scan::now_unix_ms());
            }
            let run_id = manager
                .active
                .get(&workspace_id)
                .map(|active| active.run_id);
            if manager
                .active
                .get(&workspace_id)
                .is_some_and(|active| Some(active.run_id) == run_id)
            {
                manager.active.remove(&workspace_id);
            }
            drop(manager);
            state
                .events
                .emit(crate::events::AppEvent::DevWorkspaceChanged);
            return;
        }
    };
    let workspace = match config
        .workspaces
        .iter()
        .find(|workspace| workspace.id == workspace_id)
        .cloned()
    {
        Some(workspace) => workspace,
        None => {
            let mut manager = state.dev_workspaces.lock().await;
            if let Some(run) = manager.runs.get_mut(&workspace_id) {
                run.phase = WorkspaceRunPhase::Failed;
                run.message = "工作空间配置已被删除".into();
                run.finished_unix_ms = Some(crate::dev_scan::now_unix_ms());
            }
            manager.active.remove(&workspace_id);
            drop(manager);
            state
                .events
                .emit(crate::events::AppEvent::DevWorkspaceChanged);
            return;
        }
    };
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    for layer in preflight.layers.clone() {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let mut work_items = Vec::new();
        for key in &layer {
            let current_phase = {
                let manager = state.dev_workspaces.lock().await;
                manager
                    .runs
                    .get(&workspace_id)
                    .and_then(|run| run.task(key).map(|task| task.phase))
            };
            if current_phase.is_some_and(WorkspaceTaskPhase::is_ready) {
                continue;
            }
            let Some(def) = workspace.tasks.iter().find(|task| {
                task.project_id.trim() == key.project_id && task.task_id.trim() == key.task_id
            }) else {
                workspace_update_task(&state, &workspace_id, key, |run| {
                    run.phase = WorkspaceTaskPhase::Failed;
                    run.message = "工作空间配置中缺少任务定义".into();
                })
                .await;
                continue;
            };
            let mut blocked = None;
            for dependency in &def.depends_on {
                let dep_key = crate::dev::DevTaskRef {
                    project_id: dependency.project_id.trim().to_string(),
                    task_id: dependency.task_id.trim().to_string(),
                };
                let dep_phase = {
                    let manager = state.dev_workspaces.lock().await;
                    manager
                        .runs
                        .get(&workspace_id)
                        .and_then(|run| run.task(&dep_key).map(|task| task.phase))
                };
                if !dep_phase.is_some_and(WorkspaceTaskPhase::is_ready) {
                    blocked = Some(format!(
                        "{}（{}）",
                        standalone_task_display(&config, &dep_key),
                        dep_phase.unwrap_or(WorkspaceTaskPhase::Pending).label()
                    ));
                    break;
                }
            }
            if let Some(blocked) = blocked {
                workspace_update_task(&state, &workspace_id, key, |run| {
                    run.phase = WorkspaceTaskPhase::Skipped;
                    run.message = format!("依赖任务未就绪：{blocked}");
                })
                .await;
                continue;
            }
            let Some(project) = config
                .projects
                .iter()
                .find(|project| project.id == key.project_id)
                .cloned()
            else {
                workspace_update_task(&state, &workspace_id, key, |run| {
                    run.phase = WorkspaceTaskPhase::Failed;
                    run.message = "缺少开发项目".into();
                })
                .await;
                continue;
            };
            let Some(task) = project
                .tasks
                .iter()
                .find(|task| task.id == key.task_id)
                .cloned()
            else {
                workspace_update_task(&state, &workspace_id, key, |run| {
                    run.phase = WorkspaceTaskPhase::Failed;
                    run.message = "缺少启动任务".into();
                })
                .await;
                continue;
            };
            work_items.push((key.clone(), project, task, def.clone()));
        }
        if work_items.is_empty() {
            continue;
        }
        let mut set = tokio::task::JoinSet::new();
        for (key, project, task, def) in work_items {
            let state = state.clone();
            let cancel = cancel.clone();
            let semaphore = semaphore.clone();
            let workspace_id = workspace_id.clone();
            set.spawn(async move {
                let _permit = semaphore.acquire_owned().await.ok();
                run_workspace_task_attempt(
                    &state,
                    &workspace_id,
                    &project,
                    &task,
                    &def,
                    &key,
                    cancel,
                )
                .await
            });
        }
        while let Some(joined) = set.join_next().await {
            let Ok(outcome) = joined else {
                continue;
            };
            {
                let mut manager = state.dev_workspaces.lock().await;
                if outcome.lease {
                    manager.add_lease(outcome.key.clone(), &workspace_id, outcome.owned);
                }
                if let Some(run) = manager.runs.get_mut(&workspace_id) {
                    if let Some(task) = run.task_mut(&outcome.key) {
                        task.phase = outcome.phase;
                        task.message = outcome.message;
                        task.attempts = outcome.attempts;
                        task.owned = outcome.owned;
                        if outcome.started_unix_ms.is_some() {
                            task.started_unix_ms = outcome.started_unix_ms;
                        }
                        if outcome.ready_unix_ms.is_some() {
                            task.ready_unix_ms = outcome.ready_unix_ms;
                        }
                    }
                }
            }
            state
                .events
                .emit(crate::events::AppEvent::DevWorkspaceChanged);
        }
    }
    let mut manager = state.dev_workspaces.lock().await;
    if let Some(run) = manager.runs.get_mut(&workspace_id) {
        let total = run.tasks.len();
        let ready = run
            .tasks
            .iter()
            .filter(|task| task.phase.is_ready())
            .count();
        let failed = run
            .tasks
            .iter()
            .filter(|task| task.phase == WorkspaceTaskPhase::Failed)
            .count();
        let skipped = run
            .tasks
            .iter()
            .filter(|task| task.phase == WorkspaceTaskPhase::Skipped)
            .count();
        let cancelled = run
            .tasks
            .iter()
            .filter(|task| task.phase == WorkspaceTaskPhase::Cancelled)
            .count();
        run.phase = if cancel.load(Ordering::Acquire) {
            WorkspaceRunPhase::Cancelled
        } else if ready == total && total > 0 {
            WorkspaceRunPhase::Succeeded
        } else {
            WorkspaceRunPhase::Failed
        };
        run.finished_unix_ms = Some(crate::dev_scan::now_unix_ms());
        run.message = format!(
            "{}：已就绪 {ready}/{total}，失败 {failed}，跳过 {skipped}，取消 {cancelled}",
            run.phase.label()
        );
    }
    manager.active.remove(&workspace_id);
    drop(manager);
    state
        .events
        .emit(crate::events::AppEvent::DevWorkspaceChanged);
}

pub async fn get_dev_ports_view(
    state: &AppState,
) -> Result<crate::dev_ports::DevPortsView, String> {
    let (config, config_error) = match dev_docker_config(state).await {
        Ok(config) => (config, None),
        Err(error) => (crate::dev::DevConfig::default(), Some(error)),
    };
    let runs = state.dev_runtime.list().await;
    let backend = state.dev_port_backend.clone();
    let runtime = state.dev_docker.clone();
    let checked_unix_ms = crate::dev_scan::now_unix_ms();
    let mut view = tokio::task::spawn_blocking(move || {
        crate::dev_ports::build_dev_ports_view(
            &config,
            &runs,
            backend.as_ref(),
            &runtime,
            checked_unix_ms,
        )
    })
    .await
    .map_err(|error| format!("端口视图后台线程异常：{error}"))?;
    if let Some(error) = config_error {
        view.warnings.insert(0, error);
    }
    Ok(view)
}

// ---- Development project scanning, environment detection and import ----

pub async fn list_dev_scan_roots(state: &AppState) -> crate::dev_scan::DevScanRootsView {
    let mut store = state.dev_services.lock().await;
    if store.load_error().is_some() {
        store.reload();
    }
    crate::dev_scan::DevScanRootsView {
        roots: store.config().scan_roots.clone(),
        warning: store.load_error().map(str::to_string),
    }
}

pub async fn create_dev_scan_root(
    state: &AppState,
    draft: crate::dev::DevScanRootDraft,
) -> Result<crate::dev::DevScanRoot, String> {
    let mut store = state.dev_services.lock().await;
    let (next, root) = crate::dev_scan::create_scan_root(store.config(), draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("扫描根目录已创建: {}", root.path));
    Ok(root)
}

pub async fn update_dev_scan_root(
    state: &AppState,
    id: String,
    draft: crate::dev::DevScanRootDraft,
) -> Result<crate::dev::DevScanRoot, String> {
    let mut store = state.dev_services.lock().await;
    let (next, root) = crate::dev_scan::update_scan_root(store.config(), &id, draft)?;
    store.replace_config(next)?;
    state
        .logger
        .info("system", &format!("扫描根目录已更新: {}", root.path));
    Ok(root)
}

pub async fn set_dev_scan_root_enabled(
    state: &AppState,
    id: String,
    enabled: bool,
) -> Result<crate::dev::DevScanRoot, String> {
    let mut store = state.dev_services.lock().await;
    let (next, root) = crate::dev_scan::set_scan_root_enabled(store.config(), &id, enabled)?;
    store.replace_config(next)?;
    state.logger.info(
        "system",
        &format!(
            "扫描根目录已{}: {}",
            if root.enabled { "启用" } else { "停用" },
            root.path
        ),
    );
    Ok(root)
}

pub async fn delete_dev_scan_root(state: &AppState, id: String) -> Result<(), String> {
    let mut store = state.dev_services.lock().await;
    let next = crate::dev_scan::delete_scan_root(store.config(), &id)?;
    store.replace_config(next)?;
    {
        let mut scan = state.dev_scan_state.lock().await;
        scan.root_results.remove(&id);
        scan.candidates.retain(|_, entry| entry.root_id != id);
    }
    state.logger.info("system", "扫描根目录已删除");
    Ok(())
}

pub async fn scan_dev_roots(
    state: &AppState,
    root_ids: Option<Vec<String>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<crate::dev_scan::DevScanBatch, String> {
    use std::sync::atomic::Ordering;
    let config = dev_docker_config(state).await?;
    let all_roots = config.scan_roots.clone();
    let roots: Vec<crate::dev::DevScanRoot> = match root_ids {
        Some(ids) => {
            let mut selected = Vec::new();
            for id in ids {
                let root = all_roots
                    .iter()
                    .find(|root| root.id == id)
                    .cloned()
                    .ok_or_else(|| format!("扫描根目录不存在：{id}"))?;
                if !selected
                    .iter()
                    .any(|item: &crate::dev::DevScanRoot| item.id == root.id)
                {
                    selected.push(root);
                }
            }
            selected
        }
        None => all_roots
            .iter()
            .filter(|root| root.enabled)
            .cloned()
            .collect(),
    };
    if roots.is_empty() {
        return Err("没有启用的扫描根目录；请先添加或启用扫描根目录".into());
    }
    let previous_results = state.dev_scan_state.lock().await.root_results.clone();
    let backend = state.dev_scan_backend.clone();
    let mut outcomes = Vec::new();
    let mut successful: Vec<(String, backswitch_dev_toolchain::scan::ScanRootResult)> = Vec::new();
    let mut cancelled = false;
    for root in &roots {
        if cancel.load(Ordering::Acquire) {
            cancelled = true;
            break;
        }
        let label = crate::dev_scan::root_label(root);
        let options = crate::dev_scan::scan_options_for_root(root);
        let previous = previous_results.get(&root.id).cloned();
        let backend_for_scan = backend.clone();
        let root_for_scan = root.clone();
        let options_for_scan = options.clone();
        let cancel_for_scan = cancel.clone();
        let join = tokio::task::spawn_blocking(move || {
            backend_for_scan.scan_root(
                &root_for_scan,
                &options_for_scan,
                previous.as_ref(),
                &cancel_for_scan,
            )
        })
        .await;
        let result = match join {
            Ok(result) => result,
            Err(error) => Err(format!("扫描后台线程异常：{error}")),
        };
        match result {
            Ok(scan_result) => {
                outcomes.push(crate::dev_scan::DevScanRootOutcome {
                    root_id: root.id.clone(),
                    label: label.clone(),
                    path: scan_result.root.clone(),
                    projects: scan_result.projects.len(),
                    scanned_dirs: scan_result.scanned_dirs,
                    scanned_entries: scan_result.scanned_entries,
                    truncated: scan_result.truncated,
                    reused_candidates: scan_result.reused_candidates,
                    warnings: scan_result.warnings.clone(),
                    error: None,
                });
                successful.push((root.id.clone(), scan_result));
            }
            Err(error) if cancel.load(Ordering::Acquire) || error.contains("扫描已取消") => {
                cancelled = true;
                outcomes.push(crate::dev_scan::DevScanRootOutcome {
                    root_id: root.id.clone(),
                    label,
                    path: root.path.clone(),
                    projects: 0,
                    scanned_dirs: 0,
                    scanned_entries: 0,
                    truncated: false,
                    reused_candidates: 0,
                    warnings: Vec::new(),
                    error: Some("扫描已取消".into()),
                });
                break;
            }
            Err(error) => {
                outcomes.push(crate::dev_scan::DevScanRootOutcome {
                    root_id: root.id.clone(),
                    label,
                    path: root.path.clone(),
                    projects: 0,
                    scanned_dirs: 0,
                    scanned_entries: 0,
                    truncated: false,
                    reused_candidates: 0,
                    warnings: Vec::new(),
                    error: Some(error),
                });
            }
        }
    }

    let mut batch_entries: Vec<crate::dev_scan::ScannedProjectEntry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut warnings = Vec::new();
    for (root_id, result) in &successful {
        let Some(root) = roots.iter().find(|root| &root.id == root_id) else {
            continue;
        };
        let label = crate::dev_scan::root_label(root);
        for project in &result.projects {
            let key = crate::dev_scan::scan_project_key(&root.location, &project.path);
            if !seen.insert(key.clone()) {
                warnings.push(format!(
                    "多个扫描根目录发现同一项目路径，已合并：{}（{}）",
                    project.path,
                    root.location.label()
                ));
                continue;
            }
            batch_entries.push(crate::dev_scan::ScannedProjectEntry {
                key,
                root_id: root.id.clone(),
                root_label: label.clone(),
                location: root.location.clone(),
                project: project.clone(),
            });
        }
    }
    batch_entries.sort_by(|a, b| {
        crate::dev_scan::environment_sort_key(&a.location)
            .cmp(&crate::dev_scan::environment_sort_key(&b.location))
            .then_with(|| a.project.path.cmp(&b.project.path))
    });
    let reused_candidates = successful
        .iter()
        .map(|(_, result)| result.reused_candidates)
        .sum();
    let truncated = outcomes.iter().any(|outcome| outcome.truncated);

    {
        let mut store = state.dev_scan_state.lock().await;
        for (root_id, result) in &successful {
            store.root_results.insert(root_id.clone(), result.clone());
        }
        let roots_by_id: std::collections::HashMap<&str, &crate::dev::DevScanRoot> = all_roots
            .iter()
            .map(|root| (root.id.as_str(), root))
            .collect();
        store
            .root_results
            .retain(|root_id, _| roots_by_id.contains_key(root_id.as_str()));
        let mut candidates = std::collections::HashMap::new();
        for root in &all_roots {
            let Some(result) = store.root_results.get(&root.id) else {
                continue;
            };
            let label = crate::dev_scan::root_label(root);
            for project in &result.projects {
                let key = crate::dev_scan::scan_project_key(&root.location, &project.path);
                candidates.entry(key.clone()).or_insert_with(|| {
                    crate::dev_scan::ScannedProjectEntry {
                        key,
                        root_id: root.id.clone(),
                        root_label: label.clone(),
                        location: root.location.clone(),
                        project: project.clone(),
                    }
                });
            }
        }
        store.candidates = candidates;
    }

    Ok(crate::dev_scan::DevScanBatch {
        roots: outcomes,
        entries: batch_entries,
        warnings,
        cancelled,
        truncated,
        reused_candidates,
    })
}

pub async fn preview_dev_scan_import(
    state: &AppState,
    entries: &[crate::dev_scan::ScannedProjectEntry],
) -> Result<crate::dev_scan::DevImportPreview, String> {
    let config = dev_docker_config(state).await?;
    Ok(crate::dev_scan::build_import_preview(&config, entries))
}

pub async fn import_dev_scan_projects(
    state: &AppState,
    selections: Vec<crate::dev_scan::DevImportSelection>,
) -> Result<crate::dev_scan::DevImportReport, String> {
    let candidates = state.dev_scan_state.lock().await.candidates.clone();
    let mut store = state.dev_services.lock().await;
    if let Some(error) = store.load_error() {
        return Err(format!("开发服务配置未载入：{error}"));
    }
    let (next, report) =
        crate::dev_scan::apply_scan_imports(store.config(), &candidates, &selections)?;
    store.replace_config(next)?;
    state.logger.info(
        "system",
        &format!(
            "扫描导入完成：新增 {}，更新 {}，跳过 {}",
            report.imported.len(),
            report.updated.len(),
            report.skipped.len()
        ),
    );
    Ok(report)
}

pub async fn detect_dev_environments(state: &AppState) -> Vec<crate::dev_scan::DevEnvironmentView> {
    let backend = state.dev_scan_backend.clone();
    let mut locations = backend.list_locations();
    if let Ok(config) = dev_docker_config(state).await {
        for root in config.scan_roots {
            if !locations.iter().any(|location| location == &root.location) {
                locations.push(root.location);
            }
        }
    }
    locations.sort_by_key(crate::dev_scan::environment_sort_key);
    locations.dedup();
    let mut views = Vec::new();
    for location in locations {
        let backend_for_probe = backend.clone();
        let probe_location = location.clone();
        let result = tokio::task::spawn_blocking(move || {
            backend_for_probe.probe_environment(&probe_location)
        })
        .await;
        let report = match result {
            Ok(Ok(report)) => Ok(report),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(format!("环境探测后台线程异常：{error}")),
        };
        views.push(crate::dev_scan::DevEnvironmentView {
            label: location.label(),
            location,
            report,
        });
    }
    views
}

pub(crate) fn normalize_caddy_admin_listen(input: &str) -> Result<String, String> {
    let value = input.trim();
    let candidate = if value.starts_with(':') {
        format!("http://127.0.0.1{}", value)
    } else if value.starts_with("http://") {
        value.to_string()
    } else if value.starts_with("https://") {
        return Err("管理接口暂不支持 HTTPS，请填写 HTTP 监听地址".into());
    } else {
        format!("http://{}", value)
    };
    let url = url::Url::parse(&candidate).map_err(|_| "管理地址格式无效".to_string())?;
    if url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("管理地址不能包含路径、认证信息、查询参数或片段".into());
    }
    let host = match url.host() {
        Some(url::Host::Ipv6(ip)) => format!("[{}]", ip),
        Some(host) => host.to_string(),
        None => return Err("管理地址缺少主机名".into()),
    };
    let port = url
        .port()
        .filter(|p| *p != 0)
        .ok_or_else(|| "管理地址必须包含有效端口".to_string())?;
    Ok(if value.starts_with(':') {
        format!(":{}", port)
    } else {
        format!("{}:{}", host, port)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_admin_addresses_without_silently_dropping_https() {
        assert_eq!(
            normalize_caddy_admin_listen("http://localhost:2019").unwrap(),
            "localhost:2019"
        );
        assert_eq!(normalize_caddy_admin_listen(":2019").unwrap(), ":2019");
        assert_eq!(
            normalize_caddy_admin_listen("[::1]:2019").unwrap(),
            "[::1]:2019"
        );
        for value in [
            "https://localhost:2019",
            "localhost",
            "localhost:0",
            "localhost:invalid",
            "http://localhost:2019/config",
        ] {
            assert!(normalize_caddy_admin_listen(value).is_err(), "{}", value);
        }
    }

    struct StubDockerBackend {
        running: std::sync::Mutex<std::collections::HashSet<String>>,
        nginx_config: std::sync::Mutex<String>,
        nginx_reload_calls: std::sync::atomic::AtomicUsize,
        nginx_test_fail: std::sync::atomic::AtomicBool,
    }

    impl StubDockerBackend {
        fn new() -> Self {
            Self {
                running: std::sync::Mutex::new(std::collections::HashSet::new()),
                nginx_config: std::sync::Mutex::new(String::new()),
                nginx_reload_calls: std::sync::atomic::AtomicUsize::new(0),
                nginx_test_fail: std::sync::atomic::AtomicBool::new(false),
            }
        }

        fn full_id(selector: &str) -> Result<&'static str, String> {
            match selector.trim() {
                "web" | "full-web-container-id" => Ok("full-web-container-id"),
                other => Err(format!("未找到容器：{other}")),
            }
        }
    }

    impl crate::dev_docker::DockerBackend for StubDockerBackend {
        fn info(
            &self,
            _host: &crate::dev::DockerHost,
        ) -> Result<crate::dev_docker::DockerEngineInfo, String> {
            Ok(crate::dev_docker::DockerEngineInfo {
                context: "default".into(),
                engine_id: "engine-test".into(),
                name: "docker-desktop".into(),
                server_version: "29.0.0".into(),
                os_type: "linux".into(),
            })
        }

        fn list_containers(
            &self,
            _host: &crate::dev::DockerHost,
            _all: bool,
        ) -> Result<Vec<crate::dev_docker::DockerContainerSummary>, String> {
            let running = self
                .running
                .lock()
                .unwrap()
                .contains("full-web-container-id");
            Ok(vec![crate::dev_docker::DockerContainerSummary {
                id: "full-web-container-id".into(),
                name: "web".into(),
                image: "nginx:latest".into(),
                state: if running {
                    "running".into()
                } else {
                    "exited".into()
                },
                status: if running { "Up 1 minute" } else { "Exited (0)" }.into(),
                ports: "127.0.0.1:8080->80/tcp".into(),
                compose_project: None,
                compose_service: None,
            }])
        }

        fn inspect_container(
            &self,
            _host: &crate::dev::DockerHost,
            selector: &str,
        ) -> Result<crate::dev_docker::DockerContainerDetail, String> {
            let id = Self::full_id(selector)?;
            let running = self.running.lock().unwrap().contains(id);
            Ok(crate::dev_docker::DockerContainerDetail {
                id: id.into(),
                name: "web".into(),
                image: "nginx:latest".into(),
                running,
                state: if running {
                    "running".into()
                } else {
                    "exited".into()
                },
                ports: vec![crate::dev_docker::DockerPublishedPort {
                    host_ip: "127.0.0.1".into(),
                    host_port: 8080,
                    container_port: 80,
                    protocol: "tcp".into(),
                }],
                mounts: vec!["/tmp/site:/usr/share/nginx/html:ro".into()],
                compose_project: None,
                compose_service: None,
            })
        }

        fn start_container(
            &self,
            _host: &crate::dev::DockerHost,
            container_id: &str,
        ) -> Result<(), String> {
            let id = Self::full_id(container_id)?;
            self.running.lock().unwrap().insert(id.into());
            Ok(())
        }

        fn stop_container(
            &self,
            _host: &crate::dev::DockerHost,
            container_id: &str,
        ) -> Result<(), String> {
            let id = Self::full_id(container_id)?;
            self.running.lock().unwrap().remove(id);
            Ok(())
        }

        fn container_logs(
            &self,
            _host: &crate::dev::DockerHost,
            container_id: &str,
            _tail: u32,
        ) -> Result<String, String> {
            Ok(format!("{container_id} log line\n"))
        }

        fn compose_config(
            &self,
            _spec: &crate::dev_docker::ComposeSpec,
        ) -> Result<crate::dev_docker::ComposeConfigInfo, String> {
            Err("测试未使用 Compose 后端".into())
        }

        fn compose_ps(
            &self,
            _spec: &crate::dev_docker::ComposeSpec,
        ) -> Result<Vec<crate::dev_docker::ComposeContainer>, String> {
            Ok(Vec::new())
        }

        fn compose_up(
            &self,
            _spec: &crate::dev_docker::ComposeSpec,
            _services: &[String],
        ) -> Result<(), String> {
            Err("测试未使用 Compose 后端".into())
        }

        fn compose_logs(
            &self,
            _spec: &crate::dev_docker::ComposeSpec,
            _services: &[String],
            _tail: u32,
        ) -> Result<String, String> {
            Err("测试未使用 Compose 后端".into())
        }

        fn exec_nginx(
            &self,
            _host: &crate::dev::DockerHost,
            container_id: &str,
            operation: &str,
        ) -> Result<String, String> {
            use std::sync::atomic::Ordering;
            match operation {
                "config" => Ok(self.nginx_config.lock().unwrap().clone()),
                "test" => {
                    if self.nginx_test_fail.load(Ordering::Acquire) {
                        Err("nginx: configuration file /etc/nginx/nginx.conf test failed".into())
                    } else {
                        Ok(format!(
                            "nginx: configuration file /etc/nginx/nginx.conf test is successful（{container_id}）\n"
                        ))
                    }
                }
                "reload" => {
                    self.nginx_reload_calls.fetch_add(1, Ordering::AcqRel);
                    Ok("signal process started\n".into())
                }
                other => Err(format!("unexpected nginx operation {other}")),
            }
        }
    }

    struct StubHttp;

    impl crate::dev_docker::HttpChecker for StubHttp {
        fn probe<'a>(
            &'a self,
            url: &'a str,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = crate::dev_docker::HttpProbe> + Send + 'a>,
        > {
            Box::pin(async move {
                crate::dev_docker::HttpProbe {
                    url: url.to_string(),
                    ok: true,
                    status: Some(200),
                    error: None,
                }
            })
        }
    }

    #[tokio::test]
    async fn service_manages_docker_resources_with_resolved_identity_and_shared_site_flow() {
        use crate::dev::{
            DevComposeDraft, DevContainerDraft, DevNginxSiteDraft, DockerHost, NginxMode,
        };
        use crate::dev_docker::{DockerRuntime, SiteStartOutcome};
        use crate::events::EventHub;
        use crate::test_support::Directory;
        use std::sync::Arc;

        let dir = Directory::new();
        let downloads = dir.0.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let paths = crate::paths::Paths::custom(dir.0.clone(), dir.0.clone(), downloads);
        let mut state = AppState::create(paths, EventHub::new()).unwrap();
        let backend = Arc::new(StubDockerBackend::new());
        Arc::get_mut(&mut state).expect("测试状态应唯一").dev_docker =
            DockerRuntime::with_backend(backend.clone(), Arc::new(StubHttp));

        let discovery = discover_dev_docker(&state, DockerHost::Windows)
            .await
            .unwrap();
        assert_eq!(discovery.engine.engine_id, "engine-test");
        assert_eq!(discovery.containers.len(), 1);
        assert_eq!(discovery.containers[0].name, "web");

        assert!(create_dev_container(
            &state,
            DevContainerDraft {
                name: "缺失容器".into(),
                container_id: "missing".into(),
                ..DevContainerDraft::default()
            }
        )
        .await
        .is_err());

        let container = create_dev_container(
            &state,
            DevContainerDraft {
                name: "Web 容器".into(),
                description: "本地 Nginx".into(),
                host: DockerHost::Windows,
                container_id: "web".into(),
                container_name: "ignored".into(),
            },
        )
        .await
        .unwrap();
        assert_eq!(container.container_id, "full-web-container-id");
        assert_eq!(container.container_name, "web");

        let compose_draft = DevComposeDraft {
            name: "商城 Compose".into(),
            host: DockerHost::Windows,
            working_dir: r"D:\Projects\shop".into(),
            compose_file: "compose.yaml".into(),
            project_name: "shop".into(),
            services: vec!["web".into()],
            ..DevComposeDraft::default()
        };
        let compose = create_dev_compose(&state, compose_draft.clone())
            .await
            .unwrap();
        let mut shared_draft = DevNginxSiteDraft::default();
        shared_draft.name = "商城前台".into();
        shared_draft.mode = NginxMode::SharedContainer;
        shared_draft.container_binding_id = container.id.clone();
        shared_draft.site_url = "http://shop.localhost:8080/".into();
        let site = create_dev_nginx_site(&state, shared_draft).await.unwrap();
        let mut compose_site_draft = DevNginxSiteDraft::default();
        compose_site_draft.name = "商城中台".into();
        compose_site_draft.mode = NginxMode::Compose;
        compose_site_draft.compose_binding_id = compose.id.clone();
        compose_site_draft.site_url = "http://admin.localhost:8082/".into();
        let compose_site = create_dev_nginx_site(&state, compose_site_draft)
            .await
            .unwrap();

        let listed = list_dev_docker_resources(&state).await;
        assert_eq!(listed.containers.len(), 1);
        assert_eq!(listed.compose_projects.len(), 1);
        assert_eq!(listed.nginx_sites.len(), 2);
        assert!(listed.warning.is_none());

        let updated_container = update_dev_container(
            &state,
            container.id.clone(),
            DevContainerDraft {
                name: "Web 容器新版".into(),
                container_id: "web".into(),
                ..DevContainerDraft::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(updated_container.name, "Web 容器新版");
        assert_eq!(updated_container.container_id, "full-web-container-id");
        let updated_compose = update_dev_compose(
            &state,
            compose.id.clone(),
            DevComposeDraft {
                name: "商城 Compose 新版".into(),
                ..compose_draft
            },
        )
        .await
        .unwrap();
        assert_eq!(updated_compose.name, "商城 Compose 新版");

        assert!(delete_dev_container(&state, container.id.clone())
            .await
            .unwrap_err()
            .contains("商城前台"));
        assert!(delete_dev_compose(&state, compose.id.clone())
            .await
            .unwrap_err()
            .contains("商城中台"));

        let started = start_dev_container(&state, container.id.clone())
            .await
            .unwrap();
        assert!(started.running);
        assert!(started.owned);
        let view = get_dev_docker_view(&state).await.unwrap();
        assert!(view.containers[0].running);
        assert!(get_dev_container_logs(&state, container.id.clone())
            .await
            .unwrap()
            .contains("full-web-container-id"));

        let SiteStartOutcome::Started(site_snapshot) =
            start_dev_nginx_site(&state, site.id.clone(), false)
                .await
                .unwrap()
        else {
            panic!("共享 Nginx 站点不应要求 Compose 确认");
        };
        assert!(site_snapshot.active);
        assert!(site_snapshot.ready);
        assert!(site_snapshot.message.contains("站点可用"));

        assert!(update_dev_container(
            &state,
            container.id.clone(),
            DevContainerDraft {
                name: "不应保存".into(),
                container_id: "web".into(),
                ..DevContainerDraft::default()
            }
        )
        .await
        .unwrap_err()
        .contains("无法修改"));
        assert!(delete_dev_container(&state, container.id.clone())
            .await
            .unwrap_err()
            .contains("无法删除"));

        let blocked = stop_dev_container(&state, container.id.clone())
            .await
            .unwrap();
        assert!(blocked.running);
        assert!(blocked.message.contains("未停止"));
        assert!(backend
            .running
            .lock()
            .unwrap()
            .contains("full-web-container-id"));

        let checked = check_dev_nginx_site(&state, site.id.clone()).await.unwrap();
        assert!(checked.ready);
        assert_eq!(
            checked
                .report
                .as_ref()
                .and_then(|report| report.site.as_ref())
                .and_then(|probe| probe.status),
            Some(200)
        );

        let released = stop_dev_nginx_site(&state, site.id.clone()).await.unwrap();
        assert!(!released.active);
        assert!(released.message.contains("共享"));
        assert!(backend
            .running
            .lock()
            .unwrap()
            .contains("full-web-container-id"));

        let stopped = stop_dev_container(&state, container.id.clone())
            .await
            .unwrap();
        assert!(!stopped.running);
        assert!(!backend
            .running
            .lock()
            .unwrap()
            .contains("full-web-container-id"));

        delete_dev_nginx_site(&state, compose_site.id)
            .await
            .unwrap();
        delete_dev_nginx_site(&state, site.id).await.unwrap();
        delete_dev_compose(&state, compose.id).await.unwrap();
        delete_dev_container(&state, container.id).await.unwrap();
        let listed = list_dev_docker_resources(&state).await;
        assert!(listed.containers.is_empty());
        assert!(listed.compose_projects.is_empty());
        assert!(listed.nginx_sites.is_empty());
        assert!(state.dev_docker.shutdown_owned().is_ok());
    }

    struct LocalTestScanBackend;

    impl crate::dev_scan::DevScanBackend for LocalTestScanBackend {
        fn scan_root(
            &self,
            root: &crate::dev::DevScanRoot,
            options: &crate::dev_scan::ScanOptions,
            previous: Option<&crate::dev_scan::ScanRootResult>,
            cancel: &std::sync::atomic::AtomicBool,
        ) -> Result<crate::dev_scan::ScanRootResult, String> {
            use std::sync::atomic::Ordering;
            if cancel.load(Ordering::Acquire) {
                return Err("扫描已取消".into());
            }
            let mut options = options.clone();
            options.windows_paths = false;
            options.max_depth = root.max_depth;
            let cancelled = || cancel.load(Ordering::Acquire);
            crate::dev_scan::scan_root_cached(
                &crate::dev_scan::LocalScanFs,
                &root.path,
                &options,
                &cancelled,
                previous,
            )
        }

        fn probe_environment(
            &self,
            location: &crate::dev::DevLocation,
        ) -> Result<crate::dev_scan::EnvironmentReport, String> {
            Ok(crate::dev_scan::EnvironmentReport {
                label: location.label(),
                available: true,
                shells: Vec::new(),
                tools: vec![crate::dev_scan::EnvToolReport {
                    tool: "node".into(),
                    path: Some("/usr/bin/node".into()),
                    version: Some("v22.0.0".into()),
                    error: None,
                }],
                node: crate::dev_scan::EnvNodeReport {
                    nvm_dir: Some("/home/test/.nvm".into()),
                    installed_versions: vec!["22.0.0".into()],
                    default_version: Some("22.0.0".into()),
                    system_path: Some("/usr/bin/node".into()),
                    system_version: Some("v22.0.0".into()),
                    error: None,
                },
                warnings: Vec::new(),
                checked_unix_ms: 123,
            })
        }

        fn list_locations(&self) -> Vec<crate::dev::DevLocation> {
            vec![crate::dev::DevLocation::Wsl {
                distro: "Test".into(),
            }]
        }
    }

    #[tokio::test]
    async fn service_scans_roots_imports_projects_and_detects_environment() {
        use crate::dev::{DevLocation, DevScanRootDraft};
        use crate::dev_scan::DevImportSelection;
        use crate::events::EventHub;
        use crate::test_support::Directory;
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;

        let dir = Directory::new();
        let downloads = dir.0.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let projects_dir = dir.0.join("projects");
        let alpha = projects_dir.join("alpha");
        std::fs::create_dir_all(alpha.join("node_modules").join("dep")).unwrap();
        std::fs::write(
            alpha.join("package.json"),
            r#"{"name":"alpha-web","scripts":{"dev":"vite","build":"vite build"}}"#,
        )
        .unwrap();
        std::fs::write(alpha.join("package-lock.json"), "{}\n").unwrap();
        std::fs::write(alpha.join(".nvmrc"), "20.11.0\n").unwrap();
        std::fs::write(
            alpha.join("node_modules/dep/package.json"),
            r#"{"name":"ignored-dep","scripts":{"dev":"x"}}"#,
        )
        .unwrap();
        let beta = projects_dir.join("team").join("beta");
        std::fs::create_dir_all(&beta).unwrap();
        std::fs::write(
            beta.join("package.json"),
            r#"{"name":"beta-api","scripts":{"start":"node server.js"}}"#,
        )
        .unwrap();
        std::fs::write(beta.join("pnpm-lock.yaml"), "lockfileVersion: 9\n").unwrap();

        let paths = crate::paths::Paths::custom(dir.0.clone(), dir.0.clone(), downloads);
        let mut state = AppState::create(paths, EventHub::new()).unwrap();
        Arc::get_mut(&mut state)
            .expect("测试状态应唯一")
            .dev_scan_backend = Arc::new(LocalTestScanBackend);

        let root = create_dev_scan_root(
            &state,
            DevScanRootDraft {
                label: " 测试项目目录 ".into(),
                location: DevLocation::Wsl {
                    distro: "Test".into(),
                },
                path: projects_dir.to_string_lossy().into_owned(),
                max_depth: 3,
                enabled: true,
            },
        )
        .await
        .unwrap();
        assert_eq!(root.label, "测试项目目录");
        let listed = list_dev_scan_roots(&state).await;
        assert_eq!(listed.roots.len(), 1);
        assert!(listed.warning.is_none());

        let batch = scan_dev_roots(&state, None, Arc::new(AtomicBool::new(false)))
            .await
            .unwrap();
        assert!(!batch.cancelled);
        assert_eq!(batch.entries.len(), 2);
        assert!(batch
            .entries
            .iter()
            .any(|entry| entry.project.name == "alpha-web"));
        assert!(batch
            .entries
            .iter()
            .any(|entry| entry.project.name == "beta-api"));
        assert_eq!(batch.roots.len(), 1);
        assert_eq!(batch.roots[0].projects, 2);
        assert!(batch.roots[0].error.is_none());
        assert_eq!(batch.reused_candidates, 0);

        let preview = preview_dev_scan_import(&state, &batch.entries)
            .await
            .unwrap();
        assert_eq!(preview.new_count, 2);
        assert_eq!(preview.existing_count, 0);
        assert!(preview.items.iter().all(|item| item.selected_by_default));
        let selections: Vec<DevImportSelection> = preview
            .items
            .iter()
            .filter(|item| item.selected_by_default)
            .map(|item| DevImportSelection {
                key: item.entry.key.clone(),
                name: None,
                default_task_key: item.entry.project.default_task_key.clone().unwrap(),
                overwrite_existing: false,
                expected_existing_id: None,
            })
            .collect();
        let report = import_dev_scan_projects(&state, selections).await.unwrap();
        assert_eq!(report.imported.len(), 2);
        let projects = list_dev_projects(&state).await.unwrap().projects;
        assert_eq!(projects.len(), 2);
        let alpha_project = projects
            .iter()
            .find(|project| project.name == "alpha-web")
            .unwrap();
        assert_eq!(alpha_project.tasks.len(), 2);
        let default_task = alpha_project.default_task().unwrap();
        assert_eq!(default_task.name, "dev");
        assert_eq!(default_task.target.program(), "npm");
        assert_eq!(default_task.target.args(), ["run", "dev"]);
        assert_eq!(
            default_task.target.working_dir(),
            alpha.to_string_lossy().replace('\\', "/")
        );

        let preview_after = preview_dev_scan_import(&state, &batch.entries)
            .await
            .unwrap();
        assert_eq!(preview_after.existing_count, 2);
        assert_eq!(preview_after.new_count, 0);
        assert!(preview_after
            .items
            .iter()
            .all(|item| !item.selected_by_default));

        let batch_again = scan_dev_roots(&state, None, Arc::new(AtomicBool::new(false)))
            .await
            .unwrap();
        assert_eq!(batch_again.entries.len(), 2);
        assert!(batch_again.reused_candidates >= 2);

        let cancelled = scan_dev_roots(
            &state,
            Some(vec![root.id.clone()]),
            Arc::new(AtomicBool::new(true)),
        )
        .await
        .unwrap();
        assert!(cancelled.cancelled);
        assert!(cancelled.entries.is_empty());
        assert!(cancelled.roots.is_empty());

        let environments = detect_dev_environments(&state).await;
        assert_eq!(environments.len(), 1);
        assert_eq!(
            environments[0].location,
            DevLocation::Wsl {
                distro: "Test".into()
            }
        );
        let environment = environments[0].report.as_ref().unwrap();
        assert_eq!(environment.label, "WSL · Test");
        assert_eq!(environment.node.default_version.as_deref(), Some("22.0.0"));
        assert_eq!(environment.tools[0].version.as_deref(), Some("v22.0.0"));

        let updated = update_dev_scan_root(
            &state,
            root.id.clone(),
            DevScanRootDraft {
                label: "改名目录".into(),
                location: DevLocation::Wsl {
                    distro: "Test".into(),
                },
                path: projects_dir.to_string_lossy().into_owned(),
                max_depth: 2,
                enabled: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(updated.max_depth, 2);
        assert!(!updated.enabled);
        let toggled = set_dev_scan_root_enabled(&state, root.id.clone(), true)
            .await
            .unwrap();
        assert!(toggled.enabled);
        delete_dev_scan_root(&state, root.id.clone()).await.unwrap();
        let listed = list_dev_scan_roots(&state).await;
        assert!(listed.roots.is_empty());
        assert!(
            scan_dev_roots(&state, None, Arc::new(AtomicBool::new(false)))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn service_checks_nginx_config_and_requires_confirmed_unchanged_reload() {
        use crate::dev::{DevContainerDraft, DevNginxSiteDraft, DockerHost, NginxMode};
        use crate::dev_docker::DockerRuntime;
        use crate::events::EventHub;
        use crate::test_support::Directory;
        use std::sync::atomic::Ordering;
        use std::sync::Arc;

        const CONFIG: &str = r#"# configuration file /etc/nginx/nginx.conf:
http {
  server {
    listen 80;
    server_name shop.localhost;
    root /usr/share/nginx/html;
    location /api/ { proxy_pass http://api:3000; }
  }
}
"#;
        const CONFIG_CHANGED: &str = r#"# configuration file /etc/nginx/nginx.conf:
http {
  server {
    listen 80;
    server_name shop.localhost;
    root /usr/share/nginx/html;
    location /api/ { proxy_pass http://api:3001; }
  }
}
"#;
        let dir = Directory::new();
        let downloads = dir.0.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let paths = crate::paths::Paths::custom(dir.0.clone(), dir.0.clone(), downloads);
        let mut state = AppState::create(paths, EventHub::new()).unwrap();
        let backend = Arc::new(StubDockerBackend::new());
        Arc::get_mut(&mut state).expect("测试状态应唯一").dev_docker =
            DockerRuntime::with_backend(backend.clone(), Arc::new(StubHttp));
        *backend.nginx_config.lock().unwrap() = CONFIG.to_string();

        let binding = create_dev_container(
            &state,
            DevContainerDraft {
                name: "共享 Nginx".into(),
                host: DockerHost::Windows,
                container_id: "web".into(),
                container_name: "web".into(),
                ..DevContainerDraft::default()
            },
        )
        .await
        .unwrap();
        let mut site_draft = DevNginxSiteDraft::default();
        site_draft.name = "商城前台".into();
        site_draft.mode = NginxMode::SharedContainer;
        site_draft.container_binding_id = binding.id.clone();
        site_draft.site_url = "http://shop.localhost:8080/".into();
        let _site = create_dev_nginx_site(&state, site_draft).await.unwrap();
        let started = start_dev_container(&state, binding.id.clone())
            .await
            .unwrap();
        assert!(started.running);

        let result = test_dev_nginx_container(&state, binding.id.clone())
            .await
            .unwrap();
        assert_eq!(result.binding_id, binding.id);
        assert!(result.token.len() >= 16);
        assert_eq!(result.report.servers.len(), 1);
        assert_eq!(
            result.report.servers[0].server_names,
            vec!["shop.localhost"]
        );
        assert_eq!(
            result.report.servers[0].proxy_passes,
            vec!["http://api:3000"]
        );
        assert_eq!(result.affected_sites.len(), 1);
        assert_eq!(result.affected_sites[0].site_name, "商城前台");
        assert!(result.test_output.contains("test is successful"));
        assert_eq!(backend.nginx_reload_calls.load(Ordering::Acquire), 0);

        // Reload requires explicit confirmation and the exact tested token.
        let error =
            reload_dev_nginx_container(&state, binding.id.clone(), result.token.clone(), false)
                .await
                .unwrap_err();
        assert!(error.contains("确认"));
        let error =
            reload_dev_nginx_container(&state, binding.id.clone(), "wrong-token".into(), true)
                .await
                .unwrap_err();
        assert!(error.contains("失效") || error.contains("重新检查"));
        assert_eq!(backend.nginx_reload_calls.load(Ordering::Acquire), 0);

        // A config change after testing invalidates the pending confirmation.
        *backend.nginx_config.lock().unwrap() = CONFIG_CHANGED.to_string();
        let error =
            reload_dev_nginx_container(&state, binding.id.clone(), result.token.clone(), true)
                .await
                .unwrap_err();
        assert!(error.contains("发生变化"));
        assert_eq!(backend.nginx_reload_calls.load(Ordering::Acquire), 0);

        // Retest changed configuration, then reload with confirmation succeeds once.
        let fresh = test_dev_nginx_container(&state, binding.id.clone())
            .await
            .unwrap();
        assert_ne!(fresh.token, result.token);
        assert_eq!(
            fresh.report.servers[0].proxy_passes,
            vec!["http://api:3001"]
        );
        let reloaded =
            reload_dev_nginx_container(&state, binding.id.clone(), fresh.token.clone(), true)
                .await
                .unwrap();
        assert_eq!(reloaded.binding_name, "共享 Nginx");
        assert!(reloaded.reload_output.contains("signal process started"));
        assert_eq!(reloaded.affected_sites.len(), 1);
        assert_eq!(backend.nginx_reload_calls.load(Ordering::Acquire), 1);
        // A consumed confirmation cannot be replayed.
        let error = reload_dev_nginx_container(&state, binding.id.clone(), fresh.token, true)
            .await
            .unwrap_err();
        assert!(error.contains("重新检查"));
        assert_eq!(backend.nginx_reload_calls.load(Ordering::Acquire), 1);

        // Failed nginx -t aborts before storing a pending reload token.
        backend.nginx_test_fail.store(true, Ordering::Release);
        let error = test_dev_nginx_container(&state, binding.id.clone())
            .await
            .unwrap_err();
        assert!(error.contains("test failed"));
        assert_eq!(backend.nginx_reload_calls.load(Ordering::Acquire), 1);
    }

    #[derive(Default)]
    struct WorkspaceProcState {
        running: std::collections::HashSet<String>,
        stopped: std::collections::HashSet<String>,
        start_counts: std::collections::HashMap<String, usize>,
        fail_starts_remaining: std::collections::HashMap<String, usize>,
        exit_codes: std::collections::HashMap<String, i32>,
        stop_order: Vec<String>,
    }

    struct WorkspaceProcShared {
        state: std::sync::Mutex<WorkspaceProcState>,
        condvar: std::sync::Condvar,
    }

    impl WorkspaceProcShared {
        fn new() -> Self {
            Self {
                state: std::sync::Mutex::new(WorkspaceProcState::default()),
                condvar: std::sync::Condvar::new(),
            }
        }
    }

    struct WorkspaceFakeControl {
        key: String,
        persistent: bool,
        shared: std::sync::Arc<WorkspaceProcShared>,
    }

    impl WorkspaceFakeControl {
        fn finish(&self) {
            let mut state = self.shared.state.lock().unwrap();
            if state.stopped.insert(self.key.clone()) && self.persistent {
                state.running.remove(&self.key);
                state.stop_order.push(self.key.clone());
            }
            self.shared.condvar.notify_all();
        }
    }

    impl crate::dev_runtime::ProcessControl for WorkspaceFakeControl {
        fn request_stop(&self) -> Result<bool, String> {
            self.finish();
            Ok(true)
        }

        fn terminate(&self) -> Result<(), String> {
            self.finish();
            Ok(())
        }
    }

    struct WorkspaceFakeWait {
        key: String,
        persistent: bool,
        shared: std::sync::Arc<WorkspaceProcShared>,
    }

    impl crate::dev_runtime::ProcessWait for WorkspaceFakeWait {
        fn wait(self: Box<Self>) -> Result<i32, String> {
            if !self.persistent {
                return Ok(self
                    .shared
                    .state
                    .lock()
                    .unwrap()
                    .exit_codes
                    .get(&self.key)
                    .copied()
                    .unwrap_or(0));
            }
            let mut state = self.shared.state.lock().unwrap();
            while !state.stopped.contains(&self.key) {
                state = self.shared.condvar.wait(state).unwrap();
            }
            Ok(0)
        }
    }

    struct WorkspaceFakeBackend {
        shared: std::sync::Arc<WorkspaceProcShared>,
    }

    impl crate::dev_runtime::ProcessBackend for WorkspaceFakeBackend {
        fn spawn(
            &self,
            spec: &crate::dev_runtime::ProcessSpec,
        ) -> Result<crate::dev_runtime::SpawnedProcess, String> {
            let task_id = spec
                .args
                .first()
                .cloned()
                .ok_or_else(|| "missing task id".to_string())?;
            let persistent = spec.args.get(1).map(String::as_str) == Some("p");
            let key = format!("{}::{}", spec.program, task_id);
            let mut state = self.shared.state.lock().unwrap();
            if let Some(remaining) = state.fail_starts_remaining.get_mut(&key) {
                if *remaining > 0 {
                    *remaining -= 1;
                    return Err("模拟启动失败".into());
                }
            }
            state.stopped.remove(&key);
            let count = state.start_counts.entry(key.clone()).or_insert(0);
            *count += 1;
            let start_number = *count;
            if persistent {
                state.running.insert(key.clone());
            }
            drop(state);
            Ok(crate::dev_runtime::SpawnedProcess {
                pid: 5000 + start_number as u32,
                stdout: None,
                stderr: None,
                control: std::sync::Arc::new(WorkspaceFakeControl {
                    key: key.clone(),
                    persistent,
                    shared: self.shared.clone(),
                }),
                wait: Box::new(WorkspaceFakeWait {
                    key,
                    persistent,
                    shared: self.shared.clone(),
                }),
            })
        }
    }

    struct WorkspaceFakePreparer;

    impl crate::dev_runtime::LaunchPreparer for WorkspaceFakePreparer {
        fn prepare(
            &self,
            project: &crate::dev::DevProject,
            task: &crate::dev::DevTask,
        ) -> Result<crate::dev_tools::PreparedLaunch, String> {
            Ok(crate::dev_tools::PreparedLaunch {
                kind: crate::dev_tools::PreparedLaunchKind::Windows(
                    crate::dev_runtime::ProcessSpec {
                        program: project.id.clone(),
                        args: vec![
                            task.id.clone(),
                            if task.persistent { "p" } else { "o" }.into(),
                        ],
                        working_dir: "/tmp".into(),
                        shell: crate::dev::WindowsShell::Direct,
                        path_prepend: Vec::new(),
                    },
                ),
                summary: "工作空间测试预检".into(),
            })
        }
    }

    struct EmptyPortBackend;

    impl crate::dev_ports::DevPortBackend for EmptyPortBackend {
        fn list_locations(&self) -> Vec<crate::dev::DevLocation> {
            vec![crate::dev::DevLocation::Windows]
        }

        fn host_ports(
            &self,
            _location: &crate::dev::DevLocation,
        ) -> Result<Vec<crate::dev_ports::HostPortEntry>, String> {
            Ok(Vec::new())
        }
    }

    async fn workspace_test_state() -> (
        std::sync::Arc<AppState>,
        std::sync::Arc<WorkspaceProcShared>,
        crate::test_support::Directory,
    ) {
        use crate::dev_docker::DockerRuntime;
        use crate::dev_runtime::DevRuntime;
        use crate::events::EventHub;
        use crate::test_support::Directory;
        use std::sync::Arc;

        let dir = Directory::new();
        let downloads = dir.0.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let paths = crate::paths::Paths::custom(dir.0.clone(), dir.0.clone(), downloads);
        let events = EventHub::new();
        let shared = Arc::new(WorkspaceProcShared::new());
        let runtime = DevRuntime::with_preparer(
            events.clone(),
            Arc::new(WorkspaceFakeBackend {
                shared: shared.clone(),
            }),
            Arc::new(WorkspaceFakePreparer),
        );
        let mut state = AppState::create(paths, events).unwrap();
        {
            let inner = Arc::get_mut(&mut state).expect("测试状态应唯一");
            inner.dev_runtime = runtime;
            inner.dev_port_backend = Arc::new(EmptyPortBackend);
            inner.dev_docker =
                DockerRuntime::with_backend(Arc::new(StubDockerBackend::new()), Arc::new(StubHttp));
        }
        (state, shared, dir)
    }

    async fn create_workspace_project(
        state: &AppState,
        name: &str,
        tasks: Vec<(&str, &str, bool)>,
    ) -> crate::dev::DevProject {
        let task_models: Vec<crate::dev::DevTask> = tasks
            .iter()
            .map(|(id, task_name, persistent)| crate::dev::DevTask {
                id: (*id).into(),
                name: (*task_name).into(),
                persistent: *persistent,
                target: crate::dev::DevTarget::Windows {
                    working_dir: "D:\\Work\\demo".into(),
                    shell: crate::dev::WindowsShell::Direct,
                    program: "node".into(),
                    args: vec!["server.js".into()],
                },
                node_version: crate::dev::NodeVersionPolicy::Auto,
                package_manager: crate::dev::PackageManagerPolicy::Auto,
            })
            .collect();
        let draft = crate::dev::DevProjectDraft {
            name: name.into(),
            description: String::new(),
            group: String::new(),
            icon: None,
            favorite: false,
            node_version: crate::dev::NodeVersionPolicy::Auto,
            default_task_id: task_models[0].id.clone(),
            tasks: task_models,
        };
        create_dev_project(state, draft).await.unwrap()
    }

    fn workspace_task_form(
        project_id: &str,
        task_id: &str,
        readiness: crate::dev::DevReadiness,
        depends_on: Vec<crate::dev::DevTaskRef>,
        retry_count: u8,
        timeout_ms: u64,
    ) -> crate::dev::DevWorkspaceTask {
        crate::dev::DevWorkspaceTask {
            project_id: project_id.into(),
            task_id: task_id.into(),
            depends_on,
            readiness,
            timeout_ms,
            retry_count,
            retry_interval_ms: 50,
        }
    }

    async fn wait_workspace_run_for_test(
        state: &AppState,
        workspace_id: &str,
        wanted: crate::dev_workspace::WorkspaceRunPhase,
    ) -> crate::dev_workspace::WorkspaceRunState {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            let (active, run) = {
                let manager = state.dev_workspaces.lock().await;
                (
                    manager.is_active(workspace_id),
                    manager.runs.get(workspace_id).cloned(),
                )
            };
            if !active {
                if let Some(run) = run.clone() {
                    if run.phase == wanted {
                        return run;
                    }
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for workspace {workspace_id} phase {wanted:?}; last={run:?}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }

    #[tokio::test]
    async fn workspace_orders_dependencies_retries_failed_branch_and_releases_in_reverse() {
        use crate::dev::{DevLocation, DevReadiness, DevTaskRef, DevWorkspaceDraft};
        use crate::dev_workspace::WorkspaceRunPhase;
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;

        let (state, shared, _dir) = workspace_test_state().await;
        let infra = create_workspace_project(
            &state,
            "基础服务",
            vec![("redis", "Redis", true), ("migrate", "Migrate", false)],
        )
        .await;
        let api_project =
            create_workspace_project(&state, "API", vec![("api", "Go API", true)]).await;
        let web_project =
            create_workspace_project(&state, "Web", vec![("web", "Vite", true)]).await;
        let redis_ref = DevTaskRef {
            project_id: infra.id.clone(),
            task_id: "redis".into(),
        };
        let migrate_ref = DevTaskRef {
            project_id: infra.id.clone(),
            task_id: "migrate".into(),
        };
        let api_ref = DevTaskRef {
            project_id: api_project.id.clone(),
            task_id: "api".into(),
        };
        let web_ref = DevTaskRef {
            project_id: web_project.id.clone(),
            task_id: "web".into(),
        };
        // Pick a free port for API readiness; listener opens only before retry.
        let probe_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let probe_port = probe_listener.local_addr().unwrap().port();
        drop(probe_listener);
        let workspace = create_dev_workspace(
            &state,
            DevWorkspaceDraft {
                name: "商城系统".into(),
                description: "依赖与重试".into(),
                icon: None,
                favorite: false,
                tasks: vec![
                    workspace_task_form(
                        &redis_ref.project_id,
                        &redis_ref.task_id,
                        DevReadiness::Auto,
                        vec![],
                        0,
                        2000,
                    ),
                    workspace_task_form(
                        &migrate_ref.project_id,
                        &migrate_ref.task_id,
                        DevReadiness::OneShotSuccess,
                        vec![redis_ref.clone()],
                        0,
                        2000,
                    ),
                    workspace_task_form(
                        &api_ref.project_id,
                        &api_ref.task_id,
                        DevReadiness::Tcp {
                            host: "127.0.0.1".into(),
                            port: probe_port,
                        },
                        vec![migrate_ref.clone()],
                        0,
                        250,
                    ),
                    workspace_task_form(
                        &web_ref.project_id,
                        &web_ref.task_id,
                        DevReadiness::ProcessAlive,
                        vec![api_ref.clone()],
                        0,
                        2000,
                    ),
                ],
            },
        )
        .await
        .unwrap();
        let preview = preview_dev_workspace_start(&state, &workspace.id)
            .await
            .unwrap();
        assert!(preview.can_start, "{:?}", preview.issues);
        assert_eq!(preview.layers.len(), 4);

        let started = start_dev_workspace(&state, workspace.id.clone())
            .await
            .unwrap();
        assert!(started.can_start);
        let failed =
            wait_workspace_run_for_test(&state, &workspace.id, WorkspaceRunPhase::Failed).await;
        assert!(failed.message.contains("失败 1"));
        assert!(failed.message.contains("跳过 1"));
        let redis_task = failed.task(&redis_ref).unwrap();
        assert_eq!(
            redis_task.phase,
            crate::dev_workspace::WorkspaceTaskPhase::Ready
        );
        assert!(redis_task.owned);
        let migrate_task = failed.task(&migrate_ref).unwrap();
        assert_eq!(
            migrate_task.phase,
            crate::dev_workspace::WorkspaceTaskPhase::Ready
        );
        let api_task = failed.task(&api_ref).unwrap();
        assert_eq!(
            api_task.phase,
            crate::dev_workspace::WorkspaceTaskPhase::Failed
        );
        assert!(!api_task.owned);
        let web_task = failed.task(&web_ref).unwrap();
        assert_eq!(
            web_task.phase,
            crate::dev_workspace::WorkspaceTaskPhase::Skipped
        );
        assert!(web_task.message.contains("依赖任务未就绪"));
        // The API process was started once, exceeded its readiness timeout, and was cleaned up.
        {
            let proc_state = shared.state.lock().unwrap();
            assert_eq!(
                proc_state
                    .start_counts
                    .get(&format!("{}::api", api_project.id)),
                Some(&1)
            );
            assert!(!proc_state
                .running
                .contains(&format!("{}::api", api_project.id)));
            assert!(!proc_state
                .running
                .contains(&format!("{}::web", web_project.id)));
            assert!(proc_state.running.contains(&format!("{}::redis", infra.id)));
        }

        // Open the readiness port and retry only the failed branch.
        let listener = std::net::TcpListener::bind(("127.0.0.1", probe_port)).unwrap();
        retry_dev_workspace(&state, workspace.id.clone())
            .await
            .unwrap();
        let succeeded =
            wait_workspace_run_for_test(&state, &workspace.id, WorkspaceRunPhase::Succeeded).await;
        assert_eq!(
            succeeded.task(&api_ref).unwrap().phase,
            crate::dev_workspace::WorkspaceTaskPhase::Ready
        );
        assert_eq!(
            succeeded.task(&web_ref).unwrap().phase,
            crate::dev_workspace::WorkspaceTaskPhase::Ready
        );
        {
            let proc_state = shared.state.lock().unwrap();
            // Redis and migrate were reused rather than restarted.
            assert_eq!(
                proc_state.start_counts.get(&format!("{}::redis", infra.id)),
                Some(&1)
            );
            assert_eq!(
                proc_state
                    .start_counts
                    .get(&format!("{}::migrate", infra.id)),
                Some(&1)
            );
            // API restarted for retry; web started for the first time.
            assert_eq!(
                proc_state
                    .start_counts
                    .get(&format!("{}::api", api_project.id)),
                Some(&2)
            );
            assert_eq!(
                proc_state
                    .start_counts
                    .get(&format!("{}::web", web_project.id)),
                Some(&1)
            );
        }
        drop(listener);

        // Release in reverse dependency order.
        let released = stop_dev_workspace(&state, workspace.id.clone())
            .await
            .unwrap();
        assert_eq!(released.phase, WorkspaceRunPhase::Released);
        assert!(!state
            .dev_workspaces
            .lock()
            .await
            .workspace_has_leases(&workspace.id));
        let proc_state = shared.state.lock().unwrap();
        let web_stop = proc_state
            .stop_order
            .iter()
            .position(|key| key == &format!("{}::web", web_project.id))
            .unwrap();
        let api_stop = proc_state
            .stop_order
            .iter()
            .rposition(|key| key == &format!("{}::api", api_project.id))
            .unwrap();
        let redis_stop = proc_state
            .stop_order
            .iter()
            .position(|key| key == &format!("{}::redis", infra.id))
            .unwrap();
        assert!(web_stop < api_stop && api_stop < redis_stop);
        assert!(proc_state.running.is_empty());
        let _ = (AtomicBool::new(false), Arc::new(DevLocation::Windows));
    }

    #[tokio::test]
    async fn workspace_shared_task_waits_for_last_lease_and_never_stops_manual_tasks() {
        use crate::dev::{DevReadiness, DevTaskRef, DevWorkspaceDraft};
        use crate::dev_workspace::WorkspaceRunPhase;
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;

        let (state, shared, _dir) = workspace_test_state().await;
        let project = create_workspace_project(&state, "API", vec![("api", "API", true)]).await;
        let task = project.tasks[0].clone();
        let key_ref = DevTaskRef {
            project_id: project.id.clone(),
            task_id: task.id.clone(),
        };
        let make_workspace = |name: &str| DevWorkspaceDraft {
            name: name.into(),
            description: String::new(),
            icon: None,
            favorite: false,
            tasks: vec![workspace_task_form(
                &key_ref.project_id,
                &key_ref.task_id,
                DevReadiness::ProcessAlive,
                vec![],
                0,
                1000,
            )],
        };
        let workspace_a = create_dev_workspace(&state, make_workspace("工作空间 A"))
            .await
            .unwrap();
        let workspace_b = create_dev_workspace(&state, make_workspace("工作空间 B"))
            .await
            .unwrap();

        // Manually started task is reused but never owned/stopped by any workspace.
        state.dev_runtime.start(&project, &task).await.unwrap();
        start_dev_workspace(&state, workspace_a.id.clone())
            .await
            .unwrap();
        let run_a =
            wait_workspace_run_for_test(&state, &workspace_a.id, WorkspaceRunPhase::Succeeded)
                .await;
        let task_a = run_a.task(&key_ref).unwrap();
        assert_eq!(
            task_a.phase,
            crate::dev_workspace::WorkspaceTaskPhase::Reused
        );
        assert!(!task_a.owned);
        stop_dev_workspace(&state, workspace_a.id.clone())
            .await
            .unwrap();
        {
            let proc_state = shared.state.lock().unwrap();
            assert!(proc_state.running.contains(&format!("{}::api", project.id)));
        }
        state.dev_runtime.stop(&project.id, &task.id).await.unwrap();

        // Workspace A starts API; workspace B reuses it as a second lease.
        start_dev_workspace(&state, workspace_a.id.clone())
            .await
            .unwrap();
        let run_a =
            wait_workspace_run_for_test(&state, &workspace_a.id, WorkspaceRunPhase::Succeeded)
                .await;
        assert!(run_a.task(&key_ref).unwrap().owned);
        start_dev_workspace(&state, workspace_b.id.clone())
            .await
            .unwrap();
        let run_b =
            wait_workspace_run_for_test(&state, &workspace_b.id, WorkspaceRunPhase::Succeeded)
                .await;
        let task_b = run_b.task(&key_ref).unwrap();
        assert_eq!(
            task_b.phase,
            crate::dev_workspace::WorkspaceTaskPhase::Reused
        );
        assert!(!task_b.owned);
        assert_eq!(
            shared
                .state
                .lock()
                .unwrap()
                .start_counts
                .get(&format!("{}::api", project.id)),
            Some(&2)
        );

        // Releasing A keeps API running because B still holds a lease.
        stop_dev_workspace(&state, workspace_a.id.clone())
            .await
            .unwrap();
        {
            let proc_state = shared.state.lock().unwrap();
            assert!(proc_state.running.contains(&format!("{}::api", project.id)));
            assert!(state
                .dev_workspaces
                .lock()
                .await
                .leases_for(&key_ref)
                .contains(&workspace_b.id));
        }
        // The workspace config cannot be edited while a run is unreleased.
        assert!(
            update_dev_workspace(&state, workspace_b.id.clone(), make_workspace("B2"))
                .await
                .is_err()
        );

        // Releasing the last lease stops the workspace-owned task.
        let released_b = stop_dev_workspace(&state, workspace_b.id.clone())
            .await
            .unwrap();
        assert_eq!(released_b.phase, WorkspaceRunPhase::Released);
        {
            let proc_state = shared.state.lock().unwrap();
            assert!(!proc_state.running.contains(&format!("{}::api", project.id)));
            assert_eq!(
                proc_state
                    .stop_order
                    .iter()
                    .filter(|key| key.as_str() == format!("{}::api", project.id))
                    .count(),
                2
            );
        }
        assert!(state
            .dev_workspaces
            .lock()
            .await
            .leases_for(&key_ref)
            .is_empty());
        let _ = (AtomicBool::new(false), Arc::new(()));
    }

    #[tokio::test]
    async fn workspace_cancel_stops_waiting_task_and_releases_leases() {
        use crate::dev::{DevReadiness, DevTaskRef, DevWorkspaceDraft};
        use crate::dev_workspace::WorkspaceRunPhase;
        use std::sync::Arc;

        let (state, shared, _dir) = workspace_test_state().await;
        let project = create_workspace_project(&state, "API", vec![("api", "API", true)]).await;
        let key_ref = DevTaskRef {
            project_id: project.id.clone(),
            task_id: "api".into(),
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = listener.local_addr().unwrap().port();
        drop(listener);
        let workspace = create_dev_workspace(
            &state,
            DevWorkspaceDraft {
                name: "取消测试".into(),
                description: String::new(),
                icon: None,
                favorite: false,
                tasks: vec![workspace_task_form(
                    &key_ref.project_id,
                    &key_ref.task_id,
                    DevReadiness::Tcp {
                        host: "127.0.0.1".into(),
                        port: closed_port,
                    },
                    vec![],
                    0,
                    5000,
                )],
            },
        )
        .await
        .unwrap();
        start_dev_workspace(&state, workspace.id.clone())
            .await
            .unwrap();
        // Wait until the task is running/waiting so cancellation has work to stop.
        let wait_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let waiting = {
                let manager = state.dev_workspaces.lock().await;
                manager
                    .runs
                    .get(&workspace.id)
                    .and_then(|run| run.task(&key_ref).map(|task| task.phase))
                    == Some(crate::dev_workspace::WorkspaceTaskPhase::WaitingReady)
            };
            if waiting {
                break;
            }
            assert!(tokio::time::Instant::now() < wait_deadline);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let released = stop_dev_workspace(&state, workspace.id.clone())
            .await
            .unwrap();
        assert_eq!(released.phase, WorkspaceRunPhase::Released);
        let proc_state = shared.state.lock().unwrap();
        assert!(!proc_state.running.contains(&format!("{}::api", project.id)));
        assert!(proc_state
            .stop_order
            .contains(&format!("{}::api", project.id)));
        let _ = Arc::new(());
    }
}
