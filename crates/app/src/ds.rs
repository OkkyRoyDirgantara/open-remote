#![allow(dead_code)]
//! MyRemote's look in GPUI: the Tailwind zinc palette it is built with and
//! its small set of building blocks (buttons, cards, the sidebar's nav
//! items, badges, segmented controls, tables, modals, drawers), with the
//! same sizes, radii and colors in dark and light mode.

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// Tailwind's zinc scale and the accents MyRemote uses.
pub mod tw {
    pub const Z50: u32 = 0xfafafa;
    pub const Z100: u32 = 0xf4f4f5;
    pub const Z200: u32 = 0xe4e4e7;
    pub const Z300: u32 = 0xd4d4d8;
    pub const Z400: u32 = 0xa1a1aa;
    pub const Z500: u32 = 0x71717a;
    pub const Z600: u32 = 0x52525b;
    pub const Z700: u32 = 0x3f3f46;
    pub const Z800: u32 = 0x27272a;
    pub const Z900: u32 = 0x18181b;
    pub const Z950: u32 = 0x09090b;
    pub const WHITE: u32 = 0xffffff;
    pub const ROSE300: u32 = 0xfda4af;
    pub const ROSE500: u32 = 0xf43f5e;
    pub const ROSE600: u32 = 0xe11d48;
    pub const ROSE700: u32 = 0xbe123c;
    pub const EMERALD300: u32 = 0x6ee7b7;
    pub const EMERALD400: u32 = 0x34d399;
    pub const EMERALD500: u32 = 0x10b981;
    pub const EMERALD600: u32 = 0x059669;
    pub const EMERALD700: u32 = 0x047857;
    pub const AMBER200: u32 = 0xfde68a;
    pub const AMBER300: u32 = 0xfcd34d;
    pub const AMBER400: u32 = 0xfbbf24;
    pub const AMBER500: u32 = 0xf59e0b;
    pub const AMBER800: u32 = 0x92400e;
    pub const SKY500: u32 = 0x0ea5e9;
}

pub fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

pub fn ca(hex: u32, a: f32) -> Hsla {
    c(hex).opacity(a)
}

pub fn dark(cx: &App) -> bool {
    cx.theme().is_dark()
}

/// Picks the dark or light value.
pub fn pick(cx: &App, dark_hex: u32, light_hex: u32) -> Hsla {
    c(if dark(cx) { dark_hex } else { light_hex })
}

/// Text colors.
pub fn text(cx: &App) -> Hsla {
    pick(cx, tw::Z100, tw::Z900)
}
pub fn text_muted(_cx: &App) -> Hsla {
    c(tw::Z500)
}
pub fn text_subtle(cx: &App) -> Hsla {
    pick(cx, tw::Z500, tw::Z400)
}
pub fn text_soft(cx: &App) -> Hsla {
    pick(cx, tw::Z400, tw::Z600)
}
/// The page.
pub fn page_bg(cx: &App) -> Hsla {
    pick(cx, tw::Z950, tw::Z50)
}
/// Cards, modals, drawers.
pub fn surface(cx: &App) -> Hsla {
    pick(cx, tw::Z900, tw::WHITE)
}
/// Raised bits on a surface (chips, avatars).
pub fn raised(cx: &App) -> Hsla {
    pick(cx, tw::Z800, tw::Z100)
}
pub fn border(cx: &App) -> Hsla {
    pick(cx, tw::Z800, tw::Z200)
}
/// The ring of cards.
pub fn ring(cx: &App) -> Hsla {
    if dark(cx) { c(tw::Z800) } else { ca(tw::Z900, 0.08) }
}
pub fn hover(cx: &App) -> Hsla {
    pick(cx, tw::Z800, tw::Z100)
}
pub fn danger(cx: &App) -> Hsla {
    pick(cx, tw::ROSE300, tw::ROSE600)
}

/// MyRemote's colors on gpui-component's theme, so inputs, checkboxes,
/// menus, popovers and notifications match the hand-built parts.
/// The code editor's colours, from the terminal scheme picked (MyRemote's
/// codeTheme): its background, text and ANSI colours for the syntax.
pub fn apply_code_theme(cx: &mut App) {
    // Before the app state exists (the first theme) there is no scheme yet.
    let Some(name) = cx.try_global::<crate::state::AppState>().map(|s| s.settings.scheme.clone()) else { return };
    let scheme = crate::terminal::colors::scheme(&name);
    let hex = |c: u32| format!("#{c:06x}");
    let hexa = |c: u32, a: f32| format!("#{c:06x}{:02x}", (a * 255.).round() as u8);
    let a = &scheme.ansi;
    let (fg, bg, muted) = (scheme.fg, scheme.bg, a[8]);
    let col = |c: u32| serde_json::json!({ "color": hex(c) });
    let light = (((bg >> 16) & 255) + ((bg >> 8) & 255) + (bg & 255)) > 384;
    let json = serde_json::json!({
        "name": format!("OpenRemote {}", scheme.name),
        "appearance": if light { "light" } else { "dark" },
        "style": {
            "editor.background": hex(bg),
            "editor.foreground": hex(fg),
            "editor.active_line.background": hexa(fg, 0.04),
            "editor.line_number": hex(muted),
            "editor.active_line_number": hex(fg),
            "editor.invisible": hexa(muted, 0.5),
            "editor.gutter.background": hex(bg),
            "syntax": {
                "keyword": col(a[5]),
                "string": col(a[2]),
                "string.special": col(a[2]),
                "string.regex": col(a[6]),
                "string.escape": col(a[6]),
                "comment": { "color": hex(muted), "font_style": "italic" },
                "comment.doc": { "color": hex(muted), "font_style": "italic" },
                "number": col(a[3]),
                "boolean": col(a[3]),
                "constant": col(a[3]),
                "label": col(a[3]),
                "type": col(a[6]),
                "constructor": col(a[6]),
                "enum": col(a[6]),
                "function": col(a[4]),
                "property": col(a[12]),
                "attribute": col(a[12]),
                "variable.special": col(a[1]),
                "tag": col(a[1]),
                "title": { "color": hex(a[4]), "font_weight": 700 },
                "emphasis": { "font_style": "italic" },
                "emphasis.strong": { "font_weight": 700 },
                "link_text": col(a[6]),
                "link_uri": col(a[6]),
                "preproc": col(muted),
                "embedded": col(fg),
                "operator": col(fg),
                "punctuation": col(fg),
                "variable": col(fg),
            }
        }
    });
    match serde_json::from_value::<gpui_kit::component::highlighter::HighlightTheme>(json) {
        Ok(t) => Theme::global_mut(cx).highlight_theme = std::sync::Arc::new(t),
        Err(e) => log::warn!("code theme: {e}"),
    }
}

