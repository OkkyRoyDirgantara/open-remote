//! The file browser: two panes, each showing this computer or any SSH host,
//! so files go from here to a host, back, or from host to host (through
//! this app). Multi-select, drag between panes, drop files from the desktop,
//! rename, chmod, delete, new folders, and opening text files in the editor.

use crate::ds::TwText as _;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_remote::sftp::{self, Cancel, Entry, Listing, Progress, Sftp};
use or_remote::{ConnLog, LogLine};
use or_vault::grant::{SessionKind, SessionRequest};
use or_vault::{Grant, Id, Protocol, SessionRecord, SessionStatus};

use crate::{state, ui};

/// Asks the workspace to open a host's folder in the code editor (with a
/// file of it open).
pub struct OpenFolder {
    pub host_id: Id,
    pub path: String,
    pub file: Option<String>,
}

/// MyRemote's FilePane dialogs.
#[derive(Clone, Copy, PartialEq)]
enum DialogKind {
    Mkdir,
    Rename,
    Chmod,
}

struct FileDialog {
    kind: DialogKind,
    ix: usize,
    entry: Option<Entry>,
    input: Entity<InputState>,
    error: Option<String>,
}

#[derive(Clone)]
struct Transfer {
    id: usize,
    label: String,
    name: String,
    done: u64,
    total: u64,
    state: TransferState,
    cancel: Cancel,
}

#[derive(Clone, PartialEq)]
enum TransferState {
    Running,
    Done(String),
    Failed(String),
}

enum Source {
    Local,
    Connecting { host_name: String, log: Vec<LogLine> },
    Remote { host_id: Id, host_name: String, sftp: Arc<Sftp>, session: Id },
    Failed { host_id: Id, host_name: String, error: String },
}

struct Pane {
    source: Source,
    listing: Listing,
    selected: BTreeSet<String>,
    anchor: Option<usize>,
    path: Entity<InputState>,
    loading: bool,
    error: Option<String>,
    /// Delete, F2, Enter and Ctrl+A act on the pane that has it.
    focus: FocusHandle,
}

/// The name column's smallest width; narrower panes scroll sideways.
const NAME_MIN: f32 = 200.;
/// MyRemote's w-24: "drwxr-xr-x" wraps onto two lines there, as here.
const MODE_W: f32 = 96.;

/// Files dragged from one pane to the other.
#[derive(Clone)]
struct DraggedFiles {
    from: usize,
    entries: Vec<Entry>,
}

struct DragLabel(String);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div().px_2().py_1().rounded_md().bg(t.popover).border_1().border_color(t.border).tw_sm().child(self.0.clone())
    }
}

pub struct SftpView {
    pub host_name: String,
    panes: [Pane; 2],
    focused: usize,
    transfers: Vec<Transfer>,
    next_transfer: usize,
    /// Folder baru, Ganti nama or Ubah permission, while open.
    dialog: Option<FileDialog>,
    /// "Panel kiri/kanan: tampilkan": the pane and the search.
    picking: Option<(usize, Entity<InputState>)>,
    /// Phones show one pane at a time: this one (the right one at first).
    shown: usize,
}

impl EventEmitter<OpenFolder> for SftpView {}

pub enum SftpEvent {
    Ready,
}

impl EventEmitter<SftpEvent> for SftpView {}

fn home() -> String {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")).display().to_string()
}

/// Lists a local folder like an SFTP one.
fn list_local(dir: &str) -> Result<Listing, String> {
    let path = std::fs::canonicalize(if dir.is_empty() { home() } else { dir.to_string() }).map_err(|e| format!("{dir}: {e}"))?;
    let mut entries = Vec::new();
    for e in std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))? {
        let Ok(e) = e else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(lmd) = e.path().symlink_metadata() else { continue };
        let md = std::fs::metadata(e.path()).unwrap_or(lmd.clone());
        #[cfg(unix)]
        let perms = {
            use std::os::unix::fs::PermissionsExt;
            Some(md.permissions().mode())
        };
        #[cfg(not(unix))]
        let perms = None;
        entries.push(Entry {
            path: e.path().display().to_string(),
            name,
            is_dir: md.is_dir(),
            is_link: lmd.file_type().is_symlink(),
            size: md.len(),
            mtime: md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as u32),
            permissions: perms,
        });
    }
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    let parent = path.parent().map(|p| p.display().to_string());
    Ok(Listing { path: path.display().to_string(), parent, entries })
}

fn copy_local(from: &Path, to_dir: &Path) -> std::io::Result<PathBuf> {
    let name = from.file_name().ok_or_else(|| std::io::Error::other("nama file kosong"))?;
    let target = sftp::unique_path(&to_dir.join(name));
    fn rec(a: &Path, b: &Path) -> std::io::Result<()> {
        if a.is_dir() {
            std::fs::create_dir_all(b)?;
            for e in std::fs::read_dir(a)? {
                let e = e?;
                rec(&e.path(), &b.join(e.file_name()))?;
            }
            Ok(())
        } else {
            std::fs::copy(a, b).map(|_| ())
        }
    }
    rec(from, &target)?;
    Ok(target)
}

impl SftpView {
    /// The left pane shows this computer, the right one `host`.
    pub fn new(host_id: Id, host_name: String, grant: Grant, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panes = [Self::new_pane(0, window, cx), Self::new_pane(1, window, cx)];
        let mut this = SftpView { host_name: host_name.clone(), panes, focused: 1, transfers: Vec::new(), next_transfer: 0, dialog: None, picking: None, shown: 1 };
        this.open_dir(0, home(), window, cx);
        this.connect(1, host_id, host_name, grant, window, cx);
        this
    }

