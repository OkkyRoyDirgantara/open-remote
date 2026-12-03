//! The AI tab of the settings (as in MyRemote): model providers (API keys
//! in the keychain), what AI may do without asking, other MCP servers the
//! assistant may use, and the local MCP server for AI apps.

use crate::ds::TwText as _;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_ai::mcp_client::ServerConfig;
use or_ai::{Provider, ProviderKind};

use super::{McpStatus, hub, provider_secret, server_secret};
use crate::ds::{self, BtnSize, Variant, c, tw};
use crate::{secrets, state, ui};

#[derive(Clone, Copy, PartialEq)]
enum Client {
    ClaudeCode,
    ClaudeDesktop,
    Cursor,
    VsCode,
}

impl Client {
    fn hint(self) -> &'static str {
        match self {
            Client::ClaudeCode => "Jalankan di terminal.",
            Client::ClaudeDesktop => "Tambahkan ke claude_desktop_config.json. Token dibaca dari keychain komputer ini.",
            Client::Cursor => "Tambahkan ke ~/.cursor/mcp.json.",
            Client::VsCode => "Tambahkan ke .vscode/mcp.json.",
        }
    }

    fn snippet(self, url: &str, token: &str) -> String {
        let auth = format!("Bearer {token}");
        match self {
            Client::ClaudeCode => format!("claude mcp add --transport http openremote {url} --header \"Authorization: {auth}\""),
            Client::ClaudeDesktop => {
                let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "openremote".into());
                serde_json::to_string_pretty(&serde_json::json!({"mcpServers": {"openremote": {"command": exe, "args": ["mcp"]}}})).unwrap_or_default()
            }
            Client::Cursor => serde_json::to_string_pretty(&serde_json::json!({"mcpServers": {"openremote": {"url": url, "headers": {"Authorization": auth}}}})).unwrap_or_default(),
            Client::VsCode => serde_json::to_string_pretty(&serde_json::json!({"servers": {"openremote": {"type": "http", "url": url, "headers": {"Authorization": auth}}}})).unwrap_or_default(),
        }
    }
}

pub struct AiSettingsView {
    /// The provider being added ("") or changed.
    editing: Option<String>,
    kind: ProviderKind,
    p_name: Entity<InputState>,
    p_url: Entity<InputState>,
    p_model: Entity<InputState>,
    p_key: Entity<InputState>,
    p_vision: bool,
    p_error: Option<String>,
    has_key: HashMap<String, bool>,
    read_only_auto: bool,
    no_desktop: bool,
    /// The built-in read-only commands are shown (a closed <details> in MyRemote).
    builtin_open: bool,
    extra: Entity<TextareaState>,
    mcp_on: bool,
    port: Entity<InputState>,
    token: Option<String>,
    client: Client,
    /// The MCP server being added ("") or changed.
    s_editing: Option<String>,
    s_name: Entity<InputState>,
    s_command: Entity<InputState>,
    s_args: Entity<TextareaState>,
    s_url: Entity<InputState>,
    s_token: Entity<InputState>,
    s_stdio: bool,
    s_trusted: bool,
    s_error: Option<String>,
    s_has_token: HashMap<String, bool>,
    tested: HashMap<String, Result<usize, String>>,
}