/// The window's width (px), set by the root view before the rest draws.
static VIEW_W: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1440);

pub fn set_view_width(w: f32) {
    VIEW_W.store(w.max(0.) as u32, std::sync::atomic::Ordering::Relaxed);
}

/// The window's width (px).
pub fn view_width() -> f32 {
    VIEW_W.load(std::sync::atomic::Ordering::Relaxed) as f32
}

/// MyRemote's `layout.compact`: a window narrower than 768px gets the
/// phone layout (one session at a time, bars at the top and bottom).
pub fn compact() -> bool {
    view_width() < 768.
}

/// The window's height (px).
static VIEW_H: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(900);

pub fn set_view_size(w: f32, h: f32) {
    set_view_width(w);
    VIEW_H.store(h.max(0.) as u32, std::sync::atomic::Ordering::Relaxed);
}

pub fn view_height() -> f32 {
    VIEW_H.load(std::sync::atomic::Ordering::Relaxed) as f32
}

/// MyRemote's `layout.short` (`max-height: 520px`): a phone on its side, or
/// with its keyboard open.
pub fn short() -> bool {
    view_height() <= 520.
}

/// Set once a finger touched the window.
static TOUCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Notes the window's last input: a touch turns the touch layout on (and it
/// stays on), as a coarse pointer does in MyRemote.
pub fn note_input(window: &Window) {
    if window.last_input_was_touch() {
        note_touch();
    }
}

/// A finger touched the window: the touch layout turns on (and stays on),
/// unless a mouse or touchpad is the device's pointer (a laptop with a touch
/// screen keeps MyRemote's mouse layout, as `pointer: coarse` does); true
/// when it turned on now.
pub fn note_touch() -> bool {
    !fine_pointer() && !TOUCH.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// MyRemote's `layout.touch` (`pointer: coarse`): phones and tablets, a
/// finger instead of a mouse. On for Android and iOS builds, on a Linux
/// device whose only pointer is a touch screen, once the window is touched,
/// or with OPENREMOTE_TOUCH=1 (0 turns it off).
pub fn touch() -> bool {
    static FORCED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    static DEVICE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(on) = *FORCED.get_or_init(|| std::env::var("OPENREMOTE_TOUCH").ok().map(|v| v == "1")) {
        return on;
    }
    cfg!(any(target_os = "android", target_os = "ios")) || TOUCH.load(std::sync::atomic::Ordering::Relaxed) || *DEVICE.get_or_init(coarse_pointer)
}

/// Whether the device's primary pointer is a finger (`pointer: coarse`): a
/// touch screen and no mouse or touchpad.
#[cfg(target_os = "linux")]
fn coarse_pointer() -> bool {
    input_devices().is_some_and(|s| coarse_in(&s))
}

#[cfg(not(target_os = "linux"))]
fn coarse_pointer() -> bool {
    false
}

/// Whether a mouse or touchpad is there (read once).
fn fine_pointer() -> bool {
    static FINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FINE.get_or_init(|| input_devices().is_some_and(|s| pointers_in(&s).1))
}

fn input_devices() -> Option<String> {
    if cfg!(target_os = "linux") { std::fs::read_to_string("/proc/bus/input/devices").ok() } else { None }
}

/// Reads /proc/bus/input/devices: INPUT_PROP_DIRECT with absolute axes is a
/// touch screen; relative X/Y (a mouse) or INPUT_PROP_POINTER with absolute
/// axes (a touchpad) is a fine pointer.
fn coarse_in(devices: &str) -> bool {
    pointers_in(devices) == (true, false)
}

/// (a touch screen, a mouse or touchpad) in /proc/bus/input/devices.
fn pointers_in(devices: &str) -> (bool, bool) {
    let (mut screen, mut fine) = (false, false);
    for dev in devices.split("\n\n") {
        let bits = |key: &str| -> u128 {
            dev.lines().find_map(|l| l.strip_prefix(&format!("B: {key}="))).and_then(|v| u128::from_str_radix(v.split_whitespace().last().unwrap_or("0"), 16).ok()).unwrap_or(0)
        };
        let (prop, abs, rel) = (bits("PROP"), bits("ABS"), bits("REL"));
        if prop & 0x2 != 0 && abs != 0 {
            screen = true;
        }
        if rel & 0x3 == 0x3 || (prop & 0x1 != 0 && abs != 0) {
            fine = true;
        }
    }
    (screen, fine)
}

#[cfg(test)]
mod tests {
    #[test]
    fn coarse_pointer_is_a_touch_screen_without_a_mouse() {
        let mouse = "N: Name=\"Mouse\"\nB: PROP=0\nB: EV=17\nB: REL=1943\n";
        let pad = "N: Name=\"Touchpad\"\nB: PROP=5\nB: EV=1b\nB: ABS=2e0800000000003\n";
        let screen = "N: Name=\"Goodix Capacitive TouchScreen\"\nB: PROP=2\nB: EV=b\nB: ABS=2658000 3\n";
        let keys = "N: Name=\"Power Button\"\nB: PROP=0\nB: EV=3\n";
        assert!(!super::coarse_in(&[keys, mouse, pad].join("\n")));
        assert!(super::coarse_in(&[keys, screen].join("\n")));
        assert!(!super::coarse_in(&[screen, pad].join("\n")), "a laptop with a touch screen keeps the mouse layout");
    }
}

/// A phone, by MyRemote's rule (lib/desktop.ts): narrow, or a touch screen
/// on its side.
pub fn phone() -> bool {
    compact() || (touch() && short())
}

/// Below Tailwind's `sm` (640px): forms stack in one column, paddings shrink.
pub fn below_sm() -> bool {
    view_width() < 640.
}

/// Columns of a `grid-cols-1 sm:grid-cols-N` form grid (and its `sm:col-span`).
pub fn sm_cols(n: u16) -> u16 {
    if below_sm() { 1 } else { n }
}

/// Columns of an `md:grid-cols-N` card grid: one on phones.
pub fn md_cols(n: u16) -> u16 {
    if compact() { 1 } else { n }
}

/// Whether the dark theme is on, for colors picked without a context.
static DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// `.field`'s background: zinc-900 in dark mode, white in light mode (the
/// widget's own is a translucent border color).
pub fn field_bg() -> Hsla {
    c(if DARK.load(std::sync::atomic::Ordering::Relaxed) { tw::Z900 } else { tw::WHITE })
}

pub fn apply_theme(is_dark: bool, window: Option<&mut Window>, cx: &mut App) {
    DARK.store(is_dark, std::sync::atomic::Ordering::Relaxed);
    Theme::change(if is_dark { ThemeMode::Dark } else { ThemeMode::Light }, window, cx);
    let t = Theme::global_mut(cx);
    let d = |dk: u32, lt: u32| c(if is_dark { dk } else { lt });
    let k = &mut t.colors;
    k.background = d(tw::Z950, tw::Z50);
    k.foreground = d(tw::Z100, tw::Z900);
    // Menu separators and popover rings (zinc-700 in dark mode, as
    // MyRemote's ContextMenu); the app's own lines use ds::border.
    k.border = d(tw::Z700, tw::Z200);
    k.input = d(tw::Z700, tw::Z300);
    k.ring = d(tw::Z500, tw::Z500);
    k.caret = d(tw::Z100, tw::Z900);
    k.selection = if is_dark { ca(tw::Z500, 0.45) } else { ca(tw::Z400, 0.45) };
    k.muted = d(tw::Z800, tw::Z100);
    k.muted_foreground = d(tw::Z400, tw::Z500);
    k.accent = d(tw::Z800, tw::Z100);
    k.accent_foreground = d(tw::Z100, tw::Z900);
    // Menus and popovers (MyRemote's ContextMenu is zinc-800 in dark mode).
    k.popover = d(tw::Z800, tw::WHITE);
    k.popover_foreground = d(tw::Z100, tw::Z900);
    k.primary = d(tw::Z100, tw::Z900);
    k.primary_hover = d(tw::WHITE, tw::Z700);
    k.primary_active = d(tw::Z200, tw::Z800);
    k.primary_foreground = d(tw::Z900, tw::WHITE);
    k.secondary = d(tw::Z800, tw::WHITE);
    k.secondary_hover = d(tw::Z700, tw::Z50);
    k.secondary_active = d(tw::Z700, tw::Z100);
    k.secondary_foreground = d(tw::Z200, tw::Z700);
    k.danger = c(tw::ROSE600);
    k.danger_hover = c(tw::ROSE700);
    k.danger_active = c(tw::ROSE700);
    k.danger_foreground = c(tw::WHITE);
    k.success = d(tw::EMERALD400, tw::EMERALD600);
    k.success_foreground = c(tw::WHITE);
    k.warning = d(tw::AMBER400, tw::AMBER500);
    k.warning_foreground = d(tw::Z900, tw::WHITE);
    k.sidebar = if is_dark { ca(tw::Z900, 0.7) } else { ca(tw::Z100, 0.8) };
    k.sidebar_border = d(tw::Z800, tw::Z200);
    k.sidebar_foreground = d(tw::Z400, tw::Z600);
    k.sidebar_accent = d(tw::Z800, tw::WHITE);
    k.sidebar_accent_foreground = d(tw::WHITE, tw::Z900);
    k.sidebar_primary = d(tw::Z100, tw::Z900);
    k.sidebar_primary_foreground = d(tw::Z900, tw::WHITE);
    k.tab_bar = if is_dark { c(tw::Z900) } else { ca(tw::Z200, 0.6) };
    k.tab = k.tab_bar;
    k.tab_active = d(tw::Z950, tw::WHITE);
    k.tab_active_foreground = d(tw::Z100, tw::Z900);
    k.tab_foreground = d(tw::Z400, tw::Z600);
    k.list = d(tw::Z900, tw::WHITE);
    k.list_hover = if is_dark { ca(tw::Z800, 0.3) } else { ca(tw::Z50, 0.6) };
    k.list_active = d(tw::Z800, tw::Z100);
    k.list_active_border = d(tw::Z600, tw::Z300);
    k.list_head = d(tw::Z900, tw::Z50);
    k.table = d(tw::Z900, tw::WHITE);
    k.table_head = d(tw::Z900, tw::Z50);
    k.table_head_foreground = c(tw::Z500);
    k.table_hover = if is_dark { ca(tw::Z800, 0.3) } else { ca(tw::Z50, 0.6) };
    k.table_row_border = if is_dark { ca(tw::Z800, 0.7) } else { c(tw::Z100) };
    k.scrollbar = gpui_kit::transparent_black();
    k.scrollbar_thumb = if is_dark { ca(tw::Z600, 0.6) } else { ca(tw::Z400, 0.6) };
    k.scrollbar_thumb_hover = d(tw::Z500, tw::Z500);
    k.switch = d(tw::Z700, tw::Z300);
    k.overlay = ca(tw::Z950, 0.5);
    k.link = d(tw::Z100, tw::Z900);
    k.title_bar = k.tab_bar;
    k.title_bar_border = k.border;
    if let Some(f) = system_ui_font() {
        t.font_family = f.into();
    }
    t.radius = px(6.);
    t.radius_lg = px(12.);
    t.font_size = px(16.);
    apply_code_theme(cx);
}

/// The desktop's UI font (what `system-ui` is in MyRemote's webview).
fn system_ui_font() -> Option<String> {
    static FONT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let out = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", "system-ui"]).output().ok()?;
        let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (!name.is_empty()).then_some(name)
    })
    .clone()
}

