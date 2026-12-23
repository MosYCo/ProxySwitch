use super::tokens;
use crate::app::{DesktopApp, EnvFilter};
use crate::domain::{health_check_enabled, previous_switch, project_entry_url, ProjectState};
use crate::logs::format_datetime;
use crate::model::{Environment, Project};
use chrono::Local;
use cpui::{Align, IconName, Style, Tone, Ui};

enum Action {
    SwitchEnv(String),
    EditProject,
    TogglePinned,
    RestartProxy,
    ToggleEnabled(bool),
    ViewRequests,
    StartCaddy,
    AddEnv,
    EditEnv(String),
    DuplicateEnv(String),
    DeleteEnv(String),
    Rollback(String),
}

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(project) = app.current_project().cloned() else {
        super::page_header(ui, "项目配置", "管理当前项目的启停、代理入口与后端环境。");
        ui.empty("还没有可配置的项目")
            .icon(IconName::Folder)
            .description("创建项目后，可在这里管理代理入口与后端环境。")
            .children(|ui| {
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
        return;
    };
    let mut action: Option<Action> = None;
    let is_active = app.is_caddy_active();
    let status_known = app.status_known();
    let caddy_status = app.caddy_status.clone();
    let proxy_statuses = app.proxy_statuses.clone();
    let health_statuses = app.health.clone();
    let settings = app.settings.clone();
    let switch_history = app.switch_history.clone();
    let switching_env = app.switching_env.clone();
    let changing_project = app.changing_project.clone();
    let caddy_busy = app.caddy_action.is_some();
    let restarting_proxy = app.restarting_proxy;
    let state = {
        let status = proxy_statuses
            .as_ref()
            .and_then(|statuses| statuses.iter().find(|status| status.name == project.name));
        crate::domain::project_state(&project, is_active, status_known, status)
    };
    let can_manage_caddy = app.can_manage_caddy();

    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::lg())
        .children(|ui| {
            super::page_header(ui, "项目配置", "管理当前项目的启停、代理入口与后端环境。");
        });

    if let Some(error) = app.projects_error.clone() {
        ui.alert(error).danger().title("操作未完成");
    }

    // ---- Project toolbar ----
    let busy = changing_project.is_some() || caddy_busy || switching_env.is_some();
    ui.card().p(0).gap(0).w_fill().children(|ui| {
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .gap(tokens::lg())
            .p(tokens::xl())
            .children(|ui| {
                let visual = super::icon_for_project(&project);
                ui.row().items_center().gap(tokens::md()).children(|ui| {
                    super::icon_tile(ui, &visual, 42.0, 22.0, Tone::Accent);
                    ui.column().gap(tokens::xxs()).children(|ui| {
                        ui.row().items_center().gap(tokens::md()).children(|ui| {
                            ui.heading(&project.name);
                            let tone = state_tone(state);
                            ui.badge(state.label()).tone(tone);
                        });
                        let desc = if project.desc.is_empty() {
                            "管理这个项目的代理入口与后端环境"
                        } else {
                            &project.desc
                        };
                        ui.text(desc).text_sm().muted().truncate();
                    });
                });
                ui.row().items_center().gap(tokens::xs()).children(|ui| {
                    if ui
                        .button("查看请求")
                        .icon(IconName::List)
                        .outline()
                        .small()
                        .clicked()
                    {
                        action = Some(Action::ViewRequests);
                    }
                    if ui
                        .button(if project.pinned {
                            "已固定到托盘"
                        } else {
                            "固定到托盘"
                        })
                        .icon(IconName::Pin)
                        .ghost()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        action = Some(Action::TogglePinned);
                    }
                    if ui
                        .button("编辑项目")
                        .icon(IconName::Edit)
                        .ghost()
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        action = Some(Action::EditProject);
                    }
                    if ui
                        .button(if restarting_proxy {
                            "重载中"
                        } else {
                            "重载配置"
                        })
                        .icon(IconName::Sync)
                        .ghost()
                        .small()
                        .loading(restarting_proxy)
                        .disabled(busy || restarting_proxy || !is_active || !status_known)
                        .tooltip("重新应用所有已启用项目的配置，通常无需手动操作")
                        .clicked()
                    {
                        action = Some(Action::RestartProxy);
                    }
                });
            });
        ui.separator();
        // Enabled switch row
        {
            let theme = ui.theme();
            ui.container(
                Style::row()
                    .w_fill()
                    .p(tokens::lg())
                    .gap(tokens::md())
                    .items_center()
                    .bg(theme.muted.alpha(0.5)),
            )
            .children(|ui| {
                let tile_bg = if project.enabled {
                    theme.accent.alpha(0.12)
                } else {
                    theme.muted
                };
                ui.container(
                    Style::row()
                        .w(32.0)
                        .h(32.0)
                        .justify_center()
                        .items_center()
                        .rounded(theme.radius)
                        .bg(tile_bg),
                )
                .children(|ui| {
                    ui.icon(if project.enabled {
                        IconName::Check
                    } else {
                        IconName::Pause
                    })
                    .size(16.0);
                });
                ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                    ui.text("启用此项目").font_medium();
                    ui.text(if project.enabled {
                        "关闭后仅停用此项目，其他项目继续运行"
                    } else {
                        "开启后恢复此项目的代理与健康检查"
                    })
                    .text_sm()
                    .muted();
                });
                let mut enabled = project.enabled;
                if ui
                    .switch(&mut enabled, "")
                    .aria_label("启用此项目")
                    .disabled(busy)
                    .changed()
                {
                    action = Some(Action::ToggleEnabled(enabled));
                }
            });
        }
        ui.separator();
        // Route row
        ui.row()
            .w_fill()
            .p(tokens::xl())
            .gap(tokens::lg())
            .items_center()
            .children(|ui| {
                ui.column()
                    .w(cpui::Sizing::Percent(0.5))
                    .gap(tokens::xs())
                    .children(|ui| {
                        ui.text("本地代理入口").text_sm().muted();
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            ui.text(project_entry_url(&project))
                                .mono()
                                .selectable()
                                .text_sm();
                            if super::copy_button(
                                ui,
                                &project_entry_url(&project),
                                "复制本地代理入口",
                            ) {}
                        });
                    });
                ui.icon(IconName::ArrowRight).size(18.0);
                ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                    ui.row().items_center().gap(tokens::sm()).children(|ui| {
                        ui.text("转发至后端").text_sm().muted();
                        if project.environments.contains_key(&project.current) {
                            ui.badge(&project.current).primary();
                        }
                    });
                    ui.row().items_center().gap(tokens::sm()).children(|ui| {
                        let addr = project
                            .environments
                            .get(&project.current)
                            .map(|env| env.addr.as_str())
                            .unwrap_or("尚未选择环境");
                        ui.text(addr).mono().selectable().text_sm();
                        if let Some(env) = project.environments.get(&project.current) {
                            if super::copy_button(ui, &env.addr, "复制当前后端地址") {}
                        }
                    });
                });
            });
        let notice = notice_for(&project, state, is_active, status_known);
        if let Some(notice) = notice {
            ui.separator();
            ui.container(
                Style::row()
                    .w_fill()
                    .p(tokens::lg())
                    .gap(tokens::md())
                    .items_center(),
            )
            .children(|ui| {
                ui.icon(IconName::Info).size(16.0);
                ui.text(notice).text_sm().muted().w_fill();
                if status_known && !is_active && can_manage_caddy {
                    if ui
                        .button("启动引擎")
                        .icon(IconName::Play)
                        .small()
                        .loading(caddy_busy)
                        .disabled(busy || caddy_busy)
                        .clicked()
                    {
                        action = Some(Action::StartCaddy);
                    }
                }
                if is_active && state == ProjectState::Unconfigured {
                    let has_envs = !project.environments.is_empty();
                    if ui
                        .button(if has_envs {
                            "选择环境"
                        } else {
                            "添加第一个环境"
                        })
                        .icon(if has_envs {
                            IconName::ArrowRight
                        } else {
                            IconName::Plus
                        })
                        .small()
                        .disabled(busy)
                        .clicked()
                    {
                        action = Some(Action::AddEnv);
                    }
                }
            });
        }
    });

    // ---- Environments ----
    ui.column().w_fill().gap(tokens::lg()).children(|ui| {
        ui.row().w_fill().items_center().justify_between().gap(tokens::lg()).children(|ui| {
            ui.column().gap(tokens::xs()).children(|ui| {
                ui.row().items_center().gap(tokens::md()).children(|ui| {
                    ui.heading("后端环境");
                    ui.badge(project.environments.len().to_string());
                });
                let hint = if caddy_status.is_none() {
                    "正在确认引擎状态。"
                } else if !is_active {
                    "添加、编辑或切换环境前，请先启动 Caddy 引擎。"
                } else if project.enabled {
                    "当前选择置顶；切换后会重新核实管理接口中的实际路由，确认前不显示为当前转发。"
                } else {
                    "项目已停用，选择环境后需启用项目才会转发请求。"
                };
                ui.text(hint).text_sm().muted();
            });
            ui.row().items_center().gap(tokens::md()).children(|ui| {
                let mut query = app.env_query.clone();
                if ui
                    .text_input(&mut query)
                    .placeholder("搜索环境或地址…")
                    .aria_label("搜索环境或地址")
                    .icon(IconName::Search)
                    .clearable()
                    .small()
                    .w(210.0)
                    .changed()
                {
                    app.env_query = query;
                }
                if ui
                    .button("添加环境")
                    .icon(IconName::Plus)
                    .outline()
                    .small()
                    .clicked()
                {
                    action = Some(Action::AddEnv);
                }
            });
        });

        let environments: Vec<(String, Environment)> = {
            let mut list: Vec<(String, Environment)> = project
                .environments
                .iter()
                .map(|(name, env)| (name.clone(), env.clone()))
                .collect();
            list.sort_by(|(a_name, _), (b_name, _)| {
                let a_active = *a_name == project.current;
                let b_active = *b_name == project.current;
                b_active
                    .cmp(&a_active)
                    .then_with(|| a_name.cmp(b_name))
            });
            list
        };
        let unhealthy_count = if project.enabled {
            environments
                .iter()
                .filter(|(name, env)| {
                    health_check_enabled(&settings, &project, name, env)
                        && health_statuses
                            .get(&project.name)
                            .and_then(|map| map.get(name))
                            .is_some_and(|status| !status.healthy)
                })
                .count()
        } else {
            0
        };
        let mut filter = app.env_filter;
        let all_label = format!("全部环境  {}", environments.len());
        let active_label = format!(
            "当前选择  {}",
            usize::from(project.environments.contains_key(&project.current))
        );
        let unhealthy_label = format!("连接异常  {unhealthy_count}");
        if ui
            .segmented(&mut filter)
            .small()
            .children(|group| {
                group.item(EnvFilter::All, all_label);
                group.item(EnvFilter::Active, active_label);
                group.item(EnvFilter::Unhealthy, unhealthy_label);
            })
        {
            app.env_filter = filter;
        }
        let query = app.env_query.trim().to_lowercase();
        let filtered: Vec<(String, Environment)> = environments
            .into_iter()
            .filter(|(name, env)| {
                let filter_ok = match app.env_filter {
                    EnvFilter::All => true,
                    EnvFilter::Active => project.current == *name,
                    EnvFilter::Unhealthy => {
                        health_check_enabled(&settings, &project, name, env)
                            && health_statuses
                                .get(&project.name)
                                .and_then(|map| map.get(name))
                                .is_some_and(|status| !status.healthy)
                    }
                };
                let query_ok = query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || env.desc.to_lowercase().contains(&query)
                    || env.addr.to_lowercase().contains(&query);
                filter_ok && query_ok
            })
            .collect();

        let total_envs = project.environments.len();
        if filtered.is_empty() {
            let empty_title = if total_envs == 0 {
                "给项目添加第一个环境"
            } else if app.env_filter == EnvFilter::Unhealthy && app.env_query.is_empty() {
                if project.enabled {
                    "当前没有连接异常的环境"
                } else {
                    "项目已停用，健康检查已暂停"
                }
            } else {
                "没有找到匹配的环境"
            };
            let description = if total_envs == 0 {
                "填写环境名称和后端地址，第一个环境会自动选中。"
            } else if app.env_filter == EnvFilter::Unhealthy && app.env_query.is_empty() {
                "可在全部环境中查看每个后端的检查状态。"
            } else {
                "试试其他关键词，或清除筛选查看全部环境。"
            };
            ui.empty(empty_title)
                .icon(if total_envs == 0 { IconName::Layers } else { IconName::Search })
                .description(description)
                .children(|ui| {
                    if ui
                        .button(if total_envs == 0 { "添加环境" } else { "查看全部环境" })
                        .outline()
                        .small()
                        .clicked()
                    {
                        if total_envs == 0 {
                            action = Some(Action::AddEnv);
                        } else {
                            app.env_query.clear();
                            app.env_filter = EnvFilter::All;
                        }
                    }
                });
        } else {
            ui.grid(370.0).w_fill().gap(tokens::lg()).children(|ui| {
                for (name, environment) in &filtered {
                    let is_current = project.current == *name;
                    let health_status = health_statuses
                        .get(&project.name)
                        .and_then(|map| map.get(name));
                    let check_enabled =
                        health_check_enabled(&settings, &project, name, environment);
                    let switching = switching_env
                        .as_ref()
                        .is_some_and(|(p, e)| *p == project.name && e == name);
                    let card_disabled = switching_env.is_some()
                        || changing_project.is_some()
                        || caddy_busy;
                    environment_card(
                        ui,
                        &project,
                        name,
                        environment,
                        is_current,
                        state,
                        is_active,
                        status_known,
                        health_status,
                        check_enabled,
                        switching,
                        card_disabled,
                        &mut action,
                    );
                }
            });
        }

        // Switch history
        let records: Vec<_> = switch_history
            .iter()
            .filter(|record| record.project == project.name)
            .cloned()
            .collect();
        if !records.is_empty() {
            let previous = previous_switch(&project, &records).cloned();
            let card_disabled = switching_env.is_some()
                || changing_project.is_some()
                || caddy_busy;
            ui.card().p(tokens::xl()).gap(tokens::md()).w_fill().children(|ui| {
                ui.row().w_fill().items_start().justify_between().gap(tokens::lg()).children(|ui| {
                    ui.column().gap(tokens::xxs()).children(|ui| {
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            ui.icon(IconName::History).size(16.0);
                            ui.heading("切换历史");
                        });
                        ui.text(format!(
                            "本项目最近 {} 次切换；全部历史最多保留 20 条，失败或取消的切换不会记录。",
                            records.len()
                        ))
                        .text_sm()
                        .muted();
                    });
                    if let Some(previous) = &previous {
                        if ui
                            .button(format!("切回 {}", previous.from))
                            .icon(IconName::Undo)
                            .outline()
                            .small()
                            .disabled(card_disabled || !is_active || !status_known || previous.from.is_empty())
                            .clicked()
                        {
                            action = Some(Action::Rollback(previous.from.clone()));
                        }
                    }
                });
                ui.separator();
                for record in records.iter().take(5) {
                    ui.row().w_fill().items_center().justify_between().gap(tokens::md()).children(|ui| {
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            ui.text(if record.from.is_empty() { "未选择" } else { &record.from })
                                .muted();
                            ui.icon(IconName::ArrowRight).size(13.0);
                            ui.text(&record.to).font_medium();
                        });
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            match record.result {
                                crate::model::SwitchResult::Applied => {
                                    ui.badge("已应用");
                                }
                                crate::model::SwitchResult::Saved => {
                                    ui.badge("仅保存").tone(Tone::Warning);
                                }
                            }
                            ui.text(format_datetime(&record.at)).text_sm().muted();
                        });
                    });
                }
            });
        }
    });

    match action {
        Some(Action::SwitchEnv(name)) => app.request_switch(&project.name, &name),
        Some(Action::EditProject) => {
            app.open_edit_project();
            ui.open_dialog("project");
        }
        Some(Action::TogglePinned) => app.toggle_pinned(),
        Some(Action::RestartProxy) => app.restart_proxy(),
        Some(Action::ToggleEnabled(enabled)) => {
            app.set_project_enabled(project.name.clone(), enabled)
        }
        Some(Action::ViewRequests) => app.open_requests(Some(project.name.clone())),
        Some(Action::StartCaddy) => app.caddy_action(crate::app::CaddyAction::Start),
        Some(Action::AddEnv) => {
            app.open_add_env();
            ui.open_dialog("env");
        }
        Some(Action::EditEnv(name)) => {
            app.open_edit_env(&name);
            ui.open_dialog("env");
        }
        Some(Action::DuplicateEnv(name)) => {
            app.open_duplicate_env(&name);
            ui.open_dialog("env");
        }
        Some(Action::DeleteEnv(name)) => app.request_delete_env_from_card(&project.name, &name),
        Some(Action::Rollback(environment)) => app.request_switch(&project.name, &environment),
        None => {}
    }
}

