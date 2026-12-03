//! The smaller vault pages, as in MyRemote: proxies (a table, the editor a
//! drawer), known hosts (keys per SSH host, scanning with a modal) and the
//! history (sessions, the vault's activity).

use crate::ds::TwText as _;
use std::rc::Rc;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::grant::SessionKind;
use or_vault::*;

use crate::ds::{self, BadgeColor, BtnSize, Variant, tw};
use crate::{state, ui};

fn table_card(head: Vec<(&'static str, Option<f32>)>, rows: Vec<AnyElement>, cx: &App) -> Div {
    let header = ds::thead(cx).children(head.into_iter().map(|(t, w)| ds::th(t, cx).map(|d| match w {
        Some(w) => d.w(px(w)).flex_none(),
        None => d.flex_1(),
    })));
    ds::card(cx).overflow_hidden().child(header).children(rows)
}

fn cell(w: Option<f32>) -> Div {
    ds::td().map(|d| match w {
        Some(w) => d.w(px(w)).flex_none(),
        None => d.flex_1(),
    })
}

// --- proxies ----------------------------------------------------------------------------

struct ProxyForm {
    id: Option<Id>,
    name: Entity<InputState>,
    kind: ProxyKind,
    address: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    stored: Option<Id>,
    has_login: bool,
    clear: bool,
    error: Option<String>,
}

pub struct ProxiesView {
    form: Option<ProxyForm>,
}

impl ProxiesView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        ProxiesView { form: None }
    }

    fn edit(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let (p, user, has_pw, stored) = id
            .and_then(|id| {
                state::read(cx, |d| {
                    d.proxy(id).map(|p| {
                        let c = p.credential_id.and_then(|c| d.credential(c));
                        (Some(p.clone()), c.map(|c| c.username.clone()).unwrap_or_default(), c.is_some_and(|c| !c.secret.is_empty()), c.filter(|c| !c.secret.is_empty()).map(|c| c.id))
                    })
                })
            })
            .unwrap_or((None, String::new(), false, None));
        let p = p.as_ref();
        let inp = |v: String, ph: &str, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(v))
        };
        let has_login = has_pw || !user.is_empty();
        let name = inp(p.map(|p| p.name.clone()).unwrap_or_default(), "mis. Proxy kantor", window, cx);
        // Nothing focused, as in MyRemote's drawers (not the page behind it either).
        window.blur(cx);
        self.form = Some(ProxyForm {
            id,
            name,
            kind: p.map_or(ProxyKind::Socks5, |p| p.kind),
            address: inp(p.map(|p| p.address.clone()).unwrap_or_default(), "", window, cx),
            port: inp(p.map_or("1080".into(), |p| p.port.to_string()), "", window, cx),
            username: inp(user, "", window, cx),
            password: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(if has_pw { "Kosongkan bila tidak diubah" } else { "" })),
            stored,
            has_login,
            clear: false,
            error: None,
        });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        let v = |e: &Entity<InputState>, cx: &App| e.read(cx).value().to_string();
        let input = ProxyInput {
            name: v(&f.name, cx),
            kind: f.kind,
            address: v(&f.address, cx),
            port: v(&f.port, cx).trim().parse().unwrap_or(0),
            username: if f.clear { String::new() } else { v(&f.username, cx) },
            password: if f.clear { String::new() } else { v(&f.password, cx) },
            clear_login: f.clear,
        };
        let id = f.id;
        match state::update(cx, |d| match id {
            Some(id) => update_proxy(d, id, &input),
            None => create_proxy(d, &input).map(|_| ()),
        }) {
            Ok(()) => self.form = None,
            Err(e) => {
                if let Some(f) = self.form.as_mut() {
                    f.error = Some(e.to_string());
                }
            }
        }
        cx.notify();
    }

    fn delete(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Hapus proxy?", "Host dan grup yang memakainya kembali mengikuti grup atau proxy aplikasi.", "Hapus", move |w, cx| match state::update(cx, |d| delete_proxy(d, id)) {
            Ok(()) => {
                let _ = view.update(cx, |v, cx| {
                    v.form = None;
                    cx.notify();
                });
            }
            Err(e) => ui::notify_error(w, cx, e),
        });
    }

    fn render_form(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.form.as_ref()?;
        let weak = cx.entity().downgrade();
        let kinds: Vec<(SharedString, ProxyKind)> = [ProxyKind::Socks5, ProxyKind::Socks4, ProxyKind::Http].into_iter().map(|k| (SharedString::from(k.label()), k)).collect();
        let reveal = f.stored.map(|cid| (cid, f.name.read(cx).value().to_string()));
        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(ds::labeled("Nama", true, ds::input(&f.name), None, None, cx))
            .child(ds::labeled(
                "Jenis",
                false,
                ui::picker("px-kind", f.kind.label(), kinds, Some(f.kind), weak.clone(), |this: &mut ProxiesView, k, _, cx| {
                    if let Some(f) = this.form.as_mut() {
                        f.kind = k;
                    }
                    cx.notify();
                }),
                None,
                None,
                cx,
            ))
            .child(
                div()
                    .grid()
                    .grid_cols(ds::sm_cols(3))
                    .gap_3()
                    .child(div().col_span(ds::sm_cols(2)).child(ds::labeled("Alamat", true, ds::input(&f.address).font_family(ds::mono_font()), None, None, cx)))
                    .child(ds::labeled("Port", true, ds::input(&f.port), None, None, cx)),
            )
            .child(ds::labeled("Username", false, ds::input(&f.username), None, None, cx))
            .child(ds::labeled(
                "Password",
                false,
                div().flex().gap_2().child(div().flex_1().child(crate::ds::secret_input(&f.password, cx))).when_some(reveal, |d, (cid, name)| {
                    d.child(ds::button("px-reveal", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("eye").size_4()).child("Tampilkan").on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(f) = this.form.as_ref() {
                            let pw = f.password.clone();
                            ui::reveal_into(cid, pw, format!("proxy {name}"), w, cx, |i, s, w, cx| {
                                i.set_value(s, w, cx);
                                i.set_masked(false, w, cx);
                            });
                        }
                    })))
                }),
                None,
                None,
                cx,
            ));
        if f.has_login {
            body = body.child(Checkbox::new("px-clear").label("Hapus login proxy").checked(f.clear).on_click(cx.listener(|this, c: &bool, _, cx| {
                if let Some(f) = this.form.as_mut() {
                    f.clear = *c;
                }
                cx.notify();
            })));
        }
        if let Some(e) = &f.error {
            body = body.child(div().tw_sm().text_color(ds::c(tw::ROSE600)).child(e.clone()));
        }
        let id = f.id;
        let title = if id.is_some() { f.name.read(cx).value().to_string() } else { "Proxy baru".into() };
        let footer = div()
            .flex()
            .flex_1()
            .items_center()
            .gap_2()
            .when_some(id, |d, id| {
                d.child(ds::button("px-del", Variant::Ghost, BtnSize::Md, cx).text_color(ds::c(tw::ROSE600)).child(ds::icon("trash").size_4()).child("Hapus").on_click(cx.listener(move |this, _, w, cx| this.delete(id, w, cx))))
            })
            .child(div().flex_1())
            .child(ds::button("px-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                this.form = None;
                cx.notify();
            })))
            .child(ds::button("px-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, _, cx| this.save(cx))))
            .into_any_element();
        let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.form = None;
                cx.notify();
            });
        });
        Some(ds::drawer(title, None, false, body, Some(footer), close, window, cx).into_any_element())
    }
}

