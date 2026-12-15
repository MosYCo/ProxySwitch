use crate::{
    commands,
    configuration::{self, Change},
    model::{AppSettings, Config},
    store::parse_config,
    validation, AppState,
};
use serde::Serialize;
use tauri::{Manager, State};

#[derive(Serialize)]
pub struct SettingsView {
    pub admin: String,
    pub settings: AppSettings,
    pub autostart_supported: bool,
    pub backup_dir: String,
}
#[derive(Serialize)]
pub struct ImportProjectChange {
    pub name: String,
    pub status: String,
    pub added_envs: Vec<String>,
    pub removed_envs: Vec<String>,
    pub changed_envs: Vec<String>,
}
#[derive(Serialize)]
pub struct ImportPreview {
    pub projects: Vec<String>,
    pub replaced: Vec<String>,
    pub changes: Vec<ImportProjectChange>,
    pub removed_if_replace: Vec<String>,
}
#[derive(Serialize)]
pub struct BackupInfo {
    pub id: String,
    pub projects: usize,
}

#[tauri::command]
pub async fn get_app_settings(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let store = state.store.read().await;
    Ok(SettingsView {
        admin: store.get_config().caddy_admin.clone(),
        settings: store.get_config().settings.clone(),
        autostart_supported: cfg!(windows),
        backup_dir: store.backup_dir().display().to_string(),
    })
}

pub(crate) async fn apply(
    state: &AppState,
    change: Change,
    token: Option<String>,
) -> Result<bool, String> {
    // The startup side effect runs inside the serialized, authorized commit;
    // nothing touches the OS before the external target is confirmed.
    let (_, applied) = configuration::submit_with_startup(state, change, token, true)
        .await
        .map_err(|error| format!("{:#}", error))?;
    commands::notify_config_changed(state);
    state.logger.info("system", "设置与配置已保存");
    Ok(applied)
}

#[tauri::command]
pub async fn update_app_settings(
    state: State<'_, AppState>,
    admin: String,
    settings: AppSettings,
    external_write_token: Option<String>,
) -> Result<bool, String> {
    let admin = commands::normalize_caddy_admin_listen(&admin)?;
    apply(
        &state,
        Change::Settings(admin, settings),
        external_write_token,
    )
    .await
}

#[tauri::command]
pub async fn preview_import(
    state: State<'_, AppState>,
    data: String,
) -> Result<ImportPreview, String> {
    let parsed = parse_import(&data)?;
    let store = state.store.read().await;
    let mut projects: Vec<_> = parsed.projects.keys().cloned().collect();
    projects.sort();
    let replaced = projects
        .iter()
        .filter(|name| store.get_project(name).is_some())
        .cloned()
        .collect();
    let (changes, removed_if_replace) = import_changes(store.get_config(), &parsed);
    Ok(ImportPreview {
        projects,
        replaced,
        changes,
        removed_if_replace,
    })
}

