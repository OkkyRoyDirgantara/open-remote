//! The main window: the sidebar of vault pages, the tab bar of open
//! sessions, and the active page or session.

use crate::ds::TwText as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_vault::grant::{SessionKind, SessionRequest, TypedLogin};
use or_vault::{AuthInput, CredentialKind, Id, LoginInput, Protocol, VaultError};

use crate::desktop::{DesktopTarget, DesktopView, DesktopViewEvent};
use crate::terminal::tab::{TerminalTab, TerminalTabEvent};
use crate::terminal::{Status, Target, TerminalEvent, TerminalView};
use crate::views::hosts::{Connect, HostsView};
use crate::views::login_prompt::{Dismissed, LoginPrompt, Submitted};
use crate::views::pages::PageViews;
use crate::views::sftp::{SftpEvent, SftpView};
use crate::ai::{self, Caller, panel::AiPanel};
use crate::{state, ui};

/// Emitted when the user locks the vault.
pub struct Locked;

actions!(workspace, [NextTab, PrevTab, CloseTab, LockVault, ShowVault, SplitTerminal, OpenPalette, QuickConnect, SearchHosts, OpenSettings, ToggleAssistant]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-pagedown", NextTab, None),
        KeyBinding::new("ctrl-pageup", PrevTab, None),
        KeyBinding::new("ctrl-shift-w", CloseTab, None),
        KeyBinding::new("ctrl-shift-l", ToggleAssistant, None),
        KeyBinding::new("ctrl-shift-]", NextTab, None),
        KeyBinding::new("ctrl-shift-[", PrevTab, None),
        KeyBinding::new("ctrl-shift-h", ShowVault, None),
        KeyBinding::new("ctrl-shift-d", SplitTerminal, None),
        KeyBinding::new("ctrl-shift-k", OpenPalette, None),
        KeyBinding::new("cmd-k", OpenPalette, None),
        KeyBinding::new("ctrl-shift-n", QuickConnect, None),
        KeyBinding::new("ctrl-shift-t", SearchHosts, None),
        KeyBinding::new("ctrl-shift-,", OpenSettings, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
    ]);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Hosts,
    Keychain,
    Snippets,
    Forwards,
    Proxies,
    KnownHosts,
    History,
    Settings,
}

impl Page {
    /// All pages (the sidebar shows these but Settings in its main list).
    pub const ALL: [Page; 8] = [Page::Hosts, Page::Keychain, Page::Forwards, Page::Proxies, Page::Snippets, Page::KnownHosts, Page::History, Page::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Page::Hosts => "Hosts",
            Page::Keychain => "Keychain",
            Page::Snippets => "Snippets",
            Page::Forwards => "Port Forwarding",
            Page::Proxies => "Proxy",
            Page::KnownHosts => "Known Hosts",
            Page::History => "Riwayat",
            Page::Settings => "Pengaturan",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Page::Hosts => "server",
            Page::Keychain => "key-round",
            Page::Snippets => "code",
            Page::Forwards => "arrow-right-left",
            Page::Proxies => "waypoints",
            Page::KnownHosts => "fingerprint-pattern",
            Page::History => "rotate-ccw-clock",
            Page::Settings => "settings",
        }
    }
}

enum TabKind {
    Terminal(Entity<TerminalTab>),
    Sftp(Entity<SftpView>),
    Desktop(Entity<DesktopView>),
    Code(Entity<crate::views::code::CodeView>),
}

struct Tab {
    id: usize,
    kind: TabKind,
}

pub struct Workspace {
    page: Page,
    focus: FocusHandle,
    hosts: Entity<HostsView>,
    pages: PageViews,
    tabs: Vec<Tab>,
    /// The tab shown; None shows the vault pages.
    active: Option<usize>,
    next_tab: usize,
    /// Tabs shown side by side (2 to 4), and whether they stack top to
    /// bottom.
    split: Vec<usize>,
    split_vertical: bool,
    ai_panel: Entity<AiPanel>,
    /// The command palette or the new tab picker, while open.
    palette: Option<Entity<crate::views::palette::Palette>>,
    /// Where the + of the tab strip is (the picker opens under it).
    plus_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    picker_closed: Option<std::time::Instant>,
    /// Code editor tabs opened on their own SFTP session (ended on close).
    code_sessions: Vec<(EntityId, Id)>,
    /// The login prompt, while open.
    login: Option<Entity<LoginPrompt>>,
    /// The tab strip's scroll (more tabs than fit shows "Semua tab").
    tab_scroll: ScrollHandle,
    /// A tab whose right-click menu is open (its tooltip is not shown).
    no_tip: Option<usize>,
    /// A keychain entry picked in the login prompt (used once).
    pending_credential: Option<Id>,
    /// Phones: the menu (sidebar) drawer and the sessions sheet, while open.
    drawer: bool,
    sheet: bool,
}

/// A tab being dragged (to the side of the screen, or along the tab bar).
#[derive(Clone)]
struct DraggedTab {
    id: usize,
    label: SharedString,
}

struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div().px_3().py_1().rounded_md().bg(theme.popover).border_1().border_color(crate::ds::border(cx)).tw_sm().child(self.0.clone())
    }
}

