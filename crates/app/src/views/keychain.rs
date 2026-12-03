//! The keychain (as in MyRemote): SSH keys and identities (username and
//! password) hosts can share, as cards; the editor is a drawer that also
//! makes key pairs, imports key files and installs a public key on a host
//! (like ssh-copy-id).

use crate::ds::TwText as _;
use std::rc::Rc;

use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::grant::{SessionKind, SessionRequest};
use or_vault::*;

use crate::ds::{self, BtnSize, Variant, tw};
use crate::{state, ui};

struct Form {
    id: Option<Id>,
    kind: CredentialKind,
    name: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    key: Entity<TextareaState>,
    passphrase: Entity<InputState>,
    rsa: bool,
    generating: bool,
    install_host: Option<Id>,
    installing: bool,
    error: Option<String>,
}

pub struct KeychainView {
    form: Option<Form>,
}

impl KeychainView {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        KeychainView { form: None }
    }

    /// Kunci SSH baru.
    pub fn new_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(None, CredentialKind::PrivateKey, window, cx);
    }

    fn edit(&mut self, id: Option<Id>, kind: CredentialKind, window: &mut Window, cx: &mut Context<Self>) {
        let c = id.and_then(|id| state::read(cx, |d| d.credential(id).cloned()));
        let keep = if c.as_ref().is_some_and(|c| !c.secret.is_empty()) { "Kosongkan bila tidak diubah" } else { "" };
        let kind = c.as_ref().map_or(kind, |c| c.kind);
        let (name, username) = (c.as_ref().map(|c| c.name.clone()).unwrap_or_default(), c.as_ref().map(|c| c.username.clone()).unwrap_or_default());
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("mis. Laptop kantor").default_value(name));
        // Nothing focused, as in MyRemote's drawers (not the page behind it either).
        window.blur(cx);
        self.form = Some(Form {
            id,
            kind,
            name,
            username: cx.new(|cx| InputState::new(window, cx).default_value(username)),
            password: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(keep)),
            key: cx.new(|cx| TextareaState::new(window, cx).rows(6).placeholder(if keep.is_empty() { "-----BEGIN OPENSSH PRIVATE KEY-----" } else { keep })),
            passphrase: cx.new(|cx| InputState::new(window, cx).masked(true)),
            rsa: false,
            generating: false,
            install_host: None,
            installing: false,
            error: None,
        });
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        let name = f.name.read(cx).value().to_string();
        let passphrase = f.passphrase.read(cx).value().to_string();
        let secret = match f.kind {
            CredentialKind::Password => f.password.read(cx).value().to_string(),
            CredentialKind::PrivateKey => {
                let k = f.key.read(cx).value().trim().to_string();
                if k.is_empty() { k } else { k + "\n" }
            }
        };
        let mut public_key = String::new();
        if f.kind == CredentialKind::PrivateKey && !secret.is_empty() {
            match or_remote::keys::public_key_of(&secret, &passphrase) {
                Ok(p) => public_key = p,
                Err(e) => {
                    f.error = Some(e.to_string());
                    cx.notify();
                    return;
                }
            }
        }
        let login = LoginInput { kind: f.kind, username: f.username.read(cx).value().to_string(), secret, passphrase, public_key };
        let id = f.id;
        match state::update(cx, |d| match id {
            Some(id) => update_key(d, id, &name, &login),
            None => create_key(d, &name, &login).map(|_| ()),
        }) {
            Ok(()) => {
                self.form = None;
                ui::notify_ok(window, cx, "Tersimpan di keychain");
            }
            Err(e) => {
                if let Some(f) = self.form.as_mut() {
                    f.error = Some(e.to_string());
                }
            }
        }
        cx.notify();
    }

    /// Makes a key pair into the form (saved with Simpan).
    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.form.as_mut() else { return };
        f.generating = true;
        let passphrase = f.passphrase.read(cx).value().to_string();
        let kind = if f.rsa { "rsa" } else { "ed25519" };
        let name = f.name.read(cx).value().to_string();
        let comment = format!("{}@openremote", if name.trim().is_empty() { "kunci" } else { name.trim() });
        let task = cx.background_spawn(async move { or_remote::keys::generate(kind, &passphrase, &comment) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            this.update_in(cx, |this, window, cx| {
                let Some(f) = this.form.as_mut() else { return };
                f.generating = false;
                match res {
                    Ok(p) => {
                        ui::notify_ok(window, cx, "Kunci baru dibuat; simpan untuk memakainya");
                        f.key.update(cx, |k, cx| k.set_value(p.private_key, window, cx));
                        if f.name.read(cx).value().trim().is_empty() {
                            f.name.update(cx, |i, cx| i.set_value(if kind == "rsa" { "Kunci RSA" } else { "Kunci Ed25519" }, window, cx));
                        }
                    }
                    Err(e) => f.error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Pilih private key".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let text = match std::fs::metadata(&p) {
                Ok(m) if m.len() > 64 * 1024 => Err("file terlalu besar untuk sebuah private key".to_string()),
                _ => std::fs::read_to_string(&p).map_err(|e| e.to_string()),
            };
            let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                let Some(f) = this.form.as_mut() else { return };
                match text {
                    Ok(t) => {
                        f.key.update(cx, |k, cx| k.set_value(t, window, cx));
                        if f.name.read(cx).value().trim().is_empty() {
                            f.name.update(cx, |i, cx| i.set_value(stem, window, cx));
                        }
                    }
                    Err(e) => f.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn delete(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let (name, used) = state::read(cx, |d| (d.credential(id).map(|c| c.name.clone()).unwrap_or_default(), d.usage_count(id)));
        let body = if used > 0 { format!("Dipakai oleh {used} host/login. Host itu akan menanyakan login lagi.") } else { format!("\"{name}\" akan dihapus.") };
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Hapus dari keychain?", body, "Hapus", move |window, cx| match state::update(cx, |d| delete_key(d, id)) {
            Ok(()) => {
                let _ = view.update(cx, |v, cx| {
                    v.form = None;
                    cx.notify();
                });
            }
            Err(e) => ui::notify_error(window, cx, e),
        });
    }

    /// Adds the key's public half to ~/.ssh/authorized_keys on `host`.
    fn install(&mut self, key: Id, host: Id, window: &mut Window, cx: &mut Context<Self>) {
        let (pubkey, grant) = match state::vault(cx).read(|d| {
            let pk = d.credential(key).map(|c| c.public_key.clone()).unwrap_or_default();
            (pk, grant::grant(d, &SessionRequest { host_id: host, kind: SessionKind::Ssh, credential_id: None, typed: None }))
        }) {
            Ok((pk, Ok(g))) => (pk, g),
            Ok((_, Err(e))) => return ui::notify_error(window, cx, format!("Host belum punya login yang bisa dipakai: {e}")),
            Err(e) => return ui::notify_error(window, cx, e),
        };
        let line = match or_remote::keys::authorized_line(&pubkey) {
            Ok(l) => l,
            Err(e) => return ui::notify_error(window, cx, e),
        };
        if let Some(f) = self.form.as_mut() {
            f.installing = true;
        }
        let ctx = state::remote_context(cx);
        let rx = or_remote::spawn(async move { or_remote::exec::run(&grant, &ctx, &or_remote::keys::install_command(&line), &or_remote::ConnLog::default()).await });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(f) = this.form.as_mut() {
                    f.installing = false;
                }
                match res {
                    Ok(Ok(r)) if r.output.ends_with("OK") => ui::notify_ok(window, cx, "Public key ditambahkan ke authorized_keys host"),
                    Ok(Ok(r)) => ui::notify_error(window, cx, format!("Gagal memasang key: {}", r.output)),
                    Ok(Err(e)) => ui::notify_error(window, cx, format!("{e:#}")),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn render_form(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.form.as_ref()?;
        let weak = cx.entity().downgrade();
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let existing = f.id.and_then(|id| data.credential(id).cloned());
        let kind = f.kind;
        let mut body = div().flex().flex_col().gap_4();
        if existing.is_none() {
            let w = weak.clone();
            body = body.child(div().flex().child(ds::segmented("key-kind", vec![("Kunci SSH".into(), CredentialKind::PrivateKey), ("Username & password".into(), CredentialKind::Password)], kind, false, cx, move |k, _, cx| {
                let _ = w.update(cx, |v, cx| {
                    if let Some(f) = v.form.as_mut() {
                        f.kind = k;
                    }
                    cx.notify();
                });
            })));
        }
        body = body
            .child(ds::labeled("Nama", true, ds::input(&f.name), None, None, cx))
            .child(ds::labeled("Username", false, ds::input(&f.username), Some("Opsional untuk kunci SSH".into()), None, cx));
        if kind == CredentialKind::Password {
            let reveal = existing.as_ref().filter(|c| !c.secret.is_empty()).map(|c| (c.id, c.name.clone()));
            body = body.child(ds::labeled(
                "Password",
                false,
                div().flex().gap_2().child(div().flex_1().child(crate::ds::secret_input(&f.password, cx))).when_some(reveal, |d, (cid, name)| {
                    d.child(ds::button("reveal-pw", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("eye").size_4()).child("Tampilkan").on_click(cx.listener(move |this, _, w, cx| {
                        if let Some(f) = this.form.as_ref() {
                            let pw = f.password.clone();
                            ui::reveal_into(cid, pw, name.clone(), w, cx, |i, s, w, cx| {
                                i.set_value(s, w, cx);
                                i.set_masked(false, w, cx);
                            });
                        }
                    })))
                }),
                None,
                None,
                cx,
            ));
        } else {
            let typed = f.key.read(cx).value().to_string();
            let public = if !typed.trim().is_empty() { or_remote::keys::public_key_of(&typed, &f.passphrase.read(cx).value()).ok() } else { existing.as_ref().map(|c| c.public_key.clone()).filter(|p| !p.is_empty()) };
            let stored = existing.as_ref().filter(|c| !c.secret.is_empty() && typed.is_empty()).map(|c| (c.id, c.name.clone()));
            let w = weak.clone();
            body = body
                .child(ds::labeled("Private key", false, Textarea::new(&f.key).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).font_family(ds::mono_font()).tw_xs().h(px(112.)), None, None, cx))
                .child(ds::labeled("Passphrase", false, crate::ds::secret_input(&f.passphrase, cx), Some("Untuk kunci terenkripsi, atau untuk mengenkripsi kunci yang dibuat".into()), None, cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap_2()
                        .when_some(stored, |d, (cid, name)| {
                            d.child(ds::button("show-key", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("eye").size_4()).child("Tampilkan kunci").on_click(cx.listener(move |this, _, w, cx| {
                                if let Some(f) = this.form.as_ref() {
                                    let key = f.key.clone();
                                    ui::reveal_into(cid, key, name.clone(), w, cx, |i, s, w, cx| i.set_value(s, w, cx));
                                }
                            })))
                        })
                        .child(ds::button("key-file", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("file-key").size_4()).child("Impor file").on_click(cx.listener(|this, _, w, cx| this.pick_file(w, cx))))
                        .child(div().pb_2().tw_xs().text_color(ds::c(tw::Z400)).child("atau"))
                        .child(div().w(px(132.)).child(ui::picker("gen-type", if f.rsa { "RSA 4096" } else { "Ed25519" }, vec![("Ed25519".into(), false), ("RSA 4096".into(), true)], Some(f.rsa), w, |this: &mut KeychainView, rsa, _, cx| {
                            if let Some(f) = this.form.as_mut() {
                                f.rsa = rsa;
                            }
                            cx.notify();
                        })))
                        .child(ds::button_off("gen", Variant::Secondary, BtnSize::Md, f.generating, cx).child(ds::icon("sparkles").size_4()).child(if f.generating { "Membuat…" } else { "Buat kunci" }).on_click(cx.listener(|this, _, w, cx| this.generate(w, cx)))),
                );
            if let Some(pk) = public {
                let pk2 = pk.clone();
                let mut box_ = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .rounded(px(8.))
                    .bg(if ds::dark(cx) { ds::c(tw::Z800).opacity(0.5) } else { ds::c(tw::Z50) })
                    .p_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child("Public key"))
                            .child(ds::button("copy-pub", Variant::Ghost, BtnSize::Sm, cx).child(ds::icon("copy").size_4()).child("Salin").on_click(cx.listener(move |_, _, w, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(pk2.clone()));
                                ui::notify_ok(w, cx, "Public key disalin");
                            }))),
                    )
                    .child(div().tw_xs().font_family(ds::mono_font()).text_color(ds::pick(cx, tw::Z400, tw::Z600)).child(pk));
                if let Some(key_id) = existing.as_ref().map(|c| c.id) {
                    let hosts: Vec<(SharedString, Option<Id>)> = std::iter::once(("Pilih host".into(), None)).chain(data.hosts.iter().filter(|h| h.has(Protocol::Ssh)).map(|h| (SharedString::from(format!("{} ({})", h.name, h.address)), Some(h.id)))).collect();
                    let label = f.install_host.and_then(|h| data.host(h)).map_or("Pilih host".to_string(), |h| format!("{} ({})", h.name, h.address));
                    let target = f.install_host;
                    box_ = box_.child(
                        div()
                            .flex()
                            .items_end()
                            .gap_2()
                            .pt_1()
                            .child(div().flex_1().child(ds::labeled(
                                "Pasang ke host (seperti ssh-copy-id)",
                                false,
                                ui::picker("install-host", label, hosts, Some(target), weak.clone(), |this: &mut KeychainView, h, _, cx| {
                                    if let Some(f) = this.form.as_mut() {
                                        f.install_host = h;
                                    }
                                    cx.notify();
                                }),
                                None,
                                None,
                                cx,
                            )))
                            .child(ds::button_off("install", Variant::Secondary, BtnSize::Md, target.is_none() || f.installing, cx).child(ds::icon("send").size_4()).child(if f.installing { "Memasang…" } else { "Pasang" }).on_click(cx.listener(move |this, _, w, cx| {
                                if let Some(h) = target {
                                    this.install(key_id, h, w, cx);
                                }
                            }))),
                    );
                }
                body = body.child(box_);
            }
        }
        if let Some(e) = &f.error {
            body = body.child(div().rounded(px(6.)).bg(if ds::dark(cx) { ds::c(tw::ROSE500).opacity(0.1) } else { ds::c(0xfff1f2) }).px_3().py_2().tw_sm().text_color(ds::danger(cx)).child(e.clone()));
        }
        let id = f.id;
        let footer = div()
            .flex()
            .flex_1()
            .items_center()
            .gap_2()
            .when_some(id, |d, id| {
                d.child(ds::button("k-del", Variant::Ghost, BtnSize::Md, cx).text_color(ds::c(tw::ROSE600)).child(ds::icon("trash").size_4()).child("Hapus").on_click(cx.listener(move |this, _, w, cx| this.delete(id, w, cx))))
            })
            .child(div().flex_1())
            .child(ds::button("k-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                this.form = None;
                cx.notify();
            })))
            .child(ds::button("k-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| this.save(w, cx))))
            .into_any_element();
        let title = match (&existing, kind) {
            (Some(c), _) => c.name.clone(),
            (None, CredentialKind::PrivateKey) => "Kunci SSH baru".into(),
            (None, CredentialKind::Password) => "Identitas baru".into(),
        };
        let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.form = None;
                cx.notify();
            });
        });
        Some(ds::drawer(title, None, false, body, Some(footer), close, window, cx).into_any_element())
    }
}