// Summarizes what an import would change without touching the store.
fn import_changes(current: &Config, imported: &Config) -> (Vec<ImportProjectChange>, Vec<String>) {
    let mut changes = Vec::new();
    for (name, project) in &imported.projects {
        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut changed = Vec::new();
        match current.projects.get(name) {
            None => {
                added = project.environments.keys().cloned().collect();
                added.sort();
            }
            Some(existing) => {
                for env in project.environments.keys() {
                    if existing.environments.contains_key(env) {
                        if existing.environments[env].addr != project.environments[env].addr {
                            changed.push(env.clone());
                        }
                    } else {
                        added.push(env.clone());
                    }
                }
                for env in existing.environments.keys() {
                    if !project.environments.contains_key(env) {
                        removed.push(env.clone());
                    }
                }
                added.sort();
                removed.sort();
                changed.sort();
            }
        }
        changes.push(ImportProjectChange {
            name: name.clone(),
            status: if current.projects.contains_key(name) {
                "replaced".into()
            } else {
                "new".into()
            },
            added_envs: added,
            removed_envs: removed,
            changed_envs: changed,
        });
    }
    changes.sort_by(|a, b| a.name.cmp(&b.name));
    let mut removed_if_replace: Vec<String> = current
        .projects
        .keys()
        .filter(|name| !imported.projects.contains_key(*name))
        .cloned()
        .collect();
    removed_if_replace.sort();
    (changes, removed_if_replace)
}
fn parse_import(data: &str) -> Result<Config, String> {
    if data.len() > 10 * 1024 * 1024 {
        return Err("配置文件不能超过 10 MB".into());
    }
    let value: serde_json::Value = serde_json::from_str(data).map_err(|e| e.to_string())?;
    if !value.get("projects").is_some_and(|v| v.is_object()) {
        return Err("文件须包含 projects 项目配置".into());
    }
    let config = parse_config(data).map_err(|e| format!("{:#}", e))?;
    validation::validate_config(&config).map_err(|e| format!("{:#}", e))?;
    Ok(config)
}
#[tauri::command]
pub async fn import_projects(
    state: State<'_, AppState>,
    data: String,
    replace_all: bool,
    external_write_token: Option<String>,
) -> Result<(), String> {
    let imported = parse_import(&data)?;
    // Prepare the merge under the same gate used by every configuration edit.
    // apply receives a project-only change, preserving unrelated settings and edits.
    apply(
        &state,
        Change::ImportProjects(imported.projects, replace_all),
        external_write_token,
    )
    .await?;
    Ok(())
}

// Omit assignments, not explicit removals: a missing key inherits the local default.
fn redact_shared_headers(proxy: &mut crate::model::ProxyOptions) {
    for headers in [&mut proxy.request_headers, &mut proxy.response_headers] {
        headers.retain(|name, value| {
            if value.is_none() {
                return true;
            }
            let key = name.to_ascii_lowercase().replace(['-', '_', '.'], "");
            ![
                "authorization",
                "cookie",
                "sessionid",
                "authkey",
                "accesskey",
                "privatekey",
            ]
            .iter()
            .any(|suffix| key.ends_with(suffix))
                && !["apikey", "token", "secret", "password"]
                    .iter()
                    .any(|part| key.contains(part))
        });
    }
}

