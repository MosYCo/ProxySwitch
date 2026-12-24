// Packaged Windows builds use the GUI subsystem so launching BackSwitch does not
// create a console window that also terminates the app when closed.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use anyhow::Context;
use backswitch::app::DesktopApp;
use backswitch::events::EventHub;
use backswitch::paths::Paths;
use backswitch::state::AppState;
use backswitch::ui::tokens;
use cpui::Options;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("无法初始化异步运行时")?;

    let events = EventHub::new();
    let events_rx = events.subscribe();
    let paths = Paths::platform();

    let (state, start_hidden) = runtime.block_on(async {
        let state = AppState::create(paths, events.clone())
            .map_err(|error| error.context("无法初始化 BackSwitch 状态"))?;
        let start_hidden = state
            .store
            .read()
            .await
            .get_config()
            .settings
            .startup
            .start_hidden;
        state.start_background_tasks();
        Ok::<_, anyhow::Error>((state, start_hidden))
    })?;

    let exit_state = state.clone();
    let app = DesktopApp::new(state, runtime.handle().clone(), events, events_rx);
    let appearance = app.appearance();
    let style = app.ui_style();
    tokens::configure(&style);
    let mut options = Options::new(backswitch::paths::PRODUCT_NAME)
        .size(1200, 800)
        .min_size(900, 600)
        .app_id(backswitch::paths::APP_ID)
        .appearance(appearance)
        .themes(style.light_theme(), style.dark_theme())
        .locale(cpui::Locale::zh_cn())
        .visible(!start_hidden);
    if let Some(font) = style.font_spec() {
        options = options.font(font);
    }
    if let Some(font) = style.mono_font_spec() {
        options = options.mono_font(font);
    }
    if let Ok(icon) = cpui::Bitmap::from_png(include_bytes!("../assets/icons/128x128.png")) {
        options = options.icon(icon);
    }

    let result = cpui::run(options, app);
    runtime.block_on(async {
        let running = exit_state.caddy_manager.read().await.is_running();
        if running {
            exit_state.shutdown().await;
        } else {
            exit_state.logger.flush();
        }
    });
    result.map_err(|error| anyhow::anyhow!("界面运行失败：{error}"))
}
