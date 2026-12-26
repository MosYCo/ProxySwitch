use super::tokens;
use crate::app::{DesktopApp, DevDockerKind, DevScanPreviewState, DevTab, DevTaskAction};
use crate::dev::{matches_query, DevScanRoot, DevWorkspace, DockerHost, NginxMode};
use crate::dev_docker::{
    ComposeSnapshot, ContainerSnapshot, DockerDiscovery, DockerPhase, NginxSiteSnapshot,
    SiteCheckReport,
};
use crate::dev_ports::PortInsightKind;
use crate::dev_runtime::{format_exit_code, DevRunPhase};
use crate::dev_scan::{DevEnvironmentView, DevImportStatus, DevScanBatch};
use crate::dev_workspace::{
    WorkspacePreflight, WorkspacePreflightStatus, WorkspaceRunPhase, WorkspaceRunState,
    WorkspaceTaskPhase,
};
use crate::domain::{resolve_entity_icon, EntityVisual};
use cpui::{IconName, Style, Tone, Ui};

enum Action {
    Add,
    Edit(String),
    Delete(String),
    ToggleFavorite(String, bool),
    Preview(String, String),
    StartTask(String, String),
    StopTask(String, String),
    RestartTask(String, String),
    Logs(String, String),
    ClearSearch,
}

enum DockerAction {
    RefreshState,
    BindDiscovered {
        host: DockerHost,
        id: String,
        name: String,
    },
    AddContainer,
    EditContainer(String),
    StartContainer(String),
    StopContainer(String),
    ContainerLogs {
        id: String,
        title: String,
    },
    DeleteContainer {
        id: String,
        name: String,
    },
    AddCompose,
    EditCompose(String),
    StartCompose(String),
    StopCompose(String),
    ComposeLogs {
        id: String,
        title: String,
    },
    DeleteCompose {
        id: String,
        name: String,
    },
    AddSite,
    EditSite(String),
    StartSite(String),
    StopSite(String),
    CheckSite(String),
    SiteLogs {
        kind: DevDockerKind,
        id: String,
        title: String,
    },
    DeleteSite {
        id: String,
        name: String,
    },
    CheckNginx(String),
    ReloadNginxConfirm,
}

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let mut add_project = false;
    let mut add_workspace = false;
    let mut refresh_workspaces = false;
    let mut add_container = false;
    let mut refresh_docker = false;
    let mut add_scan_root = false;
    let mut start_scan = false;
    let mut refresh_ports = false;
    let mut refresh_environments = false;
    let subtitle = match app.dev_tab {
        DevTab::Projects => {
            "保存 Windows、WSL 开发项目与启动任务，统一管理工作目录、启动命令和 Node.js 版本。"
        }
        DevTab::Workspaces => {
            "按依赖顺序启动多个项目任务并等待就绪；失败阻止下游、独立分支继续；停止时按依赖逆序释放引用，共享任务只在最后一个使用方释放。"
        }
        DevTab::Scan => {
            "只读扫描所选 Windows 或 WSL 目录中的项目与配置，生成启动任务建议；导入前预览，不执行扫描到的脚本，不覆盖已有自定义配置。"
        }
        DevTab::Docker => {
            "绑定并管理 Docker 容器、Compose 项目与 Nginx 站点；启动、停止和检查以引擎身份、完整容器 ID 和站点引用为边界。"
        }
        DevTab::Ports => {
            "分别查看 Windows、各 WSL 发行版、Docker 容器内部端口与主机映射；按监听进程标出真实端口冲突与合法共享的 Nginx 入口。"
        }
        DevTab::Environments => {
            "按 Windows 与各 WSL 发行版列出可用 Shell、工具、已安装 Node.js 版本与检测错误；仅读取信息和执行版本查询。"
        }
    };
    ui.column().w_fill().gap(tokens::lg()).children(|ui| {
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .gap(tokens::lg())
            .children(|ui| {
                super::page_header(ui, "开发服务", subtitle);
                match app.dev_tab {
                    DevTab::Projects => {
                        if ui
                            .button("新建开发项目")
                            .icon(IconName::Plus)
                            .primary()
                            .disabled(app.dev_warning.is_some())
                            .clicked()
                        {
                            add_project = true;
                        }
                    }
                    DevTab::Workspaces => {
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            if ui
                                .button("刷新")
                                .icon(IconName::Refresh)
                                .outline()
                                .loading(app.dev_workspaces_loading)
                                .disabled(app.dev_workspaces_loading)
                                .clicked()
                            {
                                refresh_workspaces = true;
                            }
                            if ui
                                .button("新建工作空间")
                                .icon(IconName::Plus)
                                .primary()
                                .disabled(app.dev_workspaces_warning.is_some())
                                .clicked()
                            {
                                add_workspace = true;
                            }
                        });
                    }
                    DevTab::Scan => {
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            if ui
                                .button("添加扫描目录")
                                .icon(IconName::Plus)
                                .outline()
                                .disabled(app.dev_scan_running)
                                .clicked()
                            {
                                add_scan_root = true;
                            }
                            if ui
                                .button("开始扫描")
                                .icon(IconName::Search)
                                .primary()
                                .loading(app.dev_scan_running)
                                .disabled(
                                    app.dev_scan_running
                                        || app
                                            .dev_scan_preview
                                            .as_ref()
                                            .is_some_and(|preview| preview.importing),
                                )
                                .clicked()
                            {
                                start_scan = true;
                            }
                        });
                    }
                    DevTab::Docker => {
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            if ui
                                .button("刷新状态")
                                .icon(IconName::Refresh)
                                .outline()
                                .disabled(app.dev_docker_operation.is_some())
                                .clicked()
                            {
                                refresh_docker = true;
                            }
                            if ui
                                .button("添加容器绑定")
                                .icon(IconName::Plus)
                                .primary()
                                .clicked()
                            {
                                add_container = true;
                            }
                        });
                    }
                    DevTab::Ports => {
                        if ui
                            .button("刷新端口")
                            .icon(IconName::Refresh)
                            .outline()
                            .loading(app.dev_ports_loading)
                            .disabled(app.dev_ports_loading)
                            .clicked()
                        {
                            refresh_ports = true;
                        }
                    }
                    DevTab::Environments => {
                        if ui
                            .button("重新检测")
                            .icon(IconName::Refresh)
                            .outline()
                            .loading(app.dev_environments_loading)
                            .disabled(app.dev_environments_loading)
                            .clicked()
                        {
                            refresh_environments = true;
                        }
                    }
                }
            });

        let mut tab = app.dev_tab;
        let tabs = [
            (DevTab::Projects, "开发项目".to_string()),
            (DevTab::Workspaces, "工作空间".to_string()),
            (DevTab::Scan, "扫描导入".to_string()),
            (DevTab::Docker, "Docker / Nginx".to_string()),
            (DevTab::Ports, "端口".to_string()),
            (DevTab::Environments, "开发环境".to_string()),
        ];
        if ui.tabs(&mut tab, &tabs).line().changed() && tab != app.dev_tab {
            app.set_dev_tab(tab);
        }

        match app.dev_tab {
            DevTab::Projects => draw_projects_tab(app, ui),
            DevTab::Workspaces => draw_workspaces_tab(app, ui),
            DevTab::Scan => draw_scan_tab(app, ui),
            DevTab::Docker => draw_docker_tab(app, ui),
            DevTab::Ports => draw_ports_tab(app, ui),
            DevTab::Environments => draw_environments_tab(app, ui),
        }
    });

    if add_project {
        app.open_add_dev_project();
        ui.open_dialog("dev_project");
    }
    if add_workspace {
        app.open_add_dev_workspace();
    }
    if refresh_workspaces {
        app.refresh_dev_workspaces();
    }
    if refresh_docker {
        app.refresh_dev_docker_resources();
        app.refresh_dev_docker_state(true);
        app.scan_dev_docker();
    }
    if add_container {
        app.open_add_dev_docker_container();
    }
    if add_scan_root {
        app.open_add_dev_scan_root();
    }
    if start_scan {
        app.start_dev_scan(None);
    }
    if refresh_ports {
        app.refresh_dev_ports();
    }
    if refresh_environments {
        app.refresh_dev_environments();
    }
}

enum ScanAction {
    RefreshRoots,
    AddRoot,
    EditRoot(String),
    DeleteRoot { id: String, label: String },
    ToggleRoot { id: String, enabled: bool },
    StartScan(Option<Vec<String>>),
    CancelScan,
    SelectAllNew,
    ClearSelection,
    ImportSelected,
}

fn draw_scan_tab(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let mut action: Option<ScanAction> = None;
    if let Some(warning) = app.dev_scan_warning.clone() {
        ui.alert(warning)
            .danger()
            .title("扫描配置未载入，原文件保持不变");
        if ui.button("重新载入配置").outline().small().clicked() {
            action = Some(ScanAction::RefreshRoots);
        }
    }
    let import_busy = app
        .dev_scan_preview
        .as_ref()
        .is_some_and(|preview| preview.importing);
    let running = app.dev_scan_running;
    let cancelling = app.dev_scan_cancelling;

    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::md())
        .children(|ui| {
            super::section_heading(
                ui,
                "扫描根目录",
                Some("只读取项目标记文件、配置与脚本清单；支持取消、深度限制、去重与增量重扫，不跟随符号链接。"),
            );
            if ui
                .button("添加扫描目录")
                .icon(IconName::Plus)
                .outline()
                .small()
                .disabled(running)
                .clicked()
            {
                action = Some(ScanAction::AddRoot);
            }
        });

    let roots = app.dev_scan_roots.clone();
    if app.dev_scan_roots_loading && roots.is_empty() {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text("正在读取扫描根目录配置…").muted();
        });
    } else if roots.is_empty() {
        ui.container(Style::column().w_fill().p(tokens::xl())).children(|ui| {
            ui.empty("尚未配置扫描根目录")
                .icon(IconName::FolderPlus)
                .description("添加一个 Windows 本机或 WSL 发行版目录。BackSwitch 只读扫描其中的项目标记和配置，预览后再选择导入。")
                .children(|ui| {
                    if ui
                        .button("添加扫描目录")
                        .icon(IconName::Plus)
                        .outline()
                        .small()
                        .disabled(running)
                        .clicked()
                    {
                        action = Some(ScanAction::AddRoot);
                    }
                });
        });
    } else {
        ui.column().w_fill().gap(tokens::md()).children(|ui| {
            for root in &roots {
                draw_scan_root_card(ui, root, running, &mut action);
            }
        });
    }

    ui.row()
        .w_fill()
        .items_center()
        .gap(tokens::sm())
        .children(|ui| {
            if running {
                ui.spinner();
                ui.text(if cancelling {
                    "正在取消扫描，等待当前步骤结束…"
                } else {
                    "正在读取目录与配置文件…"
                })
                .text_sm()
                .muted();
                if ui
                    .button("取消扫描")
                    .outline()
                    .small()
                    .disabled(cancelling)
                    .loading(cancelling)
                    .clicked()
                {
                    action = Some(ScanAction::CancelScan);
                }
            } else {
                let enabled_count = roots.iter().filter(|root| root.enabled).count();
                if ui
                    .button("扫描全部启用目录")
                    .icon(IconName::Search)
                    .primary()
                    .small()
                    .disabled(enabled_count == 0 || import_busy)
                    .loading(import_busy)
                    .clicked()
                {
                    action = Some(ScanAction::StartScan(None));
                }
                ui.text(format!(
                    "{} 个扫描根目录 · {} 个启用",
                    roots.len(),
                    enabled_count
                ))
                .text_sm()
                .muted();
            }
            ui.spacer();
            if let Some(preview) = app.dev_scan_preview.as_ref() {
                if preview.importing {
                    ui.spinner();
                    ui.text("正在导入所选项目…").text_sm().muted();
                }
            }
        });

    if let Some(error) = app.dev_scan_error.clone() {
        ui.alert(error).danger().title("扫描未完成");
    }
    if let Some(batch) = app.dev_scan_batch.clone() {
        draw_scan_batch_summary(ui, &batch);
    }

    let mut preview = app.dev_scan_preview.take();
    if let Some(state) = preview.as_mut() {
        if let Some(next) = draw_scan_preview(ui, state) {
            action = Some(next);
        }
    }
    app.dev_scan_preview = preview;

    match action {
        Some(ScanAction::RefreshRoots) => app.refresh_dev_scan_roots(),
        Some(ScanAction::AddRoot) => app.open_add_dev_scan_root(),
        Some(ScanAction::EditRoot(id)) => app.open_edit_dev_scan_root(&id),
        Some(ScanAction::DeleteRoot { id, label }) => app.ask_delete_dev_scan_root(id, label),
        Some(ScanAction::ToggleRoot { id, enabled }) => app.toggle_dev_scan_root(id, enabled),
        Some(ScanAction::StartScan(root_ids)) => app.start_dev_scan(root_ids),
        Some(ScanAction::CancelScan) => app.cancel_dev_scan(),
        Some(ScanAction::SelectAllNew) => {
            if let Some(state) = app.dev_scan_preview.as_mut() {
                for item in &mut state.items {
                    if item.item.status == DevImportStatus::New
                        && !item.item.name_conflict
                        && !item.item.entry.project.tasks.is_empty()
                    {
                        item.selected = true;
                    }
                }
            }
        }
        Some(ScanAction::ClearSelection) => {
            if let Some(state) = app.dev_scan_preview.as_mut() {
                for item in &mut state.items {
                    item.selected = false;
                }
            }
        }
        Some(ScanAction::ImportSelected) => match app.build_scan_import_selections() {
            Ok((selections, overwrite_names)) => {
                if let Some(state) = app.dev_scan_preview.as_mut() {
                    state.error = None;
                }
                app.begin_dev_scan_import(selections, overwrite_names);
            }
            Err(error) => {
                if let Some(state) = app.dev_scan_preview.as_mut() {
                    state.error = Some(error);
                }
            }
        },
        None => {}
    }
}

