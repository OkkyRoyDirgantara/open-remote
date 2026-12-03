//! Snippets (as in MyRemote): saved scripts as cards. "Jalankan" opens a
//! terminal on each picked host with the script as its first command; the
//! editor is a drawer.

use crate::ds::TwText as _;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::*;

use crate::ds::{self, BtnSize, Variant, tw};
use crate::{state, ui};

/// Asks the workspace to open terminals on hosts that start with a script.
pub struct RunOn(pub Vec<Id>, pub String);

struct Form {
    id: Option<Id>,
    name: Entity<InputState>,
    script: Entity<TextareaState>,
    error: Option<String>,
}

pub struct SnippetsView {
    form: Option<Form>,
    /// The snippet being run, and the hosts picked for it.
    running: Option<(Id, HashSet<Id>)>,
}

impl EventEmitter<RunOn> for SnippetsView {}

impl SnippetsView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        SnippetsView { form: None, running: None }
    }

    /// Opens the editor for a new snippet (the terminal's snippet panel).
    pub fn new_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(None, window, cx);
    }

    fn edit(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let s = id.and_then(|id| state::read(cx, |d| d.snippet(id).cloned()));
        let (name, script) = s.map(|s| (s.name, s.script)).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("mis. Cek disk").default_value(name));
        // Nothing focused, as in MyRemote's drawers (not the page behind it either).
        window.blur(cx);
        self.form = Some(Form { id, name, script: cx.new(|cx| TextareaState::new(window, cx).rows(10).placeholder("df -h\nfree -m").default_value(script)), error: None });
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        let (name, script, id) = (f.name.read(cx).value().to_string(), f.script.read(cx).value().to_string(), f.id);
        match state::update(cx, |d| match id {
            Some(id) => update_snippet(d, id, &name, &script),
            None => create_snippet(d, &name, &script).map(|_| ()),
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
        let name = state::read(cx, |d| d.snippet(id).map(|s| s.name.clone()).unwrap_or_default());
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Hapus snippet?", format!("Snippet \"{name}\" akan dihapus."), "Hapus", move |window, cx| match state::update(cx, |d| delete_snippet(d, id)) {
            Ok(()) => {
                let _ = view.update(cx, |v, cx| {
                    v.form = None;
                    cx.notify();
                });
            }
            Err(e) => ui::notify_error(window, cx, e),
        });
    }

    fn render_overlay(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let weak = cx.entity().downgrade();
        if let Some((sid, picked)) = &self.running {
            let data = state::vault(cx).snapshot().unwrap_or_default();
            let name = data.snippet(*sid).map(|s| s.name.clone()).unwrap_or_default();
            let mut hosts: Vec<Host> = data.hosts.iter().filter(|h| h.has(Protocol::Ssh)).cloned().collect();
            hosts.sort_by_key(|h| h.name.to_lowercase());
            let n = picked.len();
            let body = div().id("run-hosts").max_h(px(320.)).overflow_y_scroll().flex().flex_col().gap_1().children(hosts.into_iter().map(|h| {
                let id = h.id;
                let on = picked.contains(&id);
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .py_0p5()
                    .child(Checkbox::new(SharedString::from(format!("run-{id}"))).checked(on).on_click(cx.listener(move |this, c: &bool, _, cx| {
                        if let Some((_, p)) = this.running.as_mut() {
                            if *c {
                                p.insert(id);
                            } else {
                                p.remove(&id);
                            }
                        }
                        cx.notify();
                    })))
                    .child(div().tw_sm().child(div().text_color(ds::pick(cx, tw::Z200, tw::Z800)).child(h.name.clone())).child(div().tw_xs().text_color(ds::c(tw::Z500)).child(h.address.clone())))
            }));
            let footer = div()
                .flex()
                .gap_2()
                .child(ds::button("run-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                    this.running = None;
                    cx.notify();
                })))
                .child(ds::button_off("run-go", Variant::Primary, BtnSize::Md, n == 0, cx).child(ds::icon("play").size_4()).child(format!("Jalankan di {n} host")).on_click(cx.listener(|this, _, _, cx| {
                    if let Some((sid, picked)) = this.running.take()
                        && !picked.is_empty()
                    {
                        let script = state::read(cx, |d| d.snippet(sid).map(|s| s.script.clone()).unwrap_or_default());
                        let order: Vec<Id> = state::read(cx, |d| {
                            let mut v: Vec<&Host> = d.hosts.iter().filter(|h| picked.contains(&h.id)).collect();
                            v.sort_by_key(|h| h.name.to_lowercase());
                            v.into_iter().map(|h| h.id).collect()
                        });
                        cx.emit(RunOn(order, script));
                    }
                    cx.notify();
                })))
                .into_any_element();
            let w2 = weak.clone();
            let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
                let _ = w2.update(cx, |v, cx| {
                    v.running = None;
                    cx.notify();
                });
            });
            return Some(ds::modal("run", format!("Jalankan {name}"), None, 512., body, Some(footer), close, window, cx).into_any_element());
        }
        let f = self.form.as_ref()?;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(ds::labeled("Nama", true, ds::input(&f.name), None, None, cx))
            .child(ds::labeled("Perintah", true, Textarea::new(&f.script).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).font_family(ds::mono_font()).tw_xs().h(px(176.)), None, None, cx));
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
                d.child(ds::button("s-del", Variant::Ghost, BtnSize::Md, cx).text_color(ds::c(tw::ROSE600)).child(ds::icon("trash").size_4()).child("Hapus").on_click(cx.listener(move |this, _, w, cx| this.delete(id, w, cx))))
            })
            .child(div().flex_1())
            .child(ds::button("s-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                this.form = None;
                cx.notify();
            })))
            .child(ds::button("s-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, _, cx| this.save(cx))))
            .into_any_element();
        let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.form = None;
                cx.notify();
            });
        });
        Some(ds::drawer(if id.is_some() { "Edit snippet" } else { "Snippet baru" }, None, false, body, Some(footer), close, window, cx).into_any_element())
    }
}

