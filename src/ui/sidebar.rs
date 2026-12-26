use super::tokens;
use crate::app::{CaddyAction, DesktopApp, View};
use crate::domain::resolve_entity_icon;
use cpui::{IconName, Shortcut, Style, Tone, Ui};

#[derive(Clone, PartialEq, Eq)]
enum NavTarget {
    Overview,
    DevServices,
    Logs,
    Project(String),
}

impl NavTarget {
    fn from_app(app: &DesktopApp) -> Self {
        match app.view {
            View::Overview => Self::Overview,
            View::DevServices => Self::DevServices,
            View::Logs => Self::Logs,
            View::Project => Self::Project(app.selected_project.clone().unwrap_or_default()),
        }
    }
}

const EXPANDED_WIDTH: f32 = 260.0;
const COLLAPSED_WIDTH: f32 = 48.0;

pub fn width(open: bool) -> f32 {
    if open {
        EXPANDED_WIDTH
    } else {
        COLLAPSED_WIDTH
    }
}

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if ui.shortcut_pressed(Shortcut::command('b')) {
        app.prefs.sidebar_open = !app.prefs.sidebar_open;
        app.save_prefs();
    }
    let theme = ui.theme();
    let open = app.prefs.sidebar_open;
    let width = width(open);
    ui.container(Style::column().w(width).h_fill().bg(theme.surface))
        .children(|ui| {
            ui.column().w_fill().h_fill().children(|ui| {
                draw_brand(app, ui, open);
                ui.separator();
                ui.scroll().w_fill().h_fill().children(|ui| {
                    ui.column()
                        .w_fill()
                        .p(tokens::md())
                        .gap(tokens::xs())
                        .children(|ui| draw_navigation(app, ui, open));
                });
                ui.separator();
                draw_footer(app, ui, open);
            });
        });
}

fn draw_brand(app: &mut DesktopApp, ui: &mut Ui<'_>, open: bool) {
    let theme = ui.theme();
    let height = theme.control_height + theme.spacing * 3.0;
    ui.container(
        Style::row()
            .w_fill()
            .h(height)
            .px(tokens::md())
            .gap(tokens::md())
            .items_center(),
    )
    .children(|ui| {
        if open {
            if let Ok(bitmap) =
                cpui::Bitmap::from_png(include_bytes!("../../assets/icons/128x128.png"))
            {
                ui.image(&bitmap).size(34.0, 34.0);
            } else {
                ui.icon(IconName::Cube).size(28.0);
            }
            ui.column().gap(tokens::xxs()).children(|ui| {
                ui.text("BackSwitch").font_semibold();
                ui.text("固定入口 · 环境切换").text_sm().muted();
            });
            ui.spacer();
            if ui
                .button("")
                .icon(IconName::SidebarCollapsed)
                .icon_only()
                .ghost()
                .small()
                .tooltip("收起导航（Ctrl/⌘+B）")
                .aria_label("收起导航")
                .clicked()
            {
                app.prefs.sidebar_open = false;
                app.save_prefs();
            }
        } else {
            if ui
                .button("")
                .icon(IconName::Sidebar)
                .icon_only()
                .ghost()
                .tooltip("展开导航（Ctrl/⌘+B）")
                .aria_label("展开导航")
                .clicked()
            {
                app.prefs.sidebar_open = true;
                app.save_prefs();
            }
        }
    });
}

