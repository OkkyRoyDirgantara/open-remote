//! The host editor (a drawer, as in MyRemote): address and label, group,
//! tags, proxy, notes, and a card per protocol with its port, jump host,
//! login (ask, password, SSH key or keychain) and options.

use crate::ds::TwText as _;
use gpui_kit::component::input::{InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::*;

use crate::ds::{self, BtnSize, Variant, tw};
use crate::{state, ui};

pub enum EditorEvent {
    Saved(Id),
    Deleted(Id),
    Closed,
    /// "Tambah" under an empty keychain: open the key editor instead.
    NewKey,
}

#[derive(Clone, Copy, PartialEq)]
enum AuthChoice {
    None,
    Password,
    Key,
    Keychain,
}

struct ProtoForm {
    protocol: Protocol,
    enabled: bool,
    port: Entity<InputState>,
    auth: AuthChoice,
    keychain_id: Option<Id>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    private_key: Entity<TextareaState>,
    passphrase: Entity<InputState>,
    options: ProtocolOptions,
    domain: Entity<InputState>,
    /// The login stored with the host (to reveal it).
    stored: Option<(Id, CredentialKind)>,
}

pub struct HostEditor {
    id: Option<Id>,
    /// The protocol a new host was made for (shown first).
    primary: Protocol,
    name: Entity<InputState>,
    address: Entity<InputState>,
    tags: Entity<InputState>,
    notes: Entity<TextareaState>,
    group_id: Option<Id>,
    proxy_mode: ProxyMode,
    proxy_id: Option<Id>,
    protos: Vec<ProtoForm>,
    error: Option<(String, String)>,
}

impl EventEmitter<EditorEvent> for HostEditor {}

fn input(window: &mut Window, cx: &mut App, value: &str, placeholder: &str) -> Entity<InputState> {
    let (value, placeholder) = (value.to_string(), placeholder.to_string());
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
}

fn kind_title(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "SSH",
        Protocol::Rdp => "Remote Desktop (RDP)",
        Protocol::Vnc => "VNC",
    }
}

fn address_hint(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "192.168.1.10 atau server.lan",
        Protocol::Rdp => "IP atau nama komputer Windows",
        Protocol::Vnc => "IP atau nama komputer",
    }
}

fn icon_of(p: Protocol) -> &'static str {
    match p {
        Protocol::Ssh => "square-terminal",
        _ => "monitor",
    }
}

