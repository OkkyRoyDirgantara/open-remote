//! Port forwarding rules and their running tunnels.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::ds::TwText as _;
use or_remote::forward::{self, TunnelHandle, TunnelState, TunnelStatus};
use or_vault::grant::{SessionKind, SessionRequest};
use or_vault::*;

use crate::ds::{self, BtnSize, Variant, tw};
use crate::{state, ui};

struct Form {
    id: Option<Id>,
    host: Option<Id>,
    kind: ForwardKind,
    name: Entity<InputState>,
    bind_address: Entity<InputState>,
    bind_port: Entity<InputState>,
    dest_host: Entity<InputState>,
    dest_port: Entity<InputState>,
    error: Option<String>,
}

pub struct ForwardsView {
    form: Option<Form>,
    running: HashMap<Id, TunnelHandle>,
    status: HashMap<Id, TunnelStatus>,
}

impl ForwardsView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        ForwardsView { form: None, running: HashMap::new(), status: HashMap::new() }
    }

    pub fn stop_all(&mut self) {
        for (_, mut t) in self.running.drain() {
            t.stop();
        }
    }

    /// A new rule on `host` (from the host's menu).
    pub fn new_for_host(&mut self, host: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(None, window, cx);
        if let Some(f) = self.form.as_mut() {
            f.host = Some(host);
        }
    }

    fn edit(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let f = id.and_then(|id| state::read(cx, |d| d.forwards.iter().find(|f| f.id == id).cloned()));
        let s = |v: String, ph: &str, window: &mut Window, cx: &mut Context<Self>| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(v))
        };
        let g = f.as_ref();
        self.form = Some(Form {
            id,
            host: g.map(|f| f.host_id),
            kind: g.map_or(ForwardKind::Local, |f| f.kind),
            name: s(g.map(|f| f.name.clone()).unwrap_or_default(), "mis. Database produksi", window, cx),
            bind_address: s(g.map_or("127.0.0.1".into(), |f| f.bind_address.clone()), "127.0.0.1", window, cx),
            bind_port: s(g.map(|f| f.bind_port.to_string()).unwrap_or_default(), "", window, cx),
            dest_host: s(g.map(|f| f.dest_host.clone()).unwrap_or_default(), "db.internal atau 127.0.0.1", window, cx),
            dest_port: s(g.map(|f| if f.dest_port == 0 { String::new() } else { f.dest_port.to_string() }).unwrap_or_default(), "", window, cx),
            error: None,
        });
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        let v = |e: &Entity<InputState>, cx: &App| e.read(cx).value().trim().to_string();
        let input = ForwardInput {
            host_id: f.host,
            name: v(&f.name, cx),
            kind: f.kind,
            bind_address: v(&f.bind_address, cx),
            bind_port: v(&f.bind_port, cx).parse().unwrap_or(0),
            dest_host: v(&f.dest_host, cx),
            dest_port: v(&f.dest_port, cx).parse().unwrap_or(0),
        };
        let id = f.id;
        match state::update(cx, |d| match id {
            Some(id) => update_forward(d, id, &input),
            None => create_forward(d, &input).map(|_| ()),
        }) {
            Ok(()) => {
                self.form = None;
                if id.is_some_and(|id| self.running.contains_key(&id)) {
                    ui::notify_info(window, cx, "Hentikan dan jalankan lagi tunnel agar perubahan berlaku");
                }
            }
            Err(e) => {
                if let Some(f) = self.form.as_mut() {
                    f.error = Some(e.to_string());
                }
            }
        }
        cx.notify();
    }

    fn start(&mut self, rule: Forward, window: &mut Window, cx: &mut Context<Self>) {
        let grant = match state::vault(cx).read(|d| grant::grant(d, &SessionRequest { host_id: rule.host_id, kind: SessionKind::Ssh, credential_id: None, typed: None })) {
            Ok(Ok(g)) => g,
            Ok(Err(e)) => return ui::notify_error(window, cx, format!("Host belum punya login tersimpan untuk tunnel: {e}")),
            Err(e) => return ui::notify_error(window, cx, e),
        };
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let on: forward::OnStatus = Arc::new(move |s| {
            let _ = tx.unbounded_send(s);
        });
        let id = rule.id;
        let handle = forward::start(rule, grant, state::remote_context(cx), on);
        self.running.insert(id, handle);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(s) = rx.next().await {
                let done = matches!(s.state, TunnelState::Failed | TunnelState::Stopped);
                let ok = this
                    .update(cx, |this, cx| {
                        this.status.insert(s.rule_id, s);
                        if done {
                            this.running.remove(&id);
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !ok || done {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn stop(&mut self, id: Id, cx: &mut Context<Self>) {
        if let Some(mut t) = self.running.remove(&id) {
            t.stop();
        }
        cx.notify();
    }
}

impl ForwardsView {
    fn delete(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let name = state::read(cx, |d| d.forwards.iter().find(|f| f.id == id).map(|f| f.name.clone()).unwrap_or_default());
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Hapus aturan?", format!("Aturan \"{name}\" akan dihapus."), "Hapus", move |window, cx| {
            let _ = view.update(cx, |v, cx| {
                v.stop(id, cx);
                v.form = None;
            });
            if let Err(e) = state::update(cx, |d| delete_forward(d, id)) {
                ui::notify_error(window, cx, e);
            }
        });
    }

    fn render_form(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.form.as_ref()?;
        let weak = cx.entity().downgrade();
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let hosts: Vec<(SharedString, Option<Id>)> = std::iter::once(("Pilih host SSH".into(), None)).chain(data.hosts.iter().filter(|h| h.has(Protocol::Ssh)).map(|h| (SharedString::from(format!("{} ({})", h.name, h.address)), Some(h.id)))).collect();
        let host_label = f.host.and_then(|h| data.host(h)).map_or("Pilih host SSH".to_string(), |h| format!("{} ({})", h.name, h.address));
        let kind = f.kind;
        let explain = match kind {
            ForwardKind::Local => "Port di komputer ini diteruskan ke tujuan yang dijangkau dari server SSH (ssh -L). Contoh: database di jaringan server.",
            ForwardKind::Remote => "Port di server SSH diteruskan ke tujuan yang dijangkau dari komputer ini (ssh -R).",
            ForwardKind::Dynamic => "Proxy SOCKS5, SOCKS4 dan HTTP di satu port komputer ini; koneksinya keluar dari server SSH (ssh -D).",
        };
        let bind = f.bind_address.read(cx).value().trim().to_string();
        let loopback = bind.is_empty() || bind == "localhost" || bind == "::1" || bind.starts_with("127.");
        let w = weak.clone();
        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(ds::labeled("Nama", true, ds::input(&f.name), None, None, cx))
            .child(ds::labeled(
                "Melalui host SSH",
                false,
                ui::picker("fw-host", host_label, hosts, Some(f.host), weak.clone(), |this: &mut ForwardsView, h, _, cx| {
                    if let Some(f) = this.form.as_mut() {
                        f.host = h;
                    }
                    cx.notify();
                }),
                None,
                None,
                cx,
            ))
            .child(div().flex().child(ds::segmented("fw-kind", vec![("Local".into(), ForwardKind::Local), ("Remote".into(), ForwardKind::Remote), ("Dynamic (SOCKS + HTTP)".into(), ForwardKind::Dynamic)], kind, false, cx, move |k, _, cx| {
                let _ = w.update(cx, |v, cx| {
                    if let Some(f) = v.form.as_mut() {
                        f.kind = k;
                    }
                    cx.notify();
                });
            })))
            .child(div().tw_xs().text_color(ds::c(tw::Z500)).child(explain))
            .child(
                div()
                    .grid()
                    .grid_cols(ds::sm_cols(3))
                    .gap_3()
                    .child(div().col_span(ds::sm_cols(2)).child(ds::labeled(if kind == ForwardKind::Remote { "Alamat di server" } else { "Alamat lokal" }, false, ds::input(&f.bind_address).font_family(ds::mono_font()), None, None, cx)))
                    .child(ds::labeled("Port", true, ds::input(&f.bind_port).font_family(ds::mono_font()), None, None, cx)),
            );
        if kind == ForwardKind::Dynamic && !loopback {
            body = body.child(div().tw_xs().text_color(ds::c(0xd97706)).child("Port ini terbuka untuk jaringan: siapa pun yang menjangkau komputer ini dapat memakai proxy ini tanpa login."));
        }
        if kind != ForwardKind::Dynamic {
            body = body.child(
                div()
                    .grid()
                    .grid_cols(ds::sm_cols(3))
                    .gap_3()
                    .child(div().col_span(ds::sm_cols(2)).child(ds::labeled("Tujuan", false, ds::input(&f.dest_host).font_family(ds::mono_font()), None, None, cx)))
                    .child(ds::labeled("Port tujuan", false, ds::input(&f.dest_port).font_family(ds::mono_font()), None, None, cx)),
            );
        }
        if let Some(e) = &f.error {
            body = body.child(div().tw_sm().text_color(ds::c(tw::ROSE600)).child(e.clone()));
        }
        let id = f.id;
        let footer = div()
            .flex()
            .flex_1()
            .items_center()
            .gap_2()
            .when_some(id, |d, id| {
                d.child(ds::button("f-del", Variant::Ghost, BtnSize::Md, cx).text_color(ds::c(tw::ROSE600)).child(ds::icon("trash").size_4()).child("Hapus").on_click(cx.listener(move |this, _, w, cx| this.delete(id, w, cx))))
            })
            .child(div().flex_1())
            .child(ds::button("f-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                this.form = None;
                cx.notify();
            })))
            .child(ds::button("f-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| this.save(w, cx))))
            .into_any_element();
        let close: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::new(move |_, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.form = None;
                cx.notify();
            });
        });
        Some(ds::drawer(if id.is_some() { "Edit port forwarding" } else { "Port forwarding baru" }, None, false, body, Some(footer), close, window, cx).into_any_element())
    }
}