    fn new_pane(ix: usize, window: &mut Window, cx: &mut Context<Self>) -> Pane {
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("/"));
        cx.subscribe_in(&path, window, move |this, input, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let p = input.read(cx).value().to_string();
                this.open_dir(ix, p, window, cx);
            }
        })
        .detach();
        Pane { source: Source::Local, listing: Listing::default(), selected: BTreeSet::new(), anchor: None, path, loading: false, error: None, focus: cx.focus_handle() }
    }

    /// The history records of the open host panes.
    pub fn session_ids(&self) -> Vec<Id> {
        self.panes.iter().filter_map(|p| if let Source::Remote { session, .. } = &p.source { Some(*session) } else { None }).collect()
    }

    fn connect(&mut self, ix: usize, host_id: Id, host_name: String, grant: Grant, window: &mut Window, cx: &mut Context<Self>) {
        self.close_pane(ix, cx);
        let pane = &mut self.panes[ix];
        pane.source = Source::Connecting { host_name: host_name.clone(), log: Vec::new() };
        pane.listing = Listing::default();
        pane.selected.clear();
        let mut grant = grant;
        grant.session_id = Id::new_v4();
        let session = grant.session_id;
        state::vault(cx).note(|d| {
            or_vault::session_started(d, SessionRecord {
                id: session,
                host_id: Some(host_id),
                host_name: host_name.clone(),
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
        let (log_tx, mut log_rx) = futures::channel::mpsc::unbounded();
        let log = ConnLog::new(move |l| {
            let _ = log_tx.unbounded_send(l.clone());
        });
        let rx = or_remote::spawn(async move {
            match Sftp::open(&grant, &ctx, &log).await {
                Ok(s) => {
                    let home = s.home.clone();
                    let l = s.list(&home).await.map_err(|e| format!("{e:#}"));
                    Ok((Arc::new(s), l))
                }
                Err(e) => Err(format!("{e:#}")),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt;
            let logs = async {
                while let Some(l) = log_rx.next().await {
                    let _ = this.update(cx, |this, cx| {
                        if let Source::Connecting { log, .. } = &mut this.panes[ix].source {
                            log.push(l);
                            cx.notify();
                        }
                    });
                }
            };
            let res = match futures::future::select(Box::pin(rx), Box::pin(logs)).await {
                futures::future::Either::Left((r, _)) => r.unwrap_or_else(|_| Err("dibatalkan".into())),
                futures::future::Either::Right((_, rx)) => rx.await.unwrap_or_else(|_| Err("dibatalkan".into())),
            };
            this.update_in(cx, |this, window, cx| {
                match res {
                    Ok((s, listing)) => {
                        this.panes[ix].source = Source::Remote { host_id, host_name, sftp: s, session };
                        cx.emit(SftpEvent::Ready);
                        this.apply_listing(ix, listing, window, cx);
                    }
                    Err(e) => {
                        state::vault(cx).note(|d| or_vault::session_ended(d, session, true, &e, 0, 0));
                        this.panes[ix].source = Source::Failed { host_id, host_name, error: e };
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn close_pane(&mut self, ix: usize, cx: &mut App) {
        if let Source::Remote { sftp, session, .. } = &self.panes[ix].source {
            let s = sftp.clone();
            let id = *session;
            or_remote::runtime().spawn(async move { s.close().await });
            state::vault(cx).note(|d| or_vault::session_ended(d, id, false, "ditutup oleh pengguna", 0, 0));
        }
    }

    pub fn close(&mut self, cx: &mut App) {
        for t in &self.transfers {
            t.cancel.cancel();
        }
        self.close_pane(0, cx);
        self.close_pane(1, cx);
        self.panes[0].source = Source::Local;
        self.panes[1].source = Source::Local;
    }

    /// Switches a pane to this computer or to an SSH host.
    fn choose_source(&mut self, ix: usize, host: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        match host {
            None => {
                self.close_pane(ix, cx);
                self.panes[ix].source = Source::Local;
                self.open_dir(ix, home(), window, cx);
            }
            Some(id) => {
                if state::read(cx, |d| d.host(id).is_none()) {
                    return ui::notify_error(window, cx, "Host ini tidak lagi tersedia");
                }
                let res = state::vault(cx).read(|d| {
                    let name = d.host(id).map(|h| h.name.clone()).unwrap_or_default();
                    (name, or_vault::grant::grant(d, &SessionRequest { host_id: id, kind: SessionKind::Sftp, credential_id: None, typed: None }))
                });
                match res {
                    Ok((name, Ok(g))) => self.connect(ix, id, name, g, window, cx),
                    Ok((_, Err(e))) => ui::notify_error(window, cx, format!("{e}: simpan login SSH host ini dulu (buka terminalnya sekali, atau ubah host)")),
                    Err(e) => ui::notify_error(window, cx, e),
                }
            }
        }
    }

    fn sftp(&self, ix: usize) -> Option<Arc<Sftp>> {
        match &self.panes[ix].source {
            Source::Remote { sftp, .. } => Some(sftp.clone()),
            _ => None,
        }
    }

    fn is_local(&self, ix: usize) -> bool {
        matches!(self.panes[ix].source, Source::Local)
    }

    fn source_label(&self, ix: usize) -> String {
        match &self.panes[ix].source {
            Source::Local => "Komputer ini".into(),
            Source::Connecting { host_name, .. } | Source::Remote { host_name, .. } | Source::Failed { host_name, .. } => host_name.clone(),
        }
    }

    fn apply_listing(&mut self, ix: usize, res: Result<Listing, String>, window: &mut Window, cx: &mut Context<Self>) {
        let pane = &mut self.panes[ix];
        pane.loading = false;
        match res {
            Ok(mut l) => {
                pane.path.update(cx, |p, cx| p.set_value(l.path.clone(), window, cx));
                if !state::settings(cx).sftp_show_hidden {
                    l.entries.retain(|e| !e.name.starts_with('.'));
                }
                pane.listing = l;
                pane.error = None;
                pane.selected.clear();
                pane.anchor = None;
            }
            Err(e) => pane.error = Some(e),
        }
        cx.notify();
    }

    fn open_dir(&mut self, ix: usize, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        self.panes[ix].loading = true;
        cx.notify();
        let rx = match self.sftp(ix) {
            Some(s) => or_remote::spawn(async move { s.list(&dir).await.map_err(|e| format!("{e:#}")) }),
            None if self.is_local(ix) => or_remote::spawn(async move { list_local(&dir) }),
            None => return,
        };
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = this.update_in(cx, |this, window, cx| this.apply_listing(ix, res, window, cx));
        })
        .detach();
    }

    fn refresh(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.panes[ix].listing.path.clone();
        self.open_dir(ix, p, window, cx);
    }

    /// Runs a change in a pane, then reloads it.
    fn run(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>, remote: impl FnOnce(Arc<Sftp>) -> futures::future::BoxFuture<'static, anyhow::Result<()>> + Send + 'static, local: impl FnOnce() -> std::io::Result<()> + Send + 'static) {
        let rx = match self.sftp(ix) {
            Some(s) => or_remote::spawn(async move { remote(s).await.map_err(|e| format!("{e:#}")) }),
            None => or_remote::spawn(async move { local().map_err(|e| e.to_string()) }),
        };
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            this.update_in(cx, |this, window, cx| {
                if let Err(e) = res {
                    ui::notify_error(window, cx, e);
                }
                this.refresh(ix, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn selection(&self, ix: usize) -> Vec<Entry> {
        let p = &self.panes[ix];
        p.listing.entries.iter().filter(|e| p.selected.contains(&e.path)).cloned().collect()
    }

    // --- transfers -------------------------------------------------------------------

    fn start_transfer(
        &mut self,
        label: String,
        refresh: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
        job: impl FnOnce(sftp::OnProgress, Cancel) -> futures::future::BoxFuture<'static, anyhow::Result<String>> + Send + 'static,
    ) {
        let id = self.next_transfer;
        self.next_transfer += 1;
        let cancel = Cancel::default();
        self.transfers.push(Transfer { id, label: label.clone(), name: label, done: 0, total: 0, state: TransferState::Running, cancel: cancel.clone() });
        let (ptx, mut prx) = futures::channel::mpsc::unbounded::<Progress>();
        let on: sftp::OnProgress = Arc::new(move |p| {
            let _ = ptx.unbounded_send(p);
        });
        let rx = or_remote::spawn(async move { job(on, cancel).await.map_err(|e| format!("{e:#}")) });
        cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt;
            let progress = async {
                while let Some(p) = prx.next().await {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(t) = this.transfers.iter_mut().find(|t| t.id == id) {
                            t.name = p.name;
                            t.done = p.done;
                            t.total = p.total;
                            cx.notify();
                        }
                    });
                }
            };
            let res = match futures::future::select(Box::pin(rx), Box::pin(progress)).await {
                futures::future::Either::Left((r, _)) => r.unwrap_or_else(|_| Err("dibatalkan".into())),
                futures::future::Either::Right((_, rx)) => rx.await.unwrap_or_else(|_| Err("dibatalkan".into())),
            };
            this.update_in(cx, |this, window, cx| {
                if let Some(t) = this.transfers.iter_mut().find(|t| t.id == id) {
                    t.state = match res {
                        Ok(w) => TransferState::Done(w),
                        Err(e) => TransferState::Failed(e),
                    };
                }
                if let Some(ix) = refresh {
                    this.refresh(ix, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Copies entries from pane `from` into the folder the other pane shows.
    fn copy_across(&mut self, from: usize, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let to = 1 - from;
        let dest = self.panes[to].listing.path.clone();
        if dest.is_empty() {
            return;
        }
        let (src, dst) = (self.sftp(from), self.sftp(to));
        if (src.is_none() && !self.is_local(from)) || (dst.is_none() && !self.is_local(to)) {
            return;
        }
        for e in entries {
            let (src, dst, dest) = (src.clone(), dst.clone(), dest.clone());
            let label = format!("{} → {}", e.name, self.source_label(to));
            self.start_transfer(label, Some(to), window, cx, move |on, cancel| {
                Box::pin(async move {
                    match (src, dst) {
                        (None, Some(d)) => d.upload(Path::new(&e.path), &dest, on, cancel).await,
                        (Some(s), None) => s.download(&e.path, Path::new(&dest), on, cancel).await.map(|p| p.display().to_string()),
                        (Some(s), Some(d)) => {
                            // Host to host goes through a temporary copy here.
                            let tmp = std::env::temp_dir().join(format!("openremote-copy-{}", uuid::Uuid::new_v4()));
                            tokio::fs::create_dir_all(&tmp).await?;
                            let res = async {
                                let local = s.download(&e.path, &tmp, on.clone(), cancel.clone()).await?;
                                d.upload(&local, &dest, on, cancel).await
                            }
                            .await;
                            let _ = tokio::fs::remove_dir_all(&tmp).await;
                            res
                        }
                        (None, None) => tokio::task::spawn_blocking(move || copy_local(Path::new(&e.path), Path::new(&dest)).map(|p| p.display().to_string()))
                            .await?
                            .map_err(Into::into),
                    }
                })
            });
        }
    }

    /// Files dropped from the desktop (or picked) go into pane `ix`.
    fn put_local_files(&mut self, ix: usize, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let dest = self.panes[ix].listing.path.clone();
        let dst = self.sftp(ix);
        for p in paths {
            let (dst, dest) = (dst.clone(), dest.clone());
            let label = format!("{} → {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), self.source_label(ix));
            self.start_transfer(label, Some(ix), window, cx, move |on, cancel| {
                Box::pin(async move {
                    match dst {
                        Some(d) => d.upload(&p, &dest, on, cancel).await,
                        None => tokio::task::spawn_blocking(move || copy_local(&p, Path::new(&dest)).map(|p| p.display().to_string())).await?.map_err(Into::into),
                    }
                })
            });
        }
    }

    fn upload_dialog(&mut self, ix: usize, directories: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: !directories, directories, multiple: true, prompt: Some("Unggah".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update_in(cx, |this, window, cx| this.put_local_files(ix, paths, window, cx)).ok();
        })
        .detach();
    }

    // --- changes ----------------------------------------------------------------------

    fn delete(&mut self, ix: usize, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        if entries.is_empty() {
            return;
        }
        let view = cx.entity().downgrade();
        let n = entries.len();
        let what = if n == 1 { format!("\"{}\"", entries[0].path) } else { format!("{n} file/folder") };
        let where_ = if self.is_local(ix) { "dari komputer ini" } else { "dari host" };
        ui::confirm(window, cx, format!("Hapus {n} item?"), format!("{what} akan dihapus permanen {where_}. Folder dihapus beserta isinya."), "Hapus", move |window, cx| {
            let entries = entries.clone();
            let paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
            let local_paths = paths.clone();
            let _ = view.update(cx, |v, cx| {
                v.run(
                    ix,
                    window,
                    cx,
                    move |s| {
                        Box::pin(async move {
                            for p in paths {
                                s.remove(&p).await?;
                            }
                            Ok(())
                        })
                    },
                    move || {
                        for p in local_paths {
                            let p = Path::new(&p);
                            if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(p)? } else { std::fs::remove_file(p)? }
                        }
                        Ok(())
                    },
                )
            });
        });
    }

    /// Opens Folder baru, Ganti nama or Ubah permission (a UiModal).
    fn open_dialog(&mut self, ix: usize, kind: DialogKind, entry: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let value = match (kind, &entry) {
            (DialogKind::Rename, Some(e)) => e.name.clone(),
            (DialogKind::Chmod, Some(e)) => format!("{:03o}", e.permissions.unwrap_or(0o644) & 0o777),
            _ => String::new(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, w, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.submit_dialog(w, cx);
            }
        })
        .detach();
        // Nothing focused, as in MyRemote (its dialog does not autofocus).
        window.blur(cx);
        self.dialog = Some(FileDialog { kind, ix, entry, input, error: None });
        cx.notify();
    }

    fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.dialog.as_mut() else { return };
        let value = d.input.read(cx).value().trim().to_string();
        let error = match d.kind {
            _ if value.is_empty() => Some("Wajib diisi".to_string()),
            DialogKind::Mkdir | DialogKind::Rename if value.contains('/') => Some("Nama tidak boleh berisi /".to_string()),
            DialogKind::Chmod if u32::from_str_radix(&value, 8).map_or(true, |m| m > 0o7777) => Some("Mode harus angka oktal, mis. 755".to_string()),
            _ => None,
        };
        if error.is_some() {
            d.error = error;
            return cx.notify();
        }
        let Some(FileDialog { kind, ix, entry, .. }) = self.dialog.take() else { return };
        let dir = self.panes[ix].listing.path.clone();
        let local = self.is_local(ix);
        let join = |name: &str| if local { Path::new(&dir).join(name).display().to_string() } else { sftp::join_remote(&dir, name) };
        match kind {
            DialogKind::Mkdir => {
                let path = join(&value);
                let p2 = path.clone();
                self.run(ix, window, cx, move |s| Box::pin(async move { s.mkdir(&path).await }), move || std::fs::create_dir(p2));
            }
            DialogKind::Rename => {
                let Some(e) = entry else { return };
                let (from, to) = (e.path.clone(), join(&value));
                if from != to {
                    let (f2, t2) = (from.clone(), to.clone());
                    self.run(ix, window, cx, move |s| Box::pin(async move { s.rename(&from, &to).await }), move || std::fs::rename(f2, t2));
                }
            }
            DialogKind::Chmod => {
                let (Some(e), Ok(mode)) = (entry, u32::from_str_radix(&value, 8)) else { return };
                let (p1, p2) = (e.path.clone(), e.path.clone());
                self.run(
                    ix,
                    window,
                    cx,
                    move |s| Box::pin(async move { s.chmod(&p1, mode).await }),
                    move || {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            std::fs::set_permissions(&p2, std::fs::Permissions::from_mode(mode))
                        }
                        #[cfg(not(unix))]
                        {
                            let _ = (p2, mode);
                            Ok(())
                        }
                    },
                );
            }
        }
        cx.notify();
    }

    fn render_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::ds::{self, BtnSize, Variant};
        let d = self.dialog.as_ref()?;
        let me = cx.entity().downgrade();
        let close: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::new(move |_, cx| {
            let _ = me.update(cx, |this, cx| {
                this.dialog = None;
                cx.notify();
            });
        });
        let c2 = close.clone();
        let (title, label) = match d.kind {
            DialogKind::Mkdir => ("Folder baru", "Nama"),
            DialogKind::Rename => ("Ganti nama", "Nama"),
            DialogKind::Chmod => ("Ubah permission", "Mode (oktal)"),
        };
        let input = ds::input(&d.input).when(d.kind == DialogKind::Chmod, |i| i.font_family(ds::mono_font()));
        let body = ds::labeled(label, true, input, None, d.error.clone().map(SharedString::from), cx);
        let footer = div()
            .flex()
            .gap_2()
            .child(ds::button("dlg-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(move |_, w, cx| c2(w, cx)))
            .child(ds::button("dlg-ok", Variant::Primary, BtnSize::Md, cx).child("Simpan").on_click(cx.listener(|this, _, w, cx| this.submit_dialog(w, cx))))
            .into_any_element();
        Some(ds::modal("sftp-dialog", title, None, 384., body, Some(footer), close, window, cx).into_any_element())
    }

    /// "Panel kiri/kanan: tampilkan": this computer or a host with SFTP.
    fn open_picker(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Cari host"));
        cx.subscribe(&input, |_, _, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                cx.notify();
            }
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.picking = Some((ix, input));
        cx.notify();
    }

    fn render_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::ds::{self, c, tw};
        let (ix, input) = self.picking.as_ref()?;
        let ix = *ix;
        let q = input.read(cx).value().trim().to_lowercase();
        let mut hosts: Vec<(Id, String, String)> = state::read(cx, |d| {
            d.hosts
                .iter()
                .filter(|h| h.has(Protocol::Ssh))
                .filter(|h| q.is_empty() || h.name.to_lowercase().contains(&q) || h.address.to_lowercase().contains(&q) || h.tags.iter().any(|t| t.to_lowercase().contains(&q)))
                .map(|h| (h.id, h.name.clone(), h.address.clone()))
                .collect()
        });
        hosts.sort_by_key(|h| h.1.to_lowercase());
        let other_local = self.is_local(1 - ix);
        let me = cx.entity().downgrade();
        let close: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::new(move |_, cx| {
            let _ = me.update(cx, |this, cx| {
                this.picking = None;
                cx.notify();
            });
        });
        let hov = ds::pick(cx, tw::Z800, tw::Z100);
        let row = |id: SharedString| div().id(id).flex().w_full().items_center().gap_3().rounded_lg().px_3().py_2().tw_sm().cursor_pointer().hover(move |s| s.bg(hov));
        let local_row = row("pick-local".into())
            .child(ds::icon("monitor").size_4().text_color(c(tw::Z400)))
            .child(div().flex_1().child("Komputer ini"))
            .when(other_local, |d| d.opacity(0.4).cursor_default().child(div().tw_xs().text_color(c(tw::Z400)).child("sudah di panel lain")))
            .when(!other_local, |d| {
                d.on_click(cx.listener(move |this, _, w, cx| {
                    this.picking = None;
                    this.choose_source(ix, None, w, cx);
                }))
            });
        let empty = hosts.is_empty();
        let rows = hosts.into_iter().map(|(id, name, address)| {
            row(SharedString::from(format!("pick-{id}")))
                .child(ds::icon("server").size_4().text_color(c(tw::Z400)))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().font_family(ds::mono_font()).tw_xs().text_color(c(tw::Z500)).child(address))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.picking = None;
                    this.choose_source(ix, Some(id), w, cx);
                }))
        });
        let body = div()
            .child(
                div()
                    .relative()
                    .mb_3()
                    .child(div().absolute().top(px(10.)).left_3().child(ds::icon("search").size_4().text_color(c(tw::Z400))))
                    .child(ds::input(input).pl_9()),
            )
            .child(
                div()
                    .id("pick-list")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(local_row)
                    .children(rows)
                    .when(empty, |d| d.child(div().py_4().text_center().tw_sm().text_color(c(tw::Z500)).child("Tidak ada host dengan SFTP"))),
            );
        let title = format!("Panel {}: tampilkan", if ix == 0 { "kiri" } else { "kanan" });
        Some(ds::modal("sftp-pick", title, None, 512., body, None, close, window, cx).into_any_element())
    }

    /// Opens a host's folder in the code editor, optionally with one of
    /// its files open (MyRemote's "edit").
    fn edit(&mut self, ix: usize, dir: String, file: Option<String>, cx: &mut Context<Self>) {
        if let Source::Remote { host_id, .. } = &self.panes[ix].source {
            cx.emit(OpenFolder { host_id: *host_id, path: dir, file });
        }
    }

    /// Double click or Enter: into a folder; a host's file into the editor.
    fn open_entry(&mut self, ix: usize, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        if entry.is_dir {
            self.open_dir(ix, entry.path.clone(), window, cx);
        } else if !self.is_local(ix) {
            let dir = self.panes[ix].listing.path.clone();
            self.edit(ix, dir, Some(entry.path.clone()), cx);
        }
    }

    /// The paths of the selection, one per line.
    fn copy_paths(&self, ix: usize, cx: &mut App) {
        let paths: Vec<String> = self.selection(ix).into_iter().map(|e| e.path).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
    }

    fn on_key(&mut self, ix: usize, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let sel = self.selection(ix);
        match k.key.as_str() {
            "delete" if !k.modifiers.modified() => self.delete(ix, sel, window, cx),
            "f2" if sel.len() == 1 => self.open_dialog(ix, DialogKind::Rename, sel.into_iter().next(), window, cx),
            "enter" if sel.len() == 1 && !k.modifiers.modified() => self.open_entry(ix, &sel[0], window, cx),
            "a" if k.modifiers.control || k.modifiers.platform => {
                let p = &mut self.panes[ix];
                p.selected = p.listing.entries.iter().map(|e| e.path.clone()).collect();
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn click(&mut self, ix: usize, row: usize, entry: &Entry, ev: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = ix;
        let m = ev.modifiers();
        let pane = &mut self.panes[ix];
        if ev.click_count() >= 2 {
            return self.open_entry(ix, entry, window, cx);
        }
        // Touch screens: a tap opens a folder (no double tap).
        if crate::ds::touch() && entry.is_dir && !m.shift && !m.control && !m.platform {
            return self.open_entry(ix, entry, window, cx);
        }
        if m.shift && let Some(a) = pane.anchor {
            let (lo, hi) = (a.min(row), a.max(row));
            pane.selected = pane.listing.entries[lo..=hi].iter().map(|e| e.path.clone()).collect();
        } else if m.control || m.platform {
            if !pane.selected.remove(&entry.path) {
                pane.selected.insert(entry.path.clone());
            }
            pane.anchor = Some(row);
        } else {
            pane.selected = [entry.path.clone()].into();
            pane.anchor = Some(row);
        }
        cx.notify();
    }

    // --- rendering ----------------------------------------------------------------------

    fn render_row(&self, ix: usize, row: usize, e: &Entry, last: bool, cx: &mut Context<Self>) -> AnyElement {
        use crate::ds::{self, c, tw};
        let pane = &self.panes[ix];
        let selected = pane.selected.contains(&e.path);
        let mtime = e.mtime.and_then(|t| chrono::DateTime::from_timestamp(t as i64, 0)).map(ds::format_date).unwrap_or_default();
        let mode = mode_string(e);
        let view = cx.entity().downgrade();
        let entry = e.clone();
        let dragged = if selected { self.selection(ix) } else { vec![e.clone()] };
        let drag_label = if dragged.len() == 1 { dragged[0].name.clone() } else { format!("{} item", dragged.len()) };
        let other_label = self.source_label(1 - ix);
        let other_ready = matches!(self.panes[1 - ix].source, Source::Local | Source::Remote { .. });
        let local = self.is_local(ix);
        let hov = c(tw::Z800).opacity(0.3);
        div()
            .id(SharedString::from(format!("f{ix}-{}", e.path)))
            .flex()
            .items_center()
            .tw_xs()
            .cursor_default()
            .when(!last, |d| d.border_b_1().border_color(c(tw::Z800).opacity(0.7)))
            .when(selected, |d| d.bg(c(tw::Z700).opacity(0.6)))
            .when(!selected, |d| d.hover(move |s| s.bg(hov)))
            .when(!ds::touch(), |d| {
                d.on_drag(DraggedFiles { from: ix, entries: dragged }, move |_, _, _, cx| {
                    let l = drag_label.clone();
                    cx.new(|_| DragLabel(l))
                })
            })
            .on_click(cx.listener({
                let entry = entry.clone();
                move |this, ev: &ClickEvent, window, cx| this.click(ix, row, &entry, ev, window, cx)
            }))
            .context_menu(move |menu, _, cx| {
                let v = view.clone();
                let e = entry.clone();
                let is_dir = e.is_dir;
                // A row outside the selection is selected when its menu opens
                // (MyRemote's rowMenu).
                let _ = v.update(cx, |this, cx| {
                    if !this.panes[ix].selected.contains(&e.path) {
                        this.panes[ix].selected = [e.path.clone()].into();
                        this.panes[ix].anchor = Some(row);
                        cx.notify();
                    }
                });
                let n = v.upgrade().map_or(1, |v| v.read(cx).panes[ix].selected.len());
                let act = move |f: fn(&mut SftpView, usize, Entry, &mut Window, &mut Context<SftpView>)| {
                    let (v, e) = (v.clone(), e.clone());
                    move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                        let _ = v.update(cx, |this, cx| {
                            if !this.panes[ix].selected.contains(&e.path) {
                                this.panes[ix].selected = [e.path.clone()].into();
                            }
                            f(this, ix, e.clone(), w, cx)
                        });
                    }
                };
                let mut m = menu.min_w(px(192.));
                if is_dir && n == 1 {
                    m = m.item(ds::menu_item("folder-open", "Buka").on_click(act(|t, ix, e, w, cx| t.open_dir(ix, e.path, w, cx))));
                }
                if !local && n == 1 {
                    m = if is_dir {
                        m.item(ds::menu_item("code-xml", "Buka di editor").on_click(act(|t, ix, e, _, cx| t.edit(ix, e.path, None, cx))))
                    } else {
                        m.item(ds::menu_item("file-pen", "Edit").on_click(act(|t, ix, e, _, cx| {
                            let dir = t.panes[ix].listing.path.clone();
                            t.edit(ix, dir, Some(e.path), cx)
                        })))
                    };
                }
                let target = if n > 1 { format!("Salin ke {other_label} ({n})") } else { format!("Salin ke {other_label}") };
                m = m.item(ds::menu_item("arrow-left-right", target).disabled(!other_ready).on_click(act(|t, ix, _, w, cx| {
                    let sel = t.selection(ix);
                    t.copy_across(ix, sel, w, cx)
                })));
                if n == 1 {
                    m = m.item(ds::menu_item("pencil", "Ganti nama").on_click(act(|t, ix, e, w, cx| t.open_dialog(ix, DialogKind::Rename, Some(e), w, cx))));
                }
                if !local && n == 1 {
                    m = m.item(ds::menu_item("shield", "Permission").on_click(act(|t, ix, e, w, cx| t.open_dialog(ix, DialogKind::Chmod, Some(e), w, cx))));
                }
                m.item(ds::menu_item("copy", "Salin path").on_click(act(|t, ix, _, _, cx| t.copy_paths(ix, cx))))
                    .separator()
                    .item(ds::menu_danger("trash", "Hapus").on_click(act(|t, ix, _, w, cx| {
                        let sel = t.selection(ix);
                        t.delete(ix, sel, w, cx)
                    })))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(NAME_MIN))
                    .px_4()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon(if e.is_dir { "folder" } else { "file" }).size_4().flex_none().text_color(if e.is_dir { c(tw::AMBER500) } else { c(tw::Z400) }))
                    .child(div().min_w_0().truncate().child(e.name.clone()))
                    .when(e.is_link, |d| d.child(ds::icon("link").size_3().text_color(c(tw::Z400)))),
            )
            .child(div().w_20().flex_none().px_4().py_1().text_right().text_color(c(tw::Z500)).child(if e.is_dir { String::new() } else { ds::format_bytes(e.size) }))
            // Phones: no Mode and Diubah (`max-md:hidden`).
            .when(!ds::compact(), |d| {
                d.child(div().w(px(MODE_W)).flex_none().px_4().py_1().font_family(ds::mono_font()).text_color(c(tw::Z500)).child(mode))
                    .child(div().w(px(144.)).flex_none().px_4().py_1().text_color(c(tw::Z500)).child(mtime))
            })
            // Touch screens: the row's menu without a long press.
            .when(ds::touch(), |d| {
                d.child(
                    div().w_10().flex_none().flex().justify_end().px_4().child(
                        div()
                            .id(SharedString::from(format!("fmenu{ix}-{}", e.path)))
                            .rounded(px(4.))
                            .p_2()
                            .text_color(c(tw::Z500))
                            .cursor_pointer()
                            .active(|s| s.bg(c(tw::Z700)))
                            // aria-label "Menu file" in MyRemote: no tooltip.
                            .child(ds::icon("ellipsis").size_4())
                            .on_click(|e, w, cx| {
                                cx.stop_propagation();
                                ds::context_menu_at(e.position(), w, cx)
                            }),
                    ),
                )
            })
            .into_any_element()
    }

    fn swap(&mut self, cx: &mut Context<Self>) {
        self.panes.swap(0, 1);
        self.focused = 1 - self.focused;
        cx.notify();
    }

    fn render_pane(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::ds::{self, c, tw};
        let pane = &self.panes[ix];
        let local = self.is_local(ix);
        let tip = |t: &'static str| move |w: &mut Window, cx: &mut App| gpui_kit::component::tooltip::Tooltip::new(t).build(w, cx);
        let tool = |id: String, icon: &str| ds::icon_btn(SharedString::from(id), icon, cx).p(px(6.));
        let has_parent = pane.listing.parent.is_some();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .border_b_1()
            .border_color(ds::border(cx))
            .px_2()
            .py_1p5()
            .child(
                div()
                    .id(SharedString::from(format!("src-{ix}")))
                    .flex()
                    .flex_none()
                    .max_w(px(176.))
                    .items_center()
                    .gap_1p5()
                    .rounded(px(6.))
                    .px_1p5()
                    .py_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(ds::pick(cx, tw::Z800, tw::Z100)))
                    .tooltip(tip("Ganti: komputer ini atau host lain"))
                    .child(ds::icon(if local { "monitor" } else { "server" }).size_4().flex_none().text_color(c(tw::Z400)))
                    .child(div().truncate().tw_xs().font_weight(FontWeight::SEMIBOLD).child(self.source_label(ix)))
                    .child(ds::icon("chevron-down").size_3p5().flex_none().text_color(c(tw::Z400)))
                    .on_click(cx.listener(move |this, _, w, cx| this.open_picker(ix, w, cx))),
            )
            .child(ds::disabled(tool(format!("up-{ix}"), "arrow-up").tooltip(tip("Folder induk")), !has_parent).on_click(cx.listener(move |this, _, w, cx| {
                if let Some(p) = this.panes[ix].listing.parent.clone() {
                    this.open_dir(ix, p, w, cx);
                }
            })))
            .child(tool(format!("home-{ix}"), "house").tooltip(tip("Home")).on_click(cx.listener(move |this, _, w, cx| {
                let h = match this.sftp(ix) {
                    Some(s) => s.home.clone(),
                    None => home(),
                };
                this.open_dir(ix, h, w, cx);
            })))
            .child(div().flex_1().min_w_0().child(ds::touch_field(Input::new(&pane.path).context_menu(crate::ds::text_menu).bg(crate::ds::field_bg()).h_7().tw_xs().font_family(ds::mono_font()))))
            .child(tool(format!("refresh-{ix}"), "refresh-cw").tooltip(tip("Muat ulang")).on_click(cx.listener(move |this, _, w, cx| this.refresh(ix, w, cx))))
            .child(tool(format!("mkdir-{ix}"), "folder-plus").tooltip(tip("Folder baru")).on_click(cx.listener(move |this, _, w, cx| this.open_dialog(ix, DialogKind::Mkdir, None, w, cx))))
            .when(!local, |d| {
                d.child(tool(format!("upload-{ix}"), "upload").tooltip(tip("Upload file")).on_click(cx.listener(move |this, _, w, cx| this.upload_dialog(ix, false, w, cx))))
                    .child(tool(format!("editor-{ix}"), "code-xml").tooltip(tip("Buka folder ini di editor")).on_click(cx.listener(move |this, _, _, cx| {
                        let dir = this.panes[ix].listing.path.clone();
                        this.edit(ix, dir, None, cx)
                    })))
            })
            // Touch screens: the background menu without a long press.
            .when(ds::touch(), |d| {
                let view = cx.entity().downgrade();
                d.child(tool(format!("more-{ix}"), "ellipsis").tooltip(tip("Lainnya")).on_click(|e, w, cx| ds::context_menu_at(e.position(), w, cx)).context_menu(move |menu, _, _| bg_menu(view.clone(), ix, local, menu)))
            });
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .border_b_1()
            .border_color(ds::border(cx))
            .bg(ds::pick(cx, tw::Z900, tw::Z50))
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(c(tw::Z500))
            .child(div().flex_1().min_w(px(NAME_MIN)).px_4().py_1p5().child("NAMA"))
            .child(div().w_20().flex_none().px_4().py_1p5().text_right().whitespace_nowrap().child("UKURAN"))
            .when(!ds::compact(), |d| d.child(div().w(px(MODE_W)).flex_none().px_4().py_1p5().child("MODE")).child(div().w(px(144.)).flex_none().px_4().py_1p5().child("DIUBAH")))
            .when(ds::touch(), |d| d.child(div().w_10().flex_none()));
        let body: AnyElement = match &pane.source {
            Source::Connecting { host_name, log } => div()
                .p_4()
                .flex()
                .flex_col()
                .gap_1()
                .tw_xs()
                .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(format!("Membuka SFTP {host_name}…")))
                .children(log.iter().map(|l| div().font_family(ds::mono_font()).text_color(c(tw::Z400)).child(l.text.clone())))
                .into_any_element(),
            Source::Failed { host_id, host_name, error } => {
                let host_id = *host_id;
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .tw_sm()
                    .child(format!("Sesi ke {host_name} berakhir: {error}"))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(ds::button(SharedString::from(format!("retry-{ix}")), ds::Variant::Secondary, ds::BtnSize::Sm, cx).child(ds::icon("rotate-ccw").size_4()).child("Hubungkan ulang").on_click(cx.listener(move |this, _, w, cx| this.choose_source(ix, Some(host_id), w, cx))))
                            .child(ds::button(SharedString::from(format!("other-{ix}")), ds::Variant::Ghost, ds::BtnSize::Sm, cx).child("Pilih lain").on_click(cx.listener(move |this, _, w, cx| this.open_picker(ix, w, cx)))),
                    )
                    .into_any_element()
            }
            _ => {
                let n = pane.listing.entries.len();
                let rows: Vec<AnyElement> = pane.listing.entries.iter().enumerate().map(|(row, e)| self.render_row(ix, row, e, row + 1 == n, cx)).collect();
                let empty = rows.is_empty() && !pane.loading;
                let view = cx.entity().downgrade();
                // The empty part of the list: a click clears the selection,
                // a right click is MyRemote's background menu.
                let filler = div()
                    .id(SharedString::from(format!("bg-{ix}")))
                    .flex_1()
                    .min_h(px(24.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.panes[ix].selected.clear();
                        cx.notify();
                    }))
                    .context_menu(move |menu, _, _| bg_menu(view.clone(), ix, local, menu));
                div()
                    .id(SharedString::from(format!("list-{ix}")))
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .when_some(pane.error.clone(), |d, e| d.child(div().px_4().py_1().tw_xs().text_color(ds::danger(cx)).child(e)))
                    .children(rows)
                    .when(empty, |d| d.child(div().py_10().text_center().tw_xs().text_color(c(tw::Z500)).child("Folder kosong")))
                    .child(filler)
                    .into_any_element()
            }
        };
        let hl = ds::c(tw::Z400);
        let count = pane.listing.entries.len();
        let picked = pane.selected.len();
        div()
            .id(SharedString::from(format!("pane-{ix}")))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(ds::page_bg(cx))
            .track_focus(&pane.focus)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| this.on_key(ix, e, w, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                if this.focused != ix {
                    this.focused = ix;
                    cx.notify();
                }
            }))
            .drag_over::<DraggedFiles>(move |s, d, _, _| if d.from != ix { s.border_2().border_color(hl) } else { s })
            .on_drop(cx.listener(move |this, d: &DraggedFiles, w, cx| {
                if d.from != ix {
                    this.copy_across(d.from, d.entries.clone(), w, cx);
                }
            }))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_2().border_color(hl))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, w, cx| this.put_local_files(ix, paths.paths().to_vec(), w, cx)))
            .child(header)
            .child(
                // Narrower than the columns: they scroll sideways (MyRemote's table).
                div().id(SharedString::from(format!("cols-{ix}"))).flex_1().min_h_0().overflow_x_scroll().child(
                    div()
                        .h_full()
                        .w_full()
                        .min_w(px(NAME_MIN + 80. + if crate::ds::compact() { 0. } else { MODE_W + 144. } + if crate::ds::touch() { 40. } else { 0. }))
                        .flex()
                        .flex_col()
                        .child(head)
                        .child(div().flex_1().min_h_0().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, w, cx| this.panes[ix].focus.focus(w, cx))).child(body)),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(ds::border(cx))
                    .px_3()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(c(tw::Z500))
                    .child(format!("{count} item{}", if picked > 0 { format!(", {picked} dipilih") } else { String::new() })),
            )
    }

    fn render_transfers(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        use crate::ds::{self, c, tw};
        if self.transfers.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                // Phones: across the bottom (max-md:left-2 right-2 bottom-14).
                .map(|d| if ds::compact() { d.left_2().right_2().bottom(px(56.)) } else { d.bottom_4().left_4().w_96() })
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(12.))
                .bg(ds::pick(cx, tw::Z800, tw::WHITE))
                .p_3()
                .shadow_xl()
                .border_1()
                .border_color(ds::pick(cx, tw::Z700, tw::Z200))
                .child(div().flex().items_center().justify_between().tw_xs().font_weight(FontWeight::MEDIUM).text_color(c(tw::Z500)).child("Transfer file"))
                .children(self.transfers.iter().rev().take(6).map(|t| {
                    let pct = if t.total > 0 { (t.done as f32 / t.total as f32).min(1.) } else { 0. };
                    let id = t.id;
                    let running = t.state == TransferState::Running;
                    div()
                        .tw_xs()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(ds::icon("arrow-left-right").size_3p5().text_color(c(tw::Z400)))
                                .child(div().min_w_0().flex_1().truncate().child(t.label.clone()))
                                .map(|d| match &t.state {
                                    TransferState::Running => d.child(div().text_color(c(tw::Z500)).child(format!("{} / {}", ds::format_bytes(t.done), ds::format_bytes(t.total)))),
                                    TransferState::Done(_) => d.child(ds::icon("circle-check").size_4().text_color(c(tw::EMERALD500))),
                                    TransferState::Failed(_) => d.child(ds::icon("circle-x").size_4().text_color(c(tw::ROSE500))),
                                })
                                .child(ds::icon_btn(SharedString::from(format!("tx-{id}")), "x", cx).p_0p5().tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(if running { "Batalkan" } else { "Tutup" }).build(w, cx)).on_click(cx.listener(move |this, _, _, cx| {
                                    if running {
                                        if let Some(t) = this.transfers.iter().find(|t| t.id == id) {
                                            t.cancel.cancel();
                                        }
                                    } else {
                                        this.transfers.retain(|t| t.id != id);
                                    }
                                    cx.notify();
                                }))),
                        )
                        .when(running, |d| d.child(div().mt_1().h_1p5().rounded_full().overflow_hidden().bg(ds::pick(cx, tw::Z700, tw::Z200)).child(div().h_full().bg(ds::pick(cx, tw::Z100, tw::Z900)).w(relative(pct)))))
                        .when_some(if let TransferState::Failed(e) = &t.state { Some(e.clone()) } else { None }, |d, e| d.child(div().mt_1().text_color(c(tw::ROSE600)).child(e)))
                })),
        )
    }
}

