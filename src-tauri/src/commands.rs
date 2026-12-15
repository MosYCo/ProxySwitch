use crate::configuration::{self, Change};
use crate::events;
use crate::health::HealthChecker;
use crate::model::*;
use crate::{validation, AppState};
use std::collections::HashMap;
use tauri::{Emitter, State};

pub(crate) fn notify_config_changed(state: &AppState) {
    state.app_handle.emit(events::CONFIG_CHANGED, ()).ok();
    let checker = state.health_checker.clone();
    tauri::async_runtime::spawn(async move {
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

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, String> {
    let store = state.store.read().await;
    let mut projects: Vec<_> = store.get_config().projects.values().cloned().collect();
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(projects)
}
#[tauri::command]
pub async fn get_project(state: State<'_, AppState>, name: String) -> Result<Project, String> {
    state
        .store
        .read()
        .await
        .get_project(&name)
        .cloned()
        .ok_or_else(|| format!("项目「{}」不存在", name))
}
#[tauri::command]
pub fn preview_route(project: Project, path: String) -> Result<RoutePreview, String> {
    let path = path.trim();
    if !path.starts_with('/') || path.contains([' ', '?', '#']) {
        return Err("请求路径须以 / 开头，且不能包含空格、查询参数或片段".into());
    }
    crate::caddy::generator::preview_project_route(&project, path)
        .ok_or_else(|| "项目尚未选择有效环境".into())
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    project: Project,
    external_write_token: Option<String>,
) -> Result<Project, String> {
    let name = project.name.clone();
    let config = commit(&state, Change::CreateProject(project), external_write_token).await?;
    state
        .logger
        .info("system", &format!("项目已创建: {}", name));
    Ok(config.projects[&name].clone())
}
#[tauri::command]
pub async fn update_project(
    state: State<'_, AppState>,
    name: String,
    project: Project,
    external_write_token: Option<String>,
) -> Result<Project, String> {
    let config = commit(
        &state,
        Change::UpdateProject(name.clone(), project),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("项目已更新: {}", name));
    Ok(config.projects[&name].clone())
}
#[tauri::command]
pub async fn delete_project(
    state: State<'_, AppState>,
    name: String,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        &state,
        Change::DeleteProject(name.clone()),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("项目已删除: {}", name));
    Ok(())
}

#[tauri::command]
pub async fn set_project_enabled(
    state: State<'_, AppState>,
    name: String,
    enabled: bool,
    external_write_token: Option<String>,
) -> Result<ProjectActivation, String> {
    let (config, applied) = commit_apply(
        &state,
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
    notify_config_changed(&state);
    Ok(ProjectActivation {
        project: config.projects[&name].clone(),
        applied,
    })
}
#[tauri::command]
pub async fn list_environments(
    state: State<'_, AppState>,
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
#[tauri::command]
pub async fn get_environment(
    state: State<'_, AppState>,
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
#[tauri::command]
pub async fn create_environment(
    state: State<'_, AppState>,
    project: String,
    name: String,
    env: Environment,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        &state,
        Change::CreateEnvironment(project.clone(), name.clone(), env),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("环境已添加: {}/{}", project, name));
    Ok(())
}
#[tauri::command]
pub async fn update_environment(
    state: State<'_, AppState>,
    project: String,
    name: String,
    env: Environment,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        &state,
        Change::UpdateEnvironment(project.clone(), name.clone(), env),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("环境已更新: {}/{}", project, name));
    Ok(())
}
#[tauri::command]
pub async fn delete_environment(
    state: State<'_, AppState>,
    project: String,
    name: String,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit(
        &state,
        Change::DeleteEnvironment(project.clone(), name.clone()),
        external_write_token,
    )
    .await?;
    state
        .logger
        .info("system", &format!("环境已删除: {}/{}", project, name));
    Ok(())
}
#[tauri::command]
pub async fn switch_environment(
    state: State<'_, AppState>,
    project: String,
    environment: String,
    confirmed_protected_addr: Option<String>,
    external_write_token: Option<String>,
) -> Result<SwitchOutcome, String> {
    perform_switch(
        &state,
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
    state
        .app_handle
        .emit(
            events::ENVIRONMENT_SWITCHED,
            serde_json::json!({
                "project": project,
                "environment": environment,
                "from": from,
                "applied": applied
            }),
        )
        .ok();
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
        state
            .app_handle
            .emit(events::SWITCH_HISTORY_CHANGED, ())
            .ok();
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

#[tauri::command]
pub async fn list_switch_history(
    state: State<'_, AppState>,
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
#[tauri::command]
pub async fn restart_proxy(
    state: State<'_, AppState>,
    external_write_token: Option<String>,
) -> Result<(), String> {
    commit_apply(&state, configuration::Change::Reload, external_write_token)
        .await
        .map_err(|message| {
            state
                .logger
                .error("proxy", &format!("重载代理配置失败: {}", message));
            format!("重载代理配置失败: {}", message)
        })?;
    state.logger.info("proxy", "代理配置已重载");
    state.app_handle.emit(events::PROXY_RESTARTED, ()).ok();
    Ok(())
}
#[tauri::command]
pub async fn resolve_external_write(
    state: State<'_, AppState>,
    token: String,
    confirmed: bool,
) -> Result<(), String> {
    configuration::resolve(&state, token, confirmed)
        .await
        .map_err(|error| format!("{:#}", error))
}
#[tauri::command]
pub async fn get_proxy_status(state: State<'_, AppState>) -> Result<Vec<ProxyStatus>, String> {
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
#[tauri::command]
pub async fn get_health_status(
    state: State<'_, AppState>,
) -> Result<HashMap<String, HashMap<String, HealthStatus>>, String> {
    Ok(state.health_checker.read().await.get_status().clone())
}
#[tauri::command]
pub async fn force_health_check(state: State<'_, AppState>) -> Result<(), String> {
    HealthChecker::force_check_shared(
        state.health_checker.clone(),
        &state.store,
        &state.logger,
        &state.app_handle,
    )
    .await;
    Ok(())
}
#[tauri::command]
pub async fn get_logs(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<LogEntry>, String> {
    Ok(state
        .logger
        .get_recent(limit.unwrap_or_else(|| state.logger.capacity())))
}
#[tauri::command]
pub async fn get_logs_page(
    state: State<'_, AppState>,
    after_id: Option<u64>,
    limit: Option<usize>,
) -> Result<LogPage, String> {
    Ok(state.logger.page(after_id.unwrap_or(0), limit))
}
#[tauri::command]
pub async fn get_logs_by_level(
    state: State<'_, AppState>,
    level: String,
) -> Result<Vec<LogEntry>, String> {
    Ok(state.logger.get_by_level(&level))
}
#[tauri::command]
pub async fn get_logs_by_category(
    state: State<'_, AppState>,
    category: String,
) -> Result<Vec<LogEntry>, String> {
    Ok(state.logger.get_by_category(&category))
}
#[tauri::command]
pub async fn clear_logs(
    state: State<'_, AppState>,
    source: Option<LogSource>,
) -> Result<LogClearResult, String> {
    let result = state.logger.clear(source);
    state.app_handle.emit(events::LOGS_CLEARED, &result).ok();
    Ok(result)
}
#[tauri::command]
pub async fn get_caddy_status(state: State<'_, AppState>) -> Result<CaddyStatus, String> {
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
#[tauri::command]
pub async fn get_caddy_settings(state: State<'_, AppState>) -> Result<CaddySettings, String> {
    let admin = state.store.read().await.get_config().caddy_admin.clone();
    Ok(CaddySettings {
        admin,
        applied: state.caddy_client.health_check().await.is_ok(),
    })
}
#[tauri::command]
pub async fn update_caddy_settings(
    state: State<'_, AppState>,
    admin: String,
    external_write_token: Option<String>,
) -> Result<CaddySettings, String> {
    let admin = normalize_caddy_admin_listen(&admin)?;
    let (_, applied) = configuration::submit_with_token(
        &state,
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
    state.app_handle.emit(events::CADDY_STATUS_CHANGED, ()).ok();
    Ok(())
}
#[tauri::command]
pub async fn start_caddy(state: State<'_, AppState>) -> Result<(), String> {
    start_managed_caddy(&state).await.map_err(|message| {
        state
            .logger
            .error("system", &format!("启动 Caddy 失败: {}", message));
        message
    })
}
#[tauri::command]
pub async fn stop_caddy(state: State<'_, AppState>) -> Result<(), String> {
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
    state.app_handle.emit(events::CADDY_STATUS_CHANGED, ()).ok();
    Ok(())
}
#[tauri::command]
pub async fn restart_caddy(state: State<'_, AppState>) -> Result<(), String> {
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
    state.app_handle.emit(events::CADDY_STATUS_CHANGED, ()).ok();
    Ok(())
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
}
