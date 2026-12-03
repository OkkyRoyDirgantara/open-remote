//! The terminal: an SSH shell whose output alacritty_terminal emulates and
//! GPUI draws cell by cell.

pub mod colors;
pub mod tab;
pub mod keys;

use crate::ds::TwText as _;
use std::cell::RefCell;
use std::rc::Rc;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::index::Direction;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, Processor};
use futures::StreamExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_remote::shell::{self, ShellEvent, ShellHandle};
use or_remote::{LogLevel, LogLine};
use or_vault::{Grant, Id, SessionRecord, SessionStatus};

pub use colors::SCHEMES;

use crate::{state, ui};

actions!(terminal, [Copy, Paste, SendTab, SendShiftTab, ZoomIn, ZoomOut, ZoomReset, ClearScreen, SelectAll, Find, CloseFind, SaveOutput]);

const CONTEXT: &str = "Terminal";
/// Space around the terminal on every side (MyRemote's p-1.5).
const PADDING: f32 = 6.;
/// Room xterm.js keeps for its scrollbar at the right (no columns there).
const SCROLLBAR: f32 = 14.;

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-c", Copy, c),
        KeyBinding::new("ctrl-insert", Copy, c),
        KeyBinding::new("cmd-c", Copy, c),
        KeyBinding::new("ctrl-shift-v", Paste, c),
        KeyBinding::new("shift-insert", Paste, c),
        KeyBinding::new("cmd-v", Paste, c),
        KeyBinding::new("tab", SendTab, c),
        KeyBinding::new("shift-tab", SendShiftTab, c),
        KeyBinding::new("ctrl-=", ZoomIn, c),
        KeyBinding::new("ctrl-+", ZoomIn, c),
        KeyBinding::new("ctrl--", ZoomOut, c),
        KeyBinding::new("ctrl-0", ZoomReset, c),
        KeyBinding::new("ctrl-shift-f", Find, c),
        KeyBinding::new("escape", CloseFind, Some("TerminalSearch")),
    ]);
}

/// alacritty's events, collected for the view to handle after parsing.
#[derive(Clone, Default)]
struct Listener(Rc<RefCell<Vec<TermEvent>>>);

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        self.0.borrow_mut().push(event);
    }
}

