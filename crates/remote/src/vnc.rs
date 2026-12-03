//! VNC sessions (vnc-rs): the remote framebuffer, pointer, keyboard and the
//! text clipboard.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use futures::channel::mpsc as fmpsc;
use or_vault::Grant;
use tokio::sync::mpsc;
use vnc::{PixelFormat, VncConnector, VncEncoding, VncEvent, X11Event};

use crate::desktop::{Button, DesktopEvent, DesktopInput, Frame, char_keysym};
use crate::log::ConnLog;
use crate::ssh::{self, Context};

/// The UI's side of a running desktop session (VNC or RDP).
#[derive(Clone)]
pub struct DesktopHandle {
    pub(crate) tx: mpsc::UnboundedSender<DesktopInput>,
}

impl DesktopHandle {
    pub fn send(&self, input: DesktopInput) {
        let _ = self.tx.send(input);
    }
}

/// How often a changed screen goes to the UI, at most (60 a second).
pub(crate) const FRAME_EVERY: Duration = Duration::from_millis(16);

/// A BGRA framebuffer that knows whether it changed since it was last sent.
pub(crate) struct Framebuffer {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub dirty: bool,
}

impl Framebuffer {
    pub fn new(width: u32, height: u32) -> Self {
        Framebuffer { width, height, data: vec![0; (width * height * 4) as usize], dirty: false }
    }

    /// Copies BGRA pixels into a rectangle, forcing them opaque.
    pub fn blit(&mut self, x: u32, y: u32, w: u32, h: u32, src: &[u8]) {
        for row in 0..h {
            let (dy, sy) = (y + row, row);
            if dy >= self.height {
                break;
            }
            let cols = w.min(self.width.saturating_sub(x));
            let s = (sy * w * 4) as usize;
            let d = ((dy * self.width + x) * 4) as usize;
            let n = (cols * 4) as usize;
            if s + n > src.len() || d + n > self.data.len() {
                break;
            }
            self.data[d..d + n].copy_from_slice(&src[s..s + n]);
            for px in self.data[d..d + n].as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        self.dirty = true;
    }

    /// Copies a rectangle within the framebuffer (VNC CopyRect).
    pub fn copy_rect(&mut self, dx: u32, dy: u32, sx: u32, sy: u32, w: u32, h: u32) {
        let row_len = (w.min(self.width.saturating_sub(sx.max(dx))) * 4) as usize;
        let rows: Vec<u32> = if dy > sy { (0..h).rev().collect() } else { (0..h).collect() };
        for r in rows {
            if sy + r >= self.height || dy + r >= self.height {
                continue;
            }
            let s = (((sy + r) * self.width + sx) * 4) as usize;
            let d = (((dy + r) * self.width + dx) * 4) as usize;
            self.data.copy_within(s..s + row_len, d);
        }
        self.dirty = true;
    }

    pub fn frame(&mut self) -> Option<Frame> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        Some(Frame { width: self.width, height: self.height, bgra: Arc::new(self.data.clone()) })
    }
}

/// Wraps a transport in an in-memory pipe, for libraries that need a Sync
/// stream (jump host channels are not).
pub(crate) fn syncable(stream: ssh::BoxStream) -> tokio::io::DuplexStream {
    let (a, mut b) = tokio::io::duplex(256 * 1024);
    tokio::spawn(async move {
        let mut stream = stream;
        let _ = tokio::io::copy_bidirectional(&mut b, &mut stream).await;
    });
    a
}

/// Opens a VNC session on the grant's host.
pub fn start(grant: Grant, ctx: Context) -> (DesktopHandle, fmpsc::UnboundedReceiver<DesktopEvent>) {
    let (ev_tx, ev_rx) = fmpsc::unbounded();
    let (in_tx, in_rx) = mpsc::unbounded_channel();
    crate::runtime().spawn(async move {
        let log_tx = ev_tx.clone();
        let log = ConnLog::new(move |l| {
            let _ = log_tx.unbounded_send(DesktopEvent::Log(l.clone()));
        });
        let (reason, failed) = match run(&grant, &ctx, &log, in_rx, &ev_tx).await {
            Ok(r) => (r, false),
            Err(e) => {
                let msg = format!("{e:#}");
                log.error(msg.clone());
                if let Some(h) = crate::log::explain(&msg) {
                    log.info(h);
                }
                (msg, true)
            }
        };
        let _ = ev_tx.unbounded_send(DesktopEvent::Closed { reason, failed });
    });
    (DesktopHandle { tx: in_tx }, ev_rx)
}