// --- buttons ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnSize {
    Sm,
    Md,
}

/// A UiButton: `ds::button("id", Variant::Primary, BtnSize::Md).child(..)`;
/// add icons with [`icon`] and text with `.child("…")`.
pub fn button(id: impl Into<ElementId>, v: Variant, size: BtnSize, cx: &App) -> Stateful<Div> {
    button_off(id, v, size, false, cx)
}

/// A button that may be disabled (`disabled:opacity-50`). CSS fades the
/// button as a whole, so a light button's label stays dark; GPUI would fade
/// each part on its own, so the colors are mixed half-way into the surface.
pub fn button_off(id: impl Into<ElementId>, v: Variant, size: BtnSize, off: bool, cx: &App) -> Stateful<Div> {
    let dk = dark(cx);
    let half = move |x: Hsla| {
        if !off {
            return x;
        }
        let (x, u) = (x.to_rgb(), field_bg().to_rgb());
        let a = x.a;
        Hsla::from(Rgba { r: u.r + (x.r - u.r) * a / 2., g: u.g + (x.g - u.g) * a / 2., b: u.b + (x.b - u.b) * a / 2., a: 1. })
    };
    let (bg, fg, hov, ring) = match (v, dk) {
        (Variant::Primary, true) => (Some(c(tw::Z100)), c(tw::Z900), Some(c(tw::WHITE)), None),
        (Variant::Primary, false) => (Some(c(tw::Z900)), c(tw::WHITE), Some(c(tw::Z700)), None),
        (Variant::Secondary, true) => (Some(c(tw::Z800)), c(tw::Z200), Some(c(tw::Z700)), Some(c(tw::Z700))),
        (Variant::Secondary, false) => (Some(c(tw::WHITE)), c(tw::Z700), Some(c(tw::Z50)), Some(c(tw::Z300))),
        (Variant::Danger, _) => (Some(c(tw::ROSE600)), c(tw::WHITE), Some(c(tw::ROSE700)), None),
        (Variant::Ghost, true) => (None, c(tw::Z300), Some(c(tw::Z800)), None),
        (Variant::Ghost, false) => (None, c(tw::Z600), Some(c(tw::Z100)), None),
    };
    let (bg, fg, hov, ring) = (bg.map(half), half(fg), hov.map(half), ring.map(half));
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .map(|d| if off { d.cursor_not_allowed() } else { d.cursor_pointer() })
        .text_color(fg)
        .map(|d| match size {
            BtnSize::Sm => d.h_8().px_2p5().tw_xs().gap_1p5(),
            BtnSize::Md => d.h_9().px(px(14.)).tw_sm().gap_2(),
        })
        .when_some(bg, |d, b| d.bg(b))
        .when_some(ring, |d, r| d.border_1().border_color(r))
        .when(v == Variant::Primary || v == Variant::Danger, |d| d.shadow_xs())
        .when_some(hov, |d, h| d.hover(move |s| s.bg(h)))
}