struct Size {
    columns: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

#[derive(Clone, PartialEq)]
pub enum Status {
    Connecting,
    Ready,
    Closed { reason: String, failed: bool },
}

pub enum TerminalEvent {
    Changed,
    /// The shell opened (for "save login").
    Ready,
    /// "Ganti login": the login was refused; ask for another one.
    ChangeLogin,
}

/// A refused login, as MyRemote recognises it (isAuthFailure).
pub fn is_auth_failure(msg: &str) -> bool {
    let m = msg.to_lowercase();
    ["unable to authenticate", "authentication failed", "permission denied", "username atau password salah"].iter().any(|p| m.contains(p))
}

/// What a terminal connects to.
#[derive(Clone)]
pub struct Target {
    pub host_id: Id,
    pub host_name: String,
    pub grant: Grant,
    pub startup: Option<String>,
}

pub struct TerminalView {
    pub target: Target,
    pub status: Status,
    pub title: String,
    term: Term<Listener>,
    parser: Processor,
    events: Listener,
    shell: Option<ShellHandle>,
    log: Vec<LogLine>,
    focus: FocusHandle,
    cols: usize,
    rows: usize,
    /// Cell size and the grid's top-left corner, from the last layout.
    cell: Size2,
    origin: Point<Pixels>,
    selecting: bool,
    session: Option<Id>,
    search: Option<Search>,
    /// The shell opened at least once (else the connect screen shows).
    pub ever_ready: bool,
    /// The blinking cursor's hidden phase.
    blink_off: bool,
    _blink: Option<Task<()>>,
    show_log: bool,
    /// Sends what is typed here to other terminals too (split panes).
    pub broadcast: Option<std::rc::Rc<dyn Fn(&[u8], &mut App)>>,
    /// Touch screens: typed text gets the key bar's sticky Ctrl/Alt (which
    /// then let go).
    pub typed: Option<std::rc::Rc<dyn Fn(String, &mut App) -> String>>,
    _task: Option<Task<()>>,
}

struct Search {
    input: Entity<InputState>,
    case: bool,
    regex: bool,
    matches: Vec<Match>,
    current: usize,
    error: Option<String>,
}

const MAX_MATCHES: usize = 1000;

#[derive(Clone, Copy, Default)]
struct Size2 {
    w: Pixels,
    h: Pixels,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(target: Target, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let events = Listener::default();
        let config = Config { scrolling_history: state::settings(cx).scrollback.clamp(100, 100_000) as usize, ..Default::default() };
        let term = Term::new(config, &Size { columns: 80, lines: 24 }, events.clone());
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = TerminalView {
            title: target.host_name.clone(),
            target,
            status: Status::Connecting,
            term,
            parser: Processor::new(),
            events,
            shell: None,
            log: Vec::new(),
            focus,
            cols: 80,
            rows: 24,
            cell: Size2::default(),
            origin: Point::default(),
            selecting: false,
            session: None,
            search: None,
            ever_ready: false,
            blink_off: false,
            _blink: None,
            show_log: false,
            broadcast: None,
            typed: None,
            _task: None,
        };
        this.start(cx);
        this._blink = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(530)).await;
                let alive = this
                    .update_in(cx, |this, window, cx| {
                        let on = state::settings(cx).cursor_blink && this.focus.is_focused(window) && this.status == Status::Ready;
                        if on {
                            this.blink_off = !this.blink_off;
                            cx.notify();
                        } else if this.blink_off {
                            this.blink_off = false;
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        }));
        this
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let mut grant = self.target.grant.clone();
        grant.session_id = or_vault::Id::new_v4();
        let ctx = state::remote_context(cx);
        let (handle, mut rx) = shell::start(grant.clone(), ctx, self.cols as u32, self.rows as u32, self.target.startup.clone());
        self.shell = Some(handle);
        self.status = Status::Connecting;
        self.log.clear();
        let rec = SessionRecord {
            id: grant.session_id,
            host_id: Some(self.target.host_id),
            host_name: self.target.host_name.clone(),
            host_address: grant.endpoint.address.clone(),
            protocol: "ssh".into(),
            purpose: "terminal".into(),
            status: SessionStatus::Active,
            close_reason: String::new(),
            bytes_in: 0,
            bytes_out: 0,
            started_at: chrono::Utc::now(),
            ended_at: None,
        };
        self.session = Some(rec.id);
        state::vault(cx).note(|d| or_vault::session_started(d, rec));
        self._task = Some(cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                // Take what has queued up too, then redraw once.
                let mut batch = vec![ev];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                    if batch.len() > 256 {
                        break;
                    }
                }
                if this.update(cx, |this, cx| this.handle(batch, cx)).is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn handle(&mut self, events: Vec<ShellEvent>, cx: &mut Context<Self>) {
        for ev in events {
            match ev {
                ShellEvent::Log(l) => self.log.push(l),
                ShellEvent::Ready => {
                    self.status = Status::Ready;
                    self.ever_ready = true;
                    cx.emit(TerminalEvent::Ready);
                }
                ShellEvent::Output(bytes) => self.parser.advance(&mut self.term, &bytes),
                ShellEvent::Exit { reason, failed } => {
                    if let (Some(id), Some(h)) = (self.session.take(), &self.shell) {
                        let (i, o) = h.counters.get();
                        state::vault(cx).note(|d| or_vault::session_ended(d, id, failed, &reason, i, o));
                    }
                    if self.status == Status::Ready && !failed {
                        let msg = format!("\r\n\x1b[2m[{reason}]\x1b[0m\r\n");
                        self.parser.advance(&mut self.term, msg.as_bytes());
                    }
                    self.status = Status::Closed { reason, failed };
                    self.shell = None;
                }
            }
        }
        // Answers the emulator owes the host (cursor position, colours…).
        let pending: Vec<TermEvent> = self.events.0.borrow_mut().drain(..).collect();
        for e in pending {
            match e {
                TermEvent::PtyWrite(s) => self.write(s.into_bytes()),
                TermEvent::Title(t) => self.title = t,
                TermEvent::ResetTitle => self.title = self.target.host_name.clone(),
                TermEvent::ClipboardStore(_, text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                TermEvent::ColorRequest(i, f) => {
                    let s = colors::scheme(&state::settings(cx).scheme);
                    let c = match i {
                        256 => s.fg,
                        257 => s.bg,
                        _ => s.ansi.get(i).copied().unwrap_or(s.fg),
                    };
                    let rgb = alacritty_terminal::vte::ansi::Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 };
                    self.write(f(rgb).into_bytes());
                }
                _ => {}
            }
        }
        cx.emit(TerminalEvent::Changed);
        cx.notify();
    }

    pub fn write(&mut self, bytes: Vec<u8>) {
        if let Some(s) = &self.shell {
            s.write(bytes);
        }
    }

