//! What the whole app shares: the vault, the settings, and an entity that
//! tells views when the vault changed.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use or_remote::dial::{AppProxy, ProxyConfig};
use or_vault::{Data, Result as VResult, Vault};
use serde::{Deserialize, Serialize};

/// The app's own folder (settings, vault).
pub fn config_dir() -> PathBuf {
    if let Ok(d) = std::env::var("OPENREMOTE_HOME") {
        return PathBuf::from(d);
    }
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("OpenRemote")
}

/// Settings kept between runs. Never holds passwords (the manual proxy's
/// password is in the vault-independent OS keychain, see `secrets`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    /// "dark", "light" or "system".
    pub theme: String,
    /// Ask before closing a tab whose session is connected.
    pub confirm_close_tab: bool,
    pub sftp_show_hidden: bool,
    pub cursor_blink: bool,
    /// Lines kept above the screen.
    pub scrollback: u32,
    /// Ctrl+C copies a selection and Ctrl+V pastes.
    pub ctrl_copy_paste: bool,
    /// "menu" or "paste" (copy a selection, else paste).
    pub right_click: String,
    pub middle_click_paste: bool,
    /// Hosts the app proxy is not used for.
    pub proxy_bypass: String,
    /// The app proxy is used for hosts too (else only for AI services).
    pub proxy_hosts: bool,
    pub font_size: f32,
    pub font_family: String,
    pub scheme: String,
    pub copy_on_select: bool,
    /// block | bar | underline
    pub cursor_style: String,
    /// Ask before pasting several lines into a terminal.
    pub confirm_multiline_paste: bool,
    /// none | system | manual
    pub proxy_mode: String,
    pub proxy_kind: or_vault::ProxyKind,
    pub proxy_address: String,
    pub proxy_port: u16,
    pub proxy_username: String,
    pub ai: AiSettings,
    /// The hosts page: "grid" or "list".
    pub host_view: String,
    /// The code editor: long lines wrapped, and the explorer's width.
    pub editor_wrap: bool,
    pub editor_explorer_width: f32,
}

/// The AI assistant and the MCP server. API keys and tokens are not here
/// but in the keychain (see `secrets::store`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    /// Commands that only read run without asking.
    pub read_only_auto: bool,
    /// More commands counted as read-only.
    pub read_only_extra: Vec<String>,
    /// AI may not use RDP/VNC desktops.
    pub no_desktop: bool,
    /// The local MCP server for AI apps.
    pub mcp: bool,
    pub mcp_port: u16,
    pub providers: Vec<or_ai::Provider>,
    pub default_provider: String,
    /// Other MCP servers whose tools the assistant may use.
    pub servers: Vec<or_ai::mcp_client::ServerConfig>,
}

pub const MCP_DEFAULT_PORT: u16 = 47321;

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            read_only_auto: true,
            read_only_extra: Vec::new(),
            no_desktop: false,
            mcp: false,
            mcp_port: MCP_DEFAULT_PORT,
            providers: Vec::new(),
            default_provider: String::new(),
            servers: Vec::new(),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dark: true,
            theme: "dark".into(),
            confirm_close_tab: true,
            sftp_show_hidden: false,
            cursor_blink: true,
            scrollback: 10_000,
            ctrl_copy_paste: !cfg!(target_os = "macos"),
            right_click: "menu".into(),
            middle_click_paste: cfg!(target_os = "linux"),
            proxy_bypass: String::new(),
            proxy_hosts: false,
            font_size: 14.0,
            font_family: default_mono().into(),
            scheme: "openremote".into(),
            copy_on_select: false,
            cursor_style: "block".into(),
            confirm_multiline_paste: true,
            proxy_mode: "none".into(),
            // MyRemote's app proxy starts as HTTP on 3128 (host proxies: SOCKS5 on 1080).
            proxy_kind: or_vault::ProxyKind::Http,
            proxy_address: String::new(),
            proxy_port: 3128,
            proxy_username: String::new(),
            ai: AiSettings::default(),
            host_view: "grid".into(),
            editor_wrap: false,
            editor_explorer_width: 260.,
        }
    }
}

