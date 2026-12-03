//! The hosts page, as in MyRemote: a search box that also takes an address
//! to connect to, quick connect, grid or list, groups as folders and hosts
//! as cards with their protocols. New hosts, groups, quick connect and the
//! ~/.ssh/config import open as modals; the host editor as a drawer.

use crate::ds::TwText as _;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::button::*;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::grant::SessionKind;
use or_vault::*;

use crate::ds::{self, BtnSize, Variant, tw};
use crate::quick;
use crate::views::host_editor::{EditorEvent, HostEditor};
use crate::{state, ui};

/// Asks the workspace to open a session.
pub struct Connect(pub Id, pub SessionKind);

/// Asks the workspace for a new port forwarding rule on a host.
pub struct NewForward(pub Id);

/// Asks the workspace for the new-key editor (from the host editor).
pub struct NewKey;

enum Overlay {
    None,
    HostType,
    Quick,
    Group { id: Option<Id>, parent: Option<Id>, proxy: (ProxyMode, Option<Id>), error: Option<String> },
    Import {
        found: Vec<or_remote::sshconfig::Candidate>,
        picked: HashSet<String>,
        error: Option<String>,
        /// Each IdentityFile read: the key, and whether it has a passphrase.
        keys: std::collections::HashMap<String, (String, bool)>,
        /// "Impor IdentityFile ke keychain".
        with_keys: bool,
    },
    Editor(Entity<HostEditor>),
}

pub struct HostsView {
    search: Entity<InputState>,
    /// The search shows the phones' shorter placeholder.
    short_hint: bool,
    /// The open group (None: the top).
    folder: Option<Id>,
    selected: Option<Id>,
    overlay: Overlay,
    q_proto: Protocol,
    q_address: Entity<InputState>,
    q_user: Entity<InputState>,
    q_error: Option<String>,
    g_name: Entity<InputState>,
    g_description: Entity<InputState>,
}

impl EventEmitter<Connect> for HostsView {}
impl EventEmitter<NewForward> for HostsView {}
impl EventEmitter<NewKey> for HostsView {}

fn kind_of(p: Protocol) -> SessionKind {
    match p {
        Protocol::Ssh => SessionKind::Ssh,
        Protocol::Rdp => SessionKind::Rdp,
        Protocol::Vnc => SessionKind::Vnc,
    }
}

pub fn host_icon(h: &Host) -> &'static str {
    if h.has(Protocol::Ssh) {
        "square-terminal"
    } else if h.has(Protocol::Rdp) || h.has(Protocol::Vnc) {
        "monitor"
    } else {
        "server"
    }
}

/// What a host card offers: (label, icon, session).
fn available(h: &Host) -> Vec<(&'static str, &'static str, SessionKind)> {
    let mut v = Vec::new();
    for p in &h.protocols {
        match p.protocol {
            Protocol::Ssh => v.extend([("SSH", "square-terminal", SessionKind::Ssh), ("SFTP", "folder-open", SessionKind::Sftp)]),
            Protocol::Rdp => v.push(("RDP", "monitor", SessionKind::Rdp)),
            Protocol::Vnc => v.push(("VNC", "monitor", SessionKind::Vnc)),
        }
    }
    v
}

fn login_of(h: &Host, d: &Data) -> String {
    let user = h.protocol(Protocol::Ssh).or(h.protocols.first()).and_then(|p| p.credential_id).and_then(|c| d.credential(c)).map(|c| c.username.clone()).filter(|u| !u.is_empty());
    match user {
        Some(u) => format!("{u}@{}", h.address),
        None => h.address.clone(),
    }
}

fn placeholder(p: Protocol) -> &'static str {
    match p {
        Protocol::Rdp => "192.168.1.10 atau pc-01.kantor.local",
        Protocol::Ssh => "server.lan atau 10.0.0.5:2222",
        Protocol::Vnc => "10.0.0.5:1 (display) atau 10.0.0.5::5901",
    }
}