    /// Types text into the shell (bracketed when the program asked).
    pub fn paste_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.term.mode().contains(TermMode::BRACKETED_PASTE) {
            self.write(format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    /// Why the session ended, when it was a refused login.
    pub fn failure_text(&self) -> Option<String> {
        match &self.status {
            Status::Closed { reason, .. } if is_auth_failure(reason) => Some(reason.clone()),
            _ => None,
        }
    }

    /// Connects again with another login (after "Ganti login").
    pub fn reconnect_with(&mut self, grant: or_vault::Grant, cx: &mut Context<Self>) {
        self.target.grant = grant;
        self.reconnect(cx);
    }

    pub fn reconnect(&mut self, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Closed { .. }) {
            self.parser.advance(&mut self.term, b"\x1b[2J\x1b[3J\x1b[H");
            self.start(cx);
        }
    }

    pub fn close(&mut self) {
        if let Some(s) = self.shell.take() {
            s.close();
        }
    }

    fn resize(&mut self, cols: usize, rows: usize, cell: Size2, origin: Point<Pixels>) {
        self.cell = cell;
        self.origin = origin;
        if (cols, rows) != (self.cols, self.rows) && cols > 1 && rows > 1 {
            self.cols = cols;
            self.rows = rows;
            let history = self.term.grid().history_size();
            self.term.resize(Size { columns: cols, lines: rows });
            self.keep_top_after_reflow(history);
            if let Some(s) = &self.shell {
                s.resize(cols as u32, rows as u32);
            }
        }
    }

    /// Narrowing rewraps long lines; alacritty then pushes the top lines into
    /// the scrollback even when the screen has room below the prompt. xterm.js
    /// (MyRemote) keeps them on screen: take them back while the rows below
    /// the cursor are empty (dropping those rows and growing again pulls lines
    /// from the scrollback).
    fn keep_top_after_reflow(&mut self, history_before: usize) {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let pushed = self.term.grid().history_size().saturating_sub(history_before);
        let (rows, cursor) = (self.term.screen_lines(), self.term.grid().cursor.point.line.0.max(0) as usize);
        let empty_below = (cursor + 1..rows).rev().take_while(|&l| self.term.grid()[Line(l as i32)].is_clear()).count();
        let back = pushed.min(empty_below).min(rows.saturating_sub(cursor + 1));
        if back > 0 && rows > back {
            let columns = self.term.columns();
            self.term.resize(Size { columns, lines: rows - back });
            self.term.resize(Size { columns, lines: rows });
        }
    }

    fn grid_point(&self, pos: Point<Pixels>) -> (GridPoint, Side) {
        let (w, h) = (f32::from(self.cell.w).max(1.), f32::from(self.cell.h).max(1.));
        let x = (f32::from(pos.x - self.origin.x)).max(0.);
        let y = (f32::from(pos.y - self.origin.y)).max(0.);
        let col = ((x / w) as usize).min(self.cols.saturating_sub(1));
        let row = ((y / h) as usize).min(self.rows.saturating_sub(1));
        let side = if (x / w).fract() < 0.5 { Side::Left } else { Side::Right };
        let offset = self.term.grid().display_offset() as i32;
        (GridPoint::new(Line(row as i32 - offset), Column(col)), side)
    }

    /// Copies the selection; true when there was one.
    fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        match self.term.selection_to_string().filter(|t| !t.is_empty()) {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    /// Salin (keys, menu): with MyRemote's "Disalin".
    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_selection(cx) {
            ui::notify_ok(window, cx, "Disalin");
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        self.paste_string(text, window, cx);
    }

    /// Pastes text (asking first for several lines, as the settings say).
    pub fn paste_string(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let lines = text.trim_end_matches(['\n', '\r']).lines().count();
        if lines <= 1 || !state::settings(cx).confirm_multiline_paste {
            self.paste_text(&text);
            return;
        }
        let all: Vec<&str> = text.trim_end_matches(['\n', '\r']).lines().collect();
        let detail = format!("{}{}", all.iter().take(8).copied().collect::<Vec<_>>().join("\n"), if lines > 8 { format!("\n(+{} baris)", lines - 8) } else { String::new() });
        let view = cx.entity().downgrade();
        crate::ui::confirm_detail(window, cx, format!("Tempel {lines} baris?"), "Setiap baris langsung dijalankan.", detail, "Tempel", move |_, cx| {
            let _ = view.update(cx, |t, _| t.paste_text(&text));
        });
    }

    /// A key from the touch key bar, as if typed here.
    pub fn send_key(&mut self, data: &str, cx: &mut Context<Self>) {
        if self.term.grid().display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
        }
        self.term.selection = None;
        self.blink_off = false;
        self.type_bytes(data.as_bytes().to_vec(), cx);
        cx.notify();
    }

    /// Writes typed bytes to the shell and, when broadcasting, to the other
    /// terminals.
    fn type_bytes(&mut self, bytes: Vec<u8>, cx: &mut App) {
        if let Some(b) = self.broadcast.clone() {
            b(&bytes, cx);
        }
        self.write(bytes);
    }

    // --- search -------------------------------------------------------------------------

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = &self.search {
            s.input.update(cx, |i, cx| i.focus(window, cx));
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Cari di terminal"));
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => this.run_search(cx),
            InputEvent::PressEnter { shift, .. } => this.step_search(if *shift { -1 } else { 1 }, cx),
            _ => {}
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        // Start from the selected text, if any.
        if let Some(sel) = self.term.selection_to_string().filter(|s| !s.contains('\n') && !s.is_empty()) {
            input.update(cx, |i, cx| i.set_value(sel, window, cx));
        }
        self.search = Some(Search { input, case: false, regex: false, matches: Vec::new(), current: 0, error: None });
        self.run_search(cx);
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn run_search(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else { return };
        let q = s.input.read(cx).value().to_string();
        s.matches.clear();
        s.error = None;
        s.current = 0;
        if !q.is_empty() {
            let mut pattern = if s.regex { q } else { regex_escape(&q) };
            if !s.case {
                pattern = format!("(?i){pattern}");
            }
            match RegexSearch::new(&pattern) {
                Ok(mut re) => {
                    let grid = self.term.grid();
                    let top = GridPoint::new(Line(-(grid.history_size() as i32)), Column(0));
                    let bottom = GridPoint::new(Line(self.rows as i32 - 1), Column(self.cols.saturating_sub(1)));
                    s.matches = RegexIter::new(top, bottom, Direction::Right, &self.term, &mut re).take(MAX_MATCHES).collect();
                    s.current = s.matches.len().saturating_sub(1);
                }
                Err(_) => s.error = Some("regex tidak valid".into()),
            }
        }
        self.reveal_match();
        cx.notify();
    }

    pub fn step_search(&mut self, dir: isize, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else { return };
        if s.matches.is_empty() {
            return;
        }
        s.current = (s.current as isize + dir).rem_euclid(s.matches.len() as isize) as usize;
        self.reveal_match();
        cx.notify();
    }

    fn reveal_match(&mut self) {
        let Some(m) = self.search.as_ref().and_then(|s| s.matches.get(s.current)).cloned() else { return };
        self.term.scroll_to_point(*m.start());
    }

    /// Everything in the scrollback and on screen, as text.
    pub fn all_text(&self) -> String {
        let grid = self.term.grid();
        let top = GridPoint::new(Line(-(grid.history_size() as i32)), Column(0));
        let bottom = GridPoint::new(Line(self.rows as i32 - 1), Column(self.cols.saturating_sub(1)));
        let text = self.term.bounds_to_string(top, bottom);
        text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_end().to_string() + "\n"
    }

    /// The history record of the running session.
    pub fn session_id(&self) -> Option<Id> {
        self.session
    }

    /// What the terminal shows lately (for the assistant's context): the
    /// last 150 lines.
    pub fn context_text(&self) -> String {
        let all = self.all_text();
        let lines: Vec<&str> = all.lines().collect();
        lines[lines.len().saturating_sub(150)..].join("\n")
    }

    pub fn save_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.all_text();
        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
        let name = format!("{}-{}.txt", self.target.host_name.replace(['/', ':', ' '], "_"), chrono::Local::now().format("%Y%m%d-%H%M%S"));
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let res = std::fs::write(&path, text);
            cx.update(|w, cx| match res {
                Ok(()) => ui::notify_ok(w, cx, format!("Output disimpan ke {}", path.display())),
                Err(e) => ui::notify_error(w, cx, e),
            })
            .ok();
        })
        .detach();
    }