/// A faded look for something that cannot be used now (switches, icons);
/// buttons use `button_off`.
pub fn disabled(d: Stateful<Div>, off: bool) -> Stateful<Div> {
    if off { d.opacity(0.5).cursor_not_allowed() } else { d }
}

/// A Lucide icon (16 px unless resized).
pub fn icon(name: &str) -> gpui_kit::component::Icon {
    gpui_kit::component::Icon::empty().path(format!("icons/{name}.svg"))
}

/// The key bar of touch screens (MyRemote's KeyBar and DesktopKeyBar):
/// `flex h-11 items-center gap-1 overflow-x-auto border-t border-zinc-800
/// bg-zinc-900 px-1 text-zinc-200`.
pub fn key_bar(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .h(px(44.))
        .flex_none()
        .items_center()
        .gap_1()
        .overflow_x_scroll()
        .border_t_1()
        .border_color(c(tw::Z800))
        .bg(c(tw::Z900))
        .px_1()
        .text_color(c(tw::Z200))
        // pointerdown.prevent: the terminal (or the desktop) keeps the focus,
        // and so the keyboard stays open.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// A key of the key bar (`.key`, `.key-on` while a modifier is held).
pub fn key_btn(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .h_9()
        .min_w_10()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .px_2()
        .text_size(px(13.))
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|d| if on { d.bg(c(tw::Z100)).text_color(c(tw::Z950)) } else { d.bg(c(tw::Z800)).active(|s| s.bg(c(tw::Z700))) })
}

/// `.icon-btn`: a small square button with an icon that brightens on hover.
pub fn icon_btn(id: impl Into<ElementId>, name: &str, cx: &App) -> Stateful<Div> {
    let (fg, hov_bg, hov_fg) = if dark(cx) { (c(tw::Z500), c(tw::Z800), c(tw::Z100)) } else { (c(tw::Z400), c(tw::Z100), c(tw::Z900)) };
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .p_1()
        .cursor_pointer()
        .text_color(fg)
        .hover(move |s| s.bg(hov_bg).text_color(hov_fg))
        .child(icon(name).size_4())
}

// --- surfaces ---------------------------------------------------------------------------

/// `.card`: rounded-xl, the surface color, a hairline ring.
pub fn card(cx: &App) -> Div {
    div().rounded(px(12.)).bg(surface(cx)).border_1().border_color(ring(cx)).shadow_xs()
}

/// `.section-title`: small caps above a group of cards.
pub fn section_title(t: impl Into<SharedString>, cx: &App) -> Div {
    let _ = cx;
    div().px_1().pb_2().tw_xs().font_weight(FontWeight::SEMIBOLD).text_color(c(tw::Z500)).child(t.into().to_uppercase())
}

/// PageHeader: a big title, a description, actions on the right.
pub fn page_header(title: impl Into<SharedString>, description: Option<SharedString>, actions: impl IntoElement, cx: &App) -> Div {
    div()
        .mb_6()
        .flex()
        .flex_wrap()
        .items_end()
        .justify_between()
        .gap_4()
        .child(
            div()
                .child(div().tw_2xl().font_weight(FontWeight::SEMIBOLD).text_color(text(cx)).child(title.into()))
                .when_some(description, |d, s| d.child(div().mt_1().tw_sm().text_color(c(tw::Z500)).child(s))),
        )
        .child(div().flex().flex_wrap().items_center().gap_2().child(actions))
}

/// EmptyState: a faint icon, a title and a hint.
pub fn empty_state(icon_name: &str, title: impl Into<SharedString>, description: Option<SharedString>, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .px_6()
        .py_12()
        .text_center()
        .child(icon(icon_name).size_8().text_color(pick(cx, tw::Z600, tw::Z300)))
        .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(pick(cx, tw::Z300, tw::Z700)).child(title.into()))
        .when_some(description, |d, s| d.child(div().max_w(px(448.)).tw_sm().text_color(c(tw::Z500)).child(s)))
}

/// `.kbd`: a key hint.
pub fn kbd(t: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .rounded(px(4.))
        .border_1()
        .border_color(pick(cx, tw::Z700, tw::Z300))
        .bg(pick(cx, tw::Z800, tw::Z50))
        .px_1()
        .text_size(px(10.))
        .font_family(mono_font())
        .text_color(c(tw::Z500))
        .child(t.into())
}

pub fn mono_font() -> SharedString {
    crate::state::default_mono().into()
}

/// Tailwind's font sizes with their line heights (GPUI's text_xs and
/// friends set only the size; text-xs is 12/16, text-sm 14/20 and so on).
pub trait TwText: Styled + Sized {
    fn tw_xs(self) -> Self {
        self.text_xs().line_height(relative(16. / 12.))
    }
    fn tw_sm(self) -> Self {
        self.text_sm().line_height(relative(20. / 14.))
    }
    fn tw_base(self) -> Self {
        self.text_base().line_height(relative(24. / 16.))
    }
    fn tw_xl(self) -> Self {
        self.text_xl().line_height(relative(28. / 20.))
    }
    fn tw_2xl(self) -> Self {
        self.text_2xl().line_height(relative(32. / 24.))
    }
}

impl<T: Styled> TwText for T {}

