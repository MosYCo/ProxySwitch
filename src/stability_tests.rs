use crate::caddy::generator::tests::project;
use crate::model::Config;
use crate::test_support::{server, Directory, Server};
use crate::{
    caddy::{Client as CaddyClient, Manager as CaddyManager},
    health::HealthChecker,
    logger::Logger,
    paths::Paths,
    service as commands, settings,
    store::Store,
    AppState, EventHub,
};
use serde_json::{json, Value};
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::RwLock;

// No desktop setup, startup tasks, health probes or sidecars. Every command uses
// the same state as the app, with a private store and a loopback admin endpoint.
fn app(endpoint: &Server, mut config: Config) -> (Arc<AppState>, Directory) {
    let dir = Directory::new();
    let mut store = Store::new(dir.0.join("config.json").to_str().unwrap()).unwrap();
    config.caddy_admin = endpoint.address.clone();
    crate::validation::validate_config(&config).unwrap();
    store.replace_config(config).unwrap();
    let (switch_history, _) =
        crate::switch_history::SwitchHistory::load(dir.0.join("switch-state.json"));
    let events = EventHub::new();
    let downloads = dir.0.join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let paths = Paths::custom(dir.0.clone(), dir.0.clone(), downloads);
    let state = Arc::new(AppState {
        store: Arc::new(RwLock::new(store)),
        caddy_manager: Arc::new(RwLock::new(CaddyManager::new(
            paths.config_dir.clone(),
            events.clone(),
        ))),
        caddy_client: Arc::new(CaddyClient::new(&endpoint.address)),
        health_checker: Arc::new(RwLock::new(HealthChecker::new(Duration::from_secs(30)))),
        logger: Arc::new(Logger::new(dir.0.to_str().unwrap()).unwrap()),
        config_operation: tokio::sync::Mutex::new(()),
        pending_write: tokio::sync::Mutex::new(None),
        stale_write: tokio::sync::Mutex::new(None),
        switch_history: Arc::new(RwLock::new(switch_history)),
        dev_services: tokio::sync::Mutex::new(crate::dev::DevStore::open(
            dir.0.join("dev-services.json"),
        )),
        dev_runtime: crate::dev_runtime::DevRuntime::new(
            events.clone(),
            crate::dev_runtime::default_backend(),
        ),
        dev_docker: crate::dev_docker::DockerRuntime::default_runtime(),
        dev_scan_backend: std::sync::Arc::new(crate::dev_scan::PlatformScanBackend),
        dev_scan_state: tokio::sync::Mutex::new(crate::dev_scan::DevScanStore::default()),
        dev_nginx: tokio::sync::Mutex::new(crate::dev_nginx::NginxRuntimeState::default()),
        dev_port_backend: std::sync::Arc::new(crate::dev_ports::PlatformPortBackend),
        dev_workspaces: tokio::sync::Mutex::new(
            crate::dev_workspace::WorkspaceRuntimeState::default(),
        ),
        tray_menu: std::sync::Mutex::new(crate::tray::TrayMenuState::default()),
        tray_refresh: tokio::sync::Mutex::new(()),
        events,
        paths,
        updater: Default::default(),
    });
    (state, dir)
}

fn projects() -> Config {
    let mut demo = project("demo", true, "https://demo.invalid/api");
    demo.rewrite_prefix = Some("/v1".into());
    let mut staging = demo.environments["dev"].clone();
    staging.addr = "http://staging.invalid:3001".into();
    demo.environments.insert("staging".into(), staging);
    let other = project("other", true, "http://other.invalid:3000");
    Config {
        projects: [(demo.name.clone(), demo), (other.name.clone(), other)].into(),
        ..Config::default()
    }
}

#[tokio::test]
async fn log_pages_are_incremental_and_report_clear_cursors() {
    let endpoint = server(|_| (200, json!({}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let state = app.as_ref();
    state.logger.info("system", "first");
    state.logger.info("system", "second");
    let page = commands::get_logs_page(app.as_ref(), None, Some(1))
        .await
        .unwrap();
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].message, "first");
    assert_eq!(page.latest_id, 2);
    assert!(page.has_more);
    let page = commands::get_logs_page(app.as_ref(), Some(2), None)
        .await
        .unwrap();
    assert!(page.entries.is_empty());
    assert!(!page.has_more);
    let cleared = state.logger.clear(Some(crate::model::LogSource::Runtime));
    let page = commands::get_logs_page(app.as_ref(), Some(2), None)
        .await
        .unwrap();
    assert_eq!(page.cleared_through.runtime, cleared.through_id);
    assert!(page.entries.is_empty());
}

fn assert_no_writes(endpoint: &Server) {
    let writes: Vec<_> = endpoint
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.method != "GET")
        .map(|request| format!("{} {}", request.method, request.path))
        .collect();
    assert!(writes.is_empty(), "unexpected admin requests: {writes:?}");
}

#[tokio::test]
async fn proxy_status_requires_listen_path_rewrites_and_upstream_on_the_same_route() {
    let mut config = projects();
    // A second route has the right upstream but the wrong path. Matching pieces
    // from different routes would incorrectly accept a changed /demo upstream.
    let mut other = config.projects["demo"].clone();
    other.name = "other".into();
    other.route_prefix = Some("/other".into());
    config.projects.insert(other.name.clone(), other);
    config
        .settings
        .proxy
        .request_headers
        .insert("Authorization".into(), Some("fixture-not-for-ipc".into()));
    let snapshot = crate::caddy::generate_caddy_config(&config);
    let runtime = Arc::new(Mutex::new(snapshot.clone()));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (app, _dir) = app(&endpoint, config);
    let status = || async {
        let rows = commands::get_proxy_status(app.as_ref()).await.unwrap();
        let summary = serde_json::to_value(rows).unwrap();
        assert!(!summary.to_string().contains("fixture-not-for-ipc"));
        summary
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "demo")
            .unwrap()["route_status"]
            .clone()
    };
    let initial = status().await;
    assert!(
        endpoint
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.method == "GET" && r.path == "/config/"),
        "status never read the active configuration"
    );
    assert_eq!(initial, "matched");
    // Keep the log metadata intact: a project label must not vouch for a wrong target.
    for mismatch in ["listen", "path", "strip", "rewrite", "base", "dial", "tls"] {
        let mut changed = snapshot.clone();
        let server = &mut changed["apps"]["http"]["servers"]["proxy_0"];
        let route = server["routes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|route| route["match"][0]["path"][0] == "/demo")
            .unwrap();
        let handlers = route["handle"].as_array_mut().unwrap();
        match mismatch {
            "listen" => server["listen"] = json!([":9090"]),
            "path" => route["match"][0]["path"] = json!(["/different", "/different/*"]),
            "strip" => {
                handlers
                    .iter_mut()
                    .find(|h| h.get("strip_path_prefix").is_some())
                    .unwrap()["strip_path_prefix"] = json!("/different")
            }
            "rewrite" | "base" => {
                let prefix = if mismatch == "rewrite" { "/v1" } else { "/api" };
                handlers
                    .iter_mut()
                    .find(|h| h["uri"].as_str().is_some_and(|s| s.starts_with(prefix)))
                    .unwrap()["uri"] = json!("/wrong{http.request.uri}");
            }
            "dial" => {
                handlers.last_mut().unwrap()["upstreams"][0]["dial"] = json!("other.invalid:3000")
            }
            "tls" => handlers.last_mut().unwrap()["transport"] = json!({"protocol":"http"}),
            _ => unreachable!(),
        }
        *runtime.lock().unwrap() = changed;
        assert_eq!(status().await, "unmatched", "{mismatch}");
    }
    *runtime.lock().unwrap() = json!({"apps":{"http":{"servers":{}}}});
    assert_eq!(status().await, "unmatched");
    *runtime.lock().unwrap() = snapshot;
    assert_eq!(status().await, "matched");
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn a_preceding_route_capturing_the_entry_or_any_subpath_is_not_confirmed() {
    for (pattern, expected) in [
        (json!(["/demo/*"]), "unknown"),
        (json!(["/demo"]), "unknown"),
        (json!(["/elsewhere/*"]), "matched"),
    ] {
        let config = projects();
        let mut runtime = crate::caddy::generate_caddy_config(&config);
        let routes = runtime["apps"]["http"]["servers"]["proxy_0"]["routes"]
            .as_array_mut()
            .unwrap();
        let index = routes
            .iter()
            .position(|route| route["match"][0]["path"] == json!(["/demo", "/demo/*"]))
            .unwrap();
        routes.insert(
            index,
            json!({
                "match": [{"path": pattern.clone()}],
                "handle": [{"handler": "static_response", "status_code": "404"}],
                "terminal": true
            }),
        );
        let runtime = Arc::new(Mutex::new(runtime));
        let current = runtime.clone();
        let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
        let (app, _dir) = app(&endpoint, config);
        let statuses =
            serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
        let demo = statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "demo")
            .unwrap();
        assert_eq!(demo["route_status"], expected, "{pattern}");
    }
}