impl Render for SnippetsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let mut snippets: Vec<Snippet> = data.snippets.clone();
        snippets.sort_by_key(|s| s.name.to_lowercase());
        let header = ds::page_header(
            "Snippets",
            None,
            ds::button("new-snippet", Variant::Primary, BtnSize::Md, cx).child(ds::icon("plus").size_4()).child("Snippet").on_click(cx.listener(|this, _, w, cx| this.edit(None, w, cx))),
            cx,
        );
        let body = if snippets.is_empty() {
            ds::card(cx).child(ds::empty_state("code", "Belum ada snippet", None, cx)).into_any_element()
        } else {
            let cards: Vec<AnyElement> = snippets
                .iter()
                .map(|s| {
                    let id = s.id;
                    let preview: String = s.script.lines().take(4).collect::<Vec<_>>().join("\n");
                    ds::card(cx)
                        .flex()
                        .flex_col()
                        .p_4()
                        .child(div().flex().items_center().gap_2().child(ds::icon("code").size_4().text_color(ds::c(tw::Z400))).child(div().flex_1().truncate().font_weight(FontWeight::MEDIUM).child(s.name.clone())))
                        .child(div().mt_2().rounded(px(6.)).bg(ds::c(tw::Z950)).p_2().tw_xs().font_family(ds::mono_font()).text_color(ds::c(tw::Z200)).child(preview))
                        .child(
                            div()
                                .mt_3()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(ds::button(SharedString::from(format!("edit-{id}")), Variant::Ghost, BtnSize::Sm, cx).child("Edit").on_click(cx.listener(move |this, _, w, cx| this.edit(Some(id), w, cx))))
                                .child(ds::button(SharedString::from(format!("run-{id}")), Variant::Primary, BtnSize::Sm, cx).child(ds::icon("play").size_3p5()).child("Jalankan").on_click(cx.listener(move |this, _, _, cx| {
                                    this.running = Some((id, HashSet::new()));
                                    cx.notify();
                                }))),
                        )
                        .into_any_element()
                })
                .collect();
            div().grid().grid_cols(ds::md_cols(2)).gap_3().children(cards).into_any_element()
        };
        let overlay = self.render_overlay(window, cx);
        div()
            .size_full()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && (this.form.is_some() || this.running.is_some()) {
                    this.form = None;
                    this.running = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(ui::page("snippets-scroll", div().child(header).child(body)))
            .children(overlay)
    }
}
