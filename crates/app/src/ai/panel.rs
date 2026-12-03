//! The assistant's panel beside the tabs (Ctrl+Shift+L): the chats, the
//! provider and model, the conversation with the tools it used, and the
//! message box (optionally with what the active terminal shows). Also the
//! approval dialog that AI requests wait on.

use crate::ds::TwText as _;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use base64::Engine;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_ai::{Message, Part, ToolCall, ToolResult};

use gpui_kit::component::IndexPath;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::component::tooltip::Tooltip;

use super::{Decision, Hub, hub};
use crate::ds::{self, tw};
use crate::views::workspace::Workspace;
use crate::{state, ui};

pub struct AiPanel {
    workspace: WeakEntity<Workspace>,
    input: Entity<TextareaState>,
    model: Entity<InputState>,
    /// The provider's models, suggested under the model field (MyRemote's
    /// datalist).
    model_list: Entity<ListState<ModelList>>,
    /// The provider those models are of.
    models_of: String,
    provider: String,
    /// Model typed for each provider (kept while the app runs).
    models: HashMap<String, String>,
    attach: bool,
    expanded: HashSet<String>,
    images: HashMap<String, Arc<Image>>,
    scroll: ScrollHandle,
    last_len: usize,
}

impl AiPanel {
    pub fn new(workspace: WeakEntity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).rows(3).submit_on_enter(true).placeholder("Tulis pesan"));
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
            // Kirim is enabled once there is text.
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        let model = cx.new(|cx| InputState::new(window, cx).placeholder("model"));
        cx.subscribe(&model, |_, _, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                cx.notify()
            }
        })
        .detach();
        let model_list = cx.new(|cx| ListState::new(ModelList { input: model.clone(), all: Vec::new(), items: Vec::new(), selected: None }, window, cx));
        let h = hub(cx);
        cx.observe(&h, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        let s = state::state(cx).model.clone();
        cx.observe(&s, |_, _, cx| cx.notify()).detach();
        let mut this = AiPanel {
            workspace,
            input,
            model,
            model_list,
            models_of: String::new(),
            provider: String::new(),
            models: HashMap::new(),
            attach: false,
            expanded: HashSet::new(),
            images: HashMap::new(),
            scroll: ScrollHandle::new(),
            last_len: 0,
        };
        this.pick_default(window, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let f = self.input.read(cx).focus_handle(cx);
        f.focus(window, cx);
    }

    /// Keeps the provider and model valid (a deleted provider, the
    /// default after the first one is added).
    fn pick_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ai = state::settings(cx).ai.clone();
        if ai.providers.iter().any(|p| p.id == self.provider) {
            return;
        }
        let p = ai.providers.iter().find(|p| p.id == ai.default_provider).or(ai.providers.first()).cloned();
        self.provider = p.as_ref().map(|p| p.id.clone()).unwrap_or_default();
        let m = p.map(|p| p.model).unwrap_or_default();
        self.model.update(cx, |i, cx| i.set_value(m, window, cx));
    }

    /// Fetches the provider's models for the suggestions (once per
    /// provider; also checks it can be reached).
    fn load_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.models_of == self.provider {
            return;
        }
        self.models_of = self.provider.clone();
        let Some(p) = state::settings(cx).ai.providers.iter().find(|p| p.id == self.provider).cloned() else { return };
        let key = crate::secrets::load(&super::provider_secret(&p.id)).unwrap_or_default();
        let rx = or_remote::spawn(async move { or_ai::list_models(&p, &key).await.unwrap_or_default() });
        let list = self.model_list.clone();
        cx.spawn_in(window, async move |_, cx| {
            let models = rx.await.unwrap_or_default();
            let _ = list.update_in(cx, |l, window, cx| {
                l.delegate_mut().all = models;
                let q = l.delegate().input.read(cx).value().to_string();
                l.delegate_mut().perform_search(&q, window, cx).detach();
                cx.notify();
            });
        })
        .detach();
    }

    fn set_provider(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.model.read(cx).value().to_string();
        self.models.insert(self.provider.clone(), cur);
        let default = state::settings(cx).ai.providers.iter().find(|p| p.id == id).map(|p| p.model.clone()).unwrap_or_default();
        let m = self.models.get(&id).cloned().filter(|m| !m.is_empty()).unwrap_or(default);
        self.provider = id;
        self.model_list.update(cx, |l, _| {
            l.delegate_mut().all.clear();
            l.delegate_mut().items.clear();
        });
        self.model.update(cx, |i, cx| i.set_value(m, window, cx));
        cx.notify();
    }

    /// Scrolls down when the conversation grows.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let h = hub(cx).read(cx);
        let len = h.current.as_ref().and_then(|id| h.chats.get(id)).map_or(0, |c| c.messages.len()) + h.current.as_ref().and_then(|id| h.live.get(id)).map_or(0, |l| l.results.len());
        if len != self.last_len {
            self.last_len = len;
            self.scroll.scroll_to_bottom();
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let context = if self.attach { self.workspace.upgrade().and_then(|w| w.read(cx).active_terminal(cx)).map(|(_, t)| t) } else { None };
        let model = self.model.read(cx).value().to_string();
        let provider = self.provider.clone();
        let res = hub(cx).update(cx, |h, cx| h.send(text, context, provider, model, cx));
        match res {
            Ok(()) => {
                self.input.update(cx, |i, cx| i.set_value("", window, cx));
                self.attach = false;
                self.scroll.scroll_to_bottom();
            }
            Err(e) => ui::notify_error(window, cx, e),
        }
        cx.notify();
    }

    fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        hub(cx).update(cx, |h, cx| h.select(None, cx));
        self.focus(window, cx);
    }

    fn image(&mut self, key: &str, data: &str) -> Option<Arc<Image>> {
        if let Some(i) = self.images.get(key) {
            return Some(i.clone());
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
        let img = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
        self.images.insert(key.to_string(), img.clone());
        Some(img)
    }

    fn render_tool(&mut self, call: &ToolCall, result: Option<&ToolResult>, running: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = call.id.clone();
        let open = self.expanded.contains(&id);
        let image = result.and_then(|r| {
            r.parts.iter().find_map(|p| match p {
                Part::Image { data, .. } => Some(data.clone()),
                _ => None,
            })
        });
        let image = image.and_then(|d| self.image(&id, &d));
        let text: Option<String> = result.map(|r| r.parts.iter().filter_map(|p| if let Part::Text { text } = p { Some(text.as_str()) } else { None }).collect::<Vec<_>>().join("\n"));
        let failed = result.is_some_and(|r| r.is_error);
        let line = ds::border(cx);
        let lead = if running {
            ds::spinner(px(14.)).into_any_element()
        } else {
            ds::icon(if open { "chevron-down" } else { "chevron-right" }).size_3p5().flex_none().text_color(ds::c(tw::Z400)).into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(line)
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("tool-{id}")))
                    .flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .tw_xs()
                    .cursor_pointer()
                    .child(div().flex_none().text_color(ds::c(tw::Z400)).child(lead))
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(tool_name(&call.name)))
                    .child(div().flex_1().min_w_0().truncate().font_family(ds::mono_font()).text_color(ds::c(tw::Z500)).child(tool_summary(call)))
                    .when(failed, |d| d.child(div().flex_none().text_color(ds::c(tw::ROSE600)).child("gagal")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&id) {
                            this.expanded.insert(id.clone());
                        }
                        cx.notify();
                    })),
            )
            .when_some(text.filter(|_| open), |d, t| {
                d.child(
                    div()
                        .id(SharedString::from(format!("tool-out-{}", call.id)))
                        .max_h(px(288.))
                        .overflow_y_scroll()
                        .border_t_1()
                        .border_color(line)
                        .px_3()
                        .py_2()
                        .tw_xs()
                        .font_family(ds::mono_font())
                        .when(failed, |d| d.text_color(ds::c(tw::ROSE600)))
                        .child(t),
                )
            })
            .when_some(image, |d, img| d.child(div().border_t_1().border_color(line).bg(ds::c(tw::Z950)).child(gpui_kit::img(img).w_full().max_h(px(192.)).object_fit(ObjectFit::Contain))))
            .into_any_element()
    }

    /// MyRemote's answer: Markdown, with code blocks that have Salin and
    /// Kirim ke terminal.
    fn render_answer(&self, key: String, text: &str) -> AnyElement {
        let ws = self.workspace.clone();
        let parts = split_code(text);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(parts.into_iter().enumerate().map(|(n, (lang, body))| match lang {
                None => TextView::markdown(SharedString::from(format!("{key}-{n}")), body).selectable(true).into_any_element(),
                Some(lang) => {
                    let btn = |id: String, label: &'static str| {
                        div().id(SharedString::from(id)).rounded(px(4.)).px_1p5().py_0p5().cursor_pointer().hover(|s| s.bg(ds::c(tw::Z800)).text_color(ds::c(tw::Z100))).child(label)
                    };
                    let (c1, c2, ws) = (body.clone(), body.clone(), ws.clone());
                    div()
                        .overflow_hidden()
                        .rounded_lg()
                        .bg(ds::c(tw::Z950))
                        .text_color(ds::c(tw::Z100))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .border_b_1()
                                .border_color(ds::c(tw::Z800))
                                .px_2()
                                .py_1()
                                .tw_xs()
                                .text_color(ds::c(tw::Z400))
                                .child(div().flex_1().font_family(ds::mono_font()).child(lang))
                                .child(btn(format!("{key}-{n}-copy"), "Salin").on_click(move |_, w, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(c1.clone()));
                                    ui::notify_ok(w, cx, "Disalin");
                                }))
                                .child(btn(format!("{key}-{n}-send"), "Kirim ke terminal").on_click(move |_, w, cx| {
                                    let sent = ws.update(cx, |ws, cx| ws.send_to_terminal(c2.clone(), w, cx)).unwrap_or(false);
                                    if !sent {
                                        ui::notify_error(w, cx, "Buka terminal dulu, lalu kirim lagi");
                                    }
                                })),
                        )
                        .child(div().id(SharedString::from(format!("{key}-{n}-code"))).overflow_x_scroll().p_3().font_family(ds::mono_font()).tw_xs().whitespace_nowrap().child(div().flex().flex_col().children(body.lines().map(|l| div().child(if l.is_empty() { " ".to_string() } else { l.to_string() })))))
                        .into_any_element()
                }
            }))
            .into_any_element()
    }

    fn render_messages(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let h = hub(cx).read(cx);
        let Some(id) = h.current.clone() else { return Vec::new() };
        let Some(chat) = h.chats.get(&id).cloned() else { return Vec::new() };
        let live = h.live.get(&id).cloned();
        let running = h.running(&id);
        let mut out = Vec::new();
        for (i, m) in chat.messages.iter().enumerate() {
            match m {
                Message::User { parts } => {
                    let text = parts.iter().find_map(|p| if let Part::Text { text } = p { Some(text.clone()) } else { None }).unwrap_or_default();
                    let with_context = parts.len() > 1;
                    out.push(
                        div()
                            .ml_8()
                            .rounded_lg()
                            .bg(ds::pick(cx, tw::Z800, tw::Z100))
                            .px_3()
                            .py_2()
                            .child(text)
                            .when(with_context, |d| d.child(div().mt_1().flex().items_center().gap_1().tw_xs().text_color(ds::c(tw::Z500)).child(ds::icon("square-terminal").size_3()).child("dengan isi terminal")))
                            .into_any_element(),
                    );
                }
                Message::Assistant { text, calls, .. } => {
                    if !text.trim().is_empty() {
                        out.push(self.render_answer(format!("a-{id}-{i}"), text));
                    }
                    if !calls.is_empty() {
                        let results: Vec<ToolResult> = match chat.messages.get(i + 1) {
                            Some(Message::Tool { results }) => results.clone(),
                            _ => live.as_ref().map(|l| l.results.clone()).unwrap_or_default(),
                        };
                        for c in calls {
                            let r = results.iter().find(|r| r.call_id == c.id);
                            let is_running = running && live.as_ref().is_some_and(|l| l.tool.as_deref() == Some(c.id.as_str()));
                            out.push(self.render_tool(c, r, is_running, cx));
                        }
                    }
                }
                Message::Tool { .. } => {}
            }
        }
        if let Some(l) = &live {
            for n in &l.notices {
                out.push(div().tw_xs().text_color(ds::c(0xd97706)).child(n.clone()).into_any_element());
            }
        }
        if running && live.as_ref().is_none_or(|l| l.tool.is_none()) {
            out.push(div().text_color(ds::c(tw::Z400)).child(ds::spinner(px(16.))).into_any_element());
        }
        if let Some(e) = &chat.error {
            out.push(div().tw_xs().text_color(ds::c(tw::ROSE600)).child(e.clone()).into_any_element());
        }
        out
    }
}