#[tokio::test]
async fn a_parent_route_before_a_nested_project_shadows_it() {
    let mut config = projects();
    let mut nested = config.projects["demo"].clone();
    nested.name = "orders".into();
    nested.route_prefix = Some("/demo/orders".into());
    config.projects.insert("orders".into(), nested);
    let mut runtime = crate::caddy::generate_caddy_config(&config);
    let routes = runtime["apps"]["http"]["servers"]["proxy_0"]["routes"]
        .as_array_mut()
        .unwrap();
    let parent = routes
        .iter()
        .position(|route| route["match"][0]["path"] == json!(["/demo", "/demo/*"]))
        .unwrap();
    let child = routes
        .iter()
        .position(|route| route["match"][0]["path"] == json!(["/demo/orders", "/demo/orders/*"]))
        .unwrap();
    routes.swap(parent, child);
    let runtime = Arc::new(Mutex::new(runtime));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (app, _dir) = app(&endpoint, config);
    let statuses =
        serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
    let row = |name: &str| {
        statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(row("demo")["route_status"], "matched");
    assert_eq!(
        row("orders")["route_status"],
        "unknown",
        "a preceding parent route captures the nested entry"
    );
}

#[tokio::test]
async fn a_root_project_is_not_confirmed_when_a_subpath_is_shadowed() {
    let mut config = Config::default();
    let mut root = crate::caddy::generator::tests::project("root", false, "http://127.0.0.1:3000");
    root.listen = ":8080".into();
    config.projects.insert("root".into(), root);
    let mut normal = crate::caddy::generate_caddy_config(&config);
    let endpoint = {
        let runtime = Arc::new(Mutex::new(normal.clone()));
        let current = runtime.clone();
        server(move |_| (200, current.lock().unwrap().clone())).await
    };
    let (first_app, _dir) = app(&endpoint, config.clone());
    let statuses = serde_json::to_value(
        commands::get_proxy_status(first_app.as_ref())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(statuses[0]["route_status"], "matched");
    let routes = normal["apps"]["http"]["servers"]["proxy_0"]["routes"]
        .as_array_mut()
        .unwrap();
    routes.insert(
        0,
        json!({
            "match": [{"path": ["/orders"]}],
            "handle": [{"handler": "static_response", "status_code": "404"}],
            "terminal": true
        }),
    );
    let runtime = Arc::new(Mutex::new(normal));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (second_app, _dir) = app(&endpoint, config);
    let statuses = serde_json::to_value(
        commands::get_proxy_status(second_app.as_ref())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        statuses[0]["route_status"], "unknown",
        "an exact subpath route can capture root-project requests"
    );
}

#[tokio::test]
async fn all_matching_root_rules_prevent_confirmation() {
    for pattern in [json!(["*"]), json!(["/*"])] {
        let mut config = Config::default();
        let mut root =
            crate::caddy::generator::tests::project("root", false, "http://127.0.0.1:3000");
        root.listen = ":8080".into();
        config.projects.insert("root".into(), root);
        let mut runtime = crate::caddy::generate_caddy_config(&config);
        runtime["apps"]["http"]["servers"]["proxy_0"]["routes"]
            .as_array_mut()
            .unwrap()
            .insert(
                0,
                json!({
                    "match": [{"path": pattern.clone()}],
                    "handle": [{"handler": "static_response", "status_code": "404"}],
                    "terminal": true
                }),
            );
        let runtime = Arc::new(Mutex::new(runtime));
        let current = runtime.clone();
        let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
        let (app, _dir) = app(&endpoint, config);
        let statuses =
            serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
        assert_eq!(statuses[0]["route_status"], "unknown", "{pattern}");
    }
}

#[tokio::test]
async fn case_insensitive_and_glob_preceding_routes_prevent_confirmation() {
    let base_config = projects();
    let base_runtime = crate::caddy::generate_caddy_config(&base_config);
    let with_rule = |pattern: Value| {
        let mut runtime = base_runtime.clone();
        let routes = runtime["apps"]["http"]["servers"]["proxy_0"]["routes"]
            .as_array_mut()
            .unwrap();
        let index = routes
            .iter()
            .position(|route| route["match"][0]["path"] == json!(["/demo", "/demo/*"]))
            .unwrap();
        routes.insert(
            index,
            json!({
                "match": [{"path": pattern}],
                "handle": [{"handler": "static_response", "status_code": "404"}],
                "terminal": true
            }),
        );
        runtime
    };
    for pattern in [
        json!(["/DEMO", "/DEMO/*"]),
        json!(["/d?mo"]),
        json!(["/d[e]mo"]),
    ] {
        let runtime = Arc::new(Mutex::new(with_rule(pattern.clone())));
        let current = runtime.clone();
        let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
        let (app, _dir) = app(&endpoint, base_config.clone());
        let statuses =
            serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
        let demo = statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "demo")
            .unwrap();
        assert_eq!(demo["route_status"], "unknown", "{pattern}");
    }
    // A lower-case identical route is recognized as a foreign terminal handler.
    let runtime = Arc::new(Mutex::new(with_rule(json!(["/demo", "/demo/*"]))));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (app, _dir) = app(&endpoint, base_config);
    let statuses =
        serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
    let demo = statuses
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "demo")
        .unwrap();
    assert_eq!(demo["route_status"], "unmatched");
}

#[tokio::test]
async fn escaped_and_unicode_patterns_prevent_confirmation() {
    let base_config = projects();
    let base_runtime = crate::caddy::generate_caddy_config(&base_config);
    let with_rule = |pattern: Value| {
        let mut runtime = base_runtime.clone();
        let routes = runtime["apps"]["http"]["servers"]["proxy_0"]["routes"]
            .as_array_mut()
            .unwrap();
        let index = routes
            .iter()
            .position(|route| route["match"][0]["path"] == json!(["/demo", "/demo/*"]))
            .unwrap();
        routes.insert(
            index,
            json!({
                "match": [{"path": pattern}],
                "handle": [{"handler": "static_response", "status_code": "404"}],
                "terminal": true
            }),
        );
        runtime
    };
    for pattern in [json!(["/demo%2F*"]), json!(["/d%65mo"]), json!(["/demo%*"])] {
        let runtime = Arc::new(Mutex::new(with_rule(pattern.clone())));
        let current = runtime.clone();
        let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
        let (app, _dir) = app(&endpoint, base_config.clone());
        let statuses =
            serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
        let demo = statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "demo")
            .unwrap();
        assert_eq!(demo["route_status"], "unknown", "{pattern}");
    }

    let mut config = Config::default();
    let mut unicode =
        crate::caddy::generator::tests::project("unicode", false, "http://127.0.0.1:3000");
    unicode.listen = ":8080".into();
    unicode.route_prefix = Some("/ä".into());
    config.projects.insert("unicode".into(), unicode);
    let mut runtime = crate::caddy::generate_caddy_config(&config);
    let normal = Arc::new(Mutex::new(runtime.clone()));
    let current = normal.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (normal_app, _dir) = app(&endpoint, config.clone());
    let statuses = serde_json::to_value(
        commands::get_proxy_status(normal_app.as_ref())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(statuses[0]["route_status"], "matched");
    let routes = runtime["apps"]["http"]["servers"]["proxy_0"]["routes"]
        .as_array_mut()
        .unwrap();
    routes.insert(
        0,
        json!({
            "match": [{"path": ["/Ä"]}],
            "handle": [{"handler": "static_response", "status_code": "404"}],
            "terminal": true
        }),
    );
    let runtime = Arc::new(Mutex::new(runtime));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (unicode_app, _dir) = app(&endpoint, config);
    let statuses = serde_json::to_value(
        commands::get_proxy_status(unicode_app.as_ref())
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        statuses[0]["route_status"], "unknown",
        "Unicode case folding can match /ä"
    );
}