impl HostsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Cari host, atau ketik IP/alamat untuk konek cepat"));
        cx.subscribe_in(&search, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                let text = input.read(cx).value().to_string();
                this.on_search_enter(&text, window, cx);
            }
            _ => {}
        })
        .detach();
        let q_address = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder(Protocol::Rdp)));
        cx.subscribe_in(&q_address, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.quick_submit(window, cx);
            }
        })
        .detach();
        let q_user = cx.new(|cx| InputState::new(window, cx).placeholder("opsional, mis. KANTOR\\budi"));
        cx.subscribe_in(&q_user, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.quick_submit(window, cx);
            }
        })
        .detach();
        let g_name = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&g_name, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.save_group(window, cx);
            }
        })
        .detach();
        let g_description = cx.new(|cx| InputState::new(window, cx));
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        HostsView { search, short_hint: false, folder: None, selected: None, overlay: Overlay::None, q_proto: Protocol::Rdp, q_address, q_user, q_error: None, g_name, g_description }
    }

    pub fn focus_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_quick(String::new(), window, cx);
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |q, cx| q.focus(window, cx));
    }

    fn close_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlay = Overlay::None;
        cx.notify();
    }

    // --- editing ---------------------------------------------------------------------

    /// Host baru: first asks which kind of host.
    pub fn new_host(&mut self, cx: &mut Context<Self>) {
        self.overlay = Overlay::HostType;
        cx.notify();
    }

    /// Opens the host editor for host `id` (or a new SSH host).
    pub fn edit(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_with(id, None, window, cx);
    }

    fn edit_with(&mut self, id: Option<Id>, protocol: Option<Protocol>, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.folder;
        let editor = cx.new(|cx| HostEditor::new(id, group, protocol, window, cx));
        cx.subscribe(&editor, |this, _, ev: &EditorEvent, cx| {
            match ev {
                EditorEvent::Saved(id) => this.selected = Some(*id),
                EditorEvent::Deleted(id) => {
                    if this.selected == Some(*id) {
                        this.selected = None;
                    }
                }
                EditorEvent::Closed => {}
                EditorEvent::NewKey => cx.emit(NewKey),
            }
            this.overlay = Overlay::None;
            cx.notify();
        })
        .detach();
        self.overlay = Overlay::Editor(editor);
        cx.notify();
    }

    fn edit_group(&mut self, id: Option<Id>, parent: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let g = id.and_then(|id| state::read(cx, |d| d.group(id).cloned()));
        self.g_name.update(cx, |i, cx| {
            i.set_value(g.as_ref().map(|g| g.name.clone()).unwrap_or_default(), window, cx);
        });
        // Nothing focused, as in MyRemote (its dialog does not autofocus).
        window.blur(cx);
        self.g_description.update(cx, |i, cx| i.set_value(g.as_ref().map(|g| g.description.clone()).unwrap_or_default(), window, cx));
        let parent = g.as_ref().map_or(parent, |g| g.parent_id);
        let proxy = g.as_ref().map_or((ProxyMode::Inherit, None), |g| (g.proxy_mode, g.proxy_id));
        self.overlay = Overlay::Group { id, parent, proxy, error: None };
        cx.notify();
    }

    fn save_group(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let name = self.g_name.read(cx).value().to_string();
        let description = self.g_description.read(cx).value().to_string();
        let Overlay::Group { id, parent, proxy, error } = &mut self.overlay else { return };
        let input = GroupInput { name, parent_id: *parent, description, proxy_mode: proxy.0, proxy_id: proxy.1 };
        let id = *id;
        match state::update(cx, |d| match id {
            Some(id) => update_group(d, id, &input).map(|_| id),
            None => create_group(d, &input),
        }) {
            Ok(_) => self.overlay = Overlay::None,
            Err(e) => *error = Some(e.to_string()),
        }
        cx.notify();
    }

    fn delete_host(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let name = state::read(cx, |d| d.host(id).map(|h| h.name.clone()).unwrap_or_default());
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Hapus host?", format!("Host \"{name}\" dan login yang tersimpan di dalamnya akan dihapus."), "Hapus", move |window, cx| match state::update(cx, |d| delete_host(d, id)) {
            Ok(()) => {
                ui::notify_ok(window, cx, "Host dihapus");
                let _ = view.update(cx, |v, cx| {
                    if v.selected == Some(id) {
                        v.selected = None;
                    }
                    if matches!(&v.overlay, Overlay::Editor(_)) {
                        v.overlay = Overlay::None;
                    }
                    cx.notify();
                });
            }
            Err(e) => ui::notify_error(window, cx, e),
        });
    }

    fn delete_group(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let name = state::read(cx, |d| d.group(id).map(|g| g.name.clone()).unwrap_or_default());
        let view = cx.entity().downgrade();
        ui::confirm(window, cx, "Hapus grup?", format!("Grup \"{name}\" dan sub-grupnya dihapus. Host di dalamnya tidak dihapus; host pindah ke luar grup."), "Hapus", move |window, cx| {
            if let Err(e) = state::update(cx, |d| delete_group(d, id)) {
                ui::notify_error(window, cx, e);
            }
            let _ = view.update(cx, |v, cx| {
                if v.folder == Some(id) {
                    v.folder = None;
                }
                cx.notify();
            });
        });
    }

    fn duplicate(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        match state::update(cx, |d| duplicate_host(d, id)) {
            Ok(new) => {
                let name = state::read(cx, |d| d.host(new).map(|h| h.name.clone()).unwrap_or_default());
                self.selected = Some(new);
                ui::notify_ok(window, cx, format!("Host disalin sebagai \"{name}\""));
                cx.notify();
            }
            Err(e) => ui::notify_error(window, cx, e),
        }
    }

    // --- quick connect ---------------------------------------------------------------

    fn on_search_enter(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = quick::explicit(text) {
            return self.quick_connect(t, window, cx);
        }
        let hosts = self.matching(cx);
        if hosts.len() == 1 {
            let h = &hosts[0];
            if let Some((_, _, kind)) = available(h).first() {
                cx.emit(Connect(h.id, *kind));
            }
            return;
        }
        if quick::looks_like_address(text) {
            self.open_quick(text.trim().to_string(), window, cx);
        }
    }

    pub fn open_quick(&mut self, address: String, window: &mut Window, cx: &mut Context<Self>) {
        self.q_error = None;
        if let Some(t) = quick::parse(&address, Some(self.q_proto)) {
            if address.contains("://") || address.contains('@') {
                self.q_proto = t.protocol;
            }
            let shown = quick::describe(&quick::Target { username: None, ..t.clone() });
            self.q_address.update(cx, |i, cx| i.set_value(shown, window, cx));
            self.q_user.update(cx, |i, cx| i.set_value(t.username.unwrap_or_default(), window, cx));
        } else {
            self.q_address.update(cx, |i, cx| i.set_value(address, window, cx));
            self.q_user.update(cx, |i, cx| i.set_value("", window, cx));
        }
        self.set_quick_proto(self.q_proto, window, cx);
        self.q_address.update(cx, |i, cx| i.focus(window, cx));
        self.overlay = Overlay::Quick;
        cx.notify();
    }

    fn set_quick_proto(&mut self, p: Protocol, window: &mut Window, cx: &mut Context<Self>) {
        self.q_proto = p;
        self.q_address.update(cx, |i, cx| i.set_placeholder(placeholder(p), window, cx));
        self.q_user.update(cx, |i, cx| i.set_placeholder(if p == Protocol::Rdp { "opsional, mis. KANTOR\\budi" } else { "opsional" }, window, cx));
        cx.notify();
    }

    fn quick_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.q_address.read(cx).value().trim().to_string();
        let raw = match raw.find("://") {
            Some(i) => raw[i + 3..].to_string(),
            None => raw,
        };
        let Some(mut t) = quick::parse(&format!("{}://{raw}", self.q_proto.key()), None) else {
            self.q_error = Some(format!("Alamat tidak valid. Contoh: {}", placeholder(self.q_proto)));
            return cx.notify();
        };
        let user = self.q_user.read(cx).value().trim().to_string();
        if !user.is_empty() && self.q_proto != Protocol::Vnc {
            t.username = Some(user);
        }
        self.overlay = Overlay::None;
        self.quick_connect(t, window, cx);
    }

    /// Keeps the address as a host tagged quick-connect (reused next time)
    /// and connects.
    pub fn quick_connect(&mut self, t: quick::Target, window: &mut Window, cx: &mut Context<Self>) {
        let existing = state::read(cx, |d| {
            d.hosts
                .iter()
                .find(|h| h.tags.iter().any(|x| x == "quick-connect") && h.address.eq_ignore_ascii_case(&t.address) && h.protocol(t.protocol).is_some_and(|p| p.port == t.port))
                .map(|h| h.id)
        });
        let id = match existing {
            Some(id) => {
                if let Some(u) = t.username.clone() {
                    let has_secret = state::read(cx, |d| d.host(id).and_then(|h| h.protocol(t.protocol)).and_then(|p| p.credential_id).and_then(|c| d.credential(c)).is_some_and(|c| !c.secret.is_empty()));
                    if !has_secret {
                        let login = LoginInput { username: u, ..Default::default() };
                        let _ = state::update(cx, |d| save_login(d, id, t.protocol, AuthInput::Inline(login)));
                    }
                }
                id
            }
            None => {
                let auth = match &t.username {
                    Some(u) => AuthInput::Inline(LoginInput { username: u.clone(), ..Default::default() }),
                    None => AuthInput::None,
                };
                let name = quick::describe(&quick::Target { username: None, ..t.clone() });
                let options = ProtocolOptions { ignore_cert: t.protocol == Protocol::Rdp, ..Default::default() };
                let input = HostInput { name, address: t.address.clone(), tags: vec!["quick-connect".into()], protocols: vec![ProtocolInput { protocol: t.protocol, port: t.port, options, auth }], ..Default::default() };
                match state::update(cx, |d| create_host(d, &input)) {
                    Ok(id) => id,
                    Err(e) => return ui::notify_error(window, cx, e),
                }
            }
        };
        self.search.update(cx, |q, cx| q.set_value("", window, cx));
        self.selected = Some(id);
        cx.emit(Connect(id, kind_of(t.protocol)));
        cx.notify();
    }

    // --- import ----------------------------------------------------------------------

    fn open_import(&mut self, cx: &mut Context<Self>) {
        let (found, error) = match or_remote::sshconfig::default_path() {
            None => (Vec::new(), Some("file ~/.ssh/config tidak ditemukan".to_string())),
            // MyRemote's sshconfig: "file <path> tidak ditemukan".
            Some(path) if !path.exists() => (Vec::new(), Some(format!("file {} tidak ditemukan", path.display()))),
            Some(path) => match or_remote::sshconfig::scan(&path) {
                Ok(f) => (f, None),
                Err(e) => (Vec::new(), Some(format!("Tidak dapat membaca {}: {e}", path.display()))),
            },
        };
        let existing: HashSet<String> = state::read(cx, |d| d.hosts.iter().map(|h| h.name.clone()).collect());
        let picked = found.iter().filter(|c| !existing.contains(&c.alias)).map(|c| c.alias.clone()).collect();
        let keys = found
            .iter()
            .filter_map(|c| {
                let k = c.identity_file.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).filter(|k| k.contains("PRIVATE KEY"))?;
                let encrypted = or_remote::keys::public_key_of(&k, "").is_err();
                Some((c.alias.clone(), (k, encrypted)))
            })
            .collect();
        self.overlay = Overlay::Import { found, picked, error, keys, with_keys: true };
        cx.notify();
    }

    fn import_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Overlay::Import { found, picked, keys, with_keys, .. } = &self.overlay else { return };
        let found: Vec<or_remote::sshconfig::Candidate> = found.iter().filter(|c| picked.contains(&c.alias)).cloned().collect();
        let (keys, with_keys) = (keys.clone(), *with_keys);
        let res = state::update(cx, |d| {
            let mut ids = std::collections::HashMap::new();
            // One keychain entry per key file and user (MyRemote: "id_ed25519 (impor)").
            let mut key_ids: std::collections::HashMap<(std::path::PathBuf, String), Id> = std::collections::HashMap::new();
            let mut added = 0;
            for c in &found {
                if let Some(h) = d.hosts.iter().find(|h| h.name == c.alias) {
                    ids.insert(c.alias.clone(), h.id);
                    continue;
                }
                let key = keys.get(&c.alias).filter(|(_, encrypted)| with_keys && !encrypted).map(|(k, _)| k.clone());
                let auth = match (key, c.identity_file.clone()) {
                    (Some(k), Some(path)) => {
                        let slot = (path.clone(), c.user.clone());
                        let id = match key_ids.get(&slot) {
                            Some(id) => *id,
                            None => {
                                let file = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "kunci".into());
                                let same_file_users = found.iter().filter(|o| o.identity_file.as_ref() == Some(&path)).map(|o| &o.user).collect::<HashSet<_>>().len();
                                let name = if same_file_users > 1 && !c.user.is_empty() { format!("{file} (impor, {})", c.user) } else { format!("{file} (impor)") };
                                let login = LoginInput {
                                    kind: CredentialKind::PrivateKey,
                                    username: c.user.clone(),
                                    public_key: or_remote::keys::public_key_of(&k, "").unwrap_or_default(),
                                    secret: k,
                                    ..Default::default()
                                };
                                let id = or_vault::create_key(d, &name, &login)?;
                                key_ids.insert(slot, id);
                                id
                            }
                        };
                        AuthInput::Keychain(id)
                    }
                    _ if !c.user.is_empty() => AuthInput::Inline(LoginInput { username: c.user.clone(), ..Default::default() }),
                    _ => AuthInput::None,
                };
                let input = HostInput {
                    name: c.alias.clone(),
                    address: c.hostname.clone(),
                    tags: vec!["ssh-config".into()],
                    description: c.proxy_jump.as_ref().map(|j| format!("ProxyJump {j}")).unwrap_or_default(),
                    protocols: vec![ProtocolInput { protocol: Protocol::Ssh, port: c.port, options: Default::default(), auth }],
                    ..Default::default()
                };
                if let Ok(id) = create_host(d, &input) {
                    ids.insert(c.alias.clone(), id);
                    added += 1;
                }
            }
            // ProxyJump: point to the imported jump host.
            for c in &found {
                if let (Some(j), Some(&id)) = (c.proxy_jump.as_ref().and_then(|j| ids.get(j)), ids.get(&c.alias))
                    && let Some(h) = d.host_mut(id)
                    && let Some(p) = h.protocols.iter_mut().find(|p| p.protocol == Protocol::Ssh)
                    && p.options.jump_host_id.is_none()
                    && *j != id
                {
                    p.options.jump_host_id = Some(*j);
                }
            }
            Ok(added)
        });
        match res {
            Ok(n) => {
                self.overlay = Overlay::None;
                ui::notify_ok(window, cx, format!("{n} host diimpor"));
            }
            // Nothing is kept when one fails (one vault write).
            Err(e) => ui::notify_error(window, cx, format!("Berhenti setelah 0 host: {e}")),
        }
        cx.notify();
    }

    // --- listing ---------------------------------------------------------------------

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    fn matching(&self, cx: &App) -> Vec<Host> {
        let q = self.query(cx);
        let folder = self.folder;
        state::read(cx, |d| {
            let mut v: Vec<Host> = d
                .hosts
                .iter()
                .filter(|h| {
                    if q.is_empty() {
                        h.group_id == folder
                    } else {
                        let group = d.group_path(h.group_id).iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(" ");
                        [h.name.as_str(), h.address.as_str(), h.description.as_str(), group.as_str()].iter().any(|v| v.to_lowercase().contains(&q)) || h.tags.iter().any(|t| t.to_lowercase().contains(&q))
                    }
                })
                .cloned()
                .collect();
            v.sort_by_key(|h| h.name.to_lowercase());
            v
        })
    }

    /// The host's menu (right click, or ⋯ on the card).
    fn build_host_menu(view: WeakEntity<Self>, h: Host, menu: PopupMenu, cx: &mut App) -> PopupMenu {
        let id = h.id;
        // Opening a host's menu selects its card (MyRemote's hostMenu).
        let _ = view.update(cx, |v, cx| {
            v.selected = Some(id);
            cx.notify();
        });
        let mut menu = menu.min_w(px(192.));
        for (label, icon, kind) in available(&h) {
            let v = view.clone();
            let text = if kind == SessionKind::Sftp { "Buka SFTP".to_string() } else { format!("Konek {label}") };
            menu = menu.item(ds::menu_item(icon, text).on_click(move |_, _, cx| {
                let _ = v.update(cx, |_, cx| cx.emit(Connect(id, kind)));
            }));
        }
        let (v1, v2, v3, v4) = (view.clone(), view.clone(), view.clone(), view.clone());
        let address = h.address.clone();
        menu = menu
            .separator()
            .item(ds::menu_item("pencil", "Edit").on_click(move |_, w, cx| {
                let _ = v1.update(cx, |v, cx| v.edit(Some(id), w, cx));
            }))
            .item(ds::menu_item("copy-plus", "Duplikat").on_click(move |_, w, cx| {
                let _ = v2.update(cx, |v, cx| v.duplicate(id, w, cx));
            }));
        if h.has(Protocol::Ssh) {
            menu = menu.item(ds::menu_item("arrow-right-left", "Port forward baru").on_click(move |_, _, cx| {
                let _ = v3.update(cx, |_, cx| cx.emit(NewForward(id)));
            }));
        }
        menu.item(ds::menu_item("copy", "Salin alamat").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(address.clone()))))
            .separator()
            .item(ds::menu_danger("trash", "Hapus").on_click(move |_, w, cx| {
                let _ = v4.update(cx, |v, cx| v.delete_host(id, w, cx));
            }))
    }

    fn build_group_menu(view: WeakEntity<Self>, gid: Id, menu: PopupMenu) -> PopupMenu {
        let menu = menu.min_w(px(192.));
        let (v0, v1, v2, v3, v4) = (view.clone(), view.clone(), view.clone(), view.clone(), view.clone());
        menu.item(ds::menu_item("folder-open", "Buka").on_click(move |_, _, cx| {
            let _ = v0.update(cx, |v, cx| {
                v.folder = Some(gid);
                cx.notify();
            });
        }))
        .item(ds::menu_item("server", "Host baru di sini").on_click(move |_, _, cx| {
            let _ = v1.update(cx, |v, cx| {
                v.folder = Some(gid);
                v.overlay = Overlay::HostType;
                cx.notify();
            });
        }))
        .item(ds::menu_item("folder-plus", "Sub-grup baru").on_click(move |_, w, cx| {
            let _ = v2.update(cx, |v, cx| v.edit_group(None, Some(gid), w, cx));
        }))
        .item(ds::menu_item("pencil", "Edit").on_click(move |_, w, cx| {
            let _ = v3.update(cx, |v, cx| v.edit_group(Some(gid), None, w, cx));
        }))
        .separator()
        .item(ds::menu_danger("trash", "Hapus").on_click(move |_, w, cx| {
            let _ = v4.update(cx, |v, cx| v.delete_group(gid, w, cx));
        }))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.search.read(cx).value().to_string();
        let explicit = quick::explicit(&text);
        let grid = state::settings(cx).host_view != "list";
        let weak = cx.entity().downgrade();
        // Below sm: tighter, the search on a row of its own.
        let sm = ds::below_sm();
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .map(|d| if sm { d.gap_2().px_3().py_2() } else { d.gap_3().px_6().py_3() })
            .border_b_1()
            .border_color(ds::border(cx))
            .child(
                div().flex_1().min_w_0().max_w(px(576.)).when(sm, |d| d.w_full().flex_none()).child(
                    ds::touch_field(
                        ds::input(&self.search)
                            .h_10()
                            .prefix(ds::icon("search").size_4().text_color(ds::c(tw::Z400)))
                            .suffix(match explicit {
                                Some(_) => div().flex().items_center().gap_1().tw_xs().text_color(ds::c(tw::Z400)).child(ds::icon("zap").size_3p5()).child("Enter untuk konek").into_any_element(),
                                // No keyboard shortcut to show on a touch screen.
                                None if ds::touch() => div().into_any_element(),
                                None => ds::kbd("Ctrl+Shift+K", cx).into_any_element(),
                            }),
                    ),
                ),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::button("quick-connect", Variant::Secondary, BtnSize::Md, cx).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Koneksi cepat ke alamat/IP").build(w, cx)).child(ds::icon("plug").size_4()).when(!sm, |d| d.child("Koneksi cepat")).on_click(cx.listener(|this, _, w, cx| this.open_quick(String::new(), w, cx))))
                    .child(ds::segmented("view", vec![("Grid".into(), true), ("Daftar".into(), false)], grid, true, cx, |g, _, cx| state::set_settings(cx, |s| s.host_view = if g { "grid".into() } else { "list".into() })))
                    .child(
                        div()
                            .flex()
                            .child(ds::button("new-host", Variant::Primary, BtnSize::Md, cx).rounded_r(px(0.)).child(ds::icon("plus").size_4()).child("Host").on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = Overlay::HostType;
                                cx.notify();
                            })))
                            .child(
                                Button::new("add-menu")
                                    .primary()
                                    .h_9()
                                    .w_9()
                                    .rounded_l(px(0.))
                                    .border_l_1()
                                    .border_color(ds::pick(cx, tw::Z300, tw::Z700))
                                    .child(ds::icon("chevron-down").size_4())
                                    .dropdown_menu(move |menu, _, _| {
                                        let (a, b, c, d) = (weak.clone(), weak.clone(), weak.clone(), weak.clone());
                                        menu.min_w(px(192.)).item(ds::menu_item("server", "Host baru").on_click(move |_, _, cx| {
                                            let _ = a.update(cx, |v, cx| {
                                                v.overlay = Overlay::HostType;
                                                cx.notify();
                                            });
                                        }))
                                        .item(ds::menu_item("folder-plus", "Grup baru").on_click(move |_, w, cx| {
                                            let _ = b.update(cx, |v, cx| {
                                                let f = v.folder;
                                                v.edit_group(None, f, w, cx)
                                            });
                                        }))
                                        .item(ds::menu_item("plug", "Koneksi cepat (IP/alamat)").on_click(move |_, w, cx| {
                                            let _ = c.update(cx, |v, cx| v.open_quick(String::new(), w, cx));
                                        }))
                                        .separator()
                                        .item(ds::menu_item("download", "Impor dari ~/.ssh/config").on_click(move |_, _, cx| {
                                            let _ = d.update(cx, |v, cx| v.open_import(cx));
                                        }))
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_group_card(&self, g: &Group, count: usize, cx: &mut Context<Self>) -> AnyElement {
        let gid = g.id;
        let view = cx.entity().downgrade();
        let hov = ds::pick(cx, tw::Z600, tw::Z400);
        ds::card(cx)
            .id(SharedString::from(format!("group-{gid}")))
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .cursor_pointer()
            .hover(move |s| s.border_color(hov))
            .child(ds::avatar("folder", ds::AvatarSize::Md, cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().tw_sm().font_weight(FontWeight::MEDIUM).child(g.name.clone()))
                    .child(div().truncate().tw_xs().text_color(ds::c(tw::Z500)).child(format!("{count} host"))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.folder = Some(gid);
                cx.notify();
            }))
            .context_menu(move |menu, _, _| Self::build_group_menu(view.clone(), gid, menu))
            .into_any_element()
    }

    fn render_host_card(&self, h: &Host, data: &Data, cx: &mut Context<Self>) -> AnyElement {
        let id = h.id;
        let selected = self.selected == Some(id);
        let view = cx.entity().downgrade();
        let host = h.clone();
        let default_kind = available(h).first().map(|a| a.2);
        let ring_sel = ds::pick(cx, tw::Z100, tw::Z900);
        let hov = ds::pick(cx, tw::Z600, tw::Z300);
        let group_name = SharedString::from(format!("card-{id}"));
        ds::card(cx)
            .id(SharedString::from(format!("host-{id}")))
            .group(group_name.clone())
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .when(selected, |d| d.border_2().border_color(ring_sel))
            .when(!selected, |d| d.hover(move |s| s.border_color(hov)))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                this.selected = Some(id);
                if e.click_count() >= 2
                    && let Some(k) = default_kind
                {
                    cx.emit(Connect(id, k));
                }
                cx.notify();
            }))
            .context_menu(move |menu, _, cx| Self::build_host_menu(view.clone(), host.clone(), menu, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(ds::avatar(host_icon(h), ds::AvatarSize::Md, cx))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().truncate().tw_sm().font_weight(FontWeight::MEDIUM).child(h.name.clone()))
                            .child(div().truncate().tw_xs().font_family(ds::mono_font()).text_color(ds::c(tw::Z500)).child(login_of(h, data))),
                    )
                    .child(
                        // Touch screens have no hover: it is always there.
                        div().when(!ds::touch(), |d| d.invisible().group_hover(group_name.clone(), |s| s.visible())).child(
                            Button::new(SharedString::from(format!("more-{id}")))
                                .ghost()
                                .xsmall()
                                .icon(ds::icon("ellipsis"))
                                .on_click(|e, w, cx| ds::context_menu_at(e.position(), w, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(available(h).into_iter().map(|(label, icon, kind)| {
                        ds::chip(SharedString::from(format!("{label}-{id}")), icon, label, cx)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(Connect(id, kind))
                            }))
                            .into_any_element()
                    }))
                    .when(h.tags.iter().any(|t| t == "quick-connect"), |d| d.child(div().ml_auto().child(ds::badge("quick-connect", ds::BadgeColor::Outline, cx)))),
            )
            .into_any_element()
    }

    fn render_host_row(&self, h: &Host, data: &Data, last: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = h.id;
        let selected = self.selected == Some(id);
        let view = cx.entity().downgrade();
        let host = h.clone();
        let default_kind = available(h).first().map(|a| a.2);
        let group = data.group_path(h.group_id).iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(" / ");
        ds::trow(SharedString::from(format!("row-{id}")), last, cx)
            .when(selected, |d| d.bg(ds::pick(cx, tw::Z800, tw::Z100)))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                this.selected = Some(id);
                if e.click_count() >= 2
                    && let Some(k) = default_kind
                {
                    cx.emit(Connect(id, k));
                }
                cx.notify();
            }))
            .context_menu(move |menu, _, cx| Self::build_host_menu(view.clone(), host.clone(), menu, cx))
            .child(ds::td().py_2().w(px(56.)).child(ds::avatar(host_icon(h), ds::AvatarSize::Sm, cx)))
            .child(
                ds::td()
                    .py_2()
                    .flex_1()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(h.name.clone()))
                    .child(div().truncate().tw_xs().font_family(ds::mono_font()).text_color(ds::c(tw::Z500)).child(login_of(h, data))),
            )
            .child(ds::td().py_2().w(px(200.)).tw_xs().text_color(ds::c(tw::Z500)).child(div().truncate().child(group)))
            .child(
                ds::td().py_2().child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_1()
                        .children(available(h).into_iter().map(|(label, icon, kind)| {
                            ds::chip(SharedString::from(format!("l{label}-{id}")), icon, label, cx)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(Connect(id, kind))
                                }))
                                .into_any_element()
                        }))
                        .child(Button::new(SharedString::from(format!("lmore-{id}"))).ghost().xsmall().icon(ds::icon("ellipsis")).on_click(|e, w, cx| ds::context_menu_at(e.position(), w, cx))),
                ),
            )
            .into_any_element()
    }

    // --- overlays --------------------------------------------------------------------

    fn closer(&self, cx: &mut Context<Self>) -> Rc<dyn Fn(&mut Window, &mut App)> {
        let view = cx.entity().downgrade();
        Rc::new(move |_, cx| {
            let _ = view.update(cx, |v, cx| v.close_overlay(cx));
        })
    }

    fn render_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let close = self.closer(cx);
        Some(match &self.overlay {
            Overlay::None => return None,
            Overlay::Editor(e) => {
                let e = e.clone();
                let (title, description) = e.read(cx).heading(cx);
                let footer = e.update(cx, |e, cx| e.render_footer(cx));
                ds::drawer(title, Some(description.into()), true, e.clone(), Some(footer), close, window, cx).into_any_element()
            }
            Overlay::HostType => {
                let kinds = [
                    (Protocol::Ssh, "square-terminal", "SSH", "Terminal dan file (SFTP): server Linux, router, NAS, Raspberry Pi"),
                    (Protocol::Rdp, "monitor", "Remote Desktop (RDP)", "Desktop Windows atau Linux dengan xrdp"),
                    (Protocol::Vnc, "monitor-smartphone", "VNC", "Desktop macOS (Berbagi Layar), Linux, atau perangkat dengan server VNC"),
                ];
                let hov_bg = if ds::dark(cx) { ds::c(tw::Z800).opacity(0.6) } else { ds::c(tw::Z50) };
                let hov_ring = ds::pick(cx, tw::Z600, tw::Z400);
                let body = div()
                    .child(div().flex().flex_col().gap_2().children(kinds.into_iter().map(|(p, icon, title, text)| {
                        div()
                            .id(SharedString::from(format!("type-{}", p.key())))
                            .flex()
                            .w_full()
                            .items_center()
                            .gap_4()
                            .rounded(px(12.))
                            .p_4()
                            .cursor_pointer()
                            .border_1()
                            .border_color(ds::pick(cx, tw::Z700, tw::Z200))
                            .hover(move |s| s.bg(hov_bg).border_color(hov_ring))
                            .child(div().flex().size_10().flex_none().items_center().justify_center().rounded(px(8.)).bg(ds::raised(cx)).text_color(ds::pick(cx, tw::Z300, tw::Z700)).child(ds::icon(icon).size_5()))
                            .child(div().min_w_0().flex_1().child(div().font_weight(FontWeight::MEDIUM).child(title)).child(div().tw_sm().text_color(ds::c(tw::Z500)).child(text)))
                            .child(ds::icon("chevron-right").size_4().text_color(ds::c(tw::Z400)))
                            .on_click(cx.listener(move |this, _, w, cx| this.edit_with(None, Some(p), w, cx)))
                    })))
                    .child(
                        div()
                            .mt_4()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .border_t_1()
                            .border_color(ds::border(cx))
                            .pt_4()
                            .tw_sm()
                            .child(link_button("t-quick", "plug", "Koneksi cepat", cx).on_click(cx.listener(|this, _, w, cx| this.open_quick(String::new(), w, cx))))
                            .child(link_button("t-group", "folder-plus", "Grup baru", cx).on_click(cx.listener(|this, _, w, cx| {
                                let f = this.folder;
                                this.edit_group(None, f, w, cx)
                            })))
                            .child(link_button("t-import", "download", "Impor ~/.ssh/config", cx).on_click(cx.listener(|this, _, _, cx| this.open_import(cx)))),
                    );
                ds::modal("host-type", "Host baru", None, 512., body, None, close, window, cx).into_any_element()
            }
            Overlay::Quick => {
                let p = self.q_proto;
                let weak = cx.entity().downgrade();
                let recent: Vec<Host> = state::read(cx, |d| {
                    let mut v: Vec<Host> = d.hosts.iter().filter(|h| h.tags.iter().any(|t| t == "quick-connect")).cloned().collect();
                    v.sort_by_key(|h| std::cmp::Reverse(h.updated_at));
                    v.truncate(8);
                    v
                });
                let error = self.q_error.clone();
                let rows: Vec<AnyElement> = recent
                    .into_iter()
                    .map(|h| {
                        let id = h.id;
                        let kind = h.protocols.first().map(|p| kind_of(p.protocol));
                        let protos = h.protocols.iter().map(|p| p.protocol.label()).collect::<Vec<_>>().join(", ");
                        let hov = ds::hover(cx);
                        let group = SharedString::from(format!("recent-g-{id}"));
                        div()
                            .id(SharedString::from(format!("recent-{id}")))
                            .group(group.clone())
                            .flex()
                            .items_center()
                            .gap_3()
                            .rounded(px(8.))
                            .px_2()
                            .py_1p5()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hov))
                            .child(ds::icon(host_icon(&h)).size_4().text_color(ds::c(tw::Z400)))
                            .child(div().min_w_0().flex_1().flex().items_baseline().gap_2().child(div().tw_sm().child(h.name.clone())).child(div().tw_xs().text_color(ds::c(tw::Z500)).child(format!("{protos}, {}", ago(h.updated_at)))))
                            .child(
                                div()
                                    .id(SharedString::from(format!("recent-del-{id}")))
                                    .flex_none()
                                    .rounded(px(4.))
                                    .p_1()
                                    .text_color(ds::c(tw::Z400))
                                    .when(!ds::touch(), |d| d.invisible().group_hover(group, |s| s.visible()))
                                    .hover(|s| s.text_color(ds::c(tw::ROSE600)))
                                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Hapus dari daftar").build(w, cx))
                                    .child(ds::icon("trash").size_3p5())
                                    .on_click(cx.listener(move |_, _, w, cx| {
                                        cx.stop_propagation();
                                        if let Err(e) = state::update(cx, |d| delete_host(d, id)) {
                                            ui::notify_error(w, cx, e);
                                        }
                                    })),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.overlay = Overlay::None;
                                if let Some(k) = kind {
                                    cx.emit(Connect(id, k));
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .collect();
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().flex().child(ds::segmented(
                        "q-proto",
                        vec![("Remote Desktop (RDP)".into(), Protocol::Rdp), ("SSH".into(), Protocol::Ssh), ("VNC".into(), Protocol::Vnc)],
                        p,
                        false,
                        cx,
                        move |p, w, cx| {
                            let _ = weak.update(cx, |v, cx| v.set_quick_proto(p, w, cx));
                        },
                    )))
                    .child(ds::labeled("Komputer", true, ds::input(&self.q_address).font_family(ds::mono_font()), None, error.map(SharedString::from), cx))
                    .when(p != Protocol::Vnc, |d| d.child(ds::labeled("Username", false, ds::input(&self.q_user), None, None, cx)))
                    .child(div().tw_xs().text_color(ds::c(tw::Z500)).child(ds::mono_spans(&format!("Port bawaan {}; tulis `alamat:port` untuk port lain. Komputer ini disimpan sebagai host pribadi bertanda `quick-connect`.", p.default_port()))))
                    .when(!rows.is_empty(), |d| d.child(div().mt_1().child(ds::section_title("Terakhir", cx)).child(div().flex().flex_col().gap_1().children(rows))));
                let footer = div()
                    .flex()
                    .gap_2()
                    .child(ds::button("q-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx))))
                    .child(ds::button("q-go", Variant::Primary, BtnSize::Md, cx).child(ds::icon("plug").size_4()).child("Hubungkan").on_click(cx.listener(|this, _, w, cx| this.quick_submit(w, cx))))
                    .into_any_element();
                ds::modal("quick", "Koneksi cepat", None, 512., body, Some(footer), close, window, cx).into_any_element()
            }
            Overlay::Group { id, parent, proxy, error } => {
                let data = state::vault(cx).snapshot().unwrap_or_default();
                let me = *id;
                let path = |g: Option<Id>| data.group_path(g).iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(" / ");
                let parents: Vec<(SharedString, Option<Id>)> = std::iter::once(("Tingkat atas".into(), None))
                    .chain(data.groups.iter().filter(|g| me.is_none_or(|m| !data.subtree(m).contains(&g.id))).map(|g| (SharedString::from(path(Some(g.id))), Some(g.id))))
                    .collect();
                let parent_label = parent.map_or("Tingkat atas".to_string(), |p| path(Some(p)));
                // MyRemote's proxyOptions: "Ikuti grup" inside a group.
                let inherit = if parent.is_some() { "Ikuti grup" } else { "Ikuti pengaturan aplikasi" };
                let proxies: Vec<(SharedString, (ProxyMode, Option<Id>))> = [(inherit.into(), (ProxyMode::Inherit, None)), ("Langsung".into(), (ProxyMode::Direct, None))]
                    .into_iter()
                    .chain(data.proxies.iter().map(|p| (SharedString::from(crate::views::host_editor::proxy_choice(p)), (ProxyMode::Proxy, Some(p.id)))))
                    .collect();
                let proxy_label = match proxy.0 {
                    ProxyMode::Inherit => inherit.to_string(),
                    ProxyMode::Direct => "Langsung".to_string(),
                    ProxyMode::Proxy => proxy.1.and_then(|p| data.proxy(p)).map_or("Proxy".into(), crate::views::host_editor::proxy_choice),
                };
                let (parent, proxy, error) = (*parent, *proxy, error.clone());
                let weak = cx.entity().downgrade();
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(ds::labeled("Nama", true, ds::input(&self.g_name), None, error.map(SharedString::from), cx))
                    .child(ds::labeled(
                        "Di dalam grup",
                        false,
                        ui::picker("g-parent", parent_label, parents, Some(parent), weak.clone(), |this: &mut HostsView, p, _, cx| {
                            if let Overlay::Group { parent, .. } = &mut this.overlay {
                                *parent = p;
                            }
                            cx.notify();
                        }),
                        None,
                        None,
                        cx,
                    ))
                    .child(ds::labeled("Keterangan", false, ds::input(&self.g_description), None, None, cx))
                    .child(ds::labeled(
                        "Proxy",
                        false,
                        ui::picker("g-proxy", proxy_label, proxies, Some(proxy), weak, |this: &mut HostsView, v, _, cx| {
                            if let Overlay::Group { proxy, .. } = &mut this.overlay {
                                *proxy = v;
                            }
                            cx.notify();
                        }),
                        None,
                        None,
                        cx,
                    ));
                let footer = div()
                    .flex()
                    .gap_2()
                    .child(ds::button("g-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx))))
                    .child(ds::button("g-save", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| this.save_group(w, cx))))
                    .into_any_element();
                ds::modal("group", if me.is_some() { "Edit grup" } else { "Grup baru" }, None, 384., body, Some(footer), close, window, cx).into_any_element()
            }
            Overlay::Import { found, picked, error, keys, with_keys } => {
                let existing: HashSet<String> = state::read(cx, |d| d.hosts.iter().map(|h| h.name.clone()).collect());
                let n = picked.len();
                let (found, picked, error, keys, with_keys) = (found.clone(), picked.clone(), error.clone(), keys.clone(), *with_keys);
                let any_key = !keys.is_empty();
                let body = match error {
                    Some(e) => div().py_6().text_center().tw_sm().text_color(ds::c(tw::ROSE600)).child(e),
                    None if found.is_empty() => div().py_6().text_center().tw_sm().text_color(ds::c(tw::Z500)).child("Tidak ada host di ~/.ssh/config."),
                    None => div().flex().flex_col().gap_3().children(found.iter().map(|h| {
                        let alias = h.alias.clone();
                        let on = picked.contains(&alias);
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .rounded(px(8.))
                            .px_3()
                            .py_2()
                            .border_1()
                            .border_color(ds::border(cx))
                            .child(ds::checkbox(SharedString::from(format!("imp-{alias}")), on, "", None, cx).on_click(cx.listener(move |this, _, _, cx| {
                                if let Overlay::Import { picked, .. } = &mut this.overlay
                                    && !picked.remove(&alias)
                                {
                                    picked.insert(alias.clone());
                                }
                                cx.notify();
                            })))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(div().flex().gap_2().tw_sm().font_weight(FontWeight::MEDIUM).child(h.alias.clone()).when(existing.contains(&h.alias), |d| d.child(div().tw_xs().font_weight(FontWeight::NORMAL).text_color(ds::c(tw::AMBER500)).child("sudah ada"))))
                                    .child(div().truncate().tw_xs().font_family(ds::mono_font()).text_color(ds::c(tw::Z500)).child(format!(
                                        "{}{}:{}{}",
                                        if h.user.is_empty() { String::new() } else { format!("{}@", h.user) },
                                        h.hostname,
                                        h.port,
                                        h.identity_file.as_ref().map(|p| format!(", {}", p.display())).unwrap_or_default()
                                    ))),
                            )
                            .when(keys.get(&h.alias).is_some_and(|(_, e)| *e), |d| d.child(div().flex_none().tw_xs().text_color(ds::c(tw::Z400)).child("kunci berpassphrase (tambahkan manual)")))
                    }))
                    .when(any_key, |d| {
                        d.child(ds::checkbox("imp-keys", with_keys, "Impor IdentityFile ke keychain", Some("Kunci disimpan terenkripsi di vault ini".into()), cx).on_click(cx.listener(|this, _, _, cx| {
                            if let Overlay::Import { with_keys, .. } = &mut this.overlay {
                                *with_keys = !*with_keys;
                            }
                            cx.notify();
                        })))
                    }),
                };
                let footer = div()
                    .flex()
                    .gap_2()
                    .child(ds::button("i-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| this.close_overlay(cx))))
                    .child(ds::button_off("i-go", Variant::Primary, BtnSize::Md, n == 0, cx).child(ds::icon("download").size_4()).child(format!("Impor {n} host")).on_click(cx.listener(|this, _, w, cx| this.import_picked(w, cx))))
                    .into_any_element();
                ds::modal("import", "Impor dari ~/.ssh/config", None, 672., div().id("import-list").max_h(px(420.)).overflow_y_scroll().child(body), Some(footer), close, window, cx).into_any_element()
            }
        })
    }
}

/// A plain link-like button with an icon (the bottom row of "Host baru").
fn link_button(id: &'static str, icon: &str, label: &'static str, cx: &App) -> Stateful<Div> {
    let hov = ds::hover(cx);
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(8.))
        .px_3()
        .py_2()
        .cursor_pointer()
        .whitespace_nowrap()
        .hover(move |s| s.bg(hov))
        .child(ds::icon(icon).size_4().text_color(ds::c(tw::Z400)))
        .child(label)
}

/// "8 detik yang lalu".
pub fn ago(t: chrono::DateTime<chrono::Utc>) -> String {
    let s = (chrono::Utc::now() - t).num_seconds().max(0);
    match s {
        0..=59 => format!("{s} detik yang lalu"),
        60..=3599 => format!("{} menit yang lalu", s / 60),
        3600..=86399 => format!("{} jam yang lalu", s / 3600),
        _ => format!("{} hari yang lalu", s / 86400),
    }
}

impl Render for HostsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Phones: a placeholder that fits.
        if ds::compact() != self.short_hint {
            self.short_hint = ds::compact();
            let hint = if self.short_hint { "Cari host atau ketik IP" } else { "Cari host, atau ketik IP/alamat untuk konek cepat" };
            self.search.update(cx, |i, cx| i.set_placeholder(hint, window, cx));
        }
        let data = state::vault(cx).snapshot().unwrap_or_default();
        let q = self.query(cx);
        if let Some(f) = self.folder
            && data.group(f).is_none()
        {
            self.folder = None;
        }
        let path: Vec<Group> = data.group_path(self.folder).into_iter().cloned().collect();
        let groups: Vec<Group> = if q.is_empty() {
            let mut v: Vec<Group> = data.groups.iter().filter(|g| g.parent_id == self.folder).cloned().collect();
            v.sort_by_key(|g| g.name.to_lowercase());
            v
        } else {
            Vec::new()
        };
        let hosts = self.matching(cx);
        let text = self.search.read(cx).value().trim().to_string();
        let quick_target = quick::looks_like_address(&text).then(|| text.clone());
        let explicit = quick::explicit(&text);
        let grid = state::settings(cx).host_view != "list";
        let vw = f32::from(window.viewport_size().width);
        let host_cols = if vw >= 1536. {
            4
        } else if vw >= 1280. {
            3
        } else if vw >= 640. {
            2
        } else {
            1
        };
        let group_cols = if vw >= 1280. {
            4
        } else if vw >= 640. {
            2
        } else {
            1
        };

        let toolbar = self.render_toolbar(cx);
        let mut body = div().flex().flex_col();
        // Breadcrumb (or the number of matches).
        if q.is_empty() {
            let hov = ds::hover(cx);
            let mut nav = div().mb_4().flex().items_center().gap_1().tw_sm().child(
                div()
                    .id("crumb-root")
                    .rounded(px(4.))
                    .px_1p5()
                    .py_0p5()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .when(self.folder.is_none(), |d| d.text_color(ds::pick(cx, tw::WHITE, tw::Z900)))
                    .hover(move |s| s.bg(hov))
                    .child("Hosts")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.folder = None;
                        cx.notify();
                    })),
            );
            for g in &path {
                let gid = g.id;
                let view = cx.entity().downgrade();
                nav = nav.child(ds::icon("chevron-right").size_4().text_color(ds::c(tw::Z400))).child(
                    div()
                        .id(SharedString::from(format!("crumb-{gid}")))
                        .rounded(px(4.))
                        .px_1p5()
                        .py_0p5()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hov))
                        .child(g.name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.folder = Some(gid);
                            cx.notify();
                        }))
                        .context_menu(move |menu, _, _| Self::build_group_menu(view.clone(), gid, menu)),
                );
            }
            body = body.child(nav);
        } else {
            body = body.child(div().mb_4().tw_sm().text_color(ds::c(tw::Z500)).child(format!("{} host cocok dengan \"{}\"", hosts.len(), text)));
        }
        // Connect to what was typed.
        if let Some(t) = quick_target.clone() {
            let shown = explicit.as_ref().map(quick::describe).unwrap_or(t.clone());
            let buttons: Vec<AnyElement> = [(Protocol::Ssh, "square-terminal", "SSH"), (Protocol::Rdp, "monitor", "RDP"), (Protocol::Vnc, "monitor", "VNC")]
                .into_iter()
                .map(|(p, icon, label)| {
                    let t = t.clone();
                    ds::button(SharedString::from(format!("qs-{label}")), Variant::Secondary, BtnSize::Sm, cx)
                        .child(ds::icon(icon).size_4())
                        .child(label)
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let bare = match t.find("://") {
                                Some(i) => t[i + 3..].to_string(),
                                None => t.clone(),
                            };
                            if let Some(target) = quick::parse(&format!("{}://{bare}", p.key()), None) {
                                this.quick_connect(target, w, cx);
                            }
                        }))
                        .into_any_element()
                })
                .collect();
            let t2 = t.clone();
            body = body.child(
                ds::card(cx)
                    .mb_5()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .child(div().flex().size_9().items_center().justify_center().rounded(px(8.)).bg(ds::raised(cx)).text_color(ds::pick(cx, tw::Z300, tw::Z700)).child(ds::icon("zap").size_4()))
                    .child(div().min_w_0().flex_1().tw_sm().font_weight(FontWeight::MEDIUM).flex().gap_1().child("Konek cepat ke").child(div().font_family(ds::mono_font()).child(shown)))
                    .children(buttons)
                    .child(ds::button("qs-more", Variant::Ghost, BtnSize::Sm, cx).child("Lainnya").on_click(cx.listener(move |this, _, w, cx| this.open_quick(t2.clone(), w, cx)))),
            );
        }
        if !groups.is_empty() {
            let counts: Vec<usize> = groups.iter().map(|g| data.hosts.iter().filter(|h| h.group_id.is_some_and(|hg| data.subtree(g.id).contains(&hg))).count()).collect();
            let cards: Vec<AnyElement> = groups.iter().zip(counts).map(|(g, n)| self.render_group_card(g, n, cx)).collect();
            body = body.child(div().mb_6().child(ds::section_title("Grup", cx)).child(div().grid().grid_cols(group_cols).gap_3().children(cards)));
        }
        let title = (!groups.is_empty() || !hosts.is_empty()).then(|| ds::section_title("Host", cx));
        let section = if hosts.is_empty() && groups.is_empty() {
            let (t, d): (&str, Option<SharedString>) = if !q.is_empty() {
                ("Tidak ada host yang cocok", quick_target.as_ref().map(|_| "Pilih SSH, RDP, atau VNC di atas.".into()))
            } else if self.folder.is_some() {
                ("Grup ini kosong", None)
            } else {
                ("Belum ada host", None)
            };
            let mut empty = ds::empty_state("server", t, d, cx);
            if q.is_empty() {
                empty = empty.child(div().mt_2().child(ds::button("empty-new", Variant::Primary, BtnSize::Md, cx).child(ds::icon("plus").size_4()).child("Host baru").on_click(cx.listener(|this, _, _, cx| {
                    this.overlay = Overlay::HostType;
                    cx.notify();
                }))));
            }
            ds::card(cx).child(empty).into_any_element()
        } else if grid {
            let cards: Vec<AnyElement> = hosts.iter().map(|h| self.render_host_card(h, &data, cx)).collect();
            div().grid().grid_cols(host_cols).gap_3().children(cards).into_any_element()
        } else {
            let n = hosts.len();
            let rows: Vec<AnyElement> = hosts.iter().enumerate().map(|(i, h)| self.render_host_row(h, &data, i + 1 == n, cx)).collect();
            ds::card(cx).overflow_hidden().children(rows).into_any_element()
        };
        body = body.child(div().children(title).child(section));
        let overlay = self.render_overlay(window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !matches!(this.overlay, Overlay::None) {
                    this.close_overlay(cx);
                    cx.stop_propagation();
                }
            }))
            // Esc in the search box empties it (MyRemote's @keydown.esc).
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let search = this.search.clone();
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() && matches!(this.overlay, Overlay::None) && search.read(cx).focus_handle(cx).is_focused(window) && !search.read(cx).value().is_empty() {
                    search.update(cx, |i, cx| i.set_value("", window, cx));
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(toolbar)
            .child(div().id("hosts-scroll").flex_1().min_h_0().overflow_y_scroll().map(|d| if ds::below_sm() { d.px_3().py_4() } else { d.px_6().py_5() }).child(body))
            .children(overlay)
    }
}
