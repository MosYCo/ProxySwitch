use super::tokens;
use crate::app::DesktopApp;
use crate::domain::parse_status_codes;
use crate::logs::count_unique;
use crate::model::AppSettings;
use crate::paths::Paths;
use crate::preferences::{
    BackupSettings, EngineSettings, HealthSettings, LogSettings, StartupSettings,
};
use crate::settings::{BackupInfo, ImportPreview, SettingsView};
use crate::ui::forms::ProxyForm;
use cpui::{FileDialog, IconName, Side, Style, Tone, Ui};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SettingsTab {
    #[default]
    General,
    Logs,
    Health,
    Engine,
    Data,
}

enum Action {
    Export(Option<String>),
    CreateBackup,
    PreviewImport(PathBuf),
    ConfirmImport(String, bool),
    Restore(String, bool),
    Submit(String, AppSettings),
}

pub struct SettingsForm {
    pub saving: bool,
    pub error: Option<String>,
    pub busy: bool,
    pub data_error: Option<String>,
    pub data_notice: Option<String>,
    pub pending_import: Option<(String, ImportPreview, String)>,
    pub replace_all: bool,
    pub restore_confirm: Option<String>,
    pub backups: Vec<BackupInfo>,
    tab: SettingsTab,
    admin: String,
    autostart_supported: bool,
    launch_at_login: bool,
    start_caddy: bool,
    start_hidden: bool,
    close_to_tray: bool,
    requests_enabled: bool,
    entries_per_source: String,
    retention_days: String,
    slow_request_ms: String,
    ignored_paths: String,
    redacted_query_params: String,
    caddy_level: usize,
    health_enabled: bool,
    health_interval_secs: String,
    health_timeout_ms: String,
    health_path: String,
    health_expected_statuses: String,
    health_only_current: bool,
    health_fallback_to_root: bool,
    backup_enabled: bool,
    max_backups: String,
    backup_dir: String,
    download_dir: String,
    export_project: String,
    project_names: Vec<String>,
    auto_restart: bool,
    restart_attempts: String,
    proxy: ProxyForm,
    restore_include_settings: bool,
}

impl SettingsForm {
    pub fn new(
        view: SettingsView,
        paths: &Paths,
        backups: Vec<BackupInfo>,
        projects: &[crate::model::Project],
    ) -> Self {
        let settings = view.settings;
        let mut project_names: Vec<String> = projects.iter().map(|p| p.name.clone()).collect();
        project_names.sort();
        Self {
            saving: false,
            error: None,
            busy: false,
            data_error: None,
            data_notice: None,
            pending_import: None,
            replace_all: false,
            restore_confirm: None,
            backups,
            tab: SettingsTab::General,
            admin: view.admin,
            autostart_supported: view.autostart_supported,
            launch_at_login: settings.startup.launch_at_login,
            start_caddy: settings.startup.start_caddy,
            start_hidden: settings.startup.start_hidden,
            close_to_tray: settings.startup.close_action != "quit",
            requests_enabled: settings.logs.requests_enabled,
            entries_per_source: settings.logs.entries_per_source.to_string(),
            retention_days: settings.logs.retention_days.to_string(),
            slow_request_ms: settings.logs.slow_request_ms.to_string(),
            ignored_paths: settings.logs.ignored_paths.join("\n"),
            redacted_query_params: settings.logs.redacted_query_params.join(", "),
            caddy_level: match settings.logs.caddy_level.as_str() {
                "DEBUG" => 0,
                "WARN" => 2,
                "ERROR" => 3,
                _ => 1,
            },
            health_enabled: settings.health.enabled,
            health_interval_secs: settings.health.interval_secs.to_string(),
            health_timeout_ms: settings.health.timeout_ms.to_string(),
            health_path: settings.health.path,
            health_expected_statuses: settings
                .health
                .expected_statuses
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            health_only_current: settings.health.only_current,
            health_fallback_to_root: settings.health.fallback_to_root,
            backup_enabled: settings.backup.enabled,
            max_backups: settings.backup.max_backups.to_string(),
            backup_dir: view.backup_dir,
            download_dir: paths.download_dir.display().to_string(),
            export_project: String::new(),
            project_names,
            auto_restart: settings.caddy.auto_restart,
            restart_attempts: settings.caddy.restart_attempts.to_string(),
            proxy: ProxyForm::from_options(&settings.proxy),
            restore_include_settings: false,
        }
    }

