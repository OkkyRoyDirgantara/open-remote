//! Small building blocks shared by the views.

use crate::ds::TwText as _;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// A Lucide icon from the bundled assets ("server", "key-round", …), in the
/// surrounding text colour.
pub fn icon(name: &str) -> Icon {
    Icon::empty().path(SharedString::from(format!("icons/{name}.svg"))).size_4().flex_none()
}

/// A page's scrolling body (max-w-5xl, p-6, like MyRemote's vault pages).
pub fn page(id: &str, content: impl IntoElement) -> Stateful<Div> {
    div().id(SharedString::from(id.to_string())).size_full().overflow_y_scroll().child(div().mx_auto().max_w(px(1024.)).p_6().child(content))
}

#[derive(Clone, Copy, PartialEq)]
enum ToastKind {
    Success,
    Error,
    Info,
}

#[derive(Clone)]
struct Toast {
    id: u64,
    kind: ToastKind,
    message: SharedString,
}

/// MyRemote's ToastHost: messages at the bottom right for 4 seconds.
#[derive(Default)]
struct Toasts {
    list: Vec<Toast>,
    next: u64,
}

impl Global for Toasts {}

fn toast(window: &mut Window, cx: &mut App, kind: ToastKind, message: SharedString) {
    let t = cx.default_global::<Toasts>();
    t.next += 1;
    let id = t.next;
    t.list.push(Toast { id, kind, message });
    window.refresh();
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            let _ = cx.update(|w, cx| dismiss(id, w, cx));
        })
        .detach();
}

fn dismiss(id: u64, window: &mut Window, cx: &mut App) {
    cx.default_global::<Toasts>().list.retain(|t| t.id != id);
    window.refresh();
}

pub fn notify_error(window: &mut Window, cx: &mut App, err: impl std::fmt::Display) {
    toast(window, cx, ToastKind::Error, err.to_string().into());
}

pub fn notify_ok(window: &mut Window, cx: &mut App, msg: impl Into<SharedString>) {
    toast(window, cx, ToastKind::Success, msg.into());
}

pub fn notify_info(window: &mut Window, cx: &mut App, msg: impl Into<SharedString>) {
    toast(window, cx, ToastKind::Info, msg.into());
}

/// The toasts, over everything (the window's root draws them).
pub fn render_toasts(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    use crate::ds::{self, tw};
    let list = cx.try_global::<Toasts>().map(|t| t.list.clone()).filter(|l| !l.is_empty())?;
    let dk = ds::dark(cx);
    let width = (f32::from(window.viewport_size().width) - 32.).min(384.);
    let items = list.into_iter().map(|t| {
        let (icon_name, color) = match t.kind {
            ToastKind::Success => ("circle-check", tw::EMERALD500),
            ToastKind::Error => ("circle-x", tw::ROSE500),
            ToastKind::Info => ("info", tw::Z400),
        };
        let id = t.id;
        div()
            .flex()
            .items_start()
            .gap_3()
            .rounded_lg()
            .bg(ds::pick(cx, tw::Z800, tw::WHITE))
            .p_3()
            .tw_sm()
            .shadow_lg()
            .border_1()
            .border_color(if dk { ds::c(tw::Z700) } else { ds::ca(tw::Z900, 0.1) })
            .occlude()
            .child(ds::icon(icon_name).mt_0p5().size_4().flex_none().text_color(ds::c(color)))
            .child(div().flex_1().min_w_0().child(t.message.clone()))
            .child(
                div()
                    .id(("toast-x", id as usize))
                    .flex_none()
                    .rounded(px(6.))
                    .p_0p5()
                    .m(px(-2.))
                    .cursor_pointer()
                    .text_color(ds::c(tw::Z400))
                    .hover(move |s| if dk { s.bg(ds::c(tw::Z700)).text_color(ds::c(tw::Z100)) } else { s.bg(ds::c(tw::Z200)).text_color(ds::c(tw::Z900)) })
                    .child(ds::icon("x").size_4())
                    .on_click(move |_, w, cx| dismiss(id, w, cx)),
            )
    });
    Some(
        ds::window_layer(
            window,
            // Phones: across the top, under the bar (max-md:top-14 left-2 right-2).
            if ds::compact() {
                div().absolute().top(px(56.)).left_2().right_2().flex().flex_col().gap_2().children(items)
            } else {
                div().absolute().right_4().bottom_4().w(px(width)).flex().flex_col().gap_2().children(items)
            },
        )
        .into_any_element(),
    )
}

