//! Touch screens on X11. GPUI's X11 backend takes no touch events: a finger
//! reaches it only as the mouse the X server emulates for the first touch.
//! This reads the touches itself (XInput 2.2, on a second connection to the
//! window GPUI made) and hands them to GPUI as touch events, so GPUI's own
//! gestures work (tap, pan to scroll, long press, drag) and the touch layout
//! switches on by itself, as MyRemote's does on Android. Two fingers are
//! MyRemote's (lib/touchPointer.ts): a tap is a right click, moving together
//! scrolls, spreading or pinching zooms.

// Only Linux reads the touches; the gestures are tested everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::time::{Duration, Instant};

use gpui_kit::{
    App, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PinchEvent, PlatformInput, Pixels, Point, ScrollDelta, ScrollEvent, ScrollSource, TouchEvent, TouchId, TouchPhase, Window, point,
};

/// A touch as the X server reports it, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raw {
    pub id: u32,
    pub phase: TouchPhase,
    pub x: f32,
    pub y: f32,
}

const SLOP: f32 = 8.;
const PINCH: f32 = 0.12;
const TWO_TAP: Duration = Duration::from_millis(500);

#[derive(Debug)]
enum Mode {
    Idle,
    /// One finger: GPUI's gestures.
    One(u32),
    /// Two fingers: MyRemote's two-finger gestures.
    Two { a0: Point<Pixels>, b0: Point<Pixels>, t0: Instant, moved: bool, pinch: bool, start_mid: Point<Pixels>, last_mid: Point<Pixels>, last_dist: f32 },
    /// After two fingers, until all lift.
    Done,
}

/// What the fingers do.
#[derive(Debug, PartialEq)]
pub enum Out {
    Touch(u32, TouchPhase, Point<Pixels>),
    Scroll { at: Point<Pixels>, delta: Point<Pixels>, phase: TouchPhase },
    Pinch { at: Point<Pixels>, delta: f32 },
    RightClick(Point<Pixels>),
}

fn dist(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    f32::from(a.x - b.x).hypot(f32::from(a.y - b.y))
}

fn mid(a: Point<Pixels>, b: Point<Pixels>) -> Point<Pixels> {
    point((a.x + b.x) / 2., (a.y + b.y) / 2.)
}

/// The fingers on the screen and the gesture they make.
#[derive(Debug)]
pub struct Fingers {
    down: Vec<(u32, Point<Pixels>)>,
    mode: Mode,
}

impl Default for Fingers {
    fn default() -> Self {
        Fingers { down: Vec::new(), mode: Mode::Idle }
    }
}