    fn compose(&self) -> Result<(String, AppSettings), String> {
        fn parse_number(value: &str, min: u64, max: u64, message: &str) -> Result<u64, String> {
            let value = value.trim();
            let parsed: u64 = value.parse().map_err(|_| message.to_string())?;
            if !(min..=max).contains(&parsed) {
                return Err(message.to_string());
            }
            Ok(parsed)
        }

        let entries_per_source = parse_number(
            &self.entries_per_source,
            100,
            10_000,
            "日志缓存数量须为 100–10000",
        )? as usize;
        let retention_days = parse_number(
            &self.retention_days,
            0,
            365,
            "日志保留天数须为 0–365，0 表示不自动清理",
        )? as u32;
        let slow_request_ms = parse_number(
            &self.slow_request_ms,
            1,
            3_600_000,
            "慢请求阈值须为 1–3600000 毫秒",
        )?;
        let health_interval_secs = parse_number(
            &self.health_interval_secs,
            5,
            3600,
            "健康检查间隔须为 5–3600 秒",
        )?;
        let health_timeout_ms = parse_number(
            &self.health_timeout_ms,
            100,
            60_000,
            "健康检查超时须为 100–60000 毫秒",
        )?;
        let max_backups = parse_number(&self.max_backups, 1, 100, "备份数量须为 1–100")? as usize;
        let restart_attempts =
            parse_number(&self.restart_attempts, 1, 10, "重试次数须为 1–10")? as u32;

        let admin = self.admin.trim().to_string();
        if admin.is_empty() {
            return Err("请输入 Caddy 管理地址".into());
        }
        let admin = crate::service::normalize_caddy_admin_listen(&admin)?;

        let ignored_paths: Vec<String> = self
            .ignored_paths
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(String::from)
            .collect();
        let redacted_query_params = count_unique(
            self.redacted_query_params
                .split(|ch: char| ch == ',' || ch == '，' || ch.is_whitespace())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(String::from),
        );
        let expected_statuses = parse_status_codes(&self.health_expected_statuses)?;
        let caddy_level = match self.caddy_level {
            0 => "DEBUG",
            2 => "WARN",
            3 => "ERROR",
            _ => "INFO",
        };
        let settings = AppSettings {
            startup: StartupSettings {
                launch_at_login: self.launch_at_login && self.autostart_supported,
                start_caddy: self.start_caddy,
                start_hidden: self.start_hidden,
                close_action: if self.close_to_tray { "tray" } else { "quit" }.into(),
            },
            logs: LogSettings {
                requests_enabled: self.requests_enabled,
                entries_per_source,
                retention_days,
                slow_request_ms,
                ignored_paths,
                redacted_query_params,
                caddy_level: caddy_level.into(),
            },
            health: HealthSettings {
                enabled: self.health_enabled,
                interval_secs: health_interval_secs,
                timeout_ms: health_timeout_ms,
                path: self.health_path.trim().to_string(),
                expected_statuses,
                only_current: self.health_only_current,
                fallback_to_root: self.health_fallback_to_root,
            },
            backup: BackupSettings {
                enabled: self.backup_enabled,
                max_backups,
            },
            caddy: EngineSettings {
                auto_restart: self.auto_restart,
                restart_attempts,
            },
            proxy: self.proxy.read()?,
        };
        crate::preferences::validate_settings(&settings).map_err(|error| error.to_string())?;
        Ok((admin, settings))
    }
}

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_settings_dialog {
        app.close_settings_dialog = false;
        ui.close_dialog("settings");
    }
    if ui.dialog_dismissed("settings") {
        app.close_settings_dialog = false;
    }

    if app.settings_loading {
        ui.sheet("settings")
            .title("设置")
            .side(Side::Right)
            .size(640.0)
            .children(|ui| {
                ui.row().items_center().gap(tokens::md()).children(|ui| {
                    ui.spinner();
                    ui.text("正在加载设置…").muted();
                });
            });
        return;
    }

    if let Some(error) = app.settings_error.clone() {
        let mut retry = false;
        let mut close = false;
        ui.sheet("settings")
            .title("设置")
            .side(Side::Right)
            .size(640.0)
            .children(|ui| {
                ui.alert(error).danger().title("无法加载设置");
                ui.row().gap(tokens::md()).children(|ui| {
                    if ui.button("重试").primary().clicked() {
                        retry = true;
                    }
                    if ui.button("关闭").outline().clicked() {
                        close = true;
                    }
                });
            });
        if retry {
            app.open_settings();
        }
        if close {
            app.settings_error = None;
            app.close_settings_dialog = true;
            ui.close_dialog("settings");
        }
        return;
    }

    if app.settings_form.is_none() {
        return;
    }

    let mut actions: Vec<Action> = Vec::new();
    let mut close = false;
    {
        let form = app
            .settings_form
            .as_mut()
            .expect("settings form checked above");
        ui.sheet("settings")
            .title("设置")
            .description(
                "保存后会立即写入配置；与运行中引擎相关的设置会在应用配置或下次启动时生效。",
            )
            .side(Side::Right)
            .size(640.0)
            .children(|ui| {
                let tabs = [
                    (SettingsTab::General, "常规"),
                    (SettingsTab::Logs, "日志"),
                    (SettingsTab::Health, "健康检查"),
                    (SettingsTab::Engine, "引擎与代理"),
                    (SettingsTab::Data, "数据与备份"),
                ];
                let mut tab = form.tab;
                if ui.tabs(&mut tab, &tabs).line().changed() {
                    form.tab = tab;
                }
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存设置");
                }
                if let Some(notice) = form.data_notice.clone() {
                    ui.alert(notice).success().title("配置数据");
                }
                if let Some(error) = form.data_error.clone() {
                    ui.alert(error).danger().title("数据操作失败");
                }
                ui.scroll().fill().children(|ui| {
                    ui.column()
                        .w_fill()
                        .gap(tokens::lg())
                        .children(|ui| match form.tab {
                            SettingsTab::General => draw_general(ui, form),
                            SettingsTab::Logs => draw_logs(ui, form),
                            SettingsTab::Health => draw_health(ui, form),
                            SettingsTab::Engine => draw_engine(ui, form),
                            SettingsTab::Data => draw_data(ui, form, &mut actions),
                        });
                });
                ui.separator();
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::md())
                    .children(|ui| {
                        if form.saving {
                            ui.spinner();
                            ui.text("正在保存并应用设置…").text_sm().muted();
                        } else {
                            ui.text("启动项与开机自启动设置将在下次启动时生效。")
                                .text_sm()
                                .muted();
                        }
                        ui.spacer();
                        if ui.button("关闭").outline().disabled(form.saving).clicked() {
                            close = true;
                        }
                        if ui
                            .button("保存设置")
                            .icon(IconName::Save)
                            .primary()
                            .loading(form.saving)
                            .disabled(form.saving)
                            .clicked()
                        {
                            match form.compose() {
                                Ok((admin, settings)) => {
                                    actions.push(Action::Submit(admin, settings))
                                }
                                Err(error) => form.error = Some(error),
                            }
                        }
                    });
            });
    }

    if close {
        app.settings_form = None;
        app.close_settings_dialog = false;
        ui.close_dialog("settings");
    }

    for action in actions {
        match action {
            Action::Export(project) => app.export_projects(project),
            Action::CreateBackup => app.create_backup(),
            Action::PreviewImport(path) => app.preview_import(path),
            Action::ConfirmImport(data, replace_all) => app.confirm_import(data, replace_all),
            Action::Restore(id, include_settings) => app.restore_backup(id, include_settings),
            Action::Submit(admin, settings) => app.submit_settings(admin, settings, None),
        }
    }
}