#[tokio::test]
async fn double_slash_patterns_prevent_confirmation() {
    let base_config = projects();
    let base_runtime = crate::caddy::generate_caddy_config(&base_config);
    for pattern in [
        json!(["//demo"]),
        json!(["//demo/*"]),
        json!(["//*"]),
        json!(["//demo/"]),
    ] {
        let mut runtime = base_runtime.clone();
        let routes = runtime["apps"]["http"]["servers"]["proxy_0"]["routes"]
            .as_array_mut()
            .unwrap();
        let index = routes
            .iter()
            .position(|route| route["match"][0]["path"] == json!(["/demo", "/demo/*"]))
            .unwrap();
        routes.insert(
            index,
            json!({
                "match": [{"path": pattern.clone()}],
                "handle": [{"handler": "static_response", "status_code": "404"}],
                "terminal": true
            }),
        );
        let runtime = Arc::new(Mutex::new(runtime));
        let current = runtime.clone();
        let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
        let (app, _dir) = app(&endpoint, base_config.clone());
        let statuses =
            serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
        let demo = statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "demo")
            .unwrap();
        assert_eq!(demo["route_status"], "unknown", "{pattern}");
    }
}

#[tokio::test]
async fn sibling_path_prefixes_are_not_treated_as_subpaths() {
    let prefixed = |name: &str, prefix: &str| {
        let mut project =
            crate::caddy::generator::tests::project(name, true, "http://127.0.0.1:3000");
        project.listen = ":8080".into();
        project.route_prefix = Some(prefix.into());
        project
    };
    for sibling in ["/api2", "/api-v2", "/orders"] {
        let mut config = Config::default();
        config
            .projects
            .insert("api".into(), prefixed("api", "/api"));
        config
            .projects
            .insert("other".into(), prefixed("other", sibling));
        let runtime = Arc::new(Mutex::new(crate::caddy::generate_caddy_config(&config)));
        let current = runtime.clone();
        let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
        let (app, _dir) = app(&endpoint, config);
        let statuses =
            serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
        for name in ["api", "other"] {
            let row = statuses
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["name"] == name)
                .unwrap();
            assert_eq!(row["route_status"], "matched", "{sibling} / {name}");
        }
    }
}

#[tokio::test]
async fn nested_project_routes_keep_their_legitimate_priority() {
    let mut config = projects();
    let mut nested = config.projects["demo"].clone();
    nested.name = "orders".into();
    nested.route_prefix = Some("/demo/orders".into());
    config.projects.insert("orders".into(), nested);
    let runtime = Arc::new(Mutex::new(crate::caddy::generate_caddy_config(&config)));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (app, _dir) = app(&endpoint, config);
    let statuses =
        serde_json::to_value(commands::get_proxy_status(app.as_ref()).await.unwrap()).unwrap();
    for name in ["demo", "orders"] {
        let row = statuses
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap();
        assert_eq!(row["route_status"], "matched", "{name}");
    }
}

// Seed a backup with a different selection so either restore mode would change
// the runtime. Check the old address, persisted state and backup set as well as HTTP.
async fn expect_read_only<T>(
    operation: impl for<'a> AsyncFnOnce(&'a AppState) -> Result<T, String>,
) {
    let endpoint = server(|_| {
        (
            200,
            json!({"apps":{"http":{"servers":{"custom":{"listen":[":9999"]}}}}}),
        )
    })
    .await;
    let mut backup = projects();
    backup.projects.get_mut("demo").unwrap().current = "staging".into();
    let (app, dir) = app(&endpoint, backup);
    let state = app.as_ref();
    let mut current = projects();
    current.caddy_admin = endpoint.address.clone();
    state
        .store
        .write()
        .await
        .replace_config(current.clone())
        .unwrap();
    let path = dir.0.join("config.json");
    let disk = fs::read(&path).unwrap();
    let backups = state.store.read().await.backup_ids().unwrap();
    let result = operation(app.as_ref()).await;
    assert_no_writes(&endpoint);
    assert!(
        result.is_err(),
        "do not report an unconfirmed write as a successful save"
    );
    assert_eq!(
        state.caddy_client.admin_url(),
        format!("http://{}", endpoint.address)
    );
    let store = state.store.read().await;
    assert_eq!(json!(store.get_config()), json!(current));
    assert_eq!(fs::read(&path).unwrap(), disk);
    assert_eq!(store.backup_ids().unwrap(), backups);
}

#[tokio::test]
async fn external_project_edits_are_read_only_by_default() {
    expect_read_only(async |state| {
        let mut update = projects().projects["demo"].clone();
        update.listen = ":8091".into();
        commands::update_project(state, "demo".into(), update, None).await
    })
    .await;
}

#[tokio::test]
async fn external_environment_edits_are_read_only_by_default() {
    expect_read_only(async |state| {
        let mut env = projects().projects["demo"].environments["dev"].clone();
        env.addr = "https://changed.invalid/api".into();
        commands::update_environment(state, "demo".into(), "dev".into(), env, None).await
    })
    .await;
}

#[tokio::test]
async fn external_activation_is_read_only_by_default() {
    expect_read_only(async |state| {
        commands::set_project_enabled(state, "demo".into(), false, None).await
    })
    .await;
}

#[tokio::test]
async fn external_switch_is_read_only_by_default() {
    expect_read_only(async |state| {
        commands::switch_environment(state, "demo".into(), "staging".into(), None, None).await
    })
    .await;
}

#[tokio::test]
async fn manual_reload_cannot_replace_external_routes_without_consent() {
    expect_read_only(async |state| commands::restart_proxy(state, None).await).await;
}

#[tokio::test]
async fn importing_projects_does_not_authorize_external_writes() {
    let mut imported = projects();
    imported.projects.get_mut("demo").unwrap().current = "staging".into();
    let data = json!({"projects": imported.projects}).to_string();
    for replace_all in [false, true] {
        expect_read_only(async |state| {
            settings::import_projects(state, data.clone(), replace_all, None).await
        })
        .await;
    }
}

async fn expect_protected_restore(include_settings: bool) {
    expect_read_only(async |state| {
        let id = state.store.read().await.backup_ids().unwrap().remove(0);
        settings::restore_backup(state, id, include_settings, None).await
    })
    .await;
}

#[tokio::test]
async fn restoring_projects_does_not_authorize_external_writes() {
    expect_protected_restore(false).await;
}

#[tokio::test]
async fn restoring_all_settings_does_not_authorize_external_writes() {
    expect_protected_restore(true).await;
}

#[tokio::test]
async fn changing_caddy_admin_cannot_redirect_an_external_instance_without_consent() {
    let second = server(|_| (200, json!({}))).await;
    expect_read_only(async |state| {
        commands::update_caddy_settings(state, second.address.clone(), None).await
    })
    .await;
    assert_no_writes(&second);
}

#[tokio::test]
async fn changing_app_admin_cannot_redirect_an_external_instance_without_consent() {
    let second = server(|_| (200, json!({}))).await;
    expect_read_only(async |state| {
        settings::update_app_settings(state, second.address.clone(), Default::default(), None).await
    })
    .await;
    assert_no_writes(&second);
}

