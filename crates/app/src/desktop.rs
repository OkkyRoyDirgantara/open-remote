//! Remote desktops (RDP and VNC): the remote screen scaled into the tab,
//! mouse, keyboard (text as Unicode, so any keyboard layout works),
//! two-way clipboard, Ctrl+Alt+Del, the Windows key and fullscreen.

use crate::ds::TwText as _;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui_kit::component::button::*;
use gpui_kit::component::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use or_remote::desktop::{self as rd, Button as RButton, DesktopEvent, DesktopInput};
use or_remote::pointer::PointerShape;
use or_remote::vnc::DesktopHandle;
use or_remote::LogLine;
use or_vault::grant::SessionKind;
use or_vault::{Grant, Id, SessionRecord, SessionStatus};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::tooltip::Tooltip;

use crate::ds::{self, BtnSize, Variant, tw};
use crate::terminal::keys::Mods;
use crate::touch_pointer::{self as tp, TouchPointer};
use crate::terminal::Status;
use crate::{state, ui};

actions!(desktop, [SendTab, SendShiftTab]);

const CONTEXT: &str = "Desktop";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("tab", SendTab, Some(CONTEXT)), KeyBinding::new("shift-tab", SendShiftTab, Some(CONTEXT))]);
}

pub enum DesktopViewEvent {
    Changed,
    Ready,
    /// The user takes the desktop back from the AI.
    AiReleased { session: String },
    /// The user closes the AI's desktop.
    AiClose,
    /// "Tutup tab" of the ended-session banner.
    Close,
}

/// A desktop an AI controls.
pub struct AiControl {
    pub agent: String,
    pub session: String,
    /// What it did last.
    pub action: String,
    /// The AI's pointer, in screenshot pixels.
    pub cursor: Option<(u32, u32)>,
}

pub struct DesktopTarget {
    pub host_id: Id,
    pub host_name: String,
    pub grant: Grant,
}

pub struct DesktopView {
    pub target: DesktopTarget,
    pub status: Status,
    log: Vec<LogLine>,
    handle: Option<DesktopHandle>,
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    remote: (u32, u32),
    /// Where the remote screen was painted (for pointer mapping).
    dest: Bounds<Pixels>,
    view: gpui_kit::Size<Pixels>,
    last_resize: Option<(u16, u16, Instant)>,
    fit: bool,
    focus: FocusHandle,
    modifiers: Modifiers,
    pressed: HashSet<String>,
    /// The last clipboard text seen on either side, so it is not echoed back.
    last_clip: Option<String>,
    session: Option<Id>,
    /// Set while an AI controls this desktop.
    pub ai: Option<AiControl>,
    /// The latest screen (kept only while an AI controls it).
    last_frame: Option<rd::Frame>,
    /// Frames received (the AI waits until the screen settles).
    pub frames: u64,
    /// VNC: the user's input is not sent.
    view_only: bool,
    /// RDP: characters typed go as Unicode (non-US layouts) instead of key
    /// codes (MyRemote's "Keyboard Unicode", off at first).
    unicode: bool,
    /// RDP: files the remote copied, and a transfer's progress text.
    remote_files: usize,
    progress: String,
    /// "Ukuran lain": width and height being typed, and an error.
    size_dialog: Option<(Entity<InputState>, Entity<InputState>, Option<String>)>,
    /// The remote pointer's shape, shown as this machine's cursor.
    pointer: PointerShape,
    /// Touch screens: a finger as the mouse (trackpad or direct), where it
    /// last put the remote pointer, and its long-press timer.
    tp: TouchPointer,
    touch_at: (u16, u16),
    /// Touch screens, RDP: two fingers zoom the remote screen in (1x to 4x).
    zoom: Zoom,
    /// Wheel notches not sent yet (fractions of 20px).
    scroll_acc: (f32, f32),
    /// Touch screens, VNC at its real size: a finger drags the view around
    /// (noVNC's dragViewport), by this much, and where it was last.
    pan: (f32, f32),
    pan_last: Option<Point<Pixels>>,
    /// Where the remote screen's box is (window coordinates).
    screen: Bounds<Pixels>,
    _long_press: Option<Task<()>>,
    /// The key bar's sticky Ctrl and Alt, and the bar brought back on a
    /// short screen.
    key_mods: Mods,
    bar_wanted: bool,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<DesktopViewEvent> for DesktopView {}

impl Focusable for DesktopView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DesktopView {
    pub fn new(target: DesktopTarget, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let view_only = target.grant.kind == SessionKind::Vnc && target.grant.endpoint.options.view_only;
        // Phones move a cursor like a trackpad, tablets point (RDP; VNC points).
        let mode = if ds::compact() && target.grant.kind == SessionKind::Rdp { tp::Mode::Trackpad } else { tp::Mode::Direct };
        let mut this = DesktopView {
            target,
            status: Status::Connecting,
            log: Vec::new(),
            handle: None,
            image: None,
            stale: Vec::new(),
            remote: (0, 0),
            dest: Bounds::default(),
            view: window.viewport_size(),
            last_resize: None,
            fit: true,
            focus,
            modifiers: Modifiers::default(),
            pressed: HashSet::new(),
            last_clip: cx.read_from_clipboard().and_then(|c| c.text()),
            session: None,
            ai: None,
            last_frame: None,
            frames: 0,
            view_only,
            unicode: false,
            remote_files: 0,
            progress: String::new(),
            size_dialog: None,
            pointer: PointerShape::Arrow,
            tp: TouchPointer::new(mode),
            touch_at: (0, 0),
            zoom: Zoom::default(),
            scroll_acc: (0., 0.),
            pan: (0., 0.),
            pan_last: None,
            screen: Bounds::default(),
            _long_press: None,
            key_mods: Mods::default(),
            bar_wanted: false,
            _tasks: Vec::new(),
        };
        this.start(window, cx);
        this
    }

    pub fn kind(&self) -> SessionKind {
        self.target.grant.kind
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut grant = self.target.grant.clone();
        grant.session_id = Id::new_v4();
        grant.endpoint.options.view_only = false;
        let ctx = state::remote_context(cx);
        // The first size: the window less the sidebar and tab bar.
        let vp = window.viewport_size();
        let (w, h) = match self.fixed_size(window, cx) {
            Some(s) => s,
            // The tab's size once laid out (reconnecting), else the window
            // less the tab strip, the toolbar and an open assistant.
            None if self.dest.size.width > px(0.) => ((f32::from(self.view.width) as u16) & !1, f32::from(self.view.height) as u16),
            None => {
                let panel = if crate::ai::hub(cx).read(cx).open { 400. } else { 0. };
                (((f32::from(vp.width) - panel).max(640.) as u16) & !1, (f32::from(vp.height) - 76.).max(480.) as u16)
            }
        };
        let (handle, mut rx) = match grant.kind {
            SessionKind::Rdp => or_remote::rdp::start(grant.clone(), ctx, w & !1, h),
            _ => or_remote::vnc::start(grant.clone(), ctx),
        };
        self.handle = Some(handle);
        self.status = Status::Connecting;
        self.log.clear();
        let rec = SessionRecord {
            id: grant.session_id,
            host_id: Some(self.target.host_id),
            host_name: self.target.host_name.clone(),
            host_address: grant.endpoint.address.clone(),
            protocol: grant.kind.key().into(),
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
        let events = cx.spawn_in(window, async move |this, cx| {
            while let Some(ev) = rx.next().await {
                let mut batch = vec![ev];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                if this.update_in(cx, |this, window, cx| this.handle_events(batch, window, cx)).is_err() {
                    break;
                }
            }
        });
        // Local copies reach the remote clipboard (checked while the tab is focused).
        let clip = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(800)).await;
                let alive = this
                    .update_in(cx, |this, window, cx| {
                        if this.status == Status::Ready && this.focus.contains_focused(window, cx) {
                            this.sync_clipboard(cx);
                        }
                        !matches!(this.status, Status::Closed { .. })
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        });
        self._tasks = vec![events, clip];
        cx.notify();
    }

