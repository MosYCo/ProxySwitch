use crate::dev::{
    DevComposeBinding, DevContainerBinding, DevExecutionPreview, DevNginxSite, DevProject,
    DevScanRoot, DevWorkspace, DockerHost,
};
use crate::dev_docker::{
    ComposeStartOutcome, ComposeStartPlan, DockerDiscovery, DockerRuntimeView, SiteStartOutcome,
};
use crate::dev_nginx::DevNginxTestResult;
use crate::dev_ports::DevPortsView;
use crate::dev_runtime::{DevTaskLogView, DevTaskSnapshot};
use crate::dev_scan::{
    DevEnvironmentView, DevImportItem, DevImportPreview, DevImportSelection, DevImportStatus,
    DevScanBatch,
};
use crate::dev_workspace::{WorkspacePreflight, WorkspaceRunState};
use crate::domain::{
    external_write_preview, project_state, protected_switch_preview, ExternalWritePreview,
    ProjectState, ProtectedSwitchPreview,
};
use crate::events::{AppEvent, EventHub, HealthMap};
use crate::logs::{log_page_needs_reconcile, next_log_watermark, LogState, PAGE_SIZE};
use crate::model::{
    AppSettings, CaddyStatus, Environment, LogEntry, LogSource, Project, ProxyStatus, SwitchRecord,
};
use crate::prefs::UiPrefs;
use crate::ui::forms::{
    DevComposeFormState, DevContainerFormState, DevDockerForm, DevNginxFormState, DevProjectForm,
    DevScanRootFormState, DevWorkspaceFormState, EnvironmentForm, ProjectForm,
};
use crate::ui::logs_view::{LogTab, LogsUiState};
use crate::ui::settings_view::SettingsForm;
use crate::updater::{DownloadProgress, UpdateMetadata, UpdaterStatus};
use crate::AppState;
use chrono::Local;
use cpui::{App, AppControl, Appearance, Waker, Window};
use cpui_desktop::{Tray, TrayEvent};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;