#[tokio::test]
async fn changing_backup_retention_only_updates_the_local_store() {
    let endpoint = server(|_| (200, json!({}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let mut settings = projects().settings;
    settings.backup.max_backups = 4;
    settings::update_app_settings(app.as_ref(), endpoint.address.clone(), settings, None)
        .await
        .unwrap();
    let saved = settings::get_app_settings(app.as_ref()).await.unwrap();
    assert_eq!(saved.settings.backup.max_backups, 4);
    assert_no_writes(&endpoint);
}

fn confirmation(error: &str) -> Value {
    serde_json::from_str(
        error
            .split("EXTERNAL_WRITE:")
            .nth(1)
            .unwrap_or_else(|| panic!("missing confirmation marker: {error}")),
    )
    .unwrap()
}

async fn resolve(state: &AppState, error: &str, confirmed: bool) -> String {
    let token = confirmation(error)["token"].as_str().unwrap().to_owned();
    commands::resolve_external_write(state, token.clone(), confirmed)
        .await
        .unwrap();
    token
}

fn post_count(endpoint: &Server) -> usize {
    endpoint
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.method != "GET")
        .count()
}

#[tokio::test]
async fn one_confirmation_allows_exactly_one_write_to_the_rechecked_instance() {
    let endpoint = server(|request| {
        if request.method == "GET" {
            (
                200,
                json!({"apps":{"http":{"servers":{"custom":{"listen":[":9999"]}}}}}),
            )
        } else {
            (200, json!({}))
        }
    })
    .await;
    let mut config = projects();
    config.projects.get_mut("other").unwrap().enabled = false;
    let (app, _dir) = app(&endpoint, config);
    let mut update = projects().projects["demo"].clone();
    update.listen = ":8091".into();
    let error = commands::update_project(app.as_ref(), "demo".into(), update.clone(), None)
        .await
        .unwrap_err();
    let preview = confirmation(&error);
    assert_eq!(preview["operation"], "更新项目");
    assert_eq!(preview["projects"], 1, "disabled projects are not served");
    assert_eq!(preview["target"], format!("http://{}", endpoint.address));
    assert_eq!(post_count(&endpoint), 0);
    let token = resolve(app.as_ref(), &error, true).await;
    let saved = commands::update_project(app.as_ref(), "demo".into(), update.clone(), Some(token))
        .await
        .unwrap();
    assert_eq!(saved.listen, ":8091");
    update.listen = ":8092".into();
    let error = commands::update_project(app.as_ref(), "demo".into(), update, None)
        .await
        .unwrap_err();
    assert!(error.contains("EXTERNAL_WRITE"), "{error}");
    assert_eq!(post_count(&endpoint), 1);
}

#[tokio::test]
async fn a_confirmation_cannot_authorize_a_different_operation() {
    let endpoint = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    assert_eq!(confirmation(&error)["operation"], "切换环境");
    resolve(app.as_ref(), &error, true).await;
    // A confirmed switch must not authorize deleting another project.
    let error = commands::delete_project(app.as_ref(), "other".into(), None)
        .await
        .unwrap_err();
    assert_eq!(confirmation(&error)["operation"], "删除项目");
    let state = app.as_ref();
    assert!(state.store.read().await.get_project("other").is_some());
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_eq!(post_count(&endpoint), 0);
}

#[tokio::test]
async fn a_confirmation_cannot_authorize_an_admin_address_change() {
    let second = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let first = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&first, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    assert_eq!(confirmation(&error)["operation"], "修改管理地址");
    assert_no_writes(&first);
    assert_no_writes(&second);
    let state = app.as_ref();
    assert_eq!(
        state.caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
    assert_eq!(
        state.store.read().await.get_config().caddy_admin,
        first.address
    );
}

#[tokio::test]
async fn a_confirmation_is_invalid_after_the_local_configuration_changes() {
    let endpoint = server(|request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            (200, json!({}))
        }
    })
    .await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    {
        let state = app.as_ref();
        let mut store = state.store.write().await;
        let mut changed = store.get_config().clone();
        changed.projects.get_mut("demo").unwrap().desc = "changed elsewhere".into();
        store.replace_config(changed).unwrap();
    }
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap_err();
    // The explicitly identified retry is rejected; nothing wrote.
    assert!(error.contains("写入确认已失效"), "{error}");
    let state = app.as_ref();
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_eq!(post_count(&endpoint), 0);
}

#[tokio::test]
async fn confirmation_rechecks_the_runtime_before_it_is_marked_usable() {
    let runtime = Arc::new(Mutex::new(json!({"apps":{"http":{"servers":{}}}})));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = confirmation(&error)["token"].as_str().unwrap().to_owned();
    *runtime.lock().unwrap() =
        json!({"apps":{"http":{"servers":{"external":{"listen":[":9999"]}}}}});
    let error = commands::resolve_external_write(app.as_ref(), token, true)
        .await
        .unwrap_err();
    assert!(error.contains("写入确认已失效"), "{error}");
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    assert!(error.contains("EXTERNAL_WRITE"), "{error}");
    assert_eq!(post_count(&endpoint), 0);
}

#[tokio::test]
async fn a_confirmation_is_invalid_after_the_external_runtime_changes() {
    let runtime = Arc::new(Mutex::new(json!({"apps":{"http":{"servers":{}}}})));
    let current = runtime.clone();
    let endpoint = server(move |_| (200, current.lock().unwrap().clone())).await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    *runtime.lock().unwrap() =
        json!({"apps":{"http":{"servers":{"external":{"listen":[":9999"]}}}}});
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap_err();
    assert!(error.contains("写入确认已失效"), "{error}");
    let state = app.as_ref();
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_eq!(post_count(&endpoint), 0);
}

#[tokio::test]
async fn changing_the_configuration_while_the_dialog_is_open_invalidates_confirmation() {
    let endpoint = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = confirmation(&error)["token"].as_str().unwrap().to_owned();
    {
        let state = app.as_ref();
        let mut store = state.store.write().await;
        let mut changed = store.get_config().clone();
        changed.projects.get_mut("demo").unwrap().desc = "edited while confirming".into();
        store.replace_config(changed).unwrap();
    }
    let error = commands::resolve_external_write(app.as_ref(), token, true)
        .await
        .unwrap_err();
    assert!(error.contains("写入确认已失效"), "{error}");
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    assert!(error.contains("EXTERNAL_WRITE"), "{error}");
    let state = app.as_ref();
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn a_fresh_offline_change_still_saves_locally() {
    let endpoint = server(|_| (503, json!({"error": "offline"}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let mut update = projects().projects["demo"].clone();
    update.listen = ":8091".into();
    commands::update_project(app.as_ref(), "demo".into(), update, None)
        .await
        .unwrap();
    let state = app.as_ref();
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].listen,
        ":8091"
    );
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn cancelling_a_confirmation_never_writes_and_requires_a_fresh_one() {
    let endpoint = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    resolve(app.as_ref(), &error, false).await;
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    assert!(error.contains("EXTERNAL_WRITE"), "{error}");
    assert_eq!(post_count(&endpoint), 0);
    let token = resolve(app.as_ref(), &error, true).await;
    commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap();
    assert_eq!(post_count(&endpoint), 1);
}

#[tokio::test]
async fn a_confirmation_cannot_fall_back_to_an_offline_save_after_the_target_changes() {
    let endpoint = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let state = app.as_ref();
    state.caddy_client.set_admin_url("127.0.0.1:1");
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap_err();
    assert!(error.contains("写入确认已失效"), "{error}");
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_eq!(state.caddy_client.admin_url(), "http://127.0.0.1:1");
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn a_confirmation_for_one_admin_address_cannot_target_another() {
    let first = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let second = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&first, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let state = app.as_ref();
    state.caddy_client.set_admin_url(&second.address);
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap_err();
    assert!(error.contains("写入确认已失效"), "{error}");
    assert_no_writes(&first);
    assert_no_writes(&second);
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_eq!(
        state.caddy_client.admin_url(),
        format!("http://{}", second.address)
    );
}

#[tokio::test]
async fn a_failed_reload_consumes_the_confirmation() {
    let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let remaining = posts.clone();
    let endpoint = server(move |request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            remaining.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (503, json!({"error": "fixture unavailable"}))
        }
    })
    .await;
    let (app, _dir) = app(&endpoint, projects());
    let error = commands::restart_proxy(app.as_ref(), None)
        .await
        .unwrap_err();
    assert_eq!(confirmation(&error)["operation"], "重载配置");
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::restart_proxy(app.as_ref(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("重载失败"), "{error}");
    assert_eq!(
        posts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the failed reload must consume its confirmation"
    );
    // Even after the service recovers, another operation needs its own preview.
    let error = commands::delete_project(app.as_ref(), "other".into(), None)
        .await
        .unwrap_err();
    assert_eq!(confirmation(&error)["operation"], "删除项目");
    assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reload_does_not_rewrite_the_saved_configuration_or_rotate_backups() {
    let endpoint = server(|request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            (200, json!({}))
        }
    })
    .await;
    let (app, dir) = app(&endpoint, projects());
    let state = app.as_ref();
    {
        let mut store = state.store.write().await;
        let mut config = store.get_config().clone();
        config.settings.backup.max_backups = 1;
        store.replace_config(config).unwrap();
        store.create_backup(1).unwrap();
    }
    let path = dir.0.join("config.json");
    let disk = fs::read(&path).unwrap();
    let backups = state.store.read().await.backup_ids().unwrap();
    assert_eq!(backups.len(), 1);
    let error = commands::restart_proxy(app.as_ref(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    commands::restart_proxy(app.as_ref(), Some(token))
        .await
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), disk);
    assert_eq!(state.store.read().await.backup_ids().unwrap(), backups);
    assert_eq!(post_count(&endpoint), 1);
}

#[tokio::test]
async fn a_failed_external_submit_never_commits_local_state() {
    let original = json!({"apps":{"http":{"servers":{}}}});
    let runtime = Arc::new(Mutex::new(original.clone()));
    let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let current = runtime.clone();
    let counter = posts.clone();
    let endpoint = server(move |request| {
        if request.method == "GET" {
            (200, current.lock().unwrap().clone())
        } else {
            *current.lock().unwrap() = request.body.clone();
            let code = if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                500
            } else {
                200
            };
            (code, json!({}))
        }
    })
    .await;
    let (app, dir) = app(&endpoint, projects());
    let path = dir.0.join("config.json");
    let disk = fs::read(&path).unwrap();
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap_err();
    assert!(error.contains("运行配置已恢复"), "{error}");
    let state = app.as_ref();
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_eq!(fs::read(&path).unwrap(), disk);
    assert_eq!(*runtime.lock().unwrap(), original);
    assert_eq!(posts.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn reload_offline_fails_without_touching_local_config_or_backups() {
    let endpoint = server(|_| (503, json!({"error": "offline"}))).await;
    let (app, dir) = app(&endpoint, projects());
    let state = app.as_ref();
    {
        let mut store = state.store.write().await;
        let mut config = store.get_config().clone();
        config.settings.backup.max_backups = 1;
        store.replace_config(config).unwrap();
        store.create_backup(1).unwrap();
    }
    let path = dir.0.join("config.json");
    let disk = fs::read(&path).unwrap();
    let backups = state.store.read().await.backup_ids().unwrap();
    assert_eq!(backups.len(), 1);
    let error = commands::restart_proxy(app.as_ref(), None)
        .await
        .unwrap_err();
    assert!(error.contains("无法重载"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), disk);
    assert_eq!(state.store.read().await.backup_ids().unwrap(), backups);
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn an_invalidated_confirmation_cannot_fall_back_to_an_offline_save() {
    let online = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let state_flag = online.clone();
    let endpoint = server(move |request| {
        if request.method == "GET" {
            if state_flag.load(std::sync::atomic::Ordering::SeqCst) {
                (200, json!({"apps":{"http":{"servers":{}}}}))
            } else {
                (503, json!({"error": "offline"}))
            }
        } else {
            (200, json!({}))
        }
    })
    .await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    // A local preference change is allowed, but it invalidates the confirmation.
    let mut settings = projects().settings;
    settings.backup.max_backups = 4;
    settings::update_app_settings(app.as_ref(), endpoint.address.clone(), settings, None)
        .await
        .unwrap();
    online.store(false, std::sync::atomic::Ordering::SeqCst);
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap_err();
    assert!(error.contains("写入确认已失效"), "{error}");
    let state = app.as_ref();
    let stored = state.store.read().await.get_config().clone();
    assert_eq!(stored.projects["demo"].current, "dev");
    assert_eq!(stored.settings.backup.max_backups, 4);
    assert_eq!(post_count(&endpoint), 0);
}

#[tokio::test]
async fn a_tokenless_retry_after_an_invalidated_confirmation_is_rejected() {
    let online = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let state_flag = online.clone();
    let endpoint = server(move |request| {
        if request.method == "GET" {
            if state_flag.load(std::sync::atomic::Ordering::SeqCst) {
                (200, json!({"apps":{"http":{"servers":{}}}}))
            } else {
                (503, json!({"error": "offline"}))
            }
        } else {
            (200, json!({}))
        }
    })
    .await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    resolve(app.as_ref(), &error, true).await;
    let mut settings = projects().settings;
    settings.backup.max_backups = 4;
    settings::update_app_settings(app.as_ref(), endpoint.address.clone(), settings, None)
        .await
        .unwrap();
    online.store(false, std::sync::atomic::Ordering::SeqCst);
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    assert!(error.contains("写入确认已失效"), "{error}");
    assert_eq!(
        app.as_ref().store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    assert_eq!(post_count(&endpoint), 0);
}

#[tokio::test]
async fn a_tokenless_duplicate_cannot_consume_a_confirmed_write() {
    let endpoint = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    // The same request without the identifier must not resume the confirmation.
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    assert!(
        error.contains("确认标识") || error.contains("待确认"),
        "{error}"
    );
    assert!(!error.contains("EXTERNAL_WRITE"), "{error}");
    assert_eq!(post_count(&endpoint), 0);
    assert_eq!(
        app.as_ref().store.read().await.get_config().projects["demo"].current,
        "dev"
    );
    // The original identified retry is still valid and writes exactly once.
    commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap();
    assert_eq!(post_count(&endpoint), 1);
}

#[tokio::test]
async fn concurrent_identical_requests_leave_only_the_confirmation_usable() {
    let endpoint = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let (first, second) = tokio::join!(
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None),
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
    );
    let results = [first, second];
    let error = results
        .iter()
        .filter_map(|result| result.as_ref().err())
        .find(|error| error.contains("EXTERNAL_WRITE"))
        .cloned()
        .expect("one concurrent request creates the preview");
    let blocked = results
        .iter()
        .filter_map(|result| result.as_ref().err())
        .find(|error| !error.contains("EXTERNAL_WRITE"))
        .cloned()
        .expect("the duplicate is rejected");
    assert!(
        blocked.contains("确认标识") || blocked.contains("待确认"),
        "{blocked}"
    );
    assert_eq!(post_count(&endpoint), 0);
    let token = resolve(app.as_ref(), &error, true).await;
    commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        None,
        Some(token),
    )
    .await
    .unwrap();
    assert_eq!(post_count(&endpoint), 1);
}

#[tokio::test]
async fn admin_migration_save_failure_rolls_back_only_to_the_verified_address() {
    let applied = Arc::new(Mutex::new(Value::Null));
    let captured = applied.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            *captured.lock().unwrap() = request.body.clone();
            (200, json!({}))
        }
    })
    .await;
    let second_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = applied.clone();
    let posts = second_posts.clone();
    let second = server(move |request| {
        if request.method == "GET" {
            (200, seen.lock().unwrap().clone())
        } else {
            posts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (200, json!({}))
        }
    })
    .await;
    let (app, dir) = app(&first, projects());
    let state = app.as_ref();
    // Deterministically reject the local save after the runtime was accepted.
    let path = dir.0.join("config.json");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    assert_eq!(confirmation(&error)["operation"], "修改管理地址");
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("运行配置已恢复"), "{error}");
    assert_eq!(post_count(&first), 1, "the old address gets only the apply");
    assert_eq!(
        second_posts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "rollback must target the verified new address"
    );
    assert_eq!(
        state.store.read().await.get_config().caddy_admin,
        first.address
    );
    assert_eq!(
        state.caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
}

#[tokio::test]
async fn failed_rollback_at_the_applied_address_is_reported_without_touching_the_old_one() {
    let applied = Arc::new(Mutex::new(Value::Null));
    let captured = applied.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            *captured.lock().unwrap() = request.body.clone();
            (200, json!({}))
        }
    })
    .await;
    let second_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = applied.clone();
    let posts = second_posts.clone();
    let second = server(move |request| {
        if request.method == "GET" {
            (200, seen.lock().unwrap().clone())
        } else {
            posts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (500, json!({"error": "rollback rejected"}))
        }
    })
    .await;
    let (app, dir) = app(&first, projects());
    let state = app.as_ref();
    let path = dir.0.join("config.json");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("运行状态待确认"), "{error}");
    assert_eq!(post_count(&first), 1);
    assert_eq!(second_posts.load(std::sync::atomic::Ordering::SeqCst), 1);
    // The unverified new address never becomes the active target.
    assert_eq!(
        state.caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
    assert_eq!(
        state.store.read().await.get_config().caddy_admin,
        first.address
    );
}