fn draw_general(ui: &mut Ui<'_>, form: &mut SettingsForm) {
    ui.form().children(|ui| {
        ui.field("Caddy 管理地址")
            .description("管理接口监听地址，默认 localhost:2019。")
            .children(|ui| {
                ui.text_input(&mut form.admin)
                    .placeholder("localhost:2019")
                    .w_fill();
            });
        ui.field("启动时启动 Caddy")
            .description("应用启动后自动运行内置或外部 Caddy 引擎。")
            .children(|ui| {
                ui.switch(&mut form.start_caddy, "自动启动 Caddy");
            });
        ui.field("启动时隐藏窗口")
            .description("适合登录后静默启动，可从托盘重新打开窗口。")
            .children(|ui| {
                ui.switch(&mut form.start_hidden, "启动后最小化到托盘");
            });
        ui.field("开机自启动")
            .description(if form.autostart_supported {
                "登录 Windows 后自动启动 BackSwitch。"
            } else {
                "仅 Windows 安装版支持开机自启动。"
            })
            .children(|ui| {
                ui.switch(&mut form.launch_at_login, "登录时自动启动")
                    .disabled(!form.autostart_supported);
            });
        ui.field("关闭窗口时")
            .description("关闭主窗口后的行为，不会停止正在运行的代理。")
            .children(|ui| {
                let mut choice: u8 = if form.close_to_tray { 0 } else { 1 };
                if ui.segmented(&mut choice).w_fill().children(|group| {
                    group.item(0u8, "最小化到托盘");
                    group.item(1u8, "退出应用");
                }) {
                    form.close_to_tray = choice == 0;
                }
            });
    });
    ui.text("提示：退出应用前会停止由 BackSwitch 托管的 Caddy 进程，并刷新日志缓冲。")
        .text_sm()
        .muted();
}