/// Opens the right-click menu of what is under `position`, as a right click
/// there would: MyRemote's "…" buttons open the host's ContextMenu at the
/// click point.
pub fn context_menu_at(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |w, cx| {
        let down = MouseDownEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() };
        w.dispatch_event(PlatformInput::MouseDown(down), cx);
        w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Right, position, click_count: 1, ..Default::default() }), cx);
    });
}

/// A sentence whose `backticked` parts are in the monospace font, like
/// MyRemote's `<span class="font-mono">` inside a paragraph.
pub fn mono_spans(text: &str) -> StyledText {
    let (mut plain, mut ranges) = (String::new(), Vec::new());
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 && !part.is_empty() {
            ranges.push(plain.len()..plain.len() + part.len());
        }
        plain.push_str(part);
    }
    let mono = mono_font();
    // Highlights split the text into runs at the ranges; the override then
    // sets the font of those runs.
    StyledText::new(plain).with_highlights(ranges.iter().map(|r| (r.clone(), HighlightStyle::default()))).with_font_family_overrides(ranges.into_iter().map(|r| (r, mono.clone())))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BadgeColor {
    Zinc,
    Brand,
    Green,
    Amber,
    Red,
    Outline,
}

/// UiBadge.
pub fn badge(t: impl Into<SharedString>, color: BadgeColor, cx: &App) -> Div {
    let dk = dark(cx);
    let (bg, fg, ring) = match (color, dk) {
        (BadgeColor::Zinc, true) => (c(tw::Z800), c(tw::Z300), ca(tw::Z500, 0.2)),
        (BadgeColor::Zinc, false) => (c(tw::Z100), c(tw::Z700), ca(tw::Z500, 0.2)),
        (BadgeColor::Brand, true) => (c(tw::Z100), c(tw::Z900), c(tw::Z100)),
        (BadgeColor::Brand, false) => (c(tw::Z900), c(tw::WHITE), c(tw::Z900)),
        (BadgeColor::Green, true) => (ca(tw::EMERALD500, 0.15), c(tw::EMERALD300), ca(tw::EMERALD600, 0.2)),
        (BadgeColor::Green, false) => (c(0xecfdf5), c(tw::EMERALD700), ca(tw::EMERALD600, 0.2)),
        (BadgeColor::Amber, true) => (ca(tw::AMBER500, 0.15), c(tw::AMBER300), ca(tw::AMBER500, 0.2)),
        (BadgeColor::Amber, false) => (c(0xfffbeb), c(tw::AMBER800), ca(tw::AMBER500, 0.2)),
        (BadgeColor::Red, true) => (ca(tw::ROSE500, 0.15), c(tw::ROSE300), ca(tw::ROSE600, 0.2)),
        (BadgeColor::Red, false) => (c(0xfff1f2), c(tw::ROSE700), ca(tw::ROSE600, 0.2)),
        (BadgeColor::Outline, true) => (gpui_kit::transparent_black(), c(tw::Z300), c(tw::Z600)),
        (BadgeColor::Outline, false) => (gpui_kit::transparent_black(), c(tw::Z700), ca(tw::Z400, 0.6)),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .rounded(px(6.))
        .px_1p5()
        // py-0.5 with an inset ring: the 1px border sits inside those 2px.
        .py(px(1.))
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(ring)
        .child(t.into())
}

/// HostAvatar: an icon on a raised square.
pub fn avatar(icon_name: &str, size: AvatarSize, cx: &App) -> Div {
    let (box_px, radius, icon_px) = match size {
        AvatarSize::Sm => (28., 6., 14.),
        AvatarSize::Md => (36., 8., 18.),
        AvatarSize::Lg => (44., 12., 20.),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(box_px))
        .rounded(px(radius))
        .bg(raised(cx))
        .text_color(pick(cx, tw::Z300, tw::Z600))
        .border_1()
        .border_color(pick(cx, tw::Z700, tw::Z200))
        .child(icon(icon_name).size(px(icon_px)))
}

#[derive(Clone, Copy)]
pub enum AvatarSize {
    Sm,
    Md,
    Lg,
}

/// A protocol button on a host card (SSH, SFTP, RDP, VNC).
pub fn chip(id: impl Into<ElementId>, icon_name: &str, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let dk = dark(cx);
    let (bg, fg, hbg, hfg) = if dk { (c(tw::Z800), c(tw::Z300), c(tw::Z100), c(tw::Z900)) } else { (c(tw::Z100), c(tw::Z700), c(tw::Z900), c(tw::WHITE)) };
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .h_6()
        .px_2()
        .rounded(px(6.))
        .bg(bg)
        .text_color(fg)
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(hbg).text_color(hfg))
        .child(icon(icon_name).size_3())
        .child(label.into())
}

/// The sidebar's `.nav-item` (and `.nav-item-active`).
pub fn nav_item(id: impl Into<ElementId>, icon_name: &str, label: impl Into<SharedString>, active: bool, cx: &App) -> Stateful<Div> {
    let dk = dark(cx);
    let (fg, hbg, hfg) = if dk { (c(tw::Z400), c(tw::Z800), c(tw::Z100)) } else { (c(tw::Z600), ca(tw::Z200, 0.7), c(tw::Z900)) };
    div()
        .id(id.into())
        .flex()
        .w_full()
        .items_center()
        .gap(px(10.))
        .rounded(px(8.))
        // ring-1 in CSS takes no space; the border does, so pad 1px less.
        .px(px(9.))
        // Touch screens: py-2.5 (a finger needs more room).
        .py(px(if touch() { 9. } else { 5. }))
        .tw_sm()
        .cursor_pointer()
        .border_1()
        .map(|d| {
            if active {
                d.bg(pick(cx, tw::Z800, tw::WHITE)).text_color(pick(cx, tw::WHITE, tw::Z900)).border_color(if dk { c(tw::Z700) } else { ca(tw::Z900, 0.05) }).shadow_xs()
            } else {
                d.text_color(fg).border_color(gpui_kit::transparent_black()).hover(move |s| s.bg(hbg).text_color(hfg))
            }
        })
        .child(icon(icon_name).size_4())
        .child(label.into())
}

