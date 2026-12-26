use super::tokens;
use crate::app::{DesktopApp, UpdatePhase};
use crate::domain::{
    entity_icon_label, environment_fallback, format_bytes_short, normalize_emoji,
    project_entry_url, resolve_entity_icon, EMOJI_ICONS, ENTITY_ICONS,
};
use crate::model::ProxyOptions;
use crate::preferences::HealthSettings;
use crate::ui::forms::{HealthForm, IconPickerState, ProxyForm};
use cpui::{IconName, Style, Tone, Ui};

// ---- Shared form field groups ----

pub(crate) fn draw_proxy_fields(
    ui: &mut Ui<'_>,
    proxy: &mut ProxyForm,
    defaults: Option<&ProxyOptions>,
) {
    let default_timeout = defaults.and_then(|value| value.connect_timeout_ms);
    let default_response_timeout = defaults.and_then(|value| value.response_timeout_ms);
    ui.form().children(|ui| {
        ui.field("连接超时（毫秒）")
            .description(match default_timeout {
                Some(value) => {
                    format!("留空使用默认值（当前默认 {value} 毫秒）；范围 100–300000。")
                }
                None => "留空使用默认值；范围 100–300000 毫秒。".to_string(),
            })
            .children(|ui| {
                ui.text_input(&mut proxy.connect_timeout_ms)
                    .placeholder(
                        default_timeout
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "默认".into()),
                    )
                    .w(160.0);
            });
        ui.field("响应头超时（毫秒）")
            .description(match default_response_timeout {
                Some(value) => {
                    format!("留空使用默认值（当前 {value} 毫秒，0 表示不限时）；范围 0–3600000。")
                }
                None => "留空使用默认值；范围 0–3600000 毫秒，0 表示不限时。".to_string(),
            })
            .children(|ui| {
                ui.text_input(&mut proxy.response_timeout_ms)
                    .placeholder(
                        default_response_timeout
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "默认".into()),
                    )
                    .w(160.0);
            });
        ui.field("Host")
            .description("覆盖转发时使用的 Host 请求头，可带端口；留空保持原请求 Host。")
            .children(|ui| {
                ui.text_input(&mut proxy.host)
                    .placeholder(
                        defaults
                            .and_then(|value| value.host.clone())
                            .unwrap_or_else(|| "example.com".into()),
                    )
                    .w_fill();
            });
        ui.field("请求头规则")
            .description(
                "每行一条：名称: 值；以 - 开头表示删除该请求头。Host 请使用上方 Host 字段。",
            )
            .children(|ui| {
                ui.textarea(&mut proxy.request_headers)
                    .placeholder("X-Client: BackSwitch")
                    .multiline(3);
            });
        ui.field("响应头规则")
            .description("每行一条：名称: 值；以 - 开头表示删除该响应头。")
            .children(|ui| {
                ui.textarea(&mut proxy.response_headers)
                    .placeholder("X-Frame-Options: DENY")
                    .multiline(3);
            });
    });
}