    fn sync_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        if self.last_clip.as_deref() != Some(text.as_str()) {
            self.last_clip = Some(text.clone());
            self.send(DesktopInput::ClipboardText(text));
        }
    }

    fn handle_events(&mut self, events: Vec<DesktopEvent>, window: &mut Window, cx: &mut Context<Self>) {
        let mut frame = None;
        for ev in events {
            match ev {
                DesktopEvent::Log(l) => self.log.push(l),
                DesktopEvent::Ready { width, height } => {
                    self.remote = (width, height);
                    if self.status != Status::Ready {
                        self.status = Status::Ready;
                        cx.emit(DesktopViewEvent::Ready);
                        // Offer what is on the local clipboard now.
                        if let Some(t) = self.last_clip.clone() {
                            self.send(DesktopInput::ClipboardText(t));
                        }
                    }
                }
                DesktopEvent::Frame(f) => {
                    self.frames += 1;
                    if self.ai.is_some() {
                        self.last_frame = Some(f.clone());
                    }
                    frame = Some(f)
                }
                DesktopEvent::ClipboardText(t) => {
                    if self.last_clip.as_deref() != Some(t.as_str()) {
                        self.last_clip = Some(t.clone());
                        cx.write_to_clipboard(ClipboardItem::new_string(t));
                    }
                }
                DesktopEvent::Bell => {}
                DesktopEvent::Pointer(shape) => self.pointer = shape,
                DesktopEvent::RemoteFiles(n) => self.remote_files = n,
                DesktopEvent::Transfer(t) => self.progress = t,
                DesktopEvent::Downloaded(res) => match res {
                    Ok(n) => ui::notify_ok(window, cx, format!("{n} file diunduh")),
                    Err(e) => ui::notify_error(window, cx, e),
                },
                DesktopEvent::Closed { reason, failed } => {
                    if let Some(id) = self.session.take() {
                        state::vault(cx).note(|d| or_vault::session_ended(d, id, failed, &reason, 0, 0));
                    }
                    self.status = Status::Closed { reason, failed };
                    self.handle = None;
                }
            }
        }
        if let Some(f) = frame {
            self.remote = (f.width, f.height);
            let data = Arc::try_unwrap(f.bgra).unwrap_or_else(|a| (*a).clone());
            if let Some(buf) = image::RgbaImage::from_raw(f.width, f.height, data) {
                let img = Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buf)]));
                if let Some(old) = self.image.replace(img) {
                    self.stale.push(old);
                }
            }
        }
        for old in self.stale.drain(..) {
            let _ = window.drop_image(old);
        }
        cx.emit(DesktopViewEvent::Changed);
        cx.notify();
    }

    /// Input from the user (not sent in view-only mode).
    fn send_user(&self, input: DesktopInput) {
        if !self.view_only {
            self.send(input);
        }
    }

    fn send(&self, input: DesktopInput) {
        if let Some(h) = &self.handle {
            h.send(input);
        }
    }

    /// The history record of the running session.
    pub fn session_id(&self) -> Option<Id> {
        self.session
    }

    /// Input from the AI.
    pub fn send_input(&self, input: DesktopInput) {
        self.send(input);
    }

    /// The latest screen, for the AI's screenshots.
    pub fn ai_frame(&self) -> Option<rd::Frame> {
        self.last_frame.clone()
    }

    pub fn remote_size(&self) -> (u32, u32) {
        self.remote
    }

    /// Notes what the AI does (shown above the desktop).
    pub fn ai_note(&mut self, action: &str, cx: &mut Context<Self>) {
        if let Some(ai) = self.ai.as_mut() {
            ai.action = action.to_string();
            cx.notify();
        }
    }

    /// MyRemote's AiDesktopBar: who controls it, what it did last, and
    /// the user's way to take over or close it.
    fn render_ai_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ai = self.ai.as_ref()?;
        let bar_btn = |id: &'static str, icon: &str, label: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .rounded(px(6.))
                .px_2()
                .py_1()
                .cursor_pointer()
                .text_color(ds::c(tw::Z100))
                .hover(|s| s.bg(ds::c(tw::Z700)))
                .child(ds::icon(icon).size_3p5())
                .child(label)
        };
        Some(
            div()
                .flex()
                .h_9()
                .flex_none()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(ds::c(tw::Z800))
                .bg(ds::c(tw::Z900))
                .px_3()
                .tw_xs()
                .text_color(ds::c(tw::Z300))
                .child(ds::icon("bot").size_4().flex_none().text_color(ds::c(tw::Z100)))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(ds::c(tw::Z100)).child("Dikendalikan AI"))
                .child(div().flex_none().truncate().text_color(ds::c(tw::Z400)).child(ai.agent.clone()))
                .child(div().flex_1().min_w_0().truncate().font_family(ds::mono_font()).text_color(ds::c(tw::Z400)).child(ai.action.clone()))
                .child(
                    bar_btn("ai-release", "hand", "Ambil alih").tooltip(|w, cx| Tooltip::new("AI berhenti, desktop tetap terbuka untuk Anda").build(w, cx)).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ai) = this.ai.take() {
                            this.last_frame = None;
                            cx.emit(DesktopViewEvent::AiReleased { session: ai.session });
                            cx.notify();
                        }
                    })),
                )
                .child(bar_btn("ai-close", "x", "Tutup").tooltip(|w, cx| Tooltip::new("Tutup desktop ini").build(w, cx)).on_click(cx.listener(|_, _, _, cx| cx.emit(DesktopViewEvent::AiClose))))
                .into_any_element(),
        )
    }

    /// Above a closed session: what happened, reconnect, close the tab.
    fn render_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Status::Closed { reason, failed } = &self.status else { return None };
        let dk = ds::dark(cx);
        let (border, bg, fg) = match (*failed, dk) {
            (true, true) => (0x4c0519, 0x2a0a12, 0xfecdd3),
            (true, false) => (0xfecdd3, 0xfff1f2, 0x9f1239),
            (false, true) => (tw::Z800, tw::Z900, tw::Z300),
            (false, false) => (tw::Z200, tw::Z50, tw::Z700),
        };
        let what = if *failed { "Koneksi gagal" } else { "Sesi berakhir" };
        let text = if reason.is_empty() { what.to_string() } else { format!("{what}: {reason}") };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .border_b_1()
                .border_color(ds::c(border))
                .bg(ds::c(bg))
                .px_4()
                .py_2()
                .tw_sm()
                .text_color(ds::c(fg))
                .child(div().flex_1().min_w_0().child(text))
                .child(ds::button("desk-reconnect", Variant::Secondary, BtnSize::Sm, cx).child(ds::icon("rotate-ccw").size_4()).child("Hubungkan ulang").on_click(cx.listener(|this, _, w, cx| this.reconnect(w, cx))))
                .child(ds::button("desk-close-tab", Variant::Ghost, BtnSize::Sm, cx).child("Tutup tab").on_click(cx.listener(|_, _, _, cx| cx.emit(DesktopViewEvent::Close))))
                .into_any_element(),
        )
    }

    /// The size picked for this host: "" (automatic), "device" or "WxH".
    fn size_choice(&self) -> String {
        self.target.grant.endpoint.options.resolution.trim().to_string()
    }

    /// This screen in its own pixels.
    fn device_size(window: &Window, cx: &App) -> (u16, u16) {
        let scale = window.scale_factor();
        window.display(cx).map_or((1920, 1080), |d| {
            let s = d.bounds().size;
            let w = ((f32::from(s.width) * scale) as u16).clamp(200, 8192);
            ((w - w % 2), ((f32::from(s.height) * scale) as u16).clamp(200, 8192))
        })
    }

    /// The size the choice fixes (None: automatic).
    fn fixed_size(&self, window: &Window, cx: &App) -> Option<(u16, u16)> {
        let c = self.size_choice();
        if c == "device" {
            return Some(Self::device_size(window, cx));
        }
        // Phones: RDP's automatic size is 1280x800, not the small window.
        if (c.is_empty() || c == "auto") && self.kind() == SessionKind::Rdp && crate::ds::phone() {
            return Some((1280, 800));
        }
        or_remote::rdp::parse_resolution(&c).map(|(w, h)| (w - w % 2, h))
    }

    fn choice_label(&self) -> String {
        match self.size_choice().as_str() {
            "" | "auto" => "Otomatis".into(),
            "device" => "Layar perangkat".into(),
            c => c.to_string(),
        }
    }

    /// "Kirim file": files put on the remote clipboard (paste them there).
    fn send_files(&mut self, paths: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<std::path::PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        if files.is_empty() {
            return;
        }
        let n = files.len();
        self.send(DesktopInput::SendFiles(files));
        ui::notify_ok(window, cx, format!("{n} file siap: tekan Ctrl+V di remote"));
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Kirim".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update_in(cx, |this, w, cx| this.send_files(paths, w, cx));
        })
        .detach();
    }

    /// "Unduh N file": the remote's copied files into a folder.
    fn download_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Simpan ke folder".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, _| this.send(DesktopInput::DownloadFiles(dir)));
        })
        .detach();
    }

    /// Keeps the pick with the host and asks the remote for it.
    fn pick_size(&mut self, choice: String, window: &mut Window, cx: &mut Context<Self>) {
        let (host, proto) = (self.target.host_id, self.kind().host_protocol());
        let stored = if choice == "auto" { String::new() } else { choice.clone() };
        let saved = stored.clone();
        let _ = state::update(cx, move |d| {
            if let Some(p) = d.hosts.iter_mut().find(|h| h.id == host).and_then(|h| h.protocols.iter_mut().find(|p| p.protocol == proto)) {
                p.options.resolution = saved;
            }
            Ok(())
        });
        self.target.grant.endpoint.options.resolution = stored;
        if self.status != Status::Ready || self.kind() != SessionKind::Rdp {
            return cx.notify();
        }
        self.last_resize = None;
        let Some(want) = self.fixed_size(window, cx) else {
            // Automatic: the next layout sends the tab's size.
            return cx.notify();
        };
        self.send(DesktopInput::Resize { width: want.0, height: want.1 });
        // Servers without dynamic resizing keep their size until the next connect.
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update_in(cx, |this, w, cx| {
                if this.status == Status::Ready && this.remote != (want.0 as u32, want.1 as u32) {
                    ui::notify_error(w, cx, format!("Server tidak mengganti resolusi saat tersambung. Tutup lalu buka lagi sesi ini untuk memakai {}x{}.", want.0, want.1));
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn ask_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (w, h) = self.fixed_size(window, cx).unwrap_or_else(|| Self::device_size(window, cx));
        let wi = cx.new(|cx| InputState::new(window, cx).default_value(w.to_string()));
        let hi = cx.new(|cx| InputState::new(window, cx).default_value(h.to_string()));
        wi.update(cx, |i, cx| i.focus(window, cx));
        for i in [&wi, &hi] {
            cx.subscribe_in(i, window, |this, _, ev: &InputEvent, w, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.submit_size(w, cx);
                }
            })
            .detach();
        }
        self.size_dialog = Some((wi, hi, None));
        cx.notify();
    }

    fn submit_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((wi, hi, err)) = self.size_dialog.as_mut() else { return };
        let text = format!("{}x{}", wi.read(cx).value().trim(), hi.read(cx).value().trim());
        match or_remote::rdp::parse_resolution(&text) {
            Some((w, h)) => {
                self.size_dialog = None;
                self.pick_size(format!("{}x{h}", w - w % 2), window, cx);
            }
            None => {
                *err = Some("Lebar dan tinggi 200 sampai 8192 piksel".into());
                cx.notify();
            }
        }
    }

    fn render_size_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (wi, hi, err) = self.size_dialog.as_ref()?;
        let me = cx.entity().downgrade();
        let close: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::new(move |_, cx| {
            let _ = me.update(cx, |this, cx| {
                this.size_dialog = None;
                cx.notify();
            });
        });
        let c2 = close.clone();
        let body = div()
            .grid()
            .grid_cols(2)
            .gap_3()
            .child(ds::labeled("Lebar", true, ds::input(wi).into_any_element(), None, None, cx))
            .child(ds::labeled("Tinggi", true, ds::input(hi).into_any_element(), None, None, cx))
            .when_some(err.clone(), |d, e| d.child(div().col_span(2).tw_sm().text_color(ds::c(tw::ROSE600)).child(e)));
        let footer = div()
            .flex()
            .gap_2()
            .child(ds::button("size-cancel", Variant::Secondary, BtnSize::Md, cx).child("Batal").on_click(move |_, w, cx| c2(w, cx)))
            .child(ds::button("size-apply", Variant::Primary, BtnSize::Md, cx).child("Pakai").on_click(cx.listener(|this, _, w, cx| this.submit_size(w, cx))))
            .into_any_element();
        Some(ds::modal("desk-size", "Ukuran desktop", None, 384., body, Some(footer), close, window, cx).into_any_element())
    }

    pub fn close(&mut self) {
        self.send(DesktopInput::Close);
    }

    pub fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Closed { .. }) {
            self.start(window, cx);
        }
    }

    /// A window position in remote pixels, if it is on the remote screen.
    fn remote_point(&self, p: Point<Pixels>) -> Option<(u16, u16)> {
        let p = self.zoom.unzoom(self.screen.origin, p);
        let d = self.dest;
        if self.remote.0 == 0 || d.size.width <= px(0.) || !d.contains(&p) {
            return None;
        }
        let x = f32::from(p.x - d.origin.x) / f32::from(d.size.width) * self.remote.0 as f32;
        let y = f32::from(p.y - d.origin.y) / f32::from(d.size.height) * self.remote.1 as f32;
        Some((x.clamp(0., self.remote.0 as f32 - 1.) as u16, y.clamp(0., self.remote.1 as f32 - 1.) as u16))
    }

    fn on_layout(&mut self, bounds: Bounds<Pixels>) {
        if bounds.size != self.view {
            self.zoom = self.zoom.clamped(bounds.size);
        }
        self.view = bounds.size;
        self.screen = bounds;
        let (rw, rh) = (self.remote.0 as f32, self.remote.1 as f32);
        if rw == 0. {
            return;
        }
        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let scale = if self.fit { (bw / rw).min(bh / rh) } else { 1. };
        let (w, h) = (rw * scale, rh * scale);
        let origin = place(bounds, w, h, if self.fit { (0., 0.) } else { self.pan });
        self.dest = Bounds::new(origin, size(px(w), px(h)));
        // RDP with an automatic resolution follows the tab's size.
        if self.kind() == SessionKind::Rdp && self.status == Status::Ready && !crate::ds::phone() && or_remote::rdp::parse_resolution(&self.target.grant.endpoint.options.resolution).is_none() {
            let want = ((bw as u16) & !1, bh as u16);
            let differs = (want.0 as u32, want.1 as u32) != self.remote;
            let settled = self.last_resize.is_none_or(|(w, h, at)| (w, h) != want || at.elapsed() > Duration::from_secs(3));
            if differs && settled && want.0 >= 200 && want.1 >= 200 {
                self.last_resize = Some((want.0, want.1, Instant::now()));
                self.send(DesktopInput::Resize { width: want.0, height: want.1 });
            }
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let k = &e.keystroke;
        let m = &k.modifiers;
        // The key bar's sticky Ctrl/Alt go with the next key, which needs its
        // key code (a shortcut); then they let go.
        if (self.key_mods.ctrl || self.key_mods.alt) && !m.control && !m.alt && !m.platform && !matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform") {
            if let Some(key) = rd::key(&k.key) {
                self.press_with(key, cx);
            } else {
                self.key_mods = Mods::default();
                cx.notify();
            }
            return;
        }
        let text = k.key_char.clone().filter(|t| !t.is_empty() && !t.chars().any(|c| c.is_control()));
        // VNC sends characters as keysyms; RDP as key codes unless Unicode is on.
        let as_text = self.kind() != SessionKind::Rdp || self.unicode || rd::key(&k.key).is_none();
        if let Some(t) = text.filter(|_| !m.control && !m.alt && !m.platform && as_text) {
            self.send_user(DesktopInput::Text(t));
            return;
        }
        if let Some(key) = rd::key(&k.key) {
            self.pressed.insert(k.key.clone());
            self.send_user(DesktopInput::Key { key, down: true });
        }
    }

    fn on_key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.pressed.remove(&e.keystroke.key)
            && let Some(key) = rd::key(&e.keystroke.key)
        {
            self.send(DesktopInput::Key { key, down: false });
        }
    }

    fn on_modifiers(&mut self, e: &ModifiersChangedEvent, _: &mut Window, _: &mut Context<Self>) {
        let (old, new) = (self.modifiers, e.modifiers);
        for (was, is, key) in [(old.control, new.control, rd::CONTROL), (old.shift, new.shift, rd::SHIFT), (old.alt, new.alt, rd::ALT), (old.platform, new.platform, rd::SUPER)] {
            if was != is {
                self.send(DesktopInput::Key { key, down: is });
            }
        }
        self.modifiers = new;
    }

    /// Fingers drive the mouse (touch screens, a connected desktop the user
    /// controls).
    fn touch_on(&self) -> bool {
        ds::touch() && self.status == Status::Ready && self.ai.is_none()
    }

    /// Where a button or the wheel acts: at the trackpad's cursor while a
    /// finger drives it (two fingers: right click, scroll), else under p.
    fn pointer_at(&self, p: Point<Pixels>) -> Option<(u16, u16)> {
        if self.touch_on() && self.tp.mode == tp::Mode::Trackpad && self.kind() == SessionKind::Rdp {
            let (fx, fy) = self.tp.cursor;
            return (self.remote.0 > 0).then_some(((fx * (self.remote.0 as f32 - 1.)) as u16, (fy * (self.remote.1 as f32 - 1.)) as u16));
        }
        self.remote_point(p)
    }

    /// A point of the view on the remote screen, kept inside it.
    fn remote_point_clamped(&self, p: Point<Pixels>) -> Option<(u16, u16)> {
        let p = self.zoom.unzoom(self.screen.origin, p);
        let d = self.dest;
        if self.remote.0 == 0 || d.size.width <= px(0.) || d.size.height <= px(0.) {
            return None;
        }
        let fx = (f32::from(p.x - d.origin.x) / f32::from(d.size.width)).clamp(0., 1.);
        let fy = (f32::from(p.y - d.origin.y) / f32::from(d.size.height)).clamp(0., 1.);
        Some(((fx * (self.remote.0 as f32 - 1.)) as u16, (fy * (self.remote.1 as f32 - 1.)) as u16))
    }

    fn touch_apply(&mut self, actions: Vec<tp::Action>, cx: &mut Context<Self>) {
        for a in actions {
            match a {
                tp::Action::MoveTo(p) => {
                    if let Some(at) = self.remote_point_clamped(p) {
                        self.touch_at = at;
                        self.send_user(DesktopInput::MouseMove { x: at.0, y: at.1 });
                    }
                }
                tp::Action::MoveCursor(fx, fy) => {
                    if self.remote.0 > 0 {
                        let at = ((fx * (self.remote.0 as f32 - 1.)) as u16, (fy * (self.remote.1 as f32 - 1.)) as u16);
                        self.touch_at = at;
                        self.send_user(DesktopInput::MouseMove { x: at.0, y: at.1 });
                        self.follow_cursor();
                    }
                }
                tp::Action::Down(b) | tp::Action::Up(b) => {
                    let button = if b == tp::Btn::Left { RButton::Left } else { RButton::Right };
                    let (x, y) = self.touch_at;
                    self.send_user(DesktopInput::MouseButton { button, down: matches!(a, tp::Action::Down(_)), x, y });
                }
            }
        }
        cx.notify();
    }

    /// Zoomed in, the view follows the trackpad's cursor.
    fn follow_cursor(&mut self) {
        let z = self.zoom;
        if z.z <= 1. {
            return;
        }
        let d = self.dest;
        let at = point(d.origin.x + d.size.width * self.tp.cursor.0, d.origin.y + d.size.height * self.tp.cursor.1);
        let at = z.apply(self.screen.origin, at) - self.screen.origin;
        let (bw, bh) = (f32::from(self.view.width), f32::from(self.view.height));
        let (cx, cy) = (f32::from(at.x), f32::from(at.y));
        let margin = 40.;
        let (mut x, mut y) = (z.x, z.y);
        if cx < margin {
            x += margin - cx;
        }
        if cx > bw - margin {
            x -= cx - (bw - margin);
        }
        if cy < margin {
            y += margin - cy;
        }
        if cy > bh - margin {
            y -= cy - (bh - margin);
        }
        self.zoom = Zoom { x, y, ..z }.clamped(self.view);
    }

    /// Two fingers spreading or pinching: the zoom changes around the point
    /// between them, which stays where it is.
    fn on_pinch(&mut self, e: &PinchEvent, cx: &mut Context<Self>) {
        if !self.touch_on() || self.kind() != SessionKind::Rdp {
            return;
        }
        let old = self.zoom;
        let z = (old.z * (1. + e.delta)).clamp(1., 4.);
        let k = z / old.z;
        let local = e.position - self.screen.origin;
        let (px_, py_) = (f32::from(local.x), f32::from(local.y));
        self.zoom = Zoom { z, x: px_ - (px_ - old.x) * k, y: py_ - (py_ - old.y) * k }.clamped(self.view);
        cx.notify();
    }

    /// A finger touched down at p (window coordinates).
    /// noVNC's dragViewport: VNC at its real size on a touch screen.
    fn drag_viewport(&self) -> bool {
        self.kind() == SessionKind::Vnc && !self.fit
    }

    fn touch_start(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        self.tp.start(p, Instant::now());
        self.pan_last = Some(p);
        let generation = self.tp.generation;
        self._long_press = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(tp::LONG).await;
            let _ = this.update(cx, |this, cx| {
                if this.tp.generation == generation {
                    let a = this.tp.long_press();
                    this.touch_apply(a, cx);
                }
            });
        }));
    }

    fn touch_move(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let a = self.tp.move_to(p, self.view);
        if self.drag_viewport() {
            // A drag moves the view instead of the remote mouse.
            if let (false, Some(last)) = (a.is_empty(), self.pan_last) {
                let d = p - last;
                // Kept covering the box, so a drag back moves it at once.
                let span = |b: Pixels, s: Pixels, v: f32| if s > b { v.clamp(f32::from(b - s), 0.) } else { 0. };
                let (v, ds_) = (self.view, self.dest.size);
                self.pan = (span(v.width, ds_.width, self.pan.0 + f32::from(d.x)), span(v.height, ds_.height, self.pan.1 + f32::from(d.y)));
                self.pan_last = Some(p);
                cx.notify();
            }
            return;
        }
        self.touch_apply(a, cx);
    }

    fn touch_end(&mut self, cx: &mut Context<Self>) {
        self._long_press = None;
        let a = self.tp.end(Instant::now());
        // Dragging the view: only a tap clicks.
        if self.drag_viewport() && !a.iter().any(|a| matches!(a, tp::Action::Down(_))) {
            return;
        }
        self.touch_apply(a, cx);
    }

    /// The key bar makes way for the remote screen on its side or in full
    /// screen; the toolbar brings it back (MyRemote's barAuto).
    fn bar_auto(window: &Window) -> bool {
        ds::touch() && (ds::short() || window.is_fullscreen())
    }

    fn show_bar(&self, window: &Window) -> bool {
        !Self::bar_auto(window) || self.bar_wanted
    }

    /// A key of the key bar, with its sticky Ctrl and Alt held.
    fn press_with(&mut self, key: rd::Key, cx: &mut Context<Self>) {
        let m = std::mem::take(&mut self.key_mods);
        if !self.view_only {
            self.hold(m, true);
            self.press(key);
            self.hold(m, false);
        }
        cx.notify();
    }

    fn hold(&self, m: Mods, down: bool) {
        for (on, key) in [(m.ctrl, rd::CONTROL), (m.alt, rd::ALT)] {
            if on {
                self.send(DesktopInput::Key { key, down });
            }
        }
    }

    /// MyRemote's DesktopKeyBar: keys a phone keyboard lacks. Ctrl and Alt
    /// stay down for the next key, from this bar or the keyboard.
    fn render_key_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = self.key_mods;
        let keys: [(&str, Option<&str>, &str); 24] = [
            ("escape", None, "Esc"),
            ("tab", None, "Tab"),
            ("win", None, "Win"),
            ("up", Some("arrow-up"), ""),
            ("down", Some("arrow-down"), ""),
            ("left", Some("arrow-left"), ""),
            ("right", Some("arrow-right"), ""),
            ("home", None, "Home"),
            ("end", None, "End"),
            ("pageup", None, "PgUp"),
            ("pagedown", None, "PgDn"),
            ("delete", None, "Del"),
            ("f1", None, "F1"),
            ("f2", None, "F2"),
            ("f3", None, "F3"),
            ("f4", None, "F4"),
            ("f5", None, "F5"),
            ("f6", None, "F6"),
            ("f7", None, "F7"),
            ("f8", None, "F8"),
            ("f9", None, "F9"),
            ("f10", None, "F10"),
            ("f11", None, "F11"),
            ("f12", None, "F12"),
        ];
        ds::key_bar("desk-key-bar")
            .child(ds::key_btn("desk-keyboard", false).child(ds::icon("keyboard").size_4()).on_click(cx.listener(|this, _, w, cx| this.focus.focus(w, cx))))
            .child(ds::key_btn("desk-ctrl", m.ctrl).child("Ctrl").on_click(cx.listener(|this, _, _, cx| {
                this.key_mods.ctrl = !this.key_mods.ctrl;
                cx.notify();
            })))
            .child(ds::key_btn("desk-alt", m.alt).child("Alt").on_click(cx.listener(|this, _, _, cx| {
                this.key_mods.alt = !this.key_mods.alt;
                cx.notify();
            })))
            .children(keys.into_iter().filter_map(|(name, icon, label)| {
                let key = rd::key(name)?;
                Some(
                    ds::key_btn(SharedString::from(format!("desk-key-{name}")), false)
                        .when_some(icon, |d, i| d.child(ds::icon(i).size_4()))
                        .when(icon.is_none(), |d| d.child(label))
                        .on_click(cx.listener(move |this, _, _, cx| this.press_with(key, cx))),
                )
            }))
            .child(ds::key_btn("desk-ctrl-alt-del", false).child("Ctrl+Alt+Del").on_click(cx.listener(|this, _, _, cx| {
                this.key_mods = Mods::default();
                this.send_user(DesktopInput::CtrlAltDel);
                cx.notify();
            })))
            .into_any_element()
    }

    fn press(&self, key: rd::Key) {
        self.send(DesktopInput::Key { key, down: true });
        self.send(DesktopInput::Key { key, down: false });
    }

    /// MyRemote's DesktopToolbar (always dark, like the remote screen).
    fn render_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let is_vnc = self.kind() == SessionKind::Vnc;
        let desk_btn = |id: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .h_7()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .px_2()
                .tw_xs()
                .whitespace_nowrap()
                .cursor_pointer()
                .when(on, |d| d.bg(ds::c(tw::Z700)).text_color(ds::c(tw::WHITE)))
                .hover(|s| s.bg(ds::c(tw::Z700)).text_color(ds::c(tw::WHITE)))
        };
        let menu_btn = |id: &'static str| Button::new(id).ghost().h_7().px_2().tw_xs().text_color(ds::c(tw::Z300));
        let weak = cx.entity().downgrade();
        let keys = {
            let (w1, w2) = (weak.clone(), weak.clone());
            menu_btn("desk-keys")
                .child(div().flex().items_center().gap(px(6.)).tw_xs().child(ds::icon("keyboard").size_4()).child("Tombol"))
                .tooltip("Kirim tombol")
                .dropdown_menu(move |menu, _, _| {
                    let (w1, w2) = (w1.clone(), w2.clone());
                    menu.min_w(px(192.))
                        .item(ds::menu_hint("Ctrl+Alt+Del", None).on_click(move |_, _, cx| {
                            let _ = w1.update(cx, |this, _| this.send(DesktopInput::CtrlAltDel));
                        }))
                        .item(ds::menu_hint("Windows", None).on_click(move |_, _, cx| {
                            let _ = w2.update(cx, |this, _| this.press(rd::SUPER));
                        }))
                })
        };
        let resolution = (self.ai.is_none()).then(|| {
            let current = self.size_choice();
            let (device_w, device_h) = Self::device_size(window, cx);
            let w = weak.clone();
            let rdp = !is_vnc;
            menu_btn("desk-resolution").child(div().flex().items_center().gap(px(6.)).tw_xs().child(ds::icon("ratio").size_4()).when(!crate::ds::below_sm(), |d| d.child(self.choice_label()))).tooltip("Resolusi desktop").dropdown_menu(move |mut menu, _, _| {
                const LANDSCAPE: [&str; 5] = ["1280x720", "1366x768", "1600x900", "1920x1080", "2560x1440"];
                const PORTRAIT: [&str; 2] = ["720x1280", "1080x1920"];
                let cur = if current.is_empty() { "auto".to_string() } else { current.clone() };
                let custom = cur != "auto" && cur != "device" && !LANDSCAPE.contains(&cur.as_str()) && !PORTRAIT.contains(&cur.as_str());
                let mark = |value: &str, hint: Option<String>| -> Option<String> {
                    let on = value == cur || (value == "custom" && custom);
                    if on { Some(hint.map_or("aktif".into(), |h| format!("{h}, aktif"))) } else { hint }
                };
                let item = |value: &str, label: String, hint: Option<String>| {
                    let (w, value_s) = (w.clone(), value.to_string());
                    // VNC: this client does not ask the server for another size.
                    ds::menu_hint(label, mark(value, hint)).disabled(!rdp && value != "auto").on_click(move |_, win, cx| {
                        let v = value_s.clone();
                        let _ = w.update(cx, |this, cx| if v == "custom" { this.ask_size(win, cx) } else { this.pick_size(v, win, cx) });
                    })
                };
                menu = menu.min_w(px(224.)).item(item("auto", "Otomatis".into(), Some(if !rdp { "ukuran server" } else if crate::ds::phone() { "1280x800" } else { "ikuti jendela" }.into()))).item(item("device", "Layar perangkat ini".into(), Some(format!("{device_w}x{device_h}")))).separator();
                for v in LANDSCAPE {
                    menu = menu.item(item(v, v.into(), None));
                }
                menu = menu.separator();
                for v in PORTRAIT {
                    menu = menu.item(item(v, v.into(), Some("potret".into())));
                }
                menu = menu.separator().item(item("custom", "Ukuran lain".into(), custom.then(|| cur.clone())));
                if !rdp {
                    menu = menu.separator().item(ds::menu_hint("Server VNC ini tidak mendukung ganti resolusi", None).disabled(true));
                }
                menu
            })
        });
        div()
            .flex()
            .h_9()
            .flex_none()
            .items_center()
            .gap_1()
            .overflow_x_hidden()
            .border_b_1()
            .border_color(ds::c(tw::Z800))
            .bg(ds::c(tw::Z900))
            .px_2()
            .text_color(ds::c(tw::Z300))
            .child(keys)
            .when(!is_vnc, |d| {
                d.child(
                    desk_btn("desk-unicode", self.unicode).tooltip(|w, cx| Tooltip::new("Keyboard Unicode (layout non-US)").build(w, cx)).child(ds::icon("languages").size_4()).on_click(cx.listener(|this, _, _, cx| {
                        this.unicode = !this.unicode;
                        cx.notify();
                    })),
                )
            })
            .when(is_vnc, |d| {
                d.child(
                    desk_btn("desk-scale", false)
                        .tooltip(if self.fit { |w: &mut Window, cx: &mut App| Tooltip::new("Ukuran asli").build(w, cx) } else { |w: &mut Window, cx: &mut App| Tooltip::new("Pas jendela").build(w, cx) })
                        .child(ds::icon("scaling").size_4())
                        .child(if self.fit { "Pas" } else { "Asli" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fit = !this.fit;
                            cx.notify();
                        })),
                )
            })
            .when(!is_vnc && ds::touch(), |d| {
                let trackpad = self.tp.mode == tp::Mode::Trackpad;
                d.child(
                    desk_btn("desk-pointer", false)
                        .tooltip(if trackpad { |w: &mut Window, cx: &mut App| Tooltip::new("Jari menggerakkan kursor").build(w, cx) } else { |w: &mut Window, cx: &mut App| Tooltip::new("Jari sebagai penunjuk").build(w, cx) })
                        .child(ds::icon(if trackpad { "mouse-pointer-2" } else { "hand" }).size_4())
                        .child(if trackpad { "Trackpad" } else { "Sentuh" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            let a = this.tp.cancel();
                            this.touch_apply(a, cx);
                            this.tp.mode = if this.tp.mode == tp::Mode::Trackpad { tp::Mode::Direct } else { tp::Mode::Trackpad };
                            cx.notify();
                        })),
                )
            })
            .children(resolution)
            .when(is_vnc, |d| {
                d.child(
                    desk_btn("desk-view-only", self.view_only).tooltip(|w, cx| Tooltip::new("Hanya lihat").build(w, cx)).child(ds::icon("eye").size_4()).on_click(cx.listener(|this, _, _, cx| {
                        this.view_only = !this.view_only;
                        cx.notify();
                    })),
                )
            })
            .when(!is_vnc && self.status == Status::Ready, |d| {
                d.child(desk_btn("desk-send-files", false).tooltip(|w, cx| Tooltip::new("Kirim file ke clipboard remote").build(w, cx)).child(ds::icon("upload").size_4()).child("Kirim file").on_click(cx.listener(|this, _, w, cx| this.pick_files(w, cx))))
                    .when(self.remote_files > 0, |d| {
                        d.child(
                            desk_btn("desk-download-files", true)
                                .tooltip(|w, cx| Tooltip::new("Unduh file yang disalin di remote").build(w, cx))
                                .child(ds::icon("download").size_4())
                                .child(format!("Unduh {} file", self.remote_files))
                                .on_click(cx.listener(|this, _, w, cx| this.download_files(w, cx))),
                        )
                    })
            })
            .when(!self.progress.is_empty(), |d| d.child(div().truncate().px_2().tw_xs().text_color(ds::c(tw::Z400)).child(self.progress.clone())))
            .child(div().flex_1())
            .child(div().id("desk-clipboard").px_1p5().text_color(ds::c(tw::Z500)).tooltip(|w, cx| Tooltip::new("Clipboard tersinkron").build(w, cx)).child(ds::icon("clipboard-check").size_4()))
            .when(Self::bar_auto(window) && self.status == Status::Ready, |d| {
                let shown = self.show_bar(window);
                d.child(
                    desk_btn("desk-key-bar-toggle", shown)
                        .tooltip(if shown { |w: &mut Window, cx: &mut App| Tooltip::new("Sembunyikan bar tombol").build(w, cx) } else { |w: &mut Window, cx: &mut App| Tooltip::new("Tampilkan bar tombol").build(w, cx) })
                        .child(ds::icon(if shown { "panel-bottom-close" } else { "panel-bottom-open" }).size_4())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.bar_wanted = !shown;
                            cx.notify();
                        })),
                )
            })
            .child(
                desk_btn("desk-fullscreen", false)
                    .tooltip(if window.is_fullscreen() { |w: &mut Window, cx: &mut App| Tooltip::new("Keluar layar penuh").build(w, cx) } else { |w: &mut Window, cx: &mut App| Tooltip::new("Layar penuh").build(w, cx) })
                    .child(ds::icon(if window.is_fullscreen() { "minimize" } else { "maximize" }).size_4())
                    .on_click(|_, w, _| w.toggle_fullscreen()),
            )
            .into_any_element()
    }

    /// While connecting: a spinner over the (black) screen.
    fn render_overlay(&self) -> Option<impl IntoElement> {
        (self.status == Status::Connecting).then(|| {
            div().absolute().inset_0().flex().items_center().justify_center().gap_2().tw_sm().text_color(ds::c(tw::Z400)).child(ds::spinner(px(16.))).child("Menghubungkan")
        })
    }
}