    fn font_size(&self, cx: &App) -> Pixels {
        px(state::settings(cx).font_size.clamp(8., 32.))
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        self.blink_off = false;
        let plain_ctrl = k.modifiers.control && !k.modifiers.shift && !k.modifiers.alt && state::settings(cx).ctrl_copy_paste;
        // Like Windows Terminal: Ctrl+C copies a selection (and interrupts
        // without one), Ctrl+V pastes.
        if plain_ctrl && k.key == "c" && self.term.selection.as_ref().is_some_and(|s| !s.is_empty()) {
            self.copy(window, cx);
            self.term.selection = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if plain_ctrl && k.key == "v" {
            self.paste(window, cx);
            cx.stop_propagation();
            return;
        }
        let app_cursor = self.term.mode().contains(TermMode::APP_CURSOR);
        if let Some(mut bytes) = keys::to_bytes(k, app_cursor) {
            if let (Some(t), Ok(s)) = (self.typed.clone(), std::str::from_utf8(&bytes)) {
                bytes = t(s.to_string(), cx).into_bytes();
            }
            if self.term.grid().display_offset() != 0 {
                self.term.scroll_display(Scroll::Bottom);
            }
            self.term.selection = None;
            self.type_bytes(bytes, cx);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lh = self.cell.h.max(px(1.));
        let lines = (f32::from(e.delta.pixel_delta(lh).y) / f32::from(lh)).round() as i32;
        if lines == 0 {
            return;
        }
        if e.modifiers.control {
            zoom(lines.signum() as f32, cx);
            return;
        }
        let mode = *self.term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let key: &[u8] = if lines > 0 { b"A" } else { b"B" };
            let prefix: &[u8] = if mode.contains(TermMode::APP_CURSOR) { b"\x1bO" } else { b"\x1b[" };
            for _ in 0..lines.unsigned_abs().min(10) {
                self.write([prefix, key].concat());
            }
        } else {
            self.term.scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }

    fn render_terminal(&mut self, focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let font_size = self.font_size(cx);
        let family = SharedString::from(state::settings(cx).font_family.clone());
        let scheme = colors::scheme(&state::settings(cx).scheme).clone();
        let cursor_style = match state::settings(cx).cursor_style.as_str() {
            "bar" => Some(CursorShape::Beam),
            "underline" => Some(CursorShape::Underline),
            _ => None,
        };
        canvas(
            move |bounds, window, cx| {
                let font = Font { family: family.clone(), ..font(family.clone()) };
                let ts = window.text_system();
                let font_id = ts.resolve_font(&font);
                let cw = ts.advance(font_id, font_size, 'm').map(|s| s.width).unwrap_or(font_size * 0.6);
                // xterm.js with lineHeight 1 (MyRemote): a row is the font's own
                // height, ascent plus descent (16px for DejaVu Sans Mono at 14px).
                let lh = (ts.ascent(font_id, font_size) + ts.descent(font_id, font_size).abs()).round().max(font_size);
                let origin = bounds.origin + point(px(PADDING), px(PADDING));
                // Like xterm.js's FitAddon, the scrollbar's width is not used for columns.
                let cols = (f32::from(bounds.size.width - px(PADDING * 2. + SCROLLBAR)) / f32::from(cw)).floor().max(2.) as usize;
                let rows = (f32::from(bounds.size.height - px(PADDING * 2.)) / f32::from(lh)).floor().max(2.) as usize;
                view.update(cx, |v, _| v.resize(cols, rows, Size2 { w: cw, h: lh }, origin));
                let v = view.read(cx);
                build_frame(v, &scheme, &font, font_size, cw, lh, origin, focused, cursor_style, window)
            },
            move |bounds, frame, window, cx| {
                window.paint_quad(fill(bounds, frame.bg));
                for (b, c) in &frame.rects {
                    window.paint_quad(fill(*b, *c));
                }
                for (origin, line) in &frame.lines {
                    let _ = line.paint(*origin, frame.line_height, TextAlign::Left, None, window, cx);
                }
                if let Some((b, c, hollow)) = frame.cursor {
                    if hollow {
                        window.paint_quad(outline(b, c, BorderStyle::Solid));
                    } else {
                        window.paint_quad(fill(b, c));
                    }
                }
            },
        )
        .size_full()
    }

    /// MyRemote's ConnectScreen: shown until the shell opens.
    fn render_connect_screen(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let auth_failed = matches!(&self.status, Status::Closed { reason, .. } if is_auth_failure(reason)) || self.log.iter().any(|l| l.level == LogLevel::Error && is_auth_failure(&l.text));
        use crate::ds::{c, tw};
        if self.ever_ready {
            return None;
        }
        let (failed, ended) = match &self.status {
            Status::Closed { failed, .. } => (*failed, true),
            _ => (false, false),
        };
        let reason = match &self.status {
            Status::Closed { reason, .. } => reason.clone(),
            _ => String::new(),
        };
        let show_log = self.show_log || ended;
        let last = self.log.last().map(|l| l.text.clone()).unwrap_or_else(|| "Menyiapkan koneksi".into());
        let hint = or_remote::log::explain(&reason);
        let screen_btn = |id: &'static str, icon: &str, label: &str| {
            div()
                .id(id)
                .flex()
                .h_8()
                .items_center()
                .gap_1p5()
                .rounded(px(6.))
                .bg(c(tw::Z800))
                .px_2p5()
                .tw_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(tw::Z200))
                .border_1()
                .border_color(c(tw::Z700))
                .cursor_pointer()
                .hover(|s| s.bg(c(tw::Z700)).text_color(c(tw::WHITE)))
                .child(crate::ds::icon(icon).size_3p5())
                .child(label.to_string())
        };
        let log_text: String = self.log.iter().map(|l| format!("{:>6} ms  {}", l.at_ms, l.text)).collect::<Vec<_>>().join("\n");
        Some(
            div()
                .id("connect-screen")
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                // Centered from sm up; on a narrow window it starts at the top.
                .when(!crate::ds::below_sm(), |d| d.justify_center())
                .overflow_y_scroll()
                .bg(c(tw::Z950))
                .px_4()
                .py_8()
                .text_color(c(tw::Z300))
                .child(
                    div()
                        .w_full()
                        .max_w(px(672.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div().flex().size_9().flex_none().items_center().justify_center().rounded(px(8.)).bg(c(tw::Z800)).child(crate::ds::icon(if failed { "triangle-alert" } else if ended { "unplug" } else { "loader-circle" }).size_4().text_color(if failed {
                                        c(tw::ROSE300)
                                    } else {
                                        c(tw::Z300)
                                    })),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(div().truncate().tw_sm().font_weight(FontWeight::MEDIUM).text_color(c(tw::Z100)).child(self.target.host_name.clone()))
                                        .child(div().tw_xs().text_color(c(tw::Z400)).child(if failed {
                                            "Koneksi gagal"
                                        } else if ended {
                                            "Sesi berakhir sebelum terhubung"
                                        } else {
                                            "Menghubungkan"
                                        })),
                                ),
                        )
                        .when(ended, |d| {
                            d.child(
                                div()
                                    .mt_4()
                                    .rounded(px(6.))
                                    .bg(crate::ds::c(0x4c0519).opacity(0.5))
                                    .border_1()
                                    .border_color(gpui_kit::rgb(0x881337))
                                    .p_3()
                                    .tw_sm()
                                    .child(div().text_color(c(tw::ROSE300)).child(if reason.is_empty() { "Koneksi terputus".to_string() } else { reason.clone() }))
                                    .when_some(hint, |d, h| d.child(div().mt_1().text_color(c(tw::Z300)).child(h))),
                            )
                        })
                        .when(!ended && !show_log, |d| d.child(div().mt_4().truncate().tw_xs().font_family(crate::ds::mono_font()).text_color(c(tw::Z400)).child(last)))
                        .when(show_log, |d| {
                            d.child(
                                div()
                                    .id("connect-log")
                                    .mt_4()
                                    .max_h(px(360.))
                                    .overflow_y_scroll()
                                    .rounded(px(6.))
                                    .bg(c(tw::Z900))
                                    .border_1()
                                    .border_color(c(tw::Z800))
                                    .p_3()
                                    .tw_xs()
                                    .font_family(crate::ds::mono_font())
                                    .when(self.log.is_empty(), |d| d.child(div().text_color(c(tw::Z500)).child("Belum ada log")))
                                    .children(self.log.iter().map(|l| {
                                        let (dot, text) = match l.level {
                                            LogLevel::Ok => (c(tw::EMERALD500), c(tw::Z200)),
                                            LogLevel::Warn => (c(tw::AMBER400), c(tw::AMBER300)),
                                            LogLevel::Error => (c(tw::ROSE500), c(tw::ROSE300)),
                                            LogLevel::Info => (c(tw::Z500), c(tw::Z300)),
                                        };
                                        div()
                                            .flex()
                                            .gap_3()
                                            .child(div().w(px(56.)).flex_none().text_right().text_color(c(tw::Z500)).child(format!("{} ms", l.at_ms)))
                                            .child(div().mt(px(7.)).size_1p5().flex_none().rounded_full().bg(dot))
                                            .child(div().min_w_0().text_color(text).child(l.text.clone()))
                                    })),
                            )
                        })
                        .child(
                            div()
                                .mt_4()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .when(ended, |d| d.child(screen_btn("cs-retry", "rotate-ccw", "Hubungkan ulang").on_click(cx.listener(|this, _, _, cx| this.reconnect(cx)))))
                                .when(ended && auth_failed, |d| d.child(screen_btn("cs-login", "key-round", "Ganti login").on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::ChangeLogin)))))
                                .child(screen_btn("cs-log", if show_log { "chevron-up" } else { "chevron-down" }, if show_log { "Sembunyikan log" } else { "Tampilkan log" }).on_click(cx.listener(|this, _, _, cx| {
                                    this.show_log = !this.show_log;
                                    cx.notify();
                                })))
                                .when(show_log && !self.log.is_empty(), |d| {
                                    d.child(screen_btn("cs-copy", "copy", "Salin log").on_click(cx.listener(move |_, _, w, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(log_text.clone()));
                                        ui::notify_ok(w, cx, "Log disalin");
                                    })))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The bar above a pane whose session ended after it opened.
    fn render_closed_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::ds::{c, tw};
        let Status::Closed { reason, failed } = &self.status else { return None };
        if !self.ever_ready {
            return None;
        }
        let failed = *failed;
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_1p5()
                .tw_xs()
                .bg(if failed { gpui_kit::rgb(0x4c0519).into() } else { c(tw::Z800) })
                .text_color(if failed { c(tw::ROSE300) } else { c(tw::Z300) })
                .child(div().min_w_0().flex_1().truncate().child(format!("{}{}", if failed { "Koneksi gagal" } else { "Sesi berakhir" }, if reason.is_empty() { String::new() } else { format!(": {reason}") })))
                .child(crate::ds::button("pane-reconnect", crate::ds::Variant::Secondary, crate::ds::BtnSize::Sm, cx).child(crate::ds::icon("rotate-ccw").size_3p5()).child("Hubungkan ulang").on_click(cx.listener(|this, _, _, cx| this.reconnect(cx))))
                .when(is_auth_failure(reason), |d| {
                    d.child(crate::ds::button("pane-login", crate::ds::Variant::Secondary, crate::ds::BtnSize::Sm, cx).child(crate::ds::icon("key-round").size_3p5()).child("Ganti login").on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalEvent::ChangeLogin))))
                })
                .into_any_element(),
        )
    }

    /// Clears the screen and the scrollback.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.parser.advance(&mut self.term, b"\x1b[3J");
        self.write(vec![0x0c]);
        cx.notify();
    }

    /// Runs a script (snippet) here.
    pub fn run_script(&mut self, script: &str, cx: &mut Context<Self>) {
        let mut s = script.replace("\r\n", "\n").replace('\n', "\r");
        if !s.ends_with('\r') {
            s.push('\r');
        }
        self.type_bytes(s.into_bytes(), cx);
    }

    /// The search bar's state: input, case, regex and the count text.
    pub fn search_info(&self, cx: &App) -> Option<(Entity<InputState>, bool, bool, String)> {
        let se = self.search.as_ref()?;
        let q = se.input.read(cx).value().is_empty();
        let count = if let Some(e) = &se.error {
            e.clone()
        } else if q {
            String::new()
        } else if se.matches.is_empty() {
            "0".to_string()
        } else {
            format!("{}/{}{}", se.current + 1, se.matches.len(), if se.matches.len() >= MAX_MATCHES { "+" } else { "" })
        };
        Some((se.input.clone(), se.case, se.regex, count))
    }

    pub fn toggle_case(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.search.as_mut() {
            s.case = !s.case;
        }
        self.run_search(cx);
    }

    pub fn toggle_regex(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.search.as_mut() {
            s.regex = !s.regex;
        }
        self.run_search(cx);
    }

    /// The connection log.
    pub fn log_lines(&self) -> &[LogLine] {
        &self.log
    }
}