async fn run(
    grant: &Grant,
    ctx: &Context,
    log: &ConnLog,
    mut input: mpsc::UnboundedReceiver<DesktopInput>,
    events: &fmpsc::UnboundedSender<DesktopEvent>,
) -> Result<String> {
    let (stream, _jump) = ssh::open_stream(grant, ctx, log).await?;
    log.info("Negosiasi VNC");
    let password = grant.endpoint.password.clone();
    let vnc = VncConnector::new(syncable(stream))
        .set_auth_method(async move { Ok(password) })
        .add_encoding(VncEncoding::Tight)
        .add_encoding(VncEncoding::Zrle)
        .add_encoding(VncEncoding::CopyRect)
        .add_encoding(VncEncoding::Raw)
        .add_encoding(VncEncoding::DesktopSizePseudo)
        .add_encoding(VncEncoding::LastRectPseudo)
        // The server's pointer as a picture for the local cursor, not drawn
        // into the screen (noVNC asks for it too).
        .add_encoding(VncEncoding::CursorPseudo)
        .allow_shared(true)
        .set_pixel_format(PixelFormat::bgra())
        .build()
        .context("VNC")?
        .try_start()
        .await
        .map_err(|e| anyhow!("VNC ditolak: {e}"))?
        .finish()
        .context("VNC")?;
    log.ok(format!("Terhubung ke {}", if vnc.server_name().is_empty() { "server VNC" } else { vnc.server_name() }));
    let view_only = grant.endpoint.options.view_only;
    let mut fb: Option<Framebuffer> = None;
    let mut buttons: u8 = 0;
    let mut pos = (0u16, 0u16);
    let mut tick = tokio::time::interval(FRAME_EVERY);
    let mut last_pointer = None;
    vnc.input(X11Event::FullRefresh).await.ok();
    let reason = loop {
        tokio::select! {
            inp = input.recv() => {
                let Some(inp) = inp else { break "tab ditutup".to_string() };
                if matches!(inp, DesktopInput::Close) {
                    break "ditutup oleh pengguna".to_string();
                }
                if view_only && !matches!(inp, DesktopInput::ClipboardText(_) | DesktopInput::Resize { .. }) {
                    continue;
                }
                for ev in translate(inp, &mut buttons, &mut pos) {
                    vnc.input(ev).await.map_err(|e| anyhow!("koneksi VNC terputus: {e}"))?;
                }
            }
            _ = tick.tick() => {
                loop {
                    match vnc.poll_event().await {
                        Ok(Some(ev)) => match ev {
                            VncEvent::SetResolution(s) => {
                                fb = Some(Framebuffer::new(s.width as u32, s.height as u32));
                                let _ = events.unbounded_send(DesktopEvent::Ready { width: s.width as u32, height: s.height as u32 });
                            }
                            VncEvent::RawImage(r, data) => {
                                if let Some(fb) = fb.as_mut() {
                                    fb.blit(r.x as u32, r.y as u32, r.width as u32, r.height as u32, &data);
                                }
                            }
                            VncEvent::Copy(dst, src) => {
                                if let Some(fb) = fb.as_mut() {
                                    fb.copy_rect(dst.x as u32, dst.y as u32, src.x as u32, src.y as u32, dst.width as u32, dst.height as u32);
                                }
                            }
                            VncEvent::JpegImage(r, data) => {
                                if let (Some(fb), Ok(img)) = (fb.as_mut(), image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg)) {
                                    let rgb = img.to_rgb8();
                                    let mut bgra = Vec::with_capacity(rgb.len() / 3 * 4);
                                    for p in rgb.pixels() {
                                        bgra.extend_from_slice(&[p[2], p[1], p[0], 255]);
                                    }
                                    fb.blit(r.x as u32, r.y as u32, rgb.width(), rgb.height(), &bgra);
                                }
                            }
                            VncEvent::Text(t) => {
                                let _ = events.unbounded_send(DesktopEvent::ClipboardText(t));
                            }
                            VncEvent::Bell => {
                                let _ = events.unbounded_send(DesktopEvent::Bell);
                            }
                            // BGRA with the mask in alpha; the rectangle's corner is the hotspot.
                            VncEvent::SetCursor(r, data) => {
                                let w = r.width as usize;
                                let shape = crate::pointer::classify(w, r.height as usize, |x, y| data.get((y * w + x) * 4 + 3).is_some_and(|a| *a >= 128));
                                if last_pointer != Some(shape) {
                                    last_pointer = Some(shape);
                                    let _ = events.unbounded_send(DesktopEvent::Pointer(shape));
                                }
                            }
                            VncEvent::Error(e) => bail!("koneksi VNC terputus: {e}"),
                            _ => {}
                        },
                        Ok(None) => break,
                        Err(e) => bail!("koneksi VNC terputus: {e}"),
                    }
                }
                if let Some(frame) = fb.as_mut().and_then(|f| f.frame())
                    && events.unbounded_send(DesktopEvent::Frame(frame)).is_err()
                {
                    break "tab ditutup".to_string();
                }
                vnc.input(X11Event::Refresh).await.map_err(|e| anyhow!("koneksi VNC terputus: {e}"))?;
            }
        }
    };
    let _ = vnc.close().await;
    Ok(reason)
}

