//! The command palette (Ctrl+K) and the new tab picker (the + of the tab
//! strip, Ctrl+Shift+T), laid out like MyRemote's CommandPalette and
//! NewTabPicker: search a host, or type an address, and it opens.

use crate::ds::TwText as _;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::grant::SessionKind;
use or_vault::model::{Host, Protocol};

use crate::ds::{self, tw};
use crate::quick;
use crate::state;
use crate::views::workspace::{Page, Workspace};

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// Where it shows: centred near the top, or under the + of the tab strip.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Palette,
    Picker(Point<Pixels>),
}

struct Row {
    label: String,
    sub: Option<String>,
    icon: &'static str,
    /// Drawn as the host's avatar.
    host: bool,
    /// The protocol buttons of a host row (and Editor).
    buttons: Vec<(&'static str, Run)>,
    run: Run,
}

#[derive(Default)]
struct Section {
    title: Option<&'static str>,
    note: Option<&'static str>,
    rows: Vec<Row>,
}

pub struct Palette {
    pub mode: Mode,
    input: Entity<InputState>,
    index: usize,
    ws: WeakEntity<Workspace>,
    scroll: ScrollHandle,
    _keys: Subscription,
}

/// Asks the workspace to take the palette away.
pub struct Dismiss;

impl EventEmitter<Dismiss> for Palette {}

fn kinds(h: &Host) -> Vec<SessionKind> {
    let mut v = Vec::new();
    for p in &h.protocols {
        match p.protocol {
            Protocol::Ssh => v.extend([SessionKind::Ssh, SessionKind::Sftp]),
            Protocol::Rdp => v.push(SessionKind::Rdp),
            Protocol::Vnc => v.push(SessionKind::Vnc),
        }
    }
    v
}

fn proto_icon(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "square-terminal",
        Protocol::Rdp | Protocol::Vnc => "monitor",
    }
}

fn proto_label(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "SSH",
        Protocol::Rdp => "RDP",
        Protocol::Vnc => "VNC",
    }
}

fn kind_of(key: &str) -> Option<SessionKind> {
    Some(match key {
        "ssh" => SessionKind::Ssh,
        "sftp" => SessionKind::Sftp,
        "rdp" => SessionKind::Rdp,
        "vnc" => SessionKind::Vnc,
        _ => return None,
    })
}

/// Name, address or a tag contains the search text.
fn matches(h: &Host, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    q.is_empty() || h.name.to_lowercase().contains(&q) || h.address.to_lowercase().contains(&q) || h.tags.iter().any(|t| t.to_lowercase().contains(&q))
}

/// Typed text that looks like an address, as a quick connection per
/// protocol.
fn quick_options(q: &str) -> Vec<(Protocol, String, quick::Target)> {
    if !quick::looks_like_address(q) {
        return Vec::new();
    }
    let t = q.trim();
    let address = t.find("://").map_or(t, |i| &t[i + 3..]).to_string();
    [Protocol::Ssh, Protocol::Rdp, Protocol::Vnc]
        .into_iter()
        .filter_map(|p| quick::parse(&format!("{}://{address}", p.key()), None).map(|t| (p, address.clone(), t)))
        .collect()
}

impl Palette {
    pub fn new(mode: Mode, ws: WeakEntity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = match mode {
            Mode::Palette => "Cari host atau perintah, atau ketik IP",
            Mode::Picker(_) => "Cari host atau ketik alamat",
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                this.index = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.run_selected(window, cx),
            _ => {}
        })
        .detach();
        // The input moves its cursor with the arrows and keeps Esc: take
        // them first while it has focus.
        let me = cx.entity().downgrade();
        let focus = input.read(cx).focus_handle(cx);
        let keys = cx.intercept_keystrokes(move |ev, window, cx| {
            let k = &ev.keystroke;
            if k.modifiers.modified() || !focus.is_focused(window) {
                return;
            }
            let step = match k.key.as_str() {
                "up" => -1,
                "down" => 1,
                "escape" => 0,
                _ => return,
            };
            let _ = me.update(cx, |this, cx| {
                if step == 0 {
                    cx.emit(Dismiss);
                } else {
                    this.step(step, cx);
                }
            });
            cx.stop_propagation();
        });
        Palette { mode, input, index: 0, ws, scroll: ScrollHandle::new(), _keys: keys }
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    fn step(&mut self, d: isize, cx: &mut Context<Self>) {
        let n = self.sections(cx).iter().map(|s| s.rows.len()).sum::<usize>();
        if n > 0 {
            self.index = (self.index as isize + d).clamp(0, n as isize - 1) as usize;
            self.scroll.scroll_to_item(self.index);
            cx.notify();
        }
    }

