//! The first screen: create the vault (first run) or unlock it.

use crate::ds::TwText as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::{MIN_PASSWORD_LENGTH, VaultError};

use crate::ds::{self, tw};
use crate::{secrets, state, ui};

/// Emitted once the vault is open.
pub struct Unlocked;

pub struct UnlockView {
    creating: bool,
    password: Entity<InputState>,
    confirm: Entity<InputState>,
    remember: bool,
    error: Option<String>,
    busy: bool,
}

impl EventEmitter<Unlocked> for UnlockView {}

impl UnlockView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let creating = !state::vault(cx).exists();
        let password = cx.new(|cx| {
            InputState::new(window, cx).masked(true)
        });
        let confirm = cx.new(|cx| InputState::new(window, cx).masked(true));
        for input in [&password, &confirm] {
            cx.subscribe_in(input, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.submit(window, cx);
                }
            })
            .detach();
        }
        // Nothing focused, as in MyRemote (UnlockView does not autofocus).
        window.blur(cx);
        UnlockView { creating, password, confirm, remember: false, error: None, busy: false }
    }

    /// Opens the vault with the key remembered on this device, if any.
    pub fn try_remembered(cx: &mut App) -> bool {
        let v = state::vault(cx);
        if !v.exists() {
            return false;
        }
        match secrets::remembered_vault_key(v.path()) {
            Some(key) => v.unlock_with_key(&key).is_ok(),
            None => false,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let pw = self.password.read(cx).value().to_string();
        if self.creating {
            if pw.chars().count() < MIN_PASSWORD_LENGTH {
                self.error = Some(format!("Kata sandi minimal {MIN_PASSWORD_LENGTH} karakter"));
                cx.notify();
                return;
            }
            if pw != self.confirm.read(cx).value().as_ref() {
                self.error = Some("Kedua kata sandi tidak sama".into());
                cx.notify();
                return;
            }
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let v = state::vault(cx);
        let creating = self.creating;
        let remember = self.remember;
        // Argon2id takes a moment: off the UI thread.
        let task = cx.background_spawn(async move { if creating { v.create(&pw) } else { v.unlock(&pw) } });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(()) => {
                        let v = state::vault(cx);
                        if remember {
                            if let Some(key) = v.data_key()
                                && !secrets::remember_vault_key(v.path(), &key)
                            {
                                ui::notify_error(window, cx, "Keychain sistem tidak tersedia; vault tidak diingat di perangkat ini");
                            }
                        } else {
                            secrets::forget_vault_key(v.path());
                        }
                        cx.emit(Unlocked);
                    }
                    Err(VaultError::WrongPassword) => {
                        this.error = Some("Kata sandi salah".into());
                        this.password.update(cx, |p, cx| p.set_value("", window, cx));
                    }
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let v = state::vault(cx);
        secrets::forget_vault_key(v.path());
        match v.reset() {
            Ok(()) => {
                self.creating = true;
                self.error = None;
                self.password.update(cx, |p, cx| p.set_value("", window, cx));
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify();
    }
}

impl Render for UnlockView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = state::vault(cx).path().display().to_string();
        let file = state::vault(cx).path().file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let dk = ds::dark(cx);
        let (title, subtitle) = if self.creating { ("Buat vault", "Semua data tersimpan terenkripsi di perangkat ini".to_string()) } else { ("Buka kunci", file) };
        let logo = div()
            .flex()
            .size_12()
            .items_center()
            .justify_center()
            .rounded_xl()
            .bg(ds::pick(cx, tw::Z100, tw::Z900))
            .child(ds::icon("terminal").size_6().text_color(ds::pick(cx, tw::Z900, tw::WHITE)));
        let mut form = div().flex().flex_col().gap_4();
        form = form.child(div().tw_sm().text_color(ds::pick(cx, tw::Z300, tw::Z600)).child(if self.creating {
            "Buat kata sandi utama. Semua host, login dan kunci disimpan terenkripsi di perangkat ini dan hanya terbuka dengan kata sandi ini. Kata sandi tidak dapat dipulihkan."
        } else {
            "Masukkan kata sandi untuk membuka login yang tersimpan."
        }));
        let password = ds::labeled(if self.creating { "Kata sandi utama" } else { "Kata sandi" }, true, crate::ds::secret_input(&self.password, cx), None, None, cx);
        form = if self.creating {
            form.child(password).child(ds::labeled("Ulangi kata sandi", true, crate::ds::secret_input(&self.confirm, cx), None, None, cx))
        } else {
            form.child(
                div().child(password).child(
                    div()
                        .id("forgot")
                        .mt_1()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .underline()
                        .cursor_pointer()
                        .text_color(ds::pick(cx, tw::Z100, tw::Z900))
                        .hover(move |s| s.text_color(if dk { ds::c(tw::Z300) } else { ds::c(tw::Z600) }))
                        .child("Lupa kata sandi?")
                        .on_click(cx.listener(|_, _, w, cx| {
                            let view = cx.entity().downgrade();
                            ui::confirm(w, cx, "Hapus vault?", "Kata sandi utama tidak dapat dipulihkan. Menghapus vault berarti semua host, login dan kunci di perangkat ini hilang; pulihkan dari file cadangan setelahnya bila ada.", "Hapus vault", move |w, cx| {
                                let _ = view.update(cx, |this, cx| this.reset(w, cx));
                            });
                        })),
                ),
            )
        };
        form = form
            .child(ds::checkbox("remember", self.remember, "Ingat di perangkat ini", Some("Kunci vault disimpan di keychain sistem".into()), cx).on_click(cx.listener(|this, _, _, cx| {
                this.remember = !this.remember;
                cx.notify();
            })))
            .when_some(self.error.clone(), |d, e| d.child(div().rounded(px(6.)).bg(if dk { ds::ca(tw::ROSE500, 0.1) } else { ds::c(0xfff1f2) }).px_3().py_2().tw_sm().text_color(ds::pick(cx, tw::ROSE300, tw::ROSE700)).child(e)));
        let submit = ds::button_off("submit", ds::Variant::Primary, ds::BtnSize::Md, self.busy, cx)
            .w_full()
            .justify_center()
            .when(self.busy, |b| b.child(ds::spinner(px(16.))))
            .child(if self.creating { "Buat vault" } else { "Buka" })
            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)));
        form = form.child(submit);
        div()
            .id("unlock")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_y_scroll()
            .bg(ds::pick(cx, tw::Z950, tw::Z100))
            .px_4()
            .py_12()
            .child(
                div()
                    .w_full()
                    .max_w(px(384.))
                    .child(
                        div()
                            .mb_8()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_3()
                            .text_center()
                            .child(logo)
                            .child(div().child(div().tw_xl().font_weight(FontWeight::SEMIBOLD).child(title)).when(!subtitle.is_empty(), |d| d.child(div().mt_1().tw_sm().text_color(ds::c(tw::Z500)).child(subtitle)))),
                    )
                    .child(ds::card(cx).p_6().child(form))
                    .child(
                        div()
                            .mt_6()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .items_center()
                            .tw_xs()
                            .text_color(ds::c(tw::Z500))
                            .child(div().flex().max_w_full().items_center().gap(px(6.)).child(ds::icon("hard-drive").size_3p5().flex_none()).child(div().truncate().font_family(ds::mono_font()).child(path)))
                            .child(div().text_color(ds::c(tw::Z400)).child(format!("OpenRemote {}", env!("CARGO_PKG_VERSION")))),
                    ),
            )
    }
}