/// "drwxr-xr-x".
fn mode_string(e: &Entry) -> String {
    let Some(p) = e.permissions else { return String::new() };
    let kind = if e.is_link { 'l' } else if e.is_dir { 'd' } else { '-' };
    let bits = ['r', 'w', 'x'];
    let mut s = String::from(kind);
    for i in (0..9).rev() {
        s.push(if p & (1 << i) != 0 { bits[(8 - i) % 3] } else { '-' });
    }
    s
}

impl Render for SftpView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::ds::{self, tw};
        let dialog = self.render_dialog(window, cx);
        let picker = self.render_picker(window, cx);
        // Phones: one pane at a time, picked in a bar of two buttons.
        if ds::compact() {
            let side = |ix: usize, this: &Self, cx: &mut Context<Self>| {
                let on = this.shown == ix;
                let local = matches!(this.panes[ix].source, Source::Local);
                div()
                    .id(("sftp-side", ix))
                    .flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .rounded(px(6.))
                    .px_2()
                    .py_2()
                    .tw_sm()
                    .cursor_pointer()
                    .when(on, |d| d.bg(ds::pick(cx, tw::Z100, tw::Z900)).text_color(ds::pick(cx, tw::Z900, tw::WHITE)))
                    .when(!on, |d| d.text_color(ds::pick(cx, tw::Z400, tw::Z600)))
                    .child(ds::icon(if local { "monitor" } else { "server" }).size_4().flex_none())
                    .child(div().truncate().child(this.source_label(ix)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.shown = ix;
                        cx.notify();
                    }))
            };
            let shown = self.shown.min(1);
            return div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .child(div().flex().flex_none().gap_1().border_b_1().border_color(ds::border(cx)).p_1().child(side(0, self, cx)).child(side(1, self, cx)))
                .child(div().flex().flex_1().min_h_0().child(self.render_pane(shown, cx)))
                .children(self.render_transfers(cx))
                .children(dialog)
                .children(picker)
                .into_any_element();
        }
        div()
            .relative()
            .size_full()
            .flex()
            .child(self.render_pane(0, cx))
            .child(
                div()
                    .flex()
                    .w_10()
                    .flex_none()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .border_x_1()
                    .border_color(ds::border(cx))
                    .bg(ds::pick(cx, tw::Z900, tw::Z50))
                    .child(ds::icon_btn("swap", "arrow-left-right", cx).p(px(6.)).tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Tukar panel").build(w, cx)).on_click(cx.listener(|this, _, _, cx| this.swap(cx)))),
            )
            .child(self.render_pane(1, cx))
            .children(self.render_transfers(cx))
            .children(dialog)
            .children(picker)
            .into_any_element()
    }
}