impl Render for ProxiesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let mut items: Vec<Proxy> = data.proxies.clone();
        items.sort_by_key(|p| p.name.to_lowercase());
        let header = ds::page_header(
            "Proxy",
            None,
            ds::button("new-proxy", Variant::Primary, BtnSize::Md, cx).child(ds::icon("plus").size_4()).child("Proxy").on_click(cx.listener(|this, _, w, cx| this.edit(None, w, cx))),
            cx,
        );
        let body = if items.is_empty() {
            ds::card(cx).child(ds::empty_state("waypoints", "Belum ada proxy", None, cx)).into_any_element()
        } else {
            let n = items.len();
            let widths = [None, Some(150.), Some(220.), Some(140.), Some(90.), Some(90.)];
            let rows: Vec<AnyElement> = items
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let id = p.id;
                    let used = data.hosts.iter().filter(|h| h.proxy_id == Some(id)).count() + data.groups.iter().filter(|g| g.proxy_id == Some(id)).count();
                    let cred = p.credential_id.and_then(|c| data.credential(c));
                    let login = match cred {
                        Some(c) if !c.username.is_empty() => c.username.clone(),
                        Some(c) if !c.secret.is_empty() => "tersimpan".into(),
                        _ => "-".into(),
                    };
                    ds::trow(SharedString::from(format!("px-{id}")), i + 1 == n, cx)
                        .child(cell(widths[0]).font_weight(FontWeight::MEDIUM).child(p.name.clone()))
                        .child(cell(widths[1]).child(ds::badge(p.kind.label(), BadgeColor::Zinc, cx)))
                        .child(cell(widths[2]).tw_xs().font_family(ds::mono_font()).child(format!("{}:{}", p.address, p.port)))
                        .child(cell(widths[3]).text_color(ds::c(tw::Z500)).child(login))
                        .child(cell(widths[4]).text_color(ds::c(tw::Z500)).child(used.to_string()))
                        .child(cell(widths[5]).flex().justify_end().child(ds::button(SharedString::from(format!("px-e-{id}")), Variant::Ghost, BtnSize::Sm, cx).child("Edit").on_click(cx.listener(move |this, _, w, cx| this.edit(Some(id), w, cx)))))
                        .into_any_element()
                })
                .collect();
            table_card(vec![("Nama", widths[0]), ("Jenis", widths[1]), ("Alamat", widths[2]), ("Login", widths[3]), ("Dipakai", widths[4]), ("", widths[5])], rows, cx).into_any_element()
        };
        let overlay = self.render_form(window, cx);
        div()
            .size_full()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.form.is_some() {
                    this.form = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(ui::page("proxies-scroll", div().child(header).child(body)))
            .children(overlay)
    }
}