pub(crate) fn draw_health_fields(
    ui: &mut Ui<'_>,
    health: &mut HealthForm,
    defaults: Option<&HealthSettings>,
) {
    let inherited_enabled = match health.enabled {
        None => "跟随全局",
        Some(true) => "启用",
        Some(false) => "禁用",
    };
    ui.form().children(|ui| {
        ui.field("健康检查开关")
            .description(format!(
                "覆盖全局健康检查开关（当前：{inherited_enabled}{}）。",
                defaults
                    .map(|value| if value.enabled {
                        "，全局已启用"
                    } else {
                        "，全局已禁用"
                    })
                    .unwrap_or("")
            ))
            .children(|ui| {
                let mut selected = match health.enabled {
                    None => 0u8,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                let options = [(0u8, "跟随项目/全局"), (1, "启用"), (2, "禁用")];
                if ui.select(&mut selected, &options).w(180.0).changed() {
                    health.enabled = match selected {
                        1 => Some(true),
                        2 => Some(false),
                        _ => None,
                    };
                }
            });
        ui.field("检查路径")
            .description(match defaults {
                Some(value) => format!("留空继承默认路径（当前 {}）；须以 / 开头。", value.path),
                None => "留空继承全局路径；须以 / 开头。".into(),
            })
            .children(|ui| {
                ui.text_input(&mut health.path)
                    .placeholder(
                        defaults
                            .map(|value| value.path.clone())
                            .unwrap_or_else(|| "/health".into()),
                    )
                    .w_fill();
            });
        ui.field("超时（毫秒）")
            .description(match defaults {
                Some(value) => format!(
                    "留空继承默认值（当前 {} 毫秒）；范围 100–60000。",
                    value.timeout_ms
                ),
                None => "留空继承全局设置；范围 100–60000 毫秒。".into(),
            })
            .children(|ui| {
                ui.text_input(&mut health.timeout_ms)
                    .placeholder(
                        defaults
                            .map(|value| value.timeout_ms.to_string())
                            .unwrap_or_else(|| "默认".into()),
                    )
                    .w(160.0);
            });
        ui.field("预期状态码")
            .description("勾选后可自定义成功状态码，逗号分隔，范围 100–599。")
            .children(|ui| {
                ui.checkbox(&mut health.custom_statuses, "使用自定义预期状态码");
                if health.custom_statuses {
                    ui.text_input(&mut health.expected_statuses)
                        .placeholder("200, 204")
                        .w_fill();
                }
            });
        ui.field("根路径回退")
            .description("检查路径不可用时是否回退请求 / 判断后端在线。")
            .children(|ui| {
                let mut selected = match health.fallback_to_root {
                    None => 0u8,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                let options = [(0u8, "跟随项目/全局"), (1, "允许回退"), (2, "禁止回退")];
                if ui.select(&mut selected, &options).w(180.0).changed() {
                    health.fallback_to_root = match selected {
                        1 => Some(true),
                        2 => Some(false),
                        _ => None,
                    };
                }
            });
    });
}

pub(crate) fn draw_icon_picker(
    ui: &mut Ui<'_>,
    label: &str,
    state: &mut IconPickerState,
    fallback: &str,
    disabled: bool,
) {
    let visual = resolve_entity_icon(state.value.as_deref(), fallback);
    let button_text = if let Some(emoji) = &visual.emoji {
        format!("{emoji} {}", visual.label)
    } else {
        visual.label.clone()
    };
    ui.field(label)
        .description("用于项目列表、卡片与侧边栏识别；支持预设图标或单个 Emoji。")
        .children(|ui| {
            let mut button = ui
                .button(button_text)
                .outline()
                .icon_end(IconName::ChevronUpDown)
                .disabled(disabled);
            if visual.emoji.is_none() {
                button = button.icon(visual.icon);
            }
            let response = button.response();
            ui.popover(&response).w(340.0).children(|ui| {
                let mut emoji_tab = if state.emoji_tab { 1u8 } else { 0u8 };
                if ui
                    .segmented(&mut emoji_tab)
                    .small()
                    .w_fill()
                    .children(|group| {
                        group.item(0u8, "预设图标");
                        group.item(1u8, "Emoji");
                    })
                {
                    state.emoji_tab = emoji_tab == 1;
                }
                if !state.emoji_tab {
                    ui.text_input(&mut state.query)
                        .placeholder("搜索图标，例如 folder、server、购物…")
                        .aria_label("搜索图标")
                        .icon(IconName::Search)
                        .clearable()
                        .small();
                    let query = state.query.trim().to_lowercase();
                    ui.scroll().w_fill().h(240.0).children(|ui| {
                        ui.grid(54.0).w_fill().gap(tokens::sm()).children(|ui| {
                            for (id, name, icon) in ENTITY_ICONS {
                                if !query.is_empty()
                                    && !name.contains(&query)
                                    && !id.to_lowercase().contains(&query)
                                {
                                    continue;
                                }
                                let selected = state.value.as_deref() == Some(*id);
                                let picked = ui.key(*id, |ui| {
                                    let button = ui
                                        .button("")
                                        .icon(*icon)
                                        .icon_only()
                                        .small()
                                        .aria_label(*name)
                                        .tooltip(*name);
                                    if selected {
                                        button.primary().clicked()
                                    } else {
                                        button.outline().clicked()
                                    }
                                });
                                if picked {
                                    state.value = Some((*id).to_string());
                                    ui.close_popover();
                                }
                            }
                        });
                    });
                } else {
                    ui.grid(48.0).w_fill().gap(tokens::sm()).children(|ui| {
                        for (index, emoji) in EMOJI_ICONS.iter().enumerate() {
                            let selected = state
                                .value
                                .as_deref()
                                .is_some_and(|value| value == format!("emoji:{emoji}"));
                            let picked = ui.key(index, |ui| {
                                let button = ui.button(*emoji).small().aria_label(*emoji);
                                if selected {
                                    button.primary().clicked()
                                } else {
                                    button.outline().clicked()
                                }
                            });
                            if picked {
                                state.value = Some(format!("emoji:{emoji}"));
                                ui.close_popover();
                            }
                        }
                    });
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(tokens::sm())
                        .children(|ui| {
                            ui.text_input(&mut state.custom_emoji)
                                .placeholder("自定义 Emoji（单个字符）")
                                .small();
                            if ui.button("使用").small().primary().clicked() {
                                match normalize_emoji(&state.custom_emoji) {
                                    Some(emoji) => {
                                        state.value = Some(format!("emoji:{emoji}"));
                                        state.custom_emoji.clear();
                                        ui.close_popover();
                                    }
                                    None => {
                                        state.custom_emoji.clear();
                                    }
                                }
                            }
                        });
                }
                ui.separator();
                ui.row()
                    .w_fill()
                    .items_center()
                    .justify_between()
                    .children(|ui| {
                        ui.text(format!(
                            "当前：{}",
                            entity_icon_label(state.value.as_deref(), fallback)
                        ))
                        .text_sm()
                        .muted();
                        if ui.button("恢复默认图标").link().small().clicked() {
                            state.value = None;
                            state.query.clear();
                            state.custom_emoji.clear();
                            ui.close_popover();
                        }
                    });
            });
        });
}

// ---- Project dialog ----

pub fn draw_project_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_project_dialog {
        app.close_project_dialog = false;
        ui.close_dialog("project");
    }
    if app.project_form.is_none() {
        if ui.is_dialog_open("project") && !ui.dialog_dismissed("project") {
            ui.close_dialog("project");
        }
        return;
    }
    if !ui.is_dialog_open("project") && !ui.dialog_dismissed("project") {
        ui.open_dialog("project");
    }

    let defaults = app.settings.clone();
    let mut save = false;
    let mut cancel = false;
    let mut delete_request = false;
    {
        let Some(form) = app.project_form.as_mut() else {
            return;
        };
        let editing = form.editing();
        let title = if editing {
            "编辑项目"
        } else {
            "新建项目"
        };
        let saving = form.saving;
        ui.dialog("project").title(title).children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存项目");
                }
                let fallback = "folder".to_string();
                draw_icon_picker(ui, "项目图标", &mut form.icon, &fallback, saving);

                ui.field("项目名称")
                    .required()
                    .description(if editing {
                        "项目名称创建后不可修改；如需改名，请新建项目后在托盘和侧边栏中替换。"
                    } else {
                        "用于生成默认入口路径与识别项目；不能包含空白、/、?、#。"
                    })
                    .children(|ui| {
                        let input = ui
                            .text_input(&mut form.name)
                            .placeholder("例如 shop")
                            .disabled(saving);
                        if editing {
                            input.read_only();
                        }
                    });
                ui.field("监听端口")
                    .required()
                    .description("本地代理监听的端口，例如 :8080 或 8080；保存时自动规范为 :端口。")
                    .children(|ui| {
                        ui.text_input(&mut form.listen)
                            .placeholder(":8080")
                            .disabled(saving);
                    });
                ui.field("项目说明")
                    .description("可选，显示在总览卡片和侧边栏中。")
                    .children(|ui| {
                        ui.textarea(&mut form.desc)
                            .placeholder("例如：商城前端与 API 的统一入口")
                            .multiline(2)
                            .disabled(saving);
                    });
                ui.field("项目状态").children(|ui| {
                    ui.switch(&mut form.enabled, "启用此项目").disabled(saving);
                });

                ui.separator();
                super::section_heading(
                    ui,
                    "入口与路由",
                    Some("固定一个本地入口，切换不同后端环境。"),
                );
                ui.column().w_fill().gap(tokens::md()).children(|ui| {
                    ui.switch(&mut form.path_prefix, "启用路径前缀")
                        .disabled(saving);
                    if form.path_prefix {
                        ui.checkbox(&mut form.strip_prefix, "转发到后端时移除路径前缀")
                            .disabled(saving);
                    }
                });
                ui.field("自定义匹配路径")
                    .description("可选，以 / 开头且不能以 / 结尾；设置后覆盖路径前缀规则。")
                    .children(|ui| {
                        ui.text_input(&mut form.route_prefix)
                            .placeholder("例如 /api")
                            .disabled(saving);
                    });
                ui.field("转发路径改写")
                    .description("可选，将匹配到的请求路径改写为该前缀；须先设置匹配路径。")
                    .children(|ui| {
                        ui.text_input(&mut form.rewrite_prefix)
                            .placeholder("例如 /v1")
                            .disabled(saving);
                    });

                if !editing {
                    ui.text("保存项目后，可在项目配置中添加后端环境。")
                        .text_sm()
                        .muted();
                }
                let draft = form.draft().ok();
                if let Some(original) = &form.original {
                    let mut env_names: Vec<String> =
                        original.environments.keys().cloned().collect();
                    env_names.sort();
                    if !env_names.is_empty() {
                        let mut options: Vec<(String, String)> = env_names
                            .iter()
                            .map(|name| (name.clone(), name.clone()))
                            .collect();
                        if !env_names.contains(&form.preview_env) {
                            form.preview_env = env_names[0].clone();
                        }
                        ui.field("入口预览所用环境")
                            .description("仅影响下方预览中的后端地址，不会立即切换环境。")
                            .children(|ui| {
                                if ui
                                    .select(&mut form.preview_env, &options)
                                    .w_fill()
                                    .changed()
                                {
                                    options.clear();
                                }
                            });
                    }
                }
                if let Some(draft) = &draft {
                    let entry = project_entry_url(draft);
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
                        ui.row().w_fill().items_center().gap(tokens::sm()).children(|ui| {
                            ui.icon(IconName::ArrowRight).size(14.0);
                            ui.text("本地代理入口预览").text_sm().font_medium();
                        });
                        ui.row().w_fill().items_center().gap(tokens::sm()).children(|ui| {
                            ui.text(&entry).mono().text_sm().selectable().w_fill();
                            super::copy_button(ui, &entry, "复制预览入口地址");
                        });
                        let backend = draft
                            .environments
                            .get(&draft.current)
                            .map(|env| env.addr.as_str())
                            .unwrap_or("尚未选择环境");
                        ui.text(format!(
                            "监听 {} · 当前后端 {}",
                            form.formatted_listen(),
                            backend
                        ))
                        .text_sm()
                        .muted()
                        .truncate();
                        let preview_draft = draft.clone();
                        ui.field("路由预览请求路径")
                            .description("输入以 / 开头的请求路径，预览本地匹配前缀、转发路径、后端地址与 Host；只读取当前表单，不发送请求。")
                            .children(|ui| {
                                ui.text_input(&mut form.preview_path)
                                    .placeholder("/api/users")
                                    .mono()
                                    .disabled(saving);
                            });
                        match crate::service::preview_route(
                            preview_draft,
                            form.preview_path.clone(),
                        ) {
                            Ok(preview) => {
                                let tone = if preview.matched { Tone::Success } else { Tone::Warning };
                                ui.container(
                                    Style::column()
                                        .w_fill()
                                        .p(tokens::md())
                                        .gap(tokens::xs())
                                        .border(1, theme.border)
                                        .rounded(theme.radius),
                                )
                                .children(|ui| {
                                    ui.row().items_center().gap(tokens::sm()).children(|ui| {
                                        ui.badge(if preview.matched { "匹配此项目" } else { "未匹配此项目" })
                                            .tone(tone);
                                        if let Some(prefix) = &preview.prefix {
                                            ui.text(format!("匹配前缀 {prefix}"))
                                                .text_sm()
                                                .muted();
                                        }
                                    });
                                    ui.text(format!("转发路径 {}", preview.forward_path))
                                        .mono()
                                        .text_sm()
                                        .selectable();
                                    ui.text(format!("后端 {}", preview.backend_url))
                                        .mono()
                                        .text_sm()
                                        .selectable();
                                    ui.text(format!("Host {}", preview.host_header))
                                        .mono()
                                        .text_sm()
                                        .selectable();
                                    if !preview.note.is_empty() {
                                        ui.text(&preview.note).text_sm().muted();
                                    }
                                });
                            }
                            Err(error) => {
                                ui.text(error).text_sm().text_color(theme.muted_foreground);
                            }
                        }
                    });
                }

                ui.separator();
                let proxy_custom = !form.proxy.connect_timeout_ms.trim().is_empty()
                    || !form.proxy.response_timeout_ms.trim().is_empty()
                    || !form.proxy.host.trim().is_empty()
                    || !form.proxy.request_headers.trim().is_empty()
                    || !form.proxy.response_headers.trim().is_empty();
                ui.collapsible("代理参数（超时、Host 与 Header）")
                    .default_open(proxy_custom)
                    .children(|ui| {
                        draw_proxy_fields(ui, &mut form.proxy, Some(&defaults.proxy));
                    });
                let health_custom = form.health.enabled.is_some()
                    || !form.health.path.trim().is_empty()
                    || !form.health.timeout_ms.trim().is_empty()
                    || form.health.custom_statuses
                    || form.health.fallback_to_root.is_some();
                ui.collapsible("健康检查覆盖")
                    .default_open(health_custom)
                    .children(|ui| {
                        draw_health_fields(ui, &mut form.health, Some(&defaults.health));
                    });

                ui.separator();
                ui.row().w_fill().items_center().gap(tokens::md()).children(|ui| {
                    if editing {
                        if ui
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

    let dismissed = ui.dialog_dismissed("project");
    if dismissed {
        app.project_form = None;
        app.project_delete_confirming = false;
    }
    if delete_request {
        ui.open_dialog("confirm_delete_project");
    }
    if ui
        .alert_dialog("confirm_delete_project", "删除这个项目？")
        .description(
            "项目的代理入口与全部环境配置会被移除，正在运行的代理路由也会更新。此操作不可撤销。",
        )
        .cancel("保留项目")
        .confirm("删除项目")
        .danger()
        .confirmed()
    {
        app.delete_project();
    }
    if cancel {
        app.project_form = None;
        app.project_delete_confirming = false;
        ui.close_dialog("project");
    } else if save {
        if let Some(form) = app.project_form.as_ref().cloned() {
            app.save_project(form);
        }
    }
}

// ---- Environment dialog ----

pub fn draw_environment_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_env_dialog {
        app.close_env_dialog = false;
        ui.close_dialog("env");
    }
    if app.env_form.is_none() {
        if ui.is_dialog_open("env") && !ui.dialog_dismissed("env") {
            ui.close_dialog("env");
        }
        return;
    }
    if !ui.is_dialog_open("env") && !ui.dialog_dismissed("env") {
        ui.open_dialog("env");
    }

    let defaults = app.settings.clone();
    let project_current = app
        .current_project()
        .map(|project| project.current.clone())
        .unwrap_or_default();
    let mut save = false;
    let mut cancel = false;
    let mut delete_request = false;
    {
        let Some(form) = app.env_form.as_mut() else {
            return;
        };
        let editing = form.editing();
        let title = if editing {
            "编辑环境"
        } else if form.seed_source.is_some() {
            "复制环境"
        } else {
            "添加环境"
        };
        let editing_current = form
            .original_name
            .as_ref()
            .is_some_and(|name| *name == project_current);
        let saving = form.saving;
        ui.dialog("env").title(title).children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                ui.row().items_center().gap(tokens::sm()).children(|ui| {
                    ui.text("所属项目").text_sm().muted();
                    ui.badge(&form.project).primary();
                });
                if let Some(error) = form.error.clone() {
                    ui.alert(error).danger().title("无法保存环境");
                }
                let fallback = environment_fallback(form.name.trim()).to_string();
                draw_icon_picker(ui, "环境图标", &mut form.icon, &fallback, saving);

                ui.field("环境名称")
                    .required()
                    .description(if editing {
                        "环境名称创建后不可修改。".to_string()
                    } else if let Some(source) = &form.seed_source {
                        format!("复制自环境「{source}」，请修改为新的环境名称；不能包含空白、/、?、#。")
                    } else {
                        "例如 dev、test、prod；不能包含空白、/、?、#。".into()
                    })
                    .children(|ui| {
                        let input = ui
                            .text_input(&mut form.name)
                            .placeholder("例如 dev")
                            .disabled(saving);
                        if editing {
                            input.read_only();
                        }
                    });
                ui.field("后端地址")
                    .required()
                    .description("支持 http/https 与路径，例如 http://localhost:3000 或 https://api.example.com；不能包含认证信息、查询参数或片段。")
                    .children(|ui| {
                        ui.text_input(&mut form.addr)
                            .placeholder("http://localhost:3000")
                            .mono()
                            .disabled(saving);
                    });
                ui.field("环境说明")
                    .description("可选，显示在环境卡片中。")
                    .children(|ui| {
                        ui.textarea(&mut form.desc)
                            .placeholder("例如：本地开发后端")
                            .multiline(2)
                            .disabled(saving);
                    });
                ui.field("HTTPS 证书")
                    .description("仅用于本地自签名证书等可信内网后端。")
                    .children(|ui| {
                        ui.switch(&mut form.insecure_skip_verify, "跳过 HTTPS 证书校验")
                            .disabled(saving);
                    });
                ui.field("切换保护")
                    .description("标记为受保护后，每次切换到此环境前都会显示后端地址并要求再次确认。")
                    .children(|ui| {
                        ui.switch(&mut form.protected, "切换前需要确认（受保护环境）")
                            .disabled(saving);
                    });

                ui.separator();
                let proxy_custom = !form.proxy.connect_timeout_ms.trim().is_empty()
                    || !form.proxy.response_timeout_ms.trim().is_empty()
                    || !form.proxy.host.trim().is_empty()
                    || !form.proxy.request_headers.trim().is_empty()
                    || !form.proxy.response_headers.trim().is_empty();
                ui.collapsible("代理参数（覆盖项目默认值）")
                    .default_open(proxy_custom)
                    .children(|ui| {
                        draw_proxy_fields(ui, &mut form.proxy, Some(&defaults.proxy));
                    });
                let health_custom = form.health.enabled.is_some()
                    || !form.health.path.trim().is_empty()
                    || !form.health.timeout_ms.trim().is_empty()
                    || form.health.custom_statuses
                    || form.health.fallback_to_root.is_some();
                ui.collapsible("健康检查覆盖")
                    .default_open(health_custom)
                    .children(|ui| {
                        draw_health_fields(ui, &mut form.health, Some(&defaults.health));
                    });

                ui.separator();
                ui.row().w_fill().items_center().gap(tokens::md()).children(|ui| {
                    if editing {
                        if editing_current {
                            ui.text("当前使用的环境不可删除").text_sm().muted();
                        } else if ui
                            .button("删除环境")
                            .icon(IconName::Trash)
                            .danger()
                            .outline()
                            .small()
                            .disabled(saving)
                            .clicked()
                        {
                            delete_request = true;
                        }
                    }
                    ui.spacer();
                    if ui.button("取消").outline().disabled(saving).clicked() {
                        cancel = true;
                    }
                    if ui
                        .button(if editing { "保存修改" } else { "保存环境" })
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

    let dismissed = ui.dialog_dismissed("env");
    if dismissed {
        app.env_form = None;
        app.env_delete_confirming = false;
    }
    if delete_request {
        ui.open_dialog("confirm_delete_env");
    }
    if ui
        .alert_dialog("confirm_delete_env", "删除这个环境？")
        .description(
            "该环境的后端地址与覆盖参数会被移除，正在使用此环境的项目可能会失效。此操作不可撤销。",
        )
        .cancel("保留环境")
        .confirm("删除环境")
        .danger()
        .confirmed()
    {
        app.delete_environment();
    }
    if cancel {
        app.env_form = None;
        app.env_delete_confirming = false;
        ui.close_dialog("env");
    } else if save {
        if let Some(form) = app.env_form.as_ref().cloned() {
            app.save_environment(form);
        }
    }
}

pub fn draw_env_card_delete_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some((project, name)) = app.pending_env_delete.clone() else {
        if ui.is_dialog_open("env_card_delete") && !ui.dialog_dismissed("env_card_delete") {
            ui.close_dialog("env_card_delete");
        }
        return;
    };
    if !ui.is_dialog_open("env_card_delete") && !ui.dialog_dismissed("env_card_delete") {
        ui.open_dialog("env_card_delete");
    }
    let confirmed = ui
        .alert_dialog(
            "env_card_delete",
            format!("删除环境「{name}」？"),
        )
        .description(format!(
            "将从项目「{project}」中移除后端环境「{name}」及其自定义代理与健康检查参数。此操作不可撤销。"
        ))
        .cancel("保留环境")
        .confirm("删除环境")
        .danger()
        .confirmed();
    if confirmed {
        app.confirm_delete_env_from_card();
    } else if ui.dialog_dismissed("env_card_delete") {
        app.cancel_delete_env_from_card();
    }
    if app.pending_env_delete.is_none() {
        ui.close_dialog("env_card_delete");
    }
}

// ---- Update dialog ----

enum UpdateAction {
    Check,
    Download,
    Install,
    Release,
    Close,
}

pub fn draw_update_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if !app.update.dialog_open {
        if ui.is_dialog_open("update") {
            ui.close_dialog("update");
        }
        return;
    }
    if !ui.is_dialog_open("update") && !ui.dialog_dismissed("update") {
        ui.open_dialog("update");
    }

    let mut action: Option<UpdateAction> = None;
    let mut auto_check_changed: Option<bool> = None;
    {
        let update = &mut app.update;
        ui.dialog("update").title("应用更新").children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                ui.row().w_fill().items_center().gap(tokens::md()).children(|ui| {
                    ui.badge(format!("当前版本 v{}", env!("CARGO_PKG_VERSION")))
                        .primary()
                        .icon(IconName::Sparkle);
                    if let Some(last) = &update.last_checked {
                        ui.text(format!("上次检查：{last}"))
                            .text_sm()
                            .muted();
                    }
                    ui.spacer();
                    let show_release_action = update
                        .status
                        .as_ref()
                        .is_none_or(|status| status.check_supported);
                    if show_release_action
                        && ui
                            .button("打开发布页")
                            .icon(IconName::ExternalLink)
                            .ghost()
                            .small()
                            .clicked()
                    {
                        action = Some(UpdateAction::Release);
                    }
                });

                let mut auto_check = update.auto_check;
                if ui
                    .switch(&mut auto_check, "自动检查更新（每 6 小时）")
                    .changed()
                {
                    auto_check_changed = Some(auto_check);
                }

                match &update.status {
                    None => {
                        ui.row().items_center().gap(tokens::md()).children(|ui| {
                            ui.spinner();
                            ui.text("正在读取更新支持状态…").muted();
                        });
                    }
                    Some(status) if !status.check_supported => {
                        ui.alert(
                            status
                                .reason
                                .unwrap_or("当前环境不支持应用内检查更新，请从发布页手动下载。"),
                        )
                        .title("当前为开发模式")
                        .warning();
                        if ui
                            .button("打开发布页")
                            .icon(IconName::ExternalLink)
                            .outline()
                            .clicked()
                        {
                            action = Some(UpdateAction::Release);
                        }
                    }
                    Some(status) => {
                        if let Some(error) = &update.error {
                            ui.alert(error).danger().title("更新操作未完成");
                        }
                        match update.phase {
                            UpdatePhase::Idle | UpdatePhase::Checking => {
                                ui.row().items_center().gap(tokens::md()).children(|ui| {
                                    ui.spinner();
                                    ui.text(if update.phase == UpdatePhase::Checking {
                                        "正在检查 GitHub Release 更新清单…"
                                    } else {
                                        "准备检查更新…"
                                    })
                                    .muted();
                                });
                                ui.row().w_fill().justify_end().gap(tokens::md()).children(|ui| {
                                    if ui
                                        .button("关闭")
                                        .outline()
                                        .clicked()
                                    {
                                        action = Some(UpdateAction::Close);
                                    }
                                });
                            }
                            UpdatePhase::Latest => {
                                ui.alert("当前已是最新正式版本。")
                                    .success()
                                    .title("已是最新版本");
                                ui.row().w_fill().justify_end().gap(tokens::md()).children(|ui| {
                                    if ui
                                        .button("重新检查")
                                        .icon(IconName::Sync)
                                        .outline()
                                        .clicked()
                                    {
                                        action = Some(UpdateAction::Check);
                                    }
                                    if ui.button("关闭").primary().clicked() {
                                        action = Some(UpdateAction::Close);
                                    }
                                });
                            }
                            UpdatePhase::Available | UpdatePhase::Error => {
                                if let Some(release) = &update.release {
                                    ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                                        ui.row().items_center().gap(tokens::md()).children(|ui| {
                                            ui.heading(format!("发现新版本 v{}", release.version));
                                            ui.badge("已签名发布").success();
                                        });
                                        if let Some(date) = &release.published_at {
                                            ui.text(format!("发布时间：{date}"))
                                                .text_sm()
                                                .muted();
                                        }
                                    });
                                    ui.scroll()
                                        .w_fill()
                                        .h(220.0)
                                        .bordered()
                                        .rounded_md()
                                        .children(|ui| {
                                            ui.container(Style::column().w_fill().p(tokens::md())).children(|ui| {
                                                let notes = release.notes.trim();
                                                if notes.is_empty() {
                                                    ui.text("此版本没有填写更新说明。").text_sm().muted();
                                                } else {
                                                    ui.text(notes)
                                                        .text_sm()
                                                        .selectable();
                                                }
                                            });
                                        });
                                    if !status.install_supported {
                                        ui.alert(
                                            status.reason.unwrap_or(
                                                "当前安装格式暂不支持应用内自动安装，请从发布页下载对应平台安装包。",
                                            ),
                                        )
                                        .warning()
                                        .title("需手动安装");
                                    }
                                    ui.row().w_fill().items_center().gap(tokens::md()).children(|ui| {
                                        if ui
                                            .button("重新检查")
                                            .icon(IconName::Sync)
                                            .ghost()
                                            .small()
                                            .clicked()
                                        {
                                            action = Some(UpdateAction::Check);
                                        }
                                        ui.spacer();
                                        if ui.button("稍后").outline().clicked() {
                                            action = Some(UpdateAction::Close);
                                        }
                                        if ui
                                            .button("下载更新")
                                            .icon(IconName::Download)
                                            .primary()
                                            .disabled(!status.install_supported)
                                            .clicked()
                                        {
                                            action = Some(UpdateAction::Download);
                                        }
                                    });
                                } else {
                                    ui.row().items_center().gap(tokens::md()).children(|ui| {
                                        ui.spinner();
                                        ui.text("尚未获取更新信息").muted();
                                    });
                                    ui.row().w_fill().justify_end().gap(tokens::md()).children(|ui| {
                                        if ui
                                            .button("检查更新")
                                            .icon(IconName::Sync)
                                            .primary()
                                            .clicked()
                                        {
                                            action = Some(UpdateAction::Check);
                                        }
                                        if ui.button("关闭").outline().clicked() {
                                            action = Some(UpdateAction::Close);
                                        }
                                    });
                                }
                            }
                            UpdatePhase::Downloading => {
                                ui.column().w_fill().gap(tokens::sm()).children(|ui| {
                                    ui.text("正在下载更新包并校验签名…").text_sm();
                                    let fraction = update
                                        .progress
                                        .total
                                        .filter(|total| *total > 0)
                                        .map(|total| {
                                            update.progress.downloaded as f64 / total as f64
                                        });
                                    ui.progress(fraction);
                                    let detail = match update.progress.total {
                                        Some(total) if total > 0 => format!(
                                            "{} / {}",
                                            format_bytes_short(update.progress.downloaded),
                                            format_bytes_short(total)
                                        ),
                                        _ => format!(
                                            "已下载 {}",
                                            format_bytes_short(update.progress.downloaded)
                                        ),
                                    };
                                    ui.text(detail).text_sm().muted().tabular_nums(true);
                                });
                            }
                            UpdatePhase::Downloaded => {
                                ui.alert(
                                    "更新包已下载并通过签名校验。安装会关闭 BackSwitch、停止托管的 Caddy 并启动新版本。",
                                )
                                .success()
                                .title("更新已就绪");
                                if update.confirm_install {
                                    ui.alert("确认立即安装并重启应用？未保存的窗口预览配置会丢失。")
                                        .warning()
                                        .title("确认安装");
                                    ui.row().w_fill().justify_end().gap(tokens::md()).children(|ui| {
                                        if ui.button("稍后安装").outline().clicked() {
                                            update.confirm_install = false;
                                        }
                                        if ui
                                            .button("确认安装并退出")
                                            .icon(IconName::Rocket)
                                            .danger()
                                            .clicked()
                                        {
                                            action = Some(UpdateAction::Install);
                                        }
                                    });
                                } else {
                                    ui.row().w_fill().justify_end().gap(tokens::md()).children(|ui| {
                                        if ui.button("稍后").outline().clicked() {
                                            action = Some(UpdateAction::Close);
                                        }
                                        if ui
                                            .button("安装更新")
                                            .icon(IconName::Rocket)
                                            .primary()
                                            .clicked()
                                        {
                                            update.confirm_install = true;
                                        }
                                    });
                                }
                            }
                            UpdatePhase::Installing => {
                                ui.row().items_center().gap(tokens::md()).children(|ui| {
                                    ui.spinner();
                                    ui.text("正在安装更新并重启应用…").muted();
                                });
                            }
                        }
                    }
                }
            });
        });
        if ui.dialog_dismissed("update") {
            update.dialog_open = false;
            update.confirm_install = false;
        }
    }
    if let Some(auto_check) = auto_check_changed {
        app.update.auto_check = auto_check;
        app.prefs.update_auto_check = auto_check;
        app.save_prefs();
    }
    match action {
        Some(UpdateAction::Check) => app.check_update(false),
        Some(UpdateAction::Download) => app.download_update(),
        Some(UpdateAction::Install) => app.install_update(),
        Some(UpdateAction::Release) => app.open_release_page(),
        Some(UpdateAction::Close) => {
            app.update.dialog_open = false;
            app.update.confirm_install = false;
            ui.close_dialog("update");
        }
        None => {}
    }
}