/// Local time of a timestamp.
pub fn local_time(t: chrono::DateTime<chrono::Utc>) -> String {
    t.with_timezone(&chrono::Local).format("%d-%m-%Y %H:%M").to_string()
}

/// A `<select class="field">`: the current choice on the left, a chevron
/// on the right; clicking opens the choices. `on_pick` gets the value.
pub fn picker<T, V>(
    id: impl Into<ElementId>,
    current: impl Into<SharedString>,
    options: Vec<(SharedString, T)>,
    selected: Option<T>,
    view: WeakEntity<V>,
    on_pick: impl Fn(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) -> impl IntoElement
where
    T: Clone + PartialEq + 'static,
    V: 'static,
{
    use gpui_kit::component::button::Button;
    use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
    let on_pick = std::rc::Rc::new(on_pick);
    let touch = crate::ds::touch();
    Button::new(id)
        .outline()
        .w_full()
        // A `.field`: h-11 text-base on touch screens.
        .h(px(if touch { 44. } else { 36. }))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .map(|d| if touch { d.text_size(px(16.)).line_height(px(24.)) } else { d.tw_sm() })
                .font_weight(FontWeight::NORMAL)
                .child(div().min_w_0().truncate().child(current.into()))
                .child(icon("chevron-down").text_color(gpui_kit::rgb(0xa1a1aa))),
        )
        .dropdown_menu(move |mut menu, _, _| {
            for (label, value) in options.iter().cloned() {
                let view = view.clone();
                let on_pick = on_pick.clone();
                let checked = selected.as_ref() == Some(&value);
                menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(move |_, window, cx| {
                    let value = value.clone();
                    let on_pick = on_pick.clone();
                    let _ = view.update(cx, |v, cx| on_pick(v, value, window, cx));
                }));
            }
            menu.max_h(px(320.)).scrollable(true)
        })
}

type Middle = Option<(SharedString, std::rc::Rc<dyn Fn(&mut Window, &mut App)>)>;

struct ConfirmRequest {
    title: SharedString,
    body: SharedString,
    /// Shown in a monospace block under the message.
    detail: Option<SharedString>,
    /// A second choice between Batal and the main button.
    middle: Middle,
    ok: SharedString,
    danger: bool,
    focus: FocusHandle,
    /// Focused before it opened (gets the focus back).
    prev: Option<FocusHandle>,
    on_ok: std::rc::Rc<dyn Fn(&mut Window, &mut App)>,
}

/// MyRemote's ConfirmHost: the one confirmation dialog of the window.
#[derive(Default)]
struct ConfirmHost(Option<std::rc::Rc<ConfirmRequest>>);

impl Global for ConfirmHost {}

/// Asks before doing something that cannot be undone (a red button).
pub fn confirm(window: &mut Window, cx: &mut App, title: impl Into<SharedString>, body: impl Into<SharedString>, ok: impl Into<SharedString>, on_ok: impl Fn(&mut Window, &mut App) + 'static) {
    ask(window, cx, title.into(), body.into(), None, None, ok.into(), true, std::rc::Rc::new(on_ok));
}

/// Asks before going on (a primary button), e.g. closing a connected tab.
pub fn confirm_plain(window: &mut Window, cx: &mut App, title: impl Into<SharedString>, body: impl Into<SharedString>, ok: impl Into<SharedString>, on_ok: impl Fn(&mut Window, &mut App) + 'static) {
    ask(window, cx, title.into(), body.into(), None, None, ok.into(), false, std::rc::Rc::new(on_ok));
}

/// confirm_plain with a monospace block (what will be pasted).
pub fn confirm_detail(window: &mut Window, cx: &mut App, title: impl Into<SharedString>, body: impl Into<SharedString>, detail: impl Into<SharedString>, ok: impl Into<SharedString>, on_ok: impl Fn(&mut Window, &mut App) + 'static) {
    ask(window, cx, title.into(), body.into(), Some(detail.into()), None, ok.into(), false, std::rc::Rc::new(on_ok));
}