impl Fingers {
    pub fn feed(&mut self, id: u32, phase: TouchPhase, p: Point<Pixels>, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        match phase {
            TouchPhase::Started => {
                self.down.retain(|(i, _)| *i != id);
                self.down.push((id, p));
                match self.mode {
                    Mode::Idle if self.down.len() == 1 => {
                        self.mode = Mode::One(id);
                        out.push(Out::Touch(id, TouchPhase::Started, p));
                    }
                    Mode::One(first) if self.down.len() == 2 => {
                        // The first finger's gesture is called off.
                        let at = self.down[0].1;
                        out.push(Out::Touch(first, TouchPhase::Cancelled, at));
                        let (a, b) = (self.down[0].1, self.down[1].1);
                        let m = mid(a, b);
                        self.mode = Mode::Two { a0: a, b0: b, t0: now, moved: false, pinch: false, start_mid: m, last_mid: m, last_dist: dist(a, b).max(1.) };
                    }
                    _ => {}
                }
            }
            TouchPhase::Moved => {
                if let Some(f) = self.down.iter_mut().find(|(i, _)| *i == id) {
                    f.1 = p;
                }
                match &mut self.mode {
                    Mode::One(first) if *first == id => out.push(Out::Touch(id, TouchPhase::Moved, p)),
                    Mode::Two { a0, b0, moved, pinch, start_mid, last_mid, last_dist, .. } if self.down.len() >= 2 => {
                        let (a, b) = (self.down[0].1, self.down[1].1);
                        let (m, d) = (mid(a, b), dist(a, b).max(1.));
                        if !*moved {
                            let spread = (d / dist(*a0, *b0).max(1.) - 1.).abs();
                            let shift = dist(m, mid(*a0, *b0));
                            if spread < PINCH && shift < SLOP {
                                return out;
                            }
                            *moved = true;
                            *pinch = spread >= PINCH;
                        }
                        if *pinch {
                            out.push(Out::Pinch { at: m, delta: d / *last_dist - 1. });
                        } else {
                            out.push(Out::Scroll { at: *start_mid, delta: m - *last_mid, phase: TouchPhase::Moved });
                        }
                        *last_mid = m;
                        *last_dist = d;
                    }
                    _ => {}
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.down.retain(|(i, _)| *i != id);
                match &self.mode {
                    Mode::One(first) if *first == id => {
                        out.push(Out::Touch(id, phase, p));
                        self.mode = Mode::Idle;
                    }
                    Mode::Two { a0, t0, moved, pinch, start_mid, .. } => {
                        if !*moved && now.duration_since(*t0) < TWO_TAP && phase == TouchPhase::Ended {
                            out.push(Out::RightClick(*a0));
                        } else if *moved && !*pinch {
                            out.push(Out::Scroll { at: *start_mid, delta: Point::default(), phase: TouchPhase::Ended });
                        }
                        // The other finger lifting later starts nothing.
                        self.mode = if self.down.is_empty() { Mode::Idle } else { Mode::Done };
                    }
                    Mode::Done if self.down.is_empty() => self.mode = Mode::Idle,
                    _ => {}
                }
            }
        }
        out
    }
}

/// Hands what the fingers do to the window.
fn dispatch(out: Vec<Out>, window: &mut Window, cx: &mut App) {
    if !out.is_empty() && crate::ds::note_touch() {
        log::info!("x11 touch: a finger, the touch layout is on");
        window.refresh();
    }
    for o in out {
        let input = match o {
            Out::Touch(id, phase, position) => PlatformInput::Touch(TouchEvent { id: TouchId(id as u64), phase, position, predicted_position: None, force: None }),
            Out::Scroll { at, delta, phase } => PlatformInput::Scroll(ScrollEvent { position: at, delta: ScrollDelta::Pixels(delta), modifiers: Modifiers::default(), touch_phase: phase, source: ScrollSource::Touch }),
            Out::Pinch { at, delta } => PlatformInput::Pinch(PinchEvent { position: at, delta, modifiers: Modifiers::default(), phase: TouchPhase::Moved }),
            Out::RightClick(at) => {
                window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Right, position: at, modifiers: Modifiers::default(), click_count: 1, first_mouse: false }), cx);
                PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Right, position: at, modifiers: Modifiers::default(), click_count: 1 })
            }
        };
        window.dispatch_event(input, cx);
    }
}

/// Starts reading the window's touches when it is an X11 window (not on
/// Wayland, or with OPENREMOTE_X11_TOUCH=0).
#[cfg(target_os = "linux")]
pub fn start(window: &mut Window, cx: &mut App) {
    use futures::StreamExt as _;
    use gpui_kit::AppContext as _;
    use gpui_kit::px;
    use raw_window_handle::RawWindowHandle;

    if std::env::var("OPENREMOTE_X11_TOUCH").is_ok_and(|v| v == "0") {
        return;
    }
    let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) else { return };
    let xid = match handle.as_raw() {
        RawWindowHandle::Xlib(h) => h.window as u32,
        RawWindowHandle::Xcb(h) => h.window.get(),
        _ => return,
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Raw>();
    std::thread::Builder::new()
        .name("x11-touch".into())
        .spawn(move || {
            if let Err(e) = read_touches(xid, tx) {
                log::info!("x11 touch: {e:#}");
            }
        })
        .ok();
    let target = Window::window_handle(window);
    cx.spawn(async move |cx| {
        let mut fingers = Fingers::default();
        while let Some(t) = rx.next().await {
            let ok = cx.update_window(target, |_, window, cx| {
                let s = window.scale_factor();
                let out = fingers.feed(t.id, t.phase, point(px(t.x / s), px(t.y / s)), Instant::now());
                dispatch(out, window, cx);
            });
            if ok.is_err() {
                break;
            }
        }
    })
    .detach();
}

#[cfg(not(target_os = "linux"))]
pub fn start(_: &mut Window, _: &mut App) {}