fn translate(inp: DesktopInput, buttons: &mut u8, pos: &mut (u16, u16)) -> Vec<X11Event> {
    let ptr = |x: u16, y: u16, b: u8| X11Event::PointerEvent((x, y, b).into());
    let key = |sym: u32, down: bool| X11Event::KeyEvent((sym, down).into());
    match inp {
        DesktopInput::MouseMove { x, y } => {
            *pos = (x, y);
            vec![ptr(x, y, *buttons)]
        }
        DesktopInput::MouseButton { button, down, x, y } => {
            let bit = match button {
                Button::Left => 1,
                Button::Middle => 2,
                Button::Right => 4,
            };
            if down { *buttons |= bit } else { *buttons &= !bit }
            *pos = (x, y);
            vec![ptr(x, y, *buttons)]
        }
        DesktopInput::Wheel { dy, dx, x, y } => {
            let mut out = Vec::new();
            let mut push = |bit: u8, n: i16| {
                for _ in 0..n.unsigned_abs().min(10) {
                    out.push(ptr(x, y, *buttons | bit));
                    out.push(ptr(x, y, *buttons));
                }
            };
            if dy != 0 {
                push(if dy > 0 { 8 } else { 16 }, dy);
            }
            if dx != 0 {
                push(if dx > 0 { 64 } else { 32 }, dx);
            }
            out
        }
        DesktopInput::Key { key: k, down } => vec![key(k.keysym, down)],
        DesktopInput::Text(t) => t.chars().flat_map(|c| [key(char_keysym(c), true), key(char_keysym(c), false)]).collect(),
        DesktopInput::ClipboardText(t) => {
            // VNC's clipboard carries Latin-1 only.
            let latin: String = t.chars().filter(|c| (*c as u32) < 256).collect();
            vec![X11Event::CopyText(latin)]
        }
        DesktopInput::CtrlAltDel => {
            use crate::desktop::{ALT, CONTROL, DELETE};
            vec![key(CONTROL.keysym, true), key(ALT.keysym, true), key(DELETE.keysym, true), key(DELETE.keysym, false), key(ALT.keysym, false), key(CONTROL.keysym, false)]
        }
        DesktopInput::Resize { .. } | DesktopInput::Close | DesktopInput::SendFiles(_) | DesktopInput::DownloadFiles(_) => Vec::new(),
    }
}