fn state_tone(state: ProjectState) -> Tone {
    match state {
        ProjectState::Running => Tone::Success,
        ProjectState::Unmatched
        | ProjectState::Unconfirmed
        | ProjectState::Unknown
        | ProjectState::Unconfigured => Tone::Warning,
        _ => Tone::Neutral,
    }
}

fn notice_for(
    project: &Project,
    state: ProjectState,
    is_active: bool,
    status_known: bool,
) -> Option<String> {
    if !status_known {
        return Some("正在确认引擎状态，请稍候。".into());
    }
    if !is_active {
        return Some("Caddy 引擎已停止。启动后，已启用的项目才会接收请求。".into());
    }
    match state {
        ProjectState::Disabled => {
            Some("此项目已停用，不会转发请求或检查后端。环境配置会保留。".into())
        }
        ProjectState::Unconfigured => Some(if project.environments.is_empty() {
            "先添加一个后端环境，即可开始使用这个代理入口。".into()
        } else {
            "还没有选择转发目标，请从下方选择一个环境。".into()
        }),
        ProjectState::Unmatched => Some(
            "管理接口在线，但没有与此项目当前配置一致的转发路由。可点击「重载配置」写入，外部实例需逐次确认。"
                .into(),
        ),
        ProjectState::Unknown => Some(
            "无法读取管理接口的当前配置，转发状态未确认。请检查管理地址和服务状态。"
                .into(),
        ),
        ProjectState::Unconfirmed => {
            Some("正在等待最新的路由确认结果，完成前不会显示为正在转发。".into())
        }
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn environment_card(
    ui: &mut Ui<'_>,
    project: &Project,
    name: &str,
    environment: &Environment,
    is_current: bool,
    state: ProjectState,
    is_caddy_active: bool,
    status_known: bool,
    health_status: Option<&crate::model::HealthStatus>,
    health_check_enabled: bool,
    switching: bool,
    disabled: bool,
    action: &mut Option<Action>,
) {
    let theme = ui.theme();
    let serving = is_current && state == ProjectState::Running;
    let visual = crate::domain::resolve_entity_icon(
        environment.icon.as_deref(),
        crate::domain::environment_fallback(name),
    );
    let card_style = if is_current {
        Style::column()
            .p(tokens::xl())
            .gap(tokens::lg())
            .w_fill()
            .bg(theme.accent.alpha(0.04))
            .border(1, theme.accent.alpha(0.55))
            .rounded(theme.radius_lg)
    } else {
        Style::column()
            .p(tokens::xl())
            .gap(tokens::lg())
            .w_fill()
            .bg(theme.surface)
            .border(1, theme.border)
            .rounded(theme.radius_lg)
    };
    ui.container(card_style).children(|ui| {
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .gap(tokens::md())
            .children(|ui| {
                ui.row().items_center().gap(tokens::sm()).children(|ui| {
                    if is_current {
                        let label = if serving {
                            "正在使用 · 当前转发"
                        } else {
                            "已选择 · 待生效"
                        };
                        ui.badge(label).primary().icon(IconName::Check);
                    } else {
                        ui.badge("未使用");
                    }
                    if environment.protected {
                        ui.badge("受保护")
                            .tone(Tone::Warning)
                            .icon(IconName::ShieldCheck)
                            .tooltip("切换到此环境前需要再次确认后端地址");
                    }
                });
                let more = ui
                    .button("")
                    .icon(IconName::More)
                    .icon_only()
                    .ghost()
                    .small()
                    .tooltip(format!("打开环境 {name} 的更多操作"))
                    .aria_label(format!("打开环境 {name} 的更多操作"))
                    .response();
                ui.dropdown_menu(&more).align(Align::End).children(|ui| {
                    if ui.menu_item("编辑环境").icon(IconName::Edit).clicked() {
                        *action = Some(Action::EditEnv(name.to_string()));
                    }
                    if ui.menu_item("复制环境").icon(IconName::Copy).clicked() {
                        *action = Some(Action::DuplicateEnv(name.to_string()));
                    }
                    ui.menu_separator();
                    if ui
                        .menu_item(if is_current {
                            "当前环境不可删除"
                        } else {
                            "删除环境"
                        })
                        .icon(IconName::Trash)
                        .danger()
                        .disabled(is_current)
                        .clicked()
                    {
                        *action = Some(Action::DeleteEnv(name.to_string()));
                    }
                });
            });
        ui.row()
            .w_fill()
            .items_start()
            .gap(tokens::md())
            .children(|ui| {
                super::icon_tile(ui, &visual, 38.0, 20.0, Tone::Accent);
                ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                    ui.text(name).font_semibold();
                    ui.text(if environment.desc.is_empty() {
                        "未添加环境描述"
                    } else {
                        &environment.desc
                    })
                    .text_sm()
                    .muted()
                    .truncate();
                });
            });
        if is_current {
            let note = if serving {
                "请求将转发至此环境"
            } else if !project.enabled {
                "启用项目后生效"
            } else if state == ProjectState::Checking {
                "正在确认引擎状态"
            } else if state == ProjectState::Unmatched {
                "配置未生效 · 管理接口中没有匹配的转发路由"
            } else if state == ProjectState::Unknown {
                "无法确认转发状态 · 管理接口不可达或无法读取"
            } else if state == ProjectState::Unconfirmed {
                "尚未核实最新的转发状态"
            } else if state == ProjectState::Unconfigured {
                "选择此环境后生效"
            } else {
                "启动引擎后生效"
            };
            ui.text(note).text_sm().muted();
        }
        // Backend address box
        ui.container(
            Style::column()
                .w_fill()
                .p(tokens::md())
                .gap(tokens::xs())
                .bg(theme.muted.alpha(0.55))
                .rounded(theme.radius),
        )
        .children(|ui| {
            ui.row()
                .w_fill()
                .justify_between()
                .items_center()
                .children(|ui| {
                    ui.text("后端地址").text_sm().muted();
                    let secure = environment.addr.starts_with("https://");
                    ui.row().items_center().gap(tokens::xs()).children(|ui| {
                        if secure {
                            ui.icon(IconName::Lock).size(11.0);
                        }
                        ui.text(if secure { "HTTPS" } else { "HTTP" })
                            .text_sm()
                            .muted();
                    });
                });
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::sm())
                .children(|ui| {
                    ui.text(&environment.addr)
                        .mono()
                        .text_sm()
                        .selectable()
                        .w_fill();
                    if super::copy_button(
                        ui,
                        &environment.addr,
                        &format!("复制环境 {name} 的后端地址"),
                    ) {}
                });
        });
        if health_status.is_some_and(|status| !status.healthy) {
            if let Some(error) = health_status.and_then(|status| status.error.as_deref()) {
                ui.alert(error).danger().title("后端连接异常，查看原因");
            }
        }
        ui.separator();
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .gap(tokens::md())
            .children(|ui| {
                ui.column().gap(tokens::xxs()).children(|ui| {
                    let checking = project.enabled && health_check_enabled;
                    let is_healthy = checking
                        .then(|| health_status.map(|status| status.healthy))
                        .flatten();
                    let (label, tone) = if !project.enabled {
                        ("项目已停用", Tone::Neutral)
                    } else if !checking {
                        ("未启用检查", Tone::Neutral)
                    } else {
                        match is_healthy {
                            None => ("待检测", Tone::Neutral),
                            Some(true) => ("连接正常", Tone::Success),
                            Some(false) => ("连接异常", Tone::Danger),
                        }
                    };
                    ui.row().items_center().gap(tokens::sm()).children(|ui| {
                        ui.badge(label).tone(tone);
                        if let Some(latency) = health_status
                            .filter(|_| is_healthy == Some(true))
                            .map(|status| status.latency_ms)
                        {
                            ui.text(format!("{latency} ms")).text_sm().muted();
                        }
                    });
                    let detail = if !checking {
                        "健康检查已暂停".to_string()
                    } else if let Some(status) = health_status {
                        format!(
                            "{} 检查 · 自动检测后端可用性",
                            status.last_check.with_timezone(&Local).format("%H:%M:%S")
                        )
                    } else {
                        "自动检测后端可用性".into()
                    };
                    ui.text(detail).text_sm().muted();
                });
                if is_current {
                    ui.badge(if serving {
                        "正在使用"
                    } else {
                        "已选择 · 待生效"
                    })
                    .primary()
                    .icon(IconName::Check);
                } else {
                    let label = if switching {
                        "正在切换"
                    } else if !status_known {
                        "等待引擎状态"
                    } else if !is_caddy_active {
                        "启动引擎后切换"
                    } else if environment.protected {
                        "确认后切换"
                    } else if project.enabled {
                        "切换到此环境"
                    } else {
                        "选择此环境"
                    };
                    let button = ui
                        .button(label)
                        .icon(if environment.protected {
                            IconName::ShieldCheck
                        } else {
                            IconName::ArrowLeftRight
                        })
                        .outline()
                        .small()
                        .disabled(disabled || switching || !is_caddy_active || !status_known)
                        .loading(switching);
                    if button.clicked() {
                        *action = Some(Action::SwitchEnv(name.to_string()));
                    }
                }
            });
    });
}
