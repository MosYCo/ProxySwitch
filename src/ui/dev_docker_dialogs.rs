use super::tokens;
use crate::app::{DesktopApp, DevDockerKind};
use crate::dev::NginxMode;
use crate::ui::forms::{
    DevComposeFormState, DevContainerFormState, DevDockerForm, DevNginxFormState,
};
use cpui::{IconName, Tone, Ui};

const CONTAINER_DIALOG: &str = "dev_docker_container";
const COMPOSE_DIALOG: &str = "dev_docker_compose";
const NGINX_DIALOG: &str = "dev_docker_nginx";

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_dev_docker_dialog {
        app.close_dev_docker_dialog = false;
        for id in [CONTAINER_DIALOG, COMPOSE_DIALOG, NGINX_DIALOG] {
            if ui.is_dialog_open(id) {
                ui.close_dialog(id);
            }
        }
    }
    draw_container_form(app, ui);
    draw_compose_form(app, ui);
    draw_nginx_form(app, ui);
    draw_delete_dialog(app, ui);
    draw_logs_dialog(app, ui);
    draw_compose_confirm_dialog(app, ui);
    draw_nginx_reload_dialog(app, ui);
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

fn draw_container_form(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let is_container = matches!(app.dev_docker_form, Some(DevDockerForm::Container(_)));
    if !is_container {
        close_if_open(ui, CONTAINER_DIALOG);
        return;
    }
    open_if_needed(ui, CONTAINER_DIALOG);
    let mut save = false;
    let mut cancel = false;
    let mut dismiss = false;
    {
        let Some(DevDockerForm::Container(form)) = app.dev_docker_form.as_mut() else {
            return;
        };
        draw_container_fields(ui, form, &mut save, &mut cancel);
    }
    if ui.dialog_dismissed(CONTAINER_DIALOG) {
        dismiss = true;
    }
    if cancel || dismiss {
        app.dev_docker_form = None;
        ui.close_dialog(CONTAINER_DIALOG);
    } else if save {
        if let Some(form) = app.dev_docker_form.clone() {
            app.save_dev_docker_form(form);
        }
    }
}