    fn run_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run = self.sections(cx).into_iter().flat_map(|s| s.rows).nth(self.index).map(|r| r.run);
        if let Some(run) = run {
            self.launch(run, window, cx);
        }
    }

    fn launch(&mut self, run: Run, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(Dismiss);
        window.defer(cx, move |w, cx| run(w, cx));
    }

    /// A closure on the workspace.
    fn on_ws(&self, f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) -> Run {
        let ws = self.ws.clone();
        Rc::new(move |w, cx| {
            let _ = ws.update(cx, |this, cx| f(this, w, cx));
        })
    }

    fn connect(&self, id: or_vault::Id, kind: SessionKind) -> Run {
        self.on_ws(move |this, w, cx| this.connect(id, kind, None, w, cx))
    }

    fn sections(&self, cx: &App) -> Vec<Section> {
        let q = self.query(cx);
        match self.mode {
            Mode::Palette => self.palette_sections(&q, cx),
            Mode::Picker(_) => self.picker_sections(&q, cx),
        }
    }

    fn quick_rows(&self, q: &str, palette: bool) -> Vec<Row> {
        quick_options(q)
            .into_iter()
            .map(|(p, address, t)| Row {
                label: if palette { format!("Konek cepat {} ke {address}", proto_label(p)) } else { format!("{} ke {address}", proto_label(p)) },
                sub: None,
                icon: proto_icon(p),
                host: false,
                buttons: Vec::new(),
                run: self.on_ws(move |this, w, cx| this.quick_connect(t.clone(), w, cx)),
            })
            .collect()
    }

    fn quick_dialog(&self, q: &str) -> Row {
        let q = q.trim().to_string();
        Row { label: "Koneksi cepat".into(), sub: None, icon: "zap", host: false, buttons: Vec::new(), run: self.on_ws(move |this, w, cx| this.open_quick(q.clone(), w, cx)) }
    }

    fn new_host(&self) -> Row {
        Row { label: "Host baru".into(), sub: None, icon: "plus", host: false, buttons: Vec::new(), run: self.on_ws(|this, _, cx| this.new_host(cx)) }
    }

    fn palette_sections(&self, q: &str, cx: &App) -> Vec<Section> {
        let s = q.trim().to_lowercase();
        let mut hosts: Vec<Host> = state::read(cx, |d| d.hosts.iter().filter(|h| matches(h, &s)).cloned().collect());
        hosts.sort_by_key(|h| h.name.to_lowercase());
        let mut rows = self.quick_rows(q, true);
        let host_rows = hosts.iter().flat_map(|h| {
            kinds(h).into_iter().map(move |k| (h.id, k, h.name.clone(), format!("{}, {}", k.label(), h.address), crate::views::hosts::host_icon(h)))
        });
        // Host rows show the host's avatar (MyRemote's HostAvatar), whatever the protocol.
        for (id, k, name, sub, icon) in host_rows.take(30) {
            rows.push(Row { label: name, sub: Some(sub), icon, host: true, buttons: Vec::new(), run: self.connect(id, k) });
        }
        let actions: Vec<(&str, &'static str, Run)> = vec![
            ("Host baru", "plus", self.on_ws(|this, _, cx| this.new_host(cx))),
            ("Kunci SSH baru", "key-round", self.on_ws(|this, w, cx| this.new_key(w, cx))),
            ("Snippet baru", "code", self.on_ws(|this, w, cx| this.new_snippet(w, cx))),
            ("Port forwarding", "arrow-right-left", self.on_ws(|this, _, cx| this.open_page(Page::Forwards, cx))),
            ("Pengaturan", "settings", self.on_ws(|this, _, cx| this.open_page(Page::Settings, cx))),
            ("Asisten AI", "bot", self.on_ws(|this, w, cx| this.show_assistant(w, cx))),
            ("Kunci vault", "lock", self.on_ws(|this, _, cx| this.lock(cx))),
        ];
        for (label, icon, run) in actions {
            if s.is_empty() || label.to_lowercase().contains(&s) {
                rows.push(Row { label: label.into(), sub: None, icon, host: false, buttons: Vec::new(), run });
            }
        }
        rows.push(self.quick_dialog(q));
        vec![Section { rows, ..Default::default() }]
    }

    fn picker_sections(&self, q: &str, cx: &App) -> Vec<Section> {
        let s = q.trim();
        let (mut hosts, recent): (Vec<Host>, Vec<(or_vault::Id, SessionKind)>) = state::read(cx, |d| {
            let hosts: Vec<Host> = d.hosts.iter().filter(|h| !h.protocols.is_empty()).cloned().collect();
            let mut recent: Vec<(or_vault::Id, SessionKind)> = Vec::new();
            let mut sessions: Vec<_> = d.sessions.iter().filter(|r| r.purpose == "terminal").collect();
            sessions.sort_by_key(|r| std::cmp::Reverse(r.started_at));
            for r in sessions {
                if let (Some(h), Some(k)) = (r.host_id, kind_of(&r.protocol))
                    && !recent.contains(&(h, k))
                {
                    recent.push((h, k));
                }
            }
            (hosts, recent)
        });
        let preferred = |h: &Host| -> Option<SessionKind> {
            let avail = kinds(h);
            recent.iter().find(|(id, k)| *id == h.id && avail.contains(k)).map(|(_, k)| *k).or_else(|| {
                [SessionKind::Ssh, SessionKind::Rdp, SessionKind::Vnc, SessionKind::Sftp].into_iter().find(|k| avail.contains(k))
            })
        };
        let mut out = Vec::new();
        let quick = self.quick_rows(s, false);
        let has_quick = !quick.is_empty();
        if has_quick {
            out.push(Section { rows: quick, ..Default::default() });
        }
        if s.is_empty() {
            let rows: Vec<Row> = recent
                .iter()
                .filter_map(|(id, k)| hosts.iter().find(|h| h.id == *id && kinds(h).contains(k)).map(|h| (h, *k)))
                .take(6)
                .map(|(h, k)| Row { label: h.name.clone(), sub: Some(format!("{}, {}", k.label(), h.address)), icon: crate::views::hosts::host_icon(h), host: true, buttons: Vec::new(), run: self.connect(h.id, k) })
                .collect();
            if !rows.is_empty() {
                out.push(Section { title: Some("Terakhir"), rows, ..Default::default() });
            }
        }
        hosts.retain(|h| matches(h, s));
        hosts.sort_by_key(|h| h.name.to_lowercase());
        if !hosts.is_empty() {
            let rows = hosts
                .iter()
                .map(|h| {
                    let id = h.id;
                    let mut buttons: Vec<(&'static str, Run)> = kinds(h).into_iter().map(|k| (k.label(), self.connect(id, k))).collect();
                    if h.has(Protocol::Ssh) {
                        buttons.push(("Editor", self.on_ws(move |this, w, cx| this.open_code(id, String::new(), None, w, cx))));
                    }
                    let run = match preferred(h) {
                        Some(k) => self.connect(id, k),
                        None => Rc::new(|_: &mut Window, _: &mut App| {}),
                    };
                    Row { label: h.name.clone(), sub: Some(h.address.clone()), icon: crate::views::hosts::host_icon(h), host: true, buttons, run }
                })
                .collect();
            out.push(Section { title: Some(if s.is_empty() { "Semua host" } else { "Host" }), rows, ..Default::default() });
        } else if !has_quick {
            out.push(Section { note: Some(if s.is_empty() { "Belum ada host" } else { "Tidak ada host yang cocok" }), ..Default::default() });
        }
        out.push(Section { rows: vec![self.quick_dialog(s), self.new_host()], ..Default::default() });
        out
    }

    fn render_row(&self, row: Row, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let dk = ds::dark(cx);
        let selected = i == self.index;
        let palette = self.mode == Mode::Palette;
        let run = row.run.clone();
        let lead = if row.host {
            ds::avatar(row.icon, ds::AvatarSize::Sm, cx).into_any_element()
        } else if palette {
            ds::icon(row.icon).size_4().into_any_element()
        } else {
            div().flex().flex_none().size_7().items_center().justify_center().child(ds::icon(row.icon).size_4().text_color(ds::c(tw::Z500))).into_any_element()
        };
        let base = div()
            .id(("palette-row", i))
            .flex()
            .w_full()
            .items_center()
            .gap_3()
            .rounded_lg()
            .px_3()
            .tw_sm()
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.index != i {
                    this.index = i;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, w, cx| this.launch(run.clone(), w, cx)))
            .child(lead);
        if palette {
            let sub_fg = if selected { ds::pick(cx, tw::Z300, tw::Z600) } else { ds::c(tw::Z500) };
            base.py_2()
                .map(|d| {
                    if selected {
                        d.bg(ds::pick(cx, tw::Z700, tw::Z200)).text_color(ds::pick(cx, tw::WHITE, tw::Z900))
                    } else {
                        d.hover(move |s| s.bg(if dk { ds::c(tw::Z800) } else { ds::c(tw::Z100) }))
                    }
                })
                .child(div().flex_1().min_w_0().truncate().child(row.label))
                .when_some(row.sub, |d, s| d.child(div().flex_none().max_w(px(220.)).truncate().tw_xs().text_color(sub_fg).child(s)))
                .into_any_element()
        } else {
            let buttons = row.buttons.into_iter().enumerate().map(|(b, (label, run))| {
                let tip = if label == "Editor" { "Buka folder home di editor".to_string() } else { format!("Buka {label}") };
                div()
                    .id(SharedString::from(format!("pick-{i}-{b}")))
                    .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(ds::pick(cx, tw::Z700, tw::Z200))
                    .px_1p5()
                    .py_0p5()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(ds::pick(cx, tw::Z300, tw::Z600))
                    .hover(move |s| s.bg(if dk { ds::c(tw::Z700) } else { ds::c(tw::Z200) }).text_color(if dk { ds::c(tw::WHITE) } else { ds::c(tw::Z900) }))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.launch(run.clone(), w, cx)
                    }))
                    .child(label)
            });
            base.py_1p5()
                .when(selected, |d| d.bg(ds::pick(cx, tw::Z800, tw::Z100)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_color(ds::pick(cx, tw::Z100, tw::Z900)).child(row.label))
                        .when_some(row.sub, |d, s| d.child(div().truncate().tw_xs().text_color(ds::c(tw::Z500)).child(s))),
                )
                .child(div().flex().flex_none().gap_1().children(buttons))
                .into_any_element()
        }
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dk = ds::dark(cx);
        let sections = self.sections(cx);
        let total: usize = sections.iter().map(|s| s.rows.len()).sum();
        if self.index >= total {
            self.index = total.saturating_sub(1);
        }
        let palette = self.mode == Mode::Palette;
        let mut list = div().id("palette-list").track_scroll(&self.scroll).p_1().overflow_y_scroll();
        let mut i = 0;
        for (si, sec) in sections.into_iter().enumerate() {
            if si > 0 && sec.title.is_none() && sec.note.is_none() {
                list = list.child(div().mx_2().my_1().h_px().bg(ds::pick(cx, tw::Z800, tw::Z200)));
            }
            if let Some(t) = sec.title {
                list = list.child(div().px_3().pt_2().pb_1().tw_xs().font_weight(FontWeight::MEDIUM).text_color(ds::c(tw::Z500)).child(t));
            }
            if let Some(n) = sec.note {
                list = list.child(div().px_3().py_3().tw_sm().text_color(ds::c(tw::Z500)).child(n));
            }
            for row in sec.rows {
                list = list.child(self.render_row(row, i, cx));
                i += 1;
            }
        }
        if total == 0 {
            list = list.child(div().px_3().py_6().text_center().tw_sm().text_color(ds::c(tw::Z500)).child("Tidak ada hasil"));
        }
        let search = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(ds::pick(cx, tw::Z800, tw::Z200))
            .h(if palette { px(49.) } else { px(45.) })
            .px(if palette { px(16.) } else { px(12.) })
            .child(ds::icon("search").size_4().flex_none().text_color(ds::c(tw::Z400)))
            .child(div().flex_1().min_w_0().child(Input::new(&self.input).context_menu(crate::ds::text_menu).appearance(false).px_0().tw_sm()));
        let panel = div()
            .id("palette")
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_xl()
            .bg(ds::pick(cx, tw::Z900, tw::WHITE))
            .shadow_2xl()
            .border_1()
            .border_color(if dk { ds::c(tw::Z700) } else { ds::ca(tw::Z900, 0.1) })
            .occlude()
            .child(search);
        let size = window.viewport_size();
        let layer = match self.mode {
            Mode::Palette => {
                let top = f32::from(size.height) * if f32::from(size.width) < 640. { 0.06 } else { 0.12 };
                div()
                    .id("palette-backdrop")
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_start()
                    .px_2()
                    .pt(px(top))
                    .bg(ds::ca(tw::Z950, 0.4))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(Dismiss)))
                    .child(panel.w_full().max_w(px(576.)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(list.max_h(px(384.))))
                    .into_any_element()
            }
            Mode::Picker(at) => {
                let width = (f32::from(size.width) - 16.).min(440.);
                let left = f32::from(at.x).min(f32::from(size.width) - width - 8.).max(8.);
                let max_h = (f32::from(size.height) - f32::from(at.y) - 16.).max(240.);
                div()
                    .absolute()
                    .left(px(left))
                    .top(at.y)
                    .w(px(width))
                    .max_h(px(max_h))
                    .flex()
                    .flex_col()
                    .child(
                        panel
                            .max_h(px(max_h))
                            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(Dismiss)))
                            .child(list.flex_1().min_h_0()),
                    )
                    .into_any_element()
            }
        };
        ds::window_layer(window, layer)
    }
}
