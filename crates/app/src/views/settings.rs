//! Settings, as in MyRemote: Aplikasi (appearance, about, the app proxy),
//! Terminal, AI, and Vault (where MyRemote has Akun: the master password,
//! opening on this device, backup and restore, locking).

use crate::ds::TwText as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::ProxyKind;

use crate::ds::{self, BtnSize, Variant, c, tw};
use crate::{secrets, state, terminal, ui};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    App,
    Terminal,
    Ai,
    Vault,
}

pub struct SettingsView {
    tab: Tab,
    ai: Entity<crate::ai::settings::AiSettingsView>,
    font_family: Entity<InputState>,
    font_size: Entity<InputState>,
    scrollback: Entity<InputState>,
    proxy_mode: String,
    proxy_kind: ProxyKind,
    proxy_hosts: bool,
    proxy_address: Entity<InputState>,
    proxy_port: Entity<InputState>,
    proxy_username: Entity<InputState>,
    proxy_password: Entity<InputState>,
    proxy_bypass: Entity<InputState>,
    proxy_error: Option<String>,
    testing: bool,
    current: Entity<InputState>,
    next: Entity<InputState>,
    confirm: Entity<InputState>,
    /// A password-form error and the field it shows under ("current", "next", "confirm").
    pw_error: Option<(&'static str, String)>,
    restore_password: Entity<InputState>,
    restore_path: Option<std::path::PathBuf>,
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let s = state::settings(cx).clone();
        let inp = |v: String, ph: &str, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).masked(masked).default_value(v))
        };
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let font_family = inp(s.font_family.clone(), "", false, window, cx);
        cx.subscribe(&font_family, |_, i, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let f = i.read(cx).value().trim().to_string();
                if !f.is_empty() {
                    state::set_settings(cx, |s| s.font_family = f);
                }
            }
        })
        .detach();
        let font_size = inp(format!("{}", s.font_size), "", false, window, cx);
        cx.subscribe(&font_size, |_, i, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && let Ok(v) = i.read(cx).value().trim().parse::<f32>()
                && (8.0..=32.0).contains(&v)
            {
                state::set_settings(cx, |s| s.font_size = v);
            }
        })
        .detach();
        let scrollback = inp(s.scrollback.to_string(), "", false, window, cx);
        cx.subscribe(&scrollback, |_, i, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && let Ok(v) = i.read(cx).value().trim().parse::<u32>()
            {
                state::set_settings(cx, |s| s.scrollback = v.clamp(100, 100_000));
            }
        })
        .detach();
        let has_pw = secrets::get("proxy.password").is_some();
        SettingsView {
            tab: Tab::App,
            ai: cx.new(|cx| crate::ai::settings::AiSettingsView::new(window, cx)),
            font_family,
            font_size,
            scrollback,
            proxy_mode: s.proxy_mode.clone(),
            proxy_kind: s.proxy_kind,
            proxy_hosts: s.proxy_hosts,
            proxy_address: inp(s.proxy_address.clone(), "", false, window, cx),
            proxy_port: inp(s.proxy_port.to_string(), "", false, window, cx),
            proxy_username: inp(s.proxy_username.clone(), "", false, window, cx),
            proxy_password: inp(String::new(), if has_pw { "Kosongkan bila tidak diubah" } else { "" }, true, window, cx),
            proxy_bypass: inp(s.proxy_bypass.clone(), "*.lan, 10.0.0.0/8, intranet", false, window, cx),
            proxy_error: None,
            testing: false,
            current: inp(String::new(), "", true, window, cx),
            next: inp(String::new(), "", true, window, cx),
            confirm: inp(String::new(), "", true, window, cx),
            pw_error: None,
            restore_password: inp(String::new(), "Kata sandi file cadangan", true, window, cx),
            restore_path: None,
        }
    }

    // --- proxy --------------------------------------------------------------------------

    fn proxy_config(&self, cx: &App) -> Result<(String, u16, String, String), String> {
        let v = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let port: u16 = match v(&self.proxy_port).parse() {
            Ok(p) if p > 0 => p,
            _ if self.proxy_mode != "manual" => 1080,
            _ => return Err("Port proxy harus angka 1-65535".into()),
        };
        if self.proxy_mode == "manual" && v(&self.proxy_address).is_empty() {
            return Err("Alamat proxy wajib diisi".into());
        }
        Ok((v(&self.proxy_address), port, v(&self.proxy_username), v(&self.proxy_bypass)))
    }

    fn save_proxy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (addr, port, user, bypass) = match self.proxy_config(cx) {
            Ok(v) => v,
            Err(e) => {
                self.proxy_error = Some(e);
                return cx.notify();
            }
        };
        let pw = self.proxy_password.read(cx).value().to_string();
        if !pw.is_empty() && !secrets::set("proxy.password", &pw) && secrets::store("proxy.password", &pw).is_err() {
            self.proxy_error = Some("Password proxy tidak dapat disimpan".into());
            return cx.notify();
        }
        self.proxy_error = None;
        let (mode, kind, hosts) = (self.proxy_mode.clone(), self.proxy_kind, self.proxy_hosts);
        state::set_settings(cx, |s| {
            s.proxy_mode = mode;
            s.proxy_kind = kind;
            s.proxy_address = addr;
            s.proxy_port = port;
            s.proxy_username = user;
            s.proxy_bypass = bypass;
            s.proxy_hosts = hosts;
        });
        ui::notify_ok(window, cx, "Pengaturan proxy disimpan");
        cx.notify();
    }

    /// Opens a connection through the proxy to a well-known host.
    fn test_proxy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let proxy = match self.proxy_mode.as_str() {
            "system" => or_remote::dial::ProxyConfig::from_env(),
            "manual" => match self.proxy_config(cx) {
                Ok((address, port, username, _)) => Some(or_remote::dial::ProxyConfig {
                    kind: self.proxy_kind,
                    address,
                    port,
                    username,
                    password: {
                        let typed = self.proxy_password.read(cx).value().to_string();
                        if typed.is_empty() { secrets::get("proxy.password").or_else(|| secrets::load("proxy.password")).unwrap_or_default() } else { typed }
                    },
                }),
                Err(e) => {
                    self.proxy_error = Some(e);
                    return cx.notify();
                }
            },
            _ => None,
        };
        let Some(proxy) = proxy else { return ui::notify_error(window, cx, "Tidak ada proxy untuk dites") };
        self.testing = true;
        cx.notify();
        let rx = or_remote::spawn(async move { or_remote::dial::dial("example.com", 443, Some(&proxy)).await.map(|_| proxy.describe()).map_err(|e| format!("{e:#}")) });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.testing = false;
                match res {
                    Ok(_) => ui::notify_ok(window, cx, "Server terjangkau lewat pengaturan ini"),
                    Err(e) => this.proxy_error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- vault --------------------------------------------------------------------------

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let v = |e: &Entity<InputState>, cx: &App| e.read(cx).value().to_string();
        let (cur, next, confirm) = (v(&self.current, cx), v(&self.next, cx), v(&self.confirm, cx));
        if next != confirm {
            self.pw_error = Some(("confirm", "password tidak sama".into()));
            return cx.notify();
        }
        let vault = state::vault(cx);
        let task = cx.background_spawn(async move { vault.change_password(&cur, &next) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(()) => {
                        this.pw_error = None;
                        for e in [&this.current, &this.next, &this.confirm] {
                            e.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                        ui::notify_ok(window, cx, "Password diganti");
                    }
                    Err(e) => {
                        this.pw_error = Some(match e.field() {
                            Some("current") => ("current", "password saat ini salah".into()),
                            Some("password") => ("next", format!("minimal {} karakter", or_vault::MIN_PASSWORD_LENGTH)),
                            _ => {
                                ui::notify_error(window, cx, e.to_string());
                                return;
                            }
                        })
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default();
        let name = format!("openremote-{}.orvault", chrono::Local::now().format("%Y%m%d-%H%M"));
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            cx.update(|window, cx| match state::vault(cx).export(&path) {
                Ok(()) => ui::notify_ok(window, cx, format!("Cadangan disimpan ke {}", path.display())),
                Err(e) => ui::notify_error(window, cx, e),
            })
            .ok();
        })
        .detach();
    }

    fn pick_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Pilih file cadangan".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update(cx, |this, cx| {
                this.restore_path = paths.into_iter().next();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.restore_path.clone() else { return };
        let pw = self.restore_password.read(cx).value().to_string();
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Pulihkan dari cadangan?", "Host, grup, keychain, snippet, proxy, aturan forward dan host key di vault ini diganti dengan isi cadangan. Riwayat tetap.", "Pulihkan", move |window, cx| {
            let vault = state::vault(cx);
            match vault.import(&path, &pw) {
                Ok(s) => {
                    state::changed(cx);
                    ui::notify_ok(window, cx, format!("Dipulihkan: {} host, {} grup, {} keychain, {} snippet", s.hosts, s.groups, s.keychain, s.snippets));
                    let _ = view.update(cx, |v, cx| {
                        v.restore_path = None;
                        v.restore_password.update(cx, |i, cx| i.set_value("", window, cx));
                        cx.notify();
                    });
                }
                Err(e) => ui::notify_error(window, cx, e),
            }
        });
    }

    // --- tabs ---------------------------------------------------------------------------

    fn render_app(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = state::settings(cx).clone();
        let weak = cx.entity().downgrade();
        let vault = state::vault(cx);
        let appearance = ds::section("Tampilan", cx)
            .child(
                div().flex().items_center().justify_between().child(div().tw_sm().child("Tema")).child(ds::segmented(
                    "theme",
                    vec![("Ikuti sistem".into(), "system".to_string()), ("Terang".into(), "light".to_string()), ("Gelap".into(), "dark".to_string())],
                    s.theme.clone(),
                    true,
                    cx,
                    |t, w, cx| {
                        state::set_settings(cx, |s| s.theme = t);
                        let dark = state::settings(cx).is_dark(cx);
                        state::set_settings(cx, |s| s.dark = dark);
                        ds::apply_theme(dark, Some(w), cx);
                    },
                )),
            )
            .child(ds::toggle_row("confirm-close", "Konfirmasi sebelum menutup tab yang tersambung", None, s.confirm_close_tab, cx).on_click(|_, _, cx| state::set_settings(cx, |s| s.confirm_close_tab = !s.confirm_close_tab)))
            .child(ds::toggle_row("sftp-hidden", "Tampilkan file tersembunyi di SFTP", None, s.sftp_show_hidden, cx).on_click(|_, _, cx| state::set_settings(cx, |s| s.sftp_show_hidden = !s.sftp_show_hidden)));
        let about = ds::section("Tentang", cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .tw_sm()
                    .child(ds::icon("hard-drive").size_4().text_color(c(tw::Z400)))
                    .child(div().min_w_0().flex_1().truncate().font_family(ds::mono_font()).child(vault.path().display().to_string()))
                    .child(ds::badge("offline", ds::BadgeColor::Zinc, cx)),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(ds::border(cx))
                    .pt_3()
                    .tw_sm()
                    .child(format!("OpenRemote {}", env!("CARGO_PKG_VERSION")))
                    .child(div().tw_xs().text_color(c(tw::Z500)).child("Tanpa akun, server, sinkronisasi atau telemetri: vault terenkripsi (Argon2id + AES-256-GCM) ada di perangkat ini.")),
            );
        let mode = self.proxy_mode.clone();
        let w2 = weak.clone();
        let hosts = self.proxy_hosts;
        let mut proxy = ds::card(cx).p_5().flex().flex_col().gap_4().child(
            div().flex().items_center().justify_between().gap_3().child(div().font_weight(FontWeight::MEDIUM).child("Proxy")).child(ds::segmented(
                "proxy-mode",
                vec![("Tanpa proxy".into(), "none".to_string()), ("Proxy sistem".into(), "system".to_string()), ("Manual".into(), "manual".to_string())],
                mode.clone(),
                true,
                cx,
                move |m, _, cx| {
                    let _ = w2.update(cx, |v, cx| {
                        v.proxy_mode = m;
                        cx.notify();
                    });
                },
            )),
        );
        if mode == "system" {
            let env = or_remote::dial::ProxyConfig::from_env();
            proxy = proxy.child(div().tw_sm().text_color(c(tw::Z500)).child(match env {
                Some(p) => ds::mono_spans(&format!("Memakai `{}`.", p.describe())),
                None => ds::mono_spans("Sistem tidak memakai proxy."),
            }));
        }
        if mode == "manual" {
            let kinds: Vec<(SharedString, ProxyKind)> = [ProxyKind::Http, ProxyKind::Socks5, ProxyKind::Socks4].into_iter().map(|k| (SharedString::from(k.label()), k)).collect();
            proxy = proxy
                .child(
                    div()
                        .grid()
                        .grid_cols(ds::sm_cols(4))
                        .gap_3()
                        .child(ds::labeled("Jenis", false, ui::picker("proxy-kind", self.proxy_kind.label(), kinds, Some(self.proxy_kind), weak.clone(), |v: &mut SettingsView, k, _, cx| {
                            v.proxy_kind = k;
                            cx.notify();
                        }), None, None, cx))
                        .child(div().col_span(ds::sm_cols(2)).child(ds::labeled("Alamat", false, ds::input(&self.proxy_address).font_family(ds::mono_font()), None, None, cx)))
                        .child(ds::labeled("Port", false, ds::input(&self.proxy_port), None, None, cx)),
                )
                .child(div().grid().grid_cols(ds::sm_cols(2)).gap_3().child(ds::labeled("Username", false, ds::input(&self.proxy_username), None, None, cx)).child(ds::labeled("Password", false, crate::ds::secret_input(&self.proxy_password, cx), None, None, cx)));
        }
        if mode != "none" {
            proxy = proxy.child(ds::labeled("Tanpa proxy untuk", false, ds::input(&self.proxy_bypass).font_family(ds::mono_font()), None, None, cx)).child(
                ds::toggle_row("proxy-hosts", "Pakai juga untuk koneksi ke host", Some("Host dan grup yang memilih proxy sendiri atau Langsung tidak terpengaruh".into()), hosts, cx)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.proxy_hosts = !hosts;
                        cx.notify();
                    })),
            );
        }
        proxy = proxy.when_some(self.proxy_error.clone(), |d, e| d.child(div().tw_sm().text_color(c(tw::ROSE600)).child(e))).child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .when(mode != "none", |d| d.child(ds::button_off("proxy-test", Variant::Secondary, BtnSize::Md, self.testing, cx).child(if self.testing { "Menguji…" } else { "Tes" }).on_click(cx.listener(|v, _, w, cx| v.test_proxy(w, cx)))))
                .child(ds::button("proxy-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|v, _, w, cx| v.save_proxy(w, cx)))),
        );
        div().flex().flex_col().gap_6().child(appearance).child(about).child(proxy).into_any_element()
    }

    fn render_terminal(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = state::settings(cx).clone();
        let weak = cx.entity().downgrade();
        let schemes: Vec<(SharedString, String)> = terminal::scheme_choices().into_iter().map(|(n, l)| (SharedString::from(l), n.to_string())).collect();
        let scheme_label = terminal::scheme_choices().into_iter().find(|(n, _)| *n == s.scheme).map_or("OpenRemote", |(_, l)| l);
        let cursor_label = match s.cursor_style.as_str() {
            "bar" => "Garis",
            "underline" => "Garis bawah",
            _ => "Blok",
        };
        let look = ds::card(cx)
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .grid()
                    .grid_cols(ds::sm_cols(2))
                    .gap_4()
                    .child(ds::labeled("Skema warna", false, ui::picker("scheme", scheme_label, schemes, Some(s.scheme.clone()), weak.clone(), |_: &mut SettingsView, v, _, cx| {
                        state::set_settings(cx, |s| s.scheme = v);
                        ds::apply_code_theme(cx);
                    }), None, None, cx))
                    .child(ds::labeled("Ukuran font", false, ds::input(&self.font_size), None, None, cx)),
            )
            .child(ds::labeled("Font", false, ds::input(&self.font_family).font_family(ds::mono_font()), None, None, cx))
            .child(
                div()
                    .grid()
                    .grid_cols(ds::sm_cols(2))
                    .gap_4()
                    .child(ds::labeled(
                        "Kursor",
                        false,
                        ui::picker(
                            "cursor",
                            cursor_label,
                            vec![("Blok".into(), "block".to_string()), ("Garis".into(), "bar".to_string()), ("Garis bawah".into(), "underline".to_string())],
                            Some(s.cursor_style.clone()),
                            weak.clone(),
                            |_: &mut SettingsView, v, _, cx| state::set_settings(cx, |s| s.cursor_style = v),
                        ),
                        None,
                        None,
                        cx,
                    ))
                    .child(ds::labeled("Scrollback (baris)", false, ds::input(&self.scrollback), None, None, cx)),
            )
            .child(ds::toggle_row("blink", "Kursor berkedip", None, s.cursor_blink, cx).on_click(|_, _, cx| state::set_settings(cx, |s| s.cursor_blink = !s.cursor_blink)));
        let mac = cfg!(target_os = "macos");
        let w2 = weak.clone();
        let paste = ds::section("Salin dan tempel", cx)
            .when(!mac, |d| d.child(ds::toggle_row("ctrl-cv", "Ctrl+C menyalin teks terpilih, Ctrl+V menempel", None, s.ctrl_copy_paste, cx).on_click(|_, _, cx| state::set_settings(cx, |s| s.ctrl_copy_paste = !s.ctrl_copy_paste))))
            .child(
                div().flex().items_center().justify_between().child(div().tw_sm().child("Klik kanan")).child(ds::segmented(
                    "right-click",
                    vec![("Menu".into(), "menu".to_string()), ("Salin/tempel langsung".into(), "paste".to_string())],
                    s.right_click.clone(),
                    true,
                    cx,
                    move |v, _, cx| {
                        state::set_settings(cx, |s| s.right_click = v);
                        let _ = w2.update(cx, |_, cx| cx.notify());
                    },
                )),
            )
            .child(ds::toggle_row("copy-select", "Salin otomatis saat memilih teks", None, s.copy_on_select, cx).on_click(|_, _, cx| state::set_settings(cx, |s| s.copy_on_select = !s.copy_on_select)))
            .child(ds::toggle_row("middle-paste", "Klik tengah menempel", None, s.middle_click_paste, cx).on_click(|_, _, cx| state::set_settings(cx, |s| s.middle_click_paste = !s.middle_click_paste)))
            .child(ds::toggle_row("confirm-paste", "Tanya sebelum menempel beberapa baris", None, s.confirm_multiline_paste, cx).on_click(|_, _, cx| state::set_settings(cx, |s| s.confirm_multiline_paste = !s.confirm_multiline_paste)))
            .child(div().tw_xs().text_color(c(tw::Z500)).child(if mac { "⌘C dan ⌘V selalu bisa dipakai." } else { "Ctrl+Shift+C dan Ctrl+Shift+V selalu bisa dipakai." }))
            .child(div().flex().justify_end().child(ds::button("term-reset", Variant::Ghost, BtnSize::Sm, cx).child(ds::icon("rotate-ccw").size_4()).child("Kembalikan bawaan").on_click(cx.listener(|this, _, w, cx| {
                let d = state::Settings::default();
                state::set_settings(cx, |s| {
                    s.scheme = d.scheme.clone();
                    s.font_size = d.font_size;
                    s.font_family = d.font_family.clone();
                    s.cursor_style = d.cursor_style.clone();
                    s.cursor_blink = d.cursor_blink;
                    s.scrollback = d.scrollback;
                    s.copy_on_select = d.copy_on_select;
                    s.ctrl_copy_paste = d.ctrl_copy_paste;
                    s.right_click = d.right_click.clone();
                    s.middle_click_paste = d.middle_click_paste;
                    s.confirm_multiline_paste = d.confirm_multiline_paste;
                });
                ds::apply_code_theme(cx);
                this.font_size.update(cx, |i, cx| i.set_value(format!("{}", d.font_size), w, cx));
                this.font_family.update(cx, |i, cx| i.set_value(d.font_family.clone(), w, cx));
                this.scrollback.update(cx, |i, cx| i.set_value(d.scrollback.to_string(), w, cx));
            }))));
        div().flex().flex_col().gap_6().child(look).child(paste).into_any_element()
    }

    fn render_vault(&self, cx: &mut Context<Self>) -> AnyElement {
        let vault = state::vault(cx);
        let remembered = secrets::remembered_vault_key(vault.path()).is_some();
        let err = |field: &str| self.pw_error.as_ref().filter(|(f, _)| *f == field).map(|(_, m)| SharedString::from(m.clone()));
        let password = ds::section("Password", cx)
            .child(ds::labeled("Password saat ini", true, crate::ds::secret_input(&self.current, cx), None, err("current"), cx))
            .child(div().grid().grid_cols(ds::sm_cols(2)).gap_3().child(ds::labeled("Password baru", true, crate::ds::secret_input(&self.next, cx), None, err("next"), cx)).child(ds::labeled("Ulangi", true, crate::ds::secret_input(&self.confirm, cx), None, err("confirm"), cx)))
            .child(div().flex().child(ds::button("change-pw", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("key-round").size_4()).child("Ganti password").on_click(cx.listener(|this, _, w, cx| this.change_password(w, cx)))));
        let unlock = ds::section("Buka otomatis", cx).child(
            ds::toggle_row("remember", "Buka vault otomatis di perangkat ini", Some("Kunci vault disimpan di keychain sistem; siapa pun yang masuk ke akun komputer ini dapat membukanya.".into()), remembered, cx).on_click(move |_, w, cx| {
                let v = state::vault(cx);
                if !remembered {
                    match v.data_key() {
                        Some(k) if secrets::remember_vault_key(v.path(), &k) => {}
                        _ => ui::notify_error(w, cx, "Keychain sistem tidak tersedia"),
                    }
                } else {
                    secrets::forget_vault_key(v.path());
                }
                state::changed(cx);
            }),
        );
        let backup = ds::section("Cadangan", cx)
            .child(div().tw_sm().text_color(c(tw::Z500)).child(format!(
                "Karena tidak ada sinkronisasi, simpan cadangan vault secara berkala (mis. ke flashdisk). File cadangan tetap terenkripsi dengan kata sandi utama saat ini. File vault: {}",
                vault.path().display()
            )))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(ds::button("backup", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("hard-drive-download").size_4()).child("Simpan cadangan…").on_click(cx.listener(|this, _, w, cx| this.backup(w, cx))))
                    .child(ds::button("pick-restore", Variant::Ghost, BtnSize::Md, cx).child(ds::icon("hard-drive-upload").size_4()).child("Pulihkan dari file…").on_click(cx.listener(|this, _, w, cx| this.pick_restore(w, cx)))),
            )
            .when_some(self.restore_path.clone(), |d, p| {
                d.child(
                    div()
                        .flex()
                        .items_end()
                        .gap_2()
                        .child(div().min_w_0().flex_1().child(ds::labeled(p.display().to_string(), false, crate::ds::secret_input(&self.restore_password, cx), None, None, cx)))
                        .child(ds::button("restore", Variant::Danger, BtnSize::Md, cx).child("Pulihkan").on_click(cx.listener(|this, _, w, cx| this.restore(w, cx)))),
                )
            });
        let lock = ds::card(cx)
            .p_5()
            .flex()
            .items_center()
            .justify_between()
            .child(div().tw_sm().child("Kunci vault di perangkat ini"))
            .child(ds::button("lock-vault", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("lock").size_4()).child("Kunci").on_click(|_, w, cx| w.dispatch_action(Box::new(crate::views::workspace::LockVault), cx)));
        div().flex().flex_col().gap_6().child(password).child(unlock).child(backup).child(lock).into_any_element()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let weak = cx.entity().downgrade();
        let body = match self.tab {
            Tab::App => self.render_app(cx),
            Tab::Terminal => self.render_terminal(cx),
            Tab::Ai => self.ai.clone().into_any_element(),
            Tab::Vault => self.render_vault(cx),
        };
        div().id("settings-scroll").size_full().overflow_y_scroll().child(
            div()
                .mx_auto()
                .max_w(px(768.))
                .p_6()
                .flex()
                .flex_col()
                .gap_6()
                .child(
                    div().flex().items_center().justify_between().child(div().tw_2xl().font_weight(FontWeight::SEMIBOLD).child("Pengaturan")).child(ds::segmented(
                        "settings-tab",
                        vec![("Aplikasi".into(), Tab::App), ("Terminal".into(), Tab::Terminal), ("AI".into(), Tab::Ai), ("Vault".into(), Tab::Vault)],
                        self.tab,
                        false,
                        cx,
                        move |t, _, cx| {
                            let _ = weak.update(cx, |v, cx| {
                                v.tab = t;
                                cx.notify();
                            });
                        },
                    )),
                )
                .child(body),
        )
    }
}