fn draw_scan_root_card(
    ui: &mut Ui<'_>,
    root: &DevScanRoot,
    running: bool,
    action: &mut Option<ScanAction>,
) {
    let label = if root.label.trim().is_empty() {
        root.path.trim().to_string()
    } else {
        root.label.trim().to_string()
    };
    ui.card()
        .p(tokens::lg())
        .gap(tokens::sm())
        .w_fill()
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::md())
                .children(|ui| {
                    super::icon_tile(
                        ui,
                        &EntityVisual {
                            icon: IconName::Search,
                            emoji: None,
                            label: "扫描".into(),
                        },
                        32.0,
                        16.0,
                        Tone::Accent,
                    );
                    ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                        ui.row().items_center().gap(tokens::xs()).children(|ui| {
                            ui.text(&label).font_medium().truncate();
                            ui.badge(root.location.label());
                            ui.badge(format!("深度 {} 层", root.max_depth));
                            if !root.enabled {
                                ui.badge("已停用").tone(Tone::Warning);
                            }
                        });
                        ui.text(&root.path).mono().text_sm().muted().truncate();
                    });
                    let mut enabled = root.enabled;
                    if ui.switch(&mut enabled, "启用").disabled(running).changed() {
                        *action = Some(ScanAction::ToggleRoot {
                            id: root.id.clone(),
                            enabled,
                        });
                    }
                    if ui
                        .button("扫描")
                        .icon(IconName::Search)
                        .outline()
                        .small()
                        .disabled(running)
                        .clicked()
                    {
                        *action = Some(ScanAction::StartScan(Some(vec![root.id.clone()])));
                    }
                    if ui
                        .button("编辑")
                        .icon(IconName::Edit)
                        .ghost()
                        .small()
                        .disabled(running)
                        .clicked()
                    {
                        *action = Some(ScanAction::EditRoot(root.id.clone()));
                    }
                    if ui
                        .button("删除")
                        .icon(IconName::Trash)
                        .ghost()
                        .small()
                        .disabled(running)
                        .clicked()
                    {
                        *action = Some(ScanAction::DeleteRoot {
                            id: root.id.clone(),
                            label,
                        });
                    }
                });
        });
}

fn draw_scan_batch_summary(ui: &mut Ui<'_>, batch: &DevScanBatch) {
    ui.card()
        .p(tokens::xl())
        .gap(tokens::md())
        .w_fill()
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::sm())
                .children(|ui| {
                    ui.text("最近一次扫描").font_medium();
                    ui.badge(format!("{} 个项目", batch.entries.len())).tone(
                        if batch.entries.is_empty() {
                            Tone::Neutral
                        } else {
                            Tone::Accent
                        },
                    );
                    ui.badge(format!(
                        "{} 个目录 · {} 个条目",
                        batch
                            .roots
                            .iter()
                            .map(|root| root.scanned_dirs)
                            .sum::<usize>(),
                        batch
                            .roots
                            .iter()
                            .map(|root| root.scanned_entries)
                            .sum::<usize>()
                    ));
                    if batch.reused_candidates > 0 {
                        ui.badge(format!("增量复用 {}", batch.reused_candidates))
                            .tone(Tone::Success);
                    }
                    if batch.truncated {
                        ui.badge("结果已截断").tone(Tone::Warning);
                    }
                    if batch.cancelled {
                        ui.badge("已取消").tone(Tone::Warning);
                    }
                });
            for outcome in &batch.roots {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::sm())
                    .children(|ui| {
                        ui.text(&outcome.label).font_medium().truncate();
                        ui.text(&outcome.path).mono().text_sm().muted().truncate();
                        ui.spacer();
                        if let Some(error) = &outcome.error {
                            ui.badge("失败").tone(Tone::Danger);
                            ui.text(error).text_sm().muted().truncate();
                        } else {
                            ui.badge(format!("{} 个项目", outcome.projects)).tone(
                                if outcome.projects > 0 {
                                    Tone::Success
                                } else {
                                    Tone::Neutral
                                },
                            );
                            if outcome.reused_candidates > 0 {
                                ui.badge(format!("复用 {}", outcome.reused_candidates));
                            }
                            if outcome.truncated {
                                ui.badge("已截断").tone(Tone::Warning);
                            }
                        }
                    });
                for warning in outcome.warnings.iter().take(3) {
                    ui.text(format!("提示：{warning}"))
                        .text_sm()
                        .muted()
                        .truncate();
                }
            }
            for warning in &batch.warnings {
                ui.text(format!("提示：{warning}")).text_sm().muted();
            }
        });
}

fn draw_scan_preview(ui: &mut Ui<'_>, state: &mut DevScanPreviewState) -> Option<ScanAction> {
    let mut action = None;
    let importing = state.importing;
    let new_count = state
        .items
        .iter()
        .filter(|item| item.item.status == DevImportStatus::New)
        .count();
    let existing_count = state
        .items
        .iter()
        .filter(|item| item.item.status == DevImportStatus::Existing)
        .count();
    let conflict_count = state
        .items
        .iter()
        .filter(|item| item.item.status == DevImportStatus::Conflict)
        .count();
    let needs_input_count = state
        .items
        .iter()
        .filter(|item| item.item.status == DevImportStatus::NeedsInput)
        .count();
    let selected_count = state.items.iter().filter(|item| item.selected).count();

    if let Some(error) = state.error.clone() {
        ui.alert(error).danger().title("导入预览或导入失败");
    }
    if state.items.is_empty() {
        ui.container(Style::column().w_fill().p(tokens::xl()))
            .children(|ui| {
                ui.empty("没有可导入的项目")
                .icon(IconName::Search)
                .description(if state.notes.is_empty() {
                    "本次扫描没有发现可导入的开发项目；可调整扫描目录、深度或项目配置后重新扫描。"
                } else {
                    "本次扫描没有发现可导入的开发项目。"
                });
                for note in &state.notes {
                    ui.text(note).text_sm().muted();
                }
            });
        return action;
    }

    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::md())
        .children(|ui| {
            super::section_heading(
                ui,
                "导入预览",
                Some(
                    "勾选要导入的项目并确认默认任务；冲突项目默认不勾选，已有配置不会被静默覆盖。",
                ),
            );
            ui.row().items_center().gap(tokens::xs()).children(|ui| {
                if ui
                    .button("全选新增")
                    .outline()
                    .small()
                    .disabled(importing)
                    .clicked()
                {
                    action = Some(ScanAction::SelectAllNew);
                }
                if ui
                    .button("清除选择")
                    .ghost()
                    .small()
                    .disabled(importing)
                    .clicked()
                {
                    action = Some(ScanAction::ClearSelection);
                }
                if ui
                    .button(format!("导入所选（{selected_count}）"))
                    .icon(IconName::Check)
                    .primary()
                    .small()
                    .disabled(importing || selected_count == 0)
                    .loading(importing)
                    .clicked()
                {
                    action = Some(ScanAction::ImportSelected);
                }
            });
        });
    ui.row()
        .w_fill()
        .items_center()
        .gap(tokens::sm())
        .children(|ui| {
            ui.badge(format!("新增 {new_count}")).tone(Tone::Success);
            ui.badge(format!("已有配置 {existing_count}"))
                .tone(Tone::Accent);
            ui.badge(format!("冲突 {conflict_count}"))
                .tone(Tone::Danger);
            ui.badge(format!("待补字段 {needs_input_count}"))
                .tone(Tone::Warning);
        });
    for note in &state.notes {
        ui.text(note).text_sm().muted();
    }

    ui.column().w_fill().gap(tokens::md()).children(|ui| {
        for item_state in &mut state.items {
            draw_scan_preview_item(ui, item_state, importing);
        }
    });
    action
}

fn draw_scan_preview_item(
    ui: &mut Ui<'_>,
    state: &mut crate::app::DevScanPreviewItemState,
    importing: bool,
) {
    let status = state.item.status;
    let candidate = state.item.entry.project.clone();
    let entry = &state.item.entry;
    let tasks_empty = candidate.tasks.is_empty();
    let can_select = status != DevImportStatus::Existing && !tasks_empty;
    let mut selected = state.selected;
    ui.card()
        .p(tokens::lg())
        .gap(tokens::sm())
        .w_fill()
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::sm())
                .children(|ui| {
                    if ui
                        .checkbox(&mut selected, "选择导入")
                        .disabled(importing || !can_select)
                        .changed()
                    {
                        state.selected = selected;
                    }
                    ui.badge(status.label()).tone(status.tone());
                    if state.item.name_conflict {
                        ui.badge("名称冲突").tone(Tone::Danger);
                    }
                    for technology in &candidate.technologies {
                        ui.badge(technology.as_str());
                    }
                    if candidate.workspace_root.is_some() {
                        ui.badge(format!(
                            "工作区子包 · {}",
                            candidate.workspace_name.as_deref().unwrap_or("")
                        ))
                        .tone(Tone::Accent);
                    }
                    ui.spacer();
                    ui.text(format!(
                        "{} · {}",
                        entry.location.label(),
                        entry.target_working_dir()
                    ))
                    .mono()
                    .text_sm()
                    .muted()
                    .truncate();
                });

            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::sm())
                .children(|ui| {
                    ui.text("项目名称").text_sm().muted();
                    ui.text_input(&mut state.name)
                        .aria_label("导入后的项目名称")
                        .w(260.0)
                        .disabled(importing);
                    ui.text("默认启动任务").text_sm().muted();
                    let mut options: Vec<(String, String)> =
                        vec![(String::new(), "请选择默认任务".to_string())];
                    for task in &candidate.tasks {
                        options.push((
                            task.key.clone(),
                            format!(
                                "{}（{}）",
                                task.name,
                                if task.persistent {
                                    "常驻"
                                } else {
                                    "一次性"
                                }
                            ),
                        ));
                    }
                    let mut default_key = state.default_task_key.clone();
                    if ui
                        .select(&mut default_key, &options)
                        .aria_label("导入项目的默认启动任务")
                        .w(260.0)
                        .disabled(importing || tasks_empty)
                        .changed()
                    {
                        state.default_task_key = default_key;
                    }
                    if tasks_empty {
                        ui.badge("缺少启动任务").tone(Tone::Warning);
                    } else if state.default_task_key.trim().is_empty() {
                        ui.badge("请选择默认任务").tone(Tone::Warning);
                    }
                });

            let mut meta = Vec::new();
            if let Some(spec) = &candidate.node_version_spec {
                meta.push(format!(
                    "Node.js 推荐：{spec}（{}）",
                    candidate
                        .node_version_source
                        .as_deref()
                        .unwrap_or("自动识别")
                ));
            } else if candidate
                .technologies
                .iter()
                .any(|technology| technology == "Node.js")
            {
                meta.push("Node.js：自动识别（未发现版本约束文件）".to_string());
            }
            if let Some(summary) = &candidate.package_manager_summary {
                meta.push(format!("包管理器：{summary}"));
            }
            if let Some(venv) = &candidate.virtualenv {
                meta.push(format!("Python 虚拟环境：{venv}"));
            }
            if !candidate.compose_files.is_empty() {
                meta.push(format!(
                    "Compose 文件：{}",
                    candidate.compose_files.join("、")
                ));
            }
            if let Some(root) = &candidate.workspace_root {
                meta.push(format!(
                    "工作区：{}（{root}）",
                    candidate.workspace_name.as_deref().unwrap_or("")
                ));
            }
            if !candidate.workspace_members.is_empty() {
                meta.push(format!(
                    "包含子包：{}",
                    candidate.workspace_members.join("、")
                ));
            }
            if !meta.is_empty() {
                ui.text(meta.join(" · ")).text_sm().muted().truncate();
            }

            if !candidate.tasks.is_empty() {
                ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                    for task in &candidate.tasks {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(tokens::xs())
                            .children(|ui| {
                                ui.badge(if task.persistent {
                                    "常驻"
                                } else {
                                    "一次性"
                                })
                                .tone(if task.persistent {
                                    Tone::Success
                                } else {
                                    Tone::Neutral
                                });
                                ui.text(&task.name).font_medium();
                                ui.text(format!("{} {}", task.program, task.args.join(" ")))
                                    .mono()
                                    .text_sm()
                                    .muted()
                                    .truncate();
                                ui.spacer();
                                ui.text(&task.source).text_sm().muted().truncate();
                            });
                        for warning in &task.warnings {
                            ui.text(format!("任务提示：{warning}")).text_sm().muted();
                        }
                    }
                });
            }

            let missing_tone = ui.theme().warning;
            for field in &candidate.missing_fields {
                ui.text(format!("待补字段：{field}"))
                    .text_sm()
                    .text_color(missing_tone);
            }
            for warning in &candidate.warnings {
                ui.text(format!("提示：{warning}")).text_sm().muted();
            }
            for note in &state.item.notes {
                let tone = if state.item.status == DevImportStatus::Conflict
                    || state.item.status == DevImportStatus::NeedsInput
                {
                    ui.theme().danger
                } else {
                    ui.theme().muted
                };
                ui.text(format!("说明：{note}")).text_sm().text_color(tone);
            }
        });
}

fn draw_environments_tab(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if let Some(error) = app.dev_environments_error.clone() {
        ui.alert(error).danger().title("无法检测开发环境");
    }
    if app.dev_environments_loading && app.dev_environments.is_empty() {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text("正在检测 Windows 与 WSL 开发环境…").muted();
        });
        return;
    }
    let views = app.dev_environments.clone();
    if views.is_empty() {
        ui.container(Style::column().w_fill().p(tokens::xxl())).children(|ui| {
            ui.empty("尚未检测开发环境")
                .icon(IconName::Server)
                .description("按 Windows 与 WSL 发行版检测可用 Shell、Node.js 版本、nvm、包管理器和语言工具；检测只读取文件并执行版本查询，不安装或切换工具。")
                .children(|ui| {
                    if ui
                        .button("开始检测")
                        .icon(IconName::Refresh)
                        .outline()
                        .small()
                        .loading(app.dev_environments_loading)
                        .disabled(app.dev_environments_loading)
                        .clicked()
                    {
                        app.refresh_dev_environments();
                    }
                });
        });
        return;
    }
    ui.grid(420.0).w_fill().gap(tokens::lg()).children(|ui| {
        for view in &views {
            draw_environment_card(ui, view);
        }
    });
}