fn draw_navigation(app: &mut DesktopApp, ui: &mut Ui<'_>, open: bool) {
    let initial = NavTarget::from_app(app);
    let mut target = initial.clone();
    if open {
        ui.sidebar_label("工作空间");
    }
    {
        let item = ui
            .sidebar_item(
                &mut target,
                NavTarget::Overview,
                if open { "项目总览" } else { "" },
            )
            .icon(IconName::Home);
        let item = if open {
            item
        } else {
            item.tooltip("项目总览").aria_label("项目总览")
        };
        drop(item);
    }
    {
        let item = ui
            .sidebar_item(
                &mut target,
                NavTarget::DevServices,
                if open { "开发服务" } else { "" },
            )
            .icon(IconName::Code);
        let item = if open {
            item
        } else {
            item.tooltip("开发服务").aria_label("开发服务")
        };
        drop(item);
    }
    {
        let item = ui
            .sidebar_item(
                &mut target,
                NavTarget::Logs,
                if open { "运行日志" } else { "" },
            )
            .icon(IconName::Terminal);
        let item = if open {
            item
        } else {
            item.tooltip("运行日志").aria_label("运行日志")
        };
        drop(item);
    }
    ui.separator();
    if open {
        ui.row()
            .w_fill()
            .items_center()
            .pr(tokens::md())
            .children(|ui| {
                ui.sidebar_label(format!("我的项目 · {}", app.projects.len()));
                if ui
                    .button("")
                    .icon(IconName::Plus)
                    .icon_only()
                    .ghost()
                    .small()
                    .tooltip("添加项目")
                    .aria_label("添加项目")
                    .clicked()
                {
                    open_add_project(app, ui);
                }
            });
        if !app.projects.is_empty() {
            let mut query = app.project_query.clone();
            if ui
                .text_input(&mut query)
                .placeholder("搜索项目或端口")
                .aria_label("搜索项目或端口")
                .small()
                .clearable()
                .w_fill()
                .changed()
            {
                app.project_query = query;
            }
        }
    } else if ui
        .button("")
        .icon(IconName::Plus)
        .icon_only()
        .ghost()
        .tooltip("添加项目")
        .aria_label("添加项目")
        .clicked()
    {
        open_add_project(app, ui);
    }

    let query = app.project_query.trim().to_lowercase();
    let projects: Vec<crate::model::Project> = app
        .projects
        .iter()
        .filter(|project| {
            query.is_empty()
                || project.name.to_lowercase().contains(&query)
                || project.desc.to_lowercase().contains(&query)
                || project.listen.to_lowercase().contains(&query)
        })
        .cloned()
        .collect();
    for project in &projects {
        let state = app.project_state(project);
        let visual = resolve_entity_icon(project.icon.as_deref(), "folder");
        let label = if open {
            let emoji = visual
                .emoji
                .as_ref()
                .map(|emoji| format!("{emoji} "))
                .unwrap_or_default();
            format!("{}{}", emoji, project.name)
        } else if let Some(emoji) = &visual.emoji {
            emoji.clone()
        } else {
            String::new()
        };
        let tooltip = format!("{} · {} · {}", project.name, state.label(), project.listen);
        let item = ui
            .sidebar_item(
                &mut target,
                NavTarget::Project(project.name.clone()),
                &label,
            )
            .tooltip(&tooltip)
            .aria_label(format!("配置项目 {}", project.name));
        let item = if visual.emoji.is_none() {
            item.icon(visual.icon)
        } else {
            item
        };
        drop(item);
    }
    if target != initial {
        match target {
            NavTarget::Overview => app.view = View::Overview,
            NavTarget::DevServices => app.view = View::DevServices,
            NavTarget::Logs => {
                app.view = View::Logs;
                app.logs_ui.project_filter = None;
            }
            NavTarget::Project(name) => app.select_project(&name),
        }
    }
    if open && !app.projects.is_empty() && projects.is_empty() {
        ui.column()
            .w_fill()
            .p(tokens::md())
            .items_center()
            .gap(tokens::xs())
            .children(|ui| {
                ui.text("没有匹配的项目").text_sm().muted();
                if ui.button("清除搜索").link().small().clicked() {
                    app.project_query.clear();
                }
            });
    }
    if open && app.projects.is_empty() {
        ui.container(Style::row().px(tokens::md())).children(|ui| {
            ui.text("创建项目后，可在这里快速切换。").text_sm().muted();
        });
    }
    if open {
        if ui
            .button("新建项目")
            .icon(IconName::Plus)
            .ghost()
            .small()
            .w_fill()
            .clicked()
        {
            open_add_project(app, ui);
        }
    }
}

