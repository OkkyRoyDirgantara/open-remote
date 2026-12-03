//! A folder of a host in a VS Code style tab (MyRemote's EditorTab): the
//! explorer (a lazy file tree with new file, new folder, rename and
//! delete), open files as tabs, and a status bar. Ctrl+S saves; a file
//! changed on the host since it was opened is not overwritten silently.

use crate::ds::TwText as _;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{Editor, EditorState, InputEvent, InputState, Position, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_remote::sftp::{Entry, Sftp, join_remote, parent_remote};

use crate::ds::{self, BtnSize, Variant, c, tw};
use crate::ui;
use crate::views::editor::{Save, language_for, language_label, language_of};

actions!(code_editor, [FindInFile, GoToLine, CloseFile]);

/// MyRemote's editor keys: Ctrl+F / Ctrl+H search and replace, Ctrl+G go
/// to line, Ctrl+W closes the file.
pub fn bind_keys(cx: &mut App) {
    let c = Some("FileEditor");
    cx.bind_keys([
        KeyBinding::new("ctrl-f", FindInFile, c),
        KeyBinding::new("ctrl-h", FindInFile, c),
        KeyBinding::new("cmd-f", FindInFile, c),
        KeyBinding::new("ctrl-g", GoToLine, c),
        KeyBinding::new("cmd-g", GoToLine, c),
        KeyBinding::new("ctrl-w", CloseFile, c),
        KeyBinding::new("cmd-w", CloseFile, c),
    ]);
}

/// CodeMirror's search panel (under the editor).
struct SearchPanel {
    find: Entity<InputState>,
    replace: Entity<InputState>,
    case: bool,
    regexp: bool,
    word: bool,
}

/// The panel under the editor: search, or go to line.
enum Panel {
    Search(SearchPanel),
    GoTo(Entity<InputState>),
}

/// Where `q` is in `text` (byte ranges), the way CodeMirror searches.
fn find_matches(text: &str, q: &str, case: bool, regexp: bool, word: bool) -> Vec<std::ops::Range<usize>> {
    match search_regex(q, case, regexp, word) {
        Some(r) => r.find_iter(text).filter(|m| !m.is_empty()).map(|m| m.range()).take(10_000).collect(),
        None => Vec::new(),
    }
}

fn search_regex(q: &str, case: bool, regexp: bool, word: bool) -> Option<regex::Regex> {
    if q.is_empty() {
        return None;
    }
    let pat = if regexp { q.to_string() } else { regex::escape(q) };
    let pat = if word { format!(r"\b(?:{pat})\b") } else { pat };
    regex::RegexBuilder::new(&pat).case_insensitive(!case).multi_line(true).build().ok()
}

struct OpenFile {
    path: String,
    /// Deleted from the host from the tree (saving writes it again).
    gone: bool,
    /// The search matches drawn over the text.
    marks: Option<RangeDecorationCollection>,
    state: Entity<EditorState>,
    saved: String,
    dirty: bool,
    loaded: bool,
    saving: bool,
    crlf: bool,
    stamp: Option<(u64, u32)>,
    error: Option<String>,
}

#[derive(Clone, PartialEq)]
enum DialogKind {
    File,
    Folder,
    Rename(String),
    Root,
}

pub enum CodeEvent {
    Changed,
}

/// The widget keeps room for three digits before the line numbers;
/// CodeMirror's gutter ends its numbers 17px from the editor's edge and
/// starts the code about 33px in. The editor is moved left by the spare
/// room (its parent clips it) and the gap after the fold marks dropped.
const GUTTER_SHIFT: f32 = 14.;
const GUTTER_GAP: f32 = 0.;

pub struct CodeView {
    pub host: String,
    /// The host and the folder asked for ("" for home): a tab showing them
    /// is reused.
    pub host_id: Option<or_vault::Id>,
    pub requested_root: String,
    sftp: Arc<Sftp>,
    pub root: String,
    dirs: HashMap<String, Vec<Entry>>,
    expanded: HashSet<String>,
    loading: HashSet<String>,
    selected: Option<String>,
    files: Vec<OpenFile>,
    current: Option<usize>,
    dialog: Option<(DialogKind, String)>,
    dialog_input: Entity<InputState>,
    dialog_error: Option<String>,
    /// Files to close once saved ("Simpan" in "Simpan perubahan?").
    close_after_save: HashSet<String>,
    /// Dragging the explorer's edge: where it started and the width then.
    resizing: Option<(Pixels, f32)>,
    panel: Option<Panel>,
    /// The open files' strip (more than fit shows "Semua file").
    strip_scroll: ScrollHandle,
    /// Phones: the explorer is a drawer over the editor, open at first and
    /// out of the way once a file is open.
    explorer_open: bool,
}

impl EventEmitter<CodeEvent> for CodeView {}

fn base_name(p: &str) -> String {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or(p).to_string()
}

impl CodeView {
    pub fn new(host: String, sftp: Arc<Sftp>, root: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dialog_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&dialog_input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.submit_dialog(window, cx);
            }
        })
        .detach();
        let mut this = CodeView {
            explorer_open: ds::compact(),
            host,
            host_id: None,
            requested_root: String::new(),
            sftp,
            root: root.clone(),
            dirs: HashMap::new(),
            expanded: HashSet::new(),
            loading: HashSet::new(),
            selected: None,
            files: Vec::new(),
            current: None,
            dialog: None,
            dialog_input,
            dialog_error: None,
            close_after_save: HashSet::new(),
            resizing: None,
            panel: None,
            strip_scroll: ScrollHandle::new(),
        };
        this.load_dir(root, cx);
        this
    }

    /// MyRemote's editorTitle: "host: folder".
    pub fn title(&self) -> String {
        format!("{}: {}", self.host, if self.root.is_empty() { "~".to_string() } else { base_name(&self.root) })
    }

    /// Files with changes not saved yet.
    pub fn unsaved(&self) -> usize {
        self.files.iter().filter(|f| f.dirty).count()
    }

    fn load_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        self.loading.insert(dir.clone());
        let sftp = self.sftp.clone();
        let d2 = dir.clone();
        let rx = or_remote::spawn(async move { sftp.list(&d2).await.map_err(|e| format!("{e:#}")) });
        cx.spawn(async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = this.update(cx, |this, cx| {
                this.loading.remove(&dir);
                match res {
                    Ok(l) => {
                        this.dirs.insert(dir, l.entries);
                    }
                    Err(e) => {
                        this.dirs.entry(dir).or_default();
                        log::warn!("{e}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let dirs: Vec<String> = std::iter::once(self.root.clone()).chain(self.expanded.iter().cloned()).collect();
        for d in dirs {
            self.load_dir(d, cx);
        }
    }

    fn toggle(&mut self, dir: String, cx: &mut Context<Self>) {
        if !self.expanded.remove(&dir) {
            self.expanded.insert(dir.clone());
            if !self.dirs.contains_key(&dir) {
                self.load_dir(dir, cx);
            }
        }
        cx.notify();
    }

    pub fn open_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if ds::compact() {
            self.explorer_open = false;
        }
        if let Some(ix) = self.files.iter().position(|f| f.path == path) {
            self.current = Some(ix);
            return cx.notify();
        }
        let lang = language_of(&path);
        let wrap = crate::state::settings(cx).editor_wrap;
        let state = cx.new(|cx| EditorState::new(window, cx).language(lang).soft_wrap(wrap).searchable(false).indent_guides(false));
        // The status bar shows where the cursor is.
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        let p2 = path.clone();
        cx.subscribe(&state, move |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(f) = this.files.iter_mut().find(|f| f.path == p2)
                && f.loaded
            {
                f.dirty = f.state.read(cx).value().as_ref() != f.saved;
                cx.emit(CodeEvent::Changed);
                cx.notify();
            }
        })
        .detach();
        self.files.push(OpenFile { path: path.clone(), gone: false, marks: None, state, saved: String::new(), dirty: false, loaded: false, saving: false, crlf: false, stamp: None, error: None });
        self.current = Some(self.files.len() - 1);
        self.load_file(path, window, cx);
    }

    /// Reads a file's text from the host into its editor.
    fn load_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let sftp = self.sftp.clone();
        let rx = or_remote::spawn(async move {
            let text = sftp.read_text(&path).await.map_err(|e| format!("{e:#}"))?;
            let st = sftp.stamp(&path).await.ok();
            Ok::<_, String>((path, text, st))
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok((path, text, st)) => {
                        if let Some(f) = this.files.iter_mut().find(|f| f.path == path) {
                            f.crlf = text.contains("\r\n");
                            f.loaded = false;
                            // "#!/bin/sh" and the like decide too (MyRemote's languageOf).
                            let lang = language_for(&path, text.lines().next().unwrap_or_default());
                            f.state.update(cx, |s, cx| {
                                if s.language_name().as_ref() != lang {
                                    s.set_highlighter(lang, cx);
                                }
                                s.set_value(text.clone(), window, cx)
                            });
                            f.saved = text;
                            f.stamp = st;
                            f.dirty = false;
                            f.gone = false;
                            f.loaded = true;
                        }
                    }
                    Err(e) => {
                        if let Some(f) = this.current.and_then(|i| this.files.get_mut(i)) {
                            f.error = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn close_file(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.files.get(ix) else { return };
        if f.dirty {
            let name = base_name(&f.path);
            let path = f.path.clone();
            let (v1, v2) = (cx.entity().downgrade(), cx.entity().downgrade());
            let p2 = path.clone();
            return ui::choose(
                window,
                cx,
                "Simpan perubahan?",
                format!("Perubahan pada `{name}` belum disimpan."),
                "Jangan simpan",
                move |_, cx| {
                    let _ = v1.update(cx, |v, cx| {
                        if let Some(ix) = v.files.iter().position(|f| f.path == path) {
                            v.remove_file(ix, cx);
                        }
                    });
                },
                "Simpan",
                move |w, cx| {
                    let _ = v2.update(cx, |v, cx| {
                        if let Some(ix) = v.files.iter().position(|f| f.path == p2) {
                            v.current = Some(ix);
                            v.close_after_save.insert(p2.clone());
                            v.save(false, w, cx);
                        }
                    });
                },
            );
        }
        self.remove_file(ix, cx);
    }

    fn remove_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.files.len() {
            self.files.remove(ix);
        }
        self.current = if self.files.is_empty() { None } else { Some(self.current.unwrap_or(0).min(self.files.len() - 1)) };
        cx.emit(CodeEvent::Changed);
        cx.notify();
    }

    fn save(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.current else { return };
        let Some(f) = self.files.get_mut(ix) else { return };
        if !f.loaded || f.saving {
            return;
        }
        if self.sftp.is_closed() {
            return ui::notify_error(window, cx, "Sesi berakhir. Hubungkan ulang dulu, lalu simpan lagi.");
        }
        let mut text = f.state.read(cx).value().to_string();
        if f.crlf {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        f.saving = true;
        let (sftp, path, expected) = (self.sftp.clone(), f.path.clone(), f.stamp);
        let rx = or_remote::spawn(async move {
            let now = sftp.stamp(&path).await.ok();
            if !force && expected.is_some() && now.is_some() && now != expected {
                return Ok(None);
            }
            sftp.write_text(&path, &text).await.map_err(|e| format!("{e:#}"))?;
            Ok::<_, String>(Some((path.clone(), sftp.stamp(&path).await.ok())))
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(f) = this.files.get_mut(ix) {
                    f.saving = false;
                    match res {
                        Ok(Some((path, st))) => {
                            f.saved = f.state.read(cx).value().to_string();
                            f.dirty = false;
                            f.stamp = st;
                            if f.gone {
                                f.gone = false;
                                let parent = parent_remote(&path).unwrap_or_else(|| this.root.clone());
                                this.load_dir(parent, cx);
                            }
                            if this.close_after_save.remove(&path) {
                                this.remove_file(ix, cx);
                            }
                        }
                        Ok(None) => {
                            let path = f.path.clone();
                            let (v1, v2) = (cx.entity().downgrade(), cx.entity().downgrade());
                            let p1 = path.clone();
                            ui::choose(
                                window,
                                cx,
                                "File berubah di server",
                                format!("`{path}` diubah di host sejak dibuka di sini. Timpa dengan isi editor, atau muat ulang isi dari host (perubahan di editor hilang)."),
                                "Muat ulang dari host",
                                move |w, cx| {
                                    let _ = v1.update(cx, |v, cx| v.load_file(p1.clone(), w, cx));
                                },
                                "Timpa",
                                move |w, cx| {
                                    let _ = v2.update(cx, |v, cx| v.save(true, w, cx));
                                },
                            );
                        }
                        Err(e) => ui::notify_error(window, cx, e),
                    }
                }
                cx.emit(CodeEvent::Changed);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ask(&mut self, kind: DialogKind, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        let value = match &kind {
            DialogKind::Rename(p) => base_name(p),
            DialogKind::Root => self.root.clone(),
            _ => String::new(),
        };
        self.dialog_input.update(cx, |i, cx| {
            i.set_value(value, window, cx);
            i.focus(window, cx);
        });
        self.dialog = Some((kind, dir));
        self.dialog_error = None;
        cx.notify();
    }

    /// The folder new things go in: the selected folder, the selected
    /// file's folder, or the root.
    fn target_dir(&self) -> String {
        match &self.selected {
            Some(p) if self.dirs.contains_key(p) || self.expanded.contains(p) => p.clone(),
            Some(p) => parent_remote(p).unwrap_or_else(|| self.root.clone()),
            None => self.root.clone(),
        }
    }

    fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, dir)) = self.dialog.clone() else { return };
        let value = self.dialog_input.read(cx).value().trim().to_string();
        if value.is_empty() {
            self.dialog_error = Some("wajib diisi".into());
            return cx.notify();
        }
        if kind == DialogKind::Root {
            self.root = value.clone();
            self.dirs.clear();
            self.expanded.clear();
            self.dialog = None;
            self.load_dir(value, cx);
            return;
        }
        let sftp = self.sftp.clone();
        let (k2, d2, v2) = (kind.clone(), dir.clone(), value.clone());
        let rx = or_remote::spawn(async move {
            match k2 {
                DialogKind::File => sftp.write_text(&join_remote(&d2, &v2), "").await.map(|_| join_remote(&d2, &v2)),
                DialogKind::Folder => sftp.mkdir(&join_remote(&d2, &v2)).await.map(|_| join_remote(&d2, &v2)),
                DialogKind::Rename(from) => {
                    let to = join_remote(&parent_remote(&from).unwrap_or(d2.clone()), &v2);
                    sftp.rename(&from, &to).await.map(|_| to)
                }
                DialogKind::Root => unreachable!(),
            }
            .map_err(|e| format!("{e:#}"))
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(path) => {
                        this.dialog = None;
                        if let DialogKind::Rename(from) = &kind
                            && let Some(f) = this.files.iter_mut().find(|f| &f.path == from)
                        {
                            f.path = path.clone();
                        }
                        let parent = parent_remote(&path).unwrap_or_else(|| this.root.clone());
                        this.expanded.insert(parent.clone());
                        this.load_dir(parent, cx);
                        if kind == DialogKind::File {
                            this.open_file(path, window, cx);
                        }
                    }
                    Err(e) => this.dialog_error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove(&mut self, e: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let sftp = self.sftp.clone();
        ui::confirm(window, cx, format!("Hapus {}?", e.name), if e.is_dir { "Folder ini dan seluruh isinya akan dihapus dari host." } else { "File ini akan dihapus dari host." }, "Hapus", move |_, cx| {
            let (s, p) = (sftp.clone(), e.path.clone());
            let rx = or_remote::spawn(async move { s.remove(&p).await.map_err(|e| format!("{e:#}")) });
            let view = view.clone();
            let path = e.path.clone();
            cx.spawn(async move |cx| {
                let res = rx.await.unwrap_or_else(|_| Err("dibatalkan".into()));
                let _ = view.update(cx, |v, cx| {
                    if res.is_ok() {
                        let parent = parent_remote(&path).unwrap_or_else(|| v.root.clone());
                        v.load_dir(parent, cx);
                        let inside = format!("{}/", path.trim_end_matches('/'));
                        for f in v.files.iter_mut().filter(|f| f.path == path || f.path.starts_with(&inside)) {
                            f.gone = true;
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        });
    }

    // --- search and go to line (CodeMirror's panels) ---------------------------------

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.current.and_then(|i| self.files.get(i)) else { return };
        let selected = f.state.read(cx).selected_value().to_string();
        if let Some(Panel::Search(p)) = &self.panel {
            let find = p.find.clone();
            find.update(cx, |i, cx| {
                if !selected.is_empty() && !selected.contains('\n') {
                    i.set_value(selected, window, cx);
                }
                i.focus(window, cx);
            });
            return self.mark_matches(cx);
        }
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let replace = cx.new(|cx| InputState::new(window, cx).placeholder("Replace"));
        if !selected.is_empty() && !selected.contains('\n') {
            find.update(cx, |i, cx| i.set_value(selected, window, cx));
        }
        cx.subscribe_in(&find, window, |this, _, ev: &InputEvent, w, cx| match ev {
            InputEvent::Change => this.mark_matches(cx),
            InputEvent::PressEnter { shift, .. } => this.find_step(!*shift, w, cx),
            _ => {}
        })
        .detach();
        cx.subscribe_in(&replace, window, |this, _, ev: &InputEvent, w, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.replace_one(w, cx);
            }
        })
        .detach();
        find.update(cx, |i, cx| i.focus(window, cx));
        self.panel = Some(Panel::Search(SearchPanel { find, replace, case: false, regexp: false, word: false }));
        self.mark_matches(cx);
    }

    fn open_goto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current.is_none() {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, w, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.go_to_line(w, cx);
            }
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.clear_marks(cx);
        self.panel = Some(Panel::GoTo(input));
        cx.notify();
    }

    fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_marks(cx);
        self.panel = None;
        if let Some(f) = self.current.and_then(|i| self.files.get(i)) {
            f.state.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    /// "Go to line": "line" or "line:column".
    fn go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Panel::GoTo(input)) = &self.panel else { return };
        let text = input.read(cx).value().trim().to_string();
        let mut parts = text.split(':');
        let line = parts.next().and_then(|l| l.trim().parse::<u32>().ok());
        let col = parts.next().and_then(|c| c.trim().parse::<u32>().ok()).unwrap_or(1);
        let Some(line) = line.filter(|l| *l > 0) else { return };
        if let Some(f) = self.current.and_then(|i| self.files.get(i)) {
            f.state.update(cx, |s, cx| s.set_cursor_position(Position::new(line - 1, col.saturating_sub(1)), window, cx));
        }
        self.panel = None;
        cx.notify();
    }

    fn query(&self, cx: &App) -> Option<(String, bool, bool, bool)> {
        let Some(Panel::Search(p)) = &self.panel else { return None };
        Some((p.find.read(cx).value().to_string(), p.case, p.regexp, p.word))
    }

    fn matches(&self, cx: &App) -> Vec<std::ops::Range<usize>> {
        let (Some((q, case, re, word)), Some(f)) = (self.query(cx), self.current.and_then(|i| self.files.get(i))) else { return Vec::new() };
        find_matches(&f.state.read(cx).value(), &q, case, re, word)
    }

    /// Draws the matches (the selected one brighter), like CodeMirror.
    fn mark_matches(&mut self, cx: &mut Context<Self>) {
        let m = self.matches(cx);
        let Some(ix) = self.current else { return };
        let yellow = crate::terminal::colors::hex(crate::terminal::colors::scheme(&crate::state::settings(cx).scheme).ansi[3]);
        let f = &mut self.files[ix];
        let sel = f.state.read(cx).selected_range();
        let marks = match &f.marks {
            Some(m) => m.clone(),
            None => {
                let c = f.state.update(cx, |s, cx| s.create_range_decorations_collection(Vec::new(), cx));
                f.marks = Some(c.clone());
                c
            }
        };
        let mut decos = Vec::new();
        for r in m {
            let on = r == sel;
            decos.push(RangeDecoration::new(r.clone()).with_style(RangeDecorationStyle::Fill).with_color(yellow.opacity(if on { 0.4 } else { 0.2 })));
            decos.push(RangeDecoration::new(r).with_style(RangeDecorationStyle::Frame).with_color(yellow.opacity(0.45)));
        }
        marks.set(decos, cx);
        cx.notify();
    }

    fn clear_marks(&mut self, cx: &mut Context<Self>) {
        for f in &self.files {
            if let Some(m) = &f.marks {
                m.clear(cx);
            }
        }
    }

    /// "next" / "previous": the match after (before) the selection, round
    /// the end.
    fn find_step(&mut self, forward: bool, _: &mut Window, cx: &mut Context<Self>) {
        let m = self.matches(cx);
        let Some(f) = self.current.and_then(|i| self.files.get(i)) else { return };
        if m.is_empty() {
            return;
        }
        let sel = f.state.read(cx).selected_range();
        let next = if forward {
            m.iter().find(|r| r.start >= sel.end && *r != &sel).or(m.first())
        } else {
            m.iter().rev().find(|r| r.end <= sel.start).or(m.last())
        }
        .cloned();
        if let Some(r) = next {
            f.state.update(cx, |s, cx| s.set_selected_range(r, cx));
        }
        self.mark_matches(cx);
    }

    /// "all": every match selected.
    fn select_all_matches(&mut self, cx: &mut Context<Self>) {
        let m = self.matches(cx);
        let Some(f) = self.current.and_then(|i| self.files.get(i)) else { return };
        let mut it = m.into_iter();
        if let Some(first) = it.next() {
            f.state.update(cx, |s, cx| {
                s.set_selected_range(first, cx);
                for r in it {
                    s.add_selection(r, cx);
                }
            });
        }
        self.mark_matches(cx);
    }

    fn replacement(&self, matched: &str, cx: &App) -> Option<String> {
        let Some(Panel::Search(p)) = &self.panel else { return None };
        let rep = p.replace.read(cx).value().to_string();
        if !p.regexp {
            return Some(rep);
        }
        let r = search_regex(&p.find.read(cx).value(), p.case, true, p.word)?;
        Some(r.replace(matched, rep.as_str()).into_owned())
    }

    /// "replace": the selected match, then on to the next one.
    fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.matches(cx);
        let Some(f) = self.current.and_then(|i| self.files.get(i)) else { return };
        let sel = f.state.read(cx).selected_range();
        if m.contains(&sel) {
            let matched = f.state.read(cx).selected_value().to_string();
            if let Some(rep) = self.replacement(&matched, cx) {
                let f = &self.files[self.current.unwrap_or(0)];
                f.state.update(cx, |s, cx| s.replace(rep, window, cx));
            }
        }
        self.find_step(true, window, cx);
    }

    /// "replace all".
    fn replace_every(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((q, case, re, word)), Some(f)) = (self.query(cx), self.current.and_then(|i| self.files.get(i))) else { return };
        let Some(r) = search_regex(&q, case, re, word) else { return };
        let Some(Panel::Search(p)) = &self.panel else { return };
        let rep = p.replace.read(cx).value().to_string();
        let text = f.state.read(cx).value().to_string();
        let out = if re { r.replace_all(&text, rep.as_str()).into_owned() } else { r.replace_all(&text, regex::NoExpand(&rep)).into_owned() };
        if out != text {
            f.state.update(cx, |s, cx| s.replace_all(out, window, cx));
        }
        self.mark_matches(cx);
    }

    fn render_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.panel.as_ref()?;
        let sc = crate::terminal::colors::scheme(&crate::state::settings(cx).scheme);
        let hex = crate::terminal::colors::hex;
        let (fg, bg, muted) = (hex(sc.fg), hex(sc.bg), hex(sc.ansi[8]));
        let line = fg.opacity(0.12);
        let field = move |d: Div| d.rounded(px(4.)).border_1().border_color(line).bg(fg.opacity(0.06)).text_color(fg).px(px(6.)).py(px(2.)).text_size(px(12.));
        let button = |id: &'static str, label: &'static str| field(div()).id(id).cursor_pointer().whitespace_nowrap().child(label);
        // A focused field gets the browser's focus outline in MyRemote.
        let input = |i: &Entity<InputState>| field(div()).when(i.read(cx).focus_handle(cx).is_focused(window), |d| d.border_color(fg)).w(px(180.)).h(px(24.)).flex().items_center().child(gpui_kit::component::input::Input::new(i).appearance(false).px_0().text_size(px(12.)).context_menu(ds::text_menu));
        let close = div()
            .id("panel-close")
            .absolute()
            .top_0()
            .right(px(4.))
            .cursor_pointer()
            .text_color(muted)
            .text_size(px(14.))
            .child("×")
            .on_click(cx.listener(|this, _, w, cx| this.close_panel(w, cx)));
        let body = match panel {
            Panel::Search(p) => {
                let check = |id: &'static str, label: &'static str, on: bool, f: fn(&mut SearchPanel)| {
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .cursor_pointer()
                        .text_color(muted)
                        // CodeMirror's `.cm-search label { font-size: 80% }`.
                        .text_size(px(9.6))
                        .whitespace_nowrap()
                        .child(
                            div()
                                .flex()
                                .size(px(13.))
                                .items_center()
                                .justify_center()
                                .rounded(px(2.))
                                .border_1()
                                .border_color(fg.opacity(0.35))
                                .when(on, |d| d.bg(fg).child(ds::icon("check").size(px(10.)).text_color(bg))),
                        )
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Panel::Search(p)) = &mut this.panel {
                                f(p);
                            }
                            this.mark_matches(cx);
                        }))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(7.))
                            .child(input(&p.find))
                            .child(button("find-next", "next").on_click(cx.listener(|this, _, w, cx| this.find_step(true, w, cx))))
                            .child(button("find-prev", "previous").on_click(cx.listener(|this, _, w, cx| this.find_step(false, w, cx))))
                            .child(button("find-all", "all").on_click(cx.listener(|this, _, _, cx| this.select_all_matches(cx))))
                            .child(check("find-case", "match case", p.case, |p| p.case = !p.case))
                            .child(check("find-re", "regexp", p.regexp, |p| p.regexp = !p.regexp))
                            .child(check("find-word", "by word", p.word, |p| p.word = !p.word)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(input(&p.replace))
                            .child(button("rep-one", "replace").on_click(cx.listener(|this, _, w, cx| this.replace_one(w, cx))))
                            .child(button("rep-all", "replace all").on_click(cx.listener(|this, _, w, cx| this.replace_every(w, cx)))),
                    )
                    .into_any_element()
            }
            Panel::GoTo(i) => div()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(div().text_color(muted).text_size(px(12.)).child("Go to line"))
                .child(input(i))
                .child(button("goto-go", "go").on_click(cx.listener(|this, _, w, cx| this.go_to_line(w, cx))))
                .into_any_element(),
        };
        Some(
            div()
                .relative()
                .flex_none()
                .border_t_1()
                .border_color(line)
                .bg(bg)
                .text_color(fg)
                .px(px(8.))
                .py(px(6.))
                .text_size(px(12.))
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_panel(w, cx);
                    }
                }))
                .child(body)
                .child(close)
                .into_any_element(),
        )
    }

    /// "Download": into a folder of this computer.
    fn download(&mut self, e: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Simpan ke folder".into()) });
        let sftp = self.sftp.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            let job = or_remote::spawn(async move {
                let on: or_remote::sftp::OnProgress = std::sync::Arc::new(|_| {});
                sftp.download(&e.path, &dir, on, or_remote::sftp::Cancel::default()).await.map_err(|e| format!("{e:#}"))
            });
            let res = job.await.unwrap_or_else(|_| Err("dibatalkan".into()));
            let _ = cx.update(|w, cx| match res {
                Ok(p) => ui::notify_ok(w, cx, format!("Diunduh ke {}", p.display())),
                Err(e) => ui::notify_error(w, cx, e),
            });
        })
        .detach();
    }

    /// The rows of the visible tree, depth first.
    fn rows(&self) -> Vec<(Entry, usize)> {
        fn walk(v: &CodeView, dir: &str, depth: usize, out: &mut Vec<(Entry, usize)>) {
            for e in v.dirs.get(dir).into_iter().flatten() {
                out.push((e.clone(), depth));
                if e.is_dir && v.expanded.contains(&e.path) {
                    walk(v, &e.path, depth + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self, &self.root, 0, &mut out);
        out
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let dk = ds::dark(cx);
        let rows = self.rows();
        let current = self.current.and_then(|i| self.files.get(i)).map(|f| f.path.clone());
        let tool = |id: &'static str, icon: &str, tip: &'static str| ds::icon_btn(id, icon, cx).p_1().tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx));
        let width = crate::state::settings(cx).editor_explorer_width;
        div()
            // Phones: over the editor (`absolute inset-y-0 left-0 w-72 max-w-[85%] shadow-2xl`).
            .map(|d| if ds::compact() { d.absolute().top_0().bottom_0().left_0().w(px(288.)).max_w(relative(0.85)).shadow_2xl() } else { d.w(px(width)) })
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(ds::border(cx))
            .bg(ds::pick(cx, tw::Z900, tw::Z50))
            .child(
                div()
                    .flex()
                    .h_9()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(ds::border(cx))
                    .pr_1()
                    .pl_3()
                    .child(
                        div()
                            .id("code-root")
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .tw_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ds::pick(cx, tw::Z400, tw::Z600))
                            .cursor_pointer()
                            .child(base_name(&self.root).to_uppercase())
                            .tooltip({
                                let t = format!("{} (klik untuk membuka folder lain)", self.root);
                                move |w, cx| gpui_kit::component::tooltip::Tooltip::new(t.clone()).build(w, cx)
                            })
                            .on_click(cx.listener(|this, _, w, cx| this.ask(DialogKind::Root, String::new(), w, cx))),
                    )
                    .child(tool("code-new-file", "file-plus", "File baru").on_click(cx.listener(|this, _, w, cx| {
                        let d = this.target_dir();
                        this.ask(DialogKind::File, d, w, cx)
                    })))
                    .child(tool("code-new-folder", "folder-plus", "Folder baru").on_click(cx.listener(|this, _, w, cx| {
                        let d = this.target_dir();
                        this.ask(DialogKind::Folder, d, w, cx)
                    })))
                    .child(tool("code-refresh", "refresh-cw", "Muat ulang").on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
                    .child(tool("code-collapse", "chevrons-down-up", "Ciutkan semua").on_click(cx.listener(|this, _, _, cx| {
                        this.expanded.clear();
                        cx.notify();
                    }))),
            )
            .child(div().id("code-tree").flex_1().min_h_0().flex().flex_col().overflow_y_scroll().py_1().text_size(px(13.)).children(rows.into_iter().map(|(e, depth)| {
                let path = e.path.clone();
                let selected = self.selected.as_deref() == Some(path.as_str());
                let active = current.as_deref() == Some(path.as_str());
                let expanded = self.expanded.contains(&path);
                let loading = self.loading.contains(&path);
                let hov = if dk { c(tw::Z800).opacity(0.6) } else { c(tw::Z100) };
                let (e1, e2) = (e.clone(), e.clone());
                let view = cx.entity().downgrade();
                div()
                    .id(SharedString::from(format!("tree-{path}")))
                    .flex()
                    // Touch screens: h-9 rows for a finger.
                    .h(px(if ds::touch() { 36. } else { 24. }))
                    .items_center()
                    .gap_1()
                    .pr_2()
                    .pl(px(8. + depth as f32 * 12.))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .map(|d| {
                        if selected {
                            d.bg(ds::pick(cx, tw::Z800, tw::Z200)).text_color(ds::pick(cx, tw::Z100, tw::Z900))
                        } else if active {
                            d.text_color(ds::pick(cx, tw::Z100, tw::Z900))
                        } else {
                            d.text_color(ds::pick(cx, tw::Z300, tw::Z700)).hover(move |s| s.bg(hov))
                        }
                    })
                    .when(e.is_dir, |d| {
                        d.child(ds::icon(if loading { "loader-circle" } else if expanded { "chevron-down" } else { "chevron-right" }).size_3p5().text_color(c(tw::Z400)))
                            .child(ds::icon(if expanded { "folder-open" } else { "folder" }).size_4().text_color(c(tw::Z500)))
                    })
                    .when(!e.is_dir, |d| d.child(div().w(px(14.))).child(ds::icon("file").size_4().text_color(c(tw::Z400))))
                    .child(div().truncate().child(e.name.clone()))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.selected = Some(e1.path.clone());
                        if e1.is_dir {
                            this.toggle(e1.path.clone(), cx);
                        } else {
                            this.open_file(e1.path.clone(), w, cx);
                        }
                        cx.notify();
                    }))
                    .context_menu(move |menu, _, _| {
                        let e = e2.clone();
                        let act = |f: fn(&mut CodeView, Entry, &mut Window, &mut Context<CodeView>)| {
                            let (v, e) = (view.clone(), e.clone());
                            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                                let _ = v.update(cx, |this, cx| {
                                    this.selected = Some(e.path.clone());
                                    f(this, e.clone(), w, cx)
                                });
                            }
                        };
                        let mut m = menu.min_w(px(192.));
                        if !e.is_dir {
                            m = m.item(ds::menu_item("pencil", "Buka").on_click(act(|v, e, w, cx| v.open_file(e.path, w, cx))));
                        }
                        m.item(ds::menu_item("file-plus", "File baru").on_click(act(|v, e, w, cx| {
                            let d = if e.is_dir { e.path.clone() } else { parent_remote(&e.path).unwrap_or_else(|| v.root.clone()) };
                            v.ask(DialogKind::File, d, w, cx)
                        })))
                        .item(ds::menu_item("folder-plus", "Folder baru").on_click(act(|v, e, w, cx| {
                            let d = if e.is_dir { e.path.clone() } else { parent_remote(&e.path).unwrap_or_else(|| v.root.clone()) };
                            v.ask(DialogKind::Folder, d, w, cx)
                        })))
                        .separator()
                        .item(ds::menu_item("pencil", "Ganti nama").on_click(act(|v, e, w, cx| v.ask(DialogKind::Rename(e.path), String::new(), w, cx))))
                        .item(ds::menu_item("copy", "Salin path").on_click(act(|_, e, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(e.path)))))
                        .item(ds::menu_item("download", "Download").on_click(act(|v, e, w, cx| v.download(e, w, cx))))
                        .separator()
                        .item(ds::menu_danger("trash", "Hapus").on_click(act(|v, e, w, cx| v.remove(e, w, cx))))
                    })
            })).child({
                let view = cx.entity().downgrade();
                div().id("code-tree-bg").flex_1().min_h(px(24.)).context_menu(move |menu, _, _| {
                    let act = |f: fn(&mut CodeView, &mut Window, &mut Context<CodeView>)| {
                        let v = view.clone();
                        move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                            let _ = v.update(cx, |this, cx| f(this, w, cx));
                        }
                    };
                    menu.min_w(px(192.))
                        .item(ds::menu_item("file-plus", "File baru").on_click(act(|v, w, cx| {
                            let d = v.root.clone();
                            v.ask(DialogKind::File, d, w, cx)
                        })))
                        .item(ds::menu_item("folder-plus", "Folder baru").on_click(act(|v, w, cx| {
                            let d = v.root.clone();
                            v.ask(DialogKind::Folder, d, w, cx)
                        })))
                        .item(ds::menu_item("refresh-cw", "Muat ulang").on_click(act(|v, _, cx| v.refresh(cx))))
                        .item(ds::menu_item("folder-input", "Buka folder lain").on_click(act(|v, w, cx| v.ask(DialogKind::Root, String::new(), w, cx))))
                })
            }))
            .into_any_element()
    }
}