fn draw_environment_card(ui: &mut Ui<'_>, view: &DevEnvironmentView) {
    ui.card()
        .p(tokens::xl())
        .gap(tokens::md())
        .w_fill()
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::md())
                .children(|ui| {
                    super::icon_tile(
                        ui,
                        &EntityVisual {
                            icon: IconName::Server,
                            emoji: None,
                            label: "环境".into(),
                        },
                        34.0,
                        18.0,
                        Tone::Accent,
                    );
                    ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                        ui.row().items_center().gap(tokens::xs()).children(|ui| {
                            ui.text(&view.label).font_medium();
                            match &view.report {
                                Ok(report) => {
                                    ui.badge(if report.available {
                                        "已检测"
                                    } else {
                                        "未发现可用工具"
                                    })
                                    .tone(
                                        if report.available {
                                            Tone::Success
                                        } else {
                                            Tone::Warning
                                        },
                                    );
                                }
                                Err(_) => {
                                    ui.badge("检测失败").tone(Tone::Danger);
                                }
                            }
                        });
                        ui.text(view.location.label()).text_sm().muted();
                    });
                });
            match &view.report {
                Err(error) => {
                    ui.alert(error.clone()).danger().title("环境检测失败");
                }
                Ok(report) => {
                    ui.separator();
                    ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                        if let Some(nvm_dir) = &report.node.nvm_dir {
                            ui.text(format!("nvm 目录：{nvm_dir}"))
                                .mono()
                                .text_sm()
                                .muted()
                                .truncate();
                        } else {
                            ui.text("未发现 nvm 目录").text_sm().muted();
                        }
                        ui.row().items_center().gap(tokens::xs()).children(|ui| {
                            ui.text("Node.js 版本").text_sm().font_medium();
                            if report.node.installed_versions.is_empty() {
                                ui.text("未发现已安装版本").text_sm().muted();
                            } else {
                                for version in report.node.installed_versions.iter().take(12) {
                                    let is_default = report.node.default_version.as_deref()
                                        == Some(version.as_str());
                                    ui.badge(format!(
                                        "v{version}{}",
                                        if is_default { " 默认" } else { "" }
                                    ))
                                    .tone(if is_default {
                                        Tone::Success
                                    } else {
                                        Tone::Neutral
                                    });
                                }
                                if report.node.installed_versions.len() > 12 {
                                    ui.badge(format!(
                                        "+{}",
                                        report.node.installed_versions.len() - 12
                                    ));
                                }
                            }
                        });
                        if let Some(default) = &report.node.default_version {
                            ui.text(format!("nvm 默认版本：v{default}"))
                                .text_sm()
                                .muted();
                        }
                        if let Some(version) = &report.node.system_version {
                            ui.text(format!(
                                "PATH 中的 Node.js：{version} · {}",
                                report.node.system_path.as_deref().unwrap_or("未知路径")
                            ))
                            .mono()
                            .text_sm()
                            .muted()
                            .truncate();
                        } else if report.node.system_path.is_some() {
                            ui.text(format!(
                                "PATH 中的 Node.js：{}",
                                report.node.system_path.as_deref().unwrap_or("")
                            ))
                            .mono()
                            .text_sm()
                            .muted()
                            .truncate();
                        }
                        if let Some(error) = &report.node.error {
                            let warning = ui.theme().warning;
                            ui.text(format!("Node.js 检测提示：{error}"))
                                .text_sm()
                                .text_color(warning);
                        }
                    });
                    let available_shells: Vec<_> = report
                        .shells
                        .iter()
                        .filter(|shell| shell.path.is_some() && shell.error.is_none())
                        .collect();
                    if !available_shells.is_empty() {
                        ui.text("可用 Shell").text_sm().font_medium();
                        ui.flow().w_fill().gap(tokens::xs()).children(|ui| {
                            for shell in available_shells {
                                ui.badge(format!(
                                    "{} {}",
                                    shell.tool,
                                    shell.version.as_deref().unwrap_or("可用")
                                ))
                                .tone(Tone::Neutral);
                            }
                        });
                    }
                    ui.text("工具").text_sm().font_medium();
                    let available_tools: Vec<_> = report
                        .tools
                        .iter()
                        .filter(|tool| tool.path.is_some() && tool.error.is_none())
                        .collect();
                    if available_tools.is_empty() {
                        ui.text("未在 PATH 中发现常用语言或包管理工具")
                            .text_sm()
                            .muted();
                    } else {
                        ui.flow().w_fill().gap(tokens::xs()).children(|ui| {
                            for tool in available_tools {
                                ui.badge(format!(
                                    "{} {}",
                                    tool.tool,
                                    tool.version.as_deref().unwrap_or("可用")
                                ))
                                .tone(Tone::Success);
                            }
                        });
                    }
                    let danger = ui.theme().danger;
                    for tool in &report.tools {
                        if tool.path.is_some() {
                            if let Some(error) = &tool.error {
                                ui.text(format!("{} 检测失败：{error}", tool.tool))
                                    .text_sm()
                                    .text_color(danger);
                            }
                        }
                    }
                    for shell in &report.shells {
                        if shell.path.is_some() {
                            if let Some(error) = &shell.error {
                                ui.text(format!("{} 检测失败：{error}", shell.tool))
                                    .text_sm()
                                    .text_color(danger);
                            }
                        }
                    }
                    for warning in &report.warnings {
                        ui.text(format!("提示：{warning}")).text_sm().muted();
                    }
                }
            }
        });
}

fn draw_projects_tab(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let can_create = app.dev_warning.is_none();
    let mut action: Option<Action> = None;

    if let Some(warning) = app.dev_warning.clone() {
        ui.alert(warning)
            .danger()
            .title("开发服务配置未载入，原文件保持不变");
        if ui.button("重新载入配置").outline().small().clicked() {
            app.refresh_dev_projects();
        }
    }
    if let Some(error) = app.dev_error.clone() {
        ui.alert(error).danger().title("无法载入开发服务");
        if ui.button("重新载入").outline().small().clicked() {
            app.refresh_dev_projects();
        }
    }

    if app.dev_loading {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text("正在加载开发项目…").muted();
        });
    } else {
        let projects = app.dev_projects.clone();
        let mut query = app.dev_query.clone();
        let mut favorites_only = app.dev_favorites_only;
        let mut filter_changed = false;

        ui.row()
            .w_fill()
            .items_center()
            .gap(tokens::md())
            .children(|ui| {
                if ui
                    .text_input(&mut query)
                    .placeholder("搜索项目、分组、任务、目录或 Node.js 版本")
                    .aria_label("搜索开发项目")
                    .clearable()
                    .w(360.0)
                    .changed()
                {
                    filter_changed = true;
                }
                let mut filter_index = if favorites_only { 1u8 } else { 0u8 };
                let options = [(0u8, "全部项目"), (1u8, "仅收藏")];
                if ui
                    .select(&mut filter_index, &options)
                    .aria_label("按收藏筛选开发项目")
                    .w(140.0)
                    .changed()
                {
                    favorites_only = filter_index == 1;
                    filter_changed = true;
                }
                ui.spacer();
                let total_tasks: usize = projects.iter().map(|project| project.tasks.len()).sum();
                ui.text(format!(
                    "{} 个项目 · {} 个任务",
                    projects.len(),
                    total_tasks
                ))
                .text_sm()
                .muted();
            });
        if filter_changed {
            app.dev_query = query;
            app.dev_favorites_only = favorites_only;
        }

        let query = app.dev_query.clone();
        let favorites_only = app.dev_favorites_only;
        let runs = app.dev_runs.clone();
        let task_operation = app.dev_task_operation.clone();
        let filtered: Vec<_> = projects
            .iter()
            .filter(|project| !favorites_only || project.favorite)
            .filter(|project| matches_query(project, &query))
            .collect();

        if projects.is_empty() && can_create {
            ui.container(Style::column().w_fill().p(tokens::xxl()))
                .children(|ui| {
                    ui.empty("创建第一个开发项目")
                        .icon(IconName::Code)
                        .description(
                            "记录项目的运行环境、工作目录、启动命令和 Node.js 版本；以后无需切换目录或手动执行 nvm use。",
                        )
                        .children(|ui| {
                            if ui
                                .button("新建开发项目")
                                .icon(IconName::Plus)
                                .primary()
                                .clicked()
                            {
                                action = Some(Action::Add);
                            }
                        });
                });
        } else if filtered.is_empty() {
            ui.container(Style::column().w_fill().p(tokens::xxl()))
                .children(|ui| {
                    ui.empty("没有匹配的开发项目")
                        .icon(IconName::Search)
                        .description("调整搜索关键词或收藏筛选，或者清除条件查看全部项目。")
                        .children(|ui| {
                            if ui.button("清除筛选").outline().small().clicked() {
                                action = Some(Action::ClearSearch);
                            }
                        });
                });
        } else {
            ui.grid(380.0).w_fill().gap(tokens::lg()).children(|ui| {
                for project in &filtered {
                    let visual = resolve_entity_icon(project.icon.as_deref(), "folder");
                    let task_busy = task_operation
                        .as_ref()
                        .is_some_and(|(project_id, _, _)| project_id == &project.id);
                    let busy =
                        app.dev_operation.as_deref() == Some(project.id.as_str()) || task_busy;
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
                                        ui.row().items_center().gap(tokens::xs()).children(|ui| {
                                            if ui
                                                .button(&project.name)
                                                .link()
                                                .aria_label(format!(
                                                    "编辑开发项目 {}",
                                                    project.name
                                                ))
                                                .clicked()
                                            {
                                                action = Some(Action::Edit(project.id.clone()));
                                            }
                                            if project.favorite {
                                                ui.badge("已收藏").tone(Tone::Accent);
                                            }
                                            if !project.group.trim().is_empty() {
                                                ui.badge(&project.group);
                                            }
                                        });
                                        let desc = if project.description.trim().is_empty() {
                                            format!("{} 个启动任务", project.tasks.len())
                                        } else {
                                            project.description.clone()
                                        };
                                        ui.text(desc).text_sm().muted().truncate();
                                    });
                                    if ui
                                        .button("")
                                        .icon(IconName::Pin)
                                        .icon_only()
                                        .ghost()
                                        .small()
                                        .tooltip(if project.favorite {
                                            "取消收藏"
                                        } else {
                                            "收藏并置顶"
                                        })
                                        .aria_label(if project.favorite {
                                            "取消收藏开发项目"
                                        } else {
                                            "收藏开发项目"
                                        })
                                        .disabled(busy)
                                        .clicked()
                                    {
                                        action = Some(Action::ToggleFavorite(
                                            project.id.clone(),
                                            !project.favorite,
                                        ));
                                    }
                                });

                            if !project.tasks.is_empty() {
                                ui.separator();
                                for (task_index, task) in project.tasks.iter().enumerate() {
                                    let is_default = project.default_task_id == task.id;
                                    let run = runs.iter().find(|run| {
                                        run.project_id == project.id && run.task_id == task.id
                                    });
                                    let phase =
                                        run.map(|run| run.phase).unwrap_or(DevRunPhase::Stopped);
                                    let busy_action = task_operation
                                        .as_ref()
                                        .filter(|(project_id, task_id, _)| {
                                            project_id == &project.id && task_id == &task.id
                                        })
                                        .map(|(_, _, action)| *action);
                                    let task_busy = busy_action.is_some();
                                    let preview = crate::dev::preview_task(
                                        &project.name,
                                        &project.node_version,
                                        task,
                                    );
                                    ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                                        ui.row()
                                            .w_fill()
                                            .items_center()
                                            .gap(tokens::xs())
                                            .children(|ui| {
                                                if is_default {
                                                    ui.badge("默认").tone(Tone::Accent);
                                                }
                                                ui.text(&task.name).font_medium().truncate();
                                                ui.spacer();
                                                ui.badge(phase.label()).tone(phase_tone(phase));
                                            });
                                        ui.text(&preview.target).text_sm().muted().truncate();
                                        ui.text(&preview.command_line).mono().text_sm().truncate();
                                        if let Some(run) = run {
                                            let detail = run
                                                .exit_code
                                                .map(|code| {
                                                    format!(
                                                        "{} · 退出码 {}",
                                                        run.message,
                                                        format_exit_code(code)
                                                    )
                                                })
                                                .unwrap_or_else(|| run.message.clone());
                                            ui.text(detail).text_sm().muted().truncate();
                                        }
                                        ui.row()
                                            .w_fill()
                                            .items_center()
                                            .gap(tokens::xs())
                                            .children(|ui| {
                                                match phase {
                                                    DevRunPhase::Running => {
                                                        if ui
                                                            .button("停止")
                                                            .outline()
                                                            .small()
                                                            .disabled(task_busy)
                                                            .loading(
                                                                busy_action
                                                                    == Some(DevTaskAction::Stop),
                                                            )
                                                            .clicked()
                                                        {
                                                            action = Some(Action::StopTask(
                                                                project.id.clone(),
                                                                task.id.clone(),
                                                            ));
                                                        }
                                                        if ui
                                                            .button("重启")
                                                            .icon(IconName::Sync)
                                                            .outline()
                                                            .small()
                                                            .disabled(task_busy)
                                                            .loading(
                                                                busy_action
                                                                    == Some(DevTaskAction::Restart),
                                                            )
                                                            .clicked()
                                                        {
                                                            action = Some(Action::RestartTask(
                                                                project.id.clone(),
                                                                task.id.clone(),
                                                            ));
                                                        }
                                                    }
                                                    phase if phase.is_active() => {
                                                        ui.spinner();
                                                        ui.text(phase.label()).text_sm().muted();
                                                    }
                                                    _ => {
                                                        if ui
                                                            .button("启动")
                                                            .icon(IconName::Play)
                                                            .outline()
                                                            .small()
                                                            .disabled(task_busy)
                                                            .loading(
                                                                busy_action
                                                                    == Some(DevTaskAction::Start),
                                                            )
                                                            .clicked()
                                                        {
                                                            action = Some(Action::StartTask(
                                                                project.id.clone(),
                                                                task.id.clone(),
                                                            ));
                                                        }
                                                    }
                                                }
                                                if ui
                                                    .button("日志")
                                                    .icon(IconName::Terminal)
                                                    .ghost()
                                                    .small()
                                                    .disabled(task_busy)
                                                    .clicked()
                                                {
                                                    action = Some(Action::Logs(
                                                        project.id.clone(),
                                                        task.id.clone(),
                                                    ));
                                                }
                                                if ui
                                                    .button("预览")
                                                    .ghost()
                                                    .small()
                                                    .disabled(task_busy)
                                                    .clicked()
                                                {
                                                    action = Some(Action::Preview(
                                                        project.id.clone(),
                                                        task.id.clone(),
                                                    ));
                                                }
                                            });
                                    });
                                    if task_index + 1 < project.tasks.len() {
                                        ui.separator();
                                    }
                                }
                            }

                            ui.row()
                                .w_fill()
                                .justify_between()
                                .items_center()
                                .gap(tokens::sm())
                                .children(|ui| {
                                    if project.tasks.is_empty() {
                                        ui.text("尚未配置启动任务").text_sm().muted();
                                    } else {
                                        ui.text(format!("{} 个启动任务", project.tasks.len()))
                                            .text_sm()
                                            .muted();
                                    }
                                    ui.row().gap(tokens::xs()).children(|ui| {
                                        if ui
                                            .button("编辑")
                                            .icon(IconName::Edit)
                                            .outline()
                                            .small()
                                            .disabled(busy)
                                            .clicked()
                                        {
                                            action = Some(Action::Edit(project.id.clone()));
                                        }
                                        if ui
                                            .button("删除")
                                            .icon(IconName::Trash)
                                            .ghost()
                                            .small()
                                            .disabled(busy)
                                            .clicked()
                                        {
                                            action = Some(Action::Delete(project.id.clone()));
                                        }
                                    });
                                });
                        });
                }
            });
        }
    }

    match action {
        Some(Action::Add) => {
            app.open_add_dev_project();
            ui.open_dialog("dev_project");
        }
        Some(Action::Edit(id)) => {
            app.open_edit_dev_project(&id);
            ui.open_dialog("dev_project");
        }
        Some(Action::Delete(id)) => {
            app.dev_delete_confirm = Some(id);
        }
        Some(Action::ToggleFavorite(id, favorite)) => {
            app.toggle_dev_project_favorite(id, favorite);
        }
        Some(Action::Preview(project_id, task_id)) => {
            app.open_dev_preview(&project_id, &task_id);
        }
        Some(Action::StartTask(project_id, task_id)) => {
            app.start_dev_task(project_id, task_id);
        }
        Some(Action::StopTask(project_id, task_id)) => {
            app.stop_dev_task(project_id, task_id);
        }
        Some(Action::RestartTask(project_id, task_id)) => {
            app.restart_dev_task(project_id, task_id);
        }
        Some(Action::Logs(project_id, task_id)) => {
            app.open_dev_logs(&project_id, &task_id);
            ui.open_dialog("dev_logs");
        }
        Some(Action::ClearSearch) => {
            app.dev_query.clear();
            app.dev_favorites_only = false;
        }
        None => {}
    }
}

