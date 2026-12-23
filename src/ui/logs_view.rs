use super::tokens;
use crate::app::DesktopApp;
use crate::domain::format_latency;
use crate::logs::{
    category_label, filter_logs, filter_requests, format_log_text, format_time, group_logs,
    log_identity, proxy_request,
};
use crate::model::{LogEntry, LogSource};
use cpui::{IconName, Style, Tone, Ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogTab {
    #[default]
    Requests,
    Logs,
}

#[derive(Debug, Clone)]
pub struct LogsUiState {
    pub tab: LogTab,
    pub project_filter: Option<String>,
    pub source: LogSource,
    pub level: String,
    pub show_routine: bool,
    pub group_repeated: bool,
    pub query: String,
    pub request_query: String,
    pub failures_only: bool,
    pub selected_log: Option<String>,
}

impl Default for LogsUiState {
    fn default() -> Self {
        Self {
            tab: LogTab::Requests,
            project_filter: None,
            source: LogSource::Runtime,
            level: "all".into(),
            show_routine: false,
            group_repeated: true,
            query: String::new(),
            request_query: String::new(),
            failures_only: false,
            selected_log: None,
        }
    }
}

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let mut action = Action::default();

    ui.row()
        .w_fill()
        .items_start()
        .justify_between()
        .gap(tokens::lg())
        .children(|ui| {
            super::page_header(
                ui,
                "运行日志",
                "查看代理请求记录，并按来源、级别与关键词检索 Caddy 引擎和软件日志。",
            );
            ui.row().items_center().gap(tokens::md()).children(|ui| {
                if ui
                    .button("刷新日志")
                    .icon(IconName::Sync)
                    .outline()
                    .small()
                    .loading(app.logs_loading)
                    .disabled(app.logs_loading)
                    .clicked()
                {
                    action.refresh = true;
                }
            });
        });

    if let Some(error) = app.logs_error.clone() {
        ui.alert(error).danger().title("无法读取日志");
    }

    let request_count = app
        .logs
        .entries
        .iter()
        .filter(|entry| proxy_request(entry).is_some())
        .count();
    let total_logs = app.logs.entries.len();
    let mut tab = app.logs_ui.tab;
    let tabs = [
        (LogTab::Requests, format!("请求记录  {request_count}")),
        (LogTab::Logs, format!("运行日志  {total_logs}")),
    ];
    if ui.tabs(&mut tab, &tabs).line().changed() {
        app.logs_ui.tab = tab;
    }

    match tab {
        LogTab::Requests => draw_requests(app, ui, &mut action),
        LogTab::Logs => draw_logs(app, ui, &mut action),
    }

    if action.refresh {
        app.refresh_logs();
    }
    if let Some(source) = action.clear {
        app.clear_logs(source);
    }
    if let Some(query) = action.project_filter {
        app.logs_ui.project_filter = query;
    }
    draw_log_detail(app, ui);
}

#[derive(Default)]
struct Action {
    refresh: bool,
    clear: Option<LogSource>,
    project_filter: Option<Option<String>>,
}