#[tokio::test]
async fn a_failed_write_after_admin_migration_restores_via_the_verified_new_address() {
    let original = json!({"apps":{"http":{"servers":{}}}});
    let expected_original = original.clone();
    let applied = Arc::new(Mutex::new(Value::Null));
    let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let captured = applied.clone();
    let counter = posts.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            // The old address applies the migration, then becomes unreachable.
            if counter.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                (200, original.clone())
            } else {
                (503, json!({"error": "moved"}))
            }
        } else {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *captured.lock().unwrap() = request.body.clone();
            (500, json!({}))
        }
    })
    .await;
    let second_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = applied.clone();
    let posts_at_second = second_posts.clone();
    let second = server(move |request| {
        if request.method == "GET" {
            (200, seen.lock().unwrap().clone())
        } else {
            posts_at_second.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *seen.lock().unwrap() = request.body.clone();
            (200, json!({}))
        }
    })
    .await;
    let (app, _dir) = app(&first, projects());
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("运行配置已恢复"), "{error}");
    assert_eq!(
        post_count(&first),
        1,
        "only the confirmed old-address apply"
    );
    assert_eq!(
        second_posts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the verified new address receives the restoration"
    );
    assert_eq!(*applied.lock().unwrap(), expected_original);
    assert_eq!(
        app.as_ref().store.read().await.get_config().caddy_admin,
        first.address
    );
    assert_eq!(
        app.as_ref().caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
}