impl Render for DesktopView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let touch_view = view.clone();
        let zoom = self.zoom;
        let pan = if self.fit { (0., 0.) } else { self.pan };
        let image = self.image.clone();
        let remote = self.remote;
        let fit = self.fit;
        let banner = self.render_banner(cx);
        let ai_bar = self.render_ai_bar(cx);
        let toolbar = self.render_toolbar(window, cx);
        let size_dialog = self.render_size_dialog(window, cx);
        let key_bar = (ds::touch() && self.status == Status::Ready && self.ai.is_none() && self.show_bar(window)).then(|| self.render_key_bar(cx));
        // Trackpad mode: where the remote pointer is (it is not in the picture).
        let cursor = (self.touch_on() && self.tp.mode == tp::Mode::Trackpad && self.remote.0 > 0).then_some(self.tp.cursor);
        div()
            .size_full()
            .v_flex()
            .children(banner)
            .children(ai_bar)
            .child(toolbar)
            .child(
                div()
                    .id("desktop")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    // The remote pointer is this machine's cursor: it moves with the mouse.
                    .cursor(cursor_style(self.pointer))
                    .overflow_hidden()
                    .bg(ds::c(tw::Z950))
                    .key_context(CONTEXT)
                    .when(self.kind() == SessionKind::Rdp, |d| {
                        d.drag_over::<ExternalPaths>(|s, _, _, _| s.border_2().border_color(ds::c(tw::Z400)))
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, w, cx| this.send_files(paths.paths().to_vec(), w, cx)))
                    })
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_key_up(cx.listener(Self::on_key_up))
                    .on_modifiers_changed(cx.listener(Self::on_modifiers))
                    .on_action(cx.listener(|this, _: &SendTab, _, _| this.press(rd::TAB)))
                    .on_action(cx.listener(|this, _: &SendShiftTab, _, _| {
                        this.send(DesktopInput::Key { key: rd::SHIFT, down: true });
                        this.press(rd::TAB);
                        this.send(DesktopInput::Key { key: rd::SHIFT, down: false });
                    }))
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        if this.touch_on() {
                            if this.tp.active() {
                                this.touch_move(e.position, cx);
                                return;
                            }
                            // A finger does not hover; a trackpad's cursor stays.
                            if this.tp.mode == tp::Mode::Trackpad {
                                return;
                            }
                        }
                        if let Some((x, y)) = this.remote_point(e.position) {
                            this.send_user(DesktopInput::MouseMove { x, y });
                        }
                    }))
                    .on_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, w, cx| {
                        this.focus.focus(w, cx);
                        if this.touch_on() && e.button == MouseButton::Left {
                            cx.stop_propagation();
                            this.touch_start(e.position, cx);
                            return;
                        }
                        let button = match e.button {
                            MouseButton::Left => RButton::Left,
                            MouseButton::Right => RButton::Right,
                            MouseButton::Middle => RButton::Middle,
                            _ => return,
                        };
                        if let Some((x, y)) = this.pointer_at(e.position) {
                            cx.stop_propagation();
                            this.send_user(DesktopInput::MouseButton { button, down: true, x, y });
                        }
                    }))
                    .capture_any_mouse_up(cx.listener(|this, e: &MouseUpEvent, _, cx| {
                        if e.button == MouseButton::Left && this.tp.active() {
                            this.touch_end(cx);
                            return;
                        }
                        let button = match e.button {
                            MouseButton::Left => RButton::Left,
                            MouseButton::Right => RButton::Right,
                            MouseButton::Middle => RButton::Middle,
                            _ => return,
                        };
                        let (x, y) = this.pointer_at(e.position).unwrap_or((0, 0));
                        this.send_user(DesktopInput::MouseButton { button, down: false, x, y });
                    }))
                    .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| this.on_pinch(e, cx)))
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, _| {
                        // Pixels add up to wheel notches (a finger moves a few at a time).
                        let d = e.delta.pixel_delta(px(20.));
                        let acc = (this.scroll_acc.0 + f32::from(d.y) / 20., this.scroll_acc.1 - f32::from(d.x) / 20.);
                        let (dy, dx) = (acc.0.trunc() as i16, acc.1.trunc() as i16);
                        this.scroll_acc = (acc.0.fract(), acc.1.fract());
                        if (dy != 0 || dx != 0)
                            && let Some((x, y)) = this.pointer_at(e.position)
                        {
                            this.send_user(DesktopInput::Wheel { dy, dx, x, y });
                        }
                    }))
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                view.update(cx, |v, _| v.on_layout(bounds));
                                bounds
                            },
                            move |bounds, _, window, _| {
                                // Touch screens (GPUI's own gestures): a drag or a long
                                // press of a finger is the trackpad's or the pointer's.
                                let (v1, v2) = (touch_view.clone(), touch_view.clone());
                                window.on_mouse_event(move |e: &TouchDragEvent, phase, window, cx| {
                                    if phase != DispatchPhase::Bubble {
                                        return;
                                    }
                                    v1.update(cx, |v, cx| {
                                        if !v.touch_on() {
                                            return;
                                        }
                                        match e.phase {
                                            TouchPhase::Started if bounds.contains(&e.start_position) => {
                                                window.prevent_default();
                                                v.touch_start(e.start_position, cx);
                                                v.touch_move(e.position, cx);
                                            }
                                            TouchPhase::Moved if v.tp.active() => v.touch_move(e.position, cx),
                                            TouchPhase::Ended | TouchPhase::Cancelled if v.tp.active() => v.touch_end(cx),
                                            _ => {}
                                        }
                                    });
                                });
                                window.on_mouse_event(move |e: &LongPressEvent, phase, window, cx| {
                                    if phase != DispatchPhase::Bubble {
                                        return;
                                    }
                                    v2.update(cx, |v, cx| {
                                        if !v.touch_on() {
                                            return;
                                        }
                                        match e.phase {
                                            TouchPhase::Started if bounds.contains(&e.start_position) => {
                                                window.prevent_default();
                                                v.touch_start(e.start_position, cx);
                                                let a = v.tp.long_press();
                                                v.touch_apply(a, cx);
                                            }
                                            TouchPhase::Ended | TouchPhase::Cancelled if v.tp.active() => v.touch_end(cx),
                                            _ => {}
                                        }
                                    });
                                });
                                let (rw, rh) = (remote.0 as f32, remote.1 as f32);
                                if rw == 0. {
                                    return;
                                }
                                let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                                let scale = if fit { (bw / rw).min(bh / rh) } else { 1. };
                                let (w, h) = (rw * scale, rh * scale);
                                let origin = place(bounds, w, h, pan);
                                // Zoomed in by two fingers: scaled around the box's corner, then moved.
                                let dest = zoom.apply_bounds(bounds.origin, Bounds::new(origin, size(px(w), px(h))));
                                if let Some(img) = image {
                                    let _ = window.paint_image(bounds, dest, Corners::default(), img, 0, false);
                                }
                                if let Some((fx, fy)) = cursor {
                                    // Inside the screen's box, like the rest of it.
                                    let at = point(dest.origin.x + dest.size.width * fx, dest.origin.y + dest.size.height * fy);
                                    window.with_content_mask(Some(ContentMask { bounds }), |window| paint_cursor(at, window));
                                }
                            },
                        )
                        .size_full(),
                    )
                    .children(self.render_overlay()),
            )
            .children(key_bar)
            .children(size_dialog)
    }
}

