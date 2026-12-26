use super::tokens;
use crate::app::DesktopApp;
use crate::ui::forms::DevWorkspaceFormState;
use cpui::{IconName, Tone, Ui};

const FORM_DIALOG: &str = "dev_workspace";
const DELETE_DIALOG: &str = "dev_workspace_delete";

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_dev_workspace_dialog {
        app.close_dev_workspace_dialog = false;
        if ui.is_dialog_open(FORM_DIALOG) {
            ui.close_dialog(FORM_DIALOG);
        }
    }
    draw_form(app, ui);
    draw_delete(app, ui);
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

fn draw_form(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.dev_workspace_form.is_none() {
        close_if_open(ui, FORM_DIALOG);
        return;
    }
    open_if_needed(ui, FORM_DIALOG);
    let mut save = false;
    let mut cancel = false;
    {
        let Some(form) = app.dev_workspace_form.as_mut() else {
            return;
        };
        draw_fields(ui, form, &mut save, &mut cancel);
    }
    if cancel || ui.dialog_dismissed(FORM_DIALOG) {
        app.dev_workspace_form = None;
        ui.close_dialog(FORM_DIALOG);
    } else if save {
        if let Some(form) = app.dev_workspace_form.clone() {
            app.save_dev_workspace_form(form);
        }
    }
}