fn draw_requests(app: &mut DesktopApp, ui: &mut Ui<'_>, action: &mut Action) {
    let requests: Vec<_> = app.logs.entries.iter().filter_map(proxy_request).collect();
    let request_count = requests.len();
    let projects: Vec<String> = {
        let mut names: Vec<String> = app.projects.iter().map(|p| p.name.clone()).collect();
        for request in &requests {
            if let Some(project) = &request.project {
                if !names.contains(project) {
                    names.push(project.clone());
                }
            }
        }
        names.sort();
        names
    };
    let mut selected_project = app.logs_ui.project_filter.clone().unwrap_or_default();
    let mut query = app.logs_ui.request_query.clone();
    let mut failures_only = app.logs_ui.failures_only;
    let mut project_options: Vec<(String, String)> = vec![(String::new(), "全部项目".into())];
    for name in &projects {
        project_options.push((name.clone(), name.clone()));
    }
    ui.flow()
        .w_fill()
        .items_center()
        .gap(tokens::md())
        .children(|ui| {
            if ui
                .select(&mut selected_project, &project_options)
                .small()
                .w(150.0)
                .aria_label("按项目筛选请求")
                .changed()
            {
                action.project_filter =
                    Some((!selected_project.is_empty()).then(|| selected_project.clone()));
            }
            if ui
                .text_input(&mut query)
                .placeholder("搜索路径、方法、状态码或后端…")
                .aria_label("搜索请求记录")
                .icon(IconName::Search)
                .clearable()
                .small()
                .w(260.0)
                .changed()
            {
                app.logs_ui.request_query = query.clone();
            }
            if ui
                .checkbox(&mut failures_only, "仅异常请求（4xx / 5xx）")
                .changed()
            {
                app.logs_ui.failures_only = failures_only;
            }
            ui.spacer();
            let clearing_caddy = app.logs_clearing == Some(LogSource::Caddy);
            if ui
                .button("清空请求记录")
                .icon(IconName::Trash)
                .ghost()
                .small()
                .loading(clearing_caddy)
                .disabled(clearing_caddy || request_count == 0)
                .clicked()
            {
                action.clear = Some(LogSource::Caddy);
            }
        });

    let project_filter = app.logs_ui.project_filter.as_deref();
    let filtered = filter_requests(
        &requests,
        project_filter,
        app.logs_ui.request_query.trim(),
        app.logs_ui.failures_only,
    );
    let mut rows: Vec<&crate::logs::ProxyRequest> = filtered;
    rows.reverse();

    if rows.is_empty() {
        let empty_title = if requests.is_empty() {
            "还没有捕获到代理请求"
        } else {
            "没有匹配的请求记录"
        };
        let description = if requests.is_empty() {
            if app.settings.logs.requests_enabled {
                "请求记录来自 Caddy 访问日志；当代理收到请求后会显示在这里。"
            } else {
                "请求日志已在设置中关闭。可在「设置 → 日志」中启用后重启 Caddy。"
            }
        } else {
            "试试更换项目筛选、清除关键词或关闭「仅异常请求」。"
        };
        ui.empty(empty_title)
            .icon(IconName::List)
            .description(description)
            .children(|ui| {
                if !requests.is_empty() && ui.button("清除筛选").outline().small().clicked() {
                    app.logs_ui.project_filter = None;
                    app.logs_ui.request_query.clear();
                    app.logs_ui.failures_only = false;
                }
            });
        return;
    }

    let (_, window_height) = ui.window_size();
    let list_height = (window_height - 300.0).max(240.0);
    let mut copy_text: Option<String> = None;
    ui.list(rows.len())
        .row_height(64.0)
        .h(list_height)
        .bordered()
        .rounded_md()
        .show(|ui, index| {
            let request = rows[index];
            let theme = ui.theme();
            let stripe = theme.background.mix(theme.foreground, 0.025);
            let background = if index % 2 == 1 {
                stripe
            } else {
                theme.background
            };
            ui.container(
                Style::row()
                    .w_fill()
                    .h_fill()
                    .px(tokens::lg())
                    .gap(tokens::md())
                    .items_center()
                    .bg(background),
            )
            .children(|ui| {
                let (status_label, status_tone) = match request.status {
                    Some(500..=599) => (request.status.unwrap().to_string(), Tone::Danger),
                    Some(400..=499) => (request.status.unwrap().to_string(), Tone::Warning),
                    Some(300..=399) => (request.status.unwrap().to_string(), Tone::Warning),
                    Some(200..=299) => (request.status.unwrap().to_string(), Tone::Success),
                    Some(status) => (status.to_string(), Tone::Neutral),
                    None => ("—".into(), Tone::Neutral),
                };
                ui.badge(&status_label).tone(status_tone);
                ui.text(&request.method)
                    .mono()
                    .font_semibold()
                    .text_sm()
                    .w(44.0);
                ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                    ui.text(&request.uri).mono().truncate();
                    let mut meta = Vec::new();
                    if let Some(project) = &request.project {
                        meta.push(format!("项目 {project}"));
                    }
                    if let Some(environment) = &request.environment {
                        meta.push(format!("环境 {environment}"));
                    }
                    if let Some(backend) = &request.backend {
                        meta.push(format!("后端 {backend}"));
                    }
                    if let Some(client) = &request.client {
                        meta.push(format!("来源 {client}"));
                    }
                    if meta.is_empty() {
                        ui.text("未记录项目元数据").text_sm().muted().truncate();
                    } else {
                        ui.text(meta.join(" · ")).text_sm().muted().truncate();
                    }
                });
                ui.column().gap(tokens::xxs()).items_end().children(|ui| {
                    ui.text(format_latency(request.duration_ms))
                        .text_sm()
                        .tabular_nums(true);
                    ui.text(format_time(&request.log.timestamp))
                        .text_sm()
                        .muted()
                        .tabular_nums(true);
                });
                let summary = format!(
                    "{} {} → {} · {} · 项目 {} · 环境 {} · 后端 {}",
                    request.method,
                    request.uri,
                    status_label,
                    format_latency(request.duration_ms),
                    request.project.as_deref().unwrap_or("-"),
                    request.environment.as_deref().unwrap_or("-"),
                    request.backend.as_deref().unwrap_or("-"),
                );
                if ui
                    .button("")
                    .icon(IconName::Copy)
                    .icon_only()
                    .ghost()
                    .small()
                    .tooltip("复制请求摘要")
                    .aria_label("复制请求摘要")
                    .clicked()
                {
                    copy_text = Some(summary);
                }
            });
        });
    if let Some(text) = copy_text {
        ui.copy_text(text);
    }
}