/// An answer split into Markdown and fenced code blocks: (language, code)
/// for a block (an unclosed one, while it streams, too).
fn split_code(text: &str) -> Vec<(Option<String>, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut lang: Option<String> = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("```") {
            match lang.take() {
                Some(l) => out.push((Some(l), std::mem::take(&mut cur).trim_end_matches('\n').to_string())),
                None => {
                    if !cur.trim().is_empty() {
                        out.push((None, std::mem::take(&mut cur)));
                    }
                    cur.clear();
                    lang = Some(rest.trim().chars().filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-').collect());
                }
            }
            continue;
        }
        cur.push_str(line);
    }
    match lang {
        Some(l) => out.push((Some(l), cur.trim_end_matches('\n').to_string())),
        None if !cur.trim().is_empty() => out.push((None, cur)),
        None => {}
    }
    out
}

/// The suggestions of the model field.
pub struct ModelList {
    input: Entity<InputState>,
    all: Vec<String>,
    items: Vec<String>,
    selected: Option<IndexPath>,
}

impl ListDelegate for ModelList {
    type Item = ListItem;

    fn perform_search(&mut self, query: &str, _: &mut Window, _: &mut Context<ListState<Self>>) -> Task<()> {
        let q = query.trim().to_lowercase();
        self.items = self.all.iter().filter(|m| m.to_lowercase().contains(&q) && m.as_str() != query.trim()).cloned().collect();
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.items.len()
    }