#[tokio::test]
async fn an_external_edit_during_the_new_address_preflight_aborts_the_commit() {
    let original = json!({"apps":{"http":{"servers":{}}}});
    let a_runtime = Arc::new(Mutex::new(original.clone()));
    let served = a_runtime.clone();
    let first = server(move |_| (200, served.lock().unwrap().clone())).await;
    let mutated = a_runtime.clone();
    let second = server(move |request| {
        if request.method == "GET" {
            // Another manager changes the checked address while this preflight
            // of the confirmed new address is in flight.
            *mutated.lock().unwrap() =
                json!({"apps":{"http":{"servers":{"external":{"listen":[":9999"]}}}}});
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            (200, json!({}))
        }
    })
    .await;
    let (app, dir) = app(&first, projects());
    let path = dir.0.join("config.json");
    let disk = fs::read(&path).unwrap();
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("提交前已发生变化"), "{error}");
    assert_eq!(post_count(&first), 0);
    assert_eq!(post_count(&second), 0);
    assert_eq!(
        *a_runtime.lock().unwrap(),
        json!({"apps":{"http":{"servers":{"external":{"listen":[":9999"]}}}}})
    );
    assert_eq!(fs::read(&path).unwrap(), disk);
    assert_eq!(
        app.as_ref().caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
    assert_eq!(
        app.as_ref().store.read().await.get_config().caddy_admin,
        first.address
    );
}

#[tokio::test]
async fn a_rejected_migration_does_not_overwrite_a_preexisting_new_instance() {
    let pre = Arc::new(Mutex::new(Value::Null));
    let seen = pre.clone();
    let second_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = second_posts.clone();
    let second = server(move |request| {
        if request.method == "GET" {
            (200, seen.lock().unwrap().clone())
        } else {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (200, json!({}))
        }
    })
    .await;
    let mut pre_config = projects();
    pre_config.caddy_admin = second.address.clone();
    let expected_new = crate::caddy::generate_caddy_config(&pre_config);
    *pre.lock().unwrap() = expected_new.clone();
    let independent = json!({"apps":{"http":{"servers":{"own":{"listen":[":8081"]}}}}});
    let a_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let a_counter = a_posts.clone();
    let a_runtime = independent.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            (200, a_runtime.clone())
        } else {
            a_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (500, json!({"error": "admin port occupied"}))
        }
    })
    .await;
    let (app, _dir) = app(&first, projects());
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("原配置未保存"), "{error}");
    assert_eq!(a_posts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        second_posts.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "an unchanged old instance forbids restoring through the new one"
    );
    assert_eq!(*pre.lock().unwrap(), expected_new);
    assert_eq!(
        app.as_ref().caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
}

#[tokio::test]
async fn a_lost_old_address_with_a_preexisting_new_instance_is_not_rolled_back() {
    let pre = Arc::new(Mutex::new(Value::Null));
    let seen = pre.clone();
    let second_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = second_posts.clone();
    let second = server(move |request| {
        if request.method == "GET" {
            (200, seen.lock().unwrap().clone())
        } else {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (200, json!({}))
        }
    })
    .await;
    let mut pre_config = projects();
    pre_config.caddy_admin = second.address.clone();
    *pre.lock().unwrap() = crate::caddy::generate_caddy_config(&pre_config);
    let a_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let a_counter = a_posts.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            if a_counter.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                (200, json!({"apps":{"http":{"servers":{}}}}))
            } else {
                (503, json!({"error": "moved"}))
            }
        } else {
            a_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (500, json!({"error": "connection lost"}))
        }
    })
    .await;
    let (app, _dir) = app(&first, projects());
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("无法确认"), "{error}");
    assert_eq!(a_posts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(
        second_posts.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "a configuration that already existed there proves nothing"
    );
    assert_eq!(
        app.as_ref().caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
}

#[tokio::test]
async fn a_migrated_address_with_unrelated_config_is_reported_unconfirmed() {
    let applied = Arc::new(Mutex::new(Value::Null));
    let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let captured = applied.clone();
    let counter = posts.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            if counter.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                (200, json!({"apps":{"http":{"servers":{}}}}))
            } else {
                (503, json!({"error": "moved"}))
            }
        } else {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *captured.lock().unwrap() = request.body.clone();
            (500, json!({}))
        }
    })
    .await;
    let second_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = second_posts.clone();
    let second = server(move |request| {
        if request.method == "GET" {
            (
                200,
                json!({"apps":{"http":{"servers":{"stranger":{"listen":[":9999"]}}}}}),
            )
        } else {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (200, json!({}))
        }
    })
    .await;
    let (app, _dir) = app(&first, projects());
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("无法确认"), "{error}");
    assert_eq!(post_count(&first), 1);
    assert_eq!(
        second_posts.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "unrelated configuration is never overwritten"
    );
    assert_eq!(
        app.as_ref().caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
}

#[tokio::test]
async fn an_unreadable_migrated_address_is_reported_unconfirmed() {
    let posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = posts.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            if counter.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                (200, json!({"apps":{"http":{"servers":{}}}}))
            } else {
                (503, json!({"error": "moved"}))
            }
        } else {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (500, json!({}))
        }
    })
    .await;
    let second = server(|_| (503, json!({"error": "unreachable"}))).await;
    let (app, _dir) = app(&first, projects());
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("无法确认"), "{error}");
    assert_eq!(post_count(&first), 1);
    assert_no_writes(&second);
    assert_eq!(
        app.as_ref().caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
}

#[tokio::test]
async fn save_failure_with_an_unverified_new_admin_does_not_send_a_blind_rollback() {
    let applied = Arc::new(Mutex::new(Value::Null));
    let captured = applied.clone();
    let first = server(move |request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            *captured.lock().unwrap() = request.body.clone();
            (200, json!({}))
        }
    })
    .await;
    let second_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let posts = second_posts.clone();
    // The new address answers, but with an unrelated configuration.
    let second = server(move |request| {
        if request.method == "GET" {
            (
                200,
                json!({"apps":{"http":{"servers":{"stranger":{"listen":[":9999"]}}}}}),
            )
        } else {
            posts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (200, json!({}))
        }
    })
    .await;
    let (app, dir) = app(&first, projects());
    let state = app.as_ref();
    let path = dir.0.join("config.json");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), None)
        .await
        .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::update_caddy_settings(app.as_ref(), second.address.clone(), Some(token))
        .await
        .unwrap_err();
    assert!(error.contains("运行状态待确认"), "{error}");
    assert!(!error.contains("已恢复"), "{error}");
    assert_eq!(post_count(&first), 1, "no second /load to the old address");
    assert_eq!(
        second_posts.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "unrelated configuration is never rolled back"
    );
    assert_eq!(
        state.caddy_client.admin_url(),
        format!("http://{}", first.address)
    );
    assert_eq!(
        state.store.read().await.get_config().caddy_admin,
        first.address
    );
}