/// UiSegmented: a pill of choices, the chosen one raised.
pub fn segmented<T: Clone + PartialEq + 'static>(
    id: &str,
    options: Vec<(SharedString, T)>,
    current: T,
    small: bool,
    cx: &App,
    on_pick: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let on_pick = std::rc::Rc::new(on_pick);
    let dk = dark(cx);
    div().flex().flex_none().rounded(px(8.)).bg(pick(cx, tw::Z800, tw::Z100)).p_0p5().children(options.into_iter().enumerate().map(|(i, (label, value))| {
        let on = value == current;
        let f = on_pick.clone();
        div()
            .id(SharedString::from(format!("{id}-{i}")))
            .flex()
            .items_center()
            .rounded(px(6.))
            .px_2p5()
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .map(|d| if small { d.h_7().tw_xs() } else { d.h_8().tw_sm() })
            .map(|d| {
                if on {
                    d.bg(pick(cx, tw::Z600, tw::WHITE)).text_color(pick(cx, tw::WHITE, tw::Z900)).shadow_sm()
                } else {
                    let h = if dk { c(tw::Z200) } else { c(tw::Z800) };
                    d.text_color(c(tw::Z500)).hover(move |s| s.text_color(h))
                }
            })
            .child(label)
            .on_click(move |_, w, cx| f(value.clone(), w, cx))
    }))
}

// --- tables -----------------------------------------------------------------------------

/// `.table th`.
pub fn th(t: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px_4()
        .py_2p5()
        .tw_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(tw::Z500))
        .child(t.into().to_uppercase())
        .bg(pick(cx, tw::Z900, tw::Z50))
}

/// The header row of a `.table` (cells laid out by the caller's widths).
pub fn thead(cx: &App) -> Div {
    div().flex().items_center().border_b_1().border_color(border(cx)).bg(pick(cx, tw::Z900, tw::Z50)).rounded_t(px(12.))
}

/// A `.table` row: a bottom hairline and a hover tint.
pub fn trow(id: impl Into<ElementId>, last: bool, cx: &App) -> Stateful<Div> {
    let hov = if dark(cx) { ca(tw::Z800, 0.3) } else { ca(tw::Z50, 0.6) };
    div()
        .id(id.into())
        .flex()
        .items_center()
        .tw_sm()
        .when(!last, |d| d.border_b_1().border_color(if dark(cx) { ca(tw::Z800, 0.7) } else { c(tw::Z100) }))
        .hover(move |s| s.bg(hov))
}

/// A `.table td` cell.
pub fn td() -> Div {
    div().px_4().py_3().min_w_0()
}

// --- overlays ---------------------------------------------------------------------------

/// UiModal's panel: title, description, a close button, the body and an
/// optional footer bar.
pub fn modal_panel(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    width: Pixels,
    body: impl IntoElement,
    footer: Option<AnyElement>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id("modal-panel")
        .w(width)
        .max_w_full()
        .rounded(px(12.))
        .bg(surface(cx))
        .border_1()
        .border_color(if dark(cx) { c(tw::Z700) } else { ca(tw::Z900, 0.1) })
        .shadow_xl()
        .occlude()
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_4()
                .border_b_1()
                .border_color(border(cx))
                .map(|d| if below_sm() { d.px_4() } else { d.px_5() })
                .py_4()
                .child(
                    div()
                        .child(div().tw_base().font_weight(FontWeight::SEMIBOLD).text_color(text(cx)).child(title.into()))
                        .when_some(description, |d, s| d.child(div().mt_0p5().tw_sm().text_color(c(tw::Z500)).child(s))),
                )
                .child(icon_btn("modal-close", "x", cx).on_click(on_close)),
        )
        .child(div().map(|d| if below_sm() { d.px_4() } else { d.px_5() }).py_4().child(body))
        .when_some(footer, |d, f| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .rounded_b(px(12.))
                    .border_t_1()
                    .border_color(border(cx))
                    .bg(if dark(cx) { ca(tw::Z900, 0.6) } else { c(tw::Z50) })
                    .px_5()
                    .py_3()
                    .child(f),
            )
        })
}

/// The dimmed backdrop of a modal (top-aligned like UiModal: 8% down).
pub fn backdrop(id: &str, window: &Window) -> Stateful<Div> {
    // UiModal: p-2 pt-[4vh] below sm, p-4 pt-[8vh] from it.
    let sm = below_sm();
    let top = f32::from(window.viewport_size().height) * if sm { 0.04 } else { 0.08 };
    div().id(SharedString::from(id.to_string())).absolute().inset_0().flex().justify_center().items_start().map(|d| if sm { d.px_2() } else { d.px_4() }).pt(px(top)).bg(ca(tw::Z950, 0.5)).occlude()
}

/// UiDrawer's panel on the right: header, a scrolling body, a footer bar.
pub fn drawer_panel(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    wide: bool,
    body: impl IntoElement,
    footer: Option<AnyElement>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .justify_end()
        .bg(ca(tw::Z950, 0.4))
        .child(
            div()
                .id("drawer-panel")
                .h_full()
                .w_full()
                .max_w(px(if wide { 672. } else { 512. }))
                .flex()
                .flex_col()
                .bg(surface(cx))
                .border_l_1()
                .border_color(if dark(cx) { c(tw::Z700) } else { ca(tw::Z900, 0.1) })
                .shadow_2xl()
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap_4()
                        .border_b_1()
                        .border_color(border(cx))
                        .map(|d| if below_sm() { d.px_4().py_3() } else { d.px_5().py_4() })
                        .child(
                            div()
                                .min_w_0()
                                .child(div().truncate().tw_base().font_weight(FontWeight::SEMIBOLD).text_color(text(cx)).child(title.into()))
                                .when_some(description, |d, s| d.child(div().mt_0p5().tw_sm().text_color(c(tw::Z500)).child(s))),
                        )
                        .child(icon_btn("drawer-close", "x", cx).on_click(on_close)),
                )
                .child(div().id("drawer-body").flex_1().min_h_0().overflow_y_scroll().map(|d| if below_sm() { d.px_4() } else { d.px_5() }).py_4().child(body))
                .when_some(footer, |d, f| {
                    d.child(div().flex().flex_wrap().items_center().gap_2().border_t_1().border_color(border(cx)).bg(if dark(cx) { ca(tw::Z900, 0.6) } else { c(tw::Z50) }).px_5().py_3().child(f))
                }),
        )
}

/// UiInput's label above a field, with an optional hint or error below.
pub fn labeled(label: impl Into<SharedString>, required: bool, field: impl IntoElement, hint: Option<SharedString>, error: Option<SharedString>, cx: &App) -> Div {
    div()
        .child(
            div()
                .mb_1()
                .flex()
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(pick(cx, tw::Z300, tw::Z700))
                .child(label.into())
                .when(required, |d| d.child(div().text_color(c(tw::ROSE500)).child("\u{a0}*"))),
        )
        .child(field)
        .map(|d| match (error, hint) {
            (Some(e), _) => d.child(div().mt_1().tw_xs().text_color(c(tw::ROSE600)).child(e)),
            (None, Some(h)) => d.child(div().mt_1().tw_xs().text_color(c(tw::Z500)).child(h)),
            _ => d,
        })
}