impl EventEmitter<Locked> for Workspace {}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = state::state(cx).model.clone();
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let hosts = cx.new(|cx| HostsView::new(window, cx));
        cx.subscribe_in(&hosts, window, |this, _, Connect(id, kind), window, cx| this.connect(*id, *kind, None, window, cx)).detach();
        cx.subscribe_in(&hosts, window, |this, _, _: &crate::views::hosts::NewKey, window, cx| this.new_key(window, cx)).detach();
        cx.subscribe_in(&hosts, window, |this, _, crate::views::hosts::NewForward(id), window, cx| {
            this.open_page(Page::Forwards, cx);
            this.pages.forwards.update(cx, |f, cx| f.new_for_host(*id, window, cx));
        })
        .detach();
        let pages = PageViews::new(window, cx);
        cx.subscribe_in(&pages.history, window, |this, _, ev: &crate::views::lists::HistoryEvent, window, cx| match ev {
            crate::views::lists::HistoryEvent::Reopen(h, k) => this.connect(*h, *k, None, window, cx),
            crate::views::lists::HistoryEvent::Terminate(sid) => {
                let id = this.tabs.iter().find(|t| match &t.kind {
                    TabKind::Terminal(v) => v.read(cx).session_ids(cx).contains(sid),
                    TabKind::Desktop(v) => v.read(cx).session_id() == Some(*sid),
                    TabKind::Sftp(v) => v.read(cx).session_ids().contains(sid),
                    TabKind::Code(_) => false,
                });
                ui::notify_ok(window, cx, "Sesi dihentikan");
                match id.map(|t| t.id) {
                    Some(id) => this.close_tab(id, window, cx),
                    None => {
                        // Not open any more (the app closed while it ran): mark it ended.
                        let sid = *sid;
                        state::vault(cx).note(|d| or_vault::session_ended(d, sid, false, "dihentikan", 0, 0));
                        state::changed(cx);
                    }
                }
            }
        })
        .detach();
        cx.subscribe_in(&pages.snippets, window, |this, _, crate::views::snippets::RunOn(hosts, script), window, cx| {
            for h in hosts {
                this.connect_with(*h, SessionKind::Ssh, None, Some(script.clone()), window, cx);
            }
        })
        .detach();
        let me = cx.entity().downgrade();
        let ai_panel = cx.new(|cx| AiPanel::new(me.clone(), window, cx));
        let hub = ai::hub(cx);
        hub.update(cx, |h, _| h.attach(window.window_handle(), me));
        cx.observe(&hub, |_, _, cx| cx.notify()).detach();
        // Shortcuts work right away (the unlock screen's input is gone).
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // A dialog or form that had the focus went away: back to the active
        // tab, or the workspace (so its shortcuts keep working).
        cx.on_focus_lost(window, |this: &mut Self, window, cx| {
            this.focus.focus(window, cx);
            this.focus_active(window, cx);
        })
        .detach();
        Workspace {
            page: Page::Hosts,
            focus,
            hosts,
            pages,
            tabs: Vec::new(),
            active: None,
            next_tab: 0,
            split: Vec::new(),
            split_vertical: false,
            ai_panel,
            palette: None,
            plus_bounds: Default::default(),
            picker_closed: None,
            code_sessions: Vec::new(),
            login: None,
            pending_credential: None,
            tab_scroll: ScrollHandle::new(),
            no_tip: None,
            drawer: false,
            sheet: false,
        }
    }

    pub fn open_page(&mut self, p: Page, cx: &mut Context<Self>) {
        self.page = p;
        self.active = None;
        self.drawer = false;
        cx.notify();
    }

    fn toggle_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        ai::hub(cx).update(cx, |h, cx| h.toggle(cx));
        if ai::hub(cx).read(cx).open {
            let panel = self.ai_panel.clone();
            panel.update(cx, |p, cx| p.focus(window, cx));
        } else {
            self.focus_active(window, cx);
        }
    }

    /// The active terminal's host and what it shows (for the assistant).
    pub fn active_terminal(&self, cx: &App) -> Option<(String, String)> {
        let id = self.active?;
        match &self.tabs.iter().find(|t| t.id == id)?.kind {
            TabKind::Terminal(t) => {
                let t = t.read(cx).active_pane().read(cx);
                Some((t.target.host_name.clone(), t.context_text()))
            }
            _ => None,
        }
    }

    /// "Kirim ke terminal" of an answer's code block: pasted into the active
    /// tab's terminal (false without one).
    pub fn send_to_terminal(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(TabKind::Terminal(t)) = self.active.and_then(|id| self.tabs.iter().find(|t| t.id == id)).map(|t| &t.kind) else { return false };
        let pane = t.read(cx).active_pane().clone();
        let text = text.trim_end_matches('\n').to_string();
        pane.update(cx, |p, cx| p.paste_string(text, window, cx));
        let f = pane.read(cx).focus_handle(cx);
        f.focus(window, cx);
        true
    }

    /// The desktop an AI uses on a host (opened in its own tab the first
    /// time, once the user allowed it).
    pub fn ai_desktop(&mut self, caller: &Caller, host: Id, kind: SessionKind, window: &mut Window, cx: &mut Context<Self>) -> Result<Entity<DesktopView>, String> {
        for t in &self.tabs {
            if let TabKind::Desktop(v) = &t.kind {
                let r = v.read(cx);
                if r.target.host_id == host && r.kind() == kind && r.ai.as_ref().is_some_and(|a| a.session == caller.session) {
                    if matches!(r.status, Status::Closed { .. }) {
                        v.update(cx, |v, cx| v.reconnect(window, cx));
                    }
                    return Ok(v.clone());
                }
            }
        }
        let vault = state::vault(cx);
        let req = SessionRequest { host_id: host, kind, credential_id: None, typed: None };
        let (grant, name) = vault
            .read(|d| (or_vault::grant::grant(d, &req), d.host(host).map(|h| h.name.clone()).unwrap_or_default()))
            .map_err(|e| e.to_string())?;
        let grant = grant.map_err(|e| match e {
            VaultError::CredentialsRequired => "host ini belum punya login tersimpan; buka sekali di OpenRemote dan simpan login-nya".to_string(),
            e => e.to_string(),
        })?;
        let current = self.active;
        let target = DesktopTarget { host_id: host, host_name: name, grant };
        let view = cx.new(|cx| {
            let mut v = DesktopView::new(target, window, cx);
            v.ai = Some(crate::desktop::AiControl { agent: caller.agent.clone(), session: caller.session.clone(), action: String::new(), cursor: None });
            v
        });
        cx.subscribe_in(&view, window, move |this, v, ev: &DesktopViewEvent, window, cx| {
            match ev {
                DesktopViewEvent::AiReleased { session } => ai::hub(cx).update(cx, |h, _| h.revoke_desktop(session, host)),
                DesktopViewEvent::AiClose | DesktopViewEvent::Close => this.close_desktop(v.entity_id(), window, cx),
                _ => {}
            }
            cx.notify();
        })
        .detach();
        self.add_tab(TabKind::Desktop(view.clone()), cx);
        // Keep the user where they are when they work in another tab.
        if current.is_some() && !matches!(current.and_then(|a| self.tabs.iter().find(|t| t.id == a)).map(|t| &t.kind), Some(TabKind::Desktop(_))) {
            self.active = current;
        }
        Ok(view)
    }

    /// Closes the AI's desktops of a session (of one host, or all).
    pub fn close_ai_desktops(&mut self, session: &str, host: Option<Id>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ids: Vec<usize> = self
            .tabs
            .iter()
            .filter(|t| match &t.kind {
                TabKind::Desktop(v) => {
                    let v = v.read(cx);
                    v.ai.as_ref().is_some_and(|a| a.session == session) && host.is_none_or(|h| h == v.target.host_id)
                }
                _ => false,
            })
            .map(|t| t.id)
            .collect();
        for id in &ids {
            self.close_tab(*id, window, cx);
        }
        !ids.is_empty()
    }

    /// Opens a session on a host. Without a stored login it asks for one
    /// (and keeps it when asked to, once the connection works).
    pub fn connect(&mut self, host: Id, kind: SessionKind, typed: Option<(TypedLogin, bool)>, window: &mut Window, cx: &mut Context<Self>) {
        self.connect_with(host, kind, typed, None, window, cx)
    }

    /// Opens a session; `run` replaces the host's startup snippet.
    pub fn connect_with(&mut self, host: Id, kind: SessionKind, typed: Option<(TypedLogin, bool)>, run: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let req = SessionRequest { host_id: host, kind, credential_id: self.pending_credential.take(), typed: typed.as_ref().map(|(t, _)| t.clone()) };
        let res = state::vault(cx).read(|d| {
            let g = or_vault::grant::grant(d, &req);
            let h = d.host(host).cloned();
            let startup = h.as_ref().and_then(|h| h.protocol(Protocol::Ssh)).and_then(|p| p.options.startup_snippet_id).and_then(|s| d.snippet(s)).map(|s| s.script.clone());
            (g, h, startup)
        });
        let (grant, host_rec, startup) = match res {
            Ok(r) => r,
            Err(e) => return ui::notify_error(window, cx, e),
        };
        let startup = run.or(startup);
        let Some(h) = host_rec else { return ui::notify_error(window, cx, "Host ini tidak lagi tersedia") };
        let grant = match grant {
            Ok(g) => g,
            Err(VaultError::CredentialsRequired) => return self.ask_login(host, kind, &h, window, cx),
            Err(e) => return ui::notify_error(window, cx, e),
        };
        let save = typed.filter(|(_, save)| *save).map(|(t, _)| t);
        match kind {
            SessionKind::Ssh => {
                let target = Target { host_id: host, host_name: h.name.clone(), grant, startup };
                let term = cx.new(|cx| TerminalView::new(target, window, cx));
                cx.subscribe(&term, move |_, _, ev: &TerminalEvent, cx| {
                    if let (TerminalEvent::Ready, Some(t)) = (ev, save.as_ref()) {
                        save_login(host, Protocol::Ssh, t, cx);
                    }
                    cx.notify();
                })
                .detach();
                let tab = cx.new(|cx| TerminalTab::new(term, window, cx));
                self.watch_terminal_tab(&tab, window, cx);
                self.add_tab(TabKind::Terminal(tab), cx);
            }
            SessionKind::Sftp => {
                let view = cx.new(|cx| SftpView::new(host, h.name.clone(), grant, window, cx));
                cx.subscribe(&view, move |_, _, ev: &SftpEvent, cx| {
                    if let (SftpEvent::Ready, Some(t)) = (ev, save.as_ref()) {
                        save_login(host, Protocol::Ssh, t, cx);
                    }
                })
                .detach();
                cx.subscribe_in(&view, window, |this, _, ev: &crate::views::sftp::OpenFolder, window, cx| {
                    this.open_code(ev.host_id, ev.path.clone(), ev.file.clone(), window, cx)
                })
                .detach();
                self.add_tab(TabKind::Sftp(view), cx);
            }
            SessionKind::Rdp | SessionKind::Vnc => {
                let proto = kind.host_protocol();
                let target = DesktopTarget { host_id: host, host_name: h.name.clone(), grant };
                let view = cx.new(|cx| DesktopView::new(target, window, cx));
                cx.subscribe_in(&view, window, move |this, v, ev: &DesktopViewEvent, window, cx| {
                    match ev {
                        DesktopViewEvent::Ready => {
                            if let Some(t) = save.as_ref() {
                                save_login(host, proto, t, cx);
                            }
                        }
                        DesktopViewEvent::Close => this.close_desktop(v.entity_id(), window, cx),
                        _ => {}
                    }
                    cx.notify();
                })
                .detach();
                self.add_tab(TabKind::Desktop(view), cx);
            }
        }
    }

    fn show_hosts(&mut self, quick: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Hosts;
        self.active = None;
        self.hosts.update(cx, |h, cx| if quick { h.focus_quick(window, cx) } else { h.focus_search(window, cx) });
        cx.notify();
    }

    /// The + of the tab strip (Ctrl+Shift+T): pick a host to open, in a
    /// popover under the +.
    fn open_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::palette::Mode;
        if self.palette.as_ref().is_some_and(|p| matches!(p.read(cx).mode, Mode::Picker(_))) {
            return self.close_palette(window, cx);
        }
        // The click on + that closed it (outside the popover) does not
        // open it again.
        if self.picker_closed.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300)) {
            return;
        }
        let at = self.plus_bounds.get().map_or(point(px(8.), px(48.)), |b| point(b.left(), b.bottom() + px(4.)));
        self.show_palette(Mode::Picker(at), window, cx);
    }

    /// The command palette (Ctrl+K).
    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.as_ref().is_some_and(|p| p.read(cx).mode == crate::views::palette::Mode::Palette) {
            return self.close_palette(window, cx);
        }
        self.show_palette(crate::views::palette::Mode::Palette, window, cx);
    }

    fn show_palette(&mut self, mode: crate::views::palette::Mode, window: &mut Window, cx: &mut Context<Self>) {
        use crate::views::palette::{Dismiss, Palette};
        let me = cx.entity().downgrade();
        let p = cx.new(|cx| Palette::new(mode, me, window, cx));
        cx.subscribe_in(&p, window, |this, _, _: &Dismiss, window, cx| this.close_palette(window, cx)).detach();
        self.palette = Some(p);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.palette.take() {
            if matches!(p.read(cx).mode, crate::views::palette::Mode::Picker(_)) {
                self.picker_closed = Some(std::time::Instant::now());
            }
            self.focus.focus(window, cx);
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// Host baru (the host type picker of the hosts page).
    pub(crate) fn new_host(&mut self, cx: &mut Context<Self>) {
        self.open_page(Page::Hosts, cx);
        self.hosts.update(cx, |h, cx| h.new_host(cx));
    }

    pub(crate) fn new_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(Page::Keychain, cx);
        self.pages.keychain.update(cx, |k, cx| k.new_key(window, cx));
    }

    pub(crate) fn new_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(Page::Snippets, cx);
        self.pages.snippets.update(cx, |s, cx| s.new_snippet(window, cx));
    }

    /// The quick connect dialog, filled with what was typed.
    pub(crate) fn open_quick(&mut self, address: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_page(Page::Hosts, cx);
        self.hosts.update(cx, |h, cx| h.open_quick(address, window, cx));
    }

    pub(crate) fn quick_connect(&mut self, t: crate::quick::Target, window: &mut Window, cx: &mut Context<Self>) {
        self.hosts.update(cx, |h, cx| h.quick_connect(t, window, cx));
    }

    pub(crate) fn show_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !ai::hub(cx).read(cx).open {
            self.toggle_assistant(window, cx);
        }
    }

    /// Opens the home folder of a host in the code editor (its own SFTP
    /// session).
    pub(crate) fn open_code(&mut self, host: Id, root: String, file: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        use or_vault::model::{SessionRecord, SessionStatus};
        // A tab already showing that folder is reused.
        let open = self.tabs.iter().find_map(|t| match &t.kind {
            TabKind::Code(c) if c.read(cx).host_id == Some(host) && c.read(cx).requested_root == root => Some((t.id, c.clone())),
            _ => None,
        });
        if let Some((id, code)) = open {
            self.active = Some(id);
            if let Some(f) = file {
                code.update(cx, |c, cx| c.open_file(f, window, cx));
            }
            return cx.notify();
        }
        let req = SessionRequest { host_id: host, kind: SessionKind::Sftp, credential_id: None, typed: None };
        let res = state::vault(cx).read(|d| (or_vault::grant::grant(d, &req), d.host(host).cloned()));
        let (grant, h) = match res {
            Ok((g, Some(h))) => (g, h),
            Ok((_, None)) => return ui::notify_error(window, cx, "Host ini tidak lagi tersedia di vault Anda"),
            Err(e) => return ui::notify_error(window, cx, e),
        };
        let mut grant = match grant {
            Ok(g) => g,
            // Needs a login: the SFTP tab asks for it.
            Err(VaultError::CredentialsRequired) => return self.connect(host, SessionKind::Sftp, None, window, cx),
            Err(e) => return ui::notify_error(window, cx, e),
        };
        grant.session_id = Id::new_v4();
        let session = grant.session_id;
        state::vault(cx).note(|d| {
            or_vault::session_started(d, SessionRecord {
                id: session,
                host_id: Some(host),
                host_name: h.name.clone(),
                host_address: grant.endpoint.address.clone(),
                protocol: "sftp".into(),
                purpose: "terminal".into(),
                status: SessionStatus::Active,
                close_reason: String::new(),
                bytes_in: 0,
                bytes_out: 0,
                started_at: chrono::Utc::now(),
                ended_at: None,
            })
        });
        let ctx = state::remote_context(cx);
        let log = or_remote::ConnLog::new(|_| {});
        let rx = or_remote::spawn(async move { or_remote::sftp::Sftp::open(&grant, &ctx, &log).await.map_err(|e| format!("{e:#}")) });
        let name = h.name.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            this.update_in(cx, |this, window, cx| match res {
                Ok(s) => {
                    let dir = if root.is_empty() { s.home.clone() } else { root.clone() };
                    let code = cx.new(|cx| crate::views::code::CodeView::new(name, std::sync::Arc::new(s), dir, window, cx));
                    code.update(cx, |c, cx| {
                        c.host_id = Some(host);
                        c.requested_root = root.clone();
                        if let Some(f) = file.clone() {
                            c.open_file(f, window, cx);
                        }
                    });
                    cx.subscribe(&code, |_, _, _: &crate::views::code::CodeEvent, cx| cx.notify()).detach();
                    this.code_sessions.push((code.entity_id(), session));
                    this.add_tab(TabKind::Code(code), cx);
                }
                Err(e) => {
                    state::vault(cx).note(|d| or_vault::session_ended(d, session, true, &e, 0, 0));
                    ui::notify_error(window, cx, e);
                }
            })
            .ok();
        })
        .detach();
    }

    /// "Ganti login": asks for another login and reconnects the pane with it.
    fn change_login(&mut self, pane: Entity<TerminalView>, window: &mut Window, cx: &mut Context<Self>) {
        let host = pane.read(cx).target.host_id;
        let Some(h) = state::read(cx, |d| d.host(host).cloned()) else { return };
        let username = pane.read(cx).target.grant.endpoint.username.clone();
        let error = pane.read(cx).failure_text();
        let p = pane.downgrade();
        let on_submit = move |s: Submitted, window: &mut Window, cx: &mut App| {
            let (typed, cred) = match s.credential {
                Some(id) => (None, Some(id)),
                None => (Some(TypedLogin { username: s.username.clone(), password: s.password.clone() }), None),
            };
            if s.save {
                let _ = state::update(cx, |d| match (cred, &typed) {
                    (Some(id), _) => {
                        if let Some(p) = d.hosts.iter_mut().find(|x| x.id == host).and_then(|x| x.protocols.iter_mut().find(|p| p.protocol == Protocol::Ssh)) {
                            p.credential_id = Some(id);
                        }
                        Ok(())
                    }
                    (None, Some(t)) => or_vault::save_login(d, host, Protocol::Ssh, AuthInput::Inline(LoginInput { kind: CredentialKind::Password, username: t.username.clone(), secret: t.password.clone(), ..Default::default() })),
                    _ => Ok(()),
                });
            }
            let req = SessionRequest { host_id: host, kind: SessionKind::Ssh, credential_id: cred, typed };
            match state::vault(cx).read(|d| or_vault::grant::grant(d, &req)) {
                Ok(Ok(g)) => {
                    let _ = p.update(cx, |t, cx| t.reconnect_with(g, cx));
                }
                Ok(Err(e)) | Err(e) => ui::notify_error(window, cx, e),
            }
        };
        let prompt = cx.new(|cx| LoginPrompt::new(&h.name, &h.address, Protocol::Ssh, "SSH", username, error, on_submit, window, cx));
        cx.subscribe(&prompt, |this, _, _: &Dismissed, cx| {
            this.login = None;
            cx.notify();
        })
        .detach();
        self.login = Some(prompt);
        cx.notify();
    }

    fn ask_login(&mut self, host: Id, kind: SessionKind, h: &or_vault::Host, window: &mut Window, cx: &mut Context<Self>) {
        let proto = kind.host_protocol();
        let username = state::read(cx, |d| h.protocol(proto).and_then(|p| p.credential_id).and_then(|c| d.credential(c)).map(|c| c.username.clone()).unwrap_or_default());
        let ws = cx.entity().downgrade();
        let on_submit = move |s: Submitted, window: &mut Window, cx: &mut App| {
            let _ = ws.update(cx, |this, cx| match s.credential {
                Some(cred) => {
                    if s.save {
                        let _ = state::update(cx, |d| {
                            if let Some(p) = d.hosts.iter_mut().find(|x| x.id == host).and_then(|x| x.protocols.iter_mut().find(|p| p.protocol == proto)) {
                                p.credential_id = Some(cred);
                            }
                            Ok(())
                        });
                    } else {
                        this.pending_credential = Some(cred);
                    }
                    this.connect(host, kind, None, window, cx)
                }
                None => this.connect(host, kind, Some((TypedLogin { username: s.username, password: s.password }, s.save)), window, cx),
            });
        };
        let label = kind.label();
        let prompt = cx.new(|cx| LoginPrompt::new(&h.name, &h.address, proto, label, username, None, on_submit, window, cx));
        cx.subscribe(&prompt, |this, _, _: &Dismissed, cx| {
            this.login = None;
            cx.notify();
        })
        .detach();
        self.login = Some(prompt);
        cx.notify();
    }

    fn add_tab(&mut self, kind: TabKind, cx: &mut Context<Self>) {
        let id = self.next_tab;
        self.next_tab += 1;
        self.tabs.push(Tab { id, kind });
        self.active = Some(id);
        cx.notify();
    }

    /// Closes a tab the user asked to close: a connected session is
    /// confirmed first when the settings say so.
    fn request_close(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let connected = self.tabs.iter().find(|t| t.id == id).map(|t| match &t.kind {
            TabKind::Terminal(v) => (v.read(cx).status(cx) == Status::Ready, v.read(cx).title(cx)),
            TabKind::Desktop(v) => (v.read(cx).status == Status::Ready, v.read(cx).target.host_name.clone()),
            TabKind::Sftp(v) => (!v.read(cx).session_ids().is_empty(), v.read(cx).host_name.clone()),
            _ => (false, String::new()),
        });
        if let Some((true, title)) = connected
            && state::settings(cx).confirm_close_tab
        {
            let view = cx.entity().downgrade();
            return ui::confirm_plain(window, cx, "Tutup tab?", format!("Sesi {title} akan ditutup."), "Tutup", move |w, cx| {
                let _ = view.update(cx, |this, cx| this.close_tab(id, w, cx));
            });
        }
        self.close_tab(id, window, cx);
    }

    /// Closes the tab of a desktop view.
    fn close_desktop(&mut self, view: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Desktop(d) if d.entity_id() == view)).map(|t| t.id) {
            self.close_tab(id, window, cx);
        }
    }

    fn close_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Tab { kind: TabKind::Code(e), .. }) = self.tabs.iter().find(|t| t.id == id)
            && e.read(cx).unsaved() > 0
        {
            let n = e.read(cx).unsaved();
            let view = cx.entity().downgrade();
            return ui::confirm(window, cx, format!("{n} file belum disimpan"), "Perubahan yang belum disimpan akan hilang. Tutup tanpa menyimpan?", "Tutup tanpa menyimpan", move |w, cx| {
                let _ = view.update(cx, |this, cx| this.drop_tab(id, w, cx));
            });
        }
        self.drop_tab(id, window, cx);
    }

    /// Closes a tab without asking.
    fn drop_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|t| t.id == id) else { return };
        let tab = self.tabs.remove(ix);
        if let TabKind::Desktop(d) = &tab.kind
            && let Some(a) = d.read(cx).ai.as_ref()
        {
            let (session, host) = (a.session.clone(), d.read(cx).target.host_id);
            ai::hub(cx).update(cx, |h, _| h.revoke_desktop(&session, host));
        }
        self.split.retain(|x| *x != id);
        if self.split.len() < 2 {
            self.split.clear();
        }
        match tab.kind {
            TabKind::Terminal(t) => t.update(cx, |t, cx| t.close_all(cx)),
            TabKind::Sftp(s) => s.update(cx, |s, cx| s.close(cx)),
            TabKind::Desktop(d) => d.update(cx, |d, _| d.close()),
            TabKind::Code(c) => {
                let eid = c.entity_id();
                if let Some(ix) = self.code_sessions.iter().position(|(e, _)| *e == eid) {
                    let (_, session) = self.code_sessions.remove(ix);
                    state::vault(cx).note(|d| or_vault::session_ended(d, session, false, "", 0, 0));
                    state::changed(cx);
                }
            }
        }
        if self.active == Some(id) {
            self.active = self.tabs.get(ix.min(self.tabs.len().saturating_sub(1))).map(|t| t.id);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    fn focus_active(&self, window: &mut Window, cx: &mut App) {
        match self.active.and_then(|a| self.tabs.iter().find(|t| t.id == a)).map(|t| &t.kind) {
            // Touch screens: the terminal takes the focus on a tap, so the
            // on-screen keyboard opens only when asked for (MyRemote).
            Some(TabKind::Terminal(t)) if !crate::ds::touch() => {
                let f = t.read(cx).active_pane().read(cx).focus_handle(cx);
                f.focus(window, cx)
            }
            Some(TabKind::Desktop(d)) => d.read(cx).focus_handle(cx).focus(window, cx),
            _ => {}
        }
    }

    fn cycle(&mut self, dir: isize, window: &mut Window, cx: &mut Context<Self>) {
        // The vault pages count as the first position.
        let ids: Vec<Option<usize>> = std::iter::once(None).chain(self.tabs.iter().map(|t| Some(t.id))).collect();
        let cur = ids.iter().position(|i| *i == self.active).unwrap_or(0) as isize;
        let next = (cur + dir).rem_euclid(ids.len() as isize) as usize;
        self.active = ids[next];
        self.focus_active(window, cx);
        cx.notify();
    }

    // --- side by side -------------------------------------------------------------------

    /// Shows tab `id` next to the active tab (or the current split).
    fn split_with(&mut self, id: usize, vertical: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.split.is_empty() {
            match self.active.filter(|a| *a != id) {
                Some(a) => self.split = vec![a],
                None => {
                    // Nothing else shown: pair it with the previous tab.
                    let Some(other) = self.tabs.iter().rev().map(|t| t.id).find(|t| *t != id) else { return };
                    self.split = vec![other];
                }
            }
            self.split_vertical = vertical;
        }
        if !self.split.contains(&id) {
            if self.split.len() >= 4 {
                ui::notify_error(window, cx, "Paling banyak 4 tab berdampingan");
                return;
            }
            self.split.push(id);
        }
        self.active = Some(id);
        self.focus_active(window, cx);
        cx.notify();
    }

    fn unsplit(&mut self, id: usize, cx: &mut Context<Self>) {
        self.split.retain(|x| *x != id);
        if self.split.len() < 2 {
            self.split.clear();
        }
        cx.notify();
    }

    /// Splits the active terminal tab with its host (Ctrl+Shift+D).
    fn split_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TabKind::Terminal(t)) = self.active.and_then(|a| self.tabs.iter().find(|t| t.id == a)).map(|t| &t.kind) else {
            return ui::notify_error(window, cx, "Buka tab terminal dulu untuk dibelah");
        };
        let t = t.clone();
        t.update(cx, |t, cx| t.split_same(window, cx));
    }

    fn watch_terminal_tab(&mut self, tab: &Entity<TerminalTab>, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe(tab, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(tab, window, |this, tab, ev: &TerminalTabEvent, window, cx| match ev {
            TerminalTabEvent::Changed => cx.notify(),
            TerminalTabEvent::Empty => {
                if let Some(id) = this.tabs.iter().find(|t| matches!(&t.kind, TabKind::Terminal(v) if v.entity_id() == tab.entity_id())).map(|t| t.id) {
                    this.close_tab(id, window, cx);
                }
            }
            TerminalTabEvent::ChangeLogin(pane) => this.change_login(pane.clone(), window, cx),
            TerminalTabEvent::NewSnippet => {
                this.open_page(Page::Snippets, cx);
                this.pages.snippets.update(cx, |s, cx| s.new_snippet(window, cx));
            }
            TerminalTabEvent::SplitWith(host) => {
                let host = *host;
                let req = SessionRequest { host_id: host, kind: SessionKind::Ssh, credential_id: None, typed: None };
                let res = state::vault(cx).read(|d| (or_vault::grant::grant(d, &req), d.host(host).map(|h| h.name.clone()).unwrap_or_default()));
                match res {
                    Ok((Ok(grant), name)) => {
                        let target = Target { host_id: host, host_name: name, grant, startup: None };
                        let pane = cx.new(|cx| TerminalView::new(target, window, cx));
                        tab.update(cx, |t, cx| t.add_pane(pane, cx));
                    }
                    Ok((Err(VaultError::CredentialsRequired), _)) => ui::notify_error(window, cx, "Host itu belum punya login tersimpan; buka sekali dulu dan simpan login-nya"),
                    Ok((Err(e), _)) => ui::notify_error(window, cx, e),
                    Err(e) => ui::notify_error(window, cx, e),
                }
            }
        })
        .detach();
    }

    fn tab_view(&self, id: usize) -> Option<AnyElement> {
        self.tabs.iter().find(|t| t.id == id).map(|t| match &t.kind {
            TabKind::Terminal(v) => v.clone().into_any_element(),
            TabKind::Sftp(v) => v.clone().into_any_element(),
            TabKind::Desktop(v) => v.clone().into_any_element(),
            TabKind::Code(v) => v.clone().into_any_element(),
        })
    }

    /// A tab's title, icon, status and kind ("SSH", "Editor", …).
    fn tab_info(&self, id: usize, cx: &App) -> Option<(String, &'static str, Option<Status>, &'static str)> {
        let t = self.tabs.iter().find(|t| t.id == id)?;
        Some(match &t.kind {
            TabKind::Terminal(v) => {
                let v = v.read(cx);
                (v.title(cx), "square-terminal", Some(v.status(cx)), "SSH")
            }
            TabKind::Sftp(v) => (v.read(cx).host_name.clone(), "folder-open", None, "SFTP"),
            TabKind::Desktop(v) => {
                let v = v.read(cx);
                (v.target.host_name.clone(), if v.ai.is_some() { "bot" } else { "monitor" }, Some(v.status.clone()), v.kind().label())
            }
            TabKind::Code(v) => (v.read(cx).title(), "code-xml", None, "Editor"),
        })
    }

    fn render_split(&self, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
        use crate::ds::{self, tw};
        // MyRemote's tile header: the focused tile's is the lighter one.
        let header = |id: usize, cx: &mut Context<Self>| {
            let active = self.active == Some(id);
            let dk = ds::dark(cx);
            let (label, _, status, kind) = self.tab_info(id, cx).unwrap_or_default();
            let dot = match status {
                Some(Status::Connecting) => tw::AMBER400,
                Some(Status::Closed { failed: true, .. }) => tw::ROSE500,
                Some(Status::Closed { .. }) => tw::Z400,
                _ => tw::EMERALD400,
            };
            let (bg, fg) = match (active, dk) {
                (true, true) => (tw::Z600, tw::WHITE),
                (true, false) => (tw::Z700, tw::WHITE),
                (false, true) => (tw::Z900, tw::Z400),
                (false, false) => (tw::Z200, tw::Z600),
            };
            let hov = if dk || active { ds::c(tw::WHITE).opacity(0.1) } else { ds::c(tw::Z900).opacity(0.1) };
            let btn = move |bid: SharedString, icon: &str| div().id(bid).flex_none().rounded(px(4.)).p_0p5().cursor_pointer().hover(move |s| s.bg(hov)).child(ds::icon(icon).size_3p5());
            div()
                .id(SharedString::from(format!("tile-{id}")))
                .flex()
                .h_7()
                .flex_none()
                .items_center()
                .gap_1p5()
                .px_2()
                .tw_xs()
                .cursor_grab()
                .bg(ds::c(bg))
                .text_color(ds::c(fg))
                .on_drag(DraggedTab { id, label: SharedString::from(label.clone()) }, |t, _, _, cx| {
                    let l = t.label.clone();
                    cx.new(|_| DragPreview(l))
                })
                .child(ds::icon("grip-vertical").size_3p5().flex_none().opacity(0.6))
                .child(div().size_1p5().flex_none().rounded_full().bg(ds::c(dot)))
                .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(label))
                .child(div().flex_none().opacity(0.6).child(kind))
                .child(div().flex_1())
                .child(btn(SharedString::from(format!("tile-solo-{id}")), "app-window").tooltip(|w, cx| Tooltip::new("Tampilkan sendiri").build(w, cx)).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.unsplit(id, cx)
                })))
                .child(btn(SharedString::from(format!("tile-close-{id}")), "x").tooltip(|w, cx| Tooltip::new("Tutup tab").build(w, cx)).on_click(cx.listener(move |this, _, w, cx| {
                    cx.stop_propagation();
                    this.request_close(id, w, cx)
                })))
        };
        let pane = |id: usize, cx: &mut Context<Self>| {
            let head = header(id, cx);
            div()
                .size_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .bg(ds::page_bg(cx))
                .capture_any_mouse_down(cx.listener(move |this, _, w, cx| {
                    if this.active != Some(id) {
                        this.active = Some(id);
                        this.focus_active(w, cx);
                        cx.notify();
                    }
                }))
                .child(head)
                .child(div().flex_1().min_h_0().children(self.tab_view(id)))
        };
        let panes: Vec<Div> = self.split.iter().map(|id| pane(*id, cx)).collect();
        if panes.len() == 4 {
            let mut it = panes.into_iter();
            let (a, b, c, d) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
            return v_resizable("split-grid")
                .child(resizable_panel().child(h_resizable("split-row-1").child(resizable_panel().child(a)).child(resizable_panel().child(b))))
                .child(resizable_panel().child(h_resizable("split-row-2").child(resizable_panel().child(c)).child(resizable_panel().child(d))))
                .into_any_element();
        }
        let key = SharedString::from(format!("split-{}-{}", self.split.len(), self.split_vertical));
        let group = if self.split_vertical { v_resizable(key) } else { h_resizable(key) };
        group.children(panes.into_iter().map(|p| resizable_panel().child(p))).into_any_element()
    }

    /// Drop zones on the right and bottom while a tab is dragged.
    fn render_drop_zones(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let zone = |id: &'static str, vertical: bool, cx: &mut Context<Self>| {
            let hl = theme.primary.opacity(0.25);
            div()
                .id(id)
                .absolute()
                .when(vertical, |d| d.left_0().right_0().bottom_0().h(relative(0.3)))
                .when(!vertical, |d| d.top_0().bottom_0().right_0().w(relative(0.3)))
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(hl))
                .on_drop(cx.listener(move |this, t: &DraggedTab, w, cx| this.split_with(t.id, vertical, w, cx)))
                .child(
                    div().size_full().flex().items_center().justify_center().tw_sm().text_color(theme.muted_foreground).child(if vertical { "Lepas untuk menampilkan di bawah" } else { "Lepas untuk menampilkan di kanan" }),
                )
        };
        div().absolute().inset_0().child(zone("drop-right", false, cx)).child(zone("drop-bottom", true, cx))
    }

    /// The sidebar; `drawer`: over the page on phones (w-72, max 85% wide).
    fn render_sidebar(&self, drawer: bool, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::ds::{self, tw};
        let on_pages = self.active.is_none();
        let vault = state::vault(cx);
        let file = vault.path().file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let dk = ds::dark(cx);
        div()
            .when(!drawer, |d| d.w(px(240.)).bg(if dk { ds::c(tw::Z900).opacity(0.7) } else { ds::c(tw::Z100).opacity(0.8) }))
            .when(drawer, |d| d.w(px(288f32.min(ds::view_width() * 0.85))).bg(ds::pick(cx, tw::Z900, tw::Z100)).shadow_2xl().occlude())
            .h_full()
            .flex_none()
            .v_flex()
            .border_r_1()
            .border_color(ds::border(cx))
            // The vault this app keeps (MyRemote's vault switcher; offline there is one).
            .child(
                div().p_2().child(
                    div()
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(8.))
                        .px_2()
                        .py_2()
                        .child(div().flex().size_8().flex_none().items_center().justify_center().rounded(px(8.)).bg(ds::pick(cx, tw::Z100, tw::Z900)).text_color(ds::pick(cx, tw::Z900, tw::WHITE)).child(ds::icon("layers").size_4()))
                        .child(
                            div().min_w_0().flex_1().child(div().truncate().tw_sm().font_weight(FontWeight::SEMIBOLD).text_color(ds::text(cx)).child("Vault lokal")),
                        ),
                ),
            )
            .child(div().id("nav").v_flex().gap_0p5().px_2().pb_2().flex_1().min_h_0().overflow_y_scroll().children(Page::ALL.into_iter().filter(|p| *p != Page::Settings).map(|p| {
                ds::nav_item(SharedString::from(format!("nav-{}", p.label())), p.icon(), p.label(), on_pages && self.page == p, cx).on_click(cx.listener(move |this, _, _, cx| this.open_page(p, cx)))
            })))
            .child(
                div()
                    .v_flex()
                    .gap_0p5()
                    .border_t_1()
                    .border_color(ds::border(cx))
                    .p_2()
                    .child(ds::nav_item("nav-settings", "settings", "Pengaturan", on_pages && self.page == Page::Settings, cx).on_click(cx.listener(|this, _, _, cx| this.open_page(Page::Settings, cx))))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded(px(8.))
                            .px_2p5()
                            .py_2()
                            .child(div().flex().size_7().flex_none().items_center().justify_center().rounded_full().bg(ds::pick(cx, tw::Z700, tw::Z300)).text_color(ds::pick(cx, tw::Z200, tw::Z700)).child(ds::icon("hard-drive").size_3p5()))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(div().truncate().tw_sm().font_weight(FontWeight::MEDIUM).text_color(ds::text(cx)).child("Vault terbuka"))
                                    .child(div().truncate().tw_xs().text_color(ds::c(tw::Z500)).child(file)),
                            )
                            .child(ds::icon_btn("lock", "lock", cx).tooltip(|w, cx| Tooltip::new("Kunci vault").build(w, cx)).on_click(cx.listener(|this, _, _, cx| this.lock(cx)))),
                    ),
            )
    }

    pub(crate) fn lock(&mut self, cx: &mut Context<Self>) {
        for t in self.tabs.drain(..) {
            match t.kind {
                TabKind::Terminal(t) => t.update(cx, |t, cx| t.close_all(cx)),
                TabKind::Sftp(s) => s.update(cx, |s, cx| s.close(cx)),
                TabKind::Desktop(d) => d.update(cx, |d, _| d.close()),
                TabKind::Code(_) => {}
            }
        }
        self.pages.stop_all(cx);
        ai::hub(cx).update(cx, |h, cx| h.on_lock(cx));
        cx.emit(Locked);
    }

    /// MyRemote's tab strip: the Vault tab, the sessions, + for a new tab,
    /// and the assistant on the right.
    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::ds::{self, tw};
        let dk = ds::dark(cx);
        let active_bg = ds::pick(cx, tw::Z950, tw::WHITE);
        let hover_bg = if dk { ds::c(tw::Z800) } else { ds::c(tw::WHITE).opacity(0.6) };
        let tab_base = |id: SharedString, active: bool, side: bool| {
            div()
                .id(id)
                .flex()
                .h_8()
                .items_center()
                .gap_2()
                .rounded_t(px(8.))
                .px_3()
                .tw_sm()
                .cursor_pointer()
                .map(|d| {
                    if active {
                        d.bg(active_bg).text_color(ds::pick(cx, tw::Z100, tw::Z900)).shadow_sm()
                    } else if side {
                        d.bg(if dk { ds::c(tw::Z950).opacity(0.6) } else { ds::c(tw::WHITE).opacity(0.7) }).text_color(ds::pick(cx, tw::Z200, tw::Z800))
                    } else {
                        d.text_color(ds::pick(cx, tw::Z400, tw::Z600)).hover(move |s| s.bg(hover_bg))
                    }
                })
        };
        let vault_tab = tab_base("tab-vault".into(), self.active.is_none(), false).flex_none().child(ds::icon("layout-grid").size_4()).child("Vault").on_click(cx.listener(|this, _, _, cx| {
            this.active = None;
            cx.notify();
        }));
        let mut tabs = Vec::new();
        let overflow = self.tab_scroll.max_offset().x > px(0.);
        let mut all_tabs: Vec<(usize, String, &'static str, String)> = Vec::new();
        let active_title: Option<String> = self.active.and_then(|a| self.tabs.iter().find(|t| t.id == a)).map(|t| match &t.kind {
            TabKind::Terminal(v) => v.read(cx).title(cx),
            TabKind::Sftp(v) => v.read(cx).host_name.clone(),
            TabKind::Desktop(v) => v.read(cx).target.host_name.clone(),
            TabKind::Code(v) => v.read(cx).title(),
        });
        for t in &self.tabs {
            let panes = match &t.kind {
                TabKind::Terminal(v) => v.read(cx).panes.len(),
                _ => 1,
            };
            let (label, icon, status, kind) = match &t.kind {
                TabKind::Terminal(v) => {
                    let v = v.read(cx);
                    (v.title(cx), "square-terminal", Some(v.status(cx)), "SSH")
                }
                TabKind::Sftp(v) => (v.read(cx).host_name.clone(), "folder-open", None, "SFTP"),
                TabKind::Desktop(v) => {
                    let v = v.read(cx);
                    (v.target.host_name.clone(), if v.ai.is_some() { "bot" } else { "monitor" }, Some(v.status.clone()), v.kind().label())
                }
                TabKind::Code(v) => {
                    let v = v.read(cx);
                    (v.title(), "code-xml", None, "Editor")
                }
            };
            let dot = match status {
                Some(Status::Connecting) => ds::c(tw::AMBER400),
                Some(Status::Closed { failed: true, .. }) => ds::c(tw::ROSE500),
                Some(Status::Closed { .. }) => ds::c(tw::Z400),
                _ => ds::c(tw::EMERALD500),
            };
            let id = t.id;
            let active = self.active == Some(id);
            all_tabs.push((id, label.clone(), icon, if active { format!("{kind}, aktif") } else { kind.to_string() }));
            let side = !active && self.split.contains(&id);
            let in_split = self.split.contains(&id);
            let active_title = active_title.clone();
            let drag_label = SharedString::from(label.clone());
            let view = cx.entity().downgrade();
            tabs.push(
                // MyRemote's tabs are size containers (@container), so they
                // stay at their min-w-34 and the kind label, shown only from
                // 11rem up, never shows; the tooltip names it.
                tab_base(SharedString::from(format!("tab-{id}")), active, side)
                    .w(px(136.))
                    .flex_none()
                    .child(div().size_2().flex_none().rounded_full().bg(dot))
                    .child(ds::icon(icon).size_4().flex_none().text_color(ds::c(tw::Z400)))
                    .child(div().min_w_0().truncate().child(label))
                    .when(self.split.contains(&id), |d| d.child(ds::icon("layout-panel-left").size_3p5().flex_none().text_color(ds::c(tw::Z400))))
                    .when(panes > 1, |d| d.child(div().flex_none().rounded(px(4.)).bg(ds::pick(cx, tw::Z700, tw::Z200)).px_1().text_size(px(10.)).text_color(ds::pick(cx, tw::Z300, tw::Z600)).child(panes.to_string())))
                    .child(
                        div()
                            .id(SharedString::from(format!("close-{id}")))
                            .ml_auto()
                            .flex_none()
                            .rounded(px(6.))
                            .p(px(if ds::touch() { 6. } else { 2. }))
                            .text_color(ds::c(tw::Z400))
                            .hover(|s| s.bg(ds::pick(cx, tw::Z700, tw::Z200)).text_color(ds::pick(cx, tw::Z100, tw::Z900)))
                            .child(ds::icon("x").size_3p5())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.request_close(id, w, cx)
                            })),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.active = Some(id);
                        this.focus_active(w, cx);
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, w, cx| this.request_close(id, w, cx)))
                    // The title, as MyRemote's tab shows on hover; not while
                    // its right-click menu is open.
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                        this.no_tip = Some(id);
                        cx.notify();
                    }))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if !*hovered && this.no_tip == Some(id) {
                            this.no_tip = None;
                            cx.notify();
                        }
                    }))
                    .when(self.no_tip != Some(id), |d| {
                        let t = format!("{} ({kind})", drag_label);
                        d.tooltip(move |w, cx| Tooltip::new(t.clone()).build(w, cx))
                    })
                    // Touch screens: a finger on a tab scrolls the strip, it does not drag.
                    .when(!ds::touch(), |d| {
                        d.on_drag(DraggedTab { id, label: drag_label.clone() }, |t, _, _, cx| {
                            let l = t.label.clone();
                            cx.new(|_| DragPreview(l))
                        })
                    })
                    .drag_over::<DraggedTab>({
                        let c = ds::c(tw::Z500).opacity(0.3);
                        move |s, _, _, _| s.bg(c)
                    })
                    .on_drop(cx.listener(move |this, t: &DraggedTab, _, cx| {
                        if let (Some(from), Some(to)) = (this.tabs.iter().position(|x| x.id == t.id), this.tabs.iter().position(|x| x.id == id)) {
                            let moved = this.tabs.remove(from);
                            this.tabs.insert(to, moved);
                            cx.notify();
                        }
                    }))
                    .context_menu(move |menu, _, _| {
                        let (v1, v2, v3, v4, v5, v6) = (view.clone(), view.clone(), view.clone(), view.clone(), view.clone(), view.clone());
                        let mut menu = menu.min_w(px(192.));
                        if let Some(shown) = active_title.clone().filter(|_| !active && !side) {
                            menu = menu
                                .item(ds::menu_item("panel-right", format!("Tampilkan di kanan {shown}")).on_click(move |_, w, cx| {
                                    let _ = v1.update(cx, |this, cx| this.split_with(id, false, w, cx));
                                }))
                                .item(ds::menu_item("panel-bottom", format!("Tampilkan di bawah {shown}")).on_click(move |_, w, cx| {
                                    let _ = v2.update(cx, |this, cx| this.split_with(id, true, w, cx));
                                }));
                        }
                        if in_split {
                            menu = menu.item(ds::menu_item("app-window", "Tampilkan sendiri").on_click(move |_, _, cx| {
                                let _ = v3.update(cx, |this, cx| this.unsplit(id, cx));
                            }));
                        }
                        if (active_title.is_some() && !active && !side) || in_split {
                            menu = menu.separator();
                        }
                        menu.item(ds::menu_text("Tutup", false).on_click(move |_, w, cx| {
                                let _ = v4.update(cx, |this, cx| this.request_close(id, w, cx));
                            }))
                            .item(ds::menu_text("Tutup tab lain", false).on_click(move |_, w, cx| {
                                let _ = v5.update(cx, |this, cx| {
                                    let others: Vec<usize> = this.tabs.iter().map(|t| t.id).filter(|t| *t != id).collect();
                                    for o in others {
                                        this.close_tab(o, w, cx);
                                    }
                                });
                            }))
                            .item(ds::menu_text("Tutup semua", true).on_click(move |_, w, cx| {
                                let _ = v6.update(cx, |this, cx| {
                                    let all: Vec<usize> = this.tabs.iter().map(|t| t.id).collect();
                                    for o in all {
                                        this.close_tab(o, w, cx);
                                    }
                                });
                            }))
                    })
                    .into_any_element(),
            );
        }
        let ai_open = ai::hub(cx).read(cx).open;
        let small_btn = |id: &'static str, icon: &str, on: bool| {
            let fg = ds::pick(cx, tw::Z400, tw::Z500);
            let hfg = ds::pick(cx, tw::Z100, tw::Z900);
            div()
                .id(id)
                .flex()
                .size_7()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(if on { hfg } else { fg })
                .when(on, |d| d.bg(hover_bg))
                .hover(move |s| s.bg(hover_bg).text_color(hfg))
                .child(ds::icon(icon).size_4())
        };
        div()
            .h_10()
            .flex_none()
            .flex()
            .items_end()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(ds::border(cx))
            .bg(if dk { ds::c(tw::Z900) } else { ds::c(tw::Z200).opacity(0.6) })
            .child(vault_tab)
            .child(div().id("tabs").flex().h_full().min_w_0().items_end().gap_1().overflow_x_scroll().track_scroll(&self.tab_scroll).children(tabs))
            .child({
                let cell = self.plus_bounds.clone();
                let picking = self.palette.as_ref().is_some_and(|p| matches!(p.read(cx).mode, crate::views::palette::Mode::Picker(_)));
                div()
                    .relative()
                    .flex()
                    .h_8()
                    .flex_none()
                    .items_center()
                    .when(overflow, |d| {
                        let list = all_tabs.clone();
                        let view = cx.entity().downgrade();
                        d.child(
                            Button::new("tab-list")
                                .ghost()
                                .size_7()
                                .child(ds::icon("chevron-down").size_4())
                                .tooltip(format!("Semua tab ({})", list.len()))
                                .dropdown_menu(move |mut menu, _, _| {
                                    menu = menu.min_w(px(224.)).max_h(px(400.)).scrollable(true);
                                    for (id, title, icon, hint) in list.iter().cloned() {
                                        let v = view.clone();
                                        menu = menu.item(
                                            gpui_kit::component::menu::PopupMenuItem::element(move |_, _| {
                                                div()
                                                    .flex()
                                                    .w_full()
                                                    .items_center()
                                                    .gap_2()
                                                    .px_0p5()
                                                    .py_1p5()
                                                    .child(ds::icon(icon).size_4().flex_none().opacity(0.7))
                                                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                                                    .child(div().tw_xs().text_color(ds::c(tw::Z400)).child(hint.clone()))
                                            })
                                            .on_click(move |_, w, cx| {
                                                let _ = v.update(cx, |this, cx| {
                                                    this.active = Some(id);
                                                    this.focus_active(w, cx);
                                                    cx.notify();
                                                });
                                            }),
                                        );
                                    }
                                    menu
                                }),
                        )
                    })
                    .child(small_btn("tab-new", "plus", picking).when(!picking, |d| d.tooltip(|w, cx| Tooltip::new("Tab baru (Ctrl+Shift+T)").build(w, cx))).on_click(cx.listener(|this, _, w, cx| this.open_new_tab(w, cx))))
                    .child(canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {}).absolute().left_0().top(px(2.)).size_7())
            })
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .h_8()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .pr_1()
                    .child(small_btn("ai-toggle", "bot", ai_open).tooltip(|w, cx| Tooltip::new("Asisten AI (Ctrl+Shift+L)").build(w, cx)).on_click(cx.listener(|this, _, w, cx| this.toggle_assistant(w, cx)))),
            )
    }

    /// A tab's dot: connecting amber, connected green, ended grey, failed red.
    fn status_dot(status: &Option<Status>) -> u32 {
        use crate::ds::tw;
        match status {
            Some(Status::Connecting) => tw::AMBER400,
            Some(Status::Closed { failed: true, .. }) => tw::ROSE500,
            Some(Status::Closed { .. }) => tw::Z400,
            _ => tw::EMERALD500,
        }
    }

    /// `.icon-touch`: a 44px square button for a finger.
    fn icon_touch(id: impl Into<ElementId>, icon: &'static str, cx: &App) -> Stateful<Div> {
        use crate::ds::{self, tw};
        let hover = ds::pick(cx, tw::Z800, tw::Z100);
        div()
            .id(id.into())
            .relative()
            .flex()
            .size(px(44.))
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(ds::pick(cx, tw::Z300, tw::Z600))
            .hover(move |s| s.bg(hover))
            .child(ds::icon(icon).size_5())
    }

    /// The count of open sessions on the Sesi buttons.
    fn session_badge(n: usize, cx: &App) -> Div {
        use crate::ds::{self, tw};
        div()
            .absolute()
            .rounded_full()
            .bg(ds::pick(cx, tw::Z100, tw::Z900))
            .px_1()
            .text_size(px(10.))
            .line_height(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(ds::pick(cx, tw::Z900, tw::WHITE))
            .child(n.to_string())
    }

    /// MyRemote's MobileTopBar: in place of the tab strip on phones. At home
    /// it opens the menu; in a session it goes back, switches and closes.
    fn render_mobile_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::ds::{self, tw};
        let tab = self.active.and_then(|id| self.tab_info(id, cx).map(|i| (id, i)));
        let n = self.tabs.len();
        let mut bar = div()
            .flex()
            .h_12()
            .flex_none()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(ds::border(cx))
            .bg(ds::pick(cx, tw::Z900, tw::WHITE))
            .px_1();
        bar = match &tab {
            Some(_) => bar.child(Self::icon_touch("m-back", "arrow-left", cx).tooltip(|w, cx| Tooltip::new("Kembali ke vault").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                this.active = None;
                cx.notify();
            }))),
            None => bar.child(Self::icon_touch("m-menu", "menu", cx).tooltip(|w, cx| Tooltip::new("Menu").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                this.drawer = true;
                cx.notify();
            }))),
        };
        bar = match &tab {
            Some((_, (title, _, status, kind))) => bar.child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .child(div().size_2().flex_none().rounded_full().bg(ds::c(Self::status_dot(status))))
                    .child(div().truncate().tw_sm().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                    .child(div().flex_none().tw_xs().text_color(ds::c(tw::Z500)).child(*kind)),
            ),
            None => bar.child(
                div()
                    .id("m-title")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .px_1()
                    .tw_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child(self.page.label())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active = None;
                        cx.notify();
                    })),
            ),
        };
        bar = bar
            .child(Self::icon_touch("m-ai", "bot", cx).tooltip(|w, cx| Tooltip::new("Asisten AI").build(w, cx)).on_click(cx.listener(|this, _, w, cx| this.toggle_assistant(w, cx))))
            .child(
                Self::icon_touch("m-sessions", "layers", cx)
                    .tooltip(|w, cx| Tooltip::new("Sesi").build(w, cx))
                    .when(n > 0, |d| d.child(Self::session_badge(n, cx).top(px(6.)).right_1()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sheet = true;
                        cx.notify();
                    })),
            );
        bar = match &tab {
            Some((id, _)) => {
                let id = *id;
                bar.child(Self::icon_touch("m-close", "x", cx).tooltip(|w, cx| Tooltip::new("Tutup sesi").build(w, cx)).on_click(cx.listener(move |this, _, w, cx| this.request_close(id, w, cx))))
            }
            None => {
                let cell = self.plus_bounds.clone();
                bar.child(
                    Self::icon_touch("m-new", "plus", cx)
                        .tooltip(|w, cx| Tooltip::new("Tab baru").build(w, cx))
                        .child(canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {}).absolute().inset_0())
                        .on_click(cx.listener(|this, _, w, cx| this.open_new_tab(w, cx))),
                )
            }
        };
        bar.into_any_element()
    }

    /// MyRemote's MobileNav: at home on phones, the main places at the
    /// bottom, within reach of a thumb.
    fn render_mobile_nav(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::ds::{self, tw};
        let n = self.tabs.len();
        let item = |id: &'static str, icon: &'static str, label: &'static str, on: bool, cx: &App| {
            div()
                .id(id)
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_0p5()
                .cursor_pointer()
                .text_color(if on { ds::pick(cx, tw::Z100, tw::Z900) } else { ds::pick(cx, tw::Z400, tw::Z500) })
                .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                .child(ds::icon(icon).size_5())
                .child(label)
        };
        let at = |p: Page| self.active.is_none() && self.page == p;
        div()
            .grid()
            .grid_cols(4)
            .h(px(56.))
            .flex_none()
            .border_t_1()
            .border_color(ds::border(cx))
            .bg(ds::pick(cx, tw::Z900, tw::WHITE))
            .text_size(px(11.))
            .child(item("mn-hosts", "server", "Hosts", at(Page::Hosts), cx).on_click(cx.listener(|this, _, _, cx| this.open_page(Page::Hosts, cx))))
            .child(
                item("mn-sessions", "layers", "Sesi", false, cx)
                    .when(n > 0, |d| d.child(Self::session_badge(n, cx).top(px(6.)).left(relative(0.5)).ml_2()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sheet = true;
                        cx.notify();
                    })),
            )
            .child(item("mn-snippets", "code", "Snippets", at(Page::Snippets), cx).on_click(cx.listener(|this, _, _, cx| this.open_page(Page::Snippets, cx))))
            .child(item("mn-more", "ellipsis", "Lainnya", false, cx).on_click(cx.listener(|this, _, _, cx| {
                this.drawer = true;
                cx.notify();
            })))
            .into_any_element()
    }

    /// Phones: the sidebar over the page; a tap beside it closes it.
    fn render_drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::ds::{self, tw};
        div()
            .absolute()
            .inset_0()
            .flex()
            .bg(ds::ca(tw::Z950, 0.4))
            .occlude()
            .child(self.render_sidebar(true, cx))
            .child(div().id("drawer-away").flex_1().h_full().on_click(cx.listener(|this, _, _, cx| {
                this.drawer = false;
                cx.notify();
            })))
            .into_any_element()
    }

    /// MyRemote's SessionSheet: the open sessions as a list from the bottom
    /// of the screen, in place of the tab strip.
    fn render_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::ds::{self, tw};
        let row = |id: SharedString| div().id(id).flex().min_w_0().flex_1().items_center().gap_3().px_4().py_3().tw_sm().cursor_pointer();
        let mut list = div()
            .id("sheet")
            .w_full()
            .max_h(relative(0.75))
            .overflow_y_scroll()
            .rounded_t(px(16.))
            .bg(ds::pick(cx, tw::Z900, tw::WHITE))
            .pb_2()
            .shadow_2xl()
            .child(div().mx_auto().mt_2().h_1().w_10().rounded_full().bg(ds::pick(cx, tw::Z700, tw::Z300)))
            .child(
                row("sheet-vault".into())
                    .when(self.active.is_none(), |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(ds::icon("layout-grid").size_5().text_color(ds::c(tw::Z500)))
                    .child("Vault")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active = None;
                        this.sheet = false;
                        cx.notify();
                    })),
            );
        if self.tabs.is_empty() {
            list = list.child(div().px_4().py_3().tw_sm().text_color(ds::c(tw::Z500)).child("Belum ada sesi."));
        }
        for t in &self.tabs {
            let id = t.id;
            let Some((title, icon, status, kind)) = self.tab_info(id, cx) else { continue };
            let active = self.active == Some(id);
            let hover = ds::pick(cx, tw::Z800, tw::Z100);
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        row(SharedString::from(format!("sheet-{id}")))
                            .child(div().size_2().flex_none().rounded_full().bg(ds::c(Self::status_dot(&status))))
                            .child(ds::icon(icon).size_5().flex_none().text_color(ds::c(tw::Z500)))
                            .child(div().truncate().when(active, |d| d.font_weight(FontWeight::SEMIBOLD)).child(title))
                            .child(div().tw_xs().text_color(ds::c(tw::Z500)).child(kind))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.active = Some(id);
                                this.sheet = false;
                                this.focus_active(w, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("sheet-x-{id}")))
                            .mr_2()
                            .rounded(px(8.))
                            .p_3()
                            .cursor_pointer()
                            .text_color(ds::pick(cx, tw::Z400, tw::Z500))
                            .hover(move |s| s.bg(hover))
                            .tooltip(|w, cx| Tooltip::new("Tutup sesi").build(w, cx))
                            .child(ds::icon("x").size_4())
                            .on_click(cx.listener(move |this, _, w, cx| this.request_close(id, w, cx))),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(ds::ca(tw::Z950, 0.4))
            .occlude()
            .child(div().id("sheet-away").flex_1().w_full().on_click(cx.listener(|this, _, _, cx| {
                this.sheet = false;
                cx.notify();
            })))
            .child(list)
            .into_any_element()
    }

    fn render_main(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // Phones show one session at a time.
        if !crate::ds::compact() && self.split.len() >= 2 && self.active.is_some_and(|a| self.split.contains(&a)) {
            return self.render_split(cx);
        }
        if let Some(active) = self.active
            && let Some(t) = self.tabs.iter().find(|t| t.id == active)
        {
            return match &t.kind {
                TabKind::Terminal(v) => v.clone().into_any_element(),
                TabKind::Sftp(v) => v.clone().into_any_element(),
                TabKind::Desktop(v) => v.clone().into_any_element(),
                TabKind::Code(v) => v.clone().into_any_element(),
            };
        }
        match self.page {
            Page::Hosts => self.hosts.clone().into_any_element(),
            p => self.pages.render(p),
        }
    }
}

