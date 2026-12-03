//! A terminal tab, as in MyRemote: up to four panes (the same host again or
//! another), side by side or stacked, typing to all of them (broadcast),
//! the snippet panel, search, the connection log and the font size.

use crate::ds::TwText as _;
use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::{Id, Protocol};

use super::keys::{self, Mods};
use super::{Status, TerminalEvent, TerminalView};
use crate::ds::{self, c, tw};
use crate::state;

pub const MAX_PANES: usize = 4;

pub enum TerminalTabEvent {
    Changed,
    /// The last pane closed.
    Empty,
    /// Split with another host (the workspace makes the session).
    SplitWith(Id),
    /// The snippet panel's +.
    NewSnippet,
    /// "Ganti login" in a pane.
    ChangeLogin(Entity<TerminalView>),
}

pub struct TerminalTab {
    pub panes: Vec<Entity<TerminalView>>,
    pub active: usize,
    rows: bool,
    pub broadcast: bool,
    snippets_open: bool,
    snippet_query: Entity<InputState>,
    log_open: bool,
    picking: bool,
    /// Touch screens: the key bar's sticky Ctrl and Alt.
    mods: Mods,
    /// The key bar brought back on a short screen.
    bar_wanted: bool,
    /// "Pilih teks": the terminal's text, to select with a finger.
    text: Option<(Entity<TextareaState>, usize)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<TerminalTabEvent> for TerminalTab {}

/// MyRemote's `.term-btn`.
fn term_btn(id: impl Into<ElementId>, icon: &str, label: Option<&str>, on: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .h_7()
        .items_center()
        .gap_1p5()
        .rounded(px(6.))
        .px_2()
        .tw_xs()
        .cursor_pointer()
        .when(on, |d| d.bg(c(tw::Z700)).text_color(c(tw::WHITE)))
        .hover(|s| s.bg(c(tw::Z700)).text_color(c(tw::WHITE)))
        .child(ds::icon(icon).size_4())
        .when_some(label, |d, l| d.child(l.to_string()))
}

impl TerminalTab {
    pub fn new(first: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let snippet_query = cx.new(|cx| InputState::new(window, cx).placeholder("Cari snippet"));
        cx.subscribe(&snippet_query, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut this = TerminalTab { panes: Vec::new(), active: 0, rows: false, broadcast: false, snippets_open: false, snippet_query, log_open: false, picking: false, mods: Mods::default(), bar_wanted: false, text: None, _subs: Vec::new() };
        this.push(first, cx);
        this
    }

    fn push(&mut self, pane: Entity<TerminalView>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(&pane, |_, pane, ev: &TerminalEvent, cx| {
            if let TerminalEvent::ChangeLogin = ev {
                cx.emit(TerminalTabEvent::ChangeLogin(pane));
            }
            cx.emit(TerminalTabEvent::Changed);
            cx.notify();
        });
        self._subs.push(sub);
        self._subs.push(cx.observe(&pane, |_, _, cx| cx.notify()));
        // Typed input takes the key bar's sticky Ctrl/Alt, which then let go.
        let weak = cx.entity().downgrade();
        pane.update(cx, |p, _| {
            p.typed = Some(Rc::new(move |data: String, cx: &mut App| {
                weak.update(cx, |t, cx| {
                    let out = keys::with_modifiers(&data, t.mods);
                    if out != data {
                        t.mods = Mods::default();
                        cx.notify();
                    }
                    out
                })
                .unwrap_or(data)
            }));
        });
        self.panes.push(pane);
        self.active = self.panes.len() - 1;
        self.wire_broadcast(cx);
        cx.emit(TerminalTabEvent::Changed);
        cx.notify();
    }

    /// Adds a pane (at most four).
    pub fn add_pane(&mut self, pane: Entity<TerminalView>, cx: &mut Context<Self>) {
        if self.panes.len() < MAX_PANES {
            self.push(pane, cx);
        }
    }

    /// Splits with the active pane's host.
    pub fn split_same(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() >= MAX_PANES {
            return;
        }
        let mut target = self.active_pane().read(cx).target.clone();
        target.startup = None;
        let pane = cx.new(|cx| TerminalView::new(target, window, cx));
        self.add_pane(pane, cx);
    }

    pub fn active_pane(&self) -> &Entity<TerminalView> {
        &self.panes[self.active.min(self.panes.len() - 1)]
    }

    fn close_pane(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.panes.len() {
            return;
        }
        let p = self.panes.remove(ix);
        p.update(cx, |p, _| p.close());
        if self.panes.is_empty() {
            cx.emit(TerminalTabEvent::Empty);
            return;
        }
        self.active = self.active.min(self.panes.len() - 1);
        if self.panes.len() < 2 {
            self.broadcast = false;
        }
        self.wire_broadcast(cx);
        cx.emit(TerminalTabEvent::Changed);
        cx.notify();
    }

    /// Closes every pane (the tab closes).
    pub fn close_all(&mut self, cx: &mut Context<Self>) {
        for p in self.panes.drain(..) {
            p.update(cx, |p, _| p.close());
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let f = self.active_pane().read(cx).focus_handle(cx);
        f.focus(window, cx);
    }

    /// The tab's title (the first pane's).
    pub fn title(&self, cx: &App) -> String {
        self.panes.first().map(|p| p.read(cx).title.clone()).unwrap_or_default()
    }

    /// Connected if any pane is, else the first pane's state.
    pub fn status(&self, cx: &App) -> Status {
        if self.panes.iter().any(|p| p.read(cx).status == Status::Ready) {
            return Status::Ready;
        }
        self.panes.first().map(|p| p.read(cx).status.clone()).unwrap_or(Status::Connecting)
    }

    pub fn session_ids(&self, cx: &App) -> Vec<Id> {
        self.panes.iter().filter_map(|p| p.read(cx).session_id()).collect()
    }

    /// Typing in one pane goes to the others too while broadcast is on.
    fn wire_broadcast(&mut self, cx: &mut Context<Self>) {
        for p in &self.panes {
            let others: Vec<WeakEntity<TerminalView>> = self.panes.iter().filter(|o| o.entity_id() != p.entity_id()).map(|o| o.downgrade()).collect();
            let on = self.broadcast && self.panes.len() > 1;
            p.update(cx, |p, cx| {
                p.broadcast = on.then(|| {
                    Rc::new(move |bytes: &[u8], cx: &mut App| {
                        for o in &others {
                            let _ = o.update(cx, |o, _| {
                                if o.status == Status::Ready {
                                    o.write(bytes.to_vec());
                                }
                            });
                        }
                    }) as Rc<dyn Fn(&[u8], &mut App)>
                });
                cx.notify();
            });
        }
    }

    fn run_snippet(&mut self, script: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Broadcast already copies what the active pane types to the others.
        let pane = self.active_pane().clone();
        pane.update(cx, |p, cx| p.run_script(script, cx));
        self.focus(window, cx);
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let n = self.panes.len();
        let weak = cx.entity().downgrade();
        let pane = self.active_pane().clone();
        let search = pane.read(cx).search_info(cx);
        let size = state::settings(cx).font_size;
        let can_split = n < MAX_PANES;
        div()
            .flex()
            .h_9()
            .flex_none()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(c(tw::Z800))
            .bg(c(tw::Z900))
            .px_2()
            .text_color(c(tw::Z300))
            .child(
                Button::new("split")
                    .tooltip(if ds::touch() { "Split" } else { "Split (Ctrl+Shift+D)" })
                    .ghost()
                    .h_7()
                    .px_2()
                    .tw_xs()
                    .disabled(!can_split)
                    .child(div().flex().items_center().gap_1p5().tw_xs().font_weight(FontWeight::NORMAL).text_color(c(tw::Z300)).child(ds::icon("square-split-horizontal").size_4()).when(!ds::compact(), |d| d.child("Split")))
                    .dropdown_menu(move |menu, _, _| {
                        let (a, b) = (weak.clone(), weak.clone());
                        menu.min_w(px(192.))
                            .item(ds::menu_item("square-split-horizontal", "Host yang sama").on_click(move |_, w, cx| {
                                let _ = a.update(cx, |t, cx| t.split_same(w, cx));
                            }))
                            .item(ds::menu_item("plus", "Host lain").on_click(move |_, _, cx| {
                                let _ = b.update(cx, |t, cx| {
                                    t.picking = true;
                                    cx.notify();
                                });
                            }))
                    }),
            )
            .when(n == 2, |d| {
                d.child(term_btn("layout", if self.rows { "columns-2" } else { "rows-2" }, None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Ubah tata letak").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                    this.rows = !this.rows;
                    cx.notify();
                })))
            })
            .when(n > 1, |d| {
                let on = self.broadcast;
                d.child(
                    term_btn("broadcast", "radio", Some("Broadcast"), false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Ketik ke semua pane").build(w, cx))
                        .when(on, |d| d.bg(c(tw::AMBER500).opacity(0.2)).text_color(c(tw::AMBER300)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.broadcast = !this.broadcast;
                            this.wire_broadcast(cx);
                            cx.notify();
                        })),
                )
            })
            .child(div().mx_1().h_4().w(px(1.)).bg(c(tw::Z700)))
            .child(term_btn("snippets", "code", (!ds::compact()).then_some("Snippets"), self.snippets_open).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Snippets").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                this.snippets_open = !this.snippets_open;
                cx.notify();
            })))
            .when(ds::touch(), |d| {
                d.child(term_btn("select-text", "square-dashed-text", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Pilih teks").build(w, cx)).on_click(cx.listener(|this, _, w, cx| {
                    let text = this.active_pane().read(cx).all_text();
                    // Rows once wrapped: the modal (max-w-5xl) less its padding,
                    // 7.2px a character at 12px.
                    let (outer, inner) = if ds::below_sm() { (8., 16.) } else { (16., 20.) };
                    let cols = ((ds::view_width() - 2. * outer).min(1024.) - 2. * inner) / 7.2;
                    let rows = text.lines().map(|l| (l.chars().count() as f32 / cols.max(1.)).ceil().max(1.) as usize).sum::<usize>().max(1);
                    this.text = Some((cx.new(|cx| TextareaState::new(w, cx).default_value(text)), rows));
                    cx.notify();
                })))
            })
            .child(term_btn("search", "search", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Cari").build(w, cx)).on_click(cx.listener(|this, _, w, cx| {
                let p = this.active_pane().clone();
                let open = p.read(cx).search_info(cx).is_some();
                p.update(cx, |p, cx| if open { p.close_search(w, cx) } else { p.open_search(w, cx) });
                cx.notify();
            })))
            .child(term_btn("clear", "eraser", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Bersihkan layar").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                let p = this.active_pane().clone();
                p.update(cx, |p, cx| p.clear(cx));
            })))
            .child(term_btn("log", "scroll-text", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Log koneksi").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                this.log_open = true;
                cx.notify();
            })))
            .child(div().flex_1())
            .when_some(search, |d, (input, case, regex, count)| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(192.)).child(gpui_kit::component::input::Input::new(&input).context_menu(crate::ds::text_menu).h_7().tw_xs().bg(c(tw::Z800))))
                        .child(div().w(px(56.)).text_center().tw_xs().text_color(c(tw::Z400)).child(count))
                        .child(term_btn("case", "case-sensitive", None, case).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Huruf besar/kecil").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                            let p = this.active_pane().clone();
                            p.update(cx, |p, cx| p.toggle_case(cx));
                        })))
                        .child(term_btn("regex", "regex", None, regex).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Regex").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                            let p = this.active_pane().clone();
                            p.update(cx, |p, cx| p.toggle_regex(cx));
                        })))
                        .child(term_btn("prev", "chevron-up", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Sebelumnya").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                            let p = this.active_pane().clone();
                            p.update(cx, |p, cx| p.step_search(-1, cx));
                        })))
                        .child(term_btn("next", "chevron-down", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Berikutnya").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                            let p = this.active_pane().clone();
                            p.update(cx, |p, cx| p.step_search(1, cx));
                        })))
                        .child(term_btn("close-search", "x", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Tutup").build(w, cx)).on_click(cx.listener(|this, _, w, cx| {
                            let p = this.active_pane().clone();
                            p.update(cx, |p, cx| p.close_search(w, cx));
                        }))),
                )
            })
            .when(Self::bar_auto(), |d| {
                let shown = self.show_bar();
                let tip = if shown { "Sembunyikan bar tombol" } else { "Tampilkan bar tombol" };
                d.child(term_btn("key-bar-toggle", if shown { "panel-bottom-close" } else { "panel-bottom-open" }, None, shown).tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                    this.bar_wanted = !this.show_bar();
                    cx.notify();
                })))
            })
            .child(term_btn("zoom-out", "minus", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Perkecil font").build(w, cx)).on_click(|_, _, cx| state::set_settings(cx, |s| s.font_size = (s.font_size - 1.).max(8.))))
            .child(div().w_6().text_center().tw_xs().child(format!("{size}")))
            .child(term_btn("zoom-in", "plus", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Perbesar font").build(w, cx)).on_click(|_, _, cx| state::set_settings(cx, |s| s.font_size = (s.font_size + 1.).min(32.))))
            .into_any_element()
    }

    /// On its side the key bar makes way for the terminal; the toolbar
    /// brings it back (MyRemote's barAuto).
    fn bar_auto() -> bool {
        ds::touch() && ds::short()
    }

    fn show_bar(&self) -> bool {
        !Self::bar_auto() || self.bar_wanted
    }

    /// A key from the bar to the active pane, as if typed there.
    fn send_key(&mut self, data: String, cx: &mut Context<Self>) {
        self.mods = Mods::default();
        let p = self.active_pane().clone();
        p.update(cx, |p, cx| p.send_key(&data, cx));
        cx.notify();
    }

    /// MyRemote's KeyBar: the keys a phone keyboard lacks. Ctrl and Alt stay
    /// down for the next key, from this bar or from the keyboard.
    fn render_key_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mods = self.mods;
        let moves: [(&str, Option<&str>, &str); 8] = [
            ("ArrowUp", Some("arrow-up"), ""),
            ("ArrowDown", Some("arrow-down"), ""),
            ("ArrowLeft", Some("arrow-left"), ""),
            ("ArrowRight", Some("arrow-right"), ""),
            ("Home", None, "Home"),
            ("End", None, "End"),
            ("PageUp", None, "PgUp"),
            ("PageDown", None, "PgDn"),
        ];
        let special = |id: &'static str, label: Option<&'static str>, icon: Option<&'static str>, cx: &mut Context<Self>| {
            ds::key_btn(SharedString::from(format!("key-{id}")), false)
                .when_some(icon, |d, i| d.child(ds::icon(i).size_4()))
                .when_some(label, |d, l| d.child(l))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let data = keys::special_key(id, this.mods);
                    this.send_key(data, cx);
                }))
        };
        ds::key_bar("key-bar")
            .child(ds::key_btn("key-keyboard", false).child(ds::icon("keyboard").size_4()).on_click(cx.listener(|this, _, w, cx| this.focus(w, cx))))
            .child(special("Escape", Some("Esc"), None, cx))
            .child(special("Tab", Some("Tab"), None, cx))
            .child(ds::key_btn("key-ctrl", mods.ctrl).child("Ctrl").on_click(cx.listener(|this, _, _, cx| {
                this.mods.ctrl = !this.mods.ctrl;
                cx.notify();
            })))
            .child(ds::key_btn("key-alt", mods.alt).child("Alt").on_click(cx.listener(|this, _, _, cx| {
                this.mods.alt = !this.mods.alt;
                cx.notify();
            })))
            .children(moves.into_iter().map(|(id, icon, label)| special(id, (!label.is_empty()).then_some(label), icon, cx)))
            .children(["|", "/", "-", "~", ":", "*"].into_iter().map(|ch| {
                ds::key_btn(SharedString::from(format!("key-char-{ch}")), false).font_family(ds::mono_font()).child(ch).on_click(cx.listener(move |this, _, _, cx| {
                    let data = keys::with_modifiers(ch, this.mods);
                    this.send_key(data, cx);
                }))
            }))
            .children(keys::FUNCTION_KEYS.into_iter().map(|f| special(f, Some(f), None, cx)))
            .into_any_element()
    }

    fn render_snippets(&self, cx: &mut Context<Self>) -> AnyElement {
        let q = self.snippet_query.read(cx).value().to_lowercase();
        let mut list: Vec<(String, String)> = state::read(cx, |d| d.snippets.iter().map(|s| (s.name.clone(), s.script.clone())).collect());
        list.retain(|(n, s)| q.is_empty() || n.to_lowercase().contains(&q) || s.to_lowercase().contains(&q));
        list.sort_by_key(|(n, _)| n.to_lowercase());
        let empty = list.is_empty();
        // Phones: over the terminal at the right (`absolute inset-y-0 right-0
        // max-w-[80%] shadow-2xl`).
        div()
            .w_64()
            .when(ds::compact(), |d| d.absolute().top_0().bottom_0().right_0().max_w(relative(0.8)).shadow_2xl())
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(c(tw::Z800))
            .bg(c(tw::Z900))
            .text_color(c(tw::Z200))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(c(tw::Z800))
                    .p_2()
                    .child(div().flex_1().child(gpui_kit::component::input::Input::new(&self.snippet_query).context_menu(crate::ds::text_menu).h_7().tw_xs().bg(c(tw::Z800))))
                    .child(term_btn("new-snippet", "plus", None, false).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Snippet baru").build(w, cx)).on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalTabEvent::NewSnippet)))),
            )
            .child(
                div()
                    .id("snippet-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_1()
                    .children(list.into_iter().enumerate().map(|(i, (name, script))| {
                        let first = script.lines().next().unwrap_or_default().to_string();
                        div()
                            .id(i)
                            .w_full()
                            .rounded(px(6.))
                            .px_2()
                            .py_1p5()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(tw::Z800)))
                            .child(div().truncate().tw_xs().font_weight(FontWeight::MEDIUM).child(name))
                            .child(div().truncate().text_size(px(11.)).font_family(ds::mono_font()).text_color(c(tw::Z500)).child(first))
                            .on_click(cx.listener(move |this, _, w, cx| this.run_snippet(&script, w, cx)))
                    }))
                    .when(empty, |d| d.child(div().px_2().py_4().text_center().tw_xs().text_color(c(tw::Z500)).child("Belum ada snippet"))),
            )
            .child(div().border_t_1().border_color(c(tw::Z800)).px_2().py_1p5().text_size(px(11.)).text_color(c(tw::Z500)).child(if self.broadcast { "Dijalankan di semua pane" } else { "Dijalankan di pane aktif" }))
            .into_any_element()
    }

    fn render_pane(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.panes[ix];
        let multi = self.panes.len() > 1;
        let (status, name) = {
            let r = p.read(cx);
            (r.status.clone(), r.target.host_name.clone())
        };
        let dot = match status {
            Status::Connecting => c(tw::AMBER400),
            Status::Ready => c(tw::EMERALD500),
            Status::Closed { failed: true, .. } => c(tw::ROSE500),
            Status::Closed { .. } => c(tw::Z400),
        };
        div()
            .id(SharedString::from(format!("pane-{ix}")))
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .size_full()
            // MyRemote asks for an inset ring on the active pane, but the pane's
            // own background covers it: no frame shows there, so none here.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.active != ix {
                        this.active = ix;
                        cx.notify();
                    }
                }),
            )
            .when(multi, |d| {
                d.child(
                    div()
                        .flex()
                        .h_6()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .bg(c(tw::Z900))
                        .px_2()
                        .tw_xs()
                        .text_color(c(tw::Z400))
                        .child(div().size_1p5().rounded_full().bg(dot))
                        .child(div().truncate().child(name))
                        .child(div().flex_1())
                        .child(
                            div()
                                .id(SharedString::from(format!("close-pane-{ix}")))
                                .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Tutup pane").build(w, cx))
                                .rounded(px(4.))
                                .p_0p5()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(tw::Z700)).text_color(c(tw::Z100)))
                                .child(ds::icon("x").size_3())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.close_pane(ix, cx)
                                })),
                        ),
                )
            })
            .child(div().flex_1().min_h_0().child(p.clone()))
            .into_any_element()
    }

    fn render_overlays(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let weak = cx.entity().downgrade();
        if self.log_open {
            let p = self.active_pane().read(cx);
            let lines: Vec<or_remote::LogLine> = p.log_lines().to_vec();
            let host = p.target.host_name.clone();
            let text: String = lines.iter().map(|l| format!("{:>6} ms  {}", l.at_ms, l.text)).collect::<Vec<_>>().join("\n");
            // Hints are in the UI font (font-sans).
            let sans = gpui_kit::component::Theme::global(cx).font_family.clone();
            let body = div()
                .id("log-list")
                // max-h-[60vh] at the app's 900px.
                .max_h(px(540.))
                .overflow_y_scroll()
                .rounded(px(6.))
                .bg(c(tw::Z900))
                .border_1()
                .border_color(c(tw::Z800))
                .p_3()
                .tw_xs()
                .line_height(relative(1.625))
                .font_family(ds::mono_font())
                .when(lines.is_empty(), |d| d.child(div().text_color(c(tw::Z500)).child("Belum ada log")))
                .children(lines.iter().map(|l| {
                    let (dot, color) = match l.level {
                        or_remote::LogLevel::Ok => (c(tw::EMERALD500), c(tw::Z100)),
                        or_remote::LogLevel::Warn => (c(tw::AMBER400), c(tw::AMBER200)),
                        or_remote::LogLevel::Error => (c(tw::ROSE500), c(tw::ROSE300)),
                        or_remote::LogLevel::Info => (c(tw::Z500), c(tw::Z300)),
                    };
                    div().flex().gap_3().child(div().w(px(56.)).flex_none().text_right().text_color(c(tw::Z500)).child(format!("{} ms", l.at_ms))).child(div().mt(px(7.)).size_1p5().flex_none().rounded_full().bg(dot)).child(div().min_w_0().text_color(color).child(l.text.clone()).when_some(l.hint.clone(), |d, h| d.child(div().font_family(sans.clone()).text_color(c(tw::Z400)).child(h))))
                }));
            let footer = (!lines.is_empty()).then(|| {
                ds::button("copy-log", ds::Variant::Secondary, ds::BtnSize::Md, cx)
                    .child(ds::icon("copy").size_4())
                    .child("Salin log")
                    .on_click(move |_, w, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        crate::ui::notify_ok(w, cx, "Log disalin");
                    })
                    .into_any_element()
            });
            let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
                let _ = weak.update(cx, |t, cx| {
                    t.log_open = false;
                    cx.notify();
                });
            });
            return Some(ds::modal("conn-log", format!("Log koneksi {host}"), None, 1024., body, footer, close, window, cx).into_any_element());
        }
        if let Some((text, rows)) = self.text.clone() {
            // A <pre> to select with a finger: read-only text that wraps,
            // max-h-[60vh]. The textarea's own padding (10px, 8px) is pulled
            // out, so the text lines up with the title like the <pre>.
            let h = (rows as f32 * 16.).min(ds::view_height() * 0.6);
            let body = div().child(
                Textarea::new(&text).readonly(true).appearance(false).context_menu(crate::ds::text_menu).font_family(ds::mono_font()).tw_xs().h(px(h + 16.)).mx(px(-10.)).my(px(-8.)),
            );
            let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
                let _ = weak.update(cx, |t, cx| {
                    t.text = None;
                    cx.notify();
                });
            });
            return Some(ds::modal("select-text", "Pilih teks", None, 1024., body, None, close, window, cx).into_any_element());
        }
        if self.picking {
            let mut hosts: Vec<(Id, String, String)> = state::read(cx, |d| d.hosts.iter().filter(|h| h.has(Protocol::Ssh)).map(|h| (h.id, h.name.clone(), h.address.clone())).collect());
            hosts.sort_by_key(|h| h.1.to_lowercase());
            let hov = ds::hover(cx);
            let body = div().id("pick-host").max_h(px(320.)).overflow_y_scroll().flex().flex_col().gap_1().children(hosts.into_iter().map(|(id, name, addr)| {
                div()
                    .id(SharedString::from(format!("pick-{id}")))
                    .flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .px_2()
                    .py_1p5()
                    .tw_sm()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hov))
                    .child(name)
                    .child(div().tw_xs().font_family(ds::mono_font()).text_color(c(tw::Z500)).child(addr))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picking = false;
                        cx.emit(TerminalTabEvent::SplitWith(id));
                        cx.notify();
                    }))
            }));
            let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
                let _ = weak.update(cx, |t, cx| {
                    t.picking = false;
                    cx.notify();
                });
            });
            return Some(ds::modal("pick", "Split dengan host lain", None, 384., body, None, close, window, cx).into_any_element());
        }
        None
    }
}

impl Render for TerminalTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toolbar = self.render_toolbar(cx);
        let n = self.panes.len();
        let panes: Vec<AnyElement> = (0..n).map(|i| self.render_pane(i, cx)).collect();
        let grid = div().grid().min_w_0().flex_1().gap_px().bg(c(tw::Z800)).map(|d| match n {
            1 => d.grid_cols(1),
            2 if self.rows => d.grid_cols(1).grid_rows(2),
            2 => d.grid_cols(2),
            _ => d.grid_cols(2).grid_rows(2),
        });
        let snippets = self.snippets_open.then(|| self.render_snippets(cx));
        let key_bar = (ds::touch() && self.show_bar()).then(|| self.render_key_bar(cx));
        let overlay = self.render_overlays(window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(tw::Z950))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && (this.log_open || this.picking || this.text.is_some()) {
                    this.log_open = false;
                    this.picking = false;
                    this.text = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(toolbar)
            .child(div().relative().flex().flex_1().min_h_0().child(grid.children(panes)).children(snippets))
            .children(key_bar)
            .children(overlay)
    }
}

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
