//! OpenRemote: a Termius-style client for SSH, SFTP, RDP and VNC that works
//! fully offline. Hosts, logins and keys live in an encrypted vault on this
//! device; connections leave from this machine.

// A window app: no console window next to it on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai;
mod app;
mod desktop;
mod ds;
mod quick;
mod secrets;
mod state;
mod terminal;
mod touch_pointer;
mod x11_touch;
mod ui;
mod views;

use gpui_kit::*;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let settings = state::Settings::load();
    // "openremote mcp": the stdio bridge AI apps start (Claude Desktop…).
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        let url = format!("http://127.0.0.1:{}{}", settings.ai.mcp_port, or_ai::mcp_server::PATH);
        let token = secrets::load(ai::MCP_TOKEN).unwrap_or_default();
        if let Err(e) = or_remote::runtime().block_on(or_ai::mcp_server::bridge(&url, &token)) {
            eprintln!("openremote mcp: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let vault_path = state::config_dir().join("vault.orvault");

    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        let dark = settings.is_dark(cx);
        ds::apply_theme(dark, None, cx);
        let model = cx.new(|_| state::VaultModel { revision: 0 });
        cx.set_global(state::AppState { vault: std::sync::Arc::new(or_vault::Vault::new(vault_path)), settings, model });
        ds::apply_code_theme(cx);
        views::editor::register_languages();
        app::bind_keys(cx);
        ai::init(cx);

        // OPENREMOTE_WINDOW=1440x900 sets the first size (UI checks).
        let (w, h) = std::env::var("OPENREMOTE_WINDOW").ok().and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))).unwrap_or((1280., 800.));
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // Small enough for the compact (phone) layout below 768px.
            window_min_size: Some(size(px(360.), px(480.))),
            titlebar: Some(TitlebarOptions { title: Some("OpenRemote".into()), ..Default::default() }),
            app_id: Some("openremote".into()),
            // X11 shows it in the taskbar and Alt+Tab (Wayland finds the icon
            // through the app id's openremote.desktop; Windows in the .exe).
            icon: image::load_from_memory_with_format(include_bytes!("../../../assets/appicon-256.png"), image::ImageFormat::Png).ok().map(|i| std::sync::Arc::new(i.to_rgba8())),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| app::OpenRemote::new(window, cx))).expect("window");
        cx.on_app_quit(|cx| {
            let v = state::vault(cx);
            async move {
                let _ = v.flush();
            }
        })
        .detach();
        cx.activate(true);
    });
}