#[tokio::test]
async fn startup_side_effects_wait_for_external_confirmation() {
    let endpoint = server(|request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            (200, json!({}))
        }
    })
    .await;
    let (app, _dir) = app(&endpoint, projects());
    let mut settings = projects().settings;
    settings.startup.launch_at_login = true;
    settings.logs.caddy_level = "ERROR".into();
    let error =
        settings::update_app_settings(app.as_ref(), endpoint.address.clone(), settings, None)
            .await
            .unwrap_err();
    assert!(error.contains("EXTERNAL_WRITE"), "{error}");
    let state = app.as_ref();
    assert!(
        !state
            .store
            .read()
            .await
            .get_config()
            .settings
            .startup
            .launch_at_login,
        "the OS startup change must not happen before confirmation"
    );
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn concurrent_operations_never_reuse_one_confirmation() {
    let endpoint = server(|request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            (200, json!({}))
        }
    })
    .await;
    let (app, _dir) = app(&endpoint, projects());
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let (switch, delete) = tokio::join!(
        commands::switch_environment(
            app.as_ref(),
            "demo".into(),
            "staging".into(),
            None,
            Some(token)
        ),
        commands::delete_project(app.as_ref(), "other".into(), None)
    );
    assert!(
        delete.is_err(),
        "an unrelated concurrent operation cannot use the confirmation"
    );
    let writes = post_count(&endpoint);
    if switch.is_ok() {
        assert_eq!(writes, 1);
        assert_eq!(
            app.as_ref().store.read().await.get_config().projects["demo"].current,
            "staging"
        );
    } else {
        assert_eq!(writes, 0);
    }
}

#[tokio::test]
async fn an_unreadable_admin_response_blocks_the_save_instead_of_saving_offline() {
    let endpoint = server(|_| (200, json!("not an object"))).await;
    let (app, _dir) = app(&endpoint, projects());
    let mut update = projects().projects["demo"].clone();
    update.listen = ":8091".into();
    assert!(
        commands::update_project(app.as_ref(), "demo".into(), update, None)
            .await
            .is_err()
    );
    let state = app.as_ref();
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].listen,
        ":8080"
    );
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn settings_affecting_the_external_runtime_require_consent() {
    expect_read_only(async |state| {
        let mut settings = projects().settings;
        settings.logs.caddy_level = "ERROR".into();
        let admin = state.store.read().await.get_config().caddy_admin.clone();
        settings::update_app_settings(state, admin, settings, None).await
    })
    .await;
}

#[tokio::test]
async fn unreadable_admin_config_is_not_reported_as_a_confirmed_mismatch() {
    let endpoint = server(|_| (503, json!({"error":"fixture unavailable"}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let statuses = commands::get_proxy_status(app.as_ref()).await.unwrap();
    assert_eq!(statuses.len(), 2);
    for row in statuses {
        assert_eq!(
            serde_json::to_value(row).unwrap()["route_status"],
            "unknown"
        );
    }
    assert_no_writes(&endpoint);
}

fn credential_samples() -> Config {
    let mut config = projects();
    config
        .settings
        .proxy
        .request_headers
        .insert("Authorization".into(), Some("fixture:local".into()));
    let demo = config.projects.get_mut("demo").unwrap();
    demo.proxy = serde_json::from_value(json!({
        "connect_timeout_ms": 1234,
        "request_headers": {
            "aUtHoRiZaTiOn": "fixture:project", "PROXY-Authorization": "fixture:proxy",
            "X-Trace": "keep", "X-Api-Key": null
        },
        "response_headers": {"Set-COOKIE": "fixture:session", "X-Cache": "public", "X-Remove": null}
    }))
    .unwrap();
    demo.environments.get_mut("dev").unwrap().proxy = serde_json::from_value(json!({
        "request_headers": {"coOKIE": "fixture:cookie", "X-API-KEY": "fixture:key", "X-Mode": "dev"},
        "response_headers": {"X-aUth-toKEn": "fixture:auth", "SET-Cookie": null}
    })).unwrap();
    demo.environments.get_mut("staging").unwrap().proxy = serde_json::from_value(json!({
        "request_headers": {"X-Access-Token": "fixture:token", "X-Client-Secret": "fixture:secret"},
        "response_headers": {"ApiKey": "fixture:apikey", "X-Stage": "test"}
    }))
    .unwrap();
    config
        .projects
        .get_mut("other")
        .unwrap()
        .proxy
        .request_headers
        .insert("X_API_Key".into(), Some("fixture:other".into()));
    config
}

async fn check_share_export(scope: Option<&str>) {
    let endpoint = server(|_| (503, json!({}))).await;
    let config = credential_samples();
    let (app, _dir) = app(&endpoint, config.clone());
    let path = settings::export_projects(app.as_ref(), scope.map(str::to_owned))
        .await
        .unwrap();
    let data = fs::read_to_string(path).unwrap();
    let document: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(document["version"], 1);
    assert!(document.get("settings").is_none() && document.get("caddy_admin").is_none());
    let preview = settings::preview_import(app.as_ref(), data.clone())
        .await
        .unwrap();
    assert_eq!(
        preview.projects,
        if scope.is_some() {
            vec!["demo"]
        } else {
            vec!["demo", "other"]
        }
    );
    assert!(
        !data.contains("fixture:"),
        "shared export contains a credential value"
    );
    let demo = &document["projects"]["demo"];
    assert_eq!(demo["proxy"]["connect_timeout_ms"], 1234);
    assert_eq!(
        demo["proxy"]["request_headers"],
        json!({"X-Trace":"keep", "X-Api-Key":null})
    );
    assert_eq!(
        demo["proxy"]["response_headers"],
        json!({"X-Cache":"public", "X-Remove":null})
    );
    let envs = &demo["environments"];
    assert_eq!(
        envs["dev"]["proxy"]["request_headers"],
        json!({"X-Mode":"dev"})
    );
    assert_eq!(
        envs["dev"]["proxy"]["response_headers"],
        json!({"SET-Cookie":null})
    );
    assert_eq!(envs["staging"]["proxy"]["request_headers"], json!({}));
    assert_eq!(
        envs["staging"]["proxy"]["response_headers"],
        json!({"X-Stage":"test"})
    );
    if scope.is_none() {
        assert_eq!(
            document["projects"]["other"]["proxy"]["request_headers"],
            json!({})
        );
    }
    let state = app.as_ref();
    assert_eq!(
        json!(state.store.read().await.get_config().projects),
        json!(config.projects)
    );
    settings::import_projects(app.as_ref(), data, scope.is_none(), None)
        .await
        .unwrap();
    let store = state.store.read().await;
    let saved = store.get_config();
    let effective = saved
        .settings
        .proxy
        .with_override(&saved.projects["demo"].proxy);
    assert_eq!(
        effective.request_headers["authorization"].as_deref(),
        Some("fixture:local")
    );
    assert_eq!(effective.request_headers["x-api-key"], None);
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn share_one_project_omits_credentials_not_rules_or_explicit_deletions() {
    check_share_export(Some("demo")).await;
}

#[tokio::test]
async fn share_all_projects_omits_credentials_even_for_unselected_environments() {
    check_share_export(None).await;
}

#[tokio::test]
async fn full_backups_and_restore_keep_original_header_values() {
    let endpoint = server(|_| (503, json!({}))).await;
    let config = credential_samples();
    let (app, _dir) = app(&endpoint, config.clone());
    let manual = settings::create_backup(app.as_ref()).await.unwrap();
    let mut local = config.settings.clone();
    local.backup.max_backups = 9;
    settings::update_app_settings(app.as_ref(), endpoint.address.clone(), local.clone(), None)
        .await
        .unwrap();
    let automatic = settings::list_backups(app.as_ref())
        .await
        .unwrap()
        .into_iter()
        .find(|backup| backup.id != manual)
        .unwrap()
        .id;
    for (id, include_settings) in [(automatic, false), (manual, true)] {
        settings::import_projects(app.as_ref(), r#"{"projects":{}}"#.into(), true, None)
            .await
            .unwrap();
        settings::restore_backup(app.as_ref(), id, include_settings, None)
            .await
            .unwrap();
        let state = app.as_ref();
        let store = state.store.read().await;
        let restored = store.get_config();
        assert_eq!(json!(restored.projects), json!(config.projects));
        assert_eq!(
            &restored.settings,
            if include_settings {
                &config.settings
            } else {
                &local
            }
        );
        assert_eq!(restored.caddy_admin, endpoint.address);
    }
    assert_no_writes(&endpoint);
}

fn protected_projects() -> Config {
    let mut config = projects();
    config
        .projects
        .get_mut("demo")
        .unwrap()
        .environments
        .get_mut("staging")
        .unwrap()
        .protected = true;
    config
}

#[tokio::test]
async fn protected_switch_requires_the_confirmed_backend_before_any_write() {
    let endpoint = server(|_| (200, json!({"apps":{"http":{"servers":{}}}}))).await;
    let (app, dir) = app(&endpoint, protected_projects());
    let addr = "http://staging.invalid:3001";
    let error =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None)
            .await
            .unwrap_err();
    assert!(error.contains("PROTECTED_SWITCH"), "{error}");
    let marker: Value =
        serde_json::from_str(error.strip_prefix("PROTECTED_SWITCH:").unwrap()).unwrap();
    assert_eq!(marker["addr"], addr);
    assert_eq!(marker["from"], "dev");
    assert_eq!(marker["to"], "staging");
    assert_no_writes(&endpoint);
    assert!(commands::list_switch_history(app.as_ref(), None, None)
        .await
        .unwrap()
        .is_empty());

    // The confirmation is bound to the backend address the dialog displayed.
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        Some("http://wrong.invalid:3001".into()),
        None,
    )
    .await
    .unwrap_err();
    assert!(error.contains("PROTECTED_SWITCH"), "{error}");
    assert_no_writes(&endpoint);

    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        Some(addr.into()),
        None,
    )
    .await
    .unwrap_err();
    assert!(error.contains("EXTERNAL_WRITE"), "{error}");
    let token = resolve(app.as_ref(), &error, true).await;
    let outcome = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        Some(addr.into()),
        Some(token),
    )
    .await
    .unwrap();
    assert!(outcome.applied);
    assert_eq!(outcome.from, "dev");
    let history = commands::list_switch_history(app.as_ref(), Some("demo".into()), None)
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].from, "dev");
    assert_eq!(history[0].to, "staging");
    assert_eq!(history[0].result, crate::model::SwitchResult::Applied);

    // History survives a restart independently of configuration backups.
    let (reloaded, warning) =
        crate::switch_history::SwitchHistory::load(dir.0.join("switch-state.json"));
    assert!(warning.is_none());
    assert_eq!(reloaded.records(), history.as_slice());
}