/// Keeps a login typed when connecting, once it worked.
fn save_login(host: Id, protocol: Protocol, t: &TypedLogin, cx: &mut App) {
    let login = LoginInput { kind: CredentialKind::Password, username: t.username.clone(), secret: t.password.clone(), ..Default::default() };
    let _ = state::update(cx, |d| or_vault::save_login(d, host, protocol, AuthInput::Inline(login)));
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ai_open = ai::hub(cx).read(cx).open;
        // Shortcuts need a focused element: take the focus when nothing has it
        // (after a form or dialog closed).
        if window.focused(cx).is_none() {
            let f = self.focus.clone();
            window.defer(cx, move |w, cx| {
                if w.focused(cx).is_none() {
                    f.focus(w, cx);
                }
            });
        }
        let home = self.active.is_none();
        let compact = crate::ds::compact();
        if !compact {
            self.drawer = false;
            self.sheet = false;
        }
        let stage = if home && compact {
            div().size_full().v_flex().child(div().flex_1().min_h_0().w_full().child(self.render_main(cx))).child(self.render_mobile_nav(cx)).into_any_element()
        } else if home {
            div().size_full().flex().child(self.render_sidebar(false, cx)).child(div().flex_1().min_w_0().h_full().child(self.render_main(cx))).into_any_element()
        } else {
            self.render_main(cx)
        };
        let top = if compact { self.render_mobile_bar(cx) } else { self.render_tabs(cx).into_any_element() };
        div()
            .size_full()
            .v_flex()
            .relative()
            .bg(crate::ds::page_bg(cx))
            .text_color(crate::ds::text(cx))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &LockVault, _, cx| this.lock(cx)))
            .on_action(cx.listener(|this, _: &NextTab, w, cx| this.cycle(1, w, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, w, cx| this.cycle(-1, w, cx)))
            .on_action(cx.listener(|this, _: &ShowVault, _, cx| {
                this.active = None;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| {
                if let Some(id) = this.active {
                    this.request_close(id, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SplitTerminal, w, cx| this.split_terminal(w, cx)))
            .on_action(cx.listener(|this, _: &OpenPalette, w, cx| this.open_palette(w, cx)))
            .on_action(cx.listener(|this, _: &QuickConnect, w, cx| this.show_hosts(true, w, cx)))
            .on_action(cx.listener(|this, _: &SearchHosts, w, cx| this.open_new_tab(w, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_page(Page::Settings, cx)))
            .on_action(cx.listener(|this, _: &ToggleAssistant, w, cx| this.toggle_assistant(w, cx)))
            .child(top)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(stage)
                            .when(cx.has_active_drag() && !self.tabs.is_empty(), |d| d.child(self.render_drop_zones(cx))),
                    )
                    .when(ai_open && !compact, |d| d.child(self.ai_panel.clone())),
            )
            .when(compact && self.drawer, |d| d.child(self.render_drawer(cx)))
            .when(compact && self.sheet, |d| d.child(self.render_sheet(cx)))
            // Phones: the assistant over everything (`fixed inset-0 z-30`).
            .when(ai_open && compact, |d| d.child(div().absolute().inset_0().occlude().child(self.ai_panel.clone())))
            .children(ai::panel::render_approval(window, cx))
            .children(self.palette.clone())
            .children(self.login.clone())
    }
}
