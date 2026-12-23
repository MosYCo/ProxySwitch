use super::tokens;
use crate::app::DesktopApp;
use crate::domain::{has_proxy_route, health_check_enabled, project_entry_url, ProjectState};
use cpui::{IconName, Style, Tone, Ui};
use std::collections::HashSet;

enum Action {
    OpenProject(String),
    ViewRequests(String),
    AddProject,
}

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::lg())
        .children(|ui| {
            super::page_header(ui, "项目总览", "查看所有项目的运行状态，选择项目进入配置。");
            if ui
                .button("新建项目")
                .icon(IconName::Plus)
                .primary()
                .clicked()
            {
                app.open_add_project();
                ui.open_dialog("project");
            }
        });

    if let Some(error) = app.projects_error.clone() {
        ui.alert(error).danger().title("操作未完成");
        if ui.button("刷新状态").outline().small().clicked() {
            app.refresh_workbench();
        }
    }

    // Snapshot data to keep UI closures free of borrow conflicts.
    let projects = app.projects.clone();
    let loading = app.loading_projects;
    let is_active = app.is_caddy_active();
    let status_known = app.status_known();
    let statuses = app.proxy_statuses.clone();
    let health = app.health.clone();
    let settings = app.settings.clone();
    let mut action: Option<Action> = None;

    if loading {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text("正在加载代理配置…").muted();
        });
    } else {
        // Stats
        let enabled_count = projects.iter().filter(|project| project.enabled).count();
        let total_envs: usize = projects
            .iter()
            .map(|project| project.environments.len())
            .sum();
        let mut checked = 0usize;
        let mut tested = 0usize;
        let mut healthy = 0usize;
        for project in &projects {
            for (name, env) in &project.environments {
                if health_check_enabled(&settings, project, name, env) {
                    checked += 1;
                    if let Some(status) = health.get(&project.name).and_then(|map| map.get(name)) {
                        tested += 1;
                        if status.healthy {
                            healthy += 1;
                        }
                    }
                }
            }
        }
        let configured_ports: HashSet<String> = projects
            .iter()
            .filter(|project| has_proxy_route(project))
            .map(|project| project.listen.clone())
            .collect();
        let active_ports: HashSet<String> = projects
            .iter()
            .filter(|project| {
                let status = statuses.as_ref().and_then(|statuses| {
                    statuses.iter().find(|status| status.name == project.name)
                });
                crate::domain::project_state(project, is_active, status_known, status)
                    == ProjectState::Running
            })
            .map(|project| project.listen.clone())
            .collect();
        let pending_checks = checked.saturating_sub(tested);
        let health_hint = if checked == 0 {
            "当前没有启用检查的后端".to_string()
        } else if pending_checks > 0 {
            format!("{pending_checks} 个后端等待检查")
        } else if healthy == checked {
            "最近检查均可连接".to_string()
        } else {
            format!("{} 个后端连接异常", checked - healthy)
        };
        let ports_hint = if !status_known {
            "正在确认引擎状态".to_string()
        } else if !is_active {
            format!("引擎已停止 · 已配置 {} 个端口", configured_ports.len())
        } else if !active_ports.is_empty() {
            active_ports.iter().cloned().collect::<Vec<_>>().join(" · ")
        } else if !configured_ports.is_empty() {
            "尚无已确认生效的转发路由".to_string()
        } else {
            "启用项目并选择环境后开始监听".to_string()
        };
        let (window_width, _) = ui.window_size();
        let sidebar_width = if app.prefs.sidebar_open { 260.0 } else { 62.0 };
        let available = window_width - sidebar_width - 49.0;
        let stat_columns = if available >= 700.0 {
            4
        } else if available >= 460.0 {
            2
        } else {
            1
        };
        ui.grid_cols(stat_columns)
            .w_fill()
            .gap(tokens::lg())
            .children(|ui| {
                super::stat_card(
                    ui,
                    "代理项目",
                    projects.len().to_string(),
                    None,
                    &format!(
                        "已启用 {} 个 · 已停用 {} 个",
                        enabled_count,
                        projects.len() - enabled_count
                    ),
                    IconName::Cube,
                    Tone::Accent,
                );
                super::stat_card(
                    ui,
                    "环境配置",
                    total_envs.to_string(),
                    None,
                    "在不同后端之间自由切换",
                    IconName::Layers,
                    Tone::Accent,
                );
                super::stat_card(
                    ui,
                    "可用后端",
                    healthy.to_string(),
                    Some(&format!("/ {checked}")),
                    &health_hint,
                    IconName::Heart,
                    Tone::Success,
                );
                super::stat_card(
                    ui,
                    "监听端口",
                    if status_known {
                        active_ports.len().to_string()
                    } else {
                        "0".to_string()
                    },
                    None,
                    &ports_hint,
                    IconName::Server,
                    Tone::Warning,
                );
            });

        if projects.is_empty() {
            ui.container(Style::column().w_fill().p(tokens::xxl()))
                .children(|ui| {
                    ui.empty("创建第一个代理项目")
                        .icon(IconName::GitBranch)
                        .description(
                            "配置一个固定的本地入口，添加开发、测试等后端环境，即可随时切换。",
                        )
                        .children(|ui| {
                            if ui
                                .button("创建项目")
                                .icon(IconName::Plus)
                                .primary()
                                .clicked()
                            {
                                action = Some(Action::AddProject);
                            }
                        });
                });
        } else {
            ui.grid(380.0).w_fill().gap(tokens::lg()).children(|ui| {
                for project in &projects {
                    let state = {
                        let status = statuses.as_ref().and_then(|statuses| {
                            statuses.iter().find(|status| status.name == project.name)
                        });
                        crate::domain::project_state(project, is_active, status_known, status)
                    };
                    let environment = project.environments.get(&project.current);
                    let visual = super::icon_for_project(project);
                    ui.card()
                        .p(tokens::xl())
                        .gap(tokens::md())
                        .w_fill()
                        .children(|ui| {
                            ui.row()
                                .w_fill()
                                .items_start()
                                .gap(tokens::md())
                                .children(|ui| {
                                    super::icon_tile(ui, &visual, 34.0, 18.0, Tone::Accent);
                                    ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                                        if ui
                                            .button(&project.name)
                                            .link()
                                            .aria_label(format!("打开项目 {}", project.name))
                                            .clicked()
                                        {
                                            action =
                                                Some(Action::OpenProject(project.name.clone()));
                                        }
                                        let desc = if project.desc.is_empty() {
                                            format!("{} 个后端环境", project.environments.len())
                                        } else {
                                            project.desc.clone()
                                        };
                                        ui.text(desc).text_sm().muted().truncate();
                                    });
                                    let tone = match state {
                                        ProjectState::Running => Tone::Success,
                                        ProjectState::Unmatched
                                        | ProjectState::Unconfirmed
                                        | ProjectState::Unknown
                                        | ProjectState::Unconfigured => Tone::Warning,
                                        _ => Tone::Neutral,
                                    };
                                    ui.badge(state.label()).tone(tone);
                                });
                            ui.separator();
                            ui.column().gap(tokens::xs()).children(|ui| {
                                ui.text("代理入口").text_sm().muted();
                                ui.row().items_center().gap(tokens::sm()).children(|ui| {
                                    ui.text(project_entry_url(project))
                                        .mono()
                                        .text_sm()
                                        .selectable();
                                    if super::copy_button(
                                        ui,
                                        &project_entry_url(project),
                                        "复制本地代理入口",
                                    ) {
                                        // Copy feedback is the clipboard write itself.
                                    }
                                });
                            });
                            ui.column().gap(tokens::xs()).children(|ui| {
                                ui.text(if project.enabled {
                                    "当前环境"
                                } else {
                                    "已选环境"
                                })
                                .text_sm()
                                .muted();
                                ui.row().items_center().gap(tokens::sm()).children(|ui| {
                                    if let Some(environment) = environment {
                                        ui.badge(&project.current);
                                        ui.text(&environment.addr).text_sm().muted().truncate();
                                    } else {
                                        ui.badge("待添加环境");
                                    }
                                });
                            });
                            ui.row()
                                .w_fill()
                                .justify_between()
                                .gap(tokens::md())
                                .children(|ui| {
                                    if ui
                                        .button("查看请求")
                                        .icon(IconName::List)
                                        .ghost()
                                        .small()
                                        .clicked()
                                    {
                                        action = Some(Action::ViewRequests(project.name.clone()));
                                    }
                                    if ui
                                        .button("配置项目")
                                        .icon_end(IconName::ArrowRight)
                                        .outline()
                                        .small()
                                        .clicked()
                                    {
                                        action = Some(Action::OpenProject(project.name.clone()));
                                    }
                                });
                        });
                }
            });
        }
    }

    match action {
        Some(Action::OpenProject(name)) => app.select_project(&name),
        Some(Action::ViewRequests(name)) => app.open_requests(Some(name)),
        Some(Action::AddProject) => {
            app.open_add_project();
            ui.open_dialog("project");
        }
        None => {}
    }
}