/// MyRemote's background menu of a file pane (a right click on its empty
/// part, or "Lainnya" on touch screens).
fn bg_menu(view: WeakEntity<SftpView>, ix: usize, local: bool, menu: gpui_kit::component::menu::PopupMenu) -> gpui_kit::component::menu::PopupMenu {
    use crate::ds;
    let act = |f: fn(&mut SftpView, usize, &mut Window, &mut Context<SftpView>)| {
        let v = view.clone();
        move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
            let _ = v.update(cx, |this, cx| f(this, ix, w, cx));
        }
    };
    let mut m = menu
        .min_w(px(192.))
        .item(ds::menu_item("folder-plus", "Folder baru").on_click(act(|t, ix, w, cx| t.open_dialog(ix, DialogKind::Mkdir, None, w, cx))))
        .item(ds::menu_item("refresh-cw", "Muat ulang").on_click(act(|t, ix, w, cx| t.refresh(ix, w, cx))));
    if !local {
        m = m
            .item(ds::menu_item("upload", "Upload file").on_click(act(|t, ix, w, cx| t.upload_dialog(ix, false, w, cx))))
            .item(ds::menu_item("upload", "Upload folder").on_click(act(|t, ix, w, cx| t.upload_dialog(ix, true, w, cx))))
            .item(ds::menu_item("code-xml", "Buka folder ini di editor").on_click(act(|t, ix, _, cx| {
                let dir = t.panes[ix].listing.path.clone();
                t.edit(ix, dir, None, cx)
            })));
    }
    m
}