/// A `.field` look for gpui-component inputs: h-9, the surface color,
/// text-sm (the border comes from the theme).
pub fn field<E: Styled>(e: E, cx: &App) -> E {
    e.h_9().tw_sm().bg(surface(cx)).rounded(px(6.))
}

/// A text input with the `.field` height (36 px).
pub fn input(state: &Entity<gpui_kit::component::input::InputState>) -> gpui_kit::component::input::Input {
    touch_field(gpui_kit::component::input::Input::new(state).h_9().bg(field_bg()).context_menu(text_menu))
}

/// A finger needs more room than a mouse pointer: on touch screens a
/// `.field` is `h-11 text-base`, whatever its own size (MyRemote's style.css).
pub fn touch_field(i: gpui_kit::component::input::Input) -> gpui_kit::component::input::Input {
    // Styled::h: Input's own h() is for multi-line inputs only.
    if touch() { Styled::h(i, px(44.)).text_size(px(16.)) } else { i }
}

/// A password field with UiInput's reveal button ("Tampilkan" / "Sembunyikan").
pub fn secret_input(state: &Entity<gpui_kit::component::input::InputState>, cx: &App) -> gpui_kit::component::input::Input {
    secret_input_reveal(state, None, cx)
}

/// A password field whose eye, while the field is empty, first loads a stored
/// secret with `reveal` (UiInput's `reveal` prop in MyRemote).
pub fn secret_input_reveal(state: &Entity<gpui_kit::component::input::InputState>, reveal: Option<std::rc::Rc<dyn Fn(&mut Window, &mut App)>>, cx: &App) -> gpui_kit::component::input::Input {
    let masked = state.read(cx).presentation().is_masked();
    let empty = state.read(cx).value().is_empty();
    let reveal = reveal.filter(|_| masked && empty);
    let s = state.clone();
    let eye = div()
        .id(SharedString::from(format!("reveal-{}", state.entity_id())))
        .flex()
        .items_center()
        .cursor_pointer()
        .text_color(c(tw::Z400))
        .hover(|st| st.text_color(c(tw::Z200)))
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(if masked { "Tampilkan" } else { "Sembunyikan" }).build(w, cx))
        .child(icon(if masked { "eye" } else { "eye-off" }).size_4())
        .on_click(move |_, w, cx| match &reveal {
            Some(f) => f(w, cx),
            None => s.update(cx, |s, cx| s.toggle_masked(w, cx)),
        });
    input(state).suffix(eye)
}

/// The right-click menu of text fields and the editor, in Indonesian (the
/// widget's own is English).
pub fn text_menu(menu: gpui_kit::component::native_menu::NativeMenu, _: &mut Window, _: &mut App) -> gpui_kit::component::native_menu::NativeMenu {
    use gpui_kit::component::input::{Copy, Cut, Paste, SelectAll};
    menu.menu("Potong", Box::new(Cut)).menu("Salin", Box::new(Copy)).menu("Tempel", Box::new(Paste)).separator().menu("Pilih semua", Box::new(SelectAll))
}

/// UiToggle's switch (h-5 w-9; dark knob on light when on in dark mode).
pub fn switch(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
    let dk = dark(cx);
    let track = if on { pick(cx, tw::Z100, tw::Z900) } else { pick(cx, tw::Z700, tw::Z300) };
    let knob = if on && dk { c(tw::Z900) } else { c(tw::WHITE) };
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .h_5()
        .w_9()
        .rounded_full()
        .cursor_pointer()
        .bg(track)
        .child(div().size_4().rounded_full().bg(knob).shadow_sm().ml(px(if on { 18. } else { 2. })))
}

/// A layer over the whole window (modals, drawers), drawn above everything.
pub fn window_layer(window: &Window, child: impl IntoElement) -> impl IntoElement {
    let size = window.viewport_size();
    deferred(anchored().position(point(px(0.), px(0.))).child(div().w(size.width).h(size.height).relative().child(child))).with_priority(10)
}

/// The modal shown this frame: Esc closes it wherever the focus is (UiModal
/// listens on the window). The window's root clears it before drawing; the
/// first modal drawn (the confirmation, on top) claims it.
#[derive(Default)]
pub struct OpenModal(std::cell::RefCell<Option<std::rc::Rc<dyn Fn(&mut Window, &mut App)>>>);

impl Global for OpenModal {}

pub fn install_modal_esc(cx: &mut App) {
    cx.set_global(OpenModal::default());
    cx.intercept_keystrokes(|ev, window, cx| {
        if ev.keystroke.key != "escape" || ev.keystroke.modifiers.modified() {
            return;
        }
        // An open dropdown or menu closes first.
        if ev.context_stack.iter().any(|c| c.contains("PopupMenu")) {
            return;
        }
        let close = cx.try_global::<OpenModal>().and_then(|m| m.0.borrow().clone());
        if let Some(f) = close {
            cx.stop_propagation();
            f(window, cx);
        }
    })
    .detach();
}

/// Called by the window's root before it draws.
pub fn begin_modals(cx: &App) {
    if let Some(m) = cx.try_global::<OpenModal>() {
        m.0.replace(None);
    }
}

fn claim_modal(close: std::rc::Rc<dyn Fn(&mut Window, &mut App)>, cx: &App) {
    if let Some(m) = cx.try_global::<OpenModal>() {
        let mut slot = m.0.borrow_mut();
        if slot.is_none() {
            *slot = Some(close);
        }
    }
}

/// A UiModal over the whole window: backdrop, panel, Esc/backdrop closes.
pub fn modal(
    id: &str,
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    width: f32,
    body: impl IntoElement,
    footer: Option<AnyElement>,
    on_close: std::rc::Rc<dyn Fn(&mut Window, &mut App)>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    claim_modal(on_close.clone(), cx);
    let c1 = on_close.clone();
    let c2 = on_close.clone();
    let c3 = on_close.clone();
    window_layer(
        window,
        backdrop(id, window)
            .on_mouse_down(MouseButton::Left, move |_, w, cx| c1(w, cx))
            .on_key_down(move |e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    c3(w, cx);
                }
            })
            .child(
            modal_panel(title, description, px(width), body, footer, move |_, w, cx| c2(w, cx), cx).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        ),
    )
}

/// A UiDrawer over the whole window.
pub fn drawer(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    wide: bool,
    body: impl IntoElement,
    footer: Option<AnyElement>,
    on_close: std::rc::Rc<dyn Fn(&mut Window, &mut App)>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    // Esc closes it wherever focus is (UiDrawer's keydown listener on window).
    claim_modal(on_close.clone(), cx);
    let c2 = on_close.clone();
    window_layer(window, drawer_panel(title, description, wide, body, footer, move |_, w, cx| c2(w, cx), cx))
}