fn describe(f: &Forward) -> String {
    let bind = format!("{}:{}", f.bind_address, f.bind_port);
    match f.kind {
        ForwardKind::Dynamic => format!("SOCKS + HTTP di {bind}"),
        ForwardKind::Remote => format!("{bind} (server) ke {}:{}", f.dest_host, f.dest_port),
        ForwardKind::Local => format!("{bind} ke {}:{}", f.dest_host, f.dest_port),
    }
}

/// The address to give a browser or another app for a dynamic rule.
fn proxy_address(f: &Forward, scheme: &str) -> String {
    let a = f.bind_address.trim();
    let host = if a.is_empty() || a == "0.0.0.0" || a == "::" { "127.0.0.1" } else { a };
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    format!("{scheme}://{host}:{}", f.bind_port)
}

impl Render for ForwardsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let mut items: Vec<Forward> = data.forwards.clone();
        items.sort_by_key(|f| f.name.to_lowercase());
        let header = ds::page_header(
            "Port Forwarding",
            None,
            ds::button("new-forward", Variant::Primary, BtnSize::Md, cx).child(ds::icon("plus").size_4()).child("Aturan").on_click(cx.listener(|this, _, w, cx| this.edit(None, w, cx))),
            cx,
        );
        let body = if items.is_empty() {
            ds::card(cx).child(ds::empty_state("arrow-right-left", "Belum ada aturan", None, cx)).into_any_element()
        } else {
            let n = items.len();
            let rows: Vec<AnyElement> = items
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let id = f.id;
                    let host = data.host(f.host_id).map(|h| h.name.clone());
                    let running = self.running.contains_key(&id);
                    let status = self.status.get(&id).cloned();
                    let kind_label = match f.kind {
                        ForwardKind::Local => "Local",
                        ForwardKind::Remote => "Remote",
                        ForwardKind::Dynamic => "Proxy",
                    };
                    let rule = f.clone();
                    let mut row = div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .px_4()
                        .py_3()
                        .when(i + 1 < n, |d| d.border_b_1().border_color(ds::border(cx)))
                        .child(ds::icon("arrow-right-left").size_4().text_color(ds::c(tw::Z400)))
                        .child(
                            div()
                                .id(SharedString::from(format!("fw-{id}")))
                                .min_w_0()
                                .flex_1()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, w, cx| this.edit(Some(id), w, cx)))
                                .child(div().flex().items_center().gap_2().tw_sm().font_weight(FontWeight::MEDIUM).child(f.name.clone()).child(ds::badge(kind_label, ds::BadgeColor::Zinc, cx)))
                                .child(div().truncate().tw_xs().font_family(ds::mono_font()).text_color(ds::c(tw::Z500)).child(format!("{} via {}", describe(f), host.clone().unwrap_or("host tidak tersedia".into())))),
                        );
                    if f.kind == ForwardKind::Dynamic {
                        let (socks, http) = (proxy_address(f, "socks5"), proxy_address(f, "http"));
                        row = row.child(
                            div()
                                .flex()
                                .flex_none()
                                .gap_1()
                                .child(ds::button(SharedString::from(format!("socks-{id}")), Variant::Ghost, BtnSize::Sm, cx).child(ds::icon("copy").size_3p5()).child("SOCKS").on_click(cx.listener(move |_, _, w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(socks.clone()));
                                    ui::notify_ok(w, cx, format!("{socks} disalin"));
                                })))
                                .child(ds::button(SharedString::from(format!("http-{id}")), Variant::Ghost, BtnSize::Sm, cx).child(ds::icon("copy").size_3p5()).child("HTTP").on_click(cx.listener(move |_, _, w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(http.clone()));
                                    ui::notify_ok(w, cx, format!("{http} disalin"));
                                }))),
                        );
                    }
                    row = row.child(div().text_right().tw_xs().map(|d| match &status {
                        Some(s) if s.state == TunnelState::Running => d.child(div().font_weight(FontWeight::MEDIUM).text_color(ds::c(tw::EMERALD600)).child(format!("Berjalan, {} koneksi", s.connections))),
                        Some(s) if s.state == TunnelState::Starting => d.child(div().text_color(ds::c(tw::AMBER500)).child("Menyambung")),
                        Some(s) if s.state == TunnelState::Failed => d.child(div().max_w(px(224.)).truncate().text_color(ds::c(tw::ROSE600)).child(s.message.clone())),
                        _ => d,
                    }));
                    let can = host.is_some();
                    row.child(ds::disabled(ds::switch(SharedString::from(format!("fw-on-{id}")), running, cx), !can).on_click(cx.listener(move |this, _, w, cx| {
                        if !can {
                            return;
                        }
                        if this.running.contains_key(&id) {
                            this.stop(id, cx);
                        } else {
                            this.start(rule.clone(), w, cx);
                        }
                    })))
                    .into_any_element()
                })
                .collect();
            ds::card(cx).children(rows).into_any_element()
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
            .child(ui::page("forwards-scroll", div().child(header).child(body)))
            .children(overlay)
    }
}