#[tokio::test]
async fn failed_or_cancelled_switches_never_enter_history() {
    let endpoint = server(|request| {
        if request.method == "GET" {
            (200, json!({"apps":{"http":{"servers":{}}}}))
        } else {
            (400, json!({"error": "rejected"}))
        }
    })
    .await;
    let (app, _dir) = app(&endpoint, protected_projects());
    let addr = "http://staging.invalid:3001";

    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        Some(addr.into()),
        None,
    )
    .await
    .unwrap_err();
    assert!(error.contains("EXTERNAL_WRITE"), "{error}");
    resolve(app.as_ref(), &error, false).await;
    assert!(commands::list_switch_history(app.as_ref(), None, None)
        .await
        .unwrap()
        .is_empty());

    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        Some(addr.into()),
        None,
    )
    .await
    .unwrap_err();
    let token = resolve(app.as_ref(), &error, true).await;
    let error = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        Some(addr.into()),
        Some(token),
    )
    .await
    .unwrap_err();
    assert!(error.contains("rejected"), "{error}");
    assert!(commands::list_switch_history(app.as_ref(), None, None)
        .await
        .unwrap()
        .is_empty());
    let state = app.as_ref();
    assert_eq!(
        state.store.read().await.get_config().projects["demo"].current,
        "dev"
    );
}

#[tokio::test]
async fn protected_and_pinned_flags_persist_as_local_preferences() {
    let endpoint = server(|_| (503, json!({"error": "offline"}))).await;
    let (app, dir) = app(&endpoint, projects());
    let mut environment = projects().projects["demo"].environments["dev"].clone();
    environment.protected = true;
    commands::update_environment(app.as_ref(), "demo".into(), "dev".into(), environment, None)
        .await
        .unwrap();
    let mut project = app
        .as_ref()
        .store
        .read()
        .await
        .get_project("demo")
        .unwrap()
        .clone();
    project.pinned = true;
    commands::update_project(app.as_ref(), "demo".into(), project, None)
        .await
        .unwrap();
    let reopened = Store::new(dir.0.join("config.json").to_str().unwrap()).unwrap();
    assert!(reopened.get_environment("demo", "dev").unwrap().protected);
    assert!(reopened.get_project("demo").unwrap().pinned);
    assert_no_writes(&endpoint);
}

#[tokio::test]
async fn protected_confirmation_is_checked_under_the_same_lock_as_the_switch() {
    let endpoint = server(|_| (503, json!({"error": "offline"}))).await;
    let (app, _dir) = app(&endpoint, protected_projects());
    let state = app.as_ref();
    let operation = state.config_operation.lock().await;
    let switch = commands::switch_environment(
        app.as_ref(),
        "demo".into(),
        "staging".into(),
        Some("http://staging.invalid:3001".into()),
        None,
    );
    tokio::pin!(switch);
    tokio::select! {
        biased;
        result = &mut switch => panic!("unexpected completion: {:?}", result),
        _ = tokio::time::sleep(Duration::from_millis(30)) => {}
    }
    {
        let mut config = state.store.read().await.get_config().clone();
        config
            .projects
            .get_mut("demo")
            .unwrap()
            .environments
            .get_mut("staging")
            .unwrap()
            .addr = "http://different-production.invalid:4444".into();
        state.store.write().await.replace_config(config).unwrap();
    }
    drop(operation);
    let error = switch.await.unwrap_err();
    assert!(error.contains("PROTECTED_SWITCH"), "{error}");
    let marker: Value =
        serde_json::from_str(error.strip_prefix("PROTECTED_SWITCH:").unwrap()).unwrap();
    assert_eq!(marker["addr"], "http://different-production.invalid:4444");
    let config = state.store.read().await.get_config().clone();
    assert_eq!(config.projects["demo"].current, "dev");
    assert!(commands::list_switch_history(app.as_ref(), None, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn protection_added_while_a_switch_waits_still_requires_confirmation() {
    let endpoint = server(|_| (503, json!({"error": "offline"}))).await;
    let (app, _dir) = app(&endpoint, projects());
    let state = app.as_ref();
    let operation = state.config_operation.lock().await;
    let switch =
        commands::switch_environment(app.as_ref(), "demo".into(), "staging".into(), None, None);
    tokio::pin!(switch);
    tokio::select! {
        biased;
        result = &mut switch => panic!("unexpected completion: {:?}", result),
        _ = tokio::time::sleep(Duration::from_millis(30)) => {}
    }
    {
        let mut config = state.store.read().await.get_config().clone();
        config
            .projects
            .get_mut("demo")
            .unwrap()
            .environments
            .get_mut("staging")
            .unwrap()
            .protected = true;
        state.store.write().await.replace_config(config).unwrap();
    }
    drop(operation);
    let error = switch.await.unwrap_err();
    assert!(error.contains("PROTECTED_SWITCH"), "{error}");
    let config = state.store.read().await.get_config().clone();
    assert_eq!(config.projects["demo"].current, "dev");
    assert!(commands::list_switch_history(app.as_ref(), None, None)
        .await
        .unwrap()
        .is_empty());
}