fn draw_docker_tab(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if let Some(warning) = app.dev_docker_warning.clone() {
        ui.alert(warning)
            .danger()
            .title("Docker 配置未载入，原文件保持不变");
        if ui.button("重新载入配置").outline().small().clicked() {
            app.refresh_dev_docker_resources();
        }
    }
    if let Some(error) = app.dev_docker_error.clone() {
        ui.alert(error).danger().title("无法读取 Docker 运行状态");
        if ui.button("重新读取状态").outline().small().clicked() {
            app.refresh_dev_docker_state(true);
        }
    }

    let mut action = draw_docker_discovery(app, ui);

    ui.row()
        .w_fill()
        .items_center()
        .gap(tokens::md())
        .children(|ui| {
            if app.dev_docker_loading {
                ui.spinner();
                ui.text("正在读取 Docker 与服务配置…").text_sm().muted();
            } else {
                ui.text(format!(
                    "{} 个容器绑定 · {} 个 Compose 项目 · {} 个 Nginx 站点",
                    app.dev_docker_containers.len(),
                    app.dev_docker_compose.len(),
                    app.dev_docker_sites.len()
                ))
                .text_sm()
                .muted();
            }
            if let Some(key) = app.dev_docker_operation.as_deref() {
                ui.spinner();
                ui.text(docker_operation_label(key)).text_sm().muted();
            }
            ui.spacer();
            if ui
                .button("刷新运行状态")
                .icon(IconName::Sync)
                .outline()
                .small()
                .disabled(app.dev_docker_operation.is_some())
                .clicked()
            {
                action = Some(DockerAction::RefreshState);
            }
        });

    if action.is_none() {
        action = draw_container_bindings(app, ui);
    }
    if let Some(next) = draw_compose_bindings(app, ui).filter(|_| action.is_none()) {
        action = Some(next);
    }
    if let Some(next) = draw_nginx_sites(app, ui).filter(|_| action.is_none()) {
        action = Some(next);
    }
    if let Some(next) = draw_nginx_config_section(app, ui).filter(|_| action.is_none()) {
        action = Some(next);
    }

    match action {
        Some(DockerAction::RefreshState) => {
            app.refresh_dev_docker_resources();
            app.refresh_dev_docker_state(true);
        }
        Some(DockerAction::BindDiscovered { host, id, name }) => {
            app.open_prefilled_dev_docker_container(host, &id, &name);
        }
        Some(DockerAction::AddContainer) => app.open_add_dev_docker_container(),
        Some(DockerAction::EditContainer(id)) => app.open_edit_dev_docker_container(&id),
        Some(DockerAction::StartContainer(id)) => app.start_dev_docker_container(id),
        Some(DockerAction::StopContainer(id)) => app.stop_dev_docker_container(id),
        Some(DockerAction::ContainerLogs { id, title }) => {
            app.open_dev_docker_logs(DevDockerKind::Container, id, title);
        }
        Some(DockerAction::DeleteContainer { id, name }) => {
            app.ask_delete_dev_docker(DevDockerKind::Container, id, name);
        }
        Some(DockerAction::AddCompose) => app.open_add_dev_docker_compose(),
        Some(DockerAction::EditCompose(id)) => app.open_edit_dev_docker_compose(&id),
        Some(DockerAction::StartCompose(id)) => app.start_dev_docker_compose(id),
        Some(DockerAction::StopCompose(id)) => app.stop_dev_docker_compose(id),
        Some(DockerAction::ComposeLogs { id, title }) => {
            app.open_dev_docker_logs(DevDockerKind::Compose, id, title);
        }
        Some(DockerAction::DeleteCompose { id, name }) => {
            app.ask_delete_dev_docker(DevDockerKind::Compose, id, name);
        }
        Some(DockerAction::AddSite) => app.open_add_dev_docker_nginx_site(),
        Some(DockerAction::EditSite(id)) => app.open_edit_dev_docker_nginx_site(&id),
        Some(DockerAction::StartSite(id)) => app.start_dev_docker_nginx_site(id),
        Some(DockerAction::StopSite(id)) => app.stop_dev_docker_nginx_site(id),
        Some(DockerAction::CheckSite(id)) => app.check_dev_docker_nginx_site(id),
        Some(DockerAction::SiteLogs { kind, id, title }) => {
            app.open_dev_docker_logs(kind, id, title);
        }
        Some(DockerAction::DeleteSite { id, name }) => {
            app.ask_delete_dev_docker(DevDockerKind::Site, id, name);
        }
        Some(DockerAction::CheckNginx(id)) => app.test_dev_docker_nginx(id),
        Some(DockerAction::ReloadNginxConfirm) => app.ask_reload_dev_docker_nginx(),
        None => {}
    }
}

fn docker_operation_label(key: &str) -> &'static str {
    if key.starts_with("container-start:") {
        "正在启动容器…"
    } else if key.starts_with("container-stop:") {
        "正在停止或释放容器…"
    } else if key.starts_with("compose-start:") {
        "正在启动 Compose 项目…"
    } else if key.starts_with("compose-stop:") {
        "正在停止本应用启动的 Compose 容器…"
    } else if key.starts_with("site-start:") {
        "正在启动 Nginx 站点…"
    } else if key.starts_with("site-stop:") {
        "正在停止或释放 Nginx 站点…"
    } else if key.starts_with("site-check:") {
        "正在检查 Nginx 站点…"
    } else if key.starts_with("nginx-test:") {
        "正在读取 nginx -T 配置并执行 nginx -t…"
    } else if key.starts_with("nginx-reload:") {
        "正在确认并重载 Nginx…"
    } else {
        "正在执行 Docker 操作…"
    }
}

fn draw_docker_discovery(app: &mut DesktopApp, ui: &mut Ui<'_>) -> Option<DockerAction> {
    let mut action: Option<DockerAction> = None;
    let scanning = app.dev_docker_discovery_loading;
    let mut host_wsl = app.dev_docker_scan_host_wsl;
    let mut distro = app.dev_docker_scan_distro.clone();
    let mut scan = false;
    ui.card()
        .p(tokens::xl())
        .gap(tokens::md())
        .w_fill()
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_start()
                .justify_between()
                .gap(tokens::md())
                .children(|ui| {
                    ui.column().gap(tokens::xxs()).children(|ui| {
                        ui.text("发现 Docker 容器").font_medium();
                        ui.text("扫描只执行只读 Docker 查询，用于查看引擎与容器并提供绑定入口；不会启动、停止或修改任何容器。")
                            .text_sm()
                            .muted();
                    });
                    ui.row().items_center().gap(tokens::sm()).children(|ui| {
                        let mut host_index = if host_wsl { 1u8 } else { 0u8 };
                        let options = [(0u8, "Windows"), (1u8, "WSL")];
                        if ui
                            .select(&mut host_index, &options)
                            .aria_label("扫描 Docker 的环境")
                            .w(120.0)
                            .changed()
                        {
                            host_wsl = host_index == 1;
                        }
                        if host_wsl {
                            ui.text_input(&mut distro)
                                .placeholder("WSL 发行版，例如 Ubuntu")
                                .aria_label("扫描 Docker 的 WSL 发行版")
                                .w(190.0);
                        }
                        if ui
                            .button("扫描")
                            .icon(IconName::Search)
                            .outline()
                            .small()
                            .loading(scanning)
                            .disabled(
                                scanning || (host_wsl && distro.trim().is_empty()),
                            )
                            .clicked()
                        {
                            scan = true;
                        }
                    });
                });
        });
    app.dev_docker_scan_host_wsl = host_wsl;
    app.dev_docker_scan_distro = distro;
    if scan {
        app.scan_dev_docker();
    }

    if let Some(error) = app.dev_docker_discovery_error.clone() {
        ui.alert(error).danger().title("Docker 扫描失败");
    }
    if app.dev_docker_discovery_loading {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text("正在扫描 Docker 环境…").muted();
        });
        return action;
    }
    let Some(discovery) = app.dev_docker_discovery.clone() else {
        return action;
    };
    let scan_host = if app.dev_docker_scan_host_wsl {
        DockerHost::Wsl {
            distro: app.dev_docker_scan_distro.trim().to_string(),
        }
    } else {
        DockerHost::Windows
    };
    ui.card()
        .p(tokens::xl())
        .gap(tokens::md())
        .w_fill()
        .children(|ui| {
            draw_discovery_result(
                ui,
                &discovery,
                &scan_host,
                &app.dev_docker_containers,
                &mut action,
            );
        });
    action
}

fn draw_discovery_result(
    ui: &mut Ui<'_>,
    discovery: &DockerDiscovery,
    scan_host: &DockerHost,
    bindings: &[crate::dev::DevContainerBinding],
    action: &mut Option<DockerAction>,
) {
    let engine = &discovery.engine;
    ui.row()
        .w_fill()
        .items_center()
        .gap(tokens::sm())
        .children(|ui| {
            ui.text(format!(
                "引擎：{}",
                if engine.name.trim().is_empty() {
                    "Docker"
                } else {
                    engine.name.trim()
                }
            ))
            .font_medium();
            if !engine.server_version.trim().is_empty() {
                ui.badge(format!("v{}", engine.server_version.trim()));
            }
            if !engine.os_type.trim().is_empty() {
                ui.badge(engine.os_type.trim());
            }
            ui.badge(format!("{} 个容器", discovery.containers.len()));
            ui.spacer();
            ui.text(scan_host.label()).text_sm().muted();
        });
    ui.text(format!(
        "上下文 {} · 引擎 ID {}",
        if engine.context.trim().is_empty() {
            "default"
        } else {
            engine.context.trim()
        },
        engine.engine_id.trim()
    ))
    .mono()
    .text_sm()
    .muted()
    .truncate();
    ui.separator();
    if discovery.containers.is_empty() {
        ui.text(
            "该环境中没有 Docker 容器。可在容器创建后重新扫描，或手动填写容器名称/ID 创建绑定。",
        )
        .text_sm()
        .muted();
        return;
    }
    ui.scroll()
        .w_fill()
        .h(220.0)
        .scrollbar(cpui::Scrollbar::Scroll)
        .children(|ui| {
            ui.column().w_fill().gap(tokens::sm()).children(|ui| {
                for container in &discovery.containers {
                    let already_bound = bindings.iter().any(|binding| {
                        binding.host == *scan_host
                            && (binding
                                .container_id
                                .eq_ignore_ascii_case(container.id.trim())
                                || container
                                    .id
                                    .trim()
                                    .starts_with(binding.container_id.trim()))
                    });
                    let (state_label, state_tone) =
                        container_state_label(&container.state, &container.status);
                    let name = clean_container_name(&container.name);
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::md())
                        .children(|ui| {
                            ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                                ui.row().items_center().gap(tokens::xs()).children(|ui| {
                                    ui.text(if name.is_empty() {
                                        "（未命名容器）"
                                    } else {
                                        name
                                    })
                                    .font_medium()
                                    .truncate();
                                    ui.badge(state_label).tone(state_tone);
                                    if let Some(project) = container
                                        .compose_project
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|value| !value.is_empty())
                                    {
                                        let label = match container
                                            .compose_service
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|value| !value.is_empty())
                                        {
                                            Some(service) => {
                                                format!("Compose · {project} / {service}")
                                            }
                                            None => format!("Compose · {project}"),
                                        };
                                        ui.badge(label);
                                    }
                                });
                                ui.text(format!(
                                    "{} · {}",
                                    container.image.trim(),
                                    container.status.trim()
                                ))
                                .text_sm()
                                .muted()
                                .truncate();
                                let ports = container.ports.trim();
                                ui.text(format!(
                                    "ID {}{}",
                                    short_id(&container.id),
                                    if ports.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · 端口 {ports}")
                                    }
                                ))
                                .mono()
                                .text_sm()
                                .muted()
                                .truncate();
                            });
                            if already_bound {
                                ui.badge("已绑定").tone(Tone::Success);
                            } else if ui
                                .button("绑定")
                                .icon(IconName::Plus)
                                .outline()
                                .small()
                                .tooltip("用此容器预填容器绑定表单；保存时仍会核对 Docker inspect 返回的完整 ID")
                                .clicked()
                            {
                                *action = Some(DockerAction::BindDiscovered {
                                    host: scan_host.clone(),
                                    id: container.id.clone(),
                                    name: if name.is_empty() {
                                        clean_container_name(&container.name).to_string()
                                    } else {
                                        name.to_string()
                                    },
                                });
                            }
                        });
                }
            });
        });
}