fn draw_fields(
    ui: &mut Ui<'_>,
    form: &mut DevWorkspaceFormState,
    save: &mut bool,
    cancel: &mut bool,
) {
    let editing = form.original_id.is_some();
    let saving = form.saving;
    let available = form.available.clone();
    let nginx_sites = form.nginx_sites.clone();
    let selected_flags: Vec<bool> = form.tasks.iter().map(|task| task.selected).collect();
    let icon = &mut form.icon;
    ui.dialog(FORM_DIALOG)
        .title(if editing {
            "编辑工作空间"
        } else {
            "新建工作空间"
        })
        .children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存工作空间");
                }
                ui.text("工作空间按依赖顺序启动多个项目任务；只保存编排配置，保存本身不会启动任务。")
                    .text_sm()
                    .muted();
                super::dialogs::draw_icon_picker(ui, "工作空间图标", icon, "layers", saving);
                ui.field("工作空间名称")
                    .required()
                    .description("用于列表、托盘快捷入口与预检结果。")
                    .children(|ui| {
                        ui.text_input(&mut form.name)
                            .placeholder("例如 商城系统")
                            .disabled(saving);
                    });
                ui.field("说明")
                    .description("可选。")
                    .children(|ui| {
                        ui.textarea(&mut form.description)
                            .placeholder("例如：先启动 Redis 与 API，就绪后启动前端并检查 Nginx 站点")
                            .multiline(2)
                            .disabled(saving);
                    });
                ui.field("收藏")
                    .children(|ui| {
                        ui.switch(&mut form.favorite, "收藏并置顶此工作空间")
                            .disabled(saving);
                    });
                ui.separator();
                super::section_heading(
                    ui,
                    "任务与依赖",
                    Some("勾选要纳入的任务并配置就绪检查与依赖；失败会阻止下游，独立分支继续；状态保存在内存运行记录中。"),
                );
                if available.is_empty() {
                    ui.alert("尚未创建任何开发项目任务，请先在「开发项目」添加项目与任务。")
                        .danger()
                        .title("没有可加入工作空间的任务");
                }
                for (index, option) in available.iter().enumerate() {
                    let Some(task) = form.tasks.get_mut(index) else {
                        continue;
                    };
                    let option = option.clone();
                    let nginx_sites = nginx_sites.clone();
                    let selected_snapshot = selected_flags.clone();
                    ui.card().p(tokens::lg()).gap(tokens::sm()).w_fill().children(|ui| {
                        ui.row().w_fill().items_center().gap(tokens::sm()).children(|ui| {
                            if ui
                                .checkbox(&mut task.selected, "加入工作空间")
                                .disabled(saving)
                                .changed()
                            {}
                            ui.text(&option.display_name).font_medium();
                            ui.badge(if option.persistent { "常驻" } else { "一次性" })
                                .tone(if option.persistent {
                                    Tone::Success
                                } else {
                                    Tone::Neutral
                                });
                        });
                        if !task.selected {
                            return;
                        }
                        ui.row().w_fill().items_center().gap(tokens::sm()).children(|ui| {
                            ui.text("就绪检查").text_sm().muted();
                            let options = [
                                (0u8, "自动（常驻=进程存活，一次性=成功退出）"),
                                (1u8, "进程存活"),
                                (2u8, "TCP 端口可连接"),
                                (3u8, "HTTP 预期状态"),
                                (4u8, "一次性任务成功退出"),
                                (5u8, "Nginx 站点就绪"),
                            ];
                            ui.select(&mut task.readiness_kind, &options)
                                .aria_label("任务就绪检查")
                                .w(320.0)
                                .disabled(saving);
                        });
                        match task.readiness_kind {
                            2 => {
                                ui.row().w_fill().items_center().gap(tokens::sm()).children(|ui| {
                                    ui.text("主机").text_sm().muted();
                                    ui.text_input(&mut task.tcp_host)
                                        .placeholder("127.0.0.1")
                                        .mono()
                                        .w(180.0)
                                        .disabled(saving);
                                    ui.text("端口").text_sm().muted();
                                    ui.text_input(&mut task.tcp_port)
                                        .placeholder("3000")
                                        .mono()
                                        .w(110.0)
                                        .disabled(saving);
                                });
                            }
                            3 => {
                                ui.text_input(&mut task.http_url)
                                    .placeholder("HTTP 就绪 URL，例如 http://127.0.0.1:3000/health")
                                    .mono()
                                    .w_fill()
                                    .disabled(saving);
                                ui.text_input(&mut task.expected_statuses_text)
                                    .placeholder("预期状态码，例如 200, 204（留空接受 2xx/3xx）")
                                    .mono()
                                    .w_fill()
                                    .disabled(saving);
                            }
                            5 => {
                                if nginx_sites.is_empty() {
                                    ui.alert("尚未配置 Nginx 站点；请先在 Docker / Nginx 中添加站点，或改用其他就绪检查。")
                                        .warning()
                                        .title("缺少 Nginx 站点");
                                } else {
                                    let mut selected = task.nginx_site_id.clone();
                                    if ui
                                        .select(&mut selected, &nginx_sites)
                                        .aria_label("Nginx 站点就绪绑定")
                                        .w(320.0)
                                        .disabled(saving)
                                        .changed()
                                    {
                                        task.nginx_site_id = selected;
                                    }
                                }
                            }
                            _ => {}
                        }
                        ui.row().w_fill().items_center().gap(tokens::sm()).children(|ui| {
                            ui.text("超时（毫秒）").text_sm().muted();
                            ui.text_input(&mut task.timeout_ms_text)
                                .mono()
                                .w(110.0)
                                .disabled(saving);
                            ui.text("失败重试").text_sm().muted();
                            let retry_options = [
                                (0u8, "不重试"),
                                (1u8, "重试 1 次"),
                                (2u8, "重试 2 次"),
                                (3u8, "重试 3 次"),
                                (4u8, "重试 4 次"),
                                (5u8, "重试 5 次"),
                            ];
                            ui.select(&mut task.retry_count, &retry_options)
                                .w(130.0)
                                .disabled(saving);
                            ui.text("重试间隔（毫秒）").text_sm().muted();
                            ui.text_input(&mut task.retry_interval_ms_text)
                                .mono()
                                .w(100.0)
                                .disabled(saving);
                        });
                        ui.text("依赖任务（需先就绪）").text_sm().muted();
                        let mut any_dependency = false;
                        for (dep_index, dep) in available.iter().enumerate() {
                            if dep_index == index || !selected_snapshot.get(dep_index).copied().unwrap_or(false) {
                                continue;
                            }
                            any_dependency = true;
                            let mut checked = task.depends_on.get(dep_index).copied().unwrap_or(false);
                            if ui
                                .checkbox(
                                    &mut checked,
                                    format!(
                                        "{}（{}）",
                                        dep.display_name,
                                        if dep.persistent { "常驻" } else { "一次性" }
                                    ),
                                )
                                .disabled(saving)
                                .changed()
                            {
                                if let Some(slot) = task.depends_on.get_mut(dep_index) {
                                    *slot = checked;
                                }
                            }
                        }
                        if !any_dependency {
                            ui.text("暂无其他已勾选任务可作为依赖。")
                                .text_sm()
                                .muted();
                        }
                    });
                }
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
                            .button(if editing { "保存修改" } else { "保存工作空间" })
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

fn draw_delete(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some((_id, name)) = app.dev_workspace_delete_confirm.clone() else {
        close_if_open(ui, DELETE_DIALOG);
        return;
    };
    open_if_needed(ui, DELETE_DIALOG);
    let confirmed = ui
        .alert_dialog(DELETE_DIALOG, format!("删除工作空间「{name}」？"))
        .description("仅移除工作空间编排配置；不会删除开发项目、停止任务或修改代理。请先停止并释放运行中的工作空间。")
        .cancel("保留")
        .confirm("删除")
        .danger()
        .confirmed();
    if confirmed {
        app.confirm_delete_dev_workspace();
        ui.close_dialog(DELETE_DIALOG);
    } else if ui.dialog_dismissed(DELETE_DIALOG) {
        app.dev_workspace_delete_confirm = None;
    }
}
