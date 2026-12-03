//! Asks for a login when a host has none stored (or it was refused):
//! MyRemote's LoginPromptModal.

use crate::ds::TwText as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use or_vault::{CredentialKind, Id, Protocol};

use crate::ds::{self, BtnSize, Variant, tw};
use crate::{state, ui};

/// The login given, and whether to keep it with the host.
pub struct Submitted {
    pub username: String,
    pub password: String,
    /// A keychain entry instead of a typed login.
    pub credential: Option<Id>,
    pub save: bool,
}

/// The prompt is done (submitted or cancelled).
pub struct Dismissed;

type OnSubmit = std::rc::Rc<dyn Fn(Submitted, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Password,
    Keychain,
}

pub struct LoginPrompt {
    on_submit: OnSubmit,
    title: String,
    description: String,
    protocol: Protocol,
    error: Option<String>,
    mode: Mode,
    username: Entity<InputState>,
    password: Entity<InputState>,
    credential: Option<Id>,
    save: bool,
}

impl EventEmitter<Dismissed> for LoginPrompt {}

impl LoginPrompt {
    pub fn new(
        host_name: &str,
        address: &str,
        protocol: Protocol,
        label: &str,
        username: String,
        error: Option<String>,
        on_submit: impl Fn(Submitted, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let username = cx.new(|cx| InputState::new(window, cx).default_value(username));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        for i in [&username, &password] {
            cx.subscribe_in(i, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.submit(window, cx);
                }
            })
            .detach();
        }
        // Nothing focused, as in MyRemote (LoginPromptModal does not autofocus).
        window.blur(cx);
        LoginPrompt {
            on_submit: std::rc::Rc::new(on_submit),
            title: format!("Login ke {host_name}"),
            description: format!("{label}, {address}"),
            protocol,
            error,
            mode: Mode::Password,
            username,
            password,
            credential: None,
            save: true,
        }
    }

    /// Keychain entries that fit the protocol: (id, "name (user)").
    fn keychain(&self, cx: &App) -> Vec<(Id, String)> {
        let ssh = self.protocol == Protocol::Ssh;
        state::read(cx, |d| {
            d.credentials
                .iter()
                .filter(|c| c.in_keychain && (ssh || c.kind == CredentialKind::Password))
                .map(|c| (c.id, if c.username.is_empty() { c.name.clone() } else { format!("{} ({})", c.name, c.username) }))
                .collect()
        })
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let vnc = self.protocol == Protocol::Vnc;
        let submitted = match self.mode {
            Mode::Keychain => {
                let Some(id) = self.credential else { return };
                Submitted { username: String::new(), password: String::new(), credential: Some(id), save: self.save }
            }
            Mode::Password => {
                let username = if vnc { String::new() } else { self.username.read(cx).value().trim().to_string() };
                let password = self.password.read(cx).value().to_string();
                // Both are required (VNC: the password).
                if (!vnc && username.is_empty()) || password.is_empty() {
                    let empty = if !vnc && username.is_empty() { &self.username } else { &self.password };
                    empty.update(cx, |i, cx| i.focus(window, cx));
                    return;
                }
                Submitted { username, password, credential: None, save: self.save }
            }
        };
        cx.emit(Dismissed);
        let on_submit = self.on_submit.clone();
        // After this update ends, so the workspace can open the session.
        window.defer(cx, move |window, cx| on_submit(submitted, window, cx));
    }
}

impl Render for LoginPrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vnc = self.protocol == Protocol::Vnc;
        let keychain = self.keychain(cx);
        let me = cx.entity().downgrade();
        let mut body = div().flex().flex_col().gap_4();
        if let Some(e) = &self.error {
            body = body.child(div().rounded(px(6.)).bg(if ds::dark(cx) { ds::ca(tw::ROSE500, 0.1) } else { ds::c(0xfff1f2) }).px_3().py_2().tw_sm().text_color(ds::pick(cx, tw::ROSE300, tw::ROSE700)).child(e.clone()));
        }
        if !keychain.is_empty() {
            let w = me.clone();
            body = body.child(div().flex().child(ds::segmented("login-mode", vec![("Username & password".into(), Mode::Password), ("Dari keychain".into(), Mode::Keychain)], self.mode, true, cx, move |m, _, cx| {
                let _ = w.update(cx, |this, cx| {
                    this.mode = m;
                    cx.notify();
                });
            })));
        }
        match self.mode {
            Mode::Password => {
                if !vnc {
                    let hint = (self.protocol == Protocol::Rdp).then(|| SharedString::from("Akun domain: DOMAIN\\user atau user@domain"));
                    body = body.child(ds::labeled("Username", true, ds::input(&self.username), hint, None, cx));
                }
                body = body.child(ds::labeled(if vnc { "Password VNC" } else { "Password" }, true, crate::ds::secret_input(&self.password, cx), None, None, cx));
            }
            Mode::Keychain => {
                let current = self.credential.and_then(|id| keychain.iter().find(|(k, _)| *k == id)).map_or("Pilih".to_string(), |(_, l)| l.clone());
                let options = keychain.iter().map(|(id, l)| (SharedString::from(l.clone()), *id)).collect();
                body = body.child(ds::labeled("Keychain", false, ui::picker("login-keychain", current, options, self.credential, me.clone(), |this: &mut Self, id, _, cx| {
                    this.credential = Some(id);
                    cx.notify();
                }), None, None, cx));
            }
        }
        body = body.child(ds::checkbox("login-save", self.save, "Simpan login untuk host ini", Some("Disimpan terenkripsi di vault Anda; koneksi berikutnya tidak bertanya lagi".into()), cx).on_click(cx.listener(|this, _, _, cx| {
            this.save = !this.save;
            cx.notify();
        })));
        let w = me.clone();
        let close: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::new(move |_, cx| {
            let _ = w.update(cx, |_, cx| cx.emit(Dismissed));
        });
        let c2 = close.clone();
        let footer = div()
            .flex()
            .gap_2()
            .child(ds::button("login-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(move |_, w, cx| c2(w, cx)))
            .child(ds::button("login-submit", Variant::Primary, BtnSize::Md, cx).child(ds::icon("key-round").size_4()).child("Hubungkan").on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))))
            .into_any_element();
        ds::modal("login-prompt", self.title.clone(), Some(self.description.clone().into()), 384., body, Some(footer), close, window, cx)
    }
}