    fn render_item(&mut self, ix: IndexPath, _: &mut Window, _: &mut Context<ListState<Self>>) -> Option<ListItem> {
        let m = self.items.get(ix.row)?;
        Some(ListItem::new(ix.row).child(div().tw_xs().font_family(ds::mono_font()).child(m.clone())))
    }

    fn set_selected_index(&mut self, ix: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {
        self.selected = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(m) = self.selected.and_then(|ix| self.items.get(ix.row)).cloned() else { return };
        self.input.update(cx, |i, cx| i.replace_all(m, window, cx));
    }
}

/// MyRemote's names of the built-in tools.
fn tool_name(name: &str) -> String {
    match name {
        "run_command" => "Perintah",
        "read_file" => "Baca file",
        "write_file" => "Tulis file",
        "list_directory" => "Isi folder",
        "list_hosts" => "Daftar host",
        "desktop_screenshot" => "Lihat desktop",
        "desktop_click" => "Klik",
        "desktop_move" => "Arahkan",
        "desktop_drag" => "Seret",
        "desktop_scroll" => "Scroll",
        "desktop_type" => "Ketik",
        "desktop_key" => "Tombol",
        "desktop_close" => "Tutup desktop",
        other => other,
    }
    .to_string()
}

/// A short line about a tool call (MyRemote's toolLabel).
fn tool_summary(c: &ToolCall) -> String {
    let a = &c.args;
    let s = |k: &str| a.get(k).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string)).unwrap_or_default();
    let host = s("host");
    let line = match c.name.as_str() {
        "run_command" => format!("{host}: {}", s("command")),
        "read_file" | "write_file" | "list_directory" => format!("{host}: {}", a.get("path").and_then(|v| v.as_str()).unwrap_or("~")),
        "list_hosts" => {
            let q = s("query");
            if q.is_empty() { "semua host".into() } else { format!("cari \"{q}\"") }
        }
        "desktop_click" | "desktop_move" | "desktop_scroll" => {
            let dir = s("direction");
            format!("{host}: {},{}{}", s("x"), s("y"), if dir.is_empty() { String::new() } else { format!(" {dir}") })
        }
        "desktop_drag" => format!("{host}: {},{} ke {},{}", s("x"), s("y"), s("to_x"), s("to_y")),
        "desktop_type" => format!("{host}: {}", s("text")),
        "desktop_key" => format!("{host}: {}", s("keys")),
        "desktop_screenshot" | "desktop_close" => host,
        _ => serde_json::to_string(a).unwrap_or_default(),
    };
    line.lines().next().unwrap_or_default().chars().take(160).collect()
}