impl AiSettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ai = state::settings(cx).ai.clone();
        let inp = |ph: &str, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).masked(masked))
        };
        let h = hub(cx);
        cx.observe(&h, |_, _, cx| cx.notify()).detach();
        let extra_value = ai.read_only_extra.join("\n");
        let mut this = AiSettingsView {
            editing: None,
            kind: ProviderKind::Anthropic,
            p_name: inp("", false, window, cx),
            p_url: inp("", false, window, cx),
            p_model: inp("mis. claude-opus-5-5", false, window, cx),
            p_key: inp("", true, window, cx),
            p_vision: true,
            p_error: None,
            has_key: HashMap::new(),
            read_only_auto: ai.read_only_auto,
            no_desktop: ai.no_desktop,
            builtin_open: false,
            extra: cx.new(|cx| TextareaState::new(window, cx).rows(3).placeholder("nginx -T").default_value(extra_value)),
            mcp_on: ai.mcp,
            port: cx.new(|cx| InputState::new(window, cx).default_value(ai.mcp_port.to_string())),
            token: None,
            client: Client::ClaudeCode,
            s_editing: None,
            s_name: inp("", false, window, cx),
            s_command: inp("npx", false, window, cx),
            s_args: cx.new(|cx| TextareaState::new(window, cx).rows(3)),
            s_url: inp("https://mcp.example.com/mcp", false, window, cx),
            s_token: inp("Opsional", true, window, cx),
            s_stdio: false,
            s_trusted: false,
            s_error: None,
            s_has_token: HashMap::new(),
            tested: HashMap::new(),
        };
        this.reload_secrets(cx);
        this
    }

    fn reload_secrets(&mut self, cx: &App) {
        let ai = &state::settings(cx).ai;
        self.has_key = ai.providers.iter().map(|p| (p.id.clone(), secrets::load(&provider_secret(&p.id)).is_some())).collect();
        self.s_has_token = ai.servers.iter().map(|s| (s.id.clone(), secrets::load(&server_secret(&s.id)).is_some())).collect();
    }

    // --- providers ------------------------------------------------------------------------

    fn edit_provider(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let p = id.as_ref().and_then(|id| state::settings(cx).ai.providers.iter().find(|p| &p.id == id).cloned());
        let kind = p.as_ref().map_or(ProviderKind::Anthropic, |p| p.kind);
        self.kind = kind;
        self.p_vision = p.as_ref().map_or(kind.vision_by_default(), |p| p.vision);
        self.p_error = None;
        let (name, url, model) = match &p {
            Some(p) => (p.name.clone(), p.base_url.clone(), p.model.clone()),
            None => (String::new(), String::new(), kind.default_model().to_string()),
        };
        let has_key = id.as_ref().is_some_and(|id| self.has_key.get(id).copied().unwrap_or(false));
        self.p_name.update(cx, |i, cx| {
            i.set_value(name, window, cx);
            i.set_placeholder(kind.label(), window, cx);
        });
        self.p_url.update(cx, |i, cx| {
            i.set_value(url, window, cx);
            i.set_placeholder(kind.default_base_url(), window, cx);
        });
        self.p_model.update(cx, |i, cx| i.set_value(model, window, cx));
        self.p_key.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.set_placeholder(if has_key { "Kosongkan bila tidak diubah" } else if kind.needs_key() { "" } else { "Tidak perlu untuk server lokal" }, window, cx);
        });
        self.editing = Some(id.unwrap_or_default());
        cx.notify();
    }

    fn set_kind(&mut self, kind: ProviderKind, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = kind;
        self.p_vision = kind.vision_by_default();
        self.p_name.update(cx, |i, cx| i.set_placeholder(kind.label(), window, cx));
        self.p_url.update(cx, |i, cx| i.set_placeholder(kind.default_base_url(), window, cx));
        self.p_model.update(cx, |i, cx| i.set_value(kind.default_model(), window, cx));
        cx.notify();
    }

    fn draft(&self, cx: &App) -> Provider {
        let v = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let id = self.editing.clone().filter(|i| !i.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let name = v(&self.p_name);
        let url = v(&self.p_url);
        Provider {
            id,
            kind: self.kind,
            name: if name.is_empty() { self.kind.label().into() } else { name },
            base_url: if url.is_empty() { self.kind.default_base_url().into() } else { url },
            model: v(&self.p_model),
            vision: self.p_vision,
        }
    }

    /// "Tes": lists the provider's models, which also checks the key.
    fn test_provider(&mut self, p: Provider, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let name = p.name.clone();
        let rx = or_remote::spawn(async move { or_ai::list_models(&p, &key).await.map_err(|e| format!("{e:#}")) });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = this.update_in(cx, |_, window, cx| match res {
                Ok(m) => ui::notify_ok(window, cx, format!("{name} terhubung, {} model tersedia", m.len())),
                Err(e) => ui::notify_error(window, cx, e),
            });
        })
        .detach();
    }

    fn save_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.draft(cx);
        if !p.base_url.starts_with("http://") && !p.base_url.starts_with("https://") {
            self.p_error = Some("Alamat harus diawali http:// atau https://".into());
            return cx.notify();
        }
        let key = self.p_key.read(cx).value().trim().to_string();
        if !key.is_empty()
            && let Err(e) = secrets::store(&provider_secret(&p.id), &key)
        {
            self.p_error = Some(format!("API key tidak dapat disimpan: {e}"));
            return cx.notify();
        }
        state::set_settings(cx, |s| {
            match s.ai.providers.iter_mut().find(|x| x.id == p.id) {
                Some(x) => *x = p.clone(),
                None => s.ai.providers.push(p.clone()),
            }
            if s.ai.default_provider.is_empty() || !s.ai.providers.iter().any(|x| x.id == s.ai.default_provider) {
                s.ai.default_provider = p.id.clone();
            }
        });
        self.editing = None;
        self.p_key.update(cx, |i, cx| i.set_value("", window, cx));
        self.reload_secrets(cx);
        cx.notify();
    }

    fn delete_provider(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let name = state::settings(cx).ai.providers.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
        ui::confirm(window, cx, format!("Hapus {name}?"), "API key-nya juga dihapus dari keychain.", "Hapus", move |_, cx| {
            secrets::remove(&provider_secret(&id));
            let id = id.clone();
            state::set_settings(cx, |s| {
                s.ai.providers.retain(|p| p.id != id);
                if s.ai.default_provider == id {
                    s.ai.default_provider = s.ai.providers.first().map(|p| p.id.clone()).unwrap_or_default();
                }
            });
            let _ = view.update(cx, |v, cx| {
                v.reload_secrets(cx);
                cx.notify();
            });
        });
    }

    fn render_providers(&self, cx: &mut Context<Self>) -> AnyElement {
        let ai = state::settings(cx).ai.clone();
        let n = ai.providers.len();
        let rows: Vec<AnyElement> = ai
            .providers
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (id, id2, id3, id4) = (p.id.clone(), p.id.clone(), p.id.clone(), p.id.clone());
                let is_default = ai.default_provider == p.id;
                let has_key = self.has_key.get(&p.id).copied().unwrap_or(false);
                let mut detail = p.kind.label().to_string();
                if !p.model.is_empty() {
                    detail += &format!(", {}", p.model);
                }
                if !p.base_url.is_empty() && p.base_url != p.kind.default_base_url() {
                    detail += &format!(", {}", p.base_url);
                }
                if !has_key && p.kind.needs_key() {
                    detail += ", belum ada API key";
                }
                let p2 = p.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .py_2p5()
                    .when(i + 1 < n, |d| d.border_b_1().border_color(ds::border(cx)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().flex().items_center().gap_2().tw_sm().font_weight(FontWeight::MEDIUM).child(p.name.clone()).when(is_default, |d| d.child(ds::badge("Utama", ds::BadgeColor::Zinc, cx))))
                            .child(div().truncate().tw_xs().text_color(c(tw::Z500)).child(detail)),
                    )
                    .when(!is_default, |d| {
                        d.child(ds::button(SharedString::from(format!("pdef-{id}")), Variant::Ghost, BtnSize::Sm, cx).child("Jadikan utama").on_click(move |_, _, cx| {
                            let id = id.clone();
                            state::set_settings(cx, |s| s.ai.default_provider = id);
                        }))
                    })
                    .child(ds::button(SharedString::from(format!("ptest-{id2}")), Variant::Ghost, BtnSize::Sm, cx).child("Tes").on_click(cx.listener(move |this, _, w, cx| {
                        let key = secrets::load(&provider_secret(&p2.id)).unwrap_or_default();
                        this.test_provider(p2.clone(), key, w, cx)
                    })))
                    .child(ds::button(SharedString::from(format!("pedit-{id3}")), Variant::Ghost, BtnSize::Sm, cx).child("Edit").on_click(cx.listener(move |this, _, w, cx| this.edit_provider(Some(id3.clone()), w, cx))))
                    .child(ds::button(SharedString::from(format!("pdel-{id4}")), Variant::Ghost, BtnSize::Sm, cx).text_color(c(tw::ROSE600)).child("Hapus").on_click(cx.listener(move |this, _, w, cx| this.delete_provider(id4.clone(), w, cx))))
                    .into_any_element()
            })
            .collect();
        ds::card(cx)
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().font_weight(FontWeight::MEDIUM).child("Provider AI"))
                    .child(ds::button("padd", Variant::Secondary, BtnSize::Sm, cx).child(ds::icon("plus").size_4()).child("Tambah").on_click(cx.listener(|this, _, w, cx| this.edit_provider(None, w, cx)))),
            )
            .when(rows.is_empty(), |d| d.child(div().tw_sm().text_color(c(tw::Z500)).child("Tambahkan provider untuk memakai asisten. API key disimpan di keychain komputer ini.")))
            .when(!rows.is_empty(), |d| d.child(div().children(rows)))
            .into_any_element()
    }

    fn render_provider_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editing = self.editing.clone()?;
        let weak = cx.entity().downgrade();
        let kinds: Vec<(SharedString, ProviderKind)> = ProviderKind::ALL.iter().map(|k| (SharedString::from(k.label()), *k)).collect();
        let vision = self.p_vision;
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(ds::labeled("Jenis", false, ui::picker("pkind", self.kind.label(), kinds, Some(self.kind), weak.clone(), |this: &mut AiSettingsView, k, w, cx| this.set_kind(k, w, cx)), None, None, cx))
            .child(ds::labeled("Nama", false, ds::input(&self.p_name), None, None, cx))
            .child(ds::labeled("Alamat API", false, ds::input(&self.p_url).font_family(ds::mono_font()), None, None, cx))
            .child(ds::labeled("API key", false, crate::ds::secret_input(&self.p_key, cx), None, None, cx))
            .child(ds::labeled("Model", false, ds::input(&self.p_model).font_family(ds::mono_font()), None, None, cx))
            .child(ds::toggle_row("pvision", "Model bisa membaca gambar (screenshot desktop RDP/VNC)", None, vision, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.p_vision = !vision;
                cx.notify();
            })))
            .when_some(self.p_error.clone(), |d, e| d.child(div().tw_sm().text_color(c(tw::ROSE600)).child(e)));
        let footer = div()
            .flex()
            .gap_2()
            .child(ds::button("p-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                this.editing = None;
                cx.notify();
            })))
            .child(ds::button("p-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| this.save_provider(w, cx))))
            .into_any_element();
        let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.editing = None;
                cx.notify();
            });
        });
        Some(ds::modal("provider", if editing.is_empty() { "Provider baru" } else { "Edit provider" }, None, 384., body, Some(footer), close, window, cx).into_any_element())
    }

    // --- permissions -----------------------------------------------------------------------

    fn render_permissions(&self, cx: &mut Context<Self>) -> AnyElement {
        let auto = self.read_only_auto;
        let desktop = !self.no_desktop;
        ds::section("Izin AI", cx)
            .child(div().tw_sm().text_color(c(tw::Z500)).child("Daftar host, membaca folder dan file langsung jalan. Perintah lain, menulis file dan memakai desktop selalu meminta izin Anda. Semua yang dilakukan AI tercatat di riwayat."))
            .child(ds::toggle_row("ro-auto", "Perintah yang hanya membaca langsung jalan", None, auto, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.read_only_auto = !auto;
                cx.notify();
            })))
            .when(auto, |d| {
                let open = self.builtin_open;
                d.child(
                    div()
                        .tw_xs()
                        .text_color(c(tw::Z500))
                        .child(
                            div()
                                .id("builtin-ro")
                                .flex()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .child(ds::icon(if open { "chevron-down" } else { "chevron-right" }).size_3())
                                .child("Perintah bawaan yang dianggap membaca")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.builtin_open = !this.builtin_open;
                                    cx.notify();
                                })),
                        )
                        .when(open, |d| d.child(div().mt_2().font_family(ds::mono_font()).line_height(relative(1.625)).child(or_ai::readonly::DEFAULT.join(", ")))),
                )
                    .child(ds::labeled("Perintah baca tambahan (satu per baris)", false, Textarea::new(&self.extra).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).font_family(ds::mono_font()).tw_xs().h(px(64.)), None, None, cx))
            })
            .child(ds::toggle_row("ai-desktop", "AI boleh melihat dan mengendalikan desktop RDP/VNC", None, desktop, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.no_desktop = desktop;
                cx.notify();
            })))
            .child(div().flex().justify_end().child(ds::button("perm-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| {
                let extra: Vec<String> = this.extra.read(cx).value().lines().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty()).collect();
                let (auto, no_desktop) = (this.read_only_auto, this.no_desktop);
                state::set_settings(cx, |s| {
                    s.ai.read_only_auto = auto;
                    s.ai.read_only_extra = extra;
                    s.ai.no_desktop = no_desktop;
                });
                hub(cx).update(cx, |h, cx| h.apply_mcp(cx));
                ui::notify_ok(w, cx, "Izin AI disimpan");
            }))))
            .into_any_element()
    }

    // --- the MCP server --------------------------------------------------------------------

    fn save_mcp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let port: u16 = match self.port.read(cx).value().trim().parse() {
            Ok(p) if p >= 1024 => p,
            _ => return ui::notify_error(window, cx, "Port MCP harus antara 1024 dan 65535"),
        };
        let on = self.mcp_on;
        state::set_settings(cx, |s| {
            s.ai.mcp = on;
            s.ai.mcp_port = port;
        });
        hub(cx).update(cx, |h, cx| h.apply_mcp(cx));
        ui::notify_ok(window, cx, if on { "Server MCP berjalan" } else { "Server MCP dimatikan" });
        cx.notify();
    }

    fn mcp_url(cx: &App) -> String {
        match hub(cx).read(cx).mcp_status.clone() {
            McpStatus::Running(u) => u,
            _ => format!("http://127.0.0.1:{}{}", state::settings(cx).ai.mcp_port, or_ai::mcp_server::PATH),
        }
    }

    fn render_mcp(&self, cx: &mut Context<Self>) -> AnyElement {
        let status = hub(cx).read(cx).mcp_status.clone();
        let running = matches!(status, McpStatus::Running(_));
        let url = Self::mcp_url(cx);
        let snippet = self.client.snippet(&url, self.token.as_deref().unwrap_or("<token>"));
        let on = self.mcp_on;
        let weak = cx.entity().downgrade();
        ds::card(cx)
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().font_weight(FontWeight::MEDIUM).child("Server MCP"))
                    .when(running, |d| d.child(div().flex().items_center().gap_1p5().tw_xs().text_color(c(tw::Z500)).child(div().size_2().rounded_full().bg(c(tw::EMERALD500))).child("Berjalan"))),
            )
            .child(div().tw_sm().text_color(c(tw::Z500)).child("Aplikasi AI di komputer ini (Claude, Cursor, VS Code) dapat memakai host Anda lewat OpenRemote, dengan izin yang sama."))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(div().flex_1().pb_2().child(ds::toggle_row("mcp-on", "Aktifkan", None, on, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.mcp_on = !on;
                        cx.notify();
                    }))))
                    .child(div().w_32().child(ds::labeled("Port", false, ds::input(&self.port), None, None, cx)))
                    .child(ds::button("mcp-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| this.save_mcp(w, cx)))),
            )
            .when_some(if let McpStatus::Failed(e) = &status { Some(e.clone()) } else { None }, |d, e| d.child(div().tw_sm().text_color(c(tw::ROSE600)).child(e)))
            .when(running, |d| {
                d.child(div().flex().flex_col().gap_1().child(div().tw_sm().font_weight(FontWeight::MEDIUM).child("Alamat")).child(div().tw_sm().font_family(ds::mono_font()).child(url.clone())))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(ds::button("tok-show", Variant::Secondary, BtnSize::Sm, cx).child(if self.token.is_some() { "Sembunyikan token" } else { "Tampilkan token" }).on_click(cx.listener(|this, _, w, cx| {
                                this.token = if this.token.is_some() { None } else { super::mcp_token() };
                                if this.token.is_none() {
                                    ui::notify_error(w, cx, "Token MCP tidak dapat dibaca");
                                }
                                cx.notify();
                            })))
                            .child(ds::button("tok-reset", Variant::Ghost, BtnSize::Sm, cx).child(ds::icon("rotate-ccw").size_3p5()).child("Token baru").on_click(cx.listener(|_, _, w, cx| {
                                let view = cx.entity().downgrade();
                                ui::confirm(w, cx, "Buat token baru?", "Aplikasi AI yang memakai token lama berhenti terhubung.", "Buat baru", move |w, cx| match super::reset_mcp_token() {
                                    Ok(t) => {
                                        let _ = view.update(cx, |v, cx| {
                                            v.token = Some(t);
                                            cx.notify();
                                        });
                                        hub(cx).update(cx, |h, cx| h.apply_mcp(cx));
                                    }
                                    Err(e) => ui::notify_error(w, cx, e),
                                });
                            }))),
                    )
                    .when_some(self.token.clone(), |d, t| d.child(div().tw_xs().font_family(ds::mono_font()).child(t)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().flex().child(ds::segmented(
                                "mcp-client",
                                vec![("Claude Code".into(), Client::ClaudeCode), ("Claude Desktop".into(), Client::ClaudeDesktop), ("Cursor".into(), Client::Cursor), ("VS Code".into(), Client::VsCode)],
                                self.client,
                                true,
                                cx,
                                move |c, _, cx| {
                                    let _ = weak.update(cx, |v, cx| {
                                        v.client = c;
                                        cx.notify();
                                    });
                                },
                            )))
                            .child(div().tw_xs().text_color(c(tw::Z500)).child(self.client.hint()))
                            .child(div().rounded(px(6.)).bg(c(tw::Z950)).p_3().tw_xs().font_family(ds::mono_font()).text_color(c(tw::Z100)).child(snippet))
                            .child(div().flex().child(ds::button("snip-copy", Variant::Secondary, BtnSize::Sm, cx).child(ds::icon("copy").size_3p5()).child("Salin").on_click(cx.listener(|this, _, w, cx| {
                                let Some(t) = this.token.clone().or_else(super::mcp_token) else { return ui::notify_error(w, cx, "Token MCP tidak dapat dibaca") };
                                let url = Self::mcp_url(cx);
                                cx.write_to_clipboard(ClipboardItem::new_string(this.client.snippet(&url, &t)));
                                ui::notify_ok(w, cx, "Konfigurasi disalin");
                            })))),
                    )
            })
            .into_any_element()
    }

    // --- other MCP servers -----------------------------------------------------------------

    fn edit_server(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let s = id.as_ref().and_then(|id| state::settings(cx).ai.servers.iter().find(|s| &s.id == id).cloned());
        let has = id.as_ref().is_some_and(|id| self.s_has_token.get(id).copied().unwrap_or(false));
        self.s_stdio = s.as_ref().is_some_and(|s| !s.command.is_empty());
        self.s_trusted = s.as_ref().is_some_and(|s| s.trusted);
        self.s_error = None;
        let s = s.unwrap_or(ServerConfig { id: String::new(), name: String::new(), command: String::new(), args: Vec::new(), url: String::new(), enabled: true, trusted: false });
        self.s_name.update(cx, |i, cx| i.set_value(s.name, window, cx));
        self.s_command.update(cx, |i, cx| i.set_value(s.command, window, cx));
        self.s_args.update(cx, |i, cx| i.set_value(s.args.join("\n"), window, cx));
        self.s_url.update(cx, |i, cx| i.set_value(s.url, window, cx));
        self.s_token.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.set_placeholder(if has { "Kosongkan bila tidak diubah" } else { "Opsional" }, window, cx);
        });
        self.s_editing = Some(id.unwrap_or_default());
        cx.notify();
    }

    fn save_server(&mut self, cx: &mut Context<Self>) {
        let v = |e: &Entity<InputState>, cx: &App| e.read(cx).value().trim().to_string();
        let name = v(&self.s_name, cx);
        let (command, url) = if self.s_stdio { (v(&self.s_command, cx), String::new()) } else { (String::new(), v(&self.s_url, cx)) };
        let err = if name.is_empty() {
            Some("Nama server wajib diisi")
        } else if self.s_stdio && command.is_empty() {
            Some("Perintah wajib diisi")
        } else if !self.s_stdio && !url.starts_with("http://") && !url.starts_with("https://") {
            Some("Alamat harus diawali http:// atau https://")
        } else {
            None
        };
        if let Some(e) = err {
            self.s_error = Some(e.into());
            return cx.notify();
        }
        let id = self.s_editing.clone().filter(|i| !i.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let token = v(&self.s_token, cx);
        if !token.is_empty()
            && let Err(e) = secrets::store(&server_secret(&id), &token)
        {
            self.s_error = Some(format!("Token tidak dapat disimpan: {e}"));
            return cx.notify();
        }
        let enabled = state::settings(cx).ai.servers.iter().find(|s| s.id == id).is_none_or(|s| s.enabled);
        let args: Vec<String> = if self.s_stdio { self.s_args.read(cx).value().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect() } else { Vec::new() };
        let cfg = ServerConfig { id: id.clone(), name, command, args, url, enabled, trusted: self.s_trusted };
        state::set_settings(cx, |s| match s.ai.servers.iter_mut().find(|x| x.id == id) {
            Some(x) => *x = cfg.clone(),
            None => s.ai.servers.push(cfg.clone()),
        });
        hub(cx).update(cx, |h, _| h.forget_client(&id));
        self.s_editing = None;
        self.tested.remove(&id);
        self.reload_secrets(cx);
        cx.notify();
    }

    fn test_server(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = state::settings(cx).ai.servers.iter().find(|s| s.id == id).cloned() else { return };
        let token = secrets::load(&server_secret(&id)).unwrap_or_default();
        self.tested.remove(&id);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = super::test_server(cfg, token).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match &res {
                    Ok(n) => ui::notify_ok(window, cx, format!("Tersambung, {n} tool")),
                    Err(e) => ui::notify_error(window, cx, e),
                }
                this.tested.insert(id, res);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_servers(&self, cx: &mut Context<Self>) -> AnyElement {
        let ai = state::settings(cx).ai.clone();
        let n = ai.servers.len();
        let rows: Vec<AnyElement> = ai
            .servers
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (id1, id2, id3, id4) = (s.id.clone(), s.id.clone(), s.id.clone(), s.id.clone());
                let enabled = s.enabled;
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .py_2p5()
                    .when(i + 1 < n, |d| d.border_b_1().border_color(ds::border(cx)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(s.name.clone()))
                            .child(div().truncate().tw_xs().font_family(ds::mono_font()).text_color(c(tw::Z500)).child(if s.command.is_empty() { s.url.clone() } else { std::iter::once(s.command.clone()).chain(s.args.iter().cloned()).collect::<Vec<_>>().join(" ") })),
                    )
                    .child(ds::button(SharedString::from(format!("stest-{id2}")), Variant::Ghost, BtnSize::Sm, cx).child("Tes").on_click(cx.listener(move |this, _, w, cx| this.test_server(id2.clone(), w, cx))))
                    .child(ds::button(SharedString::from(format!("sedit-{id3}")), Variant::Ghost, BtnSize::Sm, cx).child("Edit").on_click(cx.listener(move |this, _, w, cx| this.edit_server(Some(id3.clone()), w, cx))))
                    .child(ds::button(SharedString::from(format!("sdel-{id4}")), Variant::Ghost, BtnSize::Sm, cx).text_color(c(tw::ROSE600)).child("Hapus").on_click({
                        let name = s.name.clone();
                        move |_, w, cx| {
                            let id = id4.clone();
                            ui::confirm(w, cx, format!("Hapus {name}?"), "Asisten tidak lagi memakai tool-nya.", "Hapus", move |_, cx| {
                                secrets::remove(&server_secret(&id));
                                hub(cx).update(cx, |h, _| h.forget_client(&id));
                                let id = id.clone();
                                state::set_settings(cx, |s| s.ai.servers.retain(|x| x.id != id));
                            });
                        }
                    }))
                    .child(ds::switch(SharedString::from(format!("sen-{id1}")), enabled, cx).on_click(move |_, _, cx| {
                        let id = id1.clone();
                        state::set_settings(cx, |s| {
                            if let Some(x) = s.ai.servers.iter_mut().find(|x| x.id == id) {
                                x.enabled = !enabled;
                            }
                        });
                    }))
                    .into_any_element()
            })
            .collect();
        ds::card(cx)
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().font_weight(FontWeight::MEDIUM).child("Server MCP untuk asisten"))
                    .child(ds::button("sadd", Variant::Secondary, BtnSize::Sm, cx).child(ds::icon("plus").size_4()).child("Tambah").on_click(cx.listener(|this, _, w, cx| this.edit_server(None, w, cx)))),
            )
            .when(rows.is_empty(), |d| d.child(div().tw_sm().text_color(c(tw::Z500)).child("Tool dari server MCP lain (dokumentasi, tiket, monitoring) dapat dipakai asisten. Setiap pemakaiannya meminta izin Anda.")))
            .when(!rows.is_empty(), |d| d.child(div().children(rows)))
            .into_any_element()
    }

    fn render_server_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editing = self.s_editing.clone()?;
        let weak = cx.entity().downgrade();
        let w2 = weak.clone();
        let trusted = self.s_trusted;
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(ds::labeled("Nama", true, ds::input(&self.s_name), None, None, cx))
            .child(div().flex().child(ds::segmented("s-kind", vec![("Alamat HTTP".into(), false), ("Perintah".into(), true)], self.s_stdio, true, cx, move |v, _, cx| {
                let _ = w2.update(cx, |this, cx| {
                    this.s_stdio = v;
                    cx.notify();
                });
            })))
            .when(self.s_stdio, |d| {
                d.child(ds::labeled("Perintah", false, ds::input(&self.s_command).font_family(ds::mono_font()), None, None, cx))
                    .child(ds::labeled("Argumen (satu per baris)", false, Textarea::new(&self.s_args).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).font_family(ds::mono_font()).tw_xs().h(px(64.)), None, None, cx))
            })
            .when(!self.s_stdio, |d| d.child(ds::labeled("Alamat", false, ds::input(&self.s_url).font_family(ds::mono_font()), None, None, cx)).child(ds::labeled("Token", false, crate::ds::secret_input(&self.s_token, cx), None, None, cx)))
            .child(ds::toggle_row("s-trusted", "Tool langsung jalan tanpa izin", None, trusted, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.s_trusted = !trusted;
                cx.notify();
            })))
            .when_some(self.s_error.clone(), |d, e| d.child(div().tw_sm().text_color(c(tw::ROSE600)).child(e)));
        let footer = div()
            .flex()
            .gap_2()
            .child(ds::button("s-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                this.s_editing = None;
                cx.notify();
            })))
            .child(ds::button("s-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, _, cx| this.save_server(cx))))
            .into_any_element();
        let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.s_editing = None;
                cx.notify();
            });
        });
        Some(ds::modal("mcp-server", if editing.is_empty() { "Server MCP baru" } else { "Edit server MCP" }, None, 384., body, Some(footer), close, window, cx).into_any_element())
    }
}

impl Render for AiSettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let providers = self.render_providers(cx);
        let perms = self.render_permissions(cx);
        let servers = self.render_servers(cx);
        let mcp = self.render_mcp(cx);
        let p_modal = self.render_provider_modal(window, cx);
        let s_modal = self.render_server_modal(window, cx);
        div()
            .flex()
            .flex_col()
            .gap_6()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && (this.editing.is_some() || this.s_editing.is_some()) {
                    this.editing = None;
                    this.s_editing = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(providers)
            .child(perms)
            .child(servers)
            .child(mcp)
            .children(p_modal)
            .children(s_modal)
    }
}