/// What one paint of the terminal draws.
struct Frame {
    bg: Hsla,
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<(Bounds<Pixels>, Hsla, bool)>,
    line_height: Pixels,
}

fn build_frame(
    v: &TerminalView,
    s: &colors::Scheme,
    font: &Font,
    font_size: Pixels,
    cw: Pixels,
    lh: Pixels,
    origin: Point<Pixels>,
    focused: bool,
    cursor_style: Option<CursorShape>,
    window: &mut Window,
) -> Frame {
    let content = v.term.renderable_content();
    let overrides = content.colors;
    let offset = content.display_offset as i32;
    let sel = content.selection;
    // Search matches on screen (the current one stands out).
    let (first, last) = (Line(-offset), Line(v.rows as i32 - 1 - offset));
    let found: Vec<(&Match, bool)> = v
        .search
        .as_ref()
        .map(|se| se.matches.iter().enumerate().filter(|(_, m)| m.end().line >= first && m.start().line <= last).map(|(i, m)| (m, i == se.current)).collect())
        .unwrap_or_default();
    let (hit, hit_now) = (colors::hex(0xe5c07b).opacity(0.45), colors::hex(0xff9e3b));
    let bg_default = colors::hex(s.bg);
    let sel_color = colors::hex(s.selection);
    let mut rects = Vec::new();
    let mut lines = Vec::new();

    struct Run {
        col: usize,
        row: usize,
        text: String,
        fg: Hsla,
        bold: bool,
        italic: bool,
        underline: bool,
        strike: bool,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut bgs: Vec<(usize, usize, usize, Hsla)> = Vec::new(); // row, col start, col end, color

    for cell in content.display_iter {
        let row = (cell.point.line.0 + offset) as usize;
        let col = cell.point.column.0;
        let flags = cell.flags;
        if flags.contains(Flags::WIDE_CHAR_SPACER) || flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let bold = flags.contains(Flags::BOLD);
        let mut fg = colors::resolve(cell.fg, s, overrides, bold);
        let mut bg = colors::resolve(cell.bg, s, overrides, false);
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if flags.contains(Flags::DIM) {
            fg = fg.opacity(0.66);
        }
        if flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        if let Some((_, now)) = found.iter().find(|(m, _)| m.contains(&cell.point)) {
            bg = if *now { hit_now } else { hit };
        }
        let selected = sel.is_some_and(|r| r.contains(cell.point));
        if selected {
            bg = sel_color;
        }
        let width = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        if bg != bg_default {
            match bgs.last_mut() {
                Some((r, _, end, c)) if *r == row && *end == col && *c == bg => *end = col + width,
                _ => bgs.push((row, col, col + width, bg)),
            }
        }
        let ch = cell.c;
        if ch == ' ' || ch == '\0' {
            // Spaces end a run (and cost nothing to draw) unless styled.
            if !flags.intersects(Flags::UNDERLINE | Flags::STRIKEOUT) {
                continue;
            }
        }
        let italic = flags.contains(Flags::ITALIC);
        let underline = flags.intersects(Flags::ALL_UNDERLINES);
        let strike = flags.contains(Flags::STRIKEOUT);
        let extend = runs.last().is_some_and(|r| {
            r.row == row && r.col + r.text.chars().count() == col && width == 1 && r.fg == fg && r.bold == bold && r.italic == italic && r.underline == underline && r.strike == strike
        });
        let mut text = String::new();
        text.push(if ch == '\0' { ' ' } else { ch });
        if let Some(extra) = cell.zerowidth() {
            text.extend(extra);
        }
        if extend {
            runs.last_mut().unwrap().text.push_str(&text);
        } else {
            runs.push(Run { col, row, text, fg, bold, italic, underline, strike });
        }
    }

    for (row, c0, c1, color) in bgs {
        let o = origin + point(cw * c0 as f32, lh * row as f32);
        rects.push((Bounds::new(o, size(cw * (c1 - c0) as f32, lh)), color));
    }
    let ts = window.text_system().clone();
    for r in runs {
        let mut f = font.clone();
        if r.bold {
            f.weight = FontWeight::BOLD;
        }
        if r.italic {
            f.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: r.text.len(),
            font: f,
            color: r.fg,
            background_color: None,
            underline: r.underline.then(|| UnderlineStyle { thickness: px(1.), color: Some(r.fg), wavy: false }),
            strikethrough: r.strike.then(|| StrikethroughStyle { thickness: px(1.), color: Some(r.fg) }),
        };
        let shaped = ts.shape_line(SharedString::from(r.text), font_size, &[run], Some(cw));
        lines.push((origin + point(cw * r.col as f32, lh * r.row as f32), shaped));
    }

    let mut cursor = None;
    let mut c = content.cursor;
    if let (Some(style), CursorShape::Block) = (cursor_style, c.shape) {
        c.shape = style;
    }
    if c.shape != CursorShape::Hidden && v.status == Status::Ready && !(focused && v.blink_off) {
        let row = c.point.line.0 + offset;
        if row >= 0 && (row as usize) < v.rows {
            let o = origin + point(cw * c.point.column.0 as f32, lh * row as f32);
            let color = colors::hex(s.cursor);
            let b = match (focused, c.shape) {
                (true, CursorShape::Beam) => Bounds::new(o, size(px(2.), lh)),
                (true, CursorShape::Underline) => Bounds::new(o + point(px(0.), lh - px(2.)), size(cw, px(2.))),
                _ => Bounds::new(o, size(cw, lh)),
            };
            let hollow = !focused || c.shape == CursorShape::HollowBlock;
            cursor = Some((b, if hollow { color } else { color.opacity(0.75) }, hollow));
        }
    }
    Frame { bg: bg_default, rects, lines, cursor, line_height: lh }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let view = cx.entity().downgrade();
        let snippets = state::read(cx, |d| d.snippets.iter().map(|s| (s.name.clone(), s.script.clone())).collect::<Vec<_>>());
        let term_el = div()
            .id("terminal")
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &Copy, w, cx| this.copy(w, cx)))
            .on_action(cx.listener(|this, _: &Paste, w, cx| this.paste(w, cx)))
            .on_action(cx.listener(|this, _: &SendTab, _, cx| this.type_bytes(b"\t".to_vec(), cx)))
            .on_action(cx.listener(|this, _: &SendShiftTab, _, cx| this.type_bytes(b"\x1b[Z".to_vec(), cx)))
            .on_action(cx.listener(|this, _: &Find, w, cx| this.open_search(w, cx)))
            .on_action(cx.listener(|this, _: &CloseFind, w, cx| this.close_search(w, cx)))
            .on_action(cx.listener(|this, _: &SaveOutput, w, cx| this.save_output(w, cx)))
            .on_action(cx.listener(|_, _: &ZoomIn, _, cx| zoom(1., cx)))
            .on_action(cx.listener(|_, _: &ZoomOut, _, cx| zoom(-1., cx)))
            .on_action(cx.listener(|_, _: &ZoomReset, _, cx| state::set_settings(cx, |s| s.font_size = 14.)))
            .on_action(cx.listener(|this, _: &ClearScreen, _, cx| this.clear(cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                let top = GridPoint::new(Line(-(this.term.grid().history_size() as i32)), Column(0));
                let bottom = GridPoint::new(Line(this.rows as i32 - 1), Column(this.cols.saturating_sub(1)));
                let mut s = Selection::new(SelectionType::Simple, top, Side::Left);
                s.update(bottom, Side::Right);
                this.term.selection = Some(s);
                cx.notify()
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    let (p, side) = this.grid_point(e.position);
                    let ty = match e.click_count {
                        2 => SelectionType::Semantic,
                        3 => SelectionType::Lines,
                        _ => SelectionType::Simple,
                    };
                    this.term.selection = Some(Selection::new(ty, p, side));
                    this.selecting = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.selecting && e.pressed_button == Some(MouseButton::Left) {
                    let (p, side) = this.grid_point(e.position);
                    if let Some(s) = this.term.selection.as_mut() {
                        s.update(p, side);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.selecting = false;
                    if this.term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                        this.term.selection = None;
                    } else if state::settings(cx).copy_on_select {
                        this.copy_selection(cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    if !state::settings(cx).middle_click_paste {
                        return;
                    }
                    // The primary selection is X11's and Wayland's; elsewhere the terminal's own.
                    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                    let primary = cx.read_from_primary().and_then(|c| c.text());
                    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
                    let primary: Option<String> = None;
                    if let Some(t) = primary.or_else(|| this.term.selection_to_string()) {
                        this.paste_text(&t);
                    }
                }),
            )
            .on_scroll(cx.listener(Self::on_scroll))
            .child(self.render_terminal(focused, cx));
        // Right click: the menu, or copy a selection / paste (settings).
        let term_el: AnyElement = if state::settings(cx).right_click == "paste" {
            term_el
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        if this.term.selection.as_ref().is_some_and(|s| !s.is_empty()) {
                            this.copy(window, cx);
                            this.term.selection = None;
                            cx.notify();
                        } else {
                            this.paste(window, cx);
                        }
                    }),
                )
                .into_any_element()
        } else {
            term_el            .context_menu(move |menu, _, _| {
                let v = view.clone();
                let mut menu = menu
                    .min_w(px(192.))
                    .item(crate::ds::menu_item("copy", "Salin").action(Box::new(Copy)))
                    .item(crate::ds::menu_item("clipboard-paste", "Tempel").action(Box::new(Paste)))
                    .item(crate::ds::menu_item("text-select", "Pilih semua").action(Box::new(SelectAll)))
                    .separator()
                    .item(crate::ds::menu_item("search", "Cari").action(Box::new(Find)))
                    .item(crate::ds::menu_item("eraser", "Bersihkan layar").action(Box::new(ClearScreen)))
                    .item(crate::ds::menu_item("download", "Simpan output").action(Box::new(SaveOutput)));
                if !snippets.is_empty() {
                    menu = menu.separator().label("Jalankan snippet");
                    for (name, script) in snippets.iter().cloned() {
                        let v = v.clone();
                        menu = menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                            let script = script.clone();
                            let _ = v.update(cx, |t, _| {
                                let mut s = script.replace("\r\n", "\n").replace('\n', "\r");
                                if !s.ends_with('\r') {
                                    s.push('\r');
                                }
                                t.write(s.into_bytes());
                            });
                        }));
                    }
                }
                menu
            })
                .into_any_element()
        };
        let scheme_bg = colors::hex(colors::scheme(&state::settings(cx).scheme).bg);
        let bar = self.render_closed_bar(cx);
        let screen = self.render_connect_screen(cx);
        div().size_full().flex().flex_col().bg(scheme_bg).children(bar).child(div().relative().flex_1().min_h_0().flex().child(term_el).children(screen))
    }
}

/// Changes the terminal font size (all terminals, like MyRemote).
fn zoom(d: f32, cx: &mut App) {
    state::set_settings(cx, |s| s.font_size = (s.font_size + d).clamp(8., 32.));
}

/// Escapes regex metacharacters (a plain-text search).
fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Lists the colour schemes for the settings page: (name, label).
pub fn scheme_choices() -> Vec<(&'static str, &'static str)> {
    SCHEMES.iter().map(|s| (s.name, s.label)).collect()
}
