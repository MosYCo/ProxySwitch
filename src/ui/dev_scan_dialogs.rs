use super::tokens;
use crate::app::DesktopApp;
use crate::ui::forms::DevScanRootFormState;
use cpui::{IconName, Ui};

const ROOT_DIALOG: &str = "dev_scan_root";

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_dev_scan_dialog {
        app.close_dev_scan_dialog = false;
        if ui.is_dialog_open(ROOT_DIALOG) {
            ui.close_dialog(ROOT_DIALOG);
        }
    }
    draw_root_form(app, ui);
    draw_root_delete(app, ui);
    draw_import_confirm(app, ui);
}

fn close_if_open(ui: &mut Ui<'_>, id: &str) {
    if ui.is_dialog_open(id) && !ui.dialog_dismissed(id) {
        ui.close_dialog(id);
    }
}

fn open_if_needed(ui: &mut Ui<'_>, id: &str) {
    if !ui.is_dialog_open(id) && !ui.dialog_dismissed(id) {
        ui.open_dialog(id);
    }
}

fn draw_root_form(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.dev_scan_root_form.is_none() {
        close_if_open(ui, ROOT_DIALOG);
        return;
    }
    open_if_needed(ui, ROOT_DIALOG);
    let mut save = false;
    let mut cancel = false;
    {
        let Some(form) = app.dev_scan_root_form.as_mut() else {
            return;
        };
        draw_root_fields(ui, form, &mut save, &mut cancel);
    }
    if cancel || ui.dialog_dismissed(ROOT_DIALOG) {
        app.dev_scan_root_form = None;
        ui.close_dialog(ROOT_DIALOG);
    } else if save {
        if let Some(form) = app.dev_scan_root_form.clone() {
            app.save_dev_scan_root_form(form);
        }
    }
}

fn draw_root_fields(
    ui: &mut Ui<'_>,
    form: &mut DevScanRootFormState,
    save: &mut bool,
    cancel: &mut bool,
) {
    let editing = form.original_id.is_some();
    let saving = form.saving;
    ui.dialog(ROOT_DIALOG)
        .title(if editing {
            "编辑扫描根目录"
        } else {
            "添加扫描根目录"
        })
        .children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存扫描根目录");
                }
                ui.field("名称")
                    .description("可选，用于在列表中识别；留空时显示扫描路径。")
                    .children(|ui| {
                        ui.text_input(&mut form.label)
                            .placeholder("例如 个人项目 或 WSL 工作区")
                            .disabled(saving);
                    });
                ui.field("执行环境")
                    .description("选择 Windows 本机或具体 WSL 发行版；扫描在该环境内读取目录与文件，不执行扫描到的脚本。")
                    .children(|ui| {
                        let mut host_index = if form.host_wsl { 1u8 } else { 0u8 };
                        let options = [(0u8, "Windows 本机"), (1u8, "WSL 发行版")];
                        if ui
                            .select(&mut host_index, &options)
                            .w(220.0)
                            .disabled(saving)
                            .changed()
                        {
                            form.host_wsl = host_index == 1;
                        }
                        if form.host_wsl {
                            ui.text_input(&mut form.wsl_distro)
                                .placeholder("WSL 发行版名称，例如 Ubuntu")
                                .disabled(saving);
                        }
                    });
                ui.field("扫描目录")
                    .required()
                    .description(if form.host_wsl {
                        "所选 WSL 发行版内的 Linux 路径，例如 ~/projects 或 /home/me/work。"
                    } else {
                        "Windows 本机盘符绝对路径，例如 D:\\Projects；不支持 UNC 路径。"
                    })
                    .children(|ui| {
                        ui.text_input(&mut form.path)
                            .placeholder(if form.host_wsl {
                                "~/projects"
                            } else {
                                "D:\\Projects"
                            })
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
                ui.field("扫描深度")
                    .description("根目录为第 0 层；默认 4 层。深度越大耗时越多。")
                    .children(|ui| {
                        let options = [
                            (1u8, "1 层（仅根目录）"),
                            (2u8, "2 层"),
                            (3u8, "3 层"),
                            (4u8, "4 层（推荐）"),
                            (5u8, "5 层"),
                            (6u8, "6 层"),
                            (7u8, "7 层"),
                            (8u8, "8 层"),
                        ];
                        ui.select(&mut form.max_depth, &options)
                            .w(200.0)
                            .disabled(saving);
                    });
                ui.field("启用")
                    .description("停用后保留配置与增量缓存，但批量扫描会跳过此目录。")
                    .children(|ui| {
                        ui.switch(&mut form.enabled, "启用此扫描根目录")
                            .disabled(saving);
                    });
                ui.text("扫描为只读：跳过 .git、node_modules、target、.venv、venv、dist 等目录，不跟随符号链接，不执行扫描到的脚本，也不会修改项目文件。")
                    .text_sm()
                    .muted();
                ui.separator();
                ui.row()
                    .w_fill()
                    .justify_end()
                    .gap(tokens::sm())
                    .children(|ui| {
                        if ui.button("取消").outline().disabled(saving).clicked() {
                            *cancel = true;
                        }
                        if ui
                            .button(if editing { "保存修改" } else { "保存扫描目录" })
                            .icon(IconName::Save)
                            .primary()
                            .loading(saving)
                            .disabled(saving)
                            .clicked()
                        {
                            *save = true;
                        }
                    });
            });
        });
}

fn draw_root_delete(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some((_id, label)) = app.dev_scan_root_delete_confirm.clone() else {
        close_if_open(ui, "dev_scan_root_delete");
        return;
    };
    open_if_needed(ui, "dev_scan_root_delete");
    let confirmed = ui
        .alert_dialog(
            "dev_scan_root_delete",
            format!("删除扫描根目录「{label}」？"),
        )
        .description(
            "仅移除 BackSwitch 的扫描配置与缓存；不会删除目录、项目文件或已导入的开发项目。",
        )
        .cancel("保留")
        .confirm("删除")
        .danger()
        .confirmed();
    if confirmed {
        app.confirm_delete_dev_scan_root();
        ui.close_dialog("dev_scan_root_delete");
    } else if ui.dialog_dismissed("dev_scan_root_delete") {
        app.dev_scan_root_delete_confirm = None;
    }
}

fn draw_import_confirm(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(confirm) = app.dev_scan_import_confirm.clone() else {
        close_if_open(ui, "dev_scan_import_confirm");
        return;
    };
    open_if_needed(ui, "dev_scan_import_confirm");
    let names = confirm.overwrite_names.join("、");
    let confirmed = ui
        .alert_dialog(
            "dev_scan_import_confirm",
            format!("覆盖更新 {} 个已有项目？", confirm.overwrite_names.len()),
        )
        .description(format!(
            "以下已有项目的任务或默认项与本次扫描结果不同：{names}。确认后将用扫描候选更新这些项目的任务配置，手动添加或修改的任务可能丢失；未确认时不会写入任何改动。"
        ))
        .cancel("保留现有配置")
        .confirm("确认覆盖更新")
        .danger()
        .confirmed();
    if confirmed {
        app.confirm_dev_scan_import();
        ui.close_dialog("dev_scan_import_confirm");
    } else if ui.dialog_dismissed("dev_scan_import_confirm") {
        app.cancel_dev_scan_import_confirm();
    }
}