impl Render for KeychainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let items = data.keychain();
        let keys: Vec<Credential> = items.iter().filter(|c| c.kind == CredentialKind::PrivateKey).map(|c| (*c).clone()).collect();
        let identities: Vec<Credential> = items.iter().filter(|c| c.kind == CredentialKind::Password).map(|c| (*c).clone()).collect();
        let hov = ds::pick(cx, tw::Z600, tw::Z400);
        let header = ds::page_header(
            "Keychain",
            None,
            div()
                .flex()
                .gap_2()
                .child(ds::button("new-identity", Variant::Secondary, BtnSize::Md, cx).child(ds::icon("user-round").size_4()).child("Identitas").on_click(cx.listener(|this, _, w, cx| this.edit(None, CredentialKind::Password, w, cx))))
                .child(ds::button("new-key", Variant::Primary, BtnSize::Md, cx).child(ds::icon("plus").size_4()).child("Kunci SSH").on_click(cx.listener(|this, _, w, cx| this.edit(None, CredentialKind::PrivateKey, w, cx)))),
            cx,
        );
        let mut content = div().child(header);
        if items.is_empty() {
            content = content.child(ds::card(cx).child(ds::empty_state("key-round", "Keychain masih kosong", None, cx)));
        } else {
            if !keys.is_empty() {
                let cards: Vec<AnyElement> = keys
                    .iter()
                    .map(|k| {
                        let id = k.id;
                        let used = data.usage_count(id);
                        let algo = k.public_key.split(' ').next().unwrap_or_default().to_string();
                        let pk = k.public_key.clone();
                        let hbg = ds::hover(cx);
                        ds::card(cx)
                            .id(SharedString::from(format!("key-{id}")))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_4()
                            .cursor_pointer()
                            .hover(move |s| s.border_color(hov))
                            .on_click(cx.listener(move |this, _, w, cx| this.edit(Some(id), CredentialKind::PrivateKey, w, cx)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(div().flex().size_9().flex_none().items_center().justify_center().rounded(px(8.)).bg(ds::c(tw::AMBER500)).text_color(ds::c(tw::WHITE)).child(ds::icon("key-round").size_4()))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(k.name.clone()))
                                            .child(div().truncate().tw_xs().text_color(ds::c(tw::Z500)).child(format!(
                                                "{}, {algo}{}",
                                                if k.username.is_empty() { "tanpa username" } else { k.username.as_str() },
                                                if k.passphrase.is_empty() { "" } else { ", passphrase" }
                                            ))),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .tw_xs()
                                    .text_color(ds::c(tw::Z500))
                                    .child(format!("Dipakai {used} kali, diubah {}", ds::format_date(k.updated_at)))
                                    .when(!pk.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!("pk-{id}")))
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .rounded(px(4.))
                                                .px_1p5()
                                                .py_0p5()
                                                .hover(move |s| s.bg(hbg))
                                                .child(ds::icon("copy").size_3p5())
                                                .child("Public key")
                                                .on_click(cx.listener(move |_, _, w, cx| {
                                                    cx.stop_propagation();
                                                    cx.write_to_clipboard(ClipboardItem::new_string(pk.clone()));
                                                    ui::notify_ok(w, cx, "Public key disalin");
                                                })),
                                        )
                                    }),
                            )
                            .into_any_element()
                    })
                    .collect();
                content = content.child(div().mb_6().child(ds::section_title("Kunci SSH", cx)).child(div().grid().grid_cols(ds::md_cols(2)).gap_3().children(cards)));
            }
            if !identities.is_empty() {
                let cards: Vec<AnyElement> = identities
                    .iter()
                    .map(|k| {
                        let id = k.id;
                        let used = data.usage_count(id);
                        ds::card(cx)
                            .id(SharedString::from(format!("idn-{id}")))
                            .flex()
                            .items_center()
                            .gap_3()
                            .p_4()
                            .cursor_pointer()
                            .hover(move |s| s.border_color(hov))
                            .on_click(cx.listener(move |this, _, w, cx| this.edit(Some(id), CredentialKind::Password, w, cx)))
                            .child(ds::avatar("user-round", ds::AvatarSize::Md, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(k.name.clone()))
                                    .child(div().truncate().tw_xs().text_color(ds::c(tw::Z500)).child(format!("{}, dipakai {used} kali", if k.username.is_empty() { "tanpa username" } else { k.username.as_str() }))),
                            )
                            .into_any_element()
                    })
                    .collect();
                content = content.child(div().child(ds::section_title("Identitas", cx)).child(div().grid().grid_cols(ds::md_cols(2)).gap_3().children(cards)));
            }
        }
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
            .child(ui::page("keychain-scroll", content))
            .children(overlay)
    }
}