/// The standard cursor for the remote pointer's shape. The toolkit can
/// neither hide the cursor nor take a picture, so a hidden pointer stays
/// an arrow and moving (four arrows) is the closed hand.
fn cursor_style(p: PointerShape) -> CursorStyle {
    match p {
        PointerShape::Arrow | PointerShape::Hidden => CursorStyle::Arrow,
        PointerShape::IBeam => CursorStyle::IBeam,
        PointerShape::Hand => CursorStyle::PointingHand,
        PointerShape::ResizeLeftRight => CursorStyle::ResizeLeftRight,
        PointerShape::ResizeUpDown => CursorStyle::ResizeUpDown,
        PointerShape::ResizeNwse => CursorStyle::ResizeUpLeftDownRight,
        PointerShape::ResizeNesw => CursorStyle::ResizeUpRightDownLeft,
        PointerShape::Move => CursorStyle::ClosedHand,
        PointerShape::Crosshair => CursorStyle::Crosshair,
        PointerShape::NotAllowed => CursorStyle::OperationNotAllowed,
    }
}

/// The trackpad's pointer (MyRemote's `M3 2l7 19 2.5-7.5L20 11z` arrow,
/// size-5, white with a black edge), its box's corner at `at`.
fn paint_cursor(at: Point<Pixels>, window: &mut Window) {
    let k = 20. / 24.;
    let pts = [(3., 2.), (10., 21.), (12.5, 13.5), (20., 11.)];
    let build = |mut b: PathBuilder| {
        for (i, (x, y)) in pts.iter().enumerate() {
            let p = point(at.x + px(x * k), at.y + px(y * k));
            if i == 0 { b.move_to(p) } else { b.line_to(p) }
        }
        b.close();
        b.build()
    };
    if let Ok(p) = build(PathBuilder::fill()) {
        window.paint_path(p, ds::c(tw::WHITE));
    }
    if let Ok(p) = build(PathBuilder::stroke(px(1.5 * k))) {
        window.paint_path(p, gpui_kit::black());
    }
}

