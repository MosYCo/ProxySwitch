use crate::caddy::{Client as CaddyClient, Manager as CaddyManager};
use crate::events::EventHub;
use crate::health::HealthChecker;
use crate::logger::Logger;
use crate::paths::Paths;
use crate::store::Store;
use crate::switch_history::SwitchHistory;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

pub struct AppState {
    pub store: Arc<RwLock<Store>>,
    pub caddy_manager: Arc<RwLock<CaddyManager>>,
    pub caddy_client: Arc<CaddyClient>,
    pub health_checker: Arc<RwLock<HealthChecker>>,
    pub logger: Arc<Logger>,
    pub config_operation: Mutex<()>,
    pub pending_write: tokio::sync::Mutex<Option<crate::configuration::PendingWrite>>,
    pub stale_write: tokio::sync::Mutex<Option<crate::configuration::StaleWrite>>,
    pub switch_history: Arc<RwLock<SwitchHistory>>,
    pub dev_services: Mutex<crate::dev::DevStore>,
    pub dev_runtime: crate::dev_runtime::DevRuntime,
    pub dev_docker: crate::dev_docker::DockerRuntime,
    pub dev_scan_backend: Arc<dyn crate::dev_scan::DevScanBackend>,
    pub dev_scan_state: tokio::sync::Mutex<crate::dev_scan::DevScanStore>,
    pub dev_nginx: tokio::sync::Mutex<crate::dev_nginx::NginxRuntimeState>,
    pub dev_port_backend: Arc<dyn crate::dev_ports::DevPortBackend>,
    pub dev_workspaces: tokio::sync::Mutex<crate::dev_workspace::WorkspaceRuntimeState>,
    pub tray_menu: std::sync::Mutex<crate::tray::TrayMenuState>,
    pub tray_refresh: tokio::sync::Mutex<()>,
    pub events: EventHub,
    pub paths: Paths,
    pub updater: crate::updater::UpdateState,
}

impl AppState {
    /// Initializes the store, logger, Caddy manager and switch history. Must be
    /// called inside a Tokio runtime context.
    pub fn create(paths: Paths, events: EventHub) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(&paths.config_dir).ok();
        std::fs::create_dir_all(&paths.log_dir).ok();
        let config_path = paths.config_dir.join("config.json");

        let store = Store::new(config_path.to_str().unwrap())?;
        let caddy_admin = {
            let config = store.get_config();
            if config.caddy_admin.is_empty() {
                "localhost:2019".to_string()
            } else {
                config.caddy_admin.clone()
            }
        };

        let caddy_manager = CaddyManager::new(paths.config_dir.clone(), events.clone());
        let caddy_client = CaddyClient::new(&caddy_admin);
        let health_checker = HealthChecker::new(Duration::from_secs(30));

        let logger = Logger::new(paths.log_dir.to_str().unwrap())?;
        logger.configure(store.get_config().settings.logs.clone());
        logger.set_events(events.clone());
        logger.info(
            "system",
            &format!(
                "软件已启动 · v{} · 已载入 {} 个项目，其中 {} 个已启用",
                env!("CARGO_PKG_VERSION"),
                store.get_config().projects.len(),
                store
                    .get_config()
                    .projects
                    .values()
                    .filter(|project| project.enabled)
                    .count()
            ),
        );

        let (switch_history, history_warning) =
            SwitchHistory::load(paths.config_dir.join("switch-state.json"));
        if let Some(warning) = history_warning {
            logger.warn("system", &warning);
        }

        let dev_services = crate::dev::DevStore::open(paths.config_dir.join("dev-services.json"));
        if let Some(error) = dev_services.load_error() {
            logger.warn("system", &format!("开发服务配置未载入: {}", error));
        }
        let dev_runtime = crate::dev_runtime::DevRuntime::default_runtime(events.clone());
        let dev_docker = crate::dev_docker::DockerRuntime::default_runtime();