// --- known hosts --------------------------------------------------------------------------

enum Scan {
    Running,
    Done { key_type: String, fingerprint: String, blob: Vec<u8> },
    Failed(String),
}

pub struct KnownHostsView {
    scanning: Option<(Id, String, Scan)>,
}

impl KnownHostsView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        KnownHostsView { scanning: None }
    }

    /// Fetches a host's key from here and asks before trusting it.
    fn scan(&mut self, host: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, address, port)) = state::read(cx, |d| d.host(host).and_then(|h| h.protocol(Protocol::Ssh).map(|p| (h.name.clone(), h.address.clone(), p.port)))) else {
            return;
        };
        self.scanning = Some((host, name, Scan::Running));
        cx.notify();
        let proxy = state::settings(cx).app_proxy().resolve();
        let rx = or_remote::spawn(async move { or_remote::ssh::scan_host_key(&address, port, proxy.as_ref()).await });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await;
            this.update(cx, |this, cx| {
                if let Some((h, _, s)) = this.scanning.as_mut()
                    && *h == host
                {
                    *s = match res {
                        Ok(Ok((key_type, fingerprint, blob))) => Scan::Done { key_type, fingerprint, blob },
                        Ok(Err(e)) => Scan::Failed(format!("{e:#}")),
                        Err(_) => Scan::Failed("dibatalkan".into()),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((host, _, Scan::Done { blob, .. })) = self.scanning.take() else { return };
        if let Err(e) = state::update(cx, |d| trust_key(d, host, &blob).map(|_| ())) {
            ui::notify_error(window, cx, e);
        }
        cx.notify();
    }

    fn render_scan(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, name, scan) = self.scanning.as_ref()?;
        let body = match scan {
            Scan::Running => div().flex().items_center().justify_center().gap_2().py_4().tw_sm().text_color(ds::c(tw::Z500)).child(ds::icon("refresh-cw").size_4()).child("Memindai"),
            Scan::Failed(e) => div().py_4().tw_sm().text_color(ds::c(tw::ROSE600)).child(e.clone()),
            Scan::Done { key_type, fingerprint, .. } => div()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(8.))
                .bg(if ds::dark(cx) { ds::c(tw::Z800).opacity(0.5) } else { ds::c(tw::Z50) })
                .p_3()
                .tw_sm()
                .font_family(ds::mono_font())
                .child(key_type.clone())
                .child(fingerprint.clone()),
        };
        let ready = matches!(scan, Scan::Done { .. });
        let weak = cx.entity().downgrade();
        let footer = div()
            .flex()
            .gap_2()
            .child(ds::button("scan-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                this.scanning = None;
                cx.notify();
            })))
            .child(ds::button_off("scan-trust", Variant::Primary, BtnSize::Md, !ready, cx).child(ds::icon("shield-check").size_4()).child("Percayai").on_click(cx.listener(move |this, _, w, cx| {
                if ready {
                    this.trust(w, cx);
                }
            })))
            .into_any_element();
        let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.scanning = None;
                cx.notify();
            });
        });
        Some(ds::modal("scan", format!("Host key {name}"), Some("Cocokkan fingerprint dengan admin host sebelum mempercayainya.".into()), 512., body, Some(footer), close, window, cx).into_any_element())
    }
}