impl HostEditor {
    /// A form for host `id`, or for a new host of `protocol` (in `group`).
    pub fn new(id: Option<Id>, group: Option<Id>, protocol: Option<Protocol>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let host = id.and_then(|id| data.host(id)).cloned();
        let h = host.as_ref();
        let primary = h.and_then(|h| h.protocols.first()).map(|p| p.protocol).or(protocol).unwrap_or(Protocol::Ssh);
        let name = input(window, cx, h.map_or("", |h| &h.name), "(sama dengan alamat)");
        let address = input(window, cx, h.map_or("", |h| &h.address), address_hint(primary));
        let tags = input(window, cx, &h.map(|h| h.tags.join(", ")).unwrap_or_default(), "prod, web");
        let notes_value = h.map(|h| h.description.clone()).unwrap_or_default();
        let notes = cx.new(|cx| TextareaState::new(window, cx).rows(2).default_value(notes_value));
        // Nothing focused, as in MyRemote's drawers (not the page behind it either).
        window.blur(cx);
        let order: Vec<Protocol> = std::iter::once(primary).chain(Protocol::ALL.into_iter().filter(|p| *p != primary)).collect();
        let protos = order
            .into_iter()
            .map(|p| {
                let hp = h.and_then(|h| h.protocol(p));
                let cred = hp.and_then(|hp| hp.credential_id).and_then(|c| data.credential(c));
                let auth = match cred {
                    None => AuthChoice::None,
                    Some(c) if c.in_keychain => AuthChoice::Keychain,
                    Some(c) if c.kind == CredentialKind::PrivateKey => AuthChoice::Key,
                    Some(c) if c.secret.is_empty() => AuthChoice::None,
                    Some(_) => AuthChoice::Password,
                };
                let own = cred.filter(|c| !c.in_keychain);
                let stored = |k: CredentialKind| own.is_some_and(|c| !c.secret.is_empty() && c.kind == k);
                let keep = "Kosongkan bila tidak diubah";
                let (pw_hint, key_hint) = (if stored(CredentialKind::Password) { keep } else { "" }, if stored(CredentialKind::PrivateKey) { keep } else { "-----BEGIN OPENSSH PRIVATE KEY-----" });
                ProtoForm {
                    protocol: p,
                    enabled: hp.is_some() || (h.is_none() && p == primary),
                    port: input(window, cx, &hp.map_or(p.default_port(), |x| x.port).to_string(), ""),
                    // A new host asks for its login unless one is typed.
                    auth: if h.is_none() { AuthChoice::Password } else { auth },
                    keychain_id: cred.filter(|c| c.in_keychain).map(|c| c.id),
                    username: input(window, cx, own.map_or("", |c| &c.username), ""),
                    password: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(pw_hint)),
                    private_key: cx.new(|cx| TextareaState::new(window, cx).rows(4).placeholder(key_hint)),
                    passphrase: cx.new(|cx| InputState::new(window, cx).masked(true)),
                    // Most RDP servers use self-signed certificates.
                    options: hp.map(|x| x.options.clone()).unwrap_or(ProtocolOptions { ignore_cert: p == Protocol::Rdp, ..Default::default() }),
                    domain: input(window, cx, hp.map_or("", |x| &x.options.domain), ""),
                    stored: own.filter(|c| !c.secret.is_empty()).map(|c| (c.id, c.kind)),
                }
            })
            .collect();
        HostEditor {
            id,
            primary,
            name,
            address,
            tags,
            notes,
            group_id: h.map_or(group, |h| h.group_id),
            proxy_mode: h.map_or(ProxyMode::Inherit, |h| h.proxy_mode),
            proxy_id: h.and_then(|h| h.proxy_id),
            protos,
            error: None,
        }
    }

    /// The drawer's title and description.
    pub fn heading(&self, cx: &App) -> (String, String) {
        match self.id {
            Some(id) => (format!("Edit {}", state::read(cx, |d| d.host(id).map(|h| h.name.clone()).unwrap_or_default())), "Vault lokal".into()),
            None => (format!("Host {} baru", kind_title(self.primary)), "Koneksi dibuka langsung dari komputer ini.".into()),
        }
    }

    fn value(e: &Entity<InputState>, cx: &App) -> String {
        e.read(cx).value().to_string()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut protocols = Vec::new();
        for f in self.protos.iter().filter(|f| f.enabled) {
            let port: u16 = match Self::value(&f.port, cx).trim().parse() {
                Ok(p) if p > 0 => p,
                _ => {
                    self.error = Some(("port".into(), format!("{}: port harus angka 1-65535", f.protocol.label())));
                    cx.notify();
                    return;
                }
            };
            let username = Self::value(&f.username, cx);
            let auth = match f.auth {
                AuthChoice::None => AuthInput::None,
                AuthChoice::Keychain => match f.keychain_id {
                    Some(id) => AuthInput::Keychain(id),
                    None => {
                        self.error = Some(("auth".into(), format!("{}: pilih entri keychain", f.protocol.label())));
                        cx.notify();
                        return;
                    }
                },
                AuthChoice::Password => AuthInput::Inline(LoginInput { kind: CredentialKind::Password, username, secret: Self::value(&f.password, cx), ..Default::default() }),
                AuthChoice::Key => {
                    let key = f.private_key.read(cx).value().to_string();
                    let passphrase = Self::value(&f.passphrase, cx);
                    let mut public_key = String::new();
                    if !key.trim().is_empty() {
                        match or_remote::keys::public_key_of(&key, &passphrase) {
                            Ok(p) => public_key = p,
                            Err(e) => {
                                self.error = Some(("auth".into(), format!("{}: {e}", f.protocol.label())));
                                cx.notify();
                                return;
                            }
                        }
                    }
                    AuthInput::Inline(LoginInput { kind: CredentialKind::PrivateKey, username, secret: key.trim().to_string() + if key.trim().is_empty() { "" } else { "\n" }, passphrase, public_key })
                }
            };
            let mut options = f.options.clone();
            options.domain = Self::value(&f.domain, cx).trim().to_string();
            protocols.push(ProtocolInput { protocol: f.protocol, port, options, auth });
        }
        let address = Self::value(&self.address, cx);
        let mut name = Self::value(&self.name, cx);
        if name.trim().is_empty() {
            name = address.trim().to_string();
        }
        let input = HostInput {
            name,
            address,
            group_id: self.group_id,
            tags: Self::value(&self.tags, cx).split(',').map(|s| s.to_string()).collect(),
            description: self.notes.read(cx).value().to_string(),
            protocols,
            proxy_mode: self.proxy_mode,
            proxy_id: self.proxy_id,
        };
        let id = self.id;
        match state::update(cx, |d| match id {
            Some(id) => update_host(d, id, &input).map(|_| id),
            None => create_host(d, &input),
        }) {
            Ok(new) => {
                ui::notify_ok(window, cx, if id.is_some() { "Host disimpan" } else { "Host dibuat" });
                cx.emit(EditorEvent::Saved(new))
            }
            Err(e) => {
                self.error = Some((e.field().unwrap_or("").to_string(), e.to_string()));
                cx.notify();
            }
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id else { return };
        let name = state::read(cx, |d| d.host(id).map(|h| h.name.clone()).unwrap_or_default());
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Hapus host?", format!("Host \"{name}\" dan login yang tersimpan di dalamnya akan dihapus."), "Hapus", move |window, cx| match state::update(cx, |d| delete_host(d, id)) {
            Ok(()) => {
                ui::notify_ok(window, cx, "Host dihapus");
                let _ = view.update(cx, |_, cx| cx.emit(EditorEvent::Deleted(id)));
            }
            Err(e) => ui::notify_error(window, cx, e),
        });
    }

    fn load_key_file(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Pilih private key".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let text = match std::fs::metadata(&p) {
                Ok(m) if m.len() > 64 * 1024 => Err("file terlalu besar untuk sebuah private key".to_string()),
                _ => std::fs::read_to_string(&p).map_err(|e| e.to_string()),
            };
            this.update_in(cx, |this, window, cx| match text {
                Ok(t) => {
                    this.protos[ix].private_key.update(cx, |s, cx| s.set_value(t, window, cx));
                    cx.notify();
                }
                Err(e) => ui::notify_error(window, cx, e),
            })
            .ok();
        })
        .detach();
    }

    /// The drawer's footer: delete, cancel, save.
    pub fn render_footer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap_2()
            .when(self.id.is_some(), |d| {
                d.child(
                    ds::button("he-delete", Variant::Ghost, BtnSize::Md, cx)
                        .text_color(ds::c(tw::ROSE600))
                        .child(ds::icon("trash").size_4())
                        .child("Hapus")
                        .on_click(cx.listener(|this, _, w, cx| this.delete(w, cx))),
                )
            })
            .child(div().flex_1())
            .child(ds::button("he-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::Closed))))
            .child(ds::button("he-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| this.save(w, cx))))
            .into_any_element()
    }

    fn render_proto(&self, ix: usize, data: &Data, cx: &mut Context<Self>) -> AnyElement {
        let f = &self.protos[ix];
        let weak = cx.entity().downgrade();
        let p = f.protocol;
        let pid = p.key();
        let mut body = div().flex().flex_col().gap_4().border_t_1().border_color(ds::border(cx)).px_4().py_4();

        // Port and jump host.
        let jumps: Vec<(SharedString, Option<Id>)> = std::iter::once(("Langsung".into(), None))
            .chain(
                data.hosts
                    .iter()
                    .filter(|h| Some(h.id) != self.id && h.protocol(Protocol::Ssh).is_some_and(|s| s.options.jump_host_id.is_none()))
                    .map(|h| (SharedString::from(format!("{} ({})", h.name, h.address)), Some(h.id))),
            )
            .collect();
        let jump_label = f.options.jump_host_id.and_then(|j| data.host(j)).map_or("Langsung".to_string(), |h| format!("{} ({})", h.name, h.address));
        body = body.child(
            div()
                .grid()
                .grid_cols(ds::sm_cols(3))
                .gap_3()
                .child(ds::labeled("Port", false, ds::input(&f.port).font_family(ds::mono_font()), None, None, cx))
                .child(div().col_span(ds::sm_cols(2)).child(ds::labeled(
                    "Jump host",
                    false,
                    ui::picker(SharedString::from(format!("jump-{pid}")), jump_label, jumps, Some(f.options.jump_host_id), weak.clone(), move |this: &mut HostEditor, j, _, cx| {
                        this.protos[ix].options.jump_host_id = j;
                        cx.notify();
                    }),
                    Some("Konek melalui SSH host lain".into()),
                    None,
                    cx,
                ))),
        );

        // Login.
        let modes: Vec<(SharedString, AuthChoice)> = match p {
            Protocol::Ssh => vec![("Tanya".into(), AuthChoice::None), ("Password".into(), AuthChoice::Password), ("Kunci SSH".into(), AuthChoice::Key), ("Keychain".into(), AuthChoice::Keychain)],
            _ => vec![("Tanya".into(), AuthChoice::None), ("Password".into(), AuthChoice::Password), ("Keychain".into(), AuthChoice::Keychain)],
        };
        let w2 = weak.clone();
        let mut login = div().flex().flex_col().gap_3().child(
            div().flex().items_center().justify_between().child(div().tw_sm().font_weight(FontWeight::MEDIUM).child("Login")).child(ds::segmented(&format!("auth-{pid}"), modes, f.auth, true, cx, move |a, _, cx| {
                let _ = w2.update(cx, |this, cx| {
                    this.protos[ix].auth = a;
                    cx.notify();
                });
            })),
        );
        let reveal = |kind: CredentialKind, label: &'static str, cx: &mut Context<Self>| {
            f.stored.filter(|(_, k)| *k == kind).map(|(cid, _)| {
                let name = format!("{} ({})", self.name.read(cx).value(), p.key());
                ds::button(SharedString::from(format!("reveal-{pid}")), Variant::Secondary, BtnSize::Md, cx).child(ds::icon("eye").size_4()).child(label).on_click(cx.listener(move |this, _, w, cx| {
                    let (pw, key) = (this.protos[ix].password.clone(), this.protos[ix].private_key.clone());
                    if kind == CredentialKind::Password {
                        ui::reveal_into(cid, pw, name.clone(), w, cx, |i, s, w, cx| {
                            i.set_value(s, w, cx);
                            i.set_masked(false, w, cx);
                        });
                    } else {
                        ui::reveal_into(cid, key, name.clone(), w, cx, |i, s, w, cx| i.set_value(s, w, cx));
                    }
                }))
            })
        };
        match f.auth {
            AuthChoice::None => {
                login = login.child(div().tw_xs().text_color(ds::c(tw::Z500)).child("Aplikasi menanyakan login saat konek pertama, lalu menyimpannya sebagai login Anda."));
            }
            AuthChoice::Keychain => {
                let keys = data.keychain();
                let label = |c: &Credential| format!("{}{}, {}", c.name, if c.username.is_empty() { String::new() } else { format!(" ({})", c.username) }, if c.kind == CredentialKind::PrivateKey { "kunci" } else { "password" });
                let current = f.keychain_id.and_then(|k| data.credential(k)).map_or("Pilih".to_string(), label);
                let options: Vec<(SharedString, Option<Id>)> = std::iter::once(("Pilih".into(), None)).chain(keys.iter().map(|c| (SharedString::from(label(c)), Some(c.id)))).collect();
                login = login.child(ds::labeled(
                    "Entri keychain",
                    false,
                    ui::picker(SharedString::from(format!("keychain-{pid}")), current, options, Some(f.keychain_id), weak.clone(), move |this: &mut HostEditor, id, _, cx| {
                        this.protos[ix].keychain_id = id;
                        cx.notify();
                    }),
                    None,
                    None,
                    cx,
                ));
                if keys.is_empty() {
                    login = login.child(
                        div()
                            .flex()
                            .gap_1()
                            .tw_xs()
                            .text_color(ds::c(tw::Z500))
                            .child("Keychain vault ini masih kosong.")
                            .child(
                                div()
                                    .id("kc-add")
                                    .font_weight(FontWeight::MEDIUM)
                                    .underline()
                                    .cursor_pointer()
                                    .text_color(ds::pick(cx, tw::Z100, tw::Z900))
                                    .child("Tambah")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(EditorEvent::NewKey))),
                            ),
                    );
                }
            }
            AuthChoice::Password => {
                if p != Protocol::Vnc {
                    login = login.child(ds::labeled("Username", false, ds::input(&f.username), None, None, cx));
                }
                // The eye loads the stored password into the field (MyRemote's reveal).
                let stored = f.stored.filter(|(_, k)| *k == CredentialKind::Password).map(|(cid, _)| {
                    let name = format!("{} ({})", self.name.read(cx).value(), p.key());
                    let (pw, view) = (f.password.clone(), cx.entity().downgrade());
                    std::rc::Rc::new(move |w: &mut Window, cx: &mut App| {
                        if view.upgrade().is_some() {
                            ui::reveal_into(cid, pw.clone(), name.clone(), w, cx, |i, s, w, cx| {
                                i.set_value(s, w, cx);
                                i.set_masked(false, w, cx);
                            });
                        }
                    }) as std::rc::Rc<dyn Fn(&mut Window, &mut App)>
                });
                login = login.child(ds::labeled(
                    if p == Protocol::Vnc { "Password VNC" } else { "Password" },
                    false,
                    crate::ds::secret_input_reveal(&f.password, stored, cx),
                    None,
                    None,
                    cx,
                ));
            }
            AuthChoice::Key => {
                login = login.child(ds::labeled("Username", false, ds::input(&f.username), None, None, cx)).child(ds::labeled(
                    "Private key",
                    false,
                    Textarea::new(&f.private_key).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).font_family(ds::mono_font()).tw_xs().h(px(80.)),
                    None,
                    None,
                    cx,
                ));
                let r = reveal(CredentialKind::PrivateKey, "Tampilkan kunci", cx);
                login = login.child(
                    div()
                        .flex()
                        .items_end()
                        .gap_3()
                        .child(div().flex_1().child(ds::labeled("Passphrase", false, crate::ds::secret_input(&f.passphrase, cx), None, None, cx)))
                        .children(r)
                        .child(ds::button(SharedString::from(format!("keyfile-{pid}")), Variant::Secondary, BtnSize::Md, cx).child(ds::icon("file-key").size_4()).child("Pilih file").on_click(cx.listener(move |this, _, w, cx| this.load_key_file(ix, w, cx)))),
                );
            }
        }
        body = body.child(login);

        // Options of the protocol.
        match p {
            Protocol::Ssh => {
                let policy = f.options.host_key_policy;
                let snippets: Vec<(SharedString, Option<Id>)> = std::iter::once(("Tidak ada".into(), None)).chain(data.snippets.iter().map(|s| (SharedString::from(s.name.clone()), Some(s.id)))).collect();
                let current = f.options.startup_snippet_id.and_then(|s| data.snippet(s)).map_or("Tidak ada".to_string(), |s| s.name.clone());
                body = body.child(
                    div()
                        .grid()
                        .grid_cols(ds::sm_cols(2))
                        .gap_3()
                        .child(ds::labeled(
                            "Host key",
                            false,
                            ui::picker(
                                "policy",
                                if policy == HostKeyPolicy::Tofu { "Percayai saat pertama konek" } else { "Ketat (percayai manual)" },
                                vec![("Percayai saat pertama konek".into(), HostKeyPolicy::Tofu), ("Ketat (percayai manual)".into(), HostKeyPolicy::Strict)],
                                Some(policy),
                                weak.clone(),
                                move |this: &mut HostEditor, v, _, cx| {
                                    this.protos[ix].options.host_key_policy = v;
                                    cx.notify();
                                },
                            ),
                            None,
                            None,
                            cx,
                        ))
                        .child(ds::labeled(
                            "Snippet saat mulai",
                            false,
                            ui::picker("startup", current, snippets, Some(f.options.startup_snippet_id), weak.clone(), move |this: &mut HostEditor, v, _, cx| {
                                this.protos[ix].options.startup_snippet_id = v;
                                cx.notify();
                            }),
                            None,
                            None,
                            cx,
                        )),
                );
            }
            Protocol::Rdp => {
                let sec = if f.options.security.is_empty() { "any".to_string() } else { f.options.security.clone() };
                let ignore = f.options.ignore_cert;
                body = body
                    .child(
                        div()
                            .grid()
                            .grid_cols(ds::sm_cols(2))
                            .gap_3()
                            .child(ds::labeled(
                                "Keamanan",
                                false,
                                ui::picker(
                                    "security",
                                    match sec.as_str() {
                                        "nla" => "NLA",
                                        "tls" => "TLS",
                                        _ => "Otomatis",
                                    },
                                    vec![("Otomatis".into(), "any".to_string()), ("NLA".into(), "nla".to_string()), ("TLS".into(), "tls".to_string())],
                                    Some(sec),
                                    weak.clone(),
                                    move |this: &mut HostEditor, v, _, cx| {
                                        this.protos[ix].options.security = v;
                                        cx.notify();
                                    },
                                ),
                                None,
                                None,
                                cx,
                            ))
                            .child(ds::labeled("Domain", false, ds::input(&f.domain), None, None, cx)),
                    )
                    .child(toggle_row("ignore-cert", "Abaikan sertifikat tidak tepercaya", None, ignore, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.protos[ix].options.ignore_cert = !ignore;
                        cx.notify();
                    })));
            }
            Protocol::Vnc => {
                let on = f.options.view_only;
                body = body.child(toggle_row("view-only", "Hanya lihat", Some("Layar tampil tanpa mengirim mouse dan keyboard"), on, cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.protos[ix].options.view_only = !on;
                    cx.notify();
                })));
            }
        }

        let enabled = f.enabled;
        div()
            .rounded(px(12.))
            .border_1()
            .border_color(ds::border(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .child(ds::icon(icon_of(p)).size_4().text_color(ds::c(tw::Z400)))
                    .child(div().flex_1().flex().tw_sm().font_weight(FontWeight::MEDIUM).child(p.label()).when(p == Protocol::Ssh, |d| d.child(div().font_weight(FontWeight::NORMAL).text_color(ds::c(tw::Z500)).child("\u{a0}(terminal dan SFTP)"))))
                    .child(ds::switch(SharedString::from(format!("enable-{pid}")), enabled, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.protos[ix].enabled = !enabled;
                        cx.notify();
                    }))),
            )
            .when(enabled, |d| d.child(body))
            .into_any_element()
    }
}