pub fn default_mono() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

impl Settings {
    /// Whether the dark theme applies (following the system for "system").
    pub fn is_dark(&self, cx: &App) -> bool {
        match self.theme.as_str() {
            "light" => false,
            "system" => matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
            _ => true,
        }
    }

    fn path() -> PathBuf {
        config_dir().join("settings.json")
    }

    pub fn load() -> Settings {
        std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(config_dir());
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(Self::path(), b);
        }
    }

    pub fn app_proxy(&self) -> AppProxy {
        match self.proxy_mode.as_str() {
            "system" => AppProxy::System,
            "manual" if !self.proxy_address.is_empty() => AppProxy::Manual(ProxyConfig {
                kind: self.proxy_kind,
                address: self.proxy_address.clone(),
                port: self.proxy_port,
                username: self.proxy_username.clone(),
                password: crate::secrets::load("proxy.password").unwrap_or_default(),
            }),
            _ => AppProxy::None,
        }
    }

    /// The same proxy for the AI's HTTP requests.
    pub fn ai_proxy(&self) -> or_ai::Proxy {
        match self.app_proxy() {
            AppProxy::None => or_ai::Proxy::None,
            AppProxy::System => or_ai::Proxy::System,
            AppProxy::Manual(p) => {
                let scheme = match p.kind {
                    or_vault::ProxyKind::Socks5 => "socks5h",
                    or_vault::ProxyKind::Socks4 => "socks4a",
                    or_vault::ProxyKind::Http => "http",
                };
                let auth = if p.username.is_empty() { String::new() } else { format!("{}:{}@", enc(&p.username), enc(&p.password)) };
                or_ai::Proxy::Url(format!("{scheme}://{auth}{}:{}", p.address, p.port))
            }
        }
    }
}

/// Percent-encodes a proxy username or password for a URL.
fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The app's global state.
pub struct AppState {
    pub vault: Arc<Vault>,
    pub settings: Settings,
    /// Notifies observers when the vault's items change.
    pub model: Entity<VaultModel>,
}

impl Global for AppState {}

/// Views observe this entity to redraw after vault changes.
pub struct VaultModel {
    pub revision: u64,
}

pub fn state(cx: &App) -> &AppState {
    cx.global::<AppState>()
}

pub fn vault(cx: &App) -> Arc<Vault> {
    cx.global::<AppState>().vault.clone()
}

pub fn settings(cx: &App) -> &Settings {
    &cx.global::<AppState>().settings
}

/// Reads the open vault (an empty view when it is locked).
pub fn read<T: Default>(cx: &App, f: impl FnOnce(&Data) -> T) -> T {
    vault(cx).read(f).unwrap_or_default()
}

/// Changes the vault and tells the views.
pub fn update<T>(cx: &mut App, f: impl FnOnce(&mut Data) -> VResult<T>) -> VResult<T> {
    let out = vault(cx).update(f)?;
    changed(cx);
    Ok(out)
}

/// Tells the views the vault changed (also after history notes).
pub fn changed(cx: &mut App) {
    let model = cx.global::<AppState>().model.clone();
    model.update(cx, |m, cx| {
        m.revision += 1;
        cx.notify();
    });
}

pub fn set_settings(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    let s = &mut cx.global_mut::<AppState>().settings;
    f(s);
    s.save();
    or_ai::set_proxy(s.ai_proxy());
    changed(cx);
}

/// The context connections use: the app proxy, and learning host keys into
/// the vault.
pub fn remote_context(cx: &App) -> or_remote::ssh::Context {
    let v = vault(cx);
    or_remote::ssh::Context {
        app_proxy: if settings(cx).proxy_hosts { settings(cx).app_proxy() } else { AppProxy::None },
        no_proxy: settings(cx).proxy_bypass.split([',', ' ']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        learn_key: Arc::new(move |host, blob| v.update(|d| or_vault::learn_key(d, host, blob)).map_err(|e| e.to_string())),
    }
}