impl Render for KnownHostsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let mut hosts: Vec<Host> = data.hosts.iter().filter(|h| h.has(Protocol::Ssh)).cloned().collect();
        hosts.sort_by_key(|h| h.name.to_lowercase());
        let header = ds::page_header(
            "Known Hosts",
            None,
            ds::button("kh-reload", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("refresh-cw").size_4()).child("Muat ulang").on_click(cx.listener(|_, _, _, cx| {
                state::changed(cx);
            })),
            cx,
        );
        let body = if hosts.is_empty() {
            ds::card(cx).child(ds::empty_state("fingerprint-pattern", "Belum ada host SSH", None, cx)).into_any_element()
        } else {
            let n = hosts.len();
            let rows: Vec<AnyElement> = hosts
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let id = h.id;
                    let policy = if h.protocol(Protocol::Ssh).is_some_and(|p| p.options.host_key_policy == HostKeyPolicy::Strict) { "ketat" } else { "TOFU" };
                    let keys: Vec<KnownHost> = data.known_hosts.iter().filter(|k| k.host_id == id).cloned().collect();
                    let empty = keys.is_empty();
                    div()
                        .px_4()
                        .py_3()
                        .when(i + 1 < n, |d| d.border_b_1().border_color(ds::border(cx)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(div().flex().items_baseline().gap_1().tw_sm().font_weight(FontWeight::MEDIUM).child(h.name.clone()).child(div().tw_xs().font_weight(FontWeight::NORMAL).font_family(ds::mono_font()).text_color(ds::c(tw::Z500)).child(h.address.clone())))
                                        .child(div().tw_xs().text_color(ds::c(tw::Z500)).child(format!("Vault lokal, kebijakan {policy}"))),
                                )
                                .child(ds::button(SharedString::from(format!("scan-{id}")), Variant::Secondary, BtnSize::Sm, cx).child(ds::icon("scan-search").size_4()).child("Pindai").on_click(cx.listener(move |this, _, w, cx| this.scan(id, w, cx)))),
                        )
                        .children(keys.into_iter().map(|k| {
                            let kid = k.id;
                            div()
                                .mt_2()
                                .flex()
                                .items_center()
                                .gap_3()
                                .rounded(px(6.))
                                .bg(if ds::dark(cx) { ds::c(tw::Z800).opacity(0.5) } else { ds::c(tw::Z50) })
                                .px_3()
                                .py_2()
                                .child(ds::icon("shield-check").size_4().text_color(ds::c(tw::EMERALD500)))
                                .child(div().min_w_0().flex_1().child(div().truncate().tw_xs().font_family(ds::mono_font()).child(format!("{} {}", k.key_type, k.fingerprint))).child(div().tw_xs().text_color(ds::c(tw::Z500)).child(format!("Dipercaya {}", ds::format_date(k.trusted_at)))))
                                .child(ds::icon_btn(SharedString::from(format!("forget-{kid}")), "trash", cx).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Lupakan").build(w, cx)).on_click({
                                    let (key_type, host_name) = (k.key_type.clone(), h.name.clone());
                                    move |_, w, cx| {
                                        ui::confirm(w, cx, "Lupakan host key?", format!("Key {key_type} untuk {host_name} dihapus. Koneksi berikutnya mempercayai key yang dikirim server (bila kebijakannya TOFU)."), "Lupakan", move |w, cx| {
                                            if let Err(e) = state::update(cx, |d| delete_known_host(d, kid)) {
                                                ui::notify_error(w, cx, e);
                                            }
                                        });
                                    }
                                }))
                        }))
                        .when(empty, |d| d.child(div().mt_1().tw_xs().text_color(ds::c(tw::Z400)).child("Belum ada key; dicatat saat konek pertama.")))
                        .into_any_element()
                })
                .collect();
            ds::card(cx).children(rows).into_any_element()
        };
        let overlay = self.render_scan(window, cx);
        div()
            .size_full()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.scanning.is_some() {
                    this.scanning = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(ui::page("known-scroll", div().child(header).child(body)))
            .children(overlay)
    }
}