fn draw_logs(ui: &mut Ui<'_>, form: &mut SettingsForm) {
    ui.form().children(|ui| {
        ui.field("请求记录")
            .description("捕获代理请求摘要并显示在「请求记录」中。")
            .children(|ui| {
                ui.switch(&mut form.requests_enabled, "记录代理请求");
            });
        ui.field("缓存数量")
            .description("每类日志在内存中保留的条数，范围 100–10000。")
            .children(|ui| {
                ui.text_input(&mut form.entries_per_source).w(140.0);
            });
        ui.field("日志保留天数")
            .description("0 表示不自动清理；范围 0–365 天。")
            .children(|ui| {
                ui.text_input(&mut form.retention_days).w(140.0);
            });
        ui.field("慢请求阈值（毫秒）")
            .description("超过该耗时的请求会标记为慢请求，范围 1–3600000。")
            .children(|ui| {
                ui.text_input(&mut form.slow_request_ms).w(180.0);
            });
        ui.field("Caddy 日志级别").children(|ui| {
            let mut level = form.caddy_level;
            let options = [(0usize, "DEBUG"), (1, "INFO"), (2, "WARN"), (3, "ERROR")];
            if ui.select(&mut level, &options).w(160.0).changed() {
                form.caddy_level = level;
            }
        });
        ui.field("忽略的请求路径")
            .description("每行一个路径；支持以 /* 结尾的前缀匹配，例如 /static/*。留空表示不忽略。")
            .children(|ui| {
                ui.textarea(&mut form.ignored_paths)
                    .placeholder("/static/*")
                    .multiline(3);
            });
        ui.field("脱敏的查询参数")
            .description("逗号或换行分隔的参数名，这些参数的值不会写入日志。")
            .children(|ui| {
                ui.textarea(&mut form.redacted_query_params)
                    .placeholder("token, password")
                    .multiline(2);
            });
    });
}

fn draw_health(ui: &mut Ui<'_>, form: &mut SettingsForm) {
    ui.form().children(|ui| {
        ui.field("后端健康检查")
            .description("定期检测每个环境的后端可用性；项目或环境可以单独覆盖。")
            .children(|ui| {
                ui.switch(&mut form.health_enabled, "启用健康检查");
            });
        ui.field("检查间隔（秒）")
            .description("范围 5–3600 秒。")
            .children(|ui| {
                ui.text_input(&mut form.health_interval_secs).w(140.0);
            });
        ui.field("超时（毫秒）")
            .description("范围 100–60000 毫秒，可用于项目或环境单独覆盖。")
            .children(|ui| {
                ui.text_input(&mut form.health_timeout_ms).w(140.0);
            });
        ui.field("检查路径")
            .description("以 / 开头的路径，默认 /health。")
            .children(|ui| {
                ui.text_input(&mut form.health_path).placeholder("/health");
            });
        ui.field("预期状态码")
            .description("逗号分隔的状态码，如 200, 204；留空使用默认成功状态码。")
            .children(|ui| {
                ui.text_input(&mut form.health_expected_statuses)
                    .placeholder("200, 204");
            });
        ui.field("只检查当前环境")
            .description("开启后仅检查项目当前选中的环境。")
            .children(|ui| {
                ui.switch(&mut form.health_only_current, "仅当前环境");
            });
        ui.field("回退到根路径")
            .description("检查路径不可用时回退请求 / 判断后端是否在线。")
            .children(|ui| {
                ui.switch(&mut form.health_fallback_to_root, "允许回退到 /");
            });
    });
}