fn open_add_project(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    app.open_add_project();
    ui.open_dialog("project");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FooterAction {
    None,
    Logs,
    Update,
    Settings,
}

fn draw_footer(app: &mut DesktopApp, ui: &mut Ui<'_>, open: bool) {
    ui.column()
        .w_fill()
        .p(tokens::md())
        .gap(tokens::sm())
        .children(|ui| {
            let caddy = app.caddy_status.clone();
            let known = caddy.is_some();
            let active = app.is_caddy_active();
            let managed = caddy.as_ref().is_some_and(|status| status.managed);
            let can_manage = app.can_manage_caddy();
            let busy = app.caddy_action.is_some();
            let mut target = FooterAction::None;
            if open {
                ui.card().p(tokens::xl()).gap(tokens::sm()).children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::sm())
                        .children(|ui| {
                            ui.icon(IconName::Server).size(16.0);
                            ui.text("Caddy 引擎").font_medium();
                            ui.spacer();
                            if !known {
                                ui.badge("正在获取");
                            } else if active {
                                ui.badge("运行中").tone(Tone::Success);
                            } else {
                                ui.badge("已停止");
                            }
                        });
                    if can_manage && known {
                        ui.row().w_fill().gap(tokens::sm()).children(|ui| {
                            let (action, label) = if managed {
                                (CaddyAction::Stop, "停止")
                            } else {
                                (CaddyAction::Start, "启动")
                            };
                            if ui
                                .button(label)
                                .small()
                                .outline()
                                .w_fill()
                                .disabled(busy)
                                .loading(app.caddy_action == Some(action))
                                .clicked()
                            {
                                app.caddy_action(action);
                            }
                            if active
                                && ui
                                    .button("重启")
                                    .small()
                                    .outline()
                                    .w_fill()
                                    .disabled(busy)
                                    .loading(app.caddy_action == Some(CaddyAction::Restart))
                                    .clicked()
                            {
                                app.caddy_action(CaddyAction::Restart);
                            }
                        });
                    }
                });
                ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                    ui.sidebar_item(&mut target, FooterAction::Update, "应用更新")
                        .icon(IconName::Download);
                    ui.sidebar_item(&mut target, FooterAction::Settings, "设置")
                        .icon(IconName::Settings);
                });
                ui.row()
                    .w_fill()
                    .px(tokens::sm())
                    .justify_between()
                    .children(|ui| {
                        ui.text("BackSwitch").text_sm().muted();
                        ui.text(format!("v{}", env!("CARGO_PKG_VERSION")))
                            .text_sm()
                            .muted();
                    });
            } else {
                ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                    ui.sidebar_item(&mut target, FooterAction::Logs, "")
                        .icon(IconName::Server)
                        .tooltip(if active {
                            "Caddy 运行中"
                        } else {
                            "Caddy 已停止"
                        })
                        .aria_label("查看 Caddy 运行日志");
                    ui.sidebar_item(&mut target, FooterAction::Update, "")
                        .icon(IconName::Download)
                        .tooltip("应用更新")
                        .aria_label("应用更新");
                    ui.sidebar_item(&mut target, FooterAction::Settings, "")
                        .icon(IconName::Settings)
                        .tooltip("设置")
                        .aria_label("设置");
                });
            }
            match target {
                FooterAction::None => {}
                FooterAction::Logs => app.view = View::Logs,
                FooterAction::Update => {
                    app.update.dialog_open = true;
                    ui.open_dialog("update");
                }
                FooterAction::Settings => {
                    app.open_settings();
                    ui.open_dialog("settings");
                }
            }
        });
}

pub fn draw_header(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let theme = ui.theme();
    let view = app.view;
    let title = match view {
        View::Overview => "项目总览".to_string(),
        View::DevServices => "开发服务".to_string(),
        View::Logs => "运行日志".to_string(),
        View::Project => app
            .current_project()
            .map(|project| project.name.clone())
            .unwrap_or_else(|| "项目配置".into()),
    };
    let header_height = theme.control_height + theme.spacing * 3.0;
    ui.container(
        Style::row()
            .w_fill()
            .h(header_height)
            .px(tokens::xxxl())
            .gap(tokens::lg())
            .items_center()
            .bg(theme.surface),
    )
    .children(|ui| {
        let mut go_overview = false;
        ui.breadcrumb().children(|path| {
            if path.item("工作空间").clicked() {
                go_overview = true;
            }
            path.current(&title);
        });
        if go_overview {
            app.view = View::Overview;
        }
        ui.spacer();
        ui.badge("实时更新")
            .tone(Tone::Success)
            .icon(IconName::Success);
        if ui
            .button("")
            .icon(IconName::Sync)
            .icon_only()
            .ghost()
            .small()
            .tooltip("刷新工作台")
            .aria_label("刷新工作台")
            .loading(app.refreshing)
            .disabled(app.refreshing)
            .clicked()
        {
            app.refresh_workbench();
        }
        ui.vertical_separator();
        let (theme_icon, current_label, next_theme, next_label) = match app.prefs.appearance() {
            cpui::Appearance::Light => (IconName::Sun, "明亮", cpui::Appearance::Dark, "暗黑"),
            cpui::Appearance::Dark => {
                (IconName::Moon, "暗黑", cpui::Appearance::System, "跟随系统")
            }
            cpui::Appearance::System => (
                IconName::Monitor,
                "跟随系统",
                cpui::Appearance::Light,
                "明亮",
            ),
        };
        if ui
            .button("")
            .icon(theme_icon)
            .icon_only()
            .ghost()
            .small()
            .tooltip(format!("主题：{current_label}（点击切换为{next_label}）"))
            .aria_label(format!("当前主题：{current_label}，点击切换主题"))
            .clicked()
        {
            app.update_prefs_appearance(next_theme, ui);
        }
    });
    ui.separator();
}