// --- history ------------------------------------------------------------------------------

/// Asks the workspace to open a host again, or to end a running session.
pub enum HistoryEvent {
    Reopen(Id, SessionKind),
    Terminate(Id),
}

pub struct HistoryView {
    activity: bool,
    page: usize,
}

impl EventEmitter<HistoryEvent> for HistoryView {}

impl HistoryView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        HistoryView { activity: false, page: 0 }
    }
}

const PAGE: usize = 50;

fn action_label(a: &str) -> &str {
    match a {
        "host.create" => "Host dibuat",
        "host.update" => "Host diubah",
        "host.delete" => "Host dihapus",
        "host.duplicate" => "Host diduplikat",
        "group.create" => "Grup dibuat",
        "group.update" => "Grup diubah",
        "group.delete" => "Grup dihapus",
        "keychain.create" => "Keychain ditambah",
        "keychain.update" => "Keychain diubah",
        "keychain.delete" => "Keychain dihapus",
        "login.save" => "Login disimpan",
        "proxy.create" => "Proxy dibuat",
        "proxy.update" => "Proxy diubah",
        "proxy.delete" => "Proxy dihapus",
        "snippet.create" => "Snippet dibuat",
        "snippet.update" => "Snippet diubah",
        "snippet.delete" => "Snippet dihapus",
        "forward.create" => "Aturan forward dibuat",
        "forward.update" => "Aturan forward diubah",
        "forward.delete" => "Aturan forward dihapus",
        "hostkey.trust" => "Host key dipercaya",
        "hostkey.learn" => "Host key dicatat (TOFU)",
        "hostkey.delete" => "Host key dilupakan",
        "credential.reveal" => "Rahasia ditampilkan",
        "vault.import" => "Vault dipulihkan",
        other => other,
    }
}

fn kind_of(protocol: &str) -> Option<SessionKind> {
    Some(match protocol {
        "ssh" => SessionKind::Ssh,
        "sftp" => SessionKind::Sftp,
        "rdp" => SessionKind::Rdp,
        "vnc" => SessionKind::Vnc,
        _ => return None,
    })
}

fn protocol_label(s: &SessionRecord) -> String {
    match s.purpose.as_str() {
        "tunnel" => "Tunnel".into(),
        _ => s.protocol.to_uppercase(),
    }
}