#[tauri::command]
pub async fn export_projects(
    state: State<'_, AppState>,
    project: Option<String>,
) -> Result<String, String> {
    let mut config = state.store.read().await.get_config().clone();
    if let Some(name) = project {
        if !config.projects.contains_key(&name) {
            return Err("项目不存在".into());
        }
        config.projects.retain(|key, _| key == &name);
    }
    for project in config.projects.values_mut() {
        redact_shared_headers(&mut project.proxy);
        for environment in project.environments.values_mut() {
            redact_shared_headers(&mut environment.proxy);
        }
    }
    let document = serde_json::json!({"version": 1, "projects": config.projects});
    #[cfg(not(test))]
    let dir = state
        .app_handle
        .path()
        .download_dir()
        .map_err(|e| e.to_string())?;
    // A mock app must never write test credentials into the user's Downloads.
    #[cfg(test)]
    let dir = state
        .app_handle
        .state::<std::path::PathBuf>()
        .inner()
        .clone();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!(
        "backswitch-projects-{}-{}.json",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        &uuid::Uuid::new_v4().to_string()[..8]
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    use std::io::Write;
    file.write_all(
        serde_json::to_string_pretty(&document)
            .map_err(|e| e.to_string())?
            .as_bytes(),
    )
    .and_then(|_| file.sync_all())
    .map_err(|e| e.to_string())?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub async fn list_backups(state: State<'_, AppState>) -> Result<Vec<BackupInfo>, String> {
    let store = state.store.read().await;
    Ok(store
        .backup_ids()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|id| BackupInfo {
            projects: store
                .read_backup(&id)
                .map(|c| c.projects.len())
                .unwrap_or(0),
            id,
        })
        .collect())
}
#[tauri::command]
pub async fn create_backup(state: State<'_, AppState>) -> Result<String, String> {
    let _operation = state.config_operation.lock().await;
    let store = state.store.read().await;
    store
        .create_backup(store.get_config().settings.backup.max_backups)
        .map_err(|e| format!("{:#}", e))
}
#[tauri::command]
pub async fn restore_backup(
    state: State<'_, AppState>,
    id: String,
    include_settings: bool,
    external_write_token: Option<String>,
) -> Result<(), String> {
    let config = state
        .store
        .read()
        .await
        .read_backup(&id)
        .map_err(|e| format!("{:#}", e))?;
    apply(
        &state,
        Change::Restore(Box::new(config), include_settings),
        external_write_token,
    )
    .await?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn set_launch_at_login(enabled: bool) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    const KEY: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    let mut command = std::process::Command::new("reg.exe");
    command.creation_flags(0x08000000);
    if enabled {
        let exe = std::env::current_exe()?;
        command.args([
            "add",
            KEY,
            "/v",
            "BackSwitch",
            "/t",
            "REG_SZ",
            "/d",
            &format!("\"{}\"", exe.display()),
            "/f",
        ]);
    } else {
        // Deleting an already absent value is a successful disabled state.
        let present = std::process::Command::new("reg.exe")
            .creation_flags(0x08000000)
            .args(["query", KEY, "/v", "BackSwitch"])
            .output()?;
        if !present.status.success() {
            return Ok(());
        }
        command.args(["delete", KEY, "/v", "BackSwitch", "/f"]);
    }
    let output = command.output()?;
    if !output.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imported_documents_require_projects_and_validate_all_nested_rules() {
        assert!(parse_import("{}").is_err());
        assert!(parse_import(r#"{"projects":[]}"#).is_err());
        assert!(
            parse_import(r#"{"projects":{"x":{"name":"wrong-key","listen":":8080"}}}"#).is_err()
        );
        assert!(parse_import(
            r#"{"projects":{"x":{"name":"x","listen":":8080","proxy":{"connect_timeout_ms":0}}}}"#
        )
        .is_err());
        let parsed = parse_import(
            r#"{"version":1,"projects":{"x":{"name":"x","listen":":8080","enabled":false}}}"#,
        )
        .unwrap();
        assert!(!parsed.projects["x"].enabled);
        assert!(parse_import(&" ".repeat(10 * 1024 * 1024 + 1)).is_err());
    }
    #[test]
    fn import_preview_reports_project_and_environment_changes() {
        let current = parse_import(r#"{"projects":{"shop":{"name":"shop","listen":":8080","environments":{"dev":{"addr":"http://a"},"stage":{"addr":"http://b"}},"current":"dev"},"keep":{"name":"keep","listen":":9090","environments":{},"current":""}}}"#).unwrap();
        let imported = parse_import(r#"{"projects":{"shop":{"name":"shop","listen":":8080","environments":{"dev":{"addr":"http://c"},"prod":{"addr":"http://d"}},"current":"dev"},"new":{"name":"new","listen":":8081","environments":{"local":{"addr":"http://e"}},"current":"local"}}}"#).unwrap();
        let (changes, removed) = import_changes(&current, &imported);
        assert_eq!(removed, vec!["keep"]);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].name, "new");
        assert_eq!(changes[0].status, "new");
        assert_eq!(changes[0].added_envs, vec!["local"]);
        assert!(changes[0].removed_envs.is_empty());
        assert_eq!(changes[1].name, "shop");
        assert_eq!(changes[1].status, "replaced");
        assert_eq!(changes[1].added_envs, vec!["prod"]);
        assert_eq!(changes[1].removed_envs, vec!["stage"]);
        assert_eq!(changes[1].changed_envs, vec!["dev"]);
    }
}
#[cfg(not(windows))]
pub(crate) fn set_launch_at_login(enabled: bool) -> anyhow::Result<()> {
    if enabled {
        anyhow::bail!("此系统暂不支持开机自启");
    }
    Ok(())
}
