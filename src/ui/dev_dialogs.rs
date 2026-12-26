use super::tokens;
use crate::app::DesktopApp;
use crate::dev::{DevExecutionPreview, WindowsShell, WslShell};
use crate::ui::forms::{DevNodeMode, DevProjectForm, DevTaskTarget};
use cpui::{IconName, Style, Tone, Ui};

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    draw_form_dialog(app, ui);
    draw_delete_dialog(app, ui);
    draw_preview_dialog(app, ui);
    draw_logs_dialog(app, ui);
}

fn draw_form_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_dev_dialog {
        app.close_dev_dialog = false;
        ui.close_dialog("dev_project");
    }
    if app.dev_form.is_none() {
        if ui.is_dialog_open("dev_project") && !ui.dialog_dismissed("dev_project") {
            ui.close_dialog("dev_project");
        }
        return;
    }
    if !ui.is_dialog_open("dev_project") && !ui.dialog_dismissed("dev_project") {
        ui.open_dialog("dev_project");
    }

    let mut save = false;
    let mut cancel = false;
    let mut delete_request = false;
    {
        let Some(form) = app.dev_form.as_mut() else {
            return;
        };
        let editing = form.editing();
        let title = if editing {
            "编辑开发项目"
        } else {
            "新建开发项目"
        };
        let saving = form.saving;

        ui.dialog("dev_project").title(title).children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存开发项目");
                }
                super::dialogs::draw_icon_picker(ui, "项目图标", &mut form.icon, "folder", saving);

                ui.field("项目名称")
                    .required()
                    .description(
                        "用于在开发服务列表、搜索和后续快捷入口中识别项目，最多 80 个字符。",
                    )
                    .children(|ui| {
                        ui.text_input(&mut form.name)
                            .placeholder("例如 商城管理后台")
                            .disabled(saving);
                    });
                ui.field("分组")
                    .description("可选，用于按项目归类；例如 公司项目、个人项目。")
                    .children(|ui| {
                        ui.text_input(&mut form.group)
                            .placeholder("例如 公司项目")
                            .disabled(saving);
                    });
                ui.field("项目说明")
                    .description("可选，显示在项目卡片中。")
                    .children(|ui| {
                        ui.textarea(&mut form.description)
                            .placeholder("例如：Vue 管理后台，使用 Node.js 18")
                            .multiline(2)
                            .disabled(saving);
                    });
                ui.field("收藏").children(|ui| {
                    ui.switch(&mut form.favorite, "收藏并置顶此项目")
                        .disabled(saving);
                });
                ui.field("项目默认 Node.js 版本")
                    .description(
                        "供任务选择「跟随项目默认版本」时使用；启动前仍会按任务实际配置预检已安装版本。",
                    )
                    .children(|ui| {
                        let mut node_index = match form.node_mode {
                            DevNodeMode::Auto => 0u8,
                            DevNodeMode::Inherit => 0u8,
                            DevNodeMode::EnvironmentDefault => 1u8,
                            DevNodeMode::Exact => 2u8,
                        };
                        let options = [
                            (0u8, "自动识别（.nvmrc / .node-version / engines）"),
                            (1u8, "环境默认版本"),
                            (2u8, "指定版本"),
                        ];
                        if ui.select(&mut node_index, &options).w(320.0).changed() {
                            form.node_mode = match node_index {
                                1 => DevNodeMode::EnvironmentDefault,
                                2 => DevNodeMode::Exact,
                                _ => DevNodeMode::Auto,
                            };
                        }
                        if form.node_mode == DevNodeMode::Exact {
                            ui.text_input(&mut form.node_version)
                                .placeholder("例如 18.20.8")
                                .mono()
                                .disabled(saving)
                                .w(180.0);
                        }
                    });

                ui.separator();
                super::section_heading(
                    ui,
                    "启动任务",
                    Some("一个项目可以保存多个常驻服务或一次性任务，并指定默认启动项。"),
                );
                draw_task_list(ui, form, saving);
                let selected_task = form.selected_task;
                if selected_task < form.tasks.len() {
                    draw_task_editor(ui, form, selected_task, saving);
                }

                ui.separator();
                super::section_heading(
                    ui,
                    "执行预览",
                    Some("仅展示当前表单内容，不会启动进程、修改 Node.js 版本或访问外部服务。"),
                );
                match form.preview_selected() {
                    Ok(preview) => draw_preview_card(ui, &preview),
                    Err(error) => {
                        ui.text(error).text_sm().muted();
                    }
                }

                ui.separator();
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::md())
                    .children(|ui| {
                        if editing
                            && ui
                                .button("删除项目")
                                .icon(IconName::Trash)
                                .danger()
                                .outline()
                                .small()
                                .disabled(saving)
                                .clicked()
                        {
                            delete_request = true;
                        }
                        ui.spacer();
                        if ui.button("取消").outline().disabled(saving).clicked() {
                            cancel = true;
                        }
                        if ui
                            .button(if editing {
                                "保存修改"
                            } else {
                                "创建项目"
                            })
                            .icon(IconName::Save)
                            .primary()
                            .loading(saving)
                            .disabled(saving)
                            .clicked()
                        {
                            save = true;
                        }
                    });
            });
        });
    }

    if ui.dialog_dismissed("dev_project") {
        app.dev_form = None;
        app.dev_delete_confirm = None;
    }
    if cancel {
        app.dev_form = None;
        app.dev_delete_confirm = None;
        ui.close_dialog("dev_project");
    } else if save {
        if let Some(form) = app.dev_form.as_ref().cloned() {
            app.save_dev_project(form);
        }
    } else if delete_request {
        if let Some(id) = app
            .dev_form
            .as_ref()
            .and_then(|form| form.original_id.clone())
        {
            app.dev_delete_confirm = Some(id);
        }
    }
}