impl Render for HistoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let weak = cx.entity().downgrade();
        let header = ds::page_header(
            "Riwayat",
            None,
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ds::segmented("hist-scope", vec![("Sesi saya".into(), false), ("Aktivitas vault".into(), true)], self.activity, false, cx, move |a, _, cx| {
                    let _ = weak.update(cx, |v, cx| {
                        v.activity = a;
                        v.page = 0;
                        cx.notify();
                    });
                }))
                .child(ds::button("hist-reload", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("refresh-cw").size_4()).on_click(cx.listener(|_, _, _, cx| state::changed(cx)))),
            cx,
        );
        let mut content = div().child(header);
        if !self.activity {
            let active: Vec<SessionRecord> = data.sessions.iter().rev().filter(|s| s.status == SessionStatus::Active).cloned().collect();
            if !active.is_empty() {
                let n = active.len();
                let rows: Vec<AnyElement> = active
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| {
                        let id = a.id;
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_4()
                            .py_2p5()
                            .tw_sm()
                            .when(i + 1 < n, |d| d.border_b_1().border_color(ds::border(cx)))
                            .child(div().size_2().rounded_full().bg(ds::c(tw::EMERALD500)))
                            .child(div().font_weight(FontWeight::MEDIUM).child(a.host_name.clone()))
                            .child(ds::badge(protocol_label(&a), BadgeColor::Zinc, cx))
                            .child(div().text_color(ds::c(tw::Z500)).child(format!("mulai {}", ds::format_ago(a.started_at))))
                            .child(div().flex_1())
                            .child(ds::button(SharedString::from(format!("stop-{id}")), Variant::Ghost, BtnSize::Sm, cx).child(ds::icon("square").size_3p5()).child("Hentikan").on_click(cx.listener(move |_, _, _, cx| cx.emit(HistoryEvent::Terminate(id)))))
                            .into_any_element()
                    })
                    .collect();
                content = content.child(div().mb_6().child(ds::section_title("Sedang berjalan", cx)).child(ds::card(cx).children(rows)));
            }
            let all: Vec<SessionRecord> = data.sessions.iter().rev().cloned().collect();
            let total = all.len();
            let items: Vec<SessionRecord> = all.into_iter().skip(self.page * PAGE).take(PAGE).collect();
            if items.is_empty() {
                content = content.child(ds::card(cx).child(ds::empty_state("rotate-ccw-clock", "Belum ada riwayat", None, cx)));
            } else {
                let w = [Some(170.), Some(130.), Some(200.), Some(100.), None, Some(120.)];
                let n = items.len();
                let rows: Vec<AnyElement> = items
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let duration = ds::format_duration((s.ended_at.unwrap_or_else(chrono::Utc::now) - s.started_at).num_seconds());
                        let color = match s.status {
                            SessionStatus::Active => BadgeColor::Green,
                            SessionStatus::Failed => BadgeColor::Red,
                            _ => BadgeColor::Zinc,
                        };
                        let status = match s.status {
                            SessionStatus::Active => "active",
                            SessionStatus::Failed => "failed",
                            _ => "closed",
                        };
                        let reopen = (s.purpose == "terminal" && s.host_id.is_some_and(|h| data.host(h).is_some())).then(|| (s.host_id.unwrap(), kind_of(&s.protocol))).and_then(|(h, k)| k.map(|k| (h, k)));
                        let sid = s.id;
                        ds::trow(SharedString::from(format!("ses-{sid}")), i + 1 == n, cx)
                            .child(cell(w[0]).child(div().truncate().font_weight(FontWeight::MEDIUM).child(s.host_name.clone())).child(div().truncate().tw_xs().font_family(ds::mono_font()).text_color(ds::c(tw::Z500)).child(s.host_address.clone())))
                            .child(cell(w[1]).flex().gap_1().child(ds::badge(protocol_label(s), BadgeColor::Zinc, cx)).when(s.purpose == "ai", |d| d.child(ds::badge("AI", BadgeColor::Outline, cx))))
                            .child(cell(w[2]).text_color(ds::c(tw::Z500)).child(ds::format_ago(s.started_at)))
                            .child(cell(w[3]).text_color(ds::c(tw::Z500)).child(duration).child(div().text_xs().line_height(px(20.)).child(ds::format_bytes(s.bytes_in + s.bytes_out))))
                            .child(cell(w[4]).child(div().flex().child(ds::badge(status, color, cx))).when(!s.close_reason.is_empty(), |d| d.child(div().mt_0p5().max_w(px(224.)).truncate().tw_xs().text_color(ds::c(tw::Z500)).child(s.close_reason.clone()))))
                            .child(cell(w[5]).flex().justify_end().when_some(reopen, |d, (h, k)| {
                                d.child(ds::button(SharedString::from(format!("re-{sid}")), Variant::Ghost, BtnSize::Sm, cx).child(ds::icon("rotate-ccw").size_3p5()).child("Buka lagi").on_click(cx.listener(move |_, _, _, cx| cx.emit(HistoryEvent::Reopen(h, k)))))
                            }))
                            .into_any_element()
                    })
                    .collect();
                let mut card = table_card(vec![("Host", w[0]), ("Protokol", w[1]), ("Waktu", w[2]), ("Durasi", w[3]), ("Status", w[4]), ("", w[5])], rows, cx);
                if total > PAGE {
                    let pages = total.div_ceil(PAGE);
                    let page = self.page;
                    // MyRemote's UiPager.
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .border_t_1()
                            .border_color(ds::border(cx))
                            .px_4()
                            .py_3()
                            .tw_sm()
                            .child(div().text_color(ds::c(tw::Z500)).child(format!("{}-{} dari {total}", page * PAGE + 1, ((page + 1) * PAGE).min(total))))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(ds::button_off("pg-prev", Variant::Secondary, BtnSize::Sm, page == 0, cx).child("Sebelumnya").on_click(cx.listener(|this, _, _, cx| {
                                        this.page = this.page.saturating_sub(1);
                                        cx.notify();
                                    })))
                                    .child(ds::button_off("pg-next", Variant::Secondary, BtnSize::Sm, page + 1 >= pages, cx).child("Berikutnya").on_click(cx.listener(move |this, _, _, cx| {
                                        if this.page + 1 < pages {
                                            this.page += 1;
                                        }
                                        cx.notify();
                                    }))),
                            ),
                    );
                }
                content = content.child(card);
            }
        } else {
            let items: Vec<Activity> = data.activity.iter().rev().take(500).cloned().collect();
            if items.is_empty() {
                content = content.child(ds::card(cx).child(ds::empty_state("rotate-ccw-clock", "Belum ada aktivitas", None, cx)));
            } else {
                let w = [Some(200.), Some(220.), None];
                let n = items.len();
                let rows: Vec<AnyElement> = items
                    .iter()
                    .enumerate()
                    .map(|(i, a)| {
                        ds::trow(SharedString::from(format!("act-{}", a.id)), i + 1 == n, cx)
                            .child(cell(w[0]).text_color(ds::c(tw::Z500)).child(ds::format_ago(a.created_at)))
                            .child(cell(w[1]).font_weight(FontWeight::MEDIUM).child(action_label(&a.action).to_string()))
                            .child(cell(w[2]).child(div().truncate().child(a.target.clone())).when(!a.detail.is_empty(), |d| d.child(div().truncate().tw_xs().text_color(ds::c(tw::Z500)).child(a.detail.clone()))))
                            .into_any_element()
                    })
                    .collect();
                content = content.child(table_card(vec![("Waktu", w[0]), ("Aksi", w[1]), ("Target", w[2])], rows, cx));
            }
        }
        div().id("history-scroll").size_full().overflow_y_scroll().child(div().mx_auto().max_w(px(1152.)).p_6().child(content))
    }
}
