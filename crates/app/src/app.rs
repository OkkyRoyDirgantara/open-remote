//! The window's root: the unlock screen, then the workspace.

use gpui_kit::component::*;
use gpui_kit::*;

use crate::state;
use crate::views::unlock::{UnlockView, Unlocked};
use crate::views::workspace::{Locked, Workspace};

actions!(openremote, [Quit]);

pub fn bind_keys(cx: &mut App) {
    crate::ds::install_modal_esc(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([KeyBinding::new("ctrl-q", Quit, None)]);
    crate::views::workspace::bind_keys(cx);
    crate::terminal::bind_keys(cx);
    crate::desktop::bind_keys(cx);
    crate::views::editor::bind_keys(cx);
    crate::views::code::bind_keys(cx);
}

enum Screen {
    Unlock(Entity<UnlockView>),
    Main(Entity<Workspace>),
}

pub struct OpenRemote {
    screen: Screen,
}

impl OpenRemote {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::x11_touch::start(window, cx);
        let mut this = OpenRemote { screen: Screen::Unlock(cx.new(|cx| UnlockView::new(window, cx))) };
        if UnlockView::try_remembered(cx) {
            this.open_workspace(window, cx);
        } else {
            this.show_unlock(window, cx);
        }
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        this
    }

    fn show_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| UnlockView::new(window, cx));
        cx.subscribe_in(&view, window, |this, _, _: &Unlocked, window, cx| this.open_workspace(window, cx)).detach();
        self.screen = Screen::Unlock(view);
        cx.notify();
    }

    fn open_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ws = cx.new(|cx| Workspace::new(window, cx));
        cx.subscribe_in(&ws, window, |this, _, _: &Locked, window, cx| {
            let _ = state::vault(cx).lock();
            this.show_unlock(window, cx);
        })
        .detach();
        self.screen = Screen::Main(ws);
        cx.notify();
    }
}

impl Render for OpenRemote {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::ds::begin_modals(cx);
        let vs = window.viewport_size();
        crate::ds::set_view_size(f32::from(vs.width), f32::from(vs.height));
        crate::ds::note_input(window);
        let confirm = crate::ui::render_confirm(window, cx);
        let toasts = crate::ui::render_toasts(window, cx);
        let theme = cx.theme();
        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            // Tailwind's line heights (text-sm: 20 px), not GPUI's 1.618.
            .line_height(relative(1.43))
            .child(match &self.screen {
                Screen::Unlock(v) => v.clone().into_any_element(),
                Screen::Main(v) => v.clone().into_any_element(),
            })
            .children(toasts)
            .children(confirm)
    }
}