fn draw_task_list(ui: &mut Ui<'_>, form: &mut DevProjectForm, saving: bool) {
    let count = form.tasks.len();
    let mut select_index = None;
    let mut remove_index = None;
    let mut default_index = None;

    ui.column().w_fill().gap(tokens::xs()).children(|ui| {
        for index in 0..count {
            let name = if form.tasks[index].name.trim().is_empty() {
                "未命名任务".to_string()
            } else {
                form.tasks[index].name.trim().to_string()
            };
            let is_default = form.default_task_id == form.tasks[index].id;
            let selected = form.selected_task == index;
            let target = form.tasks[index].target.label();
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::sm())
                .children(|ui| {
                    if ui
                        .button(&name)
                        .link()
                        .aria_label(format!("编辑启动任务 {name}"))
                        .clicked()
                    {
                        select_index = Some(index);
                    }
                    if is_default {
                        ui.badge("默认").tone(Tone::Accent);
                    }
                    if selected {
                        ui.badge("正在编辑").tone(Tone::Neutral);
                    }
                    ui.text(target).text_sm().muted();
                    ui.spacer();
                    if !is_default
                        && ui
                            .button("设为默认")
                            .link()
                            .small()
                            .disabled(saving)
                            .clicked()
                    {
                        default_index = Some(index);
                    }
                    if ui
                        .button("删除任务")
                        .link()
                        .small()
                        .disabled(saving || count <= 1)
                        .clicked()
                    {
                        remove_index = Some(index);
                    }
                });
        }
    });

    if let Some(index) = select_index {
        form.selected_task = index;
    }
    if let Some(index) = default_index {
        form.set_default_task(index);
    }
    if let Some(index) = remove_index {
        form.remove_task(index);
    }
    if ui
        .button("添加任务")
        .icon(IconName::Plus)
        .outline()
        .small()
        .disabled(saving || form.tasks.len() >= crate::dev::MAX_TASKS)
        .clicked()
    {
        form.add_task();
    }
}