fn draw_logs(app: &mut DesktopApp, ui: &mut Ui<'_>, action: &mut Action) {
    let mut source = app.logs_ui.source;
    let mut level = app.logs_ui.level.clone();
    let mut query = app.logs_ui.query.clone();
    let mut show_routine = app.logs_ui.show_routine;
    let mut group_repeated = app.logs_ui.group_repeated;

    ui.flow()
        .w_fill()
        .items_center()
        .gap(tokens::md())
        .children(|ui| {
            let mut source_index = if source == LogSource::Runtime {
                0u8
            } else {
                1u8
            };
            if ui
                .segmented(&mut source_index)
                .small()
                .aria_label("日志来源")
                .children(|group| {
                    group.item(0u8, "软件日志");
                    group.item(1u8, "Caddy 日志");
                })
            {
                source = if source_index == 0 {
                    LogSource::Runtime
                } else {
                    LogSource::Caddy
                };
                app.logs_ui.source = source;
            }
            let level_options = [
                ("all", "全部级别"),
                ("problems", "仅问题"),
                ("debug", "DEBUG"),
                ("info", "INFO"),
                ("warn", "WARN"),
                ("error", "ERROR"),
            ]
            .map(|(value, label)| (value.to_string(), label));
            let level_options: Vec<(String, &str)> = level_options.to_vec();
            let mut level_value = level.clone();
            if ui
                .select(&mut level_value, &level_options)
                .small()
                .w(120.0)
                .aria_label("按级别筛选日志")
                .changed()
            {
                level = level_value;
                app.logs_ui.level = level.clone();
            }
            if ui
                .text_input(&mut query)
                .placeholder("搜索日志内容或分类…")
                .aria_label("搜索日志内容或分类")
                .icon(IconName::Search)
                .clearable()
                .small()
                .w(230.0)
                .changed()
            {
                app.logs_ui.query = query.clone();
            }
            if ui.checkbox(&mut show_routine, "显示常规轮询日志").changed() {
                app.logs_ui.show_routine = show_routine;
            }
            if ui.checkbox(&mut group_repeated, "合并重复日志").changed() {
                app.logs_ui.group_repeated = group_repeated;
            }
            ui.spacer();
            let clearing = app.logs_clearing == Some(source);
            let label = if source == LogSource::Runtime {
                "清空软件日志"
            } else {
                "清空 Caddy 日志"
            };
            if ui
                .button(label)
                .icon(IconName::Trash)
                .ghost()
                .small()
                .loading(clearing)
                .disabled(clearing || app.logs.entries.is_empty())
                .clicked()
            {
                action.clear = Some(source);
            }
        });

    let filtered = filter_logs(
        &app.logs.entries,
        source,
        app.logs_ui.query.trim(),
        &app.logs_ui.level,
        app.logs_ui.show_routine,
    );
    let mut filtered = filtered;
    filtered.reverse();
    let groups = group_logs(&filtered, app.logs_ui.group_repeated);

    if groups.is_empty() {
        let title = if app.logs.entries.is_empty() {
            "暂无运行日志"
        } else {
            "没有匹配的运行日志"
        };
        let description = if app.logs.entries.is_empty() {
            "引擎启动、环境切换、健康检查结果和代理配置事件会记录在这里。"
        } else if !app.logs_ui.show_routine {
            "常规轮询日志已隐藏；可勾选「显示常规轮询日志」或将级别改为「全部级别」。"
        } else {
            "试试清除关键词或选择其他日志来源。"
        };
        let has_filter = !app.logs_ui.query.trim().is_empty()
            || app.logs_ui.level != "all"
            || !app.logs_ui.show_routine;
        ui.empty(title)
            .icon(IconName::Terminal)
            .description(description)
            .children(|ui| {
                if has_filter && ui.button("重置筛选").outline().small().clicked() {
                    app.logs_ui.query.clear();
                    app.logs_ui.level = "all".into();
                    app.logs_ui.show_routine = true;
                }
            });
        return;
    }

    let (_, window_height) = ui.window_size();
    let list_height = (window_height - 320.0).max(240.0);
    let mut opened: Option<String> = None;
    let mut copy_text: Option<String> = None;
    ui.list(groups.len())
        .row_height(54.0)
        .h(list_height)
        .bordered()
        .rounded_md()
        .show(|ui, index| {
            let group = &groups[index];
            let log = &group.log;
            let theme = ui.theme();
            let stripe = theme.background.mix(theme.foreground, 0.025);
            let background = if index % 2 == 1 {
                stripe
            } else {
                theme.background
            };
            ui.container(
                Style::row()
                    .w_fill()
                    .h_fill()
                    .px(tokens::lg())
                    .gap(tokens::md())
                    .items_center()
                    .bg(background),
            )
            .children(|ui| {
                let tone = match log.level {
                    crate::model::LogLevel::Error => Tone::Danger,
                    crate::model::LogLevel::Warn => Tone::Warning,
                    crate::model::LogLevel::Info => Tone::Accent,
                    crate::model::LogLevel::Debug => Tone::Neutral,
                };
                ui.badge(log.level.to_string()).tone(tone);
                ui.text(format_time(&log.timestamp))
                    .text_sm()
                    .muted()
                    .tabular_nums(true)
                    .w(60.0);
                ui.badge(category_label(&log.category));
                ui.text(&log.message).w_fill().truncate();
                if group.count > 1 {
                    ui.badge(format!("×{}", group.count)).tone(Tone::Neutral);
                }
                if ui
                    .button("")
                    .icon(IconName::Copy)
                    .icon_only()
                    .ghost()
                    .small()
                    .tooltip("复制日志文本")
                    .aria_label("复制日志文本")
                    .clicked()
                {
                    copy_text = Some(format_log_text(log));
                }
                if ui
                    .button("")
                    .icon(IconName::FileText)
                    .icon_only()
                    .ghost()
                    .small()
                    .tooltip("查看日志详情")
                    .aria_label("查看日志详情")
                    .clicked()
                {
                    opened = Some(group.key.clone());
                }
            });
        });
    if let Some(text) = copy_text {
        ui.copy_text(text);
    }
    if let Some(key) = opened {
        app.logs_ui.selected_log = Some(key);
        ui.open_dialog("log_detail");
    }
}