fn draw_container_bindings(app: &DesktopApp, ui: &mut Ui<'_>) -> Option<DockerAction> {
    let mut action = None;
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::md())
        .children(|ui| {
            super::section_heading(
                ui,
                "容器绑定",
                Some("绑定现有容器用于开发或 Nginx；启动会复用已在运行的外部容器，停止只作用于本应用启动并核对引擎与完整 ID 的容器。"),
            );
            if ui
                .button("添加容器绑定")
                .icon(IconName::Plus)
                .outline()
                .small()
                .clicked()
            {
                action = Some(DockerAction::AddContainer);
            }
        });
    let containers = app.dev_docker_containers.clone();
    if containers.is_empty() {
        ui.container(Style::column().w_fill().p(tokens::xl())).children(|ui| {
            ui.empty("尚未绑定 Docker 容器")
                .icon(IconName::Containers)
                .description("可在上方扫描当前 Docker 环境后点击「绑定」，或手动填写容器名称/完整 ID 与 Docker 环境。")
                .children(|ui| {
                    if ui
                        .button("绑定容器")
                        .icon(IconName::Plus)
                        .outline()
                        .small()
                        .clicked()
                    {
                        action = Some(DockerAction::AddContainer);
                    }
                });
        });
        return action;
    }
    let view = app.dev_docker_view.clone();
    let busy = app.dev_docker_operation.clone();
    ui.grid(400.0).w_fill().gap(tokens::lg()).children(|ui| {
        for binding in &containers {
            let snapshot = view
                .containers
                .iter()
                .find(|snapshot| snapshot.binding_id == binding.id)
                .cloned()
                .unwrap_or_else(|| ContainerSnapshot::idle(binding));
            let start_key = format!("container-start:{}", binding.id);
            let stop_key = format!("container-stop:{}", binding.id);
            let nginx_key = format!("nginx-test:{}", binding.id);
            let start_loading = busy.as_deref() == Some(start_key.as_str());
            let stop_loading = busy.as_deref() == Some(stop_key.as_str());
            let nginx_loading = busy.as_deref() == Some(nginx_key.as_str());
            let any_busy = busy.is_some();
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
                            super::icon_tile(
                                ui,
                                &EntityVisual {
                                    icon: IconName::Containers,
                                    emoji: None,
                                    label: "容器".into(),
                                },
                                34.0,
                                18.0,
                                Tone::Accent,
                            );
                            ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                                ui.row().items_center().gap(tokens::xs()).children(|ui| {
                                    if ui
                                        .button(&binding.name)
                                        .link()
                                        .aria_label(format!("编辑容器绑定 {}", binding.name))
                                        .clicked()
                                    {
                                        action = Some(DockerAction::EditContainer(binding.id.clone()));
                                    }
                                    ui.badge(binding.host.label());
                                    ui.badge(if snapshot.running {
                                        "运行中"
                                    } else {
                                        snapshot.phase.label()
                                    })
                                    .tone(docker_phase_tone(if snapshot.running {
                                        DockerPhase::Running
                                    } else {
                                        snapshot.phase
                                    }));
                                    if snapshot.owned {
                                        ui.badge("本应用启动").tone(Tone::Accent);
                                    } else if snapshot.running {
                                        ui.badge("外部/复用").tone(Tone::Neutral);
                                    }
                                });
                                if !binding.description.trim().is_empty() {
                                    ui.text(binding.description.trim()).text_sm().muted().truncate();
                                }
                                let container_name = clean_container_name(if snapshot
                                    .container_name
                                    .trim()
                                    .is_empty()
                                {
                                    &binding.container_name
                                } else {
                                    &snapshot.container_name
                                });
                                let container_id = if snapshot.container_id.trim().is_empty() {
                                    &binding.container_id
                                } else {
                                    &snapshot.container_id
                                };
                                ui.text(format!(
                                    "{} · ID {}",
                                    if container_name.is_empty() {
                                        "（未命名）"
                                    } else {
                                        container_name
                                    },
                                    short_id(container_id)
                                ))
                                .mono()
                                .text_sm()
                                .muted()
                                .truncate();
                                if !snapshot.message.trim().is_empty() {
                                    ui.text(&snapshot.message).text_sm().muted().truncate();
                                }
                            });
                        });
                    ui.separator();
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::xs())
                        .children(|ui| {
                            if snapshot.running {
                                if ui
                                    .button(if snapshot.owned { "停止" } else { "释放" })
                                    .outline()
                                    .small()
                                    .disabled(any_busy)
                                    .loading(stop_loading)
                                    .tooltip("只停止本次由 BackSwitch 启动并核对身份后的容器；外部或复用容器保持运行")
                                    .clicked()
                                {
                                    action = Some(DockerAction::StopContainer(binding.id.clone()));
                                }
                            } else if ui
                                .button("启动")
                                .icon(IconName::Play)
                                .outline()
                                .small()
                                .disabled(any_busy)
                                .loading(start_loading)
                                .tooltip("复用已运行容器，或启动已停止容器并记录本次归属")
                                .clicked()
                            {
                                action = Some(DockerAction::StartContainer(binding.id.clone()));
                            }
                            if ui
                                .button("日志")
                                .icon(IconName::Terminal)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::ContainerLogs {
                                    id: binding.id.clone(),
                                    title: format!("{} · 容器日志", binding.name),
                                });
                            }
                            if ui
                                .button("Nginx 检查")
                                .icon(IconName::ShieldCheck)
                                .outline()
                                .small()
                                .disabled(any_busy)
                                .loading(nginx_loading)
                                .tooltip("只读读取容器内 nginx -T 配置并执行 nginx -t，列出受影响站点；不会重载或停止容器")
                                .clicked()
                            {
                                action = Some(DockerAction::CheckNginx(binding.id.clone()));
                            }
                            ui.spacer();
                            if ui
                                .button("编辑")
                                .icon(IconName::Edit)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::EditContainer(binding.id.clone()));
                            }
                            if ui
                                .button("删除")
                                .icon(IconName::Trash)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::DeleteContainer {
                                    id: binding.id.clone(),
                                    name: binding.name.clone(),
                                });
                            }
                        });
                });
        }
    });
    action
}

fn draw_compose_bindings(app: &DesktopApp, ui: &mut Ui<'_>) -> Option<DockerAction> {
    let mut action = None;
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::md())
        .children(|ui| {
            super::section_heading(
                ui,
                "Compose 项目",
                Some("缺失服务创建或拉取前需要确认；只记录本次启动的容器，停止时逐个核对并停止，不执行 compose down。"),
            );
            if ui
                .button("添加 Compose")
                .icon(IconName::Plus)
                .outline()
                .small()
                .clicked()
            {
                action = Some(DockerAction::AddCompose);
            }
        });
    let composes = app.dev_docker_compose.clone();
    if composes.is_empty() {
        ui.container(Style::column().w_fill().p(tokens::xl())).children(|ui| {
            ui.empty("尚未配置 Compose 项目")
                .icon(IconName::Layers)
                .description("保存工作目录、Compose 文件、环境文件和可选服务范围；启动前会检查缺失服务并要求确认。")
                .children(|ui| {
                    if ui
                        .button("添加 Compose")
                        .icon(IconName::Plus)
                        .outline()
                        .small()
                        .clicked()
                    {
                        action = Some(DockerAction::AddCompose);
                    }
                });
        });
        return action;
    }
    let view = app.dev_docker_view.clone();
    let busy = app.dev_docker_operation.clone();
    ui.grid(420.0).w_fill().gap(tokens::lg()).children(|ui| {
        for binding in &composes {
            let snapshot = view
                .compose_projects
                .iter()
                .find(|snapshot| snapshot.binding_id == binding.id)
                .cloned()
                .unwrap_or_else(|| ComposeSnapshot::idle(binding));
            let start_key = format!("compose-start:{}", binding.id);
            let stop_key = format!("compose-stop:{}", binding.id);
            let start_loading = busy.as_deref() == Some(start_key.as_str());
            let stop_loading = busy.as_deref() == Some(stop_key.as_str());
            let any_busy = busy.is_some();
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
                            super::icon_tile(
                                ui,
                                &EntityVisual {
                                    icon: IconName::Layers,
                                    emoji: None,
                                    label: "Compose".into(),
                                },
                                34.0,
                                18.0,
                                Tone::Accent,
                            );
                            ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                                ui.row().items_center().gap(tokens::xs()).children(|ui| {
                                    if ui
                                        .button(&binding.name)
                                        .link()
                                        .aria_label(format!("编辑 Compose 项目 {}", binding.name))
                                        .clicked()
                                    {
                                        action = Some(DockerAction::EditCompose(binding.id.clone()));
                                    }
                                    ui.badge(binding.host.label());
                                    ui.badge(snapshot.phase.label())
                                        .tone(docker_phase_tone(snapshot.phase));
                                    if snapshot.total_count > 0 {
                                        ui.badge(format!(
                                            "运行 {}/{}",
                                            snapshot.running_count, snapshot.total_count
                                        ))
                                        .tone(if snapshot.running_count > 0 {
                                            Tone::Success
                                        } else {
                                            Tone::Neutral
                                        });
                                    }
                                    if !snapshot.owned_container_ids.is_empty() {
                                        ui.badge(format!(
                                            "本应用启动 {}",
                                            snapshot.owned_container_ids.len()
                                        ))
                                        .tone(Tone::Accent);
                                    }
                                });
                                if !binding.description.trim().is_empty() {
                                    ui.text(binding.description.trim()).text_sm().muted().truncate();
                                }
                                ui.text(format!("工作目录：{}", binding.working_dir.trim()))
                                    .mono()
                                    .text_sm()
                                    .muted()
                                    .truncate();
                                let file = if binding.compose_file.trim().is_empty() {
                                    "compose.yaml"
                                } else {
                                    binding.compose_file.trim()
                                };
                                ui.text(format!(
                                    "配置：{} · 服务：{}",
                                    file,
                                    if binding.services.is_empty() {
                                        "全部".to_string()
                                    } else {
                                        binding.services.join(", ")
                                    }
                                ))
                                .text_sm()
                                .muted()
                                .truncate();
                                if let Some(project) = snapshot
                                    .project_name
                                    .as_deref()
                                    .filter(|value| !value.trim().is_empty())
                                {
                                    ui.text(format!("Compose 项目名：{}", project.trim()))
                                        .mono()
                                        .text_sm()
                                        .muted()
                                        .truncate();
                                }
                                if !snapshot.message.trim().is_empty() {
                                    ui.text(&snapshot.message).text_sm().muted().truncate();
                                }
                            });
                        });
                    ui.separator();
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::xs())
                        .children(|ui| {
                            if ui
                                .button("启动")
                                .icon(IconName::Play)
                                .outline()
                                .small()
                                .disabled(any_busy)
                                .loading(start_loading)
                                .tooltip("按计划复用已运行服务；需要创建或拉取缺失服务时先弹出确认")
                                .clicked()
                            {
                                action = Some(DockerAction::StartCompose(binding.id.clone()));
                            }
                            if snapshot.running_count > 0 || snapshot.phase == DockerPhase::Running
                            {
                                if ui
                                    .button("停止")
                                    .outline()
                                    .small()
                                    .disabled(any_busy)
                                    .loading(stop_loading)
                                    .tooltip("核对引擎身份后只停止本应用启动记录的容器，不执行 compose down，不删除容器或卷")
                                    .clicked()
                                {
                                    action = Some(DockerAction::StopCompose(binding.id.clone()));
                                }
                            }
                            if ui
                                .button("日志")
                                .icon(IconName::Terminal)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::ComposeLogs {
                                    id: binding.id.clone(),
                                    title: format!("{} · Compose 日志", binding.name),
                                });
                            }
                            ui.spacer();
                            if ui
                                .button("编辑")
                                .icon(IconName::Edit)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::EditCompose(binding.id.clone()));
                            }
                            if ui
                                .button("删除")
                                .icon(IconName::Trash)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::DeleteCompose {
                                    id: binding.id.clone(),
                                    name: binding.name.clone(),
                                });
                            }
                        });
                });
        }
    });
    action
}