pub type UiCallback = Box<dyn FnOnce(&mut DesktopApp) + Send>;
pub type RetryAction = Box<dyn FnOnce(&mut DesktopApp, Option<String>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Overview,
    DevServices,
    Project,
    Logs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvFilter {
    All,
    Active,
    Unhealthy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaddyAction {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevTaskAction {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevTab {
    Projects,
    Workspaces,
    Scan,
    Docker,
    Ports,
    Environments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevDockerKind {
    Container,
    Compose,
    Site,
}

#[derive(Debug, Clone)]
pub struct DevDockerLogsState {
    pub title: String,
    pub kind: DevDockerKind,
    pub id: String,
    pub text: Option<String>,
    pub error: Option<String>,
    pub loading: bool,
}

#[derive(Debug, Clone)]
pub enum ComposeConfirmTarget {
    Compose(String),
    Site(String),
}

#[derive(Debug, Clone)]
pub struct DevComposeConfirmState {
    pub target: ComposeConfirmTarget,
    pub title: String,
    pub plan: ComposeStartPlan,
}

#[derive(Debug, Clone)]
pub struct DevScanPreviewItemState {
    pub item: DevImportItem,
    pub selected: bool,
    pub name: String,
    pub default_task_key: String,
}

#[derive(Debug, Clone, Default)]
pub struct DevScanPreviewState {
    pub items: Vec<DevScanPreviewItemState>,
    pub notes: Vec<String>,
    pub importing: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DevScanImportConfirm {
    pub selections: Vec<DevImportSelection>,
    pub overwrite_names: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    Latest,
    Available,
    Downloading,
    Downloaded,
    Installing,
    Error,
}

pub struct UpdaterUi {
    pub status: Option<UpdaterStatus>,
    pub phase: UpdatePhase,
    pub release: Option<UpdateMetadata>,
    pub progress: DownloadProgress,
    pub error: Option<String>,
    pub last_checked: Option<String>,
    pub auto_check: bool,
    pub dialog_open: bool,
    pub confirm_install: bool,
}

impl UpdaterUi {
    fn new(auto_check: bool) -> Self {
        Self {
            status: None,
            phase: UpdatePhase::Idle,
            release: None,
            progress: DownloadProgress::default(),
            error: None,
            last_checked: None,
            auto_check,
            dialog_open: false,
            confirm_install: false,
        }
    }
}

pub struct ExternalWriteState {
    pub preview: ExternalWritePreview,
    pub retry: RetryAction,
    pub confirming: bool,
}

#[derive(Debug, Clone)]
pub struct ToastMessage {
    pub title: String,
    pub description: Option<String>,
    pub tone: cpui::Tone,
}

pub struct DesktopApp {
    pub(crate) state: Arc<AppState>,
    pub(crate) runtime: Handle,
    events: EventHub,
    events_rx: Receiver<AppEvent>,
    callbacks_tx: Sender<UiCallback>,
    callbacks_rx: Receiver<UiCallback>,
    waker: Option<Waker>,
    pub(crate) prefs: UiPrefs,
    prefs_path: PathBuf,

    pub(crate) view: View,
    pub(crate) selected_project: Option<String>,
    pub(crate) project_query: String,
    pub(crate) env_query: String,
    pub(crate) env_filter: EnvFilter,

    pub(crate) projects: Vec<Project>,
    pub(crate) loading_projects: bool,
    pub(crate) projects_error: Option<String>,
    projects_request: u64,
    pub(crate) health: HealthMap,
    health_request: u64,
    health_generation: u64,
    pub(crate) settings: AppSettings,
    settings_request: u64,
    pub(crate) caddy_status: Option<CaddyStatus>,
    pub(crate) proxy_statuses: Option<Vec<ProxyStatus>>,
    caddy_request: u64,
    pub(crate) switch_history: Vec<SwitchRecord>,
    history_request: u64,

    pub(crate) logs: LogState,
    pub(crate) logs_ui: LogsUiState,
    pub(crate) logs_loading: bool,
    pub(crate) logs_error: Option<String>,
    pub(crate) logs_clearing: Option<LogSource>,
    log_generation: u64,
    log_request: u64,
    log_refresh_in_flight: bool,
    log_sync_in_flight: bool,
    logs_synced: u64,
    logs_capacity: Option<usize>,

    pub(crate) dev_projects: Vec<DevProject>,
    pub(crate) dev_loading: bool,
    pub(crate) dev_error: Option<String>,
    pub(crate) dev_warning: Option<String>,
    dev_request: u64,
    pub(crate) dev_query: String,
    pub(crate) dev_favorites_only: bool,
    pub(crate) dev_operation: Option<String>,
    pub(crate) dev_form: Option<DevProjectForm>,
    pub(crate) close_dev_dialog: bool,
    pub(crate) dev_delete_confirm: Option<String>,
    pub(crate) dev_preview: Option<DevExecutionPreview>,
    pub(crate) dev_runs: Vec<DevTaskSnapshot>,
    pub(crate) dev_task_operation: Option<(String, String, DevTaskAction)>,
    pub(crate) dev_logs_open: Option<(String, String)>,
    pub(crate) dev_logs_view: Option<DevTaskLogView>,
    pub(crate) dev_logs_error: Option<String>,
    pub(crate) dev_logs_loading: bool,
    pub(crate) dev_logs_follow: bool,
    dev_log_request: u64,
    pub(crate) dev_tab: DevTab,
    pub(crate) dev_docker_containers: Vec<DevContainerBinding>,
    pub(crate) dev_docker_compose: Vec<DevComposeBinding>,
    pub(crate) dev_docker_sites: Vec<DevNginxSite>,
    pub(crate) dev_docker_warning: Option<String>,
    pub(crate) dev_docker_error: Option<String>,
    pub(crate) dev_docker_loading: bool,
    dev_docker_request: u64,
    pub(crate) dev_docker_view: DockerRuntimeView,
    pub(crate) dev_docker_scan_host_wsl: bool,
    pub(crate) dev_docker_scan_distro: String,
    pub(crate) dev_docker_discovery: Option<DockerDiscovery>,
    pub(crate) dev_docker_discovery_loading: bool,
    pub(crate) dev_docker_discovery_error: Option<String>,
    dev_docker_discovery_request: u64,
    pub(crate) dev_docker_operation: Option<String>,
    pub(crate) dev_docker_form: Option<DevDockerForm>,
    pub(crate) close_dev_docker_dialog: bool,
    pub(crate) dev_docker_delete_confirm: Option<(DevDockerKind, String, String)>,
    pub(crate) dev_docker_logs: Option<DevDockerLogsState>,
    dev_docker_logs_request: u64,
    pub(crate) dev_docker_compose_confirm: Option<DevComposeConfirmState>,

    pub(crate) dev_scan_roots: Vec<DevScanRoot>,
    pub(crate) dev_scan_warning: Option<String>,
    pub(crate) dev_scan_roots_loading: bool,
    dev_scan_roots_request: u64,
    pub(crate) dev_scan_running: bool,
    pub(crate) dev_scan_cancelling: bool,
    pub(crate) dev_scan_error: Option<String>,
    pub(crate) dev_scan_batch: Option<DevScanBatch>,
    pub(crate) dev_scan_preview: Option<DevScanPreviewState>,
    dev_scan_request: u64,
    dev_scan_cancel: Option<Arc<AtomicBool>>,
    pub(crate) dev_scan_root_form: Option<DevScanRootFormState>,
    pub(crate) close_dev_scan_dialog: bool,
    pub(crate) dev_scan_root_delete_confirm: Option<(String, String)>,
    pub(crate) dev_scan_import_confirm: Option<DevScanImportConfirm>,
    pub(crate) dev_ports_view: Option<DevPortsView>,
    pub(crate) dev_ports_loading: bool,
    pub(crate) dev_ports_error: Option<String>,
    dev_ports_request: u64,
    pub(crate) dev_docker_nginx_result: Option<DevNginxTestResult>,
    pub(crate) dev_docker_nginx_error: Option<String>,
    pub(crate) dev_docker_nginx_reload_confirm: Option<DevNginxTestResult>,
    pub(crate) dev_workspaces: Vec<DevWorkspace>,
    pub(crate) dev_workspaces_warning: Option<String>,
    pub(crate) dev_workspaces_loading: bool,
    dev_workspaces_request: u64,
    pub(crate) dev_workspace_runs: Vec<WorkspaceRunState>,
    pub(crate) dev_workspace_preflight: Option<WorkspacePreflight>,
    pub(crate) dev_workspace_error: Option<String>,
    pub(crate) dev_workspace_operation: Option<String>,
    pub(crate) dev_workspace_form: Option<DevWorkspaceFormState>,
    pub(crate) close_dev_workspace_dialog: bool,
    pub(crate) dev_workspace_delete_confirm: Option<(String, String)>,
    pub(crate) dev_environments: Vec<DevEnvironmentView>,
    pub(crate) dev_environments_loading: bool,
    pub(crate) dev_environments_error: Option<String>,
    dev_environments_request: u64,

    pub(crate) switching_env: Option<(String, String)>,
    pub(crate) caddy_action: Option<CaddyAction>,
    pub(crate) changing_project: Option<String>,
    pub(crate) restarting_proxy: bool,
    pub(crate) refreshing: bool,

    pub(crate) protected_switch: Option<ProtectedSwitchPreview>,
    pub(crate) protected_confirming: bool,
    pub(crate) close_protected_dialog: bool,
    pub(crate) external_write: Option<ExternalWriteState>,

    pub(crate) project_form: Option<ProjectForm>,
    pub(crate) close_project_dialog: bool,
    pub(crate) project_delete_confirming: bool,
    pub(crate) env_form: Option<EnvironmentForm>,
    pub(crate) close_env_dialog: bool,
    pub(crate) env_delete_confirming: bool,
    pub(crate) pending_env_delete: Option<(String, String)>,
    pub(crate) pending_env_delete_busy: bool,

    pub(crate) settings_form: Option<SettingsForm>,
    pub(crate) settings_loading: bool,
    pub(crate) settings_error: Option<String>,
    pub(crate) close_settings_dialog: bool,

    pub(crate) update: UpdaterUi,
    auto_update_timer_started: bool,

    pub(crate) pending_toasts: Vec<ToastMessage>,
    tray: Option<Tray>,
    tray_failed: bool,
    tray_refresh_pending: bool,
    tray_refresh_running: bool,
    quit_in_progress: bool,
    quit_now: bool,
    hide_on_close_requested: bool,
    show_window_requested: bool,
    started: bool,
}

impl DesktopApp {
    pub fn new(
        state: Arc<AppState>,
        runtime: Handle,
        events: EventHub,
        events_rx: Receiver<AppEvent>,
    ) -> Self {
        let prefs_path = state.paths.config_dir.join("ui-state.json");
        let prefs = UiPrefs::load(&prefs_path);
        let auto_check = prefs.update_auto_check;
        let last_project = prefs.last_project.clone();
        let (callbacks_tx, callbacks_rx) = mpsc::channel();
        Self {
            runtime,
            state,
            events,
            events_rx,
            callbacks_tx,
            callbacks_rx,
            waker: None,
            prefs,
            prefs_path,
            view: View::Overview,
            selected_project: last_project,
            project_query: String::new(),
            env_query: String::new(),
            env_filter: EnvFilter::All,
            projects: Vec::new(),
            loading_projects: true,
            projects_error: None,
            projects_request: 0,
            health: HealthMap::new(),
            health_request: 0,
            health_generation: 0,
            settings: AppSettings::default(),
            settings_request: 0,
            caddy_status: None,
            proxy_statuses: None,
            caddy_request: 0,
            switch_history: Vec::new(),
            history_request: 0,
            logs: LogState::default(),
            logs_ui: LogsUiState::default(),
            logs_loading: false,
            logs_error: None,
            logs_clearing: None,
            log_generation: 0,
            log_request: 0,
            log_refresh_in_flight: false,
            log_sync_in_flight: false,
            logs_synced: 0,
            logs_capacity: None,
            dev_projects: Vec::new(),
            dev_loading: true,
            dev_error: None,
            dev_warning: None,
            dev_request: 0,
            dev_query: String::new(),
            dev_favorites_only: false,
            dev_operation: None,
            dev_form: None,
            close_dev_dialog: false,
            dev_delete_confirm: None,
            dev_preview: None,
            dev_runs: Vec::new(),
            dev_task_operation: None,
            dev_logs_open: None,
            dev_logs_view: None,
            dev_logs_error: None,
            dev_logs_loading: false,
            dev_logs_follow: true,
            dev_log_request: 0,
            dev_tab: DevTab::Projects,
            dev_docker_containers: Vec::new(),
            dev_docker_compose: Vec::new(),
            dev_docker_sites: Vec::new(),
            dev_docker_warning: None,
            dev_docker_error: None,
            dev_docker_loading: false,
            dev_docker_request: 0,
            dev_docker_view: DockerRuntimeView::default(),
            dev_docker_scan_host_wsl: false,
            dev_docker_scan_distro: String::new(),
            dev_docker_discovery: None,
            dev_docker_discovery_loading: false,
            dev_docker_discovery_error: None,
            dev_docker_discovery_request: 0,
            dev_docker_operation: None,
            dev_docker_form: None,
            close_dev_docker_dialog: false,
            dev_docker_delete_confirm: None,
            dev_docker_logs: None,
            dev_docker_logs_request: 0,
            dev_docker_compose_confirm: None,
            dev_scan_roots: Vec::new(),
            dev_scan_warning: None,
            dev_scan_roots_loading: false,
            dev_scan_roots_request: 0,
            dev_scan_running: false,
            dev_scan_cancelling: false,
            dev_scan_error: None,
            dev_scan_batch: None,
            dev_scan_preview: None,
            dev_scan_request: 0,
            dev_scan_cancel: None,
            dev_scan_root_form: None,
            close_dev_scan_dialog: false,
            dev_scan_root_delete_confirm: None,
            dev_scan_import_confirm: None,
            dev_ports_view: None,
            dev_ports_loading: false,
            dev_ports_error: None,
            dev_ports_request: 0,
            dev_docker_nginx_result: None,
            dev_docker_nginx_error: None,
            dev_docker_nginx_reload_confirm: None,
            dev_workspaces: Vec::new(),
            dev_workspaces_warning: None,
            dev_workspaces_loading: false,
            dev_workspaces_request: 0,
            dev_workspace_runs: Vec::new(),
            dev_workspace_preflight: None,
            dev_workspace_error: None,
            dev_workspace_operation: None,
            dev_workspace_form: None,
            close_dev_workspace_dialog: false,
            dev_workspace_delete_confirm: None,
            dev_environments: Vec::new(),
            dev_environments_loading: false,
            dev_environments_error: None,
            dev_environments_request: 0,
            switching_env: None,
            caddy_action: None,
            changing_project: None,
            restarting_proxy: false,
            refreshing: false,
            protected_switch: None,
            protected_confirming: false,
            close_protected_dialog: false,
            external_write: None,
            project_form: None,
            close_project_dialog: false,
            project_delete_confirming: false,
            env_form: None,
            close_env_dialog: false,
            env_delete_confirming: false,
            pending_env_delete: None,
            pending_env_delete_busy: false,
            settings_form: None,
            settings_loading: false,
            settings_error: None,
            close_settings_dialog: false,
            update: UpdaterUi::new(auto_check),
            auto_update_timer_started: false,
            pending_toasts: Vec::new(),
            tray: None,
            tray_failed: false,
            tray_refresh_pending: false,
            tray_refresh_running: false,
            quit_in_progress: false,
            quit_now: false,
            hide_on_close_requested: false,
            show_window_requested: false,
            started: false,
        }
    }

    pub fn appearance(&self) -> Appearance {
        self.prefs.appearance()
    }

    pub fn ui_style(&self) -> crate::ui::tokens::UiStyleConfig {
        self.prefs.style.normalized()
    }

    pub(crate) fn save_prefs(&self) {
        self.prefs.save(&self.prefs_path);
    }

    pub(crate) fn spawn<F, R, C>(&self, future: F, apply: C)
    where
        F: std::future::Future<Output = R> + Send + 'static,
        R: Send + 'static,
        C: FnOnce(&mut DesktopApp, R) + Send + 'static,
    {
        let tx = self.callbacks_tx.clone();
        let waker = self.waker.clone();
        self.runtime.spawn(async move {
            let result = future.await;
            let _ = tx.send(Box::new(move |app: &mut DesktopApp| apply(app, result)));
            if let Some(waker) = waker {
                waker.wake();
            }
        });
    }

    pub(crate) fn toast(
        &mut self,
        title: impl Into<String>,
        description: Option<String>,
        tone: cpui::Tone,
    ) {
        self.pending_toasts.push(ToastMessage {
            title: title.into(),
            description,
            tone,
        });
    }

    pub(crate) fn toast_success(
        &mut self,
        title: impl Into<String>,
        description: impl Into<String>,
    ) {
        self.toast(title, Some(description.into()), cpui::Tone::Success);
    }

    pub(crate) fn toast_error(&mut self, title: impl Into<String>, description: impl Into<String>) {
        self.toast(title, Some(description.into()), cpui::Tone::Danger);
    }

    pub(crate) fn toast_info(&mut self, title: impl Into<String>, description: impl Into<String>) {
        self.toast(title, Some(description.into()), cpui::Tone::Neutral);
    }

    fn start(&mut self) {
        self.refresh_projects();
        self.refresh_dev_projects();
        self.refresh_dev_runs();
        self.refresh_health();
        self.refresh_settings();
        self.refresh_caddy_status();
        self.refresh_history();
        self.refresh_logs();
        self.refresh_updater_status();
        self.start_auto_update_timer();
    }

    fn start_auto_update_timer(&mut self) {
        if self.auto_update_timer_started {
            return;
        }
        self.auto_update_timer_started = true;
        let tx = self.callbacks_tx.clone();
        let waker = self.waker.clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            loop {
                let _ = tx.send(Box::new(|app: &mut DesktopApp| {
                    app.trigger_update_check(true)
                }));
                if let Some(waker) = &waker {
                    waker.wake();
                }
                tokio::time::sleep(Duration::from_secs(6 * 60 * 60)).await;
            }
        });
    }

    pub(crate) fn save_ui_state(&mut self) {
        self.prefs.last_project = self.selected_project.clone();
        self.prefs.save(&self.prefs_path);
    }

    // ---- Data refresh ----

    pub(crate) fn refresh_projects(&mut self) {
        let request = {
            self.projects_request += 1;
            self.projects_request
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::list_projects(&state).await },
            move |app, result| {
                if request != app.projects_request {
                    return;
                }
                app.loading_projects = false;
                match result {
                    Ok(projects) => {
                        app.projects = projects;
                        app.projects_error = None;
                        app.ensure_selection();
                    }
                    Err(error) => {
                        app.projects_error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn refresh_dev_projects(&mut self) {
        let request = {
            self.dev_request += 1;
            self.dev_request
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::list_dev_projects(&state).await },
            move |app, result| {
                if request != app.dev_request {
                    return;
                }
                app.dev_loading = false;
                match result {
                    Ok(view) => {
                        app.dev_projects = view.projects;
                        app.dev_warning = view.warning;
                        app.dev_error = None;
                    }
                    Err(error) => {
                        app.dev_error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn refresh_dev_runs(&mut self) {
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::list_dev_runs(&state).await },
            |app, snapshots| {
                app.dev_runs = snapshots;
            },
        );
    }

    pub(crate) fn refresh_health(&mut self) {
        let request = {
            self.health_request += 1;
            self.health_request
        };
        let generation = self.health_generation;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::get_health_status(&state).await },
            move |app, result| {
                if request != app.health_request || generation != app.health_generation {
                    return;
                }
                if let Ok(statuses) = result {
                    app.health = statuses;
                }
            },
        );
    }

    pub(crate) fn apply_health(&mut self, statuses: HealthMap) {
        self.health_generation += 1;
        self.health = statuses;
    }

    pub(crate) fn refresh_settings(&mut self) {
        let request = {
            self.settings_request += 1;
            self.settings_request
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::settings::get_app_settings(&state).await },
            move |app, result| {
                if request != app.settings_request {
                    return;
                }
                if let Ok(view) = result {
                    app.settings = view.settings;
                    app.logs.configure(app.settings.logs.entries_per_source);
                }
            },
        );
    }

    pub(crate) fn invalidate_routes(&mut self) {
        self.caddy_request += 1;
        self.proxy_statuses = None;
    }

    pub(crate) fn refresh_caddy_status(&mut self) {
        let request = {
            self.caddy_request += 1;
            self.caddy_request
        };
        let state = self.state.clone();
        self.spawn(
            async move {
                let caddy = crate::service::get_caddy_status(&state).await.ok();
                let statuses = if caddy.as_ref().is_some_and(|status| status.reachable) {
                    crate::service::get_proxy_status(&state).await.ok()
                } else {
                    None
                };
                (caddy, statuses)
            },
            move |app, (caddy, statuses)| {
                if request != app.caddy_request {
                    return;
                }
                app.caddy_status = caddy;
                app.proxy_statuses = if app
                    .caddy_status
                    .as_ref()
                    .is_some_and(|status| status.reachable)
                {
                    statuses
                } else {
                    None
                };
            },
        );
    }

    pub(crate) fn refresh_routes(&mut self) {
        self.invalidate_routes();
        self.refresh_caddy_status();
    }

    pub(crate) fn refresh_history(&mut self) {
        let request = {
            self.history_request += 1;
            self.history_request
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::list_switch_history(&state, None, None).await },
            move |app, result| {
                if request != app.history_request {
                    return;
                }
                if let Ok(records) = result {
                    app.switch_history = records;
                }
            },
        );
    }

    pub(crate) fn refresh_workbench(&mut self) {
        self.refreshing = true;
        self.invalidate_routes();
        let projects_request = {
            self.projects_request += 1;
            self.projects_request
        };
        let health_request = {
            self.health_request += 1;
            self.health_request
        };
        let health_generation = self.health_generation;
        let caddy_request = {
            self.caddy_request += 1;
            self.caddy_request
        };
        let state = self.state.clone();
        self.spawn(
            async move {
                let (projects, health, caddy) = tokio::join!(
                    crate::service::list_projects(&state),
                    crate::service::get_health_status(&state),
                    crate::service::get_caddy_status(&state),
                );
                let caddy = caddy.ok();
                let statuses = if caddy.as_ref().is_some_and(|status| status.reachable) {
                    crate::service::get_proxy_status(&state).await.ok()
                } else {
                    None
                };
                (projects, health, caddy, statuses)
            },
            move |app, (projects, health, caddy, statuses)| {
                app.refreshing = false;
                if projects_request == app.projects_request {
                    app.loading_projects = false;
                    match projects {
                        Ok(projects) => {
                            app.projects = projects;
                            app.projects_error = None;
                            app.ensure_selection();
                        }
                        Err(error) => app.projects_error = Some(error),
                    }
                }
                if health_request == app.health_request
                    && health_generation == app.health_generation
                {
                    if let Ok(statuses) = health {
                        app.health = statuses;
                    }
                }
                if caddy_request == app.caddy_request {
                    app.caddy_status = caddy;
                    app.proxy_statuses = if app
                        .caddy_status
                        .as_ref()
                        .is_some_and(|status| status.reachable)
                    {
                        statuses
                    } else {
                        None
                    };
                }
            },
        );
    }

    fn ensure_selection(&mut self) {
        if self.loading_projects {
            return;
        }
        if self.projects.is_empty() {
            if self.selected_project.is_some() {
                self.selected_project = None;
            }
            if self.view == View::Project {
                self.view = View::Overview;
            }
        } else if let Some(selected) = &self.selected_project {
            if !self
                .projects
                .iter()
                .any(|project| &project.name == selected)
            {
                self.selected_project = Some(self.projects[0].name.clone());
                if self.view == View::Project {
                    self.view = View::Overview;
                }
            }
        } else {
            self.selected_project = Some(self.projects[0].name.clone());
        }
        self.prefs.last_project = self.selected_project.clone();
        self.prefs.save(&self.prefs_path);
    }

    pub(crate) fn select_project(&mut self, name: &str) {
        if self.selected_project.as_deref() != Some(name) {
            self.env_query.clear();
            self.env_filter = EnvFilter::All;
        }
        self.selected_project = Some(name.to_string());
        self.view = View::Project;
        self.save_ui_state();
    }

    pub(crate) fn open_requests(&mut self, project: Option<String>) {
        self.logs_ui.tab = LogTab::Requests;
        self.logs_ui.project_filter = project;
        self.view = View::Logs;
    }

    pub(crate) fn current_project(&self) -> Option<&Project> {
        self.selected_project
            .as_ref()
            .and_then(|name| self.projects.iter().find(|project| &project.name == name))
    }

    pub(crate) fn is_caddy_active(&self) -> bool {
        self.caddy_status
            .as_ref()
            .is_some_and(|status| status.reachable || status.running)
    }

    pub(crate) fn can_manage_caddy(&self) -> bool {
        self.caddy_status
            .as_ref()
            .is_some_and(|status| status.managed || !(status.reachable || status.running))
    }

    pub(crate) fn status_known(&self) -> bool {
        self.caddy_status.is_some()
    }

    pub(crate) fn project_state(&self, project: &Project) -> ProjectState {
        let status = self
            .proxy_statuses
            .as_ref()
            .and_then(|statuses| statuses.iter().find(|status| status.name == project.name));
        project_state(project, self.is_caddy_active(), self.status_known(), status)
    }

    // ---- Logs ----

    pub(crate) fn refresh_logs(&mut self) {
        if self.log_refresh_in_flight {
            return;
        }
        self.log_refresh_in_flight = true;
        self.logs_loading = true;
        self.log_generation += 1;
        let request = {
            self.log_request += 1;
            self.log_request
        };
        let state = self.state.clone();
        self.spawn(
            async move {
                let mut pages = Vec::new();
                let mut after = 0u64;
                let mut error = None;
                for _ in 0..20 {
                    match crate::service::get_logs_page(
                        &state,
                        Some(after),
                        Some(PAGE_SIZE as usize),
                    )
                    .await
                    {
                        Ok(page) => {
                            let has_more = page.has_more;
                            after = page
                                .entries
                                .last()
                                .map(|entry| entry.id)
                                .unwrap_or(page.latest_id);
                            pages.push(page);
                            if !has_more {
                                break;
                            }
                        }
                        Err(caught) => {
                            error = Some(caught);
                            break;
                        }
                    }
                }
                (pages, error)
            },
            move |app, (pages, error)| {
                if request != app.log_request {
                    return;
                }
                app.log_refresh_in_flight = false;
                app.logs_loading = false;
                app.logs_error = error;
                for page in pages {
                    let watermark = next_log_watermark(&page, app.logs_synced);
                    if page.capacity > 0 {
                        app.logs_capacity = Some(page.capacity);
                    }
                    app.logs.apply_page(&page);
                    app.logs_synced = watermark;
                }
            },
        );
    }

    pub(crate) fn sync_logs(&mut self) {
        if self.log_sync_in_flight || self.log_refresh_in_flight {
            return;
        }
        if self.logs_synced == 0 || self.logs_capacity.is_none() {
            self.refresh_logs();
            return;
        }
        self.log_sync_in_flight = true;
        let request = {
            self.log_request += 1;
            self.log_request
        };
        let state = self.state.clone();
        let start_watermark = self.logs_synced;
        let capacity = self.logs_capacity;
        let cleared = self.logs.cleared_through;
        self.spawn(
            async move {
                let mut pages = Vec::new();
                let mut after = start_watermark;
                let mut reconcile = false;
                let mut error = None;
                for _ in 0..20 {
                    match crate::service::get_logs_page(
                        &state,
                        Some(after),
                        Some(PAGE_SIZE as usize),
                    )
                    .await
                    {
                        Ok(page) => {
                            if log_page_needs_reconcile(&page, after, capacity, cleared) {
                                reconcile = true;
                                break;
                            }
                            let has_more = page.has_more;
                            if page.entries.is_empty() {
                                pages.push(page);
                                break;
                            }
                            after = page.entries.last().map(|entry| entry.id).unwrap_or(after);
                            pages.push(page);
                            if !has_more {
                                break;
                            }
                        }
                        Err(caught) => {
                            error = Some(caught);
                            break;
                        }
                    }
                }
                (pages, reconcile, error)
            },
            move |app, (pages, reconcile, error)| {
                if request != app.log_request {
                    return;
                }
                app.log_sync_in_flight = false;
                if let Some(error) = error {
                    app.logs_error = Some(error);
                    return;
                }
                if reconcile {
                    app.refresh_logs();
                    return;
                }
                for page in pages {
                    let watermark = next_log_watermark(&page, app.logs_synced);
                    if page.capacity > 0 {
                        app.logs_capacity = Some(page.capacity);
                    }
                    app.logs.apply_page(&page);
                    app.logs_synced = watermark;
                }
            },
        );
    }

    pub(crate) fn clear_logs(&mut self, source: LogSource) {
        if self.logs_clearing.is_some() {
            return;
        }
        self.logs_clearing = Some(source);
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::clear_logs(&state, Some(source)).await },
            |app, result| {
                app.logs_clearing = None;
                match result {
                    Ok(result) => app.logs.apply_clear(&result),
                    Err(error) => app.toast_error("清空失败", error),
                }
            },
        );
    }

    // ---- Mutations ----

    pub(crate) fn handle_mutation_failure(
        &mut self,
        error: String,
        had_token: bool,
        retry: RetryAction,
    ) -> Result<(), String> {
        if let Some(preview) = external_write_preview(&error) {
            if had_token {
                self.toast_error("写入确认期间配置已变化", "请重新执行操作");
            } else {
                self.external_write = Some(ExternalWriteState {
                    preview,
                    retry,
                    confirming: false,
                });
            }
            Ok(())
        } else {
            Err(error)
        }
    }

    pub(crate) fn confirm_external_write(&mut self) {
        let Some(entry) = self.external_write.as_mut() else {
            return;
        };
        if entry.confirming {
            return;
        }
        entry.confirming = true;
        let token = entry.preview.token.clone();
        let state = self.state.clone();
        let token_for_task = token.clone();
        self.spawn(
            async move {
                let result =
                    crate::service::resolve_external_write(&state, token_for_task, true).await;
                (token, result)
            },
            |app, (token, result)| match result {
                Ok(()) => {
                    if let Some(entry) = app.external_write.take() {
                        (entry.retry)(app, Some(token));
                    }
                }
                Err(error) => {
                    app.external_write = None;
                    app.toast_error("确认外部写入失败", error);
                }
            },
        );
    }

    pub(crate) fn cancel_external_write(&mut self) {
        let Some(entry) = self.external_write.take() else {
            return;
        };
        if entry.confirming {
            // Keep waiting for the confirmation result rather than racing it.
            self.external_write = Some(entry);
            return;
        }
        let token = entry.preview.token;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::resolve_external_write(&state, token, false).await },
            |app, result| {
                if let Err(error) = result {
                    app.toast_error("取消外部写入失败", error);
                }
            },
        );
    }

    // ---- Development services ----

    pub(crate) fn open_add_dev_project(&mut self) {
        self.dev_form = Some(DevProjectForm::new());
    }

    pub(crate) fn open_edit_dev_project(&mut self, id: &str) {
        let Some(project) = self.dev_projects.iter().find(|project| project.id == id) else {
            self.toast_error("无法编辑开发项目", "开发项目不存在或已被删除");
            return;
        };
        self.dev_form = Some(DevProjectForm::from_project(project));
    }

    pub(crate) fn save_dev_project(&mut self, form: DevProjectForm) {
        let draft = match form.to_draft() {
            Ok(draft) => draft,
            Err(error) => {
                if let Some(current) = self.dev_form.as_mut() {
                    current.error = Some(error);
                }
                return;
            }
        };
        let editing = form.original_id.clone();
        if let Some(current) = self.dev_form.as_mut() {
            current.saving = true;
            current.error = None;
        }
        let state = self.state.clone();
        self.spawn(
            async move {
                match editing {
                    Some(id) => crate::service::update_dev_project(&state, id, draft).await,
                    None => crate::service::create_dev_project(&state, draft).await,
                }
            },
            |app, result| match result {
                Ok(project) => {
                    app.dev_form = None;
                    app.close_dev_dialog = true;
                    app.toast_success("开发项目已保存", format!("{} 已保存", project.name));
                    app.refresh_dev_projects();
                }
                Err(error) => {
                    if let Some(form) = app.dev_form.as_mut() {
                        form.saving = false;
                        form.error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn delete_dev_project(&mut self, id: String) {
        if self.dev_operation.is_some() {
            self.toast_info("正在处理其他操作", "请等待当前开发项目操作完成");
            return;
        }
        self.dev_operation = Some(id.clone());
        let state = self.state.clone();
        self.spawn(
            async move {
                let result = crate::service::delete_dev_project(&state, id.clone()).await;
                (id, result)
            },
            |app, (id, result)| {
                app.dev_operation = None;
                match result {
                    Ok(()) => {
                        if app
                            .dev_form
                            .as_ref()
                            .and_then(|form| form.original_id.as_deref())
                            == Some(id.as_str())
                        {
                            app.dev_form = None;
                            app.close_dev_dialog = true;
                        }
                        app.toast_success(
                            "开发项目已删除",
                            "仅移除配置，本地项目目录与容器未被修改",
                        );
                        app.refresh_dev_projects();
                    }
                    Err(error) => app.toast_error("删除开发项目失败", error),
                }
            },
        );
    }

    pub(crate) fn toggle_dev_project_favorite(&mut self, id: String, favorite: bool) {
        if self.dev_operation.is_some() {
            self.toast_info("正在处理其他操作", "请等待当前开发项目操作完成");
            return;
        }
        self.dev_operation = Some(id.clone());
        let state = self.state.clone();
        self.spawn(
            async move {
                (
                    id.clone(),
                    favorite,
                    crate::service::set_dev_project_favorite(&state, id, favorite).await,
                )
            },
            |app, (_id, favorite, result)| {
                app.dev_operation = None;
                match result {
                    Ok(project) => {
                        app.toast_success(
                            if favorite {
                                "已收藏开发项目"
                            } else {
                                "已取消收藏"
                            },
                            project.name,
                        );
                        app.refresh_dev_projects();
                    }
                    Err(error) => app.toast_error("更新收藏失败", error),
                }
            },
        );
    }

    pub(crate) fn open_dev_preview(&mut self, project_id: &str, task_id: &str) {
        let Some(project) = self
            .dev_projects
            .iter()
            .find(|project| project.id == project_id)
        else {
            self.toast_error("无法预览", "开发项目不存在或已被删除");
            return;
        };
        let Some(task) = project.task(task_id).or_else(|| project.default_task()) else {
            self.toast_error("无法预览", "该项目尚未配置启动任务");
            return;
        };
        self.dev_preview = Some(crate::dev::preview_task(
            &project.name,
            &project.node_version,
            task,
        ));
    }

    pub(crate) fn start_dev_task(&mut self, project_id: String, task_id: String) {
        self.run_dev_task_action(project_id, task_id, DevTaskAction::Start);
    }

    pub(crate) fn stop_dev_task(&mut self, project_id: String, task_id: String) {
        self.run_dev_task_action(project_id, task_id, DevTaskAction::Stop);
    }

    pub(crate) fn restart_dev_task(&mut self, project_id: String, task_id: String) {
        self.run_dev_task_action(project_id, task_id, DevTaskAction::Restart);
    }

    fn run_dev_task_action(&mut self, project_id: String, task_id: String, action: DevTaskAction) {
        if self.dev_task_operation.is_some() {
            self.toast_info("正在处理其他任务操作", "请等待当前启动、停止或重启操作完成");
            return;
        }
        self.dev_task_operation = Some((project_id.clone(), task_id.clone(), action));
        let state = self.state.clone();
        let spawn_project = project_id.clone();
        let spawn_task = task_id.clone();
        self.spawn(
            async move {
                let result = match action {
                    DevTaskAction::Start => {
                        crate::service::start_dev_task(&state, spawn_project, spawn_task).await
                    }
                    DevTaskAction::Stop => {
                        crate::service::stop_dev_task(&state, spawn_project, spawn_task).await
                    }
                    DevTaskAction::Restart => {
                        crate::service::restart_dev_task(&state, spawn_project, spawn_task).await
                    }
                };
                (project_id, task_id, action, result)
            },
            |app, (project_id, task_id, action, result)| {
                app.dev_task_operation = None;
                match result {
                    Ok(snapshot) => {
                        app.apply_dev_snapshot(snapshot);
                        app.refresh_dev_runs();
                    }
                    Err(error) => {
                        app.refresh_dev_runs();
                        app.toast_error(
                            match action {
                                DevTaskAction::Start => "启动任务失败",
                                DevTaskAction::Stop => "停止任务失败",
                                DevTaskAction::Restart => "重启任务失败",
                            },
                            error,
                        );
                    }
                }
                let _ = (project_id, task_id);
            },
        );
    }

    fn apply_dev_snapshot(&mut self, snapshot: DevTaskSnapshot) {
        if let Some(existing) = self
            .dev_runs
            .iter_mut()
            .find(|run| run.project_id == snapshot.project_id && run.task_id == snapshot.task_id)
        {
            *existing = snapshot;
        } else {
            self.dev_runs.push(snapshot);
        }
    }

    pub(crate) fn open_dev_logs(&mut self, project_id: &str, task_id: &str) {
        self.dev_logs_open = Some((project_id.to_string(), task_id.to_string()));
        self.dev_logs_view = None;
        self.dev_logs_error = None;
        self.dev_logs_follow = true;
        self.refresh_dev_logs();
    }

    pub(crate) fn refresh_dev_logs(&mut self) {
        let Some((project_id, task_id)) = self.dev_logs_open.clone() else {
            return;
        };
        let request = {
            self.dev_log_request = self.dev_log_request.wrapping_add(1);
            self.dev_log_request
        };
        self.dev_logs_loading = true;
        self.state.dev_runtime.ack_log_notice();
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::get_dev_task_logs(&state, project_id, task_id).await },
            move |app, result| {
                if request != app.dev_log_request {
                    return;
                }
                app.dev_logs_loading = false;
                match result {
                    Ok(view) => {
                        app.dev_logs_view = Some(view);
                        app.dev_logs_error = None;
                    }
                    Err(error) => app.dev_logs_error = Some(error),
                }
            },
        );
    }

    pub(crate) fn close_dev_logs(&mut self) {
        self.dev_logs_open = None;
        self.dev_logs_view = None;
        self.dev_logs_error = None;
        self.dev_logs_loading = false;
        self.dev_log_request = self.dev_log_request.wrapping_add(1);
    }

    pub(crate) fn clear_dev_logs(&mut self) {
        let Some((project_id, task_id)) = self.dev_logs_open.clone() else {
            return;
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::clear_dev_task_logs(&state, project_id, task_id).await },
            |app, result| match result {
                Ok(()) => app.refresh_dev_logs(),
                Err(error) => app.toast_error("清空任务日志失败", error),
            },
        );
    }

    // ---- Docker / Compose / Nginx ----

    pub(crate) fn set_dev_tab(&mut self, tab: DevTab) {
        if self.dev_tab == tab {
            return;
        }
        self.dev_tab = tab;
        match tab {
            DevTab::Docker => {
                self.refresh_dev_docker_resources();
                self.refresh_dev_docker_state(false);
                if self.dev_docker_discovery.is_none() && !self.dev_docker_discovery_loading {
                    self.scan_dev_docker();
                }
            }
            DevTab::Scan => {
                self.refresh_dev_scan_roots();
            }
            DevTab::Workspaces => {
                self.refresh_dev_workspaces();
                self.refresh_dev_docker_resources();
            }
            DevTab::Ports => {
                self.refresh_dev_ports();
            }
            DevTab::Environments => {
                self.refresh_dev_scan_roots();
                if self.dev_environments.is_empty() && !self.dev_environments_loading {
                    self.refresh_dev_environments();
                }
            }
            DevTab::Projects => {}
        }
    }

    pub(crate) fn refresh_dev_workspaces(&mut self) {
        let request = {
            self.dev_workspaces_request = self.dev_workspaces_request.wrapping_add(1);
            self.dev_workspaces_request
        };
        self.dev_workspaces_loading = true;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::list_dev_workspaces(&state).await },
            move |app, view| {
                if request != app.dev_workspaces_request {
                    return;
                }
                app.dev_workspaces_loading = false;
                app.dev_workspaces = view.workspaces;
                app.dev_workspace_runs = view.runs;
                app.dev_workspaces_warning = view.warning;
            },
        );
    }

    pub(crate) fn preview_dev_workspace(&mut self, id: String) {
        let key = format!("preview:{id}");
        if self.dev_workspace_operation.is_some() {
            return;
        }
        self.dev_workspace_operation = Some(key);
        self.dev_workspace_error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::preview_dev_workspace_start(&state, &id).await },
            |app, result| {
                app.dev_workspace_operation = None;
                match result {
                    Ok(preflight) => {
                        if !preflight.can_start {
                            app.dev_workspace_error =
                                Some(format!("预检未通过：{}", preflight.issues.join("；")));
                        } else {
                            app.dev_workspace_error = None;
                        }
                        app.dev_workspace_preflight = Some(preflight);
                    }
                    Err(error) => {
                        app.dev_workspace_error = Some(error.clone());
                        app.toast_error("工作空间预检失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn start_dev_workspace(&mut self, id: String) {
        if self.dev_workspace_operation.is_some() {
            return;
        }
        self.dev_workspace_operation = Some(format!("start:{id}"));
        self.dev_workspace_error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::start_dev_workspace(&state, id).await },
            |app, result| {
                app.dev_workspace_operation = None;
                match result {
                    Ok(preflight) => {
                        app.dev_workspace_preflight = Some(preflight);
                        app.dev_workspace_error = None;
                        app.toast_info("工作空间启动中", "已通过预检，正在按依赖顺序启动任务");
                        app.refresh_dev_workspaces();
                    }
                    Err(error) => {
                        app.dev_workspace_error = Some(error.clone());
                        app.toast_error("无法启动工作空间", error);
                    }
                }
            },
        );
    }

    pub(crate) fn retry_dev_workspace(&mut self, id: String) {
        if self.dev_workspace_operation.is_some() {
            return;
        }
        self.dev_workspace_operation = Some(format!("retry:{id}"));
        self.dev_workspace_error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::retry_dev_workspace(&state, id).await },
            |app, result| {
                app.dev_workspace_operation = None;
                match result {
                    Ok(()) => {
                        app.dev_workspace_error = None;
                        app.toast_info(
                            "重试失败分支",
                            "已重新排队失败与跳过的任务，已就绪任务继续复用",
                        );
                        app.refresh_dev_workspaces();
                    }
                    Err(error) => {
                        app.dev_workspace_error = Some(error.clone());
                        app.toast_error("无法重试工作空间", error);
                    }
                }
            },
        );
    }

    pub(crate) fn stop_dev_workspace(&mut self, id: String) {
        if self.dev_workspace_operation.is_some() {
            return;
        }
        self.dev_workspace_operation = Some(format!("stop:{id}"));
        self.dev_workspace_error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::stop_dev_workspace(&state, id).await },
            |app, result| {
                app.dev_workspace_operation = None;
                match result {
                    Ok(run) => {
                        app.dev_workspace_error = None;
                        app.toast_success("工作空间已释放", run.message);
                        app.refresh_dev_workspaces();
                    }
                    Err(error) => {
                        app.dev_workspace_error = Some(error.clone());
                        app.toast_error("释放工作空间失败", error);
                        app.refresh_dev_workspaces();
                    }
                }
            },
        );
    }

    fn workspace_nginx_site_options(&self) -> Vec<(String, String)> {
        self.dev_docker_sites
            .iter()
            .map(|site| {
                (
                    site.id.clone(),
                    format!("{}（{}）", site.name, site.mode.label()),
                )
            })
            .collect()
    }

    pub(crate) fn open_add_dev_workspace(&mut self) {
        let sites = self.workspace_nginx_site_options();
        self.dev_workspace_form = Some(DevWorkspaceFormState::new(&self.dev_projects, sites));
        self.close_dev_workspace_dialog = false;
    }

    pub(crate) fn open_edit_dev_workspace(&mut self, id: &str) {
        let Some(workspace) = self
            .dev_workspaces
            .iter()
            .find(|workspace| workspace.id == id)
        else {
            self.toast_error("无法编辑工作空间", "工作空间不存在或已被删除");
            return;
        };
        let sites = self.workspace_nginx_site_options();
        self.dev_workspace_form = Some(DevWorkspaceFormState::from_workspace(
            workspace,
            &self.dev_projects,
            sites,
        ));
        self.close_dev_workspace_dialog = false;
    }

    pub(crate) fn save_dev_workspace_form(&mut self, mut form: DevWorkspaceFormState) {
        let draft = match form.to_draft() {
            Ok(draft) => draft,
            Err(error) => {
                form.error = Some(error);
                self.dev_workspace_form = Some(form);
                return;
            }
        };
        let editing = form.original_id.clone();
        form.saving = true;
        form.error = None;
        self.dev_workspace_form = Some(form);
        let state = self.state.clone();
        self.spawn(
            async move {
                match editing {
                    Some(id) => crate::service::update_dev_workspace(&state, id, draft)
                        .await
                        .map(|workspace| workspace.name),
                    None => crate::service::create_dev_workspace(&state, draft)
                        .await
                        .map(|workspace| workspace.name),
                }
            },
            |app, result| match result {
                Ok(name) => {
                    app.dev_workspace_form = None;
                    app.close_dev_workspace_dialog = true;
                    app.toast_success("已保存", name);
                    app.dev_workspace_preflight = None;
                    app.refresh_dev_workspaces();
                }
                Err(error) => {
                    if let Some(form) = app.dev_workspace_form.as_mut() {
                        form.saving = false;
                        form.error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn ask_delete_dev_workspace(&mut self, id: String, name: String) {
        self.dev_workspace_delete_confirm = Some((id, name));
    }

    pub(crate) fn confirm_delete_dev_workspace(&mut self) {
        let Some((id, _name)) = self.dev_workspace_delete_confirm.take() else {
            return;
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::delete_dev_workspace(&state, id).await },
            |app, result| match result {
                Ok(()) => {
                    app.toast_success(
                        "工作空间已删除",
                        "任务、项目与运行中的进程不会自动删除或停止",
                    );
                    app.dev_workspace_preflight = None;
                    app.refresh_dev_workspaces();
                }
                Err(error) => app.toast_error("删除工作空间失败", error),
            },
        );
    }

    pub(crate) fn refresh_dev_ports(&mut self) {
        let request = {
            self.dev_ports_request = self.dev_ports_request.wrapping_add(1);
            self.dev_ports_request
        };
        self.dev_ports_loading = true;
        self.dev_ports_error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::get_dev_ports_view(&state).await },
            move |app, result| {
                if request != app.dev_ports_request {
                    return;
                }
                app.dev_ports_loading = false;
                match result {
                    Ok(view) => {
                        app.dev_ports_view = Some(view);
                        app.dev_ports_error = None;
                    }
                    Err(error) => {
                        app.dev_ports_error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn test_dev_docker_nginx(&mut self, id: String) {
        let key = format!("nginx-test:{id}");
        if !self.begin_dev_docker_operation(key) {
            return;
        }
        self.dev_docker_nginx_result = None;
        self.dev_docker_nginx_error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::test_dev_nginx_container(&state, id).await },
            |app, result| {
                app.dev_docker_operation = None;
                match result {
                    Ok(result) => {
                        app.dev_docker_nginx_result = Some(result);
                        app.dev_docker_nginx_error = None;
                        app.toast_success(
                            "Nginx 配置检查通过",
                            "已执行 nginx -T 与 nginx -t；尚未重载容器内 Nginx",
                        );
                    }
                    Err(error) => {
                        app.dev_docker_nginx_result = None;
                        app.dev_docker_nginx_error = Some(error.clone());
                        app.toast_error("Nginx 配置检查失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn ask_reload_dev_docker_nginx(&mut self) {
        let Some(result) = self.dev_docker_nginx_result.clone() else {
            self.toast_info("无法重载 Nginx", "请先完成 Nginx 配置检查");
            return;
        };
        if result.token.trim().is_empty() {
            self.toast_info(
                "需要重新检查",
                "上次检查凭据已使用或失效，请重新执行 Nginx 检查",
            );
            return;
        }
        self.dev_docker_nginx_reload_confirm = Some(result);
    }

    pub(crate) fn cancel_dev_docker_nginx_reload(&mut self) {
        self.dev_docker_nginx_reload_confirm = None;
    }

    pub(crate) fn confirm_dev_docker_nginx_reload(&mut self) {
        let Some(result) = self.dev_docker_nginx_reload_confirm.take() else {
            return;
        };
        let key = format!("nginx-reload:{}", result.binding_id);
        if !self.begin_dev_docker_operation(key) {
            self.dev_docker_nginx_reload_confirm = Some(result);
            return;
        }
        let binding_id = result.binding_id.clone();
        let token = result.token.clone();
        self.dev_docker_nginx_error = None;
        let state = self.state.clone();
        self.spawn(
            async move {
                crate::service::reload_dev_nginx_container(&state, binding_id, token, true).await
            },
            |app, result| {
                app.dev_docker_operation = None;
                match result {
                    Ok(outcome) => {
                        if let Some(current) = app.dev_docker_nginx_result.as_mut() {
                            if current.binding_id == outcome.binding_id {
                                current.token.clear();
                                current.affected_sites = outcome.affected_sites.clone();
                                current.unmatched_sites = outcome.unmatched_sites.clone();
                                current.test_output = outcome.reload_output.clone();
                            }
                        }
                        app.dev_docker_nginx_error = None;
                        app.toast_success(
                            "Nginx 已确认重载",
                            format!(
                                "已执行 nginx -s reload，{} 个已配置站点受影响；不会停止容器",
                                outcome.affected_sites.len()
                            ),
                        );
                    }
                    Err(error) => {
                        if let Some(current) = app.dev_docker_nginx_result.as_mut() {
                            current.token.clear();
                        }
                        app.dev_docker_nginx_error = Some(error.clone());
                        app.toast_error("Nginx 重载失败", error);
                    }
                }
            },
        );
    }

    fn build_scan_preview_state(preview: DevImportPreview) -> DevScanPreviewState {
        let DevImportPreview { items, notes, .. } = preview;
        let items = items
            .into_iter()
            .map(|item| {
                let selected = item.selected_by_default;
                let name = item.entry.project.name.clone();
                let default_task_key = item
                    .entry
                    .project
                    .default_task_key
                    .clone()
                    .unwrap_or_default();
                DevScanPreviewItemState {
                    item,
                    selected,
                    name,
                    default_task_key,
                }
            })
            .collect();
        DevScanPreviewState {
            items,
            notes,
            importing: false,
            error: None,
        }
    }

    pub(crate) fn refresh_dev_scan_roots(&mut self) {
        let request = {
            self.dev_scan_roots_request = self.dev_scan_roots_request.wrapping_add(1);
            self.dev_scan_roots_request
        };
        self.dev_scan_roots_loading = true;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::list_dev_scan_roots(&state).await },
            move |app, view| {
                if request != app.dev_scan_roots_request {
                    return;
                }
                app.dev_scan_roots_loading = false;
                app.dev_scan_roots = view.roots;
                app.dev_scan_warning = view.warning;
            },
        );
    }

    pub(crate) fn start_dev_scan(&mut self, root_ids: Option<Vec<String>>) {
        if self.dev_scan_running
            || self
                .dev_scan_preview
                .as_ref()
                .is_some_and(|preview| preview.importing)
        {
            return;
        }
        let request = {
            self.dev_scan_request = self.dev_scan_request.wrapping_add(1);
            self.dev_scan_request
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.dev_scan_cancel = Some(cancel.clone());
        self.dev_scan_running = true;
        self.dev_scan_cancelling = false;
        self.dev_scan_error = None;
        self.dev_scan_batch = None;
        self.dev_scan_preview = None;
        let state = self.state.clone();
        self.spawn(
            async move {
                let result = crate::service::scan_dev_roots(&state, root_ids, cancel).await;
                let preview = match &result {
                    Ok(batch) if !batch.cancelled && !batch.entries.is_empty() => {
                        Some(crate::service::preview_dev_scan_import(&state, &batch.entries).await)
                    }
                    _ => None,
                };
                (result, preview)
            },
            move |app, (result, preview)| {
                if request != app.dev_scan_request {
                    return;
                }
                app.dev_scan_running = false;
                app.dev_scan_cancelling = false;
                app.dev_scan_cancel = None;
                match result {
                    Ok(batch) => {
                        let cancelled = batch.cancelled;
                        let entry_count = batch.entries.len();
                        let root_errors = batch
                            .roots
                            .iter()
                            .filter(|outcome| outcome.error.is_some())
                            .count();
                        app.dev_scan_batch = Some(batch);
                        if cancelled {
                            app.dev_scan_preview = None;
                            app.dev_scan_error =
                                Some("扫描已取消，未生成导入预览；已完成部分不会自动导入".into());
                            app.toast_info("扫描已取消", "不会自动导入任何扫描结果");
                        } else {
                            match preview {
                                Some(Ok(preview)) => {
                                    app.dev_scan_preview =
                                        Some(Self::build_scan_preview_state(preview));
                                    app.dev_scan_error = None;
                                }
                                Some(Err(error)) => {
                                    app.dev_scan_preview = None;
                                    app.dev_scan_error = Some(format!("无法生成导入预览：{error}"));
                                }
                                None => {
                                    app.dev_scan_preview = None;
                                    app.dev_scan_error = None;
                                }
                            }
                            if entry_count == 0 {
                                if root_errors > 0 {
                                    app.toast_error(
                                        "扫描未完成",
                                        format!("{root_errors} 个根目录扫描失败，请查看根目录结果"),
                                    );
                                } else {
                                    app.toast_info("扫描完成", "未发现可导入的开发项目");
                                }
                            } else if root_errors > 0 {
                                app.toast_info(
                                    "扫描完成",
                                    format!(
                                        "发现 {entry_count} 个项目，{root_errors} 个根目录失败"
                                    ),
                                );
                            }
                        }
                    }
                    Err(error) => {
                        app.dev_scan_batch = None;
                        app.dev_scan_preview = None;
                        app.dev_scan_error = Some(error.clone());
                        app.toast_error("扫描失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn cancel_dev_scan(&mut self) {
        if let Some(cancel) = &self.dev_scan_cancel {
            cancel.store(true, Ordering::Release);
            self.dev_scan_cancelling = true;
        }
    }

    pub(crate) fn open_add_dev_scan_root(&mut self) {
        self.dev_scan_root_form = Some(DevScanRootFormState::new());
        self.close_dev_scan_dialog = false;
    }

    pub(crate) fn open_edit_dev_scan_root(&mut self, id: &str) {
        let Some(root) = self.dev_scan_roots.iter().find(|root| root.id == id) else {
            self.toast_error("无法编辑扫描根目录", "扫描根目录不存在或已被删除");
            return;
        };
        self.dev_scan_root_form = Some(DevScanRootFormState::from_root(root));
        self.close_dev_scan_dialog = false;
    }

    pub(crate) fn save_dev_scan_root_form(&mut self, mut form: DevScanRootFormState) {
        let draft = match form.to_draft() {
            Ok(draft) => draft,
            Err(error) => {
                form.error = Some(error);
                self.dev_scan_root_form = Some(form);
                return;
            }
        };
        let editing = form.original_id.clone();
        form.saving = true;
        form.error = None;
        self.dev_scan_root_form = Some(form);
        let state = self.state.clone();
        self.spawn(
            async move {
                match editing {
                    Some(id) => crate::service::update_dev_scan_root(&state, id, draft)
                        .await
                        .map(|_| ()),
                    None => crate::service::create_dev_scan_root(&state, draft)
                        .await
                        .map(|_| ()),
                }
            },
            |app, result| match result {
                Ok(()) => {
                    app.dev_scan_root_form = None;
                    app.close_dev_scan_dialog = true;
                    app.toast_success("已保存", "扫描根目录已保存");
                    app.refresh_dev_scan_roots();
                }
                Err(error) => {
                    if let Some(form) = app.dev_scan_root_form.as_mut() {
                        form.saving = false;
                        form.error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn ask_delete_dev_scan_root(&mut self, id: String, label: String) {
        self.dev_scan_root_delete_confirm = Some((id, label));
    }

    pub(crate) fn confirm_delete_dev_scan_root(&mut self) {
        let Some((id, _label)) = self.dev_scan_root_delete_confirm.take() else {
            return;
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::delete_dev_scan_root(&state, id).await },
            |app, result| match result {
                Ok(()) => {
                    app.toast_success("已删除", "扫描根目录已移除；不会删除项目文件或已有开发项目");
                    app.dev_scan_preview = None;
                    app.dev_scan_batch = None;
                    app.refresh_dev_scan_roots();
                }
                Err(error) => {
                    app.toast_error("删除扫描根目录失败", error);
                    app.refresh_dev_scan_roots();
                }
            },
        );
    }

    pub(crate) fn toggle_dev_scan_root(&mut self, id: String, enabled: bool) {
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::set_dev_scan_root_enabled(&state, id, enabled).await },
            |app, result| match result {
                Ok(root) => {
                    app.toast_info(
                        "扫描根目录",
                        format!(
                            "{} 已{}",
                            if root.label.trim().is_empty() {
                                root.path.as_str()
                            } else {
                                root.label.as_str()
                            },
                            if root.enabled { "启用" } else { "停用" }
                        ),
                    );
                    app.refresh_dev_scan_roots();
                }
                Err(error) => {
                    app.toast_error("更新扫描根目录失败", error);
                    app.refresh_dev_scan_roots();
                }
            },
        );
    }

    pub(crate) fn build_scan_import_selections(
        &self,
    ) -> Result<(Vec<DevImportSelection>, Vec<String>), String> {
        let Some(preview) = self.dev_scan_preview.as_ref() else {
            return Err("当前没有可导入的扫描预览".into());
        };
        let mut selections = Vec::new();
        let mut overwrite_names = Vec::new();
        for item in &preview.items {
            if !item.selected {
                continue;
            }
            let candidate_name = item.item.entry.project.name.trim();
            let name = item.name.trim();
            if name.is_empty() {
                return Err(format!("项目「{candidate_name}」的名称不能为空"));
            }
            if item.item.entry.project.tasks.is_empty() {
                return Err(format!("项目「{name}」缺少可导入的启动任务"));
            }
            if item.default_task_key.trim().is_empty() {
                return Err(format!("请为「{name}」选择默认启动任务"));
            }
            let directory_conflict = item.item.status == DevImportStatus::Conflict
                && item.item.existing_project_id.is_some()
                && !item.item.name_conflict;
            selections.push(DevImportSelection {
                key: item.item.entry.key.clone(),
                name: (name != candidate_name).then(|| name.to_string()),
                default_task_key: item.default_task_key.clone(),
                overwrite_existing: directory_conflict,
                expected_existing_id: if directory_conflict {
                    item.item.existing_project_id.clone()
                } else {
                    None
                },
            });
            if directory_conflict {
                overwrite_names.push(
                    item.item
                        .existing_project_name
                        .clone()
                        .unwrap_or_else(|| name.to_string()),
                );
            }
        }
        if selections.is_empty() {
            return Err("请选择要导入的项目".into());
        }
        Ok((selections, overwrite_names))
    }

    pub(crate) fn begin_dev_scan_import(
        &mut self,
        selections: Vec<DevImportSelection>,
        overwrite_names: Vec<String>,
    ) {
        if !overwrite_names.is_empty() {
            self.dev_scan_import_confirm = Some(DevScanImportConfirm {
                selections,
                overwrite_names,
            });
            return;
        }
        self.submit_dev_scan_import(selections);
    }

    pub(crate) fn confirm_dev_scan_import(&mut self) {
        let Some(confirm) = self.dev_scan_import_confirm.take() else {
            return;
        };
        self.submit_dev_scan_import(confirm.selections);
    }

    pub(crate) fn cancel_dev_scan_import_confirm(&mut self) {
        self.dev_scan_import_confirm = None;
    }

    fn submit_dev_scan_import(&mut self, selections: Vec<DevImportSelection>) {
        if self.dev_scan_running
            || self
                .dev_scan_preview
                .as_ref()
                .is_some_and(|preview| preview.importing)
        {
            return;
        }
        let request = {
            self.dev_scan_request = self.dev_scan_request.wrapping_add(1);
            self.dev_scan_request
        };
        if let Some(preview) = self.dev_scan_preview.as_mut() {
            preview.importing = true;
            preview.error = None;
        }
        let entries = self
            .dev_scan_batch
            .as_ref()
            .map(|batch| batch.entries.clone())
            .unwrap_or_default();
        let state = self.state.clone();
        self.spawn(
            async move {
                let result = crate::service::import_dev_scan_projects(&state, selections).await;
                let preview = if result.is_ok() && !entries.is_empty() {
                    crate::service::preview_dev_scan_import(&state, &entries)
                        .await
                        .ok()
                } else {
                    None
                };
                (result, preview)
            },
            move |app, (result, preview)| {
                if request != app.dev_scan_request {
                    return;
                }
                if let Some(preview_state) = app.dev_scan_preview.as_mut() {
                    preview_state.importing = false;
                }
                match result {
                    Ok(report) => {
                        if let Some(preview) = preview {
                            app.dev_scan_preview = Some(Self::build_scan_preview_state(preview));
                        }
                        app.toast_success(
                            "扫描导入完成",
                            format!(
                                "新增 {}，更新 {}，跳过 {}",
                                report.imported.len(),
                                report.updated.len(),
                                report.skipped.len()
                            ),
                        );
                        app.refresh_dev_projects();
                    }
                    Err(error) => {
                        if let Some(preview_state) = app.dev_scan_preview.as_mut() {
                            preview_state.error = Some(error.clone());
                        }
                        app.toast_error("导入失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn refresh_dev_environments(&mut self) {
        let request = {
            self.dev_environments_request = self.dev_environments_request.wrapping_add(1);
            self.dev_environments_request
        };
        self.dev_environments_loading = true;
        self.dev_environments_error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::detect_dev_environments(&state).await },
            move |app, views| {
                if request != app.dev_environments_request {
                    return;
                }
                app.dev_environments_loading = false;
                app.dev_environments = views;
                app.dev_environments_error = None;
            },
        );
    }

    pub(crate) fn refresh_dev_docker_resources(&mut self) {
        let request = {
            self.dev_docker_request = self.dev_docker_request.wrapping_add(1);
            self.dev_docker_request
        };
        self.dev_docker_loading = true;
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::list_dev_docker_resources(&state).await },
            move |app, view| {
                if request != app.dev_docker_request {
                    return;
                }
                app.dev_docker_loading = false;
                app.dev_docker_containers = view.containers;
                app.dev_docker_compose = view.compose_projects;
                app.dev_docker_sites = view.nginx_sites;
                app.dev_docker_warning = view.warning;
            },
        );
    }

    pub(crate) fn refresh_dev_docker_state(&mut self, refresh_backend: bool) {
        let state = self.state.clone();
        self.spawn(
            async move {
                if refresh_backend {
                    crate::service::refresh_dev_docker_view(&state).await
                } else {
                    crate::service::get_dev_docker_view(&state).await
                }
            },
            |app, result| match result {
                Ok(view) => {
                    app.dev_docker_view = view;
                    app.dev_docker_error = None;
                }
                Err(error) => app.dev_docker_error = Some(error),
            },
        );
    }

    pub(crate) fn scan_dev_docker(&mut self) {
        let request = {
            self.dev_docker_discovery_request = self.dev_docker_discovery_request.wrapping_add(1);
            self.dev_docker_discovery_request
        };
        self.dev_docker_discovery_loading = true;
        self.dev_docker_discovery_error = None;
        self.dev_docker_discovery = None;
        let host = if self.dev_docker_scan_host_wsl {
            DockerHost::Wsl {
                distro: self.dev_docker_scan_distro.trim().to_string(),
            }
        } else {
            DockerHost::Windows
        };
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::discover_dev_docker(&state, host).await },
            move |app, result| {
                if request != app.dev_docker_discovery_request {
                    return;
                }
                app.dev_docker_discovery_loading = false;
                match result {
                    Ok(discovery) => {
                        app.dev_docker_discovery = Some(discovery);
                        app.dev_docker_discovery_error = None;
                    }
                    Err(error) => {
                        app.dev_docker_discovery_error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn open_add_dev_docker_container(&mut self) {
        self.dev_docker_form = Some(DevDockerForm::Container(DevContainerFormState::new()));
        self.close_dev_docker_dialog = false;
    }

    pub(crate) fn open_prefilled_dev_docker_container(
        &mut self,
        host: DockerHost,
        container_id: &str,
        container_name: &str,
    ) {
        self.dev_docker_form = Some(DevDockerForm::Container(DevContainerFormState::prefilled(
            host,
            container_id,
            container_name,
        )));
        self.close_dev_docker_dialog = false;
    }

    pub(crate) fn open_edit_dev_docker_container(&mut self, id: &str) {
        let Some(binding) = self
            .dev_docker_containers
            .iter()
            .find(|binding| binding.id == id)
        else {
            self.toast_error("无法编辑容器绑定", "容器绑定不存在或已被删除");
            return;
        };
        self.dev_docker_form = Some(DevDockerForm::Container(
            DevContainerFormState::from_binding(binding),
        ));
        self.close_dev_docker_dialog = false;
    }

    pub(crate) fn open_add_dev_docker_compose(&mut self) {
        self.dev_docker_form = Some(DevDockerForm::Compose(DevComposeFormState::new()));
        self.close_dev_docker_dialog = false;
    }

    pub(crate) fn open_edit_dev_docker_compose(&mut self, id: &str) {
        let Some(binding) = self
            .dev_docker_compose
            .iter()
            .find(|binding| binding.id == id)
        else {
            self.toast_error("无法编辑 Compose 项目", "Compose 项目不存在或已被删除");
            return;
        };
        self.dev_docker_form = Some(DevDockerForm::Compose(DevComposeFormState::from_binding(
            binding,
        )));
        self.close_dev_docker_dialog = false;
    }

    fn nginx_form_options(
        &self,
    ) -> (
        Vec<(String, String)>,
        Vec<(String, String)>,
        Vec<(String, String, String)>,
    ) {
        let containers = self
            .dev_docker_containers
            .iter()
            .map(|binding| {
                let suffix = if binding.container_name.trim().is_empty() {
                    String::new()
                } else {
                    format!(" · {}", binding.container_name.trim())
                };
                (
                    binding.id.clone(),
                    format!("{}（{}{}）", binding.name, binding.host.label(), suffix),
                )
            })
            .collect();
        let composes = self
            .dev_docker_compose
            .iter()
            .map(|binding| {
                (
                    binding.id.clone(),
                    format!("{}（{}）", binding.name, binding.host.label()),
                )
            })
            .collect();
        let mut upstreams = Vec::new();
        for project in &self.dev_projects {
            for task in &project.tasks {
                upstreams.push((
                    project.id.clone(),
                    task.id.clone(),
                    format!("{} / {}", project.name, task.name),
                ));
            }
        }
        (containers, composes, upstreams)
    }

    pub(crate) fn open_add_dev_docker_nginx_site(&mut self) {
        let (containers, composes, upstreams) = self.nginx_form_options();
        self.dev_docker_form = Some(DevDockerForm::Nginx(DevNginxFormState::new(
            containers, composes, upstreams,
        )));
        self.close_dev_docker_dialog = false;
    }

    pub(crate) fn open_edit_dev_docker_nginx_site(&mut self, id: &str) {
        let Some(site) = self.dev_docker_sites.iter().find(|site| site.id == id) else {
            self.toast_error("无法编辑 Nginx 站点", "Nginx 站点不存在或已被删除");
            return;
        };
        let (containers, composes, upstreams) = self.nginx_form_options();
        self.dev_docker_form = Some(DevDockerForm::Nginx(DevNginxFormState::from_site(
            site, containers, composes, upstreams,
        )));
        self.close_dev_docker_dialog = false;
    }

    pub(crate) fn save_dev_docker_form(&mut self, form: DevDockerForm) {
        enum Prepared {
            Container(Option<String>, crate::dev::DevContainerDraft),
            Compose(Option<String>, crate::dev::DevComposeDraft),
            Nginx(Option<String>, crate::dev::DevNginxSiteDraft),
        }
        let prepared = match &form {
            DevDockerForm::Container(field) => field
                .to_draft()
                .map(|draft| Prepared::Container(field.original_id.clone(), draft)),
            DevDockerForm::Compose(field) => field
                .to_draft()
                .map(|draft| Prepared::Compose(field.original_id.clone(), draft)),
            DevDockerForm::Nginx(field) => field
                .to_draft()
                .map(|draft| Prepared::Nginx(field.original_id.clone(), draft)),
        };
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                if let Some(current) = self.dev_docker_form.as_mut() {
                    current.set_error(error);
                }
                return;
            }
        };
        if let Some(current) = self.dev_docker_form.as_mut() {
            current.begin_saving();
        }
        let state = self.state.clone();
        self.spawn(
            async move {
                let result = match prepared {
                    Prepared::Container(editing, draft) => match editing {
                        Some(id) => crate::service::update_dev_container(&state, id, draft).await,
                        None => crate::service::create_dev_container(&state, draft).await,
                    }
                    .map(|binding| binding.name),
                    Prepared::Compose(editing, draft) => match editing {
                        Some(id) => crate::service::update_dev_compose(&state, id, draft).await,
                        None => crate::service::create_dev_compose(&state, draft).await,
                    }
                    .map(|binding| binding.name),
                    Prepared::Nginx(editing, draft) => match editing {
                        Some(id) => crate::service::update_dev_nginx_site(&state, id, draft).await,
                        None => crate::service::create_dev_nginx_site(&state, draft).await,
                    }
                    .map(|site| site.name),
                };
                result
            },
            |app, result| match result {
                Ok(name) => {
                    app.dev_docker_form = None;
                    app.close_dev_docker_dialog = true;
                    app.toast_success("已保存", name);
                    app.refresh_dev_docker_resources();
                    app.refresh_dev_docker_state(false);
                    if app.dev_tab == DevTab::Docker {
                        app.scan_dev_docker();
                    }
                }
                Err(error) => {
                    if let Some(current) = app.dev_docker_form.as_mut() {
                        current.set_error(error);
                    }
                }
            },
        );
    }

    pub(crate) fn ask_delete_dev_docker(&mut self, kind: DevDockerKind, id: String, name: String) {
        self.dev_docker_delete_confirm = Some((kind, id, name));
    }

    pub(crate) fn confirm_delete_dev_docker(&mut self) {
        let Some((kind, id, name)) = self.dev_docker_delete_confirm.take() else {
            return;
        };
        let state = self.state.clone();
        self.spawn(
            async move {
                let result = match kind {
                    DevDockerKind::Container => {
                        crate::service::delete_dev_container(&state, id).await
                    }
                    DevDockerKind::Compose => crate::service::delete_dev_compose(&state, id).await,
                    DevDockerKind::Site => crate::service::delete_dev_nginx_site(&state, id).await,
                };
                result
            },
            move |app, result| match result {
                Ok(()) => {
                    app.toast_success("已删除", format!("{name} 已从配置中移除，未删除容器或卷"));
                    app.refresh_dev_docker_resources();
                    app.refresh_dev_docker_state(false);
                    if app.dev_tab == DevTab::Docker {
                        app.scan_dev_docker();
                    }
                }
                Err(error) => app.toast_error("删除失败", error),
            },
        );
    }

    pub(crate) fn open_dev_docker_logs(&mut self, kind: DevDockerKind, id: String, title: String) {
        self.dev_docker_logs = Some(DevDockerLogsState {
            title,
            kind,
            id,
            text: None,
            error: None,
            loading: false,
        });
        self.refresh_dev_docker_logs();
    }

    pub(crate) fn refresh_dev_docker_logs(&mut self) {
        let Some(logs) = self.dev_docker_logs.as_ref() else {
            return;
        };
        let request = {
            self.dev_docker_logs_request = self.dev_docker_logs_request.wrapping_add(1);
            self.dev_docker_logs_request
        };
        let kind = logs.kind;
        let id = logs.id.clone();
        if let Some(logs) = self.dev_docker_logs.as_mut() {
            logs.loading = true;
            logs.error = None;
        }
        let state = self.state.clone();
        self.spawn(
            async move {
                match kind {
                    DevDockerKind::Container => {
                        crate::service::get_dev_container_logs(&state, id).await
                    }
                    DevDockerKind::Compose => {
                        crate::service::get_dev_compose_logs(&state, id).await
                    }
                    DevDockerKind::Site => {
                        Err("Nginx 站点请查看其容器或 Compose 项目的日志".into())
                    }
                }
            },
            move |app, result| {
                if request != app.dev_docker_logs_request {
                    return;
                }
                let Some(logs) = app.dev_docker_logs.as_mut() else {
                    return;
                };
                logs.loading = false;
                match result {
                    Ok(text) => {
                        logs.text = Some(text);
                        logs.error = None;
                    }
                    Err(error) => {
                        logs.error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn close_dev_docker_logs(&mut self) {
        self.dev_docker_logs = None;
        self.dev_docker_logs_request = self.dev_docker_logs_request.wrapping_add(1);
    }

    fn begin_dev_docker_operation(&mut self, key: String) -> bool {
        if self.dev_docker_operation.is_some() {
            self.toast_info("正在处理其他 Docker 操作", "请等待当前操作完成");
            return false;
        }
        self.dev_docker_operation = Some(key);
        true
    }

    pub(crate) fn start_dev_docker_container(&mut self, id: String) {
        if !self.begin_dev_docker_operation(format!("container-start:{id}")) {
            return;
        }
        let state = self.state.clone();
        let spawn_id = id.clone();
        self.spawn(
            async move {
                let result = crate::service::start_dev_container(&state, spawn_id).await;
                (id, result)
            },
            |app, (id, result)| {
                app.dev_docker_operation = None;
                match result {
                    Ok(snapshot) => {
                        app.toast_info("容器绑定", snapshot.message.clone());
                        app.refresh_dev_docker_state(false);
                        let _ = id;
                    }
                    Err(error) => {
                        app.refresh_dev_docker_state(false);
                        app.toast_error("启动容器失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn stop_dev_docker_container(&mut self, id: String) {
        if !self.begin_dev_docker_operation(format!("container-stop:{id}")) {
            return;
        }
        let state = self.state.clone();
        let spawn_id = id.clone();
        self.spawn(
            async move {
                let result = crate::service::stop_dev_container(&state, spawn_id).await;
                (id, result)
            },
            |app, (_id, result)| {
                app.dev_docker_operation = None;
                match result {
                    Ok(snapshot) => {
                        app.toast_info("容器绑定", snapshot.message);
                        app.refresh_dev_docker_state(false);
                    }
                    Err(error) => {
                        app.refresh_dev_docker_state(false);
                        app.toast_error("停止容器失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn start_dev_docker_compose(&mut self, id: String) {
        if !self.begin_dev_docker_operation(format!("compose-start:{id}")) {
            return;
        }
        let state = self.state.clone();
        let spawn_id = id.clone();
        self.spawn(
            async move {
                let result = crate::service::start_dev_compose(&state, spawn_id, false).await;
                (id, result)
            },
            |app, (id, result)| {
                app.dev_docker_operation = None;
                app.apply_compose_start_outcome(id, result);
            },
        );
    }

    fn apply_compose_start_outcome(
        &mut self,
        id: String,
        result: Result<ComposeStartOutcome, String>,
    ) {
        match result {
            Ok(ComposeStartOutcome::Started(snapshot)) => {
                self.refresh_dev_docker_state(false);
                self.toast_success("Compose", snapshot.message);
            }
            Ok(ComposeStartOutcome::NeedsConfirmation(plan)) => {
                self.dev_docker_compose_confirm = Some(DevComposeConfirmState {
                    target: ComposeConfirmTarget::Compose(id),
                    title: "确认启动 Compose 项目".into(),
                    plan,
                });
            }
            Err(error) => {
                self.refresh_dev_docker_state(false);
                self.toast_error("启动 Compose 失败", error);
            }
        }
    }

    pub(crate) fn stop_dev_docker_compose(&mut self, id: String) {
        if !self.begin_dev_docker_operation(format!("compose-stop:{id}")) {
            return;
        }
        let state = self.state.clone();
        let spawn_id = id.clone();
        self.spawn(
            async move {
                let result = crate::service::stop_dev_compose(&state, spawn_id).await;
                (id, result)
            },
            |app, (_id, result)| {
                app.dev_docker_operation = None;
                match result {
                    Ok(snapshot) => {
                        app.toast_info("Compose", snapshot.message);
                        app.refresh_dev_docker_state(false);
                    }
                    Err(error) => {
                        app.refresh_dev_docker_state(false);
                        app.toast_error("停止 Compose 失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn start_dev_docker_nginx_site(&mut self, id: String) {
        if !self.begin_dev_docker_operation(format!("site-start:{id}")) {
            return;
        }
        let state = self.state.clone();
        let spawn_id = id.clone();
        self.spawn(
            async move {
                let result = crate::service::start_dev_nginx_site(&state, spawn_id, false).await;
                (id, result)
            },
            |app, (id, result)| {
                app.dev_docker_operation = None;
                app.apply_site_start_outcome(id, result);
            },
        );
    }

    fn apply_site_start_outcome(&mut self, id: String, result: Result<SiteStartOutcome, String>) {
        match result {
            Ok(SiteStartOutcome::Started(snapshot)) => {
                self.refresh_dev_docker_state(false);
                if snapshot.ready {
                    self.toast_success("Nginx 站点已就绪", snapshot.message);
                } else if snapshot.active {
                    self.toast_info("Nginx 站点已启动但未就绪", snapshot.message);
                } else {
                    self.toast_error("Nginx 站点未能启动", snapshot.message);
                }
            }
            Ok(SiteStartOutcome::NeedsComposeConfirmation { plan }) => {
                self.dev_docker_compose_confirm = Some(DevComposeConfirmState {
                    target: ComposeConfirmTarget::Site(id),
                    title: "确认启动 Compose 站点".into(),
                    plan,
                });
            }
            Err(error) => {
                self.refresh_dev_docker_state(false);
                self.toast_error("启动 Nginx 站点失败", error);
            }
        }
    }

    pub(crate) fn confirm_dev_docker_compose_start(&mut self) {
        let Some(confirm) = self.dev_docker_compose_confirm.take() else {
            return;
        };
        match confirm.target.clone() {
            ComposeConfirmTarget::Compose(id) => {
                if !self.begin_dev_docker_operation(format!("compose-start:{id}")) {
                    self.dev_docker_compose_confirm = Some(confirm);
                    return;
                }
                let state = self.state.clone();
                let spawn_id = id.clone();
                self.spawn(
                    async move {
                        let result =
                            crate::service::start_dev_compose(&state, spawn_id, true).await;
                        (id, result)
                    },
                    |app, (id, result)| {
                        app.dev_docker_operation = None;
                        let _ = id;
                        match result {
                            Ok(ComposeStartOutcome::Started(snapshot)) => {
                                app.refresh_dev_docker_state(false);
                                app.toast_success("Compose", snapshot.message);
                            }
                            Ok(ComposeStartOutcome::NeedsConfirmation(_)) => {
                                app.refresh_dev_docker_state(false);
                            }
                            Err(error) => {
                                app.refresh_dev_docker_state(false);
                                app.toast_error("启动 Compose 失败", error);
                            }
                        }
                    },
                );
            }
            ComposeConfirmTarget::Site(id) => {
                if !self.begin_dev_docker_operation(format!("site-start:{id}")) {
                    self.dev_docker_compose_confirm = Some(confirm);
                    return;
                }
                let state = self.state.clone();
                let spawn_id = id.clone();
                self.spawn(
                    async move {
                        let result =
                            crate::service::start_dev_nginx_site(&state, spawn_id, true).await;
                        (id, result)
                    },
                    |app, (id, result)| {
                        app.dev_docker_operation = None;
                        app.apply_site_start_outcome(id, result);
                    },
                );
            }
        }
    }

    pub(crate) fn cancel_dev_docker_compose_confirm(&mut self) {
        self.dev_docker_compose_confirm = None;
    }

    pub(crate) fn stop_dev_docker_nginx_site(&mut self, id: String) {
        if !self.begin_dev_docker_operation(format!("site-stop:{id}")) {
            return;
        }
        let state = self.state.clone();
        let spawn_id = id.clone();
        self.spawn(
            async move {
                let result = crate::service::stop_dev_nginx_site(&state, spawn_id).await;
                (id, result)
            },
            |app, (_id, result)| {
                app.dev_docker_operation = None;
                match result {
                    Ok(snapshot) => {
                        app.toast_info("Nginx 站点", snapshot.message);
                        app.refresh_dev_docker_state(false);
                    }
                    Err(error) => {
                        app.refresh_dev_docker_state(false);
                        app.toast_error("停止 Nginx 站点失败", error);
                    }
                }
            },
        );
    }

    pub(crate) fn check_dev_docker_nginx_site(&mut self, id: String) {
        if !self.begin_dev_docker_operation(format!("site-check:{id}")) {
            return;
        }
        let state = self.state.clone();
        let spawn_id = id.clone();
        self.spawn(
            async move {
                let result = crate::service::check_dev_nginx_site(&state, spawn_id).await;
                (id, result)
            },
            |app, (_id, result)| {
                app.dev_docker_operation = None;
                match result {
                    Ok(snapshot) => {
                        app.refresh_dev_docker_state(false);
                        if snapshot.ready {
                            app.toast_success("站点检查通过", snapshot.message);
                        } else {
                            app.toast_info("站点检查未通过", snapshot.message);
                        }
                    }
                    Err(error) => {
                        app.refresh_dev_docker_state(false);
                        app.toast_error("检查 Nginx 站点失败", error);
                    }
                }
            },
        );
    }

    // ---- Project and environment dialogs ----

    pub(crate) fn open_add_project(&mut self) {
        self.project_form = Some(ProjectForm::new(None));
    }

    pub(crate) fn open_edit_project(&mut self) {
        if let Some(project) = self.current_project().cloned() {
            self.project_form = Some(ProjectForm::new(Some(&project)));
        }
    }

    pub(crate) fn save_project(&mut self, form: ProjectForm) {
        let project = match form.validate(&self.projects) {
            Ok(project) => project,
            Err(error) => {
                if let Some(current) = self.project_form.as_mut() {
                    current.error = Some(error);
                }
                return;
            }
        };
        let editing = form.original.is_some();
        if let Some(current) = self.project_form.as_mut() {
            current.saving = true;
            current.error = None;
        }
        self.submit_project(editing, project, None);
    }

    fn submit_project(&mut self, editing: bool, project: Project, token: Option<String>) {
        let had_token = token.is_some();
        let name = project.name.clone();
        if let Some(form) = self.project_form.as_mut() {
            form.saving = true;
            form.error = None;
        }
        let state = self.state.clone();
        let task_project = project.clone();
        let retry_project = project.clone();
        let task_name = name.clone();
        self.spawn(
            async move {
                if editing {
                    crate::service::update_project(&state, task_name, task_project, token)
                        .await
                        .map(|_| ())
                } else {
                    crate::service::create_project(&state, task_project, token)
                        .await
                        .map(|_| ())
                }
            },
            move |app, result| match result {
                Ok(()) => {
                    app.project_form = None;
                    app.close_project_dialog = true;
                    app.project_delete_confirming = false;
                    app.toast_success(
                        "成功",
                        if editing {
                            "项目已更新"
                        } else {
                            "项目已创建"
                        },
                    );
                    if !editing {
                        app.selected_project = Some(name.clone());
                        app.view = View::Project;
                        app.save_ui_state();
                    }
                    app.refresh_projects();
                    app.refresh_caddy_status();
                }
                Err(error) => {
                    if let Some(form) = app.project_form.as_mut() {
                        form.saving = false;
                    }
                    let retry_project = retry_project.clone();
                    let retry: RetryAction = Box::new(move |app, token| {
                        app.submit_project(editing, retry_project.clone(), token);
                    });
                    match app.handle_mutation_failure(error.clone(), had_token, retry) {
                        Ok(()) => {}
                        Err(error) => {
                            if let Some(form) = app.project_form.as_mut() {
                                form.error = Some(error);
                            }
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn delete_project(&mut self) {
        let Some(form) = self.project_form.as_ref() else {
            return;
        };
        let Some(original) = form.original.clone() else {
            return;
        };
        if self.project_delete_confirming {
            return;
        }
        self.project_delete_confirming = true;
        self.submit_delete_project(original.name, None);
    }

    fn submit_delete_project(&mut self, name: String, token: Option<String>) {
        let had_token = token.is_some();
        if let Some(form) = self.project_form.as_mut() {
            form.saving = true;
        }
        let state = self.state.clone();
        let retry_name = name.clone();
        self.spawn(
            async move { crate::service::delete_project(&state, name, token).await },
            move |app, result| {
                app.project_delete_confirming = false;
                match result {
                    Ok(()) => {
                        app.project_form = None;
                        app.close_project_dialog = true;
                        if app.selected_project.as_deref() == Some(retry_name.as_str()) {
                            app.selected_project = None;
                            app.view = View::Overview;
                        }
                        app.toast_success("成功", "项目已删除");
                        app.refresh_projects();
                        app.refresh_caddy_status();
                    }
                    Err(error) => {
                        if let Some(form) = app.project_form.as_mut() {
                            form.saving = false;
                        }
                        let name_for_retry = retry_name.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.submit_delete_project(name_for_retry.clone(), token);
                        });
                        match app.handle_mutation_failure(error, had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                if let Some(form) = app.project_form.as_mut() {
                                    form.error = Some(error.clone());
                                }
                                app.toast_error("删除失败", error);
                            }
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn open_add_env(&mut self) {
        let Some(project) = self.current_project().cloned() else {
            return;
        };
        self.env_form = Some(EnvironmentForm::new(&project.name, None, None, None));
    }

    pub(crate) fn open_edit_env(&mut self, name: &str) {
        let Some(project) = self.current_project().cloned() else {
            return;
        };
        let environment = project.environments.get(name).cloned();
        self.env_form = Some(EnvironmentForm::new(
            &project.name,
            Some(name),
            environment.as_ref(),
            None,
        ));
    }

    pub(crate) fn open_duplicate_env(&mut self, source: &str) {
        let Some(project) = self.current_project().cloned() else {
            return;
        };
        let Some(environment) = project.environments.get(source).cloned() else {
            return;
        };
        let base = format!("{source}-copy");
        let mut suggested = base.clone();
        let mut suffix = 2;
        while project.environments.contains_key(&suggested) {
            suggested = format!("{base}-{suffix}");
            suffix += 1;
        }
        self.env_form = Some(EnvironmentForm::new(
            &project.name,
            None,
            None,
            Some((source, &suggested, &environment)),
        ));
    }

    pub(crate) fn save_environment(&mut self, mut form: EnvironmentForm) {
        let environment = match form.compose() {
            Ok(environment) => environment,
            Err(error) => {
                form.error = Some(error);
                self.env_form = Some(form);
                return;
            }
        };
        if let Some(project) = self.current_project() {
            if !form.editing() && project.environments.contains_key(form.name.trim()) {
                form.error = Some(format!(
                    "环境「{}」已存在，请使用其他名称",
                    form.name.trim()
                ));
                self.env_form = Some(form);
                return;
            }
        }
        form.saving = true;
        form.error = None;
        let editing_name = form.original_name.clone();
        let project = form.project.clone();
        let env_name = form.name.trim().to_string();
        self.env_form = Some(form);
        self.submit_environment(project, editing_name, env_name, environment, None);
    }

    fn submit_environment(
        &mut self,
        project: String,
        editing_name: Option<String>,
        env_name: String,
        environment: Environment,
        token: Option<String>,
    ) {
        let had_token = token.is_some();
        let editing = editing_name.is_some();
        let name = editing_name.unwrap_or(env_name);
        if let Some(form) = self.env_form.as_mut() {
            form.saving = true;
            form.error = None;
        }
        let state = self.state.clone();
        let retry_project = project.clone();
        let retry_editing = if editing { Some(name.clone()) } else { None };
        let retry_name = name.clone();
        let retry_env = environment.clone();
        self.spawn(
            async move {
                if editing {
                    crate::service::update_environment(&state, project, name, environment, token)
                        .await
                } else {
                    crate::service::create_environment(&state, project, name, environment, token)
                        .await
                }
            },
            move |app, result| match result {
                Ok(()) => {
                    app.env_form = None;
                    app.close_env_dialog = true;
                    app.env_delete_confirming = false;
                    app.toast_success(
                        "成功",
                        if editing {
                            "环境已更新"
                        } else {
                            "环境已添加"
                        },
                    );
                    app.refresh_projects();
                    app.refresh_caddy_status();
                    app.refresh_health();
                }
                Err(error) => {
                    if let Some(form) = app.env_form.as_mut() {
                        form.saving = false;
                    }
                    let retry_project = retry_project.clone();
                    let retry_editing = retry_editing.clone();
                    let retry_name = retry_name.clone();
                    let retry_env = retry_env.clone();
                    let retry: RetryAction = Box::new(move |app, token| {
                        app.submit_environment(
                            retry_project.clone(),
                            retry_editing.clone(),
                            if retry_editing.is_some() {
                                String::new()
                            } else {
                                retry_name.clone()
                            },
                            retry_env.clone(),
                            token,
                        );
                    });
                    match app.handle_mutation_failure(error.clone(), had_token, retry) {
                        Ok(()) => {}
                        Err(error) => {
                            if let Some(form) = app.env_form.as_mut() {
                                form.error = Some(error.clone());
                            }
                            app.toast_error("保存环境失败", error);
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn delete_environment(&mut self) {
        let Some(form) = self.env_form.as_ref() else {
            return;
        };
        let project = form.project.clone();
        let name = form.name.trim().to_string();
        if self.env_delete_confirming {
            return;
        }
        self.env_delete_confirming = true;
        self.submit_delete_environment(project, name, None);
    }

    fn submit_delete_environment(&mut self, project: String, name: String, token: Option<String>) {
        let had_token = token.is_some();
        let state = self.state.clone();
        let retry_project = project.clone();
        let retry_name = name.clone();
        self.spawn(
            async move { crate::service::delete_environment(&state, project, name, token).await },
            move |app, result| {
                app.env_delete_confirming = false;
                match result {
                    Ok(()) => {
                        app.env_form = None;
                        app.close_env_dialog = true;
                        app.toast_success("成功", "环境已删除");
                        app.refresh_projects();
                        app.refresh_caddy_status();
                        app.refresh_health();
                    }
                    Err(error) => {
                        if let Some(form) = app.env_form.as_mut() {
                            form.saving = false;
                        }
                        let retry_project = retry_project.clone();
                        let retry_name = retry_name.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.submit_delete_environment(
                                retry_project.clone(),
                                retry_name.clone(),
                                token,
                            );
                        });
                        match app.handle_mutation_failure(error.clone(), had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                if let Some(form) = app.env_form.as_mut() {
                                    form.error = Some(error.clone());
                                }
                                app.toast_error("删除环境失败", error);
                            }
                        }
                    }
                }
            },
        );
    }

    // ---- Project actions ----

    pub(crate) fn request_delete_env_from_card(&mut self, project: &str, name: &str) {
        if self.pending_env_delete_busy {
            return;
        }
        self.pending_env_delete = Some((project.to_string(), name.to_string()));
    }

    pub(crate) fn cancel_delete_env_from_card(&mut self) {
        if self.pending_env_delete_busy {
            return;
        }
        self.pending_env_delete = None;
    }

    pub(crate) fn confirm_delete_env_from_card(&mut self) {
        if self.pending_env_delete_busy {
            return;
        }
        let Some((project, name)) = self.pending_env_delete.clone() else {
            return;
        };
        self.pending_env_delete_busy = true;
        self.submit_delete_env_from_card(project, name, None);
    }

    fn submit_delete_env_from_card(
        &mut self,
        project: String,
        name: String,
        token: Option<String>,
    ) {
        let had_token = token.is_some();
        let state = self.state.clone();
        let retry_project = project.clone();
        let retry_name = name.clone();
        self.spawn(
            async move { crate::service::delete_environment(&state, project, name, token).await },
            move |app, result| {
                app.pending_env_delete_busy = false;
                match result {
                    Ok(()) => {
                        app.pending_env_delete = None;
                        app.toast_success("成功", "环境已删除");
                        app.refresh_projects();
                        app.refresh_caddy_status();
                        app.refresh_health();
                    }
                    Err(error) => {
                        let retry_project = retry_project.clone();
                        let retry_name = retry_name.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.pending_env_delete_busy = true;
                            app.submit_delete_env_from_card(
                                retry_project.clone(),
                                retry_name.clone(),
                                token,
                            );
                        });
                        match app.handle_mutation_failure(error.clone(), had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                app.pending_env_delete = None;
                                app.toast_error("删除环境失败", error);
                            }
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn set_project_enabled(&mut self, name: String, enabled: bool) {
        if self.changing_project.is_some() {
            return;
        }
        self.changing_project = Some(name.clone());
        self.invalidate_routes();
        self.submit_project_enabled(name, enabled, None);
    }

    fn submit_project_enabled(&mut self, name: String, enabled: bool, token: Option<String>) {
        let had_token = token.is_some();
        let state = self.state.clone();
        let retry_name = name.clone();
        self.spawn(
            async move { crate::service::set_project_enabled(&state, name, enabled, token).await },
            move |app, result| {
                app.changing_project = None;
                match result {
                    Ok(activation) => {
                        app.toast_success(
                            if enabled {
                                "项目已启用"
                            } else {
                                "项目已停用"
                            },
                            if activation.applied {
                                if enabled {
                                    "代理入口已启用".to_string()
                                } else {
                                    "代理入口已停用，配置已保留".to_string()
                                }
                            } else {
                                "启停设置已保存，下次启动 Caddy 引擎时生效".to_string()
                            },
                        );
                        app.refresh_projects();
                        app.refresh_health();
                        app.refresh_caddy_status();
                    }
                    Err(error) => {
                        let retry_name = retry_name.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.changing_project = Some(retry_name.clone());
                            app.invalidate_routes();
                            app.submit_project_enabled(retry_name.clone(), enabled, token);
                        });
                        match app.handle_mutation_failure(error.clone(), had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                app.toast_error("操作失败", error);
                            }
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn toggle_pinned(&mut self) {
        let Some(project) = self.current_project().cloned() else {
            return;
        };
        if self.changing_project.is_some() {
            return;
        }
        let mut updated = project.clone();
        updated.pinned = !project.pinned;
        let name = project.name.clone();
        self.changing_project = Some(name.clone());
        self.submit_update_project(name, updated, None);
    }

    fn submit_update_project(&mut self, name: String, project: Project, token: Option<String>) {
        let had_token = token.is_some();
        let state = self.state.clone();
        let retry_name = name.clone();
        let retry_project = project.clone();
        self.spawn(
            async move { crate::service::update_project(&state, name, project, token).await },
            move |app, result| {
                app.changing_project = None;
                match result {
                    Ok(_) => {
                        app.toast_success("成功", "项目已更新");
                        app.refresh_projects();
                        app.refresh_caddy_status();
                    }
                    Err(error) => {
                        let retry_name = retry_name.clone();
                        let retry_project = retry_project.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.changing_project = Some(retry_name.clone());
                            app.submit_update_project(
                                retry_name.clone(),
                                retry_project.clone(),
                                token,
                            );
                        });
                        match app.handle_mutation_failure(error.clone(), had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                app.toast_error("更新失败", error);
                            }
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn restart_proxy(&mut self) {
        if self.restarting_proxy {
            return;
        }
        self.restarting_proxy = true;
        self.invalidate_routes();
        self.submit_restart_proxy(None);
    }

    fn submit_restart_proxy(&mut self, token: Option<String>) {
        let had_token = token.is_some();
        let state = self.state.clone();
        self.spawn(
            async move { crate::service::restart_proxy(&state, token).await },
            move |app, result| {
                app.restarting_proxy = false;
                match result {
                    Ok(()) => {
                        app.toast_success("已提交重载", "正在重新核实管理接口中的转发路由");
                        app.refresh_projects();
                        app.refresh_routes();
                    }
                    Err(error) => {
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.restarting_proxy = true;
                            app.invalidate_routes();
                            app.submit_restart_proxy(token);
                        });
                        match app.handle_mutation_failure(error, had_token, retry) {
                            Ok(()) => {}
                            Err(error) => app.toast_error("重载失败", error),
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn caddy_action(&mut self, action: CaddyAction) {
        if self.caddy_action.is_some() {
            return;
        }
        self.caddy_action = Some(action);
        self.invalidate_routes();
        let state = self.state.clone();
        self.spawn(
            async move {
                match action {
                    CaddyAction::Start => crate::service::start_caddy(&state).await,
                    CaddyAction::Stop => crate::service::stop_caddy(&state).await,
                    CaddyAction::Restart => crate::service::restart_caddy(&state).await,
                }
            },
            move |app, result| {
                app.caddy_action = None;
                match result {
                    Ok(()) => {
                        app.refresh_caddy_status();
                        app.refresh_projects();
                        app.refresh_health();
                    }
                    Err(error) => app.toast_error("服务操作失败", error),
                }
            },
        );
    }

    // ---- Switching environments ----

    pub(crate) fn request_switch(&mut self, project_name: &str, environment_name: &str) {
        let Some(project) = self
            .projects
            .iter()
            .find(|project| project.name == project_name)
        else {
            self.toast_error("切换失败", "项目或环境不存在");
            return;
        };
        let Some(environment) = project.environments.get(environment_name) else {
            self.toast_error("切换失败", "项目或环境不存在");
            return;
        };
        if !self.is_caddy_active() || !self.status_known() {
            self.toast_error(
                "暂时无法切换",
                if !self.status_known() {
                    "正在确认引擎状态，请稍候"
                } else {
                    "请先启动 Caddy 引擎再切换环境"
                },
            );
            return;
        }
        if environment.protected {
            self.protected_switch = Some(ProtectedSwitchPreview {
                project: project_name.to_string(),
                environment: environment_name.to_string(),
                from: project.current.clone(),
                to: environment_name.to_string(),
                addr: environment.addr.clone(),
            });
            return;
        }
        self.perform_switch(
            project_name.to_string(),
            environment_name.to_string(),
            None,
            None,
        );
    }

    pub(crate) fn confirm_protected_switch(&mut self) {
        let Some(preview) = self.protected_switch.clone() else {
            return;
        };
        if self.protected_confirming {
            return;
        }
        self.protected_confirming = true;
        self.perform_switch(
            preview.project,
            preview.environment,
            Some(preview.addr),
            None,
        );
    }

    pub(crate) fn cancel_protected_switch(&mut self) {
        if self.protected_confirming {
            return;
        }
        self.protected_switch = None;
    }

    fn perform_switch(
        &mut self,
        project: String,
        environment: String,
        confirmed_addr: Option<String>,
        token: Option<String>,
    ) {
        let had_token = token.is_some();
        self.switching_env = Some((project.clone(), environment.clone()));
        self.invalidate_routes();
        let state = self.state.clone();
        let retry_project = project.clone();
        let retry_environment = environment.clone();
        let retry_addr = confirmed_addr.clone();
        self.spawn(
            async move {
                crate::service::switch_environment(
                    &state,
                    project,
                    environment,
                    confirmed_addr,
                    token,
                )
                .await
            },
            move |app, result| {
                app.switching_env = None;
                match result {
                    Ok(outcome) => {
                        app.protected_confirming = false;
                        app.protected_switch = None;
                        app.close_protected_dialog = true;
                        let enabled = app
                            .projects
                            .iter()
                            .find(|project| project.name == outcome.project)
                            .map(|project| project.enabled)
                            .unwrap_or(true);
                        if let Some(project) = app
                            .projects
                            .iter_mut()
                            .find(|project| project.name == outcome.project)
                        {
                            project.current = outcome.to.clone();
                        }
                        let title = if enabled {
                            "环境已切换"
                        } else {
                            "环境已选择"
                        };
                        let description = if outcome.applied {
                            if enabled {
                                format!("已选择 {}，正在重新核实实际转发路由", outcome.to)
                            } else {
                                format!("已选择 {}，启用项目后生效", outcome.to)
                            }
                        } else {
                            format!("已保存 {} 的选择，启动引擎后生效", outcome.to)
                        };
                        app.toast_success(title, description);
                        app.refresh_projects();
                        app.refresh_routes();
                        app.refresh_history();
                        app.refresh_health();
                    }
                    Err(error) => {
                        app.protected_confirming = false;
                        if let Some(preview) = protected_switch_preview(&error) {
                            app.protected_switch = Some(preview);
                            return;
                        }
                        let retry_project = retry_project.clone();
                        let retry_environment = retry_environment.clone();
                        let retry_addr = retry_addr.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.perform_switch(
                                retry_project.clone(),
                                retry_environment.clone(),
                                retry_addr.clone(),
                                token,
                            );
                        });
                        match app.handle_mutation_failure(error, had_token, retry) {
                            Ok(()) => {}
                            Err(error) => app.toast_error("切换失败", error),
                        }
                    }
                }
            },
        );
    }

    // ---- Settings dialog ----

    pub(crate) fn open_settings(&mut self) {
        self.settings_form = None;
        self.settings_loading = true;
        self.settings_error = None;
        let state = self.state.clone();
        let projects = self.projects.clone();
        self.spawn(
            async move {
                let view = crate::settings::get_app_settings(&state).await?;
                let backups = crate::settings::list_backups(&state).await?;
                Ok::<_, String>((view, backups, projects))
            },
            |app, result| {
                app.settings_loading = false;
                match result {
                    Ok((view, backups, projects)) => {
                        app.settings = view.settings.clone();
                        app.settings_form = Some(SettingsForm::new(
                            view,
                            &app.state.paths,
                            backups,
                            &projects,
                        ));
                    }
                    Err(error) => app.settings_error = Some(error),
                }
            },
        );
    }

    pub(crate) fn submit_settings(
        &mut self,
        admin: String,
        settings: AppSettings,
        token: Option<String>,
    ) {
        let had_token = token.is_some();
        if let Some(form) = self.settings_form.as_mut() {
            form.saving = true;
            form.error = None;
        }
        let state = self.state.clone();
        let retry_admin = admin.clone();
        let retry_settings = settings.clone();
        self.spawn(
            async move { crate::settings::update_app_settings(&state, admin, settings, token).await },
            move |app, result| {
                match result {
                    Ok(applied) => {
                        app.after_settings_saved(applied);
                    }
                    Err(error) => {
                        if let Some(form) = app.settings_form.as_mut() {
                            form.saving = false;
                        }
                        let retry_admin = retry_admin.clone();
                        let retry_settings = retry_settings.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.submit_settings(
                                retry_admin.clone(),
                                retry_settings.clone(),
                                token,
                            );
                        });
                        match app.handle_mutation_failure(error.clone(), had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                if let Some(form) = app.settings_form.as_mut() {
                                    form.error = Some(error.clone());
                                }
                            }
                        }
                    }
                }
            },
        );
    }

    fn after_settings_saved(&mut self, applied: bool) {
        if let Some(form) = self.settings_form.as_mut() {
            form.saving = false;
        }
        self.toast_success(
            "设置已保存",
            if applied {
                "代理参数已应用；启动相关设置将在下次启动时使用"
            } else {
                "仅本地设置已更新，未改动运行配置；其余参数将在下次启动 Caddy 时生效"
            },
        );
        self.refresh_settings();
        self.refresh_projects();
        self.refresh_health();
        self.refresh_routes();
        self.reload_settings_form();
    }

    fn reload_settings_form(&mut self) {
        let state = self.state.clone();
        let projects = self.projects.clone();
        self.spawn(
            async move {
                let view = crate::settings::get_app_settings(&state).await?;
                let backups = crate::settings::list_backups(&state).await?;
                Ok::<_, String>((view, backups, projects))
            },
            |app, result| {
                if let Ok((view, backups, projects)) = result {
                    app.settings = view.settings.clone();
                    app.settings_form = Some(SettingsForm::new(
                        view,
                        &app.state.paths,
                        backups,
                        &projects,
                    ));
                }
            },
        );
    }

    pub(crate) fn refresh_backups(&mut self) {
        let state = self.state.clone();
        self.spawn(
            async move { crate::settings::list_backups(&state).await },
            |app, result| {
                if let Ok(backups) = result {
                    if let Some(form) = app.settings_form.as_mut() {
                        form.backups = backups;
                    }
                } else if let Err(error) = result {
                    if let Some(form) = app.settings_form.as_mut() {
                        form.data_error = Some(error);
                    }
                }
            },
        );
    }

    pub(crate) fn export_projects(&mut self, project: Option<String>) {
        if let Some(form) = self.settings_form.as_mut() {
            form.busy = true;
            form.data_error = None;
            form.data_notice = None;
        }
        let state = self.state.clone();
        self.spawn(
            async move { crate::settings::export_projects(&state, project).await },
            |app, result| {
                if let Some(form) = app.settings_form.as_mut() {
                    form.busy = false;
                    match result {
                        Ok(path) => form.data_notice = Some(format!("已导出到下载目录：{path}")),
                        Err(error) => form.data_error = Some(error),
                    }
                }
            },
        );
    }

    pub(crate) fn create_backup(&mut self) {
        if let Some(form) = self.settings_form.as_mut() {
            form.busy = true;
            form.data_error = None;
            form.data_notice = None;
        }
        let state = self.state.clone();
        self.spawn(
            async move { crate::settings::create_backup(&state).await },
            |app, result| {
                if let Some(form) = app.settings_form.as_mut() {
                    form.busy = false;
                    match result {
                        Ok(_) => form.data_notice = Some("当前配置已备份".into()),
                        Err(error) => form.data_error = Some(error),
                    }
                }
                app.refresh_backups();
            },
        );
    }

    pub(crate) fn preview_import(&mut self, path: PathBuf) {
        let Some(form) = self.settings_form.as_mut() else {
            return;
        };
        form.busy = true;
        form.data_error = None;
        form.data_notice = None;
        let state = self.state.clone();
        self.spawn(
            async move {
                let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
                if metadata.len() > 10 * 1024 * 1024 {
                    return Err("配置文件不能超过 10 MB".to_string());
                }
                let data = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
                let preview = crate::settings::preview_import(&state, data.clone()).await?;
                let filename = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "config.json".into());
                Ok::<_, String>((data, preview, filename))
            },
            |app, result| {
                if let Some(form) = app.settings_form.as_mut() {
                    form.busy = false;
                    match result {
                        Ok((data, preview, filename)) => {
                            form.pending_import = Some((data, preview, filename));
                            form.replace_all = false;
                        }
                        Err(error) => form.data_error = Some(error),
                    }
                }
            },
        );
    }

    pub(crate) fn confirm_import(&mut self, data: String, replace_all: bool) {
        self.submit_import(data, replace_all, None);
    }

    fn submit_import(&mut self, data: String, replace_all: bool, token: Option<String>) {
        let had_token = token.is_some();
        if let Some(form) = self.settings_form.as_mut() {
            form.busy = true;
            form.data_error = None;
            form.data_notice = None;
        }
        let state = self.state.clone();
        let retry_data = data.clone();
        self.spawn(
            async move { crate::settings::import_projects(&state, data, replace_all, token).await },
            move |app, result| {
                if let Some(form) = app.settings_form.as_mut() {
                    form.busy = false;
                }
                match result {
                    Ok(()) => {
                        if let Some(form) = app.settings_form.as_mut() {
                            form.pending_import = None;
                            form.data_notice = Some("项目配置已导入".into());
                        }
                        app.after_data_change();
                    }
                    Err(error) => {
                        let retry_data = retry_data.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.submit_import(retry_data.clone(), replace_all, token);
                        });
                        match app.handle_mutation_failure(error.clone(), had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                if let Some(form) = app.settings_form.as_mut() {
                                    form.data_error = Some(error);
                                }
                            }
                        }
                    }
                }
            },
        );
    }

    pub(crate) fn restore_backup(&mut self, id: String, include_settings: bool) {
        self.submit_restore_backup(id, include_settings, None);
    }

    fn submit_restore_backup(&mut self, id: String, include_settings: bool, token: Option<String>) {
        let had_token = token.is_some();
        if let Some(form) = self.settings_form.as_mut() {
            form.busy = true;
            form.data_error = None;
            form.data_notice = None;
        }
        let state = self.state.clone();
        let retry_id = id.clone();
        self.spawn(
            async move {
                crate::settings::restore_backup(&state, id, include_settings, token).await
            },
            move |app, result| {
                if let Some(form) = app.settings_form.as_mut() {
                    form.busy = false;
                }
                match result {
                    Ok(()) => {
                        if let Some(form) = app.settings_form.as_mut() {
                            form.data_notice = Some("配置已恢复".into());
                            form.restore_confirm = None;
                        }
                        app.after_data_change();
                    }
                    Err(error) => {
                        let retry_id = retry_id.clone();
                        let retry: RetryAction = Box::new(move |app, token| {
                            app.submit_restore_backup(retry_id.clone(), include_settings, token);
                        });
                        match app.handle_mutation_failure(error.clone(), had_token, retry) {
                            Ok(()) => {}
                            Err(error) => {
                                if let Some(form) = app.settings_form.as_mut() {
                                    form.data_error = Some(error);
                                }
                            }
                        }
                    }
                }
            },
        );
    }

    fn after_data_change(&mut self) {
        self.refresh_projects();
        self.refresh_health();
        self.refresh_settings();
        self.refresh_routes();
        self.refresh_backups();
        self.reload_settings_form();
    }

    // ---- Updater ----

    pub(crate) fn refresh_updater_status(&mut self) {
        self.spawn(
            async move { crate::updater::get_updater_status() },
            |app, status| {
                app.update.status = Some(status);
            },
        );
    }

    pub(crate) fn trigger_update_check(&mut self, notify: bool) {
        if !self.update.auto_check && notify {
            return;
        }
        if self
            .update
            .status
            .as_ref()
            .is_some_and(|status| !status.check_supported)
        {
            return;
        }
        self.check_update(notify);
    }

    pub(crate) fn check_update(&mut self, notify: bool) {
        if matches!(
            self.update.phase,
            UpdatePhase::Checking
                | UpdatePhase::Downloading
                | UpdatePhase::Downloaded
                | UpdatePhase::Installing
        ) {
            return;
        }
        self.update.phase = UpdatePhase::Checking;
        self.update.error = None;
        let state = self.state.clone();
        self.spawn(
            async move { crate::updater::check_app_update(&state.updater, &state).await },
            move |app, result| {
                app.update.last_checked = Some(Local::now().format("%Y-%m-%d %H:%M").to_string());
                match result {
                    Ok(Some(metadata)) => {
                        let version = metadata.version.clone();
                        app.update.release = Some(metadata);
                        app.update.phase = UpdatePhase::Available;
                        if notify && !app.update.dialog_open {
                            app.toast_info(
                                format!("发现新版本 v{version}"),
                                "可在侧栏“应用更新”查看更新内容并下载安装。",
                            );
                        }
                    }
                    Ok(None) => {
                        app.update.release = None;
                        app.update.phase = UpdatePhase::Latest;
                    }
                    Err(error) => {
                        app.update.error = Some(error);
                        app.update.phase = UpdatePhase::Error;
                    }
                }
            },
        );
    }

    pub(crate) fn download_update(&mut self) {
        if !self
            .update
            .status
            .as_ref()
            .is_some_and(|status| status.install_supported)
            || !matches!(
                self.update.phase,
                UpdatePhase::Available | UpdatePhase::Error
            )
        {
            return;
        }
        self.update.phase = UpdatePhase::Downloading;
        self.update.error = None;
        self.update.progress = DownloadProgress::default();
        let state = self.state.clone();
        let tx = self.callbacks_tx.clone();
        let waker = self.waker.clone();
        self.spawn(
            async move {
                let mut on_progress = move |progress: DownloadProgress| {
                    let _ = tx.send(Box::new(move |app: &mut DesktopApp| {
                        app.update.progress = progress;
                    }));
                    if let Some(waker) = &waker {
                        waker.wake();
                    }
                };
                crate::updater::download_app_update(&state.updater, &state, &mut on_progress).await
            },
            |app, result| match result {
                Ok(()) => {
                    app.update.phase = UpdatePhase::Downloaded;
                    if !app.update.dialog_open {
                        app.toast_success("更新已准备好", "签名校验通过，可在方便时安装并重启。");
                    }
                }
                Err(error) => {
                    app.update.phase = UpdatePhase::Available;
                    app.update.error = Some(error);
                }
            },
        );
    }

    pub(crate) fn install_update(&mut self) {
        if !matches!(self.update.phase, UpdatePhase::Downloaded) {
            return;
        }
        self.update.phase = UpdatePhase::Installing;
        self.update.error = None;
        self.update.confirm_install = false;
        let state = self.state.clone();
        self.spawn(
            async move { crate::updater::install_app_update(state.clone(), &state.updater).await },
            |app, result| match result {
                Ok(()) => {
                    app.quit_now = true;
                }
                Err(error) => {
                    app.update.phase = UpdatePhase::Downloaded;
                    app.update.error = Some(error);
                }
            },
        );
    }

    pub(crate) fn open_release_page(&mut self) {
        if let Err(error) = crate::updater::open_release_page() {
            self.update.error = Some(format!("无法打开发布页：{error}"));
        }
    }

    // ---- Startup and close behavior ----

    pub(crate) fn request_quit(&mut self) {
        if self.quit_in_progress {
            return;
        }
        self.quit_in_progress = true;
        let state = self.state.clone();
        self.spawn(
            async move { state.shutdown().await },
            |app, result| match result {
                Ok(()) => app.quit_now = true,
                Err(error) => {
                    app.quit_in_progress = false;
                    app.toast_error("暂时无法退出", error);
                }
            },
        );
        if let Some(waker) = &self.waker {
            waker.wake();
        }
    }

    // ---- Tray ----

    fn ensure_tray(&mut self) {
        if self.tray.is_some() || self.tray_failed {
            return;
        }
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let bytes: &[u8] = if cfg!(target_os = "macos") {
            include_bytes!("../assets/icons/tray-template.png")
        } else {
            include_bytes!("../assets/icons/32x32.png")
        };
        let Ok(icon) = cpui::Bitmap::from_png(bytes) else {
            self.tray_failed = true;
            return;
        };
        match Tray::new(crate::paths::APP_ID, &icon) {
            Ok(tray) => {
                tray.wake_with(waker);
                tray.set_tooltip(crate::paths::PRODUCT_NAME);
                self.tray = Some(tray);
                self.request_tray_refresh();
            }
            Err(error) => {
                self.tray_failed = true;
                tracing::warn!("No tray icon available: {error}");
            }
        }
    }

    pub(crate) fn request_tray_refresh(&mut self) {
        self.tray_refresh_pending = true;
        self.run_tray_refresh();
    }

    fn run_tray_refresh(&mut self) {
        if !self.tray_refresh_pending || self.tray_refresh_running || self.tray.is_none() {
            return;
        }
        self.tray_refresh_pending = false;
        self.tray_refresh_running = true;
        let state = self.state.clone();
        self.spawn(
            async move { crate::tray::build_menu(&state).await },
            |app, (menu, _)| {
                app.tray_refresh_running = false;
                if let Some(tray) = &app.tray {
                    tray.set_menu(&menu);
                }
                app.run_tray_refresh();
            },
        );
    }

    fn poll_tray(&mut self, app: &mut AppControl<'_>) {
        let Some(tray) = self.tray.as_ref() else {
            return;
        };
        let events: Vec<TrayEvent> = tray.events().collect();
        for event in events {
            match event {
                TrayEvent::Clicked => app.focus_window(Window::MAIN),
                TrayEvent::Menu(id) => match crate::tray::resolve_action(&self.state, &id) {
                    crate::tray::TrayAction::Show | crate::tray::TrayAction::Open => {
                        app.focus_window(Window::MAIN);
                    }
                    crate::tray::TrayAction::Quit => self.request_quit(),
                    crate::tray::TrayAction::Switch(target)
                    | crate::tray::TrayAction::Rollback(target) => {
                        let state = self.state.clone();
                        self.spawn(crate::tray::activate(state, target), |_, ()| {});
                    }
                    crate::tray::TrayAction::None => {}
                },
                _ => {}
            }
        }
    }

    // ---- Event handling ----

    pub(crate) fn handle_event(&mut self, event: AppEvent, log_batch: &mut Vec<LogEntry>) {
        match event {
            AppEvent::EnvironmentSwitched { .. } => {
                self.refresh_projects();
                self.refresh_routes();
                self.request_tray_refresh();
            }
            AppEvent::ProxyRestarted => {
                self.refresh_projects();
                self.refresh_routes();
                self.request_tray_refresh();
            }
            AppEvent::ConfigChanged => {
                self.refresh_projects();
                self.refresh_routes();
                self.refresh_settings();
                self.request_tray_refresh();
            }
            AppEvent::HealthUpdated(statuses) => self.apply_health(statuses),
            AppEvent::HealthChanged { .. } => {}
            AppEvent::LogCreated(entry) => log_batch.push(entry),
            AppEvent::LogsCleared(result) => self.logs.apply_clear(&result),
            AppEvent::CaddyStatusChanged => {
                self.refresh_routes();
                self.request_tray_refresh();
            }
            AppEvent::SwitchHistoryChanged => {
                self.refresh_history();
                self.request_tray_refresh();
            }
            AppEvent::TraySwitchRequested {
                project,
                environment,
                ..
            } => {
                self.show_window_requested = true;
                self.select_project(&project);
                self.request_switch(&project, &environment);
            }
            AppEvent::TraySwitchFailed { message, .. } => {
                self.show_window_requested = true;
                self.toast_error("托盘切换失败", message);
            }
            AppEvent::DevTaskChanged {
                project_id,
                task_id,
            } => {
                self.refresh_dev_runs();
                if self.dev_logs_open.as_ref() == Some(&(project_id, task_id)) {
                    self.refresh_dev_logs();
                }
            }
            AppEvent::DevLogsChanged => {
                if self.dev_logs_open.is_some() {
                    self.refresh_dev_logs();
                }
            }
            AppEvent::DevWorkspaceChanged => {
                self.refresh_dev_workspaces();
            }
            AppEvent::Tick => {
                self.refresh_caddy_status();
                self.sync_logs();
                self.request_tray_refresh();
            }
        }
    }

    pub(crate) fn update_prefs_appearance(
        &mut self,
        appearance: Appearance,
        ui: &mut cpui::Ui<'_>,
    ) {
        self.prefs.set_appearance(appearance);
        ui.set_appearance(appearance);
        self.save_prefs();
    }
}

impl App for DesktopApp {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        crate::ui::draw(self, ui);
    }

    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.waker.is_none() {
            let waker = app.waker();
            self.events.set_waker(waker.clone());
            self.waker = Some(waker);
            if !self.started {
                self.started = true;
                self.start();
            }
        }
        while let Ok(callback) = self.callbacks_rx.try_recv() {
            callback(self);
        }
        let mut log_batch = Vec::new();
        while let Ok(event) = self.events_rx.try_recv() {
            self.handle_event(event, &mut log_batch);
        }
        if !log_batch.is_empty() {
            self.logs.merge(log_batch, None);
        }
        self.ensure_tray();
        self.poll_tray(app);
        if app.reopened() {
            app.focus_window(Window::MAIN);
        }
        if self.hide_on_close_requested {
            self.hide_on_close_requested = false;
            app.hide_window(Window::MAIN);
        }
        if self.show_window_requested {
            self.show_window_requested = false;
            app.focus_window(Window::MAIN);
        }
        if self.quit_now {
            app.quit();
        }
    }

    fn close_requested(&mut self, _window: Window) -> bool {
        if self.settings.startup.close_action == "quit" {
            self.request_quit();
        } else {
            self.hide_on_close_requested = true;
            if let Some(waker) = &self.waker {
                waker.wake();
            }
        }
        false
    }
}