fn draw_log_detail(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(key) = app.logs_ui.selected_log.clone() else {
        return;
    };
    let entry: Option<LogEntry> = app
        .logs
        .entries
        .iter()
        .find(|entry| log_identity(entry) == key)
        .cloned();
    let mut close = false;
    let mut copy = false;
    ui.dialog("log_detail").title("日志详情").children(|ui| {
        let Some(entry) = &entry else {
            ui.text("这条日志已不在当前缓存中。").muted();
            if ui.button("关闭").primary().clicked() {
                close = true;
            }
            return;
        };
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            let tone = match entry.level {
                crate::model::LogLevel::Error => Tone::Danger,
                crate::model::LogLevel::Warn => Tone::Warning,
                crate::model::LogLevel::Info => Tone::Accent,
                crate::model::LogLevel::Debug => Tone::Neutral,
            };
            ui.badge(entry.level.to_string()).tone(tone);
            ui.badge(category_label(&entry.category));
            ui.text(
                entry
                    .timestamp
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S%.3f")
                    .to_string(),
            )
            .text_sm()
            .muted();
        });
        ui.scroll()
            .w_fill()
            .h(380.0)
            .bordered()
            .rounded_md()
            .children(|ui| {
                ui.container(Style::column().w_fill().p(tokens::lg()))
                    .children(|ui| {
                        ui.text(format_log_text(entry))
                            .mono()
                            .text_sm()
                            .selectable();
                    });
            });
        ui.row()
            .w_fill()
            .justify_end()
            .gap(tokens::md())
            .children(|ui| {
                if ui
                    .button("复制全文")
                    .icon(IconName::Copy)
                    .outline()
                    .clicked()
                {
                    copy = true;
                }
                if ui.button("关闭").primary().clicked() {
                    close = true;
                }
            });
    });
    if copy {
        if let Some(entry) = &entry {
            ui.copy_text(format_log_text(entry));
        }
    }
    let dismissed = ui.dialog_dismissed("log_detail");
    if close || dismissed {
        app.logs_ui.selected_log = None;
        if close {
            ui.close_dialog("log_detail");
        }
    }
}