// ---- Protected switch dialog ----

pub fn draw_protected_switch_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    if app.close_protected_dialog {
        app.close_protected_dialog = false;
        ui.close_dialog("protected");
    }
    let Some(preview) = app.protected_switch.clone() else {
        if ui.is_dialog_open("protected") && !ui.dialog_dismissed("protected") {
            ui.close_dialog("protected");
        }
        return;
    };
    if !ui.is_dialog_open("protected") && !ui.dialog_dismissed("protected") {
        ui.open_dialog("protected");
    }
    let confirming = app.protected_confirming;
    let mut confirm = false;
    let mut cancel = false;
    ui.dialog("protected")
        .title("确认切换受保护环境")
        .children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                ui.alert("目标环境已被标记为受保护，切换前请再次核对后端地址。")
                    .warning()
                    .title("受保护环境");
                ui.card()
                    .p(tokens::lg())
                    .gap(tokens::md())
                    .w_fill()
                    .children(|ui| {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(tokens::md())
                            .children(|ui| {
                                ui.text("项目").text_sm().muted();
                                ui.text(&preview.project).font_medium();
                                ui.spacer();
                                ui.badge(&preview.to).primary().icon(IconName::ShieldCheck);
                            });
                        ui.row().items_center().gap(tokens::sm()).children(|ui| {
                            ui.badge(if preview.from.is_empty() {
                                "未选择"
                            } else {
                                preview.from.as_str()
                            });
                            ui.icon(IconName::ArrowRight).size(14.0);
                            ui.badge(&preview.to).primary();
                        });
                        ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                            ui.text("后端地址").text_sm().muted();
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .p(tokens::md())
                                    .bg(ui.theme().muted)
                                    .rounded(ui.theme().radius),
                            )
                            .children(|ui| {
                                ui.text(&preview.addr)
                                    .mono()
                                    .text_sm()
                                    .selectable()
                                    .w_fill();
                                super::copy_button(ui, &preview.addr, "复制受保护环境地址");
                            });
                        });
                    });
                ui.row()
                    .w_fill()
                    .justify_end()
                    .gap(tokens::md())
                    .children(|ui| {
                        if ui.button("取消").outline().disabled(confirming).clicked() {
                            cancel = true;
                        }
                        if ui
                            .button("确认切换")
                            .icon(IconName::ShieldCheck)
                            .primary()
                            .loading(confirming)
                            .disabled(confirming)
                            .clicked()
                        {
                            confirm = true;
                        }
                    });
            });
        });
    if ui.dialog_dismissed("protected") {
        app.cancel_protected_switch();
    } else if confirm {
        app.confirm_protected_switch();
    } else if cancel {
        app.cancel_protected_switch();
    }
}