/// Pinch zoom (MyRemote's RdpDisplay): the remote screen's box scaled by `z`
/// around its top-left corner, then moved by (`x`, `y`) pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Zoom {
    z: f32,
    x: f32,
    y: f32,
}

impl Default for Zoom {
    fn default() -> Self {
        Zoom { z: 1., x: 0., y: 0. }
    }
}

impl Zoom {
    /// Where a point of the box is shown.
    fn apply(&self, o: Point<Pixels>, p: Point<Pixels>) -> Point<Pixels> {
        point(o.x + px(self.x) + (p.x - o.x) * self.z, o.y + px(self.y) + (p.y - o.y) * self.z)
    }

    fn apply_bounds(&self, o: Point<Pixels>, b: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(self.apply(o, b.origin), size(b.size.width * self.z, b.size.height * self.z))
    }

    /// The point of the box shown at p.
    fn unzoom(&self, o: Point<Pixels>, p: Point<Pixels>) -> Point<Pixels> {
        point(o.x + (p.x - o.x - px(self.x)) / self.z, o.y + (p.y - o.y - px(self.y)) / self.z)
    }

    /// Kept so that the screen covers the box.
    fn clamped(self, b: gpui_kit::Size<Pixels>) -> Zoom {
        if self.z <= 1. {
            return Zoom::default();
        }
        let (w, h) = (f32::from(b.width), f32::from(b.height));
        Zoom { z: self.z, x: self.x.clamp(w - w * self.z, 0.), y: self.y.clamp(h - h * self.z, 0.) }
    }
}