fn draw_nginx_sites(app: &DesktopApp, ui: &mut Ui<'_>) -> Option<DockerAction> {
    let mut action = None;
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::md())
        .children(|ui| {
            super::section_heading(
                ui,
                "Nginx 站点",
                Some("支持共享容器、独立容器、Compose 与反向代理四种方式；就绪状态区分容器运行与站点 HTTP 可用，停止站点不会停止上游开发任务。"),
            );
            if ui
                .button("添加 Nginx 站点")
                .icon(IconName::Plus)
                .outline()
                .small()
                .clicked()
            {
                action = Some(DockerAction::AddSite);
            }
        });
    let sites = app.dev_docker_sites.clone();
    if sites.is_empty() {
        ui.container(Style::column().w_fill().p(tokens::xl())).children(|ui| {
            ui.empty("尚未配置 Nginx 站点")
                .icon(IconName::Globe)
                .description("先保存容器绑定或 Compose 项目，再为站点选择运行方式、站点 URL 与可选上游任务绑定。")
                .children(|ui| {
                    if ui
                        .button("添加 Nginx 站点")
                        .icon(IconName::Plus)
                        .outline()
                        .small()
                        .clicked()
                    {
                        action = Some(DockerAction::AddSite);
                    }
                });
        });
        return action;
    }
    let view = app.dev_docker_view.clone();
    let busy = app.dev_docker_operation.clone();
    ui.column().w_fill().gap(tokens::lg()).children(|ui| {
        for site in &sites {
            let snapshot = view
                .nginx_sites
                .iter()
                .find(|snapshot| snapshot.site_id == site.id)
                .cloned()
                .unwrap_or_else(|| NginxSiteSnapshot::idle(site));
            let start_key = format!("site-start:{}", site.id);
            let stop_key = format!("site-stop:{}", site.id);
            let check_key = format!("site-check:{}", site.id);
            let start_loading = busy.as_deref() == Some(start_key.as_str());
            let stop_loading = busy.as_deref() == Some(stop_key.as_str());
            let check_loading = busy.as_deref() == Some(check_key.as_str());
            let any_busy = busy.is_some();
            let (status_label, status_tone) = site_status(&snapshot);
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
                            super::icon_tile(
                                ui,
                                &EntityVisual {
                                    icon: IconName::Globe,
                                    emoji: None,
                                    label: "Nginx".into(),
                                },
                                34.0,
                                18.0,
                                Tone::Accent,
                            );
                            ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                                ui.row().items_center().gap(tokens::xs()).children(|ui| {
                                    if ui
                                        .button(&site.name)
                                        .link()
                                        .aria_label(format!("编辑 Nginx 站点 {}", site.name))
                                        .clicked()
                                    {
                                        action = Some(DockerAction::EditSite(site.id.clone()));
                                    }
                                    ui.badge(site.mode.label()).tone(match site.mode {
                                        NginxMode::SharedContainer => Tone::Neutral,
                                        NginxMode::IndependentContainer => Tone::Accent,
                                        NginxMode::Compose => Tone::Accent,
                                        NginxMode::ReverseProxy => Tone::Warning,
                                    });
                                    ui.badge(status_label).tone(status_tone);
                                    if snapshot.active {
                                        ui.badge("已激活").tone(Tone::Accent);
                                    }
                                });
                                if !site.description.trim().is_empty() {
                                    ui.text(site.description.trim()).text_sm().muted().truncate();
                                }
                                ui.text(site_binding_summary(app, site))
                                    .text_sm()
                                    .muted()
                                    .truncate();
                                if !snapshot.message.trim().is_empty() {
                                    ui.text(&snapshot.message).text_sm().muted().truncate();
                                }
                            });
                        });
                    if let Some(report) = snapshot.report.as_ref() {
                        draw_site_report(ui, report);
                    }
                    ui.separator();
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::xs())
                        .children(|ui| {
                            if snapshot.active {
                                let label = if site.mode == NginxMode::SharedContainer {
                                    "释放引用"
                                } else {
                                    "停止"
                                };
                                if ui
                                    .button(label)
                                    .outline()
                                    .small()
                                    .disabled(any_busy)
                                    .loading(stop_loading)
                                    .tooltip(match site.mode {
                                        NginxMode::SharedContainer => {
                                            "只释放此站点对共享 Nginx 容器的引用，不会停止共享容器"
                                        }
                                        NginxMode::IndependentContainer
                                        | NginxMode::ReverseProxy => {
                                            "释放站点；仅当没有其他已激活站点引用且容器由本应用启动时才停止容器"
                                        }
                                        NginxMode::Compose => {
                                            "释放站点；仅当没有其他已激活站点引用时停止本应用记录的 Compose 容器，不执行 down"
                                        }
                                    })
                                    .clicked()
                                {
                                    action = Some(DockerAction::StopSite(site.id.clone()));
                                }
                            } else if ui
                                .button("启动")
                                .icon(IconName::Play)
                                .outline()
                                .small()
                                .disabled(any_busy)
                                .loading(start_loading)
                                .clicked()
                            {
                                action = Some(DockerAction::StartSite(site.id.clone()));
                            }
                            if ui
                                .button("检查")
                                .icon(IconName::ShieldCheck)
                                .outline()
                                .small()
                                .disabled(any_busy)
                                .loading(check_loading)
                                .tooltip("只读检查上游任务、上游 URL 与站点 URL；不启动或停止任何容器或任务")
                                .clicked()
                            {
                                action = Some(DockerAction::CheckSite(site.id.clone()));
                            }
                            if let Some((kind, id, title)) = site_logs_target(site) {
                                if ui
                                    .button("日志")
                                    .icon(IconName::Terminal)
                                    .ghost()
                                    .small()
                                    .disabled(any_busy)
                                    .tooltip("读取此站点绑定资源的容器/Compose 日志")
                                    .clicked()
                                {
                                    action = Some(DockerAction::SiteLogs { kind, id, title });
                                }
                            }
                            ui.spacer();
                            if ui
                                .button("编辑")
                                .icon(IconName::Edit)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::EditSite(site.id.clone()));
                            }
                            if ui
                                .button("删除")
                                .icon(IconName::Trash)
                                .ghost()
                                .small()
                                .disabled(any_busy)
                                .clicked()
                            {
                                action = Some(DockerAction::DeleteSite {
                                    id: site.id.clone(),
                                    name: site.name.clone(),
                                });
                            }
                        });
                });
        }
    });
    action
}

fn draw_site_report(ui: &mut Ui<'_>, report: &SiteCheckReport) {
    ui.container(Style::column().w_fill().gap(tokens::xs()).p(tokens::md()))
        .children(|ui| {
            if let Some(upstream) = report.upstream.as_ref() {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::sm())
                    .children(|ui| {
                        ui.text("上游检查").text_sm().font_medium();
                        ui.badge(upstream.description()).tone(if upstream.ok {
                            Tone::Success
                        } else {
                            Tone::Danger
                        });
                        ui.text(&upstream.url).mono().text_sm().muted().truncate();
                    });
            }
            if let Some(site) = report.site.as_ref() {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::sm())
                    .children(|ui| {
                        ui.text("站点检查").text_sm().font_medium();
                        ui.badge(site.description()).tone(if site.ok {
                            Tone::Success
                        } else {
                            Tone::Danger
                        });
                        ui.text(&site.url).mono().text_sm().muted().truncate();
                    });
            }
            if !report.published_ports.is_empty() {
                ui.text(format!("容器端口：{}", report.published_ports.join("，")))
                    .text_sm()
                    .muted()
                    .truncate();
            }
            if !report.mounts.is_empty() {
                ui.text(format!("挂载：{}", report.mounts.join("；")))
                    .text_sm()
                    .muted()
                    .truncate();
            }
            ui.text(if report.ready {
                "检查结果：站点可用"
            } else if report.container_running {
                "检查结果：容器运行中，站点不可用"
            } else {
                "检查结果：容器未运行或上游未就绪"
            })
            .text_sm()
            .muted();
        });
}

fn site_binding_summary(app: &DesktopApp, site: &crate::dev::DevNginxSite) -> String {
    let container_name = |id: &str| {
        app.dev_docker_containers
            .iter()
            .find(|binding| binding.id == id)
            .map(|binding| binding.name.clone())
            .unwrap_or_else(|| format!("绑定已缺失（{id}）"))
    };
    let compose_name = |id: &str| {
        app.dev_docker_compose
            .iter()
            .find(|binding| binding.id == id)
            .map(|binding| binding.name.clone())
            .unwrap_or_else(|| format!("绑定已缺失（{id}）"))
    };
    match site.mode {
        NginxMode::SharedContainer | NginxMode::IndependentContainer => format!(
            "容器：{} · 站点 URL：{}",
            container_name(site.container_binding_id.trim()),
            site.site_url.trim()
        ),
        NginxMode::Compose => format!(
            "Compose：{} · 站点 URL：{}",
            compose_name(site.compose_binding_id.trim()),
            site.site_url.trim()
        ),
        NginxMode::ReverseProxy => {
            let task_part = upstream_task_summary(app, site);
            format!(
                "容器：{} · 上游：{}{} · 站点 URL：{}",
                container_name(site.container_binding_id.trim()),
                site.upstream_url.trim(),
                task_part,
                site.site_url.trim()
            )
        }
    }
}

fn upstream_task_summary(app: &DesktopApp, site: &crate::dev::DevNginxSite) -> String {
    let project_id = site.upstream_project_id.trim();
    let task_id = site.upstream_task_id.trim();
    if project_id.is_empty() && task_id.is_empty() {
        return String::new();
    }
    let Some(project) = app
        .dev_projects
        .iter()
        .find(|project| project.id == project_id)
    else {
        return format!(" · 上游任务：绑定已缺失（{project_id}）");
    };
    let Some(task) = project.tasks.iter().find(|task| task.id == task_id) else {
        return format!(" · 上游任务：{} / 绑定已缺失（{task_id}）", project.name);
    };
    format!(" · 上游任务：{} / {}", project.name, task.name)
}

fn site_logs_target(site: &crate::dev::DevNginxSite) -> Option<(DevDockerKind, String, String)> {
    match site.mode {
        NginxMode::Compose => {
            let id = site.compose_binding_id.trim();
            (!id.is_empty()).then(|| {
                (
                    DevDockerKind::Compose,
                    id.to_string(),
                    format!("{} · Compose 日志", site.name),
                )
            })
        }
        NginxMode::SharedContainer | NginxMode::IndependentContainer | NginxMode::ReverseProxy => {
            let id = site.container_binding_id.trim();
            (!id.is_empty()).then(|| {
                (
                    DevDockerKind::Container,
                    id.to_string(),
                    format!("{} · 容器日志", site.name),
                )
            })
        }
    }
}

fn site_status(snapshot: &NginxSiteSnapshot) -> (&'static str, Tone) {
    if snapshot.active {
        if snapshot.ready {
            ("已就绪", Tone::Success)
        } else if snapshot
            .report
            .as_ref()
            .is_some_and(|report| report.container_running)
        {
            ("容器运行中，站点不可用", Tone::Warning)
        } else {
            ("未就绪", Tone::Danger)
        }
    } else if snapshot.phase == DockerPhase::Failed {
        ("启动失败", Tone::Danger)
    } else if snapshot.report.is_some() && !snapshot.ready {
        ("未启动，检查未通过", Tone::Neutral)
    } else if snapshot.report.is_some() {
        ("已检查，未激活", Tone::Neutral)
    } else {
        ("未启动", Tone::Neutral)
    }
}

fn docker_phase_tone(phase: DockerPhase) -> Tone {
    match phase {
        DockerPhase::Running => Tone::Success,
        DockerPhase::Failed => Tone::Danger,
        DockerPhase::Stopped => Tone::Neutral,
    }
}

fn container_state_label(state: &str, status: &str) -> (String, Tone) {
    match state.trim().to_ascii_lowercase().as_str() {
        "running" => ("运行中".into(), Tone::Success),
        "exited" => ("已停止".into(), Tone::Neutral),
        "created" => ("已创建".into(), Tone::Neutral),
        "paused" => ("已暂停".into(), Tone::Warning),
        "restarting" => ("重启中".into(), Tone::Warning),
        "removing" => ("移除中".into(), Tone::Warning),
        "dead" => ("异常".into(), Tone::Danger),
        "" => {
            let fallback = status.trim();
            (
                if fallback.is_empty() {
                    "未知".into()
                } else {
                    fallback.to_string()
                },
                Tone::Neutral,
            )
        }
        other => (other.to_string(), Tone::Neutral),
    }
}

fn clean_container_name(name: &str) -> &str {
    name.trim().trim_start_matches('/')
}

fn short_id(id: &str) -> String {
    id.trim().chars().take(12).collect()
}

