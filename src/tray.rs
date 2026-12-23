use crate::events::AppEvent;
use crate::model::{Config, Project, SwitchRecord};
use crate::service;
use crate::switch_history;
use crate::AppState;
use cpui_desktop::{TrayItem, TrayMenu};
use std::collections::HashSet;

pub const SHOW_ID: &str = "tray_show";
pub const QUIT_ID: &str = "tray_quit";
const STATUS_ID: &str = "tray_status";
const SWITCH_PREFIX: &str = "tray_switch:";
const ROLLBACK_PREFIX: &str = "tray_rollback:";
const OPEN_PREFIX: &str = "tray_open:";
// The tray stays a shortcut, not a second control panel.
const MAX_PROJECTS: usize = 5;
const MAX_ENVIRONMENTS: usize = 6;

#[derive(Clone, Debug)]
pub struct TrayTarget {
    pub project: String,
    pub environment: String,
    pub from: String,
    pub addr: String,
    pub protected: bool,
}

#[derive(Default, Clone)]
pub struct TrayMenuState {
    generation: u64,
    targets: Vec<TrayTarget>,
    rollback: Option<TrayTarget>,
}

impl TrayMenuState {
    fn target(&self, generation: u64, index: usize) -> Option<TrayTarget> {
        if generation != self.generation {
            return None;
        }
        self.targets.get(index).cloned()
    }