impl Render for AiPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pick_default(window, cx);
        // The provider's models are fetched once the model field has the
        // focus (MyRemote's datalist).
        if self.model.read(cx).focus_handle(cx).is_focused(window) {
            self.load_models(window, cx);
        }
        let ai = state::settings(cx).ai.clone();
        let h = hub(cx).read(cx);
        let current = h.current.clone();
        let running = current.as_ref().is_some_and(|id| h.running(id));
        let chat_title = current.as_ref().and_then(|id| h.chats.get(id)).map(|c| c.title.clone()).unwrap_or_else(|| "Chat baru".into());
        let mut chat_opts: Vec<(SharedString, Option<String>)> = vec![("Chat baru".into(), None)];
        chat_opts.extend(h.summaries.iter().map(|s| (SharedString::from(format!("{} · {}", s.title, ui::local_time(s.updated))), Some(s.id.clone()))));
        let weak = cx.entity().downgrade();
        let terminal = self.workspace.upgrade().and_then(|w| w.read(cx).active_terminal(cx)).map(|(name, _)| name);
        let terminal_label = terminal.clone();
        let provider_label = ai.providers.iter().find(|p| p.id == self.provider).map(|p| p.name.clone()).unwrap_or_else(|| "Provider".into());
        let messages = self.render_messages(cx);
        let empty = messages.is_empty();

        let line = ds::border(cx);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(line)
            .px_3()
            .py_2()
            .child(ds::icon("bot").size_4().flex_none().text_color(ds::c(tw::Z500)))
            .child(div().flex_1().min_w_0().child(ui::picker("ai-chat", chat_title, chat_opts, Some(current.clone()), weak.clone(), |_: &mut AiPanel, id, _, cx| hub(cx).update(cx, |h, cx| h.select(id, cx)))))
            .child(ds::icon_btn("ai-new", "plus", cx).p_1p5().tooltip(|w, cx| Tooltip::new("Chat baru").build(w, cx)).on_click(cx.listener(|this, _, w, cx| this.new_chat(w, cx))))
            .when_some(current.clone(), |d, id| {
                d.child(ds::icon_btn("ai-del", "trash", cx).p_1p5().tooltip(|w, cx| Tooltip::new("Hapus chat").build(w, cx)).on_click(move |_, w, cx| {
                    let id = id.clone();
                    ui::confirm(w, cx, "Hapus chat ini?", "Percakapan dihapus dari perangkat ini.", "Hapus", move |_, cx| {
                        let id = id.clone();
                        hub(cx).update(cx, |h, cx| h.delete_chat(&id, cx));
                    });
                }))
            })
            .child(ds::icon_btn("ai-close", "x", cx).p_1p5().tooltip(|w, cx| Tooltip::new("Tutup").build(w, cx)).on_click(|_, _, cx| hub(cx).update(cx, |h, cx| h.toggle(cx))));

        let body = if ai.providers.is_empty() {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .p_6()
                .text_center()
                .tw_sm()
                .text_color(ds::c(tw::Z500))
                .child("Belum ada provider AI.")
                .child(ds::button("ai-setup", ds::Variant::Secondary, ds::BtnSize::Md, cx).child(ds::icon("settings").size_4()).child("Atur di Pengaturan").on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.workspace.update(cx, |ws, cx| ws.open_page(crate::views::workspace::Page::Settings, cx));
                })))
                .into_any_element()
        } else {
            let providers: Vec<(SharedString, String)> = ai.providers.iter().map(|p| (SharedString::from(p.name.clone()), p.id.clone())).collect();
            let can_send = !self.input.read(cx).value().trim().is_empty() && !self.model.read(cx).value().trim().is_empty();
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .border_b_1()
                        .border_color(line)
                        .px_3()
                        .py_2()
                        .child(div().w(px(144.)).flex_none().child(ui::picker("ai-provider", provider_label, providers, Some(self.provider.clone()), weak.clone(), |this: &mut AiPanel, id, w, cx| this.set_provider(id, w, cx))))
                        .child(div().flex_1().min_w_0().child(ds::touch_field(Input::new(&self.model).list(&self.model_list).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).h_8().tw_xs().font_family(ds::mono_font())))),
                )
                .child(
                    div()
                        .id("ai-messages")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_4()
                                .px_3()
                                .py_4()
                                .tw_sm()
                                .when(empty, |d| d.child(div().pt_8().text_center().text_color(ds::c(tw::Z400)).child("Tanyakan apa saja tentang server Anda.")))
                                .children(messages),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap_2()
                        .border_t_1()
                        .border_color(line)
                        .p_3()
                        .child(Textarea::new(&self.input).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).tw_sm().h(px(76.)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when_some(terminal, |d, name| {
                                    let on = self.attach;
                                    let dk = ds::dark(cx);
                                    d.child(
                                        div()
                                            .id("ai-attach")
                                            .flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap(px(6.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .px_2()
                                            .py_1()
                                            .tw_xs()
                                            .cursor_pointer()
                                            .map(|d| {
                                                if on {
                                                    let (bg, fg) = if dk { (tw::Z100, tw::Z900) } else { (tw::Z900, tw::WHITE) };
                                                    d.bg(ds::c(bg)).border_color(ds::c(bg)).text_color(ds::c(fg))
                                                } else {
                                                    d.border_color(ds::pick(cx, tw::Z700, tw::Z300)).text_color(ds::c(tw::Z500))
                                                }
                                            })
                                            .tooltip(move |w, cx| Tooltip::new(format!("Sertakan isi terminal {name}")).build(w, cx))
                                            .child(ds::icon("square-terminal").size_3p5().flex_none())
                                            .child(div().truncate().child(terminal_label.clone().unwrap_or_default()))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.attach = !this.attach;
                                                cx.notify();
                                            })),
                                    )
                                })
                                .child(div().flex_1())
                                .when(running, |d| {
                                    d.child(ds::button("ai-stop", ds::Variant::Secondary, ds::BtnSize::Md, cx).child(ds::icon("square").size_3p5()).child("Berhenti").on_click(move |_, _, cx| {
                                        if let Some(id) = hub(cx).read(cx).current.clone() {
                                            hub(cx).update(cx, |h, _| h.cancel(&id));
                                        }
                                    }))
                                })
                                .when(!running, |d| {
                                    let b = ds::button_off("ai-send", ds::Variant::Primary, ds::BtnSize::Md, !can_send, cx).child(ds::icon("send-horizontal").size_4()).child("Kirim");
                                    d.child(if can_send { b.on_click(cx.listener(|this, _, w, cx| this.send(w, cx))) } else { b })
                                }),
                        ),
                )
                .into_any_element()
        };

        // Phones: the whole window (`fixed inset-0`); else a 26rem column.
        let compact = ds::compact();
        div()
            .when(compact, |d| d.size_full())
            .when(!compact, |d| d.w(px(416.)).h_full().flex_none().border_l_1().border_color(line))
            .flex()
            .flex_col()
            .bg(ds::pick(cx, tw::Z900, tw::WHITE))
            .child(header)
            .child(body)
    }
}