fn draw_nginx_config_section(app: &DesktopApp, ui: &mut Ui<'_>) -> Option<DockerAction> {
    let mut action = None;
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(tokens::md())
        .children(|ui| {
            super::section_heading(
                ui,
                "Nginx 配置检查与重载",
                Some("只读执行 nginx -T 与 nginx -t，解析 server_name、listen、root、proxy_pass 并匹配已配置站点；重载仅在人工确认且配置未变化时执行 nginx -s reload。"),
            );
        });
    let operation = app
        .dev_docker_operation
        .clone()
        .filter(|key| key.starts_with("nginx-test:") || key.starts_with("nginx-reload:"));
    if let Some(key) = operation.as_deref() {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text(docker_operation_label(key)).text_sm().muted();
        });
    }
    if let Some(error) = app.dev_docker_nginx_error.clone() {
        ui.alert(error).danger().title("Nginx 检查或重载失败");
    }
    if let Some(result) = app.dev_docker_nginx_result.clone() {
        ui.card()
            .p(tokens::xl())
            .gap(tokens::md())
            .w_fill()
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .items_start()
                    .justify_between()
                    .gap(tokens::md())
                    .children(|ui| {
                        ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                            ui.row().items_center().gap(tokens::xs()).children(|ui| {
                                ui.text(&result.binding_name).font_medium();
                                if result.token.trim().is_empty() {
                                    ui.badge("已重载或凭据已失效，请重新检查").tone(Tone::Accent);
                                } else {
                                    ui.badge("nginx -t 通过，尚未重载").tone(Tone::Success);
                                }
                                if !result.container_name.trim().is_empty() {
                                    ui.badge(format!("容器 {}", result.container_name.trim()));
                                }
                                ui.badge(format!("ID {}", short_id(&result.container_id)));
                            });
                            ui.text(format!(
                                "配置文件 {} 个 · server {} 个 · 仅只读识别，复杂变量和动态 include 需手动确认",
                                result.report.config_files.len(),
                                result.report.servers.len()
                            ))
                            .text_sm()
                            .muted();
                        });
                        if result.token.trim().is_empty() {
                            ui.text("重新执行 Nginx 检查后才能再次重载")
                                .text_sm()
                                .muted();
                        } else if ui
                            .button("重载 Nginx…")
                            .icon(IconName::RotateCcw)
                            .outline()
                            .small()
                            .disabled(app.dev_docker_operation.is_some())
                            .clicked()
                        {
                            action = Some(DockerAction::ReloadNginxConfirm);
                        }
                    });
                ui.separator();
                if result.report.servers.is_empty() {
                    ui.text("未解析到 server 块，请核对容器内 Nginx 配置。")
                        .text_sm()
                        .muted();
                }
                for (index, server) in result.report.servers.iter().enumerate() {
                    ui.container(Style::column().w_fill().gap(tokens::xxs()))
                        .children(|ui| {
                            ui.row()
                                .w_fill()
                                .items_center()
                                .gap(tokens::xs())
                                .children(|ui| {
                                    ui.badge(format!("server #{}", index + 1))
                                        .tone(Tone::Accent);
                                    if server.server_names.is_empty() {
                                        ui.badge("未设置 server_name").tone(Tone::Neutral);
                                    } else {
                                        for name in &server.server_names {
                                            ui.badge(name.as_str());
                                        }
                                    }
                                    for listen in &server.listens {
                                        ui.badge(format!("listen {}", listen.raw));
                                    }
                                    if server.uses_variables {
                                        ui.badge("含变量，需手动确认").tone(Tone::Warning);
                                    }
                                });
                            if let Some(file) = &server.config_file {
                                ui.text(format!("配置文件：{file}"))
                                    .mono()
                                    .text_sm()
                                    .muted()
                                    .truncate();
                            }
                            if !server.roots.is_empty() {
                                ui.text(format!("root：{}", server.roots.join("、")))
                                    .mono()
                                    .text_sm()
                                    .muted()
                                    .truncate();
                            }
                            if !server.proxy_passes.is_empty() {
                                ui.text(format!(
                                    "proxy_pass：{}",
                                    server.proxy_passes.join("、")
                                ))
                                .mono()
                                .text_sm()
                                .muted()
                                .truncate();
                            }
                        });
                }
                let warning_color = ui.theme().warning;
                for warning in &result.report.warnings {
                    ui.text(format!("配置提示：{warning}"))
                        .text_sm()
                        .text_color(warning_color);
                }
                ui.separator();
                ui.text("受影响的已配置站点").text_sm().font_medium();
                if result.affected_sites.is_empty() {
                    ui.text("未匹配到已配置的 Nginx 站点（重载仍会影响容器内实际加载的全部 server）。")
                        .text_sm()
                        .muted();
                } else {
                    for site in &result.affected_sites {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(tokens::sm())
                            .children(|ui| {
                                ui.badge(&site.site_name).tone(Tone::Accent);
                                ui.text(&site.site_url)
                                    .mono()
                                    .text_sm()
                                    .muted()
                                    .truncate();
                                ui.spacer();
                                ui.text(format!(
                                    "匹配 server：{}（{}）",
                                    site.matched_servers.join("、"),
                                    site.match_reason
                                ))
                                .text_sm()
                                .muted()
                                .truncate();
                            });
                    }
                }
                for unmatched in &result.unmatched_sites {
                    ui.text(format!("未匹配站点：{unmatched}"))
                        .text_sm()
                        .text_color(warning_color);
                }
                if !result.test_output.trim().is_empty() {
                    ui.text("最近命令输出").text_sm().muted();
                    ui.scroll()
                        .w_fill()
                        .h(96.0)
                        .scrollbar(cpui::Scrollbar::Scroll)
                        .children(|ui| {
                            ui.text(&result.test_output)
                                .mono()
                                .text_sm()
                                .muted()
                                .selectable()
                                .w_fill();
                        });
                }
                ui.text("重载只执行 nginx -s reload，不会停止或重启容器、不会修改 Nginx 配置文件；检查后配置发生变化会拒绝重载并要求重新检查。共享容器可能同时影响容器内其它站点。")
                    .text_sm()
                    .muted();
            });
    } else if operation.is_none() && app.dev_docker_nginx_error.is_none() {
        ui.text("在容器绑定卡片点击「Nginx 检查」可只读读取 nginx -T 配置并执行 nginx -t；重载需要再次确认。")
            .text_sm()
            .muted();
    }
    action
}

fn display_host_ip(ip: &str) -> String {
    let trimmed = ip.trim();
    if trimmed.is_empty() {
        "0.0.0.0".into()
    } else if trimmed == "::" {
        "[::]".into()
    } else if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("[{trimmed}]")
    } else {
        trimmed.to_string()
    }
}

fn draw_ports_tab(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if let Some(error) = app.dev_ports_error.clone() {
        ui.alert(error).danger().title("无法读取端口视图");
    }
    if app.dev_ports_loading && app.dev_ports_view.is_none() {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text("正在读取各环境监听端口与 Docker 端口映射…").muted();
        });
        return;
    }
    let Some(view) = app.dev_ports_view.clone() else {
        ui.container(Style::column().w_fill().p(tokens::xxl()))
            .children(|ui| {
                ui.empty("尚未读取端口视图")
                    .icon(IconName::Server)
                    .description("分别查看 Windows、WSL 发行版、Docker 容器内部端口和主机映射，并区分真实端口冲突与合法共享的 Nginx 入口。")
                    .children(|ui| {
                        if ui
                            .button("读取端口")
                            .icon(IconName::Refresh)
                            .outline()
                            .small()
                            .loading(app.dev_ports_loading)
                            .disabled(app.dev_ports_loading)
                            .clicked()
                        {
                            app.refresh_dev_ports();
                        }
                    });
            });
        return;
    };
    let mut refresh = false;
    let conflict_count = view
        .insights
        .iter()
        .filter(|insight| insight.kind == PortInsightKind::Conflict)
        .count();
    let shared_count = view
        .insights
        .iter()
        .filter(|insight| insight.kind == PortInsightKind::SharedNginx)
        .count();
    let listener_count: usize = view
        .locations
        .iter()
        .map(|location| location.entries.len())
        .sum();
    ui.row()
        .w_fill()
        .items_center()
        .gap(tokens::sm())
        .children(|ui| {
            ui.badge(format!("{} 个监听端口", listener_count))
                .tone(Tone::Accent);
            ui.badge(format!("{} 个容器映射", view.containers.len()));
            ui.badge(format!("{} 个冲突", conflict_count))
                .tone(if conflict_count > 0 {
                    Tone::Danger
                } else {
                    Tone::Success
                });
            ui.badge(format!("{} 个共享 Nginx 入口", shared_count))
                .tone(if shared_count > 0 {
                    Tone::Accent
                } else {
                    Tone::Neutral
                });
            if app.dev_ports_loading {
                ui.spinner();
                ui.text("正在刷新…").text_sm().muted();
            }
            ui.spacer();
            if ui
                .button("刷新端口")
                .icon(IconName::Refresh)
                .outline()
                .small()
                .loading(app.dev_ports_loading)
                .disabled(app.dev_ports_loading)
                .clicked()
            {
                refresh = true;
            }
        });
    for warning in &view.warnings {
        ui.text(format!("提示：{warning}")).text_sm().muted();
    }

    super::section_heading(
        ui,
        "端口诊断",
        Some("同一执行环境内同一端口被不同进程占用记为冲突；共享 Nginx 容器被多个站点复用是合法入口；Docker 代理映射不计为冲突。"),
    );
    if view.insights.is_empty() {
        ui.text("未发现端口冲突或共享 Nginx 入口。不同执行环境（Windows、各 WSL 发行版、容器内部）分开显示。")
            .text_sm()
            .muted();
    } else {
        ui.column().w_fill().gap(tokens::sm()).children(|ui| {
            for insight in &view.insights {
                let (tone, icon) = match insight.kind {
                    PortInsightKind::Conflict => (Tone::Danger, IconName::Warning),
                    PortInsightKind::SharedNginx => (Tone::Accent, IconName::ShieldCheck),
                    PortInsightKind::Info => (Tone::Neutral, IconName::Info),
                };
                ui.card()
                    .p(tokens::lg())
                    .gap(tokens::xs())
                    .w_fill()
                    .children(|ui| {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(tokens::sm())
                            .children(|ui| {
                                ui.badge(insight.kind.label()).tone(tone).icon(icon);
                                ui.text(&insight.title).font_medium();
                                if let Some(port) = insight.port {
                                    ui.badge(format!("端口 {port}"));
                                }
                                if let Some(location) = &insight.location {
                                    ui.badge(location.label());
                                }
                            });
                        ui.text(&insight.detail).text_sm().muted();
                    });
            }
        });
    }

    super::section_heading(
        ui,
        "主机与环境监听端口",
        Some("按 Windows 与各 WSL 发行版分开展示 TCP 监听地址、端口、PID、进程与可匹配的托管开发任务。"),
    );
    ui.column().w_fill().gap(tokens::md()).children(|ui| {
        for location_view in &view.locations {
            let conflict_ports: std::collections::HashSet<u16> = view
                .insights
                .iter()
                .filter(|insight| {
                    insight.kind == PortInsightKind::Conflict
                        && insight.location.as_ref() == Some(&location_view.location)
                })
                .filter_map(|insight| insight.port)
                .collect();
            ui.card()
                .p(tokens::xl())
                .gap(tokens::sm())
                .w_fill()
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::sm())
                        .children(|ui| {
                            ui.text(location_view.location.label()).font_medium();
                            if location_view.error.is_some() {
                                ui.badge("读取失败").tone(Tone::Danger);
                            } else if location_view.entries.is_empty() {
                                ui.badge("无 TCP 监听").tone(Tone::Neutral);
                            } else {
                                ui.badge(format!("{} 个监听", location_view.entries.len()))
                                    .tone(Tone::Accent);
                            }
                        });
                    if let Some(error) = &location_view.error {
                        ui.alert(error.clone())
                            .danger()
                            .title("无法枚举该环境的监听端口");
                    } else if location_view.entries.is_empty() {
                        ui.text("未发现 TCP 监听端口。").text_sm().muted();
                    } else {
                        let height =
                            ((location_view.entries.len().min(8) as f32) * 30.0 + 8.0).max(60.0);
                        ui.scroll()
                            .w_fill()
                            .h(height)
                            .scrollbar(cpui::Scrollbar::Scroll)
                            .children(|ui| {
                                ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                                    for entry in &location_view.entries {
                                        let is_conflict = conflict_ports.contains(&entry.port);
                                        ui.row()
                                            .w_fill()
                                            .items_center()
                                            .gap(tokens::sm())
                                            .children(|ui| {
                                                ui.badge(entry.protocol.to_ascii_uppercase()).tone(
                                                    if is_conflict {
                                                        Tone::Danger
                                                    } else {
                                                        Tone::Neutral
                                                    },
                                                );
                                                ui.text(entry.display_address())
                                                    .mono()
                                                    .font_medium();
                                                if is_conflict {
                                                    ui.badge("冲突").tone(Tone::Danger);
                                                }
                                                ui.badge(entry.display_process());
                                                if let Some(task) = &entry.associated_task {
                                                    ui.badge(format!("关联任务：{task}"))
                                                        .tone(Tone::Accent);
                                                }
                                                ui.spacer();
                                            });
                                    }
                                });
                            });
                    }
                });
        }
    });

    super::section_heading(
        ui,
        "Docker 容器端口映射",
        Some("主机发布映射与容器内部端口分开显示；容器内部端口（即使相同）不占用主机端口，不视为冲突；只读取运行状态，不修改容器。"),
    );
    if view.containers.is_empty() {
        ui.text("未发现运行中的 Docker 容器端口映射。")
            .text_sm()
            .muted();
    } else {
        ui.grid(460.0).w_fill().gap(tokens::lg()).children(|ui| {
            for mapping in &view.containers {
                ui.card().p(tokens::xl()).gap(tokens::sm()).w_fill().children(|ui| {
                    ui.row().w_fill().items_center().gap(tokens::sm()).children(|ui| {
                        ui.text(&mapping.container_name).font_medium().truncate();
                        ui.badge(mapping.host.label());
                        ui.badge(if mapping.running { "运行中" } else { "未运行" }).tone(if mapping.running {
                            Tone::Success
                        } else {
                            Tone::Neutral
                        });
                        if let Some(project) = &mapping.compose_project {
                            let label = match &mapping.compose_service {
                                Some(service) => format!("Compose · {project} / {service}"),
                                None => format!("Compose · {project}"),
                            };
                            ui.badge(label);
                        }
                    });
                    ui.text(&mapping.image).mono().text_sm().muted().truncate();
                    if mapping.published.is_empty() {
                        ui.text("未发布主机端口").text_sm().muted();
                    } else {
                        for port in &mapping.published {
                            ui.row().w_fill().items_center().gap(tokens::xs()).children(|ui| {
                                ui.badge("主机映射").tone(Tone::Accent);
                                ui.text(format!(
                                    "{}:{} → {}/{}",
                                    display_host_ip(&port.host_ip),
                                    port.host_port,
                                    port.container_port,
                                    port.protocol
                                ))
                                .mono()
                                .text_sm();
                            });
                        }
                    }
                    if !mapping.exposed.is_empty() {
                        ui.row().w_fill().items_center().gap(tokens::xs()).children(|ui| {
                            ui.text("容器内部端口").text_sm().muted();
                            for port in &mapping.exposed {
                                ui.badge(format!("{}/{}", port.port, port.protocol))
                                    .tone(Tone::Neutral);
                            }
                        });
                    }
                    if mapping.published.is_empty() && !mapping.exposed.is_empty() {
                        ui.text("容器端口未发布到主机：容器内部监听不占用主机端口，Windows/WSL 浏览器默认无法直接访问。")
                            .text_sm()
                            .muted();
                    }
                });
            }
        });
    }
    if refresh {
        app.refresh_dev_ports();
    }
}

enum WorkspaceAction {
    Refresh,
    Add,
    Preview(String),
    Start(String),
    Retry(String),
    Stop(String),
    Edit(String),
    Delete { id: String, name: String },
}

fn workspace_run_tone(phase: WorkspaceRunPhase) -> Tone {
    match phase {
        WorkspaceRunPhase::Running => Tone::Accent,
        WorkspaceRunPhase::Succeeded => Tone::Success,
        WorkspaceRunPhase::Failed => Tone::Danger,
        WorkspaceRunPhase::Cancelled => Tone::Warning,
        WorkspaceRunPhase::Released => Tone::Neutral,
    }
}