    fn rollback(&self, generation: u64) -> Option<TrayTarget> {
        if generation != self.generation {
            return None;
        }
        self.rollback.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineState {
    Running,
    External,
    Stopped,
    Unknown,
}

impl EngineState {
    fn from_status(managed: bool, reachable: bool) -> Self {
        match (managed, reachable) {
            (true, true) => Self::Running,
            (false, true) => Self::External,
            (true, false) => Self::Unknown,
            (false, false) => Self::Stopped,
        }
    }

    // Switching while the managed engine is unreachable would fail after a long
    // admin timeout, and the main window keeps the same rule: start the engine
    // first. An external instance may still switch, but only through the window.
    fn allows_switch(self) -> bool {
        matches!(self, Self::Running | Self::External)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Running => "引擎运行中",
            Self::External => "连接外部 Caddy · 切换需在主窗口确认",
            Self::Stopped => "引擎已停止 · 启动后可切换",
            Self::Unknown => "管理接口不可达 · 状态未确认",
        }
    }
}

/// What a tray menu id stands for.
pub enum TrayAction {
    Show,
    Quit,
    Open,
    Switch(TrayTarget),
    Rollback(TrayTarget),
    None,
}

/// Rebuilds the tray menu from the saved configuration, switch history and
/// current engine state. Publish targets before the menu replaces the old one,
/// so a click always resolves against the state that produced its identifier.
pub async fn build_menu(state: &AppState) -> (TrayMenu, TrayMenuState) {
    let _refresh = state.tray_refresh.lock().await;
    let config = state.store.read().await.get_config().clone();
    let history = state.switch_history.read().await.snapshot();
    let engine = current_engine(state).await;
    let generation = state.tray_menu.lock().unwrap().generation.wrapping_add(1);
    let (plan, next) = plan_menu(&config, &history, engine, generation);
    let menu = menu_from_plan(&plan, generation);
    *state.tray_menu.lock().unwrap() = next.clone();
    (menu, next)
}

pub fn resolve_action(state: &AppState, id: &str) -> TrayAction {
    if id == SHOW_ID {
        return TrayAction::Show;
    }
    if id == QUIT_ID {
        return TrayAction::Quit;
    }
    if id.starts_with(OPEN_PREFIX) {
        return TrayAction::Open;
    }
    let menu = state.tray_menu.lock().unwrap();
    if let Some((generation, index)) = parse_index(id, SWITCH_PREFIX) {
        if let Some(target) = menu.target(generation, index) {
            return TrayAction::Switch(target);
        }
    } else if let Some(generation) = parse_generation(id, ROLLBACK_PREFIX) {
        if let Some(target) = menu.rollback(generation) {
            return TrayAction::Rollback(target);
        }
    }
    TrayAction::None
}

/// Runs a tray switch in the background. Protected targets and external
/// instances always go through the window, where confirmation can show the
/// backend address and external write scope.
pub async fn activate(state: std::sync::Arc<AppState>, target: TrayTarget) {
    let engine = current_engine(&state).await;
    if engine == EngineState::External || target.protected {
        request_confirmation(&state, &target);
        return;
    }
    if engine != EngineState::Running {
        state.events.emit(AppEvent::TraySwitchFailed {
            project: target.project,
            environment: target.environment,
            message: if engine == EngineState::Stopped {
                "引擎已停止，未切换环境".into()
            } else {
                "管理接口不可达，状态未确认，未切换环境".into()
            },
        });
        return;
    }
    match service::perform_switch(&state, &target.project, &target.environment, None, None).await {
        Ok(_) => {}
        // The menu was built for a state that changed before the click was
        // handled; hand the operation to the window instead of guessing.
        Err(message) if message.contains("EXTERNAL_WRITE:") => {
            // A direct tray attempt may have prepared an external write
            // confirmation before noticing the instance changed. Release it
            // so the window starts from a fresh preview instead of being
            // rejected for reusing a pending confirmation.
            cancel_external_write(&state, &message).await;
            request_confirmation(&state, &target);
        }
        Err(message) if message.contains("PROTECTED_SWITCH:") => {
            request_confirmation(&state, &target);
        }
        Err(message) => {
            state
                .logger
                .warn("proxy", &format!("托盘切换失败: {}", message));
            state.events.emit(AppEvent::TraySwitchFailed {
                project: target.project,
                environment: target.environment,
                message,
            });
        }
    }
}

pub async fn current_engine(state: &AppState) -> EngineState {
    let managed = state.caddy_manager.read().await.is_running();
    let reachable = state.caddy_client.health_check().await.is_ok();
    EngineState::from_status(managed, reachable)
}

fn request_confirmation(state: &AppState, target: &TrayTarget) {
    state.events.emit(AppEvent::TraySwitchRequested {
        project: target.project.clone(),
        environment: target.environment.clone(),
        from: target.from.clone(),
        addr: target.addr.clone(),
        protected: target.protected,
    });
}

fn external_write_token(message: &str) -> Option<String> {
    let marker = "EXTERNAL_WRITE:";
    let json = message.split_once(marker)?.1;
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value.get("token")?.as_str().map(str::to_string)
}

async fn cancel_external_write(state: &AppState, message: &str) {
    let Some(token) = external_write_token(message) else {
        return;
    };
    if let Err(error) = crate::configuration::resolve(state, token, false).await {
        state
            .logger
            .warn("proxy", &format!("取消托盘外部写入确认失败: {:#}", error));
    }
}

struct PlannedEnvironment {
    label: String,
    target_index: usize,
    checked: bool,
    enabled: bool,
}
struct PlannedProject {
    title: String,
    empty_environments: bool,
    environments: Vec<PlannedEnvironment>,
    more_environments: bool,
}
struct MenuPlan {
    status: &'static str,
    rollback_text: String,
    rollback_enabled: bool,
    empty_projects: bool,
    projects: Vec<PlannedProject>,
    more_projects: bool,
}

fn menu_from_plan(plan: &MenuPlan, generation: u64) -> TrayMenu {
    let mut menu = TrayMenu::new()
        .item(TrayItem::new(SHOW_ID, "显示主窗口"))
        .item(TrayItem::new(STATUS_ID, plan.status).disabled(true))
        .separator()
        .item(
            TrayItem::new(
                format!("{ROLLBACK_PREFIX}{generation}"),
                &plan.rollback_text,
            )
            .disabled(!plan.rollback_enabled),
        )
        .separator();
    if plan.empty_projects {
        menu = menu.item(TrayItem::new("tray_empty", "尚未添加项目").disabled(true));
    }
    for (project_index, project) in plan.projects.iter().enumerate() {
        let mut submenu = TrayMenu::new();
        if project.empty_environments {
            submenu = submenu.item(
                TrayItem::new(format!("tray_empty_env:{project_index}"), "尚未添加环境")
                    .disabled(true),
            );
        }
        for environment in &project.environments {
            submenu = submenu.item(
                TrayItem::new(
                    format!("{SWITCH_PREFIX}{generation}:{}", environment.target_index),
                    &environment.label,
                )
                .checked(environment.checked)
                .disabled(!environment.enabled),
            );
        }
        if project.more_environments {
            submenu = submenu.item(TrayItem::new(
                format!("{OPEN_PREFIX}{generation}:{project_index}"),
                "更多环境，请在主窗口选择…",
            ));
        }
        menu = menu.submenu(&project.title, submenu);
    }
    if plan.more_projects {
        menu = menu.item(TrayItem::new(
            format!("{OPEN_PREFIX}{generation}:more"),
            "更多项目，请在主窗口选择…",
        ));
    }
    menu.separator().item(TrayItem::new(QUIT_ID, "退出"))
}

// Pure menu data. Menu creation stays separate so the plan can be tested on
// every platform without requiring a desktop session.
fn plan_menu(
    config: &Config,
    history: &[SwitchRecord],
    engine: EngineState,
    generation: u64,
) -> (MenuPlan, TrayMenuState) {
    let mut next = TrayMenuState {
        generation,
        ..TrayMenuState::default()
    };

    // One global rollback for the most recent switch that is still reversible.
    let rollback = switch_history::global_previous(history, config).and_then(|record| {
        let project = config.projects.get(&record.project)?;
        let environment = project.environments.get(&record.from)?;
        Some(TrayTarget {
            project: project.name.clone(),
            environment: record.from.clone(),
            from: project.current.clone(),
            addr: environment.addr.clone(),
            protected: environment.protected,
        })
    });
    let rollback_text = match &rollback {
        Some(target) => format!("切回上一环境：{} / {}", target.project, target.environment),
        None => "没有可回退的上一环境".to_string(),
    };
    let rollback_enabled = rollback.is_some() && engine.allows_switch();
    next.rollback = rollback;

    let (project_names, projects_truncated) = project_names(config, history);
    let mut projects = Vec::new();
    for name in &project_names {
        let Some(project) = config.projects.get(name) else {
            continue;
        };
        let (environment_names, environments_truncated) = environment_names(project);
        let mut environments = Vec::new();
        for environment_name in &environment_names {
            let Some(environment) = project.environments.get(environment_name) else {
                continue;
            };
            let is_current = project.current == *environment_name;
            let mut label = environment_name.clone();
            if environment.protected {
                label = format!("{} · 受保护", label);
            }
            let target_index = next.targets.len();
            next.targets.push(TrayTarget {
                project: project.name.clone(),
                environment: environment_name.clone(),
                from: project.current.clone(),
                addr: environment.addr.clone(),
                protected: environment.protected,
            });
            environments.push(PlannedEnvironment {
                label,
                target_index,
                checked: is_current,
                enabled: engine.allows_switch() && !is_current,
            });
        }
        projects.push(PlannedProject {
            title: project_title(project),
            empty_environments: project.environments.is_empty(),
            environments,
            more_environments: environments_truncated,
        });
    }

    (
        MenuPlan {
            status: engine.label(),
            rollback_text,
            rollback_enabled,
            empty_projects: project_names.is_empty(),
            projects,
            more_projects: projects_truncated,
        },
        next,
    )
}

fn project_title(project: &Project) -> String {
    let current = if project.current.is_empty() {
        "未选择环境".to_string()
    } else {
        project.current.clone()
    };
    let disabled = if project.enabled { "" } else { " · 已停用" };
    format!("{} · {}{}", project.name, current, disabled)
}

// Pinned projects lead, then recently switched projects, then enabled projects
// by name. The list is capped so the tray never grows into a full project list.
fn project_names(config: &Config, history: &[SwitchRecord]) -> (Vec<String>, bool) {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let push = |name: &str, names: &mut Vec<String>, seen: &mut HashSet<String>| {
        if seen.insert(name.to_string()) {
            names.push(name.to_string());
        }
    };
    let mut pinned: Vec<&Project> = config.projects.values().filter(|p| p.pinned).collect();
    pinned.sort_by(|a, b| a.name.cmp(&b.name));
    for project in pinned {
        push(&project.name, &mut names, &mut seen);
    }
    for record in history {
        if config.projects.contains_key(&record.project) {
            push(&record.project, &mut names, &mut seen);
        }
    }
    let mut remaining: Vec<&Project> = config
        .projects
        .values()
        .filter(|project| project.enabled)
        .collect();
    remaining.sort_by(|a, b| a.name.cmp(&b.name));
    for project in remaining {
        push(&project.name, &mut names, &mut seen);
    }
    if names.is_empty() {
        let mut all: Vec<&Project> = config.projects.values().collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        for project in all {
            push(&project.name, &mut names, &mut seen);
        }
    }
    let truncated = names.len() > MAX_PROJECTS;
    names.truncate(MAX_PROJECTS);
    (names, truncated)
}

fn environment_names(project: &Project) -> (Vec<String>, bool) {
    let mut names: Vec<String> = project.environments.keys().cloned().collect();
    names.sort_by(|a, b| {
        let current_a = *a == project.current;
        let current_b = *b == project.current;
        current_b.cmp(&current_a).then_with(|| a.cmp(b))
    });
    let truncated = names.len() > MAX_ENVIRONMENTS;
    names.truncate(MAX_ENVIRONMENTS);
    (names, truncated)
}

fn parse_index(id: &str, prefix: &str) -> Option<(u64, usize)> {
    let rest = id.strip_prefix(prefix)?;
    let (generation, index) = rest.split_once(':')?;
    Some((generation.parse().ok()?, index.parse().ok()?))
}

fn parse_generation(id: &str, prefix: &str) -> Option<u64> {
    id.strip_prefix(prefix)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caddy::generator::tests::project;
    use crate::model::{Environment, SwitchResult};
    use chrono::Utc;

    fn record(project: &str, from: &str, to: &str) -> SwitchRecord {
        SwitchRecord {
            project: project.into(),
            from: from.into(),
            to: to.into(),
            at: Utc::now(),
            result: SwitchResult::Applied,
        }
    }

    fn environment(address: &str) -> Environment {
        Environment {
            icon: None,
            proxy: Default::default(),
            health: Default::default(),
            addr: address.into(),
            desc: String::new(),
            insecure_skip_verify: false,
            protected: false,
        }
    }

    #[test]
    fn pinned_projects_lead_and_the_menu_stays_short() {
        let mut config = Config::default();
        for name in ["a", "b", "c", "d", "e", "f", "g"] {
            let mut project = project(name, false, "http://127.0.0.1:3000");
            project.pinned = name == "f";
            config.projects.insert(name.into(), project);
        }
        let history = vec![record("e", "dev", "dev"), record("c", "dev", "dev")];
        let (names, truncated) = project_names(&config, &history);
        assert_eq!(names, vec!["f", "e", "c", "a", "b"]);
        assert!(truncated);
        let (single, truncated) = project_names(
            &Config {
                projects: [("only".into(), project("only", false, ""))].into(),
                ..Config::default()
            },
            &[],
        );
        assert_eq!(single, vec!["only"]);
        assert!(!truncated);
    }

    #[test]
    fn disabled_projects_are_only_listed_when_pinned_recent_or_alone() {
        let mut pinned = project("pinned", false, "http://127.0.0.1:3000");
        pinned.pinned = true;
        pinned.enabled = false;
        let mut recent = project("recent", false, "http://127.0.0.1:3000");
        recent.enabled = false;
        let mut idle = project("idle", false, "http://127.0.0.1:3000");
        idle.enabled = false;
        let config = Config {
            projects: [
                ("pinned".into(), pinned),
                ("recent".into(), recent),
                ("idle".into(), idle),
            ]
            .into(),
            ..Config::default()
        };
        let history = vec![record("recent", "dev", "dev")];
        assert_eq!(project_names(&config, &history).0, vec!["pinned", "recent"]);
        let mut only_disabled = project("only", false, "http://127.0.0.1:3000");
        only_disabled.enabled = false;
        let only_disabled = Config {
            projects: [("only".into(), only_disabled)].into(),
            ..Config::default()
        };
        assert_eq!(project_names(&only_disabled, &[]).0, vec!["only"]);
    }

    #[test]
    fn current_environment_is_first_and_environment_list_is_capped() {
        let mut project = project("demo", false, "http://127.0.0.1:3000");
        for name in ["hotfix", "prod", "qa", "stage", "test", "uat"] {
            project
                .environments
                .insert(name.into(), environment("http://x"));
        }
        project.current = "stage".into();
        let (names, truncated) = environment_names(&project);
        assert_eq!(names[0], "stage");
        assert_eq!(names.len(), MAX_ENVIRONMENTS);
        assert!(truncated);
        let mut small = project.clone();
        small
            .environments
            .retain(|name, _| name == "stage" || name == "prod");
        let (names, truncated) = environment_names(&small);
        assert_eq!(names, vec!["stage", "prod"]);
        assert!(!truncated);
    }

    #[test]
    fn tray_menu_builds_targets_rollback_and_status_items() {
        let mut config = Config::default();
        let mut demo = project("demo", false, "http://127.0.0.1:3000");
        demo.environments
            .insert("prod".into(), environment("https://api.example.com"));
        demo.environments.get_mut("prod").unwrap().protected = true;
        config.projects.insert("demo".into(), demo);
        config.projects.insert(
            "other".into(),
            project("other", false, "http://127.0.0.1:3001"),
        );
        let history = vec![record("demo", "prod", "dev")];
        let (plan, state) = plan_menu(&config, &history, EngineState::Running, 3);
        assert_eq!(plan.projects.len(), 2);
        assert_eq!(plan.status, "引擎运行中");
        assert_eq!(plan.rollback_text, "切回上一环境：demo / prod");
        assert!(plan.rollback_enabled);
        // Both environments of demo plus the single environment of other.
        assert_eq!(state.targets.len(), 3);
        assert!(state
            .targets
            .iter()
            .any(|target| target.environment == "prod" && target.protected));
        let rollback = state.rollback.as_ref().expect("rollback target");
        assert_eq!(rollback.project, "demo");
        assert_eq!(rollback.environment, "prod");
        assert!(rollback.protected);
        // Current environments are checked and cannot be clicked again.
        let current = plan.projects[0]
            .environments
            .iter()
            .find(|environment| environment.checked)
            .expect("checked current environment");
        assert!(!current.enabled);
        assert_eq!(state.generation, 3);
    }

    #[test]
    fn tray_cancels_an_external_preview_it_cannot_confirm() {
        let message = format!(
            "需要确认外部写入: EXTERNAL_WRITE:{}",
            serde_json::json!({"token": "pending-token", "operation": "切换环境"})
        );
        assert_eq!(
            external_write_token(&message).as_deref(),
            Some("pending-token")
        );
        assert!(external_write_token("PROTECTED_SWITCH:{}").is_none());
        assert!(external_write_token("EXTERNAL_WRITE:not json").is_none());
    }

    #[test]
    fn stale_menu_ids_never_resolve_against_a_newer_menu() {
        assert_eq!(parse_index("tray_switch:7:2", SWITCH_PREFIX), Some((7, 2)));
        assert_eq!(
            parse_generation("tray_rollback:7", ROLLBACK_PREFIX),
            Some(7)
        );
        assert!(parse_index("tray_switch:7", SWITCH_PREFIX).is_none());
        assert!(parse_generation("tray_rollback:7:1", ROLLBACK_PREFIX).is_none());
        assert!(parse_generation("tray_rollback:x", ROLLBACK_PREFIX).is_none());

        let target = TrayTarget {
            project: "demo".into(),
            environment: "dev".into(),
            from: "prod".into(),
            addr: "http://127.0.0.1:3000".into(),
            protected: false,
        };
        let state = TrayMenuState {
            generation: 7,
            targets: vec![target.clone()],
            rollback: Some(target),
        };
        assert!(state.target(7, 0).is_some());
        assert!(state.target(6, 0).is_none());
        assert!(state.target(7, 1).is_none());
        assert!(state.rollback(7).is_some());
        assert!(state.rollback(6).is_none());
    }

    #[test]
    fn engine_status_distinguishes_stopped_unreachable_and_external() {
        assert_eq!(EngineState::from_status(true, true), EngineState::Running);
        assert_eq!(EngineState::from_status(false, true), EngineState::External);
        assert_eq!(EngineState::from_status(true, false), EngineState::Unknown);
        assert_eq!(EngineState::from_status(false, false), EngineState::Stopped);
        assert!(EngineState::Running.allows_switch());
        assert!(EngineState::External.allows_switch());
        assert!(!EngineState::Stopped.allows_switch());
        assert!(!EngineState::Unknown.allows_switch());
    }
}