#[allow(clippy::too_many_arguments)]
fn ask(window: &mut Window, cx: &mut App, title: SharedString, body: SharedString, detail: Option<SharedString>, middle: Middle, ok: SharedString, danger: bool, on_ok: std::rc::Rc<dyn Fn(&mut Window, &mut App)>) {
    let prev = window.focused(cx);
    let focus = cx.focus_handle();
    focus.focus(window, cx);
    cx.set_global(ConfirmHost(Some(std::rc::Rc::new(ConfirmRequest { title, body, detail, middle, ok, danger, focus, prev, on_ok }))));
    window.refresh();
}

/// Three choices (MyRemote's "Simpan perubahan?" and "File berubah di
/// server"): Batal, a secondary one, and the primary one.
#[allow(clippy::too_many_arguments)]
pub fn choose(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    middle: impl Into<SharedString>,
    on_middle: impl Fn(&mut Window, &mut App) + 'static,
    ok: impl Into<SharedString>,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    let middle: Middle = Some((middle.into(), std::rc::Rc::new(on_middle)));
    ask(window, cx, title.into(), body.into(), None, middle, ok.into(), false, std::rc::Rc::new(on_ok));
}

fn answer_middle(window: &mut Window, cx: &mut App) {
    let req = cx.try_global::<ConfirmHost>().and_then(|h| h.0.clone());
    cx.set_global(ConfirmHost(None));
    window.refresh();
    let Some(r) = req else { return };
    if let Some(p) = &r.prev {
        p.focus(window, cx);
    }
    if let Some((_, f)) = &r.middle {
        f(window, cx);
    }
}

fn answer(ok: bool, window: &mut Window, cx: &mut App) {
    let req = cx.try_global::<ConfirmHost>().and_then(|h| h.0.clone());
    cx.set_global(ConfirmHost(None));
    window.refresh();
    let Some(r) = req else { return };
    if let Some(p) = &r.prev {
        p.focus(window, cx);
    }
    if ok {
        (r.on_ok)(window, cx);
    }
}

/// The open confirmation, over everything (the window's root draws it).
pub fn render_confirm(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    use crate::ds::{self, BtnSize, Variant, tw};
    let r = cx.try_global::<ConfirmHost>()?.0.clone()?;
    let body = div()
        .track_focus(&r.focus)
        .on_key_down(|e: &KeyDownEvent, w, cx| {
            if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                cx.stop_propagation();
                answer(true, w, cx);
            }
        })
        .child(div().tw_sm().text_color(ds::pick(cx, tw::Z300, tw::Z600)).child(ds::mono_spans(&r.body)))
        .when_some(r.detail.clone(), |d, t| {
            d.child(
                div()
                    .id("confirm-detail")
                    .mt_3()
                    .max_h(px(192.))
                    .overflow_y_scroll()
                    .rounded(px(6.))
                    .bg(ds::pick(cx, tw::Z900, tw::Z100))
                    .p_2()
                    .font_family(ds::mono_font())
                    .tw_xs()
                    .text_color(ds::pick(cx, tw::Z200, tw::Z800))
                    .child(t),
            )
        });
    let footer = div()
        .flex()
        .gap_2()
        .child(ds::button("confirm-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(|_, w, cx| answer(false, w, cx)))
        .when_some(r.middle.as_ref().map(|(l, _)| l.clone()), |d, l| d.child(ds::button("confirm-middle", Variant::Secondary, BtnSize::Md, cx).child(l).on_click(|_, w, cx| answer_middle(w, cx))))
        .child(ds::button("confirm-ok", if r.danger { Variant::Danger } else { Variant::Primary }, BtnSize::Md, cx).child(r.ok.clone()).on_click(|_, w, cx| answer(true, w, cx)))
        .into_any_element();
    Some(ds::modal("confirm", r.title.clone(), None, 384., body, Some(footer), std::rc::Rc::new(|w, cx| answer(false, w, cx)), window, cx).into_any_element())
}

/// Reads a stored login's secret into an input (the eye on a password
/// field), and notes it in the activity log.
pub fn reveal_into<T: 'static>(credential: or_vault::Id, target: Entity<T>, what: String, window: &mut Window, cx: &mut App, set: impl FnOnce(&mut T, String, &mut Window, &mut Context<T>) + 'static) {
    let secret = crate::state::read(cx, |d| d.credential(credential).map(|c| c.secret.clone()).unwrap_or_default());
    if secret.is_empty() {
        return notify_error(window, cx, "Tidak ada rahasia tersimpan");
    }
    crate::state::vault(cx).note(|d| d.log("credential.reveal", what, ""));
    target.update(cx, |t, cx| set(t, secret, window, cx));
}