/// UiToggle with a label (and a hint) on the left.
fn toggle_row(id: &'static str, label: &'static str, hint: Option<&'static str>, on: bool, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_start()
        .justify_between()
        .gap_4()
        .tw_sm()
        .cursor_pointer()
        .child(div().child(div().text_color(ds::pick(cx, tw::Z200, tw::Z800)).child(label)).when_some(hint, |d, h| d.child(div().tw_xs().text_color(ds::c(tw::Z500)).child(h))))
        .child(ds::switch(SharedString::from(format!("{id}-switch")), on, cx))
}

impl Render for HostEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let weak = cx.entity().downgrade();
        let err = |field: &str| self.error.as_ref().filter(|(f, _)| f == field).map(|(_, m)| SharedString::from(m.clone()));
        let mut groups: Vec<(SharedString, Option<Id>)> = data.groups.iter().map(|g| (SharedString::from(data.group_path(Some(g.id)).iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(" / ")), Some(g.id))).collect();
        groups.sort_by(|a, b| a.0.cmp(&b.0));
        groups.insert(0, ("Tanpa grup".into(), None));
        let group_label = self.group_id.map(|g| data.group_path(Some(g)).iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(" / ")).unwrap_or("Tanpa grup".into());
        let in_group = self.group_id.is_some();
        let inherit = if in_group { "Ikuti grup" } else { "Ikuti pengaturan aplikasi" };
        let proxies: Vec<(SharedString, (ProxyMode, Option<Id>))> = [(inherit.into(), (ProxyMode::Inherit, None)), ("Langsung".into(), (ProxyMode::Direct, None))]
            .into_iter()
            .chain(data.proxies.iter().map(|p| (SharedString::from(proxy_choice(p)), (ProxyMode::Proxy, Some(p.id)))))
            .collect();
        let proxy_label = match self.proxy_mode {
            ProxyMode::Inherit => inherit.to_string(),
            ProxyMode::Direct => "Langsung".to_string(),
            ProxyMode::Proxy => self.proxy_id.and_then(|p| data.proxy(p)).map_or("Proxy".into(), proxy_choice),
        };
        let general_error = self.error.as_ref().filter(|(f, _)| !matches!(f.as_str(), "name" | "address")).map(|(_, m)| m.clone());
        let new = self.id.is_none();
        let mut protos: Vec<AnyElement> = Vec::new();
        for ix in 0..self.protos.len() {
            if ix == 1 && new {
                protos.push(ds::section_title("Protokol lain di komputer yang sama (opsional)", cx).pb_0().into_any_element());
            }
            protos.push(self.render_proto(ix, &data, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .grid()
                            .grid_cols(ds::sm_cols(2))
                            .gap_3()
                            .child(ds::labeled("Alamat", true, ds::input(&self.address).font_family(ds::mono_font()), None, err("address"), cx))
                            .child(ds::labeled("Label", false, ds::input(&self.name), None, err("name"), cx)),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(ds::sm_cols(2))
                            .gap_3()
                            .child(ds::labeled(
                                "Grup",
                                false,
                                ui::picker("group", group_label, groups, Some(self.group_id), weak.clone(), |this: &mut HostEditor, g, _, cx| {
                                    this.group_id = g;
                                    cx.notify();
                                }),
                                None,
                                None,
                                cx,
                            ))
                            .child(ds::labeled("Tag", false, ds::input(&self.tags), None, None, cx)),
                    )
                    .child(ds::labeled(
                        "Proxy",
                        false,
                        ui::picker("proxy", proxy_label, proxies, Some((self.proxy_mode, self.proxy_id)), weak.clone(), |this: &mut HostEditor, (m, id), _, cx| {
                            this.proxy_mode = m;
                            this.proxy_id = id;
                            cx.notify();
                        }),
                        None,
                        None,
                        cx,
                    ))
                    .child(ds::labeled("Catatan", false, Textarea::new(&self.notes).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).tw_sm().h(px(56.)), None, None, cx)),
            )
            .children(protos)
            .when_some(general_error, |d, e| d.child(div().rounded(px(6.)).bg(if ds::dark(cx) { ds::c(tw::ROSE500).opacity(0.1) } else { ds::c(0xfff1f2) }).px_3().py_2().tw_sm().text_color(ds::danger(cx)).child(e)))
    }
}

/// A proxy as MyRemote's proxy choices show it: "Kantor (SOCKS5 10.0.0.1:1080)".
pub fn proxy_choice(p: &or_vault::Proxy) -> String {
    let kind = match p.kind {
        or_vault::ProxyKind::Socks5 => "SOCKS5",
        or_vault::ProxyKind::Socks4 => "SOCKS4",
        or_vault::ProxyKind::Http => "HTTP",
    };
    format!("{} ({kind} {}:{})", p.name, p.address, p.port)
}