fn workspace_task_tone(phase: WorkspaceTaskPhase) -> Tone {
    match phase {
        WorkspaceTaskPhase::Ready | WorkspaceTaskPhase::Reused => Tone::Success,
        WorkspaceTaskPhase::Failed => Tone::Danger,
        WorkspaceTaskPhase::Starting | WorkspaceTaskPhase::WaitingReady => Tone::Accent,
        WorkspaceTaskPhase::Skipped
        | WorkspaceTaskPhase::Cancelled
        | WorkspaceTaskPhase::Pending => Tone::Warning,
        WorkspaceTaskPhase::Stopped | WorkspaceTaskPhase::Released => Tone::Neutral,
    }
}

fn workspace_preflight_tone(status: WorkspacePreflightStatus) -> Tone {
    match status {
        WorkspacePreflightStatus::Start => Tone::Accent,
        WorkspacePreflightStatus::Reuse => Tone::Success,
        WorkspacePreflightStatus::Unavailable => Tone::Danger,
    }
}

fn workspace_operation_text(key: &str) -> &'static str {
    if key.starts_with("preview:") {
        "正在预检依赖、就绪检查与端口占用…"
    } else if key.starts_with("start:") {
        "正在提交工作空间启动…"
    } else if key.starts_with("retry:") {
        "正在重新排队失败与跳过的任务…"
    } else if key.starts_with("stop:") {
        "正在取消未启动任务并等待按依赖逆序释放引用…"
    } else {
        "正在处理工作空间操作…"
    }
}

fn draw_workspaces_tab(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let mut action: Option<WorkspaceAction> = None;
    if let Some(warning) = app.dev_workspaces_warning.clone() {
        ui.alert(warning)
            .danger()
            .title("工作空间配置未载入，原文件保持不变");
        if ui.button("重新载入配置").outline().small().clicked() {
            action = Some(WorkspaceAction::Refresh);
        }
    }
    if let Some(error) = app.dev_workspace_error.clone() {
        ui.alert(error).danger().title("工作空间操作未完成");
    }
    let workspaces = app.dev_workspaces.clone();
    let runs = app.dev_workspace_runs.clone();
    let preflight = app.dev_workspace_preflight.clone();
    let operation = app.dev_workspace_operation.clone();
    let loading = app.dev_workspaces_loading;

    if loading && workspaces.is_empty() {
        ui.row().items_center().gap(tokens::md()).children(|ui| {
            ui.spinner();
            ui.text("正在读取工作空间配置与运行状态…").muted();
        });
        return;
    }
    if workspaces.is_empty() {
        ui.container(Style::column().w_fill().p(tokens::xxl()))
            .children(|ui| {
                ui.empty("尚未创建启动工作空间")
                    .icon(IconName::Diagram)
                    .description("把多个开发任务组合成一个工作空间，配置依赖与就绪检查；启动时按依赖顺序准备，停止时按逆序释放共享引用。")
                    .children(|ui| {
                        if ui
                            .button("新建工作空间")
                            .icon(IconName::Plus)
                            .primary()
                            .clicked()
                        {
                            action = Some(WorkspaceAction::Add);
                        }
                    });
            });
    } else {
        ui.column().w_fill().gap(tokens::lg()).children(|ui| {
            for workspace in &workspaces {
                draw_workspace_card(ui, workspace, &runs, &preflight, &operation, &mut action);
            }
        });
    }

    match action {
        Some(WorkspaceAction::Refresh) => app.refresh_dev_workspaces(),
        Some(WorkspaceAction::Add) => app.open_add_dev_workspace(),
        Some(WorkspaceAction::Preview(id)) => app.preview_dev_workspace(id),
        Some(WorkspaceAction::Start(id)) => app.start_dev_workspace(id),
        Some(WorkspaceAction::Retry(id)) => app.retry_dev_workspace(id),
        Some(WorkspaceAction::Stop(id)) => app.stop_dev_workspace(id),
        Some(WorkspaceAction::Edit(id)) => app.open_edit_dev_workspace(&id),
        Some(WorkspaceAction::Delete { id, name }) => app.ask_delete_dev_workspace(id, name),
        None => {}
    }
}

fn draw_workspace_card(
    ui: &mut Ui<'_>,
    workspace: &DevWorkspace,
    runs: &[WorkspaceRunState],
    preflight: &Option<WorkspacePreflight>,
    operation: &Option<String>,
    action: &mut Option<WorkspaceAction>,
) {
    let run = runs.iter().find(|run| run.workspace_id == workspace.id);
    let any_operation = operation.is_some();
    let workspace_busy = operation
        .as_deref()
        .is_some_and(|key| key.ends_with(&format!(":{}", workspace.id)));
    let edit_blocked =
        any_operation || run.is_some_and(|run| run.phase != WorkspaceRunPhase::Released);
    let key = |prefix: &str| format!("{prefix}:{}", workspace.id);
    let preview_loading = operation.as_deref() == Some(key("preview").as_str());
    let start_loading = operation.as_deref() == Some(key("start").as_str());
    let retry_loading = operation.as_deref() == Some(key("retry").as_str());
    let stop_loading = operation.as_deref() == Some(key("stop").as_str());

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
                    let visual = resolve_entity_icon(workspace.icon.as_deref(), "diagram");
                    super::icon_tile(ui, &visual, 34.0, 18.0, Tone::Accent);
                    ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                        ui.row().items_center().gap(tokens::xs()).children(|ui| {
                            ui.text(&workspace.name).font_medium();
                            if workspace.favorite {
                                ui.badge("已收藏").tone(Tone::Accent);
                            }
                            ui.badge(format!("{} 个任务", workspace.tasks.len()));
                            if let Some(run) = run {
                                ui.badge(run.phase.label()).tone(workspace_run_tone(run.phase));
                            } else {
                                ui.badge("未运行").tone(Tone::Neutral);
                            }
                        });
                        if !workspace.description.trim().is_empty() {
                            ui.text(workspace.description.trim())
                                .text_sm()
                                .muted()
                                .truncate();
                        }
                        ui.text(if let Some(run) = run {
                            format!("运行 #{}：{}", run.run_id, run.message)
                        } else {
                            "尚未启动；预检会检查缺少任务、循环依赖、端口占用与就绪目标".into()
                        })
                        .text_sm()
                        .muted()
                        .truncate();
                    });
                    ui.row().items_center().gap(tokens::xs()).children(|ui| {
                        match run.map(|run| run.phase) {
                            None | Some(WorkspaceRunPhase::Released) => {
                                if ui
                                    .button("预检")
                                    .icon(IconName::ShieldCheck)
                                    .outline()
                                    .small()
                                    .disabled(any_operation)
                                    .loading(preview_loading)
                                    .clicked()
                                {
                                    *action = Some(WorkspaceAction::Preview(
                                        workspace.id.clone(),
                                    ));
                                }
                                if ui
                                    .button("启动")
                                    .icon(IconName::Play)
                                    .primary()
                                    .small()
                                    .disabled(any_operation)
                                    .loading(start_loading)
                                    .clicked()
                                {
                                    *action = Some(WorkspaceAction::Start(
                                        workspace.id.clone(),
                                    ));
                                }
                            }
                            Some(WorkspaceRunPhase::Running) => {
                                if ui
                                    .button("取消并释放")
                                    .icon(IconName::Stop)
                                    .outline()
                                    .small()
                                    .disabled(any_operation)
                                    .loading(stop_loading)
                                    .tooltip("取消尚未启动的任务，等待运行中任务退出，然后按依赖逆序释放本工作空间引用")
                                    .clicked()
                                {
                                    *action = Some(WorkspaceAction::Stop(
                                        workspace.id.clone(),
                                    ));
                                }
                            }
                            Some(WorkspaceRunPhase::Failed) => {
                                if ui
                                    .button("重试失败分支")
                                    .icon(IconName::RotateCcw)
                                    .outline()
                                    .small()
                                    .disabled(any_operation)
                                    .loading(retry_loading)
                                    .clicked()
                                {
                                    *action = Some(WorkspaceAction::Retry(
                                        workspace.id.clone(),
                                    ));
                                }
                                if ui
                                    .button("释放引用")
                                    .icon(IconName::Unlink)
                                    .outline()
                                    .small()
                                    .disabled(any_operation)
                                    .loading(stop_loading)
                                    .clicked()
                                {
                                    *action = Some(WorkspaceAction::Stop(
                                        workspace.id.clone(),
                                    ));
                                }
                            }
                            Some(WorkspaceRunPhase::Cancelled) => {
                                if ui
                                    .button("释放引用")
                                    .icon(IconName::Unlink)
                                    .outline()
                                    .small()
                                    .disabled(any_operation)
                                    .loading(stop_loading)
                                    .clicked()
                                {
                                    *action = Some(WorkspaceAction::Stop(
                                        workspace.id.clone(),
                                    ));
                                }
                            }
                            Some(WorkspaceRunPhase::Succeeded) => {
                                if ui
                                    .button("停止并释放")
                                    .icon(IconName::Stop)
                                    .outline()
                                    .small()
                                    .disabled(any_operation)
                                    .loading(stop_loading)
                                    .clicked()
                                {
                                    *action = Some(WorkspaceAction::Stop(
                                        workspace.id.clone(),
                                    ));
                                }
                            }
                        }
                        if ui
                            .button("编辑")
                            .icon(IconName::Edit)
                            .ghost()
                            .small()
                            .disabled(edit_blocked)
                            .tooltip("先停止并释放本次工作空间运行后再编辑")
                            .clicked()
                        {
                            *action = Some(WorkspaceAction::Edit(workspace.id.clone()));
                        }
                        if ui
                            .button("删除")
                            .icon(IconName::Trash)
                            .ghost()
                            .small()
                            .disabled(edit_blocked)
                            .tooltip("先停止并释放本次工作空间运行后再删除")
                            .clicked()
                        {
                            *action = Some(WorkspaceAction::Delete {
                                id: workspace.id.clone(),
                                name: workspace.name.clone(),
                            });
                        }
                    });
                });
            if workspace_busy {
                ui.row().items_center().gap(tokens::sm()).children(|ui| {
                    ui.spinner();
                    ui.text(workspace_operation_text(operation.as_deref().unwrap_or("")))
                        .text_sm()
                        .muted();
                });
            }
            if let Some(run) = run {
                ui.separator();
                ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                    for task in &run.tasks {
                        ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
                            ui.row().w_fill().items_center().gap(tokens::xs()).children(|ui| {
                                ui.badge(task.phase.label()).tone(workspace_task_tone(task.phase));
                                ui.text(&task.display_name).font_medium().truncate();
                                if task.owned
                                    && !matches!(
                                        task.phase,
                                        WorkspaceTaskPhase::Stopped
                                            | WorkspaceTaskPhase::Released
                                    )
                                {
                                    ui.badge("工作空间启动").tone(Tone::Accent);
                                }
                                if task.attempts > 0 {
                                    ui.badge(format!("尝试 {} 次", task.attempts));
                                }
                                ui.text(format!("就绪：{}", task.readiness_label))
                                    .text_sm()
                                    .muted()
                                    .truncate();
                            });
                            if !task.message.trim().is_empty() {
                                ui.text(&task.message).text_sm().muted().truncate();
                            }
                        });
                    }
                });
            }
            if let Some(preflight) = preflight
                .as_ref()
                .filter(|preflight| preflight.workspace_id == workspace.id)
            {
                ui.separator();
                draw_workspace_preflight(ui, preflight);
            }
        });
}

fn draw_workspace_preflight(ui: &mut Ui<'_>, preflight: &WorkspacePreflight) {
    ui.row()
        .w_fill()
        .items_center()
        .gap(tokens::sm())
        .children(|ui| {
            ui.text("预检结果").font_medium();
            ui.badge(if preflight.can_start {
                "可以启动"
            } else {
                "预检未通过"
            })
            .tone(if preflight.can_start {
                Tone::Success
            } else {
                Tone::Danger
            });
            ui.badge(format!("{} 个任务", preflight.tasks.len()));
            ui.badge(format!("{} 层依赖", preflight.layers.len()));
        });
    if preflight.issues.is_empty() {
        ui.text("预检通过：依赖无环、任务存在、就绪端口未发现冲突。")
            .text_sm()
            .muted();
    } else {
        let danger = ui.theme().danger;
        for issue in &preflight.issues {
            ui.text(format!("问题：{issue}"))
                .text_sm()
                .text_color(danger);
        }
    }
    if !preflight.layers.is_empty() {
        ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
            for (index, layer) in preflight.layers.iter().enumerate() {
                let names = layer
                    .iter()
                    .map(|key| {
                        preflight
                            .tasks
                            .iter()
                            .find(|task| {
                                task.project_id == key.project_id && task.task_id == key.task_id
                            })
                            .map(|task| task.display_name.clone())
                            .unwrap_or_else(|| format!("{} / {}", key.project_id, key.task_id))
                    })
                    .collect::<Vec<_>>()
                    .join("、");
                ui.text(format!("第 {} 层：{names}", index + 1))
                    .text_sm()
                    .muted();
            }
        });
    }
    ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
        for task in &preflight.tasks {
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::xs())
                .children(|ui| {
                    ui.badge(task.status.label())
                        .tone(workspace_preflight_tone(task.status));
                    ui.text(&task.display_name).font_medium().truncate();
                    ui.text(format!("就绪：{}", task.readiness_label))
                        .text_sm()
                        .muted()
                        .truncate();
                    if task.retry_count > 0 {
                        ui.badge(format!("重试 {} 次", task.retry_count));
                    }
                    if task.timeout_ms != 30_000 {
                        ui.badge(format!("超时 {} ms", task.timeout_ms));
                    }
                });
            for issue in &task.issues {
                ui.text(format!("任务问题：{issue}")).text_sm().muted();
            }
        }
    });
}

fn phase_tone(phase: DevRunPhase) -> Tone {
    match phase {
        DevRunPhase::Running => Tone::Success,
        DevRunPhase::Starting | DevRunPhase::Stopping => Tone::Warning,
        DevRunPhase::Failed => Tone::Danger,
        DevRunPhase::Completed => Tone::Accent,
        DevRunPhase::Stopped => Tone::Neutral,
    }
}