/// A ContextMenu item (icon at 70%, label), as MyRemote draws them.
pub fn menu_item(icon_name: &'static str, label: impl Into<SharedString>) -> gpui_kit::component::menu::PopupMenuItem {
    let label: SharedString = label.into();
    gpui_kit::component::menu::PopupMenuItem::element(move |_, _| {
        div().flex().w_full().items_center().gap_2().px_0p5().py(px(5.)).child(icon(icon_name).size_4().flex_none().opacity(0.7)).child(div().flex_1().child(label.clone()))
    })
}

/// UiCheckbox: a small box, its label and an optional hint below.
pub fn checkbox(id: impl Into<ElementId>, checked: bool, label: impl Into<SharedString>, hint: Option<SharedString>, cx: &App) -> Stateful<Div> {
    let dk = dark(cx);
    let (on_bg, on_fg) = if dk { (tw::Z100, tw::Z900) } else { (tw::Z900, tw::WHITE) };
    div()
        .id(id.into())
        .flex()
        .items_start()
        .gap_2()
        .tw_sm()
        .cursor_pointer()
        .child(
            div()
                .mt(px(2.))
                .flex()
                .flex_none()
                .size_4()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .map(|d| if checked { d.bg(c(on_bg)).border_color(c(on_bg)).child(icon("check").size_3().text_color(c(on_fg))) } else { d.border_color(pick(cx, tw::Z600, tw::Z300)).bg(pick(cx, tw::Z900, tw::WHITE)) }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_color(pick(cx, tw::Z200, tw::Z800)).child(label.into()))
                .when_some(hint, |d, h| d.child(div().tw_xs().text_color(c(tw::Z500)).child(h))),
        )
}

/// A ContextMenu item with a hint on the right (MyRemote's menu `hint`).
pub fn menu_hint(label: impl Into<SharedString>, hint: Option<String>) -> gpui_kit::component::menu::PopupMenuItem {
    let label: SharedString = label.into();
    gpui_kit::component::menu::PopupMenuItem::element(move |_, _| {
        div()
            .flex()
            .w_full()
            .items_center()
            .gap_2()
            .px_0p5()
            .py(px(5.))
            .child(div().flex_1().child(label.clone()))
            .when_some(hint.clone(), |d, h| d.child(div().tw_xs().text_color(c(tw::Z400)).child(h)))
    })
}

/// A turning loader-circle (`animate-spin`).
pub fn spinner(size: Pixels) -> impl IntoElement {
    icon("loader-circle").size(size).with_animation("spin", Animation::new(std::time::Duration::from_secs(1)).repeat(), |i, delta| i.transform(Transformation::rotate(percentage(delta))))
}

/// A ContextMenu item with only a label (red when `danger`).
pub fn menu_text(label: impl Into<SharedString>, danger: bool) -> gpui_kit::component::menu::PopupMenuItem {
    let label: SharedString = label.into();
    gpui_kit::component::menu::PopupMenuItem::element(move |_, _| {
        div().flex().w_full().items_center().px_0p5().py(px(5.)).when(danger, |d| d.text_color(c(tw::ROSE600))).child(label.clone())
    })
}

/// A red ContextMenu item (delete).
pub fn menu_danger(icon_name: &'static str, label: impl Into<SharedString>) -> gpui_kit::component::menu::PopupMenuItem {
    let label: SharedString = label.into();
    gpui_kit::component::menu::PopupMenuItem::element(move |_, _| {
        div().flex().w_full().items_center().gap_2().px_0p5().py(px(5.)).text_color(c(tw::ROSE600)).child(icon(icon_name).size_4().flex_none().opacity(0.7)).child(div().flex_1().child(label.clone()))
    })
}

/// MyRemote's formatDate: "2 Des 2026, 20.09" (local time).
pub fn format_date(t: chrono::DateTime<chrono::Utc>) -> String {
    use chrono::{Datelike, Timelike};
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"];
    let l = t.with_timezone(&chrono::Local);
    format!("{} {} {}, {:02}.{:02}", l.day(), MONTHS[l.month0() as usize], l.year(), l.hour(), l.minute())
}

/// MyRemote's formatAgo (Intl "id-ID", numeric auto).
pub fn format_ago(t: chrono::DateTime<chrono::Utc>) -> String {
    let s = (chrono::Utc::now() - t).num_seconds().max(0);
    match s {
        0 => "sekarang".into(),
        1..=59 => format!("{s} detik yang lalu"),
        60..=3599 => format!("{} menit yang lalu", (s as f64 / 60.).round() as i64),
        3600..=86399 => format!("{} jam yang lalu", (s as f64 / 3600.).round() as i64),
        _ if s < 7 * 86400 => match (s as f64 / 86400.).round() as i64 {
            1 => "kemarin".into(),
            d => format!("{d} hari yang lalu"),
        },
        _ => format_date(t),
    }
}

/// MyRemote's formatBytes.
pub fn format_bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut v = n as f64 / 1024.;
    let mut i = 0;
    while v >= 1024. && i < units.len() - 1 {
        v /= 1024.;
        i += 1;
    }
    if v < 10. { format!("{v:.1} {}", units[i]) } else { format!("{v:.0} {}", units[i]) }
}

/// MyRemote's formatDuration.
pub fn format_duration(seconds: i64) -> String {
    let s = seconds.max(0);
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h} j {m} mnt")
    } else if m > 0 {
        format!("{m} mnt {s} dtk")
    } else {
        format!("{s} dtk")
    }
}

/// UiToggle: a label (and hint) on the left, the switch on the right; the
/// whole row toggles.
pub fn toggle_row(id: impl Into<ElementId>, label: impl Into<SharedString>, hint: Option<SharedString>, on: bool, cx: &App) -> Stateful<Div> {
    let id: ElementId = id.into();
    div()
        .id(id.clone())
        .flex()
        .items_start()
        .justify_between()
        .gap_4()
        .tw_sm()
        .cursor_pointer()
        .child(div().flex_1().min_w_0().child(div().text_color(pick(cx, tw::Z200, tw::Z800)).child(label.into())).when_some(hint, |d, h| d.child(div().tw_xs().text_color(c(tw::Z500)).child(h))))
        .child(switch(SharedString::from(format!("{id:?}-switch")), on, cx).flex_none().mt_0p5())
}

/// A settings `.card` section with its heading.
pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    card(cx).p_5().flex().flex_col().gap_4().child(div().font_weight(FontWeight::MEDIUM).text_color(text(cx)).child(title.into()))
}