/// Where the remote screen (w x h) goes in its box: centered when it fits,
/// else moved by `pan` and kept covering the box.
fn place(bounds: Bounds<Pixels>, w: f32, h: f32, pan: (f32, f32)) -> Point<Pixels> {
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let axis = |b: f32, s: f32, p: f32| if s > b { p.clamp(b - s, 0.) } else { (b - s) / 2. };
    bounds.origin + point(px(axis(bw, w, pan.0)), px(axis(bh, h, pan.1)))
}

#[cfg(test)]
mod tests {
    use super::Zoom;
    use gpui_kit::{point, px, size};

    #[test]
    fn zoom_maps_points_both_ways_and_stays_on_the_screen() {
        let o = point(px(0.), px(76.));
        let z = Zoom { z: 2., x: -100., y: -50. };
        let p = point(px(300.), px(276.));
        let shown = z.apply(o, p);
        assert_eq!(shown, point(px(500.), px(76. + 350.)));
        assert_eq!(z.unzoom(o, shown), p);
        let c = Zoom { z: 2., x: 50., y: -900. }.clamped(size(px(800.), px(400.)));
        assert_eq!((c.x, c.y), (0., -400.));
        assert_eq!(Zoom { z: 0.8, x: -3., y: 2. }.clamped(size(px(800.), px(400.))), Zoom::default());
    }
}
