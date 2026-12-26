pub mod dev_dialogs;
pub mod dev_docker_dialogs;
pub mod dev_scan_dialogs;
pub mod dev_services;
pub mod dev_workspace_dialogs;
pub mod dialogs;
pub mod forms;
pub mod logs_view;
pub mod overview;
pub mod project;
pub mod settings_view;
pub mod sidebar;
pub mod tokens;

use crate::app::DesktopApp;
use crate::domain::{resolve_entity_icon, EntityVisual};
use cpui::{IconName, Style, Tone, Ui};

pub fn draw(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    ui.row().fill().children(|ui| {
        sidebar::draw(app, ui);
        ui.vertical_separator();
        ui.column().w_fill().h_fill().children(|ui| {
            sidebar::draw_header(app, ui);
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .h_fill()
                    .p(tokens::xxxl())
                    .gap(tokens::xxl())
                    .children(|ui| {
                        match app.view {
                            crate::app::View::Overview => overview::draw(app, ui),
                            crate::app::View::DevServices => dev_services::draw(app, ui),
                            crate::app::View::Project => project::draw(app, ui),
                            crate::app::View::Logs => logs_view::draw(app, ui),
                        }
                        ui.spacer();
                        ui.row().w_fill().justify_between().children(|ui| {
                            ui.text("每一条线路，都清晰可见。").text_sm().muted();
                            ui.text("Powered by Caddy").text_sm().muted();
                        });
                    });
            });
        });
    });
    dialogs::draw_project_dialog(app, ui);
    dialogs::draw_environment_dialog(app, ui);
    dialogs::draw_env_card_delete_dialog(app, ui);
    dialogs::draw_update_dialog(app, ui);
    settings_view::draw(app, ui);
    dialogs::draw_protected_switch_dialog(app, ui);
    dialogs::draw_external_write_dialog(app, ui);
    dev_dialogs::draw(app, ui);
    dev_docker_dialogs::draw(app, ui);
    dev_scan_dialogs::draw(app, ui);
    dev_workspace_dialogs::draw(app, ui);
    emit_toasts(app, ui);
}

fn emit_toasts(app: &mut DesktopApp, ui: &mut Ui<'_>) {
    for message in app.pending_toasts.drain(..) {
        let mut toast = ui.toast(&message.title).tone(message.tone);
        if let Some(description) = message.description {
            toast = toast.description(description);
        }
    }
}

pub fn entity_visual(ui: &mut Ui<'_>, visual: &EntityVisual, size: f32) {
    if let Some(emoji) = &visual.emoji {
        ui.text(emoji).text_size(size + 2.0);
    } else {
        ui.icon(visual.icon).size(size);
    }
}

pub fn icon_tile(ui: &mut Ui<'_>, visual: &EntityVisual, tile: f32, icon_size: f32, tone: Tone) {
    let theme = ui.theme();
    let background = match tone {
        Tone::Accent => theme.accent.alpha(0.12),
        Tone::Success => theme.success.alpha(0.14),
        Tone::Warning => theme.warning.alpha(0.16),
        Tone::Danger => theme.danger.alpha(0.14),
        Tone::Neutral => theme.muted,
    };
    ui.container(
        Style::row()
            .w(tile)
            .h(tile)
            .justify_center()
            .items_center()
            .rounded(theme.radius)
            .bg(background),
    )
    .children(|ui| entity_visual(ui, visual, icon_size));
}

pub fn icon_for_project(project: &crate::model::Project) -> EntityVisual {
    resolve_entity_icon(project.icon.as_deref(), "folder")
}

pub fn stat_card(
    ui: &mut Ui<'_>,
    label: &str,
    value: String,
    suffix: Option<&str>,
    hint: &str,
    icon: IconName,
    tone: Tone,
) {
    let theme = ui.theme();
    let tile_bg = match tone {
        Tone::Accent => theme.accent.alpha(0.12),
        Tone::Success => theme.success.alpha(0.14),
        Tone::Warning => theme.warning.alpha(0.16),
        Tone::Danger => theme.danger.alpha(0.14),
        Tone::Neutral => theme.muted,
    };
    let tile_fg = match tone {
        Tone::Accent => theme.accent,
        Tone::Success => theme.success,
        Tone::Warning => theme.warning,
        Tone::Danger => theme.danger,
        Tone::Neutral => theme.muted_foreground,
    };
    ui.card()
        .p(tokens::xl())
        .gap(tokens::sm())
        .w_fill()
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .justify_between()
                .children(|ui| {
                    ui.text(label).text_sm().muted();
                    ui.container(
                        Style::row()
                            .w(28.0)
                            .h(28.0)
                            .justify_center()
                            .items_center()
                            .rounded(theme.radius)
                            .bg(tile_bg),
                    )
                    .children(|ui| {
                        ui.icon(icon).size(15.0).text_color(tile_fg);
                    });
                });
            ui.row().items_end().gap(tokens::sm()).children(|ui| {
                ui.text(value)
                    .text_size(tokens::STAT_VALUE_SIZE)
                    .font_semibold()
                    .tabular_nums(true);
                if let Some(suffix) = suffix {
                    ui.text(suffix).text_sm().muted();
                }
            });
            ui.text(hint).text_sm().muted().truncate();
        });
}

pub fn copy_button(ui: &mut Ui<'_>, text: &str, label: &str) -> bool {
    let clicked = ui
        .button("")
        .icon(IconName::Copy)
        .icon_only()
        .ghost()
        .small()
        .tooltip(label)
        .aria_label(label)
        .clicked();
    if clicked {
        ui.copy_text(text);
    }
    clicked
}

pub fn page_header(ui: &mut Ui<'_>, title: &str, subtitle: &str) {
    ui.column().gap(tokens::xs()).children(|ui| {
        ui.title(title);
        ui.text(subtitle).text_sm().muted();
    });
}

pub fn section_heading(ui: &mut Ui<'_>, title: &str, hint: Option<&str>) {
    ui.column().gap(tokens::xs()).children(|ui| {
        ui.heading(title);
        if let Some(hint) = hint {
            ui.text(hint).text_sm().muted();
        }
    });
}