/// Asks the X server for the window's touches and sends them on. With a
/// client taking its touches, the server stops making mouse events of them
/// for the window.
#[cfg(target_os = "linux")]
fn read_touches(xid: u32, tx: futures::channel::mpsc::UnboundedSender<Raw>) -> anyhow::Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xinput::{self, ConnectionExt as _};

    let (conn, _) = x11rb::rust_connection::RustConnection::connect(None)?;
    let v = conn.xinput_xi_query_version(2, 2)?.reply()?;
    if (v.major_version, v.minor_version) < (2, 2) {
        anyhow::bail!("XInput {}.{} has no touch events", v.major_version, v.minor_version);
    }
    let mask = xinput::XIEventMask::TOUCH_BEGIN | xinput::XIEventMask::TOUCH_UPDATE | xinput::XIEventMask::TOUCH_END;
    // XIAllMasterDevices
    conn.xinput_xi_select_events(xid, &[xinput::EventMask { deviceid: 1, mask: vec![mask] }])?.check()?;
    conn.flush()?;
    log::info!("x11 touch: reading the touches of window {xid:#x}");
    let fp = |v: i32| v as f32 / 65536.;
    loop {
        let raw = match conn.wait_for_event()? {
            Event::XinputTouchBegin(e) => Raw { id: e.detail, phase: TouchPhase::Started, x: fp(e.event_x), y: fp(e.event_y) },
            Event::XinputTouchUpdate(e) => Raw { id: e.detail, phase: TouchPhase::Moved, x: fp(e.event_x), y: fp(e.event_y) },
            Event::XinputTouchEnd(e) => Raw { id: e.detail, phase: TouchPhase::Ended, x: fp(e.event_x), y: fp(e.event_y) },
            _ => continue,
        };
        if tx.unbounded_send(raw).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::px;

    fn p(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn one_finger_goes_to_gpui() {
        let mut f = Fingers::default();
        let t = Instant::now();
        assert_eq!(f.feed(7, TouchPhase::Started, p(1., 2.), t), vec![Out::Touch(7, TouchPhase::Started, p(1., 2.))]);
        assert_eq!(f.feed(7, TouchPhase::Moved, p(5., 2.), t), vec![Out::Touch(7, TouchPhase::Moved, p(5., 2.))]);
        assert_eq!(f.feed(7, TouchPhase::Ended, p(5., 2.), t), vec![Out::Touch(7, TouchPhase::Ended, p(5., 2.))]);
    }

    #[test]
    fn two_fingers_tap_right_clicks_where_the_first_landed() {
        let mut f = Fingers::default();
        let t = Instant::now();
        f.feed(1, TouchPhase::Started, p(100., 100.), t);
        assert_eq!(f.feed(2, TouchPhase::Started, p(160., 100.), t), vec![Out::Touch(1, TouchPhase::Cancelled, p(100., 100.))]);
        assert_eq!(f.feed(1, TouchPhase::Ended, p(100., 100.), t + Duration::from_millis(80)), vec![Out::RightClick(p(100., 100.))]);
        assert!(f.feed(2, TouchPhase::Ended, p(160., 100.), t + Duration::from_millis(90)).is_empty(), "the second finger starts nothing");
        assert_eq!(f.feed(3, TouchPhase::Started, p(5., 5.), t + Duration::from_secs(1)), vec![Out::Touch(3, TouchPhase::Started, p(5., 5.))]);
    }

    #[test]
    fn two_fingers_moving_together_scroll_and_spreading_zooms() {
        let t = Instant::now();
        let mut f = Fingers::default();
        f.feed(1, TouchPhase::Started, p(100., 100.), t);
        f.feed(2, TouchPhase::Started, p(160., 100.), t);
        // X reports each finger on its own: the middle moves 10px, then 10px more.
        let mut out = f.feed(1, TouchPhase::Moved, p(100., 120.), t);
        out.extend(f.feed(2, TouchPhase::Moved, p(160., 120.), t));
        let step = |d| Out::Scroll { at: p(130., 100.), delta: p(0., d), phase: TouchPhase::Moved };
        assert_eq!(out, vec![step(10.), step(10.)]);
        assert_eq!(f.feed(1, TouchPhase::Ended, p(100., 120.), t), vec![Out::Scroll { at: p(130., 100.), delta: p(0., 0.), phase: TouchPhase::Ended }]);

        let mut f = Fingers::default();
        f.feed(1, TouchPhase::Started, p(100., 100.), t);
        f.feed(2, TouchPhase::Started, p(160., 100.), t);
        let out = f.feed(2, TouchPhase::Moved, p(220., 100.), t);
        match out.as_slice() {
            [Out::Pinch { at, delta }] => {
                assert_eq!(*at, p(160., 100.));
                assert!((delta - 1.).abs() < 1e-4, "twice as far apart: {delta}");
            }
            other => panic!("{other:?}"),
        }
    }
}