// ---- External write dialog ----

pub fn draw_external_write_dialog(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    let Some(state) = app.external_write.as_ref() else {
        if ui.is_dialog_open("external_write") && !ui.dialog_dismissed("external_write") {
            ui.close_dialog("external_write");
        }
        return;
    };
    let preview = state.preview.clone();
    let confirming = state.confirming;
    if !ui.is_dialog_open("external_write") && !confirming && !ui.dialog_dismissed("external_write")
    {
        ui.open_dialog("external_write");
    }
    let mut confirm = false;
    let mut cancel = false;
    ui.dialog("external_write")
        .title("确认写入外部 Caddy 配置")
        .children(|ui| {
            ui.column().w_fill().gap(tokens::lg()).children(|ui| {
                ui.alert(
                    "检测到运行中的 Caddy 配置与 BackSwitch 保存的配置不一致，通常是因为配置被外部修改或启动了其他 Caddy 实例。继续写入会覆盖管理接口中的外部改动，操作前会验证目标与配置快照。",
                )
                .warning()
                .title("外部配置保护");
                ui.card().p(tokens::lg()).gap(tokens::md()).w_fill().children(|ui| {
                    ui.row().w_fill().items_center().gap(tokens::md()).children(|ui| {
                        ui.text("待执行操作").text_sm().muted();
                        ui.text(&preview.operation).font_medium();
                        ui.spacer();
                        ui.badge(format!("涉及 {} 个项目", preview.projects));
                    });
                    ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                        ui.text("管理目标").text_sm().muted();
                        ui.text(&preview.target).mono().text_sm().selectable();
                    });
                    ui.row().w_fill().items_center().gap(tokens::md()).children(|ui| {
                        ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                            ui.text("当前管理地址").text_sm().muted();
                            ui.text(&preview.current_admin).mono().text_sm().selectable();
                        });
                        ui.icon(IconName::ArrowRight).size(16.0);
                        ui.column().w_fill().gap(tokens::xs()).children(|ui| {
                            ui.text("写入后管理地址").text_sm().muted();
                            ui.text(&preview.next_admin).mono().text_sm().selectable();
                        });
                    });
                });
                ui.row().w_fill().justify_end().gap(tokens::md()).children(|ui| {
                    if ui
                        .button("取消")
                        .outline()
                        .disabled(confirming)
                        .clicked()
                    {
                        cancel = true;
                    }
                    if ui
                        .button("确认写入")
                        .icon(IconName::ShieldCheck)
                        .primary()
                        .loading(confirming)
                        .disabled(confirming)
                        .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        });
    if ui.dialog_dismissed("external_write") {
        app.cancel_external_write();
    } else if confirm {
        app.confirm_external_write();
    } else if cancel {
        app.cancel_external_write();
    }
}