impl Render for CodeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tree = Some(self.render_tree(cx));
        let compact = ds::compact();
        let strip = (!self.files.is_empty() || compact).then(|| {
            let overflow = self.strip_scroll.max_offset().x > px(0.);
            let list: Vec<(usize, String, String)> = self
                .files
                .iter()
                .enumerate()
                .map(|(i, f)| (i, base_name(&f.path), if f.dirty { "belum disimpan".into() } else if self.current == Some(i) { "aktif".into() } else { parent_remote(&f.path).unwrap_or_default() }))
                .collect();
            let weak = cx.entity().downgrade();
            div()
                .flex()
                .flex_none()
                .border_b_1()
                .border_color(ds::border(cx))
                .bg(ds::pick(cx, tw::Z900, tw::Z50))
                // Phones: the explorer's button before the files.
                .when(compact, |d| {
                    let open = self.explorer_open;
                    d.child(
                        div()
                            .id("code-explorer-toggle")
                            .flex()
                            .h_9()
                            .flex_none()
                            .items_center()
                            .border_r_1()
                            .border_color(ds::border(cx))
                            .px_3()
                            .cursor_pointer()
                            .text_color(if open { ds::pick(cx, tw::Z100, tw::Z900) } else { ds::c(tw::Z500) })
                            .child(ds::icon("folder-tree").size_4())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.explorer_open = !this.explorer_open;
                                cx.notify();
                            })),
                    )
                })
                .child(div()
                .id("code-files")
                .flex()
                .flex_1()
                .min_w_0()
                .overflow_x_scroll()
                .track_scroll(&self.strip_scroll)
                .children(self.files.iter().enumerate().map(|(i, f)| {
                    let on = self.current == Some(i);
                    let dirty = f.dirty;
                    let group = SharedString::from(format!("cf-{i}"));
                    div()
                        .id(SharedString::from(format!("file-{i}")))
                        .group(group.clone())
                        .flex()
                        .h_9()
                        .max_w(px(224.))
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .border_r_1()
                        .border_color(ds::border(cx))
                        .px_3()
                        .text_size(px(13.))
                        .cursor_pointer()
                        .map(|d| if on { d.bg(ds::page_bg(cx)).text_color(ds::text(cx)) } else { d.text_color(ds::pick(cx, tw::Z400, tw::Z500)) })
                        .child(div().truncate().when(f.gone, |d| d.line_through()).child(base_name(&f.path)))
                        .child(
                            div()
                                .id(SharedString::from(format!("close-file-{i}")))
                                .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(if dirty { "Belum disimpan" } else { "Tutup" }).build(w, cx))
                                .flex()
                                .size_4()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .text_color(c(tw::Z400))
                                .hover(|s| s.bg(c(tw::Z700)).text_color(c(tw::Z100)))
                                .when(dirty, |d| d.child(div().size_2().rounded_full().bg(c(tw::Z400)).group_hover(group.clone(), |s| s.invisible())))
                                .when(!dirty, |d| d.child(ds::icon("x").size_3p5()))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.close_file(i, w, cx)
                                })),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.current = Some(i);
                            cx.notify();
                        }))
                })))
                // "Semua file": the files that do not fit.
                .when(overflow, |d| {
                    let n = list.len();
                    d.child(
                        Button::new("code-all-files")
                            .ghost()
                            .h_9()
                            .px_2()
                            .border_l_1()
                            .border_color(ds::border(cx))
                            .child(ds::icon("chevron-down").size_4())
                            .tooltip(format!("Semua file ({n})"))
                            .dropdown_menu(move |mut menu, _, _| {
                                menu = menu.min_w(px(224.)).max_h(px(400.)).scrollable(true);
                                for (i, name, hint) in list.iter().cloned() {
                                    let w = weak.clone();
                                    menu = menu.item(ds::menu_hint(name, Some(hint)).on_click(move |_, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.current = Some(i);
                                            cx.notify();
                                        });
                                    }));
                                }
                                menu
                            }),
                    )
                })
        });
        let panel = self.render_panel(window, cx);
        let cur = self.current.and_then(|i| self.files.get(i));
        let editor: AnyElement = match cur {
            Some(f) if f.error.is_some() => div().size_full().flex().items_center().justify_center().tw_sm().text_color(ds::danger(cx)).child(f.error.clone().unwrap_or_default()).into_any_element(),
            Some(f) => {
                // The terminal's font, like MyRemote's editor.
                let s = crate::state::settings(cx);
                // CodeMirror's gutter: line numbers in the scheme's bright black
                // (the current one in its text color), close to the code.
                let scheme = crate::terminal::colors::scheme(&s.scheme);
                let gutter = gpui_kit::component::input::GutterStyle::default()
                    .with_gap(px(GUTTER_GAP))
                    .with_line_number_color(c(scheme.ansi[8]))
                    .with_active_line_number_color(c(scheme.fg));
                let editor = Editor::new(&f.state)
                    .context_menu(crate::ds::text_menu)
                    .bordered(false)
                    .size_full()
                    .pl(px(0.))
                    .gutter_style(gutter)
                    .font_family(s.font_family.clone())
                    .text_size(px(s.font_size))
                    .line_height(relative(1.5));
                div().absolute().top_0().bottom_0().right_0().left(px(-GUTTER_SHIFT)).child(editor).into_any_element()
            }
            None => div().size_full().flex().items_center().justify_center().tw_sm().text_color(c(tw::Z400)).child(if compact { "Pilih file untuk membukanya" } else { "Pilih file di kiri untuk membukanya" }).into_any_element(),
        };
        let status = cur.map(|f| {
            let can_save = f.dirty && !f.saving;
            div()
                .flex()
                .h_6()
                .flex_none()
                .items_center()
                .gap_4()
                .border_t_1()
                .border_color(ds::border(cx))
                .bg(ds::pick(cx, tw::Z900, tw::Z50))
                .px_3()
                .text_size(px(11.))
                .text_color(ds::pick(cx, tw::Z400, tw::Z500))
                .child(div().min_w_0().flex_1().truncate().font_family(ds::mono_font()).child(format!("{}:{}", self.host, f.path)))
                .when(f.saving, |d| d.child("Menyimpan"))
                .when(!f.saving && f.gone, |d| d.child("Sudah dihapus dari host"))
                // Phones: no cursor, language, line ends or encoding (`max-md:hidden`).
                .when(!compact, |d| {
                    let p = f.state.read(cx).cursor_position();
                    d.child(format!("Baris {}, Kolom {}", p.line + 1, p.character + 1))
                        .child(language_label(&f.state.read(cx).language_name()))
                        .child(if f.crlf { "CRLF" } else { "LF" })
                        .child("UTF-8")
                })
                .child({
                    let wrap = crate::state::settings(cx).editor_wrap;
                    div()
                        .id("code-wrap")
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .when(wrap, |d| d.text_color(ds::pick(cx, tw::Z100, tw::Z900)))
                        .hover(|s| s.text_color(if ds::dark(cx) { c(tw::Z100) } else { c(tw::Z900) }))
                        .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new("Bungkus baris panjang").build(w, cx))
                        .child(ds::icon("text-wrap").size_3p5())
                        .child("Wrap")
                        .on_click(cx.listener(|this, _, w, cx| {
                            let wrap = !crate::state::settings(cx).editor_wrap;
                            crate::state::set_settings(cx, |s| s.editor_wrap = wrap);
                            for f in &this.files {
                                f.state.update(cx, |s, cx| s.set_soft_wrap(wrap, w, cx));
                            }
                            cx.notify();
                        }))
                })
                .child(ds::button_off("code-save", Variant::Ghost, BtnSize::Sm, !can_save, cx).h_5().px_2().child("Simpan").on_click(cx.listener(move |this, _, w, cx| {
                    if can_save {
                        this.save(false, w, cx);
                    }
                })))
        });
        let overlay = self.dialog.clone().map(|(kind, dir)| {
            let title = match &kind {
                DialogKind::File => "File baru",
                DialogKind::Folder => "Folder baru",
                DialogKind::Rename(_) => "Ganti nama",
                DialogKind::Root => "Buka folder",
            };
            let ok = match &kind {
                DialogKind::Rename(_) => "Ganti nama",
                DialogKind::Root => "Buka",
                _ => "Buat",
            };
            let body = div()
                .child(ds::labeled(if kind == DialogKind::Root { "Path folder" } else { "Nama" }, true, ds::input(&self.dialog_input).font_family(ds::mono_font()), None, self.dialog_error.clone().map(SharedString::from), cx))
                .when(matches!(kind, DialogKind::File | DialogKind::Folder), |d| d.child(div().mt_2().truncate().tw_xs().font_family(ds::mono_font()).text_color(c(tw::Z500)).child(format!("di {dir}"))));
            let footer = div()
                .flex()
                .gap_2()
                .child(ds::button("cd-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(cx.listener(|this, _, _, cx| {
                    this.dialog = None;
                    cx.notify();
                })))
                .child(ds::button("cd-ok", Variant::Primary, BtnSize::Md, cx).child(ok).on_click(cx.listener(|this, _, w, cx| this.submit_dialog(w, cx))))
                .into_any_element();
            let weak = cx.entity().downgrade();
            let close: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
                let _ = weak.update(cx, |v, cx| {
                    v.dialog = None;
                    cx.notify();
                });
            });
            ds::modal("code-dialog", title, None, 384., body, Some(footer), close, window, cx).into_any_element()
        });
        div()
            .relative()
            .size_full()
            .flex()
            .bg(ds::page_bg(cx))
            .key_context("FileEditor")
            .on_action(cx.listener(|this, _: &Save, w, cx| this.save(false, w, cx)))
            .on_action(cx.listener(|this, _: &FindInFile, w, cx| this.open_search(w, cx)))
            .on_action(cx.listener(|this, _: &GoToLine, w, cx| this.open_goto(w, cx)))
            .on_action(cx.listener(|this, _: &CloseFile, w, cx| {
                if let Some(ix) = this.current {
                    this.close_file(ix, w, cx);
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.dialog.is_some() {
                    this.dialog = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some((x0, w0)) = this.resizing {
                    let w = (w0 + f32::from(e.position.x - x0)).clamp(160., 600.);
                    crate::state::set_settings(cx, |s| s.editor_explorer_width = w);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.resizing.take().is_some() {
                    cx.notify();
                }
            }))
            // Phones: the explorer goes last, over the editor.
            .when(!compact, |d| d.children(tree.take()))
            .when(!compact, |d| d.child({
                let on = self.resizing.is_some();
                let hl = ds::pick(cx, tw::Z700, tw::Z300);
                div()
                    .id("code-resize")
                    .w_1()
                    .h_full()
                    .flex_none()
                    .cursor_col_resize()
                    .when(on, |d| d.bg(hl))
                    .hover(move |s| s.bg(hl))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                        this.resizing = Some((e.position.x, crate::state::settings(cx).editor_explorer_width));
                        cx.notify();
                    }))
            }))
            .child(div().flex_1().min_w_0().flex().flex_col().children(strip).child(div().relative().flex_1().min_h_0().overflow_hidden().child(editor)).children(panel).children(status))
            .when(compact && self.explorer_open, |d| d.children(tree.take()))
            .children(overlay)
    }
}