fn draw_task_editor(ui: &mut Ui<'_>, form: &mut DevProjectForm, index: usize, saving: bool) {
    let Some(task) = form.tasks.get_mut(index) else {
        return;
    };
    ui.card().p(tokens::lg()).gap(tokens::md()).w_fill().children(|ui| {
        ui.field("任务名称")
            .required()
            .description("同一项目内不能重复；例如 启动开发服务、运行测试、构建生产包。")
            .children(|ui| {
                ui.text_input(&mut task.name)
                    .placeholder("例如 启动开发服务")
                    .disabled(saving);
            });

        ui.field("运行环境")
            .required()
            .description("选择任务实际执行的位置；WSL 任务使用对应发行版内的 Linux 路径。")
            .children(|ui| {
                let mut target_index = match task.target {
                    DevTaskTarget::Windows => 0u8,
                    DevTaskTarget::Wsl => 1u8,
                };
                let options = [(0u8, "Windows 本机"), (1u8, "WSL 发行版")];
                if ui.select(&mut target_index, &options).w(220.0).changed() {
                    task.target = match target_index {
                        1 => DevTaskTarget::Wsl,
                        _ => DevTaskTarget::Windows,
                    };
                }
            });

        match task.target {
            DevTaskTarget::Windows => {
                ui.field("工作目录")
                    .required()
                    .description("Windows 本机路径，例如 D:\\Projects\\app。不要使用 WSL 网络路径作为工作目录。")
                    .children(|ui| {
                        ui.text_input(&mut task.windows_dir)
                            .placeholder("D:\\Projects\\app")
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
                ui.field("执行方式")
                    .description("直接启动优先按程序路径和参数运行；批处理、.cmd 与 .ps1 会自动选择对应 Shell。")
                    .children(|ui| {
                    let mut shell_index = match task.windows_shell {
                        WindowsShell::Direct => 0u8,
                        WindowsShell::Powershell => 1u8,
                        WindowsShell::Cmd => 2u8,
                    };
                    let options = [
                        (0u8, "直接启动（不经过 Shell）"),
                        (1u8, "PowerShell"),
                        (2u8, "CMD (cmd.exe)"),
                    ];
                    if ui.select(&mut shell_index, &options).w(240.0).changed() {
                        task.windows_shell = match shell_index {
                            1 => WindowsShell::Powershell,
                            2 => WindowsShell::Cmd,
                            _ => WindowsShell::Direct,
                        };
                    }
                });
            }
            DevTaskTarget::Wsl => {
                ui.field("WSL 发行版")
                    .required()
                    .description("填写 wsl.exe --list 中的发行版名称，例如 Ubuntu。")
                    .children(|ui| {
                        ui.text_input(&mut task.wsl_distro)
                            .placeholder("例如 Ubuntu")
                            .disabled(saving);
                    });
                ui.field("工作目录")
                    .required()
                    .description("Linux 路径，例如 ~/projects/app；需在对应发行版中有效。")
                    .children(|ui| {
                        ui.text_input(&mut task.wsl_dir)
                            .placeholder("~/projects/app")
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
                ui.field("Shell").children(|ui| {
                    let mut shell_index = match task.wsl_shell {
                        WslShell::Bash => 0u8,
                        WslShell::Zsh => 1u8,
                        WslShell::Sh => 2u8,
                    };
                    let options = [(0u8, "bash"), (1u8, "zsh"), (2u8, "sh")];
                    if ui.select(&mut shell_index, &options).w(160.0).changed() {
                        task.wsl_shell = match shell_index {
                            1 => WslShell::Zsh,
                            2 => WslShell::Sh,
                            _ => WslShell::Bash,
                        };
                    }
                });
                ui.field("NVM_DIR")
                    .description(
                        "可选，默认 ~/.nvm。用于在 WSL 内解析 nvm 已安装的 Node.js 版本与包管理器。",
                    )
                    .children(|ui| {
                        ui.text_input(&mut task.wsl_nvm_dir)
                            .placeholder("~/.nvm")
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
            }
        }

        ui.field("启动程序")
            .required()
            .description("可执行程序或脚本名，例如 pnpm、npm、cargo、python；不会把整行当作 Shell 命令执行。")
            .children(|ui| {
                ui.text_input(&mut task.program)
                    .placeholder("例如 pnpm")
                    .mono()
                    .disabled(saving)
                    .w_fill();
            });
        ui.field("启动参数")
            .description("每行一个参数，不进行 Shell 拆分；例如第一行 dev。")
            .children(|ui| {
                ui.textarea(&mut task.args_text)
                    .placeholder("dev")
                    .multiline(4)
                    .disabled(saving);
            });

        ui.field("运行方式").children(|ui| {
            ui.switch(&mut task.persistent, "常驻服务（持续运行）")
                .disabled(saving);
        });
        ui.field("Node.js 版本")
            .description("启动前预检读取 .nvmrc、.node-version 与 package.json engines.node；缺失或不满足要求的版本会明确报错，不会改动环境默认版本。")
            .children(|ui| {
                let mut node_index = match task.node_mode {
                    DevNodeMode::Inherit => 0u8,
                    DevNodeMode::Auto => 1u8,
                    DevNodeMode::EnvironmentDefault => 2u8,
                    DevNodeMode::Exact => 3u8,
                };
                let options = [
                    (0u8, "跟随项目默认版本"),
                    (1u8, "自动识别"),
                    (2u8, "环境默认版本"),
                    (3u8, "指定版本"),
                ];
                if ui.select(&mut node_index, &options).w(220.0).changed() {
                    task.node_mode = match node_index {
                        0 => DevNodeMode::Inherit,
                        2 => DevNodeMode::EnvironmentDefault,
                        3 => DevNodeMode::Exact,
                        _ => DevNodeMode::Auto,
                    };
                }
                if task.node_mode == DevNodeMode::Exact {
                    ui.text_input(&mut task.node_version)
                        .placeholder("例如 18.20.8")
                        .mono()
                        .disabled(saving)
                        .w(180.0);
                }
            });
        ui.field("包管理器")
            .description("自动按启动程序、package.json packageManager 与锁文件识别；存在多个锁文件时会报错。Windows nvm-windows 的 pnpm/yarn shim 固定使用默认版本，仅在所选版本即默认版本时允许启动。")
            .children(|ui| {
                let mut manager_index = match task.package_manager {
                    crate::dev::PackageManagerPolicy::Auto => 0u8,
                    crate::dev::PackageManagerPolicy::Npm => 1u8,
                    crate::dev::PackageManagerPolicy::Pnpm => 2u8,
                    crate::dev::PackageManagerPolicy::Yarn => 3u8,
                };
                let options = [
                    (0u8, "自动识别"),
                    (1u8, "npm"),
                    (2u8, "pnpm"),
                    (3u8, "yarn"),
                ];
                if ui.select(&mut manager_index, &options).w(180.0).changed() {
                    task.package_manager = match manager_index {
                        1 => crate::dev::PackageManagerPolicy::Npm,
                        2 => crate::dev::PackageManagerPolicy::Pnpm,
                        3 => crate::dev::PackageManagerPolicy::Yarn,
                        _ => crate::dev::PackageManagerPolicy::Auto,
                    };
                }
            });
    });
}

fn draw_preview_card(ui: &mut Ui<'_>, preview: &DevExecutionPreview) {
    let theme = ui.theme();
    ui.container(
        Style::column()
            .w_fill()
            .p(tokens::lg())
            .gap(tokens::sm())
            .bg(theme.muted.alpha(0.6))
            .rounded(theme.radius),
    )
    .children(|ui| {
        ui.row()
            .w_fill()
            .items_center()
            .gap(tokens::sm())
            .children(|ui| {
                ui.icon(IconName::Play).size(14.0);
                ui.text(format!("{} · {}", preview.project, preview.task))
                    .font_medium()
                    .truncate();
                ui.spacer();
                ui.badge(if preview.persistent {
                    "常驻服务"
                } else {
                    "一次性任务"
                })
                .tone(if preview.persistent {
                    Tone::Accent
                } else {
                    Tone::Neutral
                });
            });
        preview_line(ui, "运行环境", &preview.target, false);
        preview_line(ui, "工作目录", &preview.working_dir, true);
        preview_line(ui, "Shell", &preview.shell, false);
        preview_line(ui, "Node.js 版本", &preview.node_version, false);
        ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
            ui.text("启动命令").text_sm().muted();
            ui.row()
                .w_fill()
                .items_center()
                .gap(tokens::sm())
                .children(|ui| {
                    ui.text(&preview.command_line)
                        .mono()
                        .text_sm()
                        .selectable()
                        .w_fill();
                    super::copy_button(ui, &preview.command_line, "复制预览启动命令");
                });
        });
        for warning in &preview.warnings {
            ui.text(format!("注意：{warning}")).text_sm().muted();
        }
    });
}

fn preview_line(ui: &mut Ui<'_>, label: &str, value: &str, mono: bool) {
    ui.column().w_fill().gap(tokens::xxs()).children(|ui| {
        ui.text(label).text_sm().muted();
        if mono {
            ui.text(value).mono().text_sm().selectable();
        } else {
            ui.text(value).text_sm().selectable();
        }
    });
}

fn draw_delete_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(id) = app.dev_delete_confirm.clone() else {
        if ui.is_dialog_open("dev_delete") && !ui.dialog_dismissed("dev_delete") {
            ui.close_dialog("dev_delete");
        }
        return;
    };
    if !ui.is_dialog_open("dev_delete") && !ui.dialog_dismissed("dev_delete") {
        ui.open_dialog("dev_delete");
    }
    let name = app
        .dev_projects
        .iter()
        .find(|project| project.id == id)
        .map(|project| project.name.clone())
        .or_else(|| {
            app.dev_form
                .as_ref()
                .filter(|form| form.original_id.as_deref() == Some(id.as_str()))
                .map(|form| form.name.clone())
        })
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "此项目".into());
    let confirmed = ui
        .alert_dialog("dev_delete", format!("删除开发项目「{name}」？"))
        .description(
            "仅移除 BackSwitch 中保存的项目与启动任务配置，不会删除项目目录、容器或数据，也不会停止已运行的进程。此操作不可撤销。",
        )
        .cancel("保留项目")
        .confirm("删除项目")
        .danger()
        .confirmed();
    if confirmed {
        app.dev_delete_confirm = None;
        app.delete_dev_project(id);
    } else if ui.dialog_dismissed("dev_delete") {
        app.dev_delete_confirm = None;
    }
    if app.dev_delete_confirm.is_none() {
        ui.close_dialog("dev_delete");
    }
}

fn draw_preview_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(preview) = app.dev_preview.clone() else {
        if ui.is_dialog_open("dev_preview") && !ui.dialog_dismissed("dev_preview") {
            ui.close_dialog("dev_preview");
        }
        return;
    };
    if !ui.is_dialog_open("dev_preview") && !ui.dialog_dismissed("dev_preview") {
        ui.open_dialog("dev_preview");
    }
    let mut close = false;
    ui.dialog("dev_preview").title("执行预览").children(|ui| {
        ui.column().w_fill().gap(tokens::lg()).children(|ui| {
            ui.text(
                "此预览仅展示已保存配置，不会在此处启动进程、修改 Node.js 版本或访问外部服务。",
            )
            .text_sm()
            .muted();
            draw_preview_card(ui, &preview);
            ui.row().w_fill().justify_end().children(|ui| {
                if ui.button("关闭").primary().clicked() {
                    close = true;
                }
            });
        });
    });
    if ui.dialog_dismissed("dev_preview") || close {
        app.dev_preview = None;
        ui.close_dialog("dev_preview");
    }
}

fn draw_logs_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.dev_logs_open.is_none() {
        if ui.is_dialog_open("dev_logs") && !ui.dialog_dismissed("dev_logs") {
            ui.close_dialog("dev_logs");
        }
        return;
    }
    if !ui.is_dialog_open("dev_logs") && !ui.dialog_dismissed("dev_logs") {
        ui.open_dialog("dev_logs");
    }
    let Some((project_id, task_id)) = app.dev_logs_open.clone() else {
        return;
    };
    let project_name = app
        .dev_projects
        .iter()
        .find(|project| project.id == project_id)
        .map(|project| project.name.clone())
        .unwrap_or_else(|| "开发项目".into());
    let task_name = app
        .dev_projects
        .iter()
        .find(|project| project.id == project_id)
        .and_then(|project| project.task(&task_id))
        .map(|task| task.name.clone())
        .unwrap_or_else(|| "启动任务".into());
    let view = app.dev_logs_view.clone();
    let copy_text = view
        .as_ref()
        .filter(|view| !view.lines.is_empty())
        .map(format_log_view);
    let error = app.dev_logs_error.clone();
    let loading = app.dev_logs_loading;
    let mut follow = app.dev_logs_follow;
    let mut close = false;
    let mut refresh = false;
    let mut clear = false;

    ui.dialog("dev_logs")
        .title(format!("任务日志 · {project_name} / {task_name}"))
        .children(|ui| {
            ui.column().w_fill().gap(tokens::md()).children(|ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::md())
                    .children(|ui| {
                        ui.text(
                            "日志在任务运行期间持续更新；单行超长会截断，旧行超出缓存后会被丢弃。",
                        )
                        .text_sm()
                        .muted();
                        ui.spacer();
                        if ui.button("刷新").outline().small().clicked() {
                            refresh = true;
                        }
                        if ui.button("清空日志").ghost().small().clicked() {
                            clear = true;
                        }
                        if let Some(text) = &copy_text {
                            if super::copy_button(ui, text, "复制全部任务日志") {
                                // Clipboard feedback is the copy itself.
                            }
                        }
                    });

                if let Some(error) = error {
                    ui.alert(error).danger().title("无法读取任务日志");
                }
                if loading && view.is_none() {
                    ui.row().items_center().gap(tokens::md()).children(|ui| {
                        ui.spinner();
                        ui.text("正在读取任务日志…").muted();
                    });
                }
                if let Some(view) = &view {
                    if view.dropped > 0 {
                        ui.text(format!("已丢弃较早的 {} 行日志", view.dropped))
                            .text_sm()
                            .muted();
                    }
                    if view.lines.is_empty() {
                        ui.container(Style::column().w_fill().p(tokens::xl()))
                            .children(|ui| {
                                ui.empty("暂无任务输出")
                                    .icon(IconName::Terminal)
                                    .description(
                                        "启动任务后，标准输出、标准错误和运行状态会显示在这里。",
                                    );
                            });
                    } else {
                        let theme = ui.theme();
                        let (_, response) = ui
                            .scroll()
                            .w_fill()
                            .h(420.0)
                            .scrollbar(cpui::Scrollbar::Scroll)
                            .children_with_response(|ui| {
                                for line in &view.lines {
                                    let time = line
                                        .at
                                        .with_timezone(&chrono::Local)
                                        .format("%H:%M:%S")
                                        .to_string();
                                    let prefix = format!("{time} [{}]", line.stream.label());
                                    let line_color = match line.stream {
                                        crate::dev_runtime::DevLogStream::Stderr => theme.danger,
                                        crate::dev_runtime::DevLogStream::System => {
                                            theme.muted_foreground
                                        }
                                        crate::dev_runtime::DevLogStream::Stdout => {
                                            theme.foreground
                                        }
                                    };
                                    let text = if line.truncated {
                                        format!("{} …[行过长，已截断]", line.text)
                                    } else {
                                        line.text.clone()
                                    };
                                    ui.row().w_fill().items_start().gap(tokens::sm()).children(
                                        |ui| {
                                            ui.text(prefix)
                                                .mono()
                                                .text_sm()
                                                .text_color(theme.muted_foreground);
                                            ui.text(text)
                                                .mono()
                                                .text_sm()
                                                .text_color(line_color)
                                                .selectable()
                                                .w_fill();
                                        },
                                    );
                                }
                            });
                        if follow {
                            ui.scroll_to_end(&response);
                        }
                    }
                }
                ui.separator();
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::md())
                    .children(|ui| {
                        ui.checkbox(&mut follow, "自动跟随最新日志");
                        if loading {
                            ui.spinner();
                        }
                        ui.spacer();
                        if ui.button("关闭").primary().clicked() {
                            close = true;
                        }
                    });
            });
        });

    app.dev_logs_follow = follow;
    if ui.dialog_dismissed("dev_logs") || close {
        app.close_dev_logs();
        ui.close_dialog("dev_logs");
        return;
    }
    if refresh {
        app.refresh_dev_logs();
    }
    if clear {
        app.clear_dev_logs();
    }
}

fn format_log_view(view: &crate::dev_runtime::DevTaskLogView) -> String {
    view.lines
        .iter()
        .map(|line| {
            let time = line
                .at
                .with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string();
            format!("{time} [{}] {}", line.stream.label(), line.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}