        Ok(Arc::new(Self {
            store: Arc::new(RwLock::new(store)),
            caddy_manager: Arc::new(RwLock::new(caddy_manager)),
            caddy_client: Arc::new(caddy_client),
            health_checker: Arc::new(RwLock::new(health_checker)),
            logger: Arc::new(logger),
            config_operation: Mutex::new(()),
            pending_write: tokio::sync::Mutex::new(None),
            stale_write: tokio::sync::Mutex::new(None),
            switch_history: Arc::new(RwLock::new(switch_history)),
            dev_services: Mutex::new(dev_services),
            dev_runtime,
            dev_docker,
            dev_scan_backend: Arc::new(crate::dev_scan::PlatformScanBackend),
            dev_scan_state: tokio::sync::Mutex::new(crate::dev_scan::DevScanStore::default()),
            dev_nginx: tokio::sync::Mutex::new(crate::dev_nginx::NginxRuntimeState::default()),
            dev_port_backend: Arc::new(crate::dev_ports::PlatformPortBackend),
            dev_workspaces: tokio::sync::Mutex::new(
                crate::dev_workspace::WorkspaceRuntimeState::default(),
            ),
            tray_menu: std::sync::Mutex::new(crate::tray::TrayMenuState::default()),
            tray_refresh: tokio::sync::Mutex::new(()),
            events,
            paths,
            updater: crate::updater::UpdateState::default(),
        }))
    }

    /// Starts engine recovery, health checking and periodic UI ticks. The
    /// caller must already be inside a Tokio runtime.
    pub fn start_background_tasks(self: &Arc<Self>) {
        // Start Caddy sidecar when the saved startup preference asks for it.
        let state = self.clone();
        tokio::spawn(async move {
            let start_caddy = state
                .store
                .read()
                .await
                .get_config()
                .settings
                .startup
                .start_caddy;
            if start_caddy {
                if let Err(error) = crate::service::start_managed_caddy(&state).await {
                    state
                        .logger
                        .error("system", &format!("自动启动 Caddy 失败: {}", error));
                    tracing::warn!("Failed to start Caddy: {}", error);
                }
            }
        });

        // Recover a crashed managed Caddy process.
        let state = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let _operation = state.config_operation.lock().await;
                let config = state.store.read().await.get_config().clone();
                let was_running = state.caddy_manager.read().await.is_running();
                state
                    .caddy_manager
                    .write()
                    .await
                    .recover_if_needed(state.logger.clone(), &config)
                    .await;
                let is_running = state.caddy_manager.read().await.is_running();
                if was_running != is_running {
                    state
                        .events
                        .emit(crate::events::AppEvent::CaddyStatusChanged);
                }
            }
        });

        // Health checker loop.
        let state = self.clone();
        tokio::spawn(async move {
            HealthChecker::run(
                state.health_checker.clone(),
                state.store.clone(),
                state.logger.clone(),
                state.events.clone(),
            )
            .await;
        });

        // Periodic wake for polls such as the engine status query.
        let state = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(crate::events::TICK_INTERVAL).await;
                state.events.emit(crate::events::AppEvent::Tick);
            }
        });
    }

    pub async fn cancel_workspace_runs(&self) {
        let manager = self.dev_workspaces.lock().await;
        for active in manager.active.values() {
            active
                .cancel
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// Flushes buffered logs and stops every managed resource. A managed
    /// development task that cannot be stopped blocks quit so the window does
    /// not disappear while leaving an unconfirmed process tree behind.
    pub async fn shutdown(&self) -> Result<(), String> {
        let _operation = self.config_operation.lock().await;
        self.cancel_workspace_runs().await;
        if let Err(error) = self.dev_runtime.stop_all().await {
            let message = format!("停止托管的开发任务失败：{error}");
            self.logger.warn("system", &message);
            self.logger.flush();
            return Err(message);
        }
        if let Err(error) = self.dev_docker.shutdown_owned() {
            let message = format!("停止托管的 Docker / Nginx 资源失败：{error}");
            self.logger.warn("system", &message);
            self.logger.flush();
            return Err(message);
        }
        let mut manager = self.caddy_manager.write().await;
        if let Err(error) = manager.stop().await {
            self.logger
                .warn("caddy", &format!("退出时停止 Caddy 失败: {}", error));
            tracing::warn!("Failed to stop Caddy while quitting: {}", error);
        } else {
            self.logger.info("system", "应用正在退出");
        }
        self.logger.flush();
        Ok(())
    }
}