fn draw_engine(ui: &mut Ui<'_>, form: &mut SettingsForm) {
    ui.form().children(|ui| {
        ui.field("异常自动重启")
            .description("托管的 Caddy 进程异常退出时自动尝试恢复。")
            .children(|ui| {
                ui.switch(&mut form.auto_restart, "自动重启 Caddy");
            });
        ui.field("重试次数")
            .description("范围 1–10 次。")
            .children(|ui| {
                ui.text_input(&mut form.restart_attempts).w(120.0);
            });
    });
    ui.separator();
    super::section_heading(
        ui,
        "默认代理参数",
        Some("作为项目和环境的默认值；项目或环境中的同名设置会覆盖这里的默认值。"),
    );
    super::dialogs::draw_proxy_fields(ui, &mut form.proxy, None);
}

fn draw_data(ui: &mut Ui<'_>, form: &mut SettingsForm, actions: &mut Vec<Action>) {
    let theme = ui.theme();
    ui.column().w_fill().gap(tokens::lg()).children(|ui| {
        super::section_heading(
            ui,
            "配置导出与导入",
            Some("导出文件默认不包含常见凭据 Header；导入前会展示差异预览。"),
        );
        ui.flow()
            .w_fill()
            .items_end()
            .gap(tokens::md())
            .children(|ui| {
                let mut options: Vec<(String, String)> = vec![(String::new(), "全部项目".into())];
                for name in &form.project_names {
                    options.push((name.clone(), name.clone()));
                }
                if ui.field("导出范围").children(|ui| {
                    ui.select(&mut form.export_project, &options)
                        .w(200.0)
                        .changed()
                }) {
                    // selection stored directly in form.export_project
                }
                if ui
                    .button("导出配置")
                    .icon(IconName::Download)
                    .outline()
                    .disabled(form.busy)
                    .clicked()
                {
                    let project = if form.export_project.is_empty() {
                        None
                    } else {
                        Some(form.export_project.clone())
                    };
                    actions.push(Action::Export(project));
                }
                if ui
                    .button("选择配置文件导入…")
                    .icon(IconName::Upload)
                    .outline()
                    .disabled(form.busy)
                    .clicked()
                {
                    ui.show_file_dialog(
                        "import_config",
                        FileDialog::open_file()
                            .title("选择配置备份文件")
                            .filter("JSON 配置", &["json"])
                            .directory(form.download_dir.clone()),
                    );
                }
            });
        if let Some(paths) = ui.file_dialog_result("import_config") {
            if let Some(path) = paths.first().cloned() {
                actions.push(Action::PreviewImport(path));
            }
        }
        ui.text(format!("导出目录：{}", form.download_dir))
            .text_sm()
            .muted()
            .selectable();

        if let Some((data, preview, filename)) = form.pending_import.clone() {
            ui.container(
                Style::column()
                    .w_fill()
                    .p(tokens::lg())
                    .gap(tokens::md())
                    .bg(theme.muted)
                    .rounded(theme.radius),
            )
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .justify_between()
                    .gap(tokens::md())
                    .children(|ui| {
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            ui.icon(IconName::FileJson).size(16.0);
                            ui.text(format!("导入预览 · {filename}")).font_medium();
                        });
                        ui.badge(format!("{} 个项目", preview.projects.len()));
                    });
                for change in &preview.changes {
                    let status = if change.status == "new" {
                        "新增项目"
                    } else {
                        "替换项目"
                    };
                    let mut details = Vec::new();
                    if !change.added_envs.is_empty() {
                        details.push(format!("新增环境 {}", change.added_envs.join("、")));
                    }
                    if !change.changed_envs.is_empty() {
                        details.push(format!("地址变化 {}", change.changed_envs.join("、")));
                    }
                    if !change.removed_envs.is_empty() {
                        details.push(format!("移除环境 {}", change.removed_envs.join("、")));
                    }
                    ui.row()
                        .w_fill()
                        .items_start()
                        .gap(tokens::md())
                        .children(|ui| {
                            ui.badge(status).tone(if change.status == "new" {
                                Tone::Success
                            } else {
                                Tone::Warning
                            });
                            ui.column().gap(tokens::xxs()).children(|ui| {
                                ui.text(&change.name).font_medium();
                                ui.text(if details.is_empty() {
                                    "项目配置已存在，将按导入文件覆盖".to_string()
                                } else {
                                    details.join("；")
                                })
                                .text_sm()
                                .muted();
                            });
                        });
                }
                if !preview.replaced.is_empty() {
                    ui.text(format!("将替换：{}", preview.replaced.join("、")))
                        .text_sm()
                        .muted();
                }
                ui.checkbox(
                    &mut form.replace_all,
                    "替换全部项目（移除导入文件中未包含的现有项目）",
                );
                if form.replace_all && !preview.removed_if_replace.is_empty() {
                    ui.alert(format!(
                        "以下项目不在导入文件中，确认后会被移除：{}",
                        preview.removed_if_replace.join("、")
                    ))
                    .warning()
                    .title("替换模式提示");
                }
                ui.row()
                    .w_fill()
                    .justify_end()
                    .gap(tokens::md())
                    .children(|ui| {
                        if ui.button("取消").outline().disabled(form.busy).clicked() {
                            form.pending_import = None;
                        }
                        if ui
                            .button("确认导入")
                            .primary()
                            .loading(form.busy)
                            .disabled(form.busy)
                            .clicked()
                        {
                            actions.push(Action::ConfirmImport(data.clone(), form.replace_all));
                        }
                    });
            });
        }

        ui.separator();
        super::section_heading(
            ui,
            "本地备份",
            Some("备份保存在配置目录中；恢复会覆盖当前配置，请先确认项目与设置范围。"),
        );
        ui.form().children(|ui| {
            ui.field("自动备份")
                .description("修改配置前自动保留当前配置快照。")
                .children(|ui| {
                    ui.switch(&mut form.backup_enabled, "启用自动备份");
                });
            ui.field("最多保留")
                .description("范围 1–100 份。")
                .children(|ui| {
                    ui.text_input(&mut form.max_backups).w(120.0);
                });
            ui.field("备份目录").children(|ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::sm())
                    .children(|ui| {
                        ui.text(&form.backup_dir)
                            .mono()
                            .text_sm()
                            .selectable()
                            .truncate();
                        if super::copy_button(ui, &form.backup_dir, "复制备份目录") {}
                    });
            });
        });
        ui.row()
            .w_fill()
            .items_center()
            .gap(tokens::md())
            .children(|ui| {
                ui.text(format!("已保留 {} 份备份", form.backups.len()))
                    .text_sm()
                    .muted();
                ui.spacer();
                if ui
                    .button("立即备份")
                    .icon(IconName::Archive)
                    .outline()
                    .small()
                    .disabled(form.busy)
                    .clicked()
                {
                    actions.push(Action::CreateBackup);
                }
            });
        let backups = form.backups.clone();
        if backups.is_empty() {
            ui.text("暂无备份记录").text_sm().muted();
        } else {
            for backup in backups {
                ui.container(
                    Style::column()
                        .w_fill()
                        .p(tokens::md())
                        .gap(tokens::sm())
                        .bg(theme.muted.alpha(0.5))
                        .rounded(theme.radius),
                )
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(tokens::md())
                        .children(|ui| {
                            ui.column().gap(tokens::xxs()).children(|ui| {
                                ui.text(&backup.id).mono().text_sm().selectable();
                                ui.text(format!("{} 个项目", backup.projects))
                                    .text_sm()
                                    .muted();
                            });
                            if ui
                                .button("恢复此备份")
                                .outline()
                                .small()
                                .disabled(form.busy)
                                .clicked()
                            {
                                form.restore_confirm = Some(backup.id.clone());
                                form.restore_include_settings = false;
                            }
                        });
                    if form.restore_confirm.as_deref() == Some(backup.id.as_str()) {
                        ui.alert("恢复会覆盖当前配置；确认前可取消。")
                            .warning()
                            .title("确认恢复备份");
                        ui.checkbox(
                            &mut form.restore_include_settings,
                            "同时恢复应用设置（否则只恢复项目配置）",
                        );
                        ui.row().gap(tokens::md()).children(|ui| {
                            if ui
                                .button("取消")
                                .outline()
                                .small()
                                .disabled(form.busy)
                                .clicked()
                            {
                                form.restore_confirm = None;
                            }
                            if ui
                                .button("确认恢复")
                                .danger()
                                .small()
                                .disabled(form.busy)
                                .clicked()
                            {
                                actions.push(Action::Restore(
                                    backup.id.clone(),
                                    form.restore_include_settings,
                                ));
                            }
                        });
                    }
                });
            }
        }
    });
}