fn draw_container_fields(
    ui: &mut Ui<'_>,
    form: &mut DevContainerFormState,
    save: &mut bool,
    cancel: &mut bool,
) {
    let editing = form.original_id.is_some();
    let saving = form.saving;
    ui.dialog(CONTAINER_DIALOG)
        .title(if editing {
            "编辑容器绑定"
        } else {
            "绑定 Docker 容器"
        })
        .children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存容器绑定");
                }
                ui.field("绑定名称")
                    .required()
                    .description("用于在 BackSwitch 中识别这个容器资源，最多 80 个字符。")
                    .children(|ui| {
                        ui.text_input(&mut form.name)
                            .placeholder("例如 本地 Nginx 或 开发数据库")
                            .disabled(saving);
                    });
                ui.field("容器说明")
                    .description("可选。仅保存配置，不会修改容器或数据卷。")
                    .children(|ui| {
                        ui.textarea(&mut form.description)
                            .placeholder("例如 共享 Nginx 容器，供多个站点复用")
                            .multiline(2)
                            .disabled(saving);
                    });
                ui.field("Docker 环境")
                    .description("选择执行 Docker CLI 的环境；Windows 与 WSL 指向同一 Docker Desktop 引擎时会按引擎身份核对。")
                    .children(|ui| {
                        let mut host_index = if form.host_wsl { 1u8 } else { 0u8 };
                        let options = [(0u8, "Windows Docker CLI"), (1u8, "WSL 发行版")];
                        if ui.select(&mut host_index, &options).w(220.0).changed() {
                            form.host_wsl = host_index == 1;
                        }
                        if form.host_wsl {
                            ui.text_input(&mut form.wsl_distro)
                                .placeholder("WSL 发行版名称，例如 Ubuntu")
                                .disabled(saving);
                        }
                    });
                ui.field("容器名称或完整 ID")
                    .required()
                    .description("保存时会调用 Docker inspect 解析并记录完整容器 ID；之后启动、停止和日志都以该 ID 核对身份。")
                    .children(|ui| {
                        ui.text_input(&mut form.container_id)
                            .placeholder("例如 nginx 或 206ec3195d57...")
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
                ui.field("容器显示名")
                    .description("可选；保存时以 Docker 返回的实际名称更新。")
                    .children(|ui| {
                        ui.text_input(&mut form.container_name)
                            .placeholder("例如 nginx")
                            .disabled(saving)
                            .w_fill();
                    });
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
                            .button(if editing { "保存修改" } else { "保存绑定" })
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

fn draw_compose_form(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let is_compose = matches!(app.dev_docker_form, Some(DevDockerForm::Compose(_)));
    if !is_compose {
        close_if_open(ui, COMPOSE_DIALOG);
        return;
    }
    open_if_needed(ui, COMPOSE_DIALOG);
    let mut save = false;
    let mut cancel = false;
    {
        let Some(DevDockerForm::Compose(form)) = app.dev_docker_form.as_mut() else {
            return;
        };
        draw_compose_fields(ui, form, &mut save, &mut cancel);
    }
    if ui.dialog_dismissed(COMPOSE_DIALOG) || cancel {
        app.dev_docker_form = None;
        ui.close_dialog(COMPOSE_DIALOG);
    } else if save {
        if let Some(form) = app.dev_docker_form.clone() {
            app.save_dev_docker_form(form);
        }
    }
}

fn draw_compose_fields(
    ui: &mut Ui<'_>,
    form: &mut DevComposeFormState,
    save: &mut bool,
    cancel: &mut bool,
) {
    let editing = form.original_id.is_some();
    let saving = form.saving;
    ui.dialog(COMPOSE_DIALOG)
        .title(if editing {
            "编辑 Compose 项目"
        } else {
            "添加 Compose 项目"
        })
        .children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存 Compose 项目");
                }
                ui.field("项目名称")
                    .required()
                    .description("用于在开发服务中识别此 Compose 绑定。")
                    .children(|ui| {
                        ui.text_input(&mut form.name)
                            .placeholder("例如 商城本地环境")
                            .disabled(saving);
                    });
                ui.field("说明")
                    .description("可选，仅保存配置。")
                    .children(|ui| {
                        ui.textarea(&mut form.description)
                            .multiline(2)
                            .disabled(saving);
                    });
                ui.field("执行环境")
                    .description("Compose 命令将在所选环境中、以工作目录为 cwd 执行。")
                    .children(|ui| {
                        let mut host_index = if form.host_wsl { 1u8 } else { 0u8 };
                        let options = [(0u8, "Windows Docker CLI"), (1u8, "WSL 发行版")];
                        if ui.select(&mut host_index, &options).w(220.0).changed() {
                            form.host_wsl = host_index == 1;
                        }
                        if form.host_wsl {
                            ui.text_input(&mut form.wsl_distro)
                                .placeholder("WSL 发行版名称，例如 Ubuntu")
                                .disabled(saving);
                        }
                    });
                ui.field("工作目录")
                    .required()
                    .description(if form.host_wsl {
                        "WSL 内的 Linux 目录，例如 ~/projects/app 或 /home/me/app。"
                    } else {
                        "Windows 本机盘符绝对路径，例如 D:\\Projects\\app；不支持 UNC 路径。"
                    })
                    .children(|ui| {
                        ui.text_input(&mut form.working_dir)
                            .placeholder(if form.host_wsl {
                                "~/projects/app"
                            } else {
                                "D:\\Projects\\app"
                            })
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
                ui.field("Compose 配置文件")
                    .required()
                    .description("相对工作目录的文件名，或绝对路径，例如 compose.yaml、docker-compose.yml。")
                    .children(|ui| {
                        ui.text_input(&mut form.compose_file)
                            .placeholder("compose.yaml")
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
                ui.field("Compose 项目名（可选）")
                    .description("留空时按 Compose 规则从目录或配置推导；填写后作为 -p 使用，只能包含小写字母、数字、短横线和下划线。")
                    .children(|ui| {
                        ui.text_input(&mut form.project_name)
                            .placeholder("例如 mall-local")
                            .mono()
                            .disabled(saving);
                    });
                ui.field("Profiles（可选）")
                    .description("逗号或换行分隔的 profile 名称，启动时逐个传入 --profile。")
                    .children(|ui| {
                        ui.text_input(&mut form.profiles_text)
                            .placeholder("例如 web, api")
                            .mono()
                            .disabled(saving);
                    });
                ui.field("环境文件（可选）")
                    .description("每行一个相对或绝对路径，传入 --env-file。")
                    .children(|ui| {
                        ui.textarea(&mut form.env_files_text)
                            .placeholder(".env.local")
                            .mono()
                            .multiline(3)
                            .disabled(saving);
                    });
                ui.field("服务范围（可选）")
                    .description("逗号或换行分隔；留空表示 Compose 配置中的全部服务。仅启动所选范围及其 Compose 依赖。")
                    .children(|ui| {
                        ui.textarea(&mut form.services_text)
                            .placeholder("web, api")
                            .mono()
                            .multiline(2)
                            .disabled(saving);
                    });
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
                            .button(if editing { "保存修改" } else { "保存 Compose" })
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

fn draw_nginx_form(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let is_nginx = matches!(app.dev_docker_form, Some(DevDockerForm::Nginx(_)));
    if !is_nginx {
        close_if_open(ui, NGINX_DIALOG);
        return;
    }
    open_if_needed(ui, NGINX_DIALOG);
    let mut save = false;
    let mut cancel = false;
    {
        let Some(DevDockerForm::Nginx(form)) = app.dev_docker_form.as_mut() else {
            return;
        };
        draw_nginx_fields(ui, form, &mut save, &mut cancel);
    }
    if ui.dialog_dismissed(NGINX_DIALOG) || cancel {
        app.dev_docker_form = None;
        ui.close_dialog(NGINX_DIALOG);
    } else if save {
        if let Some(form) = app.dev_docker_form.clone() {
            app.save_dev_docker_form(form);
        }
    }
}

fn draw_nginx_fields(
    ui: &mut Ui<'_>,
    form: &mut DevNginxFormState,
    save: &mut bool,
    cancel: &mut bool,
) {
    let editing = form.original_id.is_some();
    let saving = form.saving;
    ui.dialog(NGINX_DIALOG)
        .title(if editing {
            "编辑 Nginx 站点"
        } else {
            "添加 Nginx 站点"
        })
        .children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存 Nginx 站点");
                }
                ui.field("站点名称")
                    .required()
                    .description("用于在开发服务中识别此站点。")
                    .children(|ui| {
                        ui.text_input(&mut form.name)
                            .placeholder("例如 商城前台")
                            .disabled(saving);
                    });
                ui.field("说明")
                    .description("可选，仅保存配置。")
                    .children(|ui| {
                        ui.textarea(&mut form.description)
                            .multiline(2)
                            .disabled(saving);
                    });
                ui.field("Nginx 运行方式")
                    .description("共享容器：多个站点复用已有 Nginx，释放站点不会停止容器；独立容器：停止最后一个使用方时仅停止本应用启动的容器；Compose：复用 Compose 启动与归属规则；反向代理：先检查上游，再检查经 Nginx 的站点 URL。")
                    .children(|ui| {
                        let options = [
                            (NginxMode::SharedContainer, "共享 Nginx 容器"),
                            (NginxMode::IndependentContainer, "独立 Nginx 容器"),
                            (NginxMode::Compose, "Docker Compose"),
                            (NginxMode::ReverseProxy, "Nginx 反向代理"),
                        ];
                        ui.select(&mut form.mode, &options).w(240.0);
                    });
                if form.uses_container() {
                    ui.field("Nginx 容器绑定")
                        .required()
                        .description("引用已保存的容器绑定；请先在上方绑定对应的现有容器。")
                        .children(|ui| {
                            if form.container_options.is_empty() {
                                ui.alert("尚未保存容器绑定，请先点击「添加容器绑定」。")
                                    .title("缺少容器绑定");
                            } else {
                                let mut selected = form.container_binding_id.clone();
                                let options = form.container_options.clone();
                                if ui.select(&mut selected, &options).w_fill().changed() {
                                    form.container_binding_id = selected;
                                }
                            }
                        });
                }
                if form.uses_compose() {
                    ui.field("Compose 项目绑定")
                        .required()
                        .description("引用已保存的 Compose 项目；启动站点时会按 Compose 规则启动并检查站点。")
                        .children(|ui| {
                            if form.compose_options.is_empty() {
                                ui.alert("尚未保存 Compose 项目，请先点击「添加 Compose」。")
                                    .title("缺少 Compose 项目");
                            } else {
                                let mut selected = form.compose_binding_id.clone();
                                let options = form.compose_options.clone();
                                if ui.select(&mut selected, &options).w_fill().changed() {
                                    form.compose_binding_id = selected;
                                }
                            }
                        });
                }
                ui.field("站点 URL")
                    .required()
                    .description("通过 Nginx 访问站点的完整 http(s) 地址，例如 http://shop.localhost:8080/。检查时请求该地址并接受 HTTP 2xx/3xx。")
                    .children(|ui| {
                        ui.text_input(&mut form.site_url)
                            .placeholder("http://site.localhost:8080/")
                            .mono()
                            .disabled(saving)
                            .w_fill();
                    });
                if form.uses_upstream() {
                    ui.field("上游 URL")
                        .required()
                        .description("反向代理指向的上游地址，例如 http://127.0.0.1:3000/；检查时先请求上游，再请求站点 URL。")
                        .children(|ui| {
                            ui.text_input(&mut form.upstream_url)
                                .placeholder("http://127.0.0.1:3000/")
                                .mono()
                                .disabled(saving)
                                .w_fill();
                        });
                    ui.field("绑定的上游任务（可选）")
                        .description("绑定后会先核对对应开发任务是否正在运行；仅用于核对与诊断，停止站点不会停止上游任务。")
                        .children(|ui| {
                            let mut key = String::new();
                            if !form.upstream_project_id.is_empty() && !form.upstream_task_id.is_empty() {
                                key = format!(
                                    "{}\u{1f}{}",
                                    form.upstream_project_id, form.upstream_task_id
                                );
                            }
                            let mut options = vec![(String::new(), "不绑定任务（仅检查上游 URL）".to_string())];
                            options.extend(form.upstream_options.iter().map(|(project, task, label)| {
                                (format!("{project}\u{1f}{task}"), label.clone())
                            }));
                            let mut selected = key.clone();
                            if ui.select(&mut selected, &options).w_fill().changed() {
                                if selected.is_empty() {
                                    form.upstream_project_id.clear();
                                    form.upstream_task_id.clear();
                                } else if let Some((project, task)) = selected.split_once('\u{1f}') {
                                    form.upstream_project_id = project.to_string();
                                    form.upstream_task_id = task.to_string();
                                }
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
                            .button(if editing { "保存修改" } else { "保存站点" })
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

fn draw_delete_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some((kind, _id, name)) = app.dev_docker_delete_confirm.clone() else {
        close_if_open(ui, "dev_docker_delete");
        return;
    };
    open_if_needed(ui, "dev_docker_delete");
    let (kind_label, detail) = match kind {
        DevDockerKind::Container => (
            "容器绑定",
            "仅移除 BackSwitch 的绑定配置；不会停止、删除或修改 Docker 容器、挂载或数据卷。",
        ),
        DevDockerKind::Compose => (
            "Compose 项目",
            "仅移除 BackSwitch 的 Compose 配置；不会执行 docker compose down，也不会删除容器或卷。",
        ),
        DevDockerKind::Site => (
            "Nginx 站点",
            "仅移除站点绑定配置；不会修改 Nginx 配置文件、容器或上游任务。",
        ),
    };
    let confirmed = ui
        .alert_dialog("dev_docker_delete", format!("删除{kind_label}「{name}」？"))
        .description(detail)
        .cancel("保留")
        .confirm("删除")
        .danger()
        .confirmed();
    if confirmed {
        app.confirm_delete_dev_docker();
        ui.close_dialog("dev_docker_delete");
    } else if ui.dialog_dismissed("dev_docker_delete") {
        app.dev_docker_delete_confirm = None;
    }
}

fn draw_logs_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(logs) = app.dev_docker_logs.clone() else {
        close_if_open(ui, "dev_docker_logs");
        return;
    };
    open_if_needed(ui, "dev_docker_logs");
    let mut close = false;
    let mut refresh = false;
    ui.dialog("dev_docker_logs")
        .title(logs.title.clone())
        .children(|ui| {
            ui.column().w_fill().gap(tokens::md()).children(|ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(tokens::md())
                    .children(|ui| {
                        ui.text("读取最近 300 行 Docker 日志快照；不会暂停或修改容器。")
                            .text_sm()
                            .muted();
                        ui.spacer();
                        if ui.button("刷新").outline().small().clicked() {
                            refresh = true;
                        }
                        if let Some(text) =
                            logs.text.as_ref().filter(|text| !text.trim().is_empty())
                        {
                            if super::copy_button(ui, text, "复制容器日志") {}
                        }
                    });
                if let Some(error) = logs.error.clone() {
                    ui.alert(error).danger().title("无法读取日志");
                }
                if logs.loading && logs.text.is_none() {
                    ui.row().items_center().gap(tokens::md()).children(|ui| {
                        ui.spinner();
                        ui.text("正在读取日志…").muted();
                    });
                }
                match logs.text.as_ref() {
                    Some(text) if !text.trim().is_empty() => {
                        let theme = ui.theme();
                        ui.scroll()
                            .w_fill()
                            .h(420.0)
                            .scrollbar(cpui::Scrollbar::Scroll)
                            .children(|ui| {
                                ui.text(text)
                                    .mono()
                                    .text_sm()
                                    .selectable()
                                    .text_color(theme.foreground)
                                    .w_fill();
                            });
                    }
                    Some(_) => {
                        ui.text("容器暂无日志输出。").muted();
                        ui.text("提示：若 Nginx 等容器把访问/错误日志写入挂载目录内的文件，docker logs 可能为空；可查看对应挂载卷中的日志文件。BackSwitch 不会修改容器配置或挂载。")
                            .text_sm()
                            .muted();
                    }
                    None if !logs.loading && logs.error.is_none() => {
                        ui.text("尚未读取日志。").muted();
                    }
                    None => {}
                }
                ui.separator();
                ui.row().w_fill().justify_end().children(|ui| {
                    if ui.button("关闭").primary().clicked() {
                        close = true;
                    }
                });
            });
        });
    if refresh {
        app.refresh_dev_docker_logs();
    }
    if close || ui.dialog_dismissed("dev_docker_logs") {
        app.close_dev_docker_logs();
        ui.close_dialog("dev_docker_logs");
    }
}

fn draw_compose_confirm_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(state) = app.dev_docker_compose_confirm.clone() else {
        close_if_open(ui, "dev_docker_compose_confirm");
        return;
    };
    open_if_needed(ui, "dev_docker_compose_confirm");
    let mut confirm = false;
    let mut cancel = false;
    ui.dialog("dev_docker_compose_confirm")
        .title(state.title.clone())
        .children(|ui| {
            ui.column().w_fill().gap(tokens::md()).children(|ui| {
                ui.text(format!(
                    "Compose 项目：{}。确认后将执行 docker compose up -d --no-recreate；缺失服务可能需要拉取镜像或构建，BackSwitch 只记录本次启动的容器，不执行 down，不删除容器或卷。",
                    state.plan.project_name
                ))
                .text_sm()
                .muted();
                ui.separator();
                for service in &state.plan.services {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::sm())
                        .children(|ui| {
                            ui.text(&service.service).font_medium();
                            if let Some(existing) = &service.existing_state {
                                ui.text(format!("当前：{existing}")).text_sm().muted();
                            }
                            ui.spacer();
                            ui.badge(service.action.label()).tone(match service.action {
                                crate::dev_docker::ComposeServiceAction::Create => Tone::Warning,
                                _ => Tone::Neutral,
                            });
                        });
                }
                if state.plan.needs_confirmation {
                    ui.text("标为「创建/拉取/构建缺失服务」的项目当前没有容器，执行时会创建或拉取镜像。")
                        .text_sm()
                        .muted();
                }
                ui.separator();
                ui.row().w_fill().justify_end().gap(tokens::sm()).children(|ui| {
                    if ui.button("取消").outline().clicked() {
                        cancel = true;
                    }
                    if ui.button("确认并启动").primary().clicked() {
                        confirm = true;
                    }
                });
            });
        });
    if confirm {
        app.confirm_dev_docker_compose_start();
        ui.close_dialog("dev_docker_compose_confirm");
    } else if cancel || ui.dialog_dismissed("dev_docker_compose_confirm") {
        app.cancel_dev_docker_compose_confirm();
        ui.close_dialog("dev_docker_compose_confirm");
    }
}

fn draw_nginx_reload_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(result) = app.dev_docker_nginx_reload_confirm.clone() else {
        close_if_open(ui, "dev_docker_nginx_reload");
        return;
    };
    open_if_needed(ui, "dev_docker_nginx_reload");
    let sites = if result.affected_sites.is_empty() {
        "未匹配到 BackSwitch 已配置的站点（实际仍会影响容器内加载的全部 server）".to_string()
    } else {
        format!(
            "受影响的已配置站点：{}",
            result
                .affected_sites
                .iter()
                .map(|site| format!("{}（{}）", site.site_name, site.site_url))
                .collect::<Vec<_>>()
                .join("、")
        )
    };
    let description = format!(
        "容器「{}」（{}）已通过 nginx -t 检查，解析到 {} 个 server。{sites}。确认后将执行 nginx -s reload 重载运行中的 Nginx 工作进程；不会停止或重启容器，也不会修改 Nginx 配置文件。共享容器可能同时影响其它站点；如果配置在检查后发生变化，重载会被拒绝并要求重新检查。",
        result.binding_name,
        if result.container_name.trim().is_empty() {
            result.container_id.as_str()
        } else {
            result.container_name.as_str()
        },
        result.report.servers.len()
    );
    let confirmed = ui
        .alert_dialog("dev_docker_nginx_reload", "确认重载 Nginx 容器？")
        .description(description)
        .cancel("取消")
        .confirm("确认重载")
        .danger()
        .confirmed();
    if confirmed {
        app.confirm_dev_docker_nginx_reload();
        ui.close_dialog("dev_docker_nginx_reload");
    } else if ui.dialog_dismissed("dev_docker_nginx_reload") {
        app.cancel_dev_docker_nginx_reload();
    }
}