/// The dialog an AI request waits on (the oldest first), or nothing.
pub fn render_approval(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    use crate::ds::{self, BtnSize, Variant, tw};
    let h: &Hub = hub(cx).read(cx);
    let a = h.pending.first()?.clone();
    let more = h.pending.len() - 1;
    let what = if a.desktop {
        "ingin melihat dan mengendalikan desktop"
    } else if a.tool == "write_file" {
        "ingin menulis file di"
    } else if a.tool.starts_with("mcp__") {
        "ingin memakai tool server"
    } else {
        "ingin menjalankan perintah di"
    };
    let code = |t: String| {
        div()
            .id("ai-approval-code")
            .max_h(px(240.))
            .overflow_y_scroll()
            .rounded(px(6.))
            .bg(ds::c(tw::Z950))
            .text_color(ds::c(tw::Z100))
            .p_3()
            .tw_xs()
            .font_family(ds::mono_font())
            .child(t)
    };
    let strong = ds::pick(cx, tw::Z100, tw::Z900);
    let id = a.id;
    let decide = move |d: Decision| move |_: &ClickEvent, _: &mut Window, cx: &mut App| hub(cx).update(cx, |h, cx| h.decide(id, d, cx));
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .tw_sm()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(ds::pick(cx, tw::Z400, tw::Z600))
                .child(ds::icon("bot").size_4().flex_none())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(4.))
                        .child(div().font_weight(FontWeight::BOLD).text_color(strong).child(a.agent.clone()))
                        .child(what)
                        .child(div().font_weight(FontWeight::BOLD).text_color(strong).child(a.host_name.clone())),
                ),
        )
        .when(a.desktop, |d| {
            d.child(div().tw_xs().font_family(ds::mono_font()).child(a.action.clone()))
                .when(!a.preview.is_empty(), |d| d.child(code(a.preview.clone())))
                .child(div().tw_xs().text_color(ds::c(tw::Z500)).child("Desktop terbuka di tab berlabel Dikendalikan AI. Izin untuk sesi ini mencakup klik dan ketikan berikutnya di host ini."))
        })
        .when(!a.desktop && !a.command.is_empty(), |d| d.child(code(a.command.clone())))
        .when(!a.desktop && a.command.is_empty(), |d| d.child(div().tw_xs().font_family(ds::mono_font()).child(a.path.clone())).child(code(a.preview.clone())))
        .when(more > 0, |d| d.child(div().tw_xs().text_color(ds::c(tw::Z500)).child(format!("{more} permintaan lain menunggu"))));
    let footer = div()
        .flex()
        .gap_2()
        .child(ds::button("ai-deny", Variant::Secondary, BtnSize::Md, cx).child("Tolak").on_click(decide(Decision::Deny)))
        .child(ds::button("ai-allow-session", Variant::Secondary, BtnSize::Md, cx).child("Izinkan untuk sesi ini").on_click(decide(Decision::Session)))
        .child(ds::button("ai-allow-once", Variant::Primary, BtnSize::Md, cx).child("Izinkan sekali").on_click(decide(Decision::Once)))
        .into_any_element();
    // Closing it (Esc, outside, X) denies.
    let close: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::new(move |_, cx| hub(cx).update(cx, |h, cx| h.decide(id, Decision::Deny, cx)));
    Some(ds::modal("ai-approval", "Izin AI", None, 512., body, Some(footer), close, window, cx).into_any_element())
}
