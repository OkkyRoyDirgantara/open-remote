//! A finger as the mouse of a remote desktop (MyRemote's lib/touchPointer.ts,
//! for one finger: GPUI recognizes one touch at a time).
//!
//! trackpad (phones): the screen is a trackpad moving a cursor. A tap clicks
//!   at the cursor, a tap followed by a held drag drags, a long press is a
//!   right click.
//! direct (tablets): the finger is the pointer. A tap clicks where it lands,
//!   a drag drags, a long press is a right click.

use std::time::{Duration, Instant};

use gpui_kit::{Pixels, Point, Size};

const TAP: Duration = Duration::from_millis(250);
pub const LONG: Duration = Duration::from_millis(550);
const SLOP: f32 = 8.;
/// Cursor speed of the trackpad: view pixels per finger pixel.
const SPEED: f32 = 1.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Trackpad,
    Direct,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    Left,
    Right,
}

/// Where the mouse goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Direct: to this point of the view (window coordinates).
    MoveTo(Point<Pixels>),
    /// Trackpad: to the cursor, in fractions (0..1) of the remote screen.
    MoveCursor(f32, f32),
    Down(Btn),
    Up(Btn),
}

#[derive(Clone, Copy, Debug)]
struct One {
    start: Point<Pixels>,
    last: Point<Pixels>,
    t0: Instant,
    moved: bool,
    dragging: bool,
    long: bool,
    after_tap: bool,
}

#[derive(Debug)]
pub struct TouchPointer {
    pub mode: Mode,
    /// The cursor, in fractions of the remote screen (trackpad mode).
    pub cursor: (f32, f32),
    one: Option<One>,
    last_tap_end: Option<Instant>,
    /// Counts touches, so a late long-press timer knows its touch ended.
    pub generation: u64,
}

fn dist(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    f32::from(a.x - b.x).hypot(f32::from(a.y - b.y))
}

impl TouchPointer {
    pub fn new(mode: Mode) -> Self {
        TouchPointer { mode, cursor: (0.5, 0.5), one: None, last_tap_end: None, generation: 0 }
    }

    /// Whether a finger is down.
    pub fn active(&self) -> bool {
        self.one.is_some()
    }

    fn at(&self, p: Point<Pixels>) -> Action {
        match self.mode {
            Mode::Direct => Action::MoveTo(p),
            Mode::Trackpad => Action::MoveCursor(self.cursor.0, self.cursor.1),
        }
    }

    fn click(&self, b: Btn, p: Point<Pixels>) -> Vec<Action> {
        vec![self.at(p), Action::Down(b), Action::Up(b)]
    }

    pub fn start(&mut self, p: Point<Pixels>, now: Instant) {
        // Trackpad: a tap followed quickly by a touch that moves is a drag.
        let after_tap = self.mode == Mode::Trackpad && self.last_tap_end.is_some_and(|t| now.duration_since(t) < TAP.mul_f32(1.5));
        self.one = Some(One { start: p, last: p, t0: now, moved: false, dragging: false, long: false, after_tap });
        self.generation += 1;
    }

    /// The finger stayed put: a right click.
    pub fn long_press(&mut self) -> Vec<Action> {
        let Some(s) = self.one.as_mut() else { return vec![] };
        if s.moved || s.dragging || s.long {
            return vec![];
        }
        s.long = true;
        let start = s.start;
        self.click(Btn::Right, start)
    }

    /// The finger moved to p; view: the size of the view it is on.
    pub fn move_to(&mut self, p: Point<Pixels>, view: Size<Pixels>) -> Vec<Action> {
        let mode = self.mode;
        let Some(mut s) = self.one else { return vec![] };
        let mut out = vec![];
        if !s.moved {
            if dist(p, s.start) < SLOP {
                return out;
            }
            s.moved = true;
            if !s.long {
                if mode == Mode::Direct {
                    out.push(Action::MoveTo(s.start));
                    out.push(Action::Down(Btn::Left));
                    s.dragging = true;
                } else if s.after_tap {
                    out.push(Action::Down(Btn::Left));
                    s.dragging = true;
                }
            }
        }
        if !s.long {
            match mode {
                Mode::Direct => out.push(Action::MoveTo(p)),
                Mode::Trackpad => {
                    let (w, h) = (f32::from(view.width).max(1.), f32::from(view.height).max(1.));
                    self.cursor = (
                        (self.cursor.0 + f32::from(p.x - s.last.x) * SPEED / w).clamp(0., 1.),
                        (self.cursor.1 + f32::from(p.y - s.last.y) * SPEED / h).clamp(0., 1.),
                    );
                    out.push(Action::MoveCursor(self.cursor.0, self.cursor.1));
                }
            }
            s.last = p;
        }
        self.one = Some(s);
        out
    }

    /// The finger lifted.
    pub fn end(&mut self, now: Instant) -> Vec<Action> {
        let Some(s) = self.one.take() else { return vec![] };
        if s.dragging {
            return vec![Action::Up(Btn::Left)];
        }
        if !s.moved && !s.long && now.duration_since(s.t0) < LONG {
            self.last_tap_end = Some(now);
            return self.click(Btn::Left, s.start);
        }
        vec![]
    }

    /// The touch was taken away (the tab hid, the session ended).
    pub fn cancel(&mut self) -> Vec<Action> {
        let dragging = self.one.take().is_some_and(|s| s.dragging);
        if dragging { vec![Action::Up(Btn::Left)] } else { vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};

    fn p(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn trackpad_moves_the_cursor_and_taps_click_there() {
        let view = size(px(1000.), px(500.));
        let mut t = TouchPointer::new(Mode::Trackpad);
        let t0 = Instant::now();
        t.start(p(100., 100.), t0);
        assert!(t.move_to(p(103., 100.), view).is_empty(), "within the slop");
        assert_eq!(t.move_to(p(200., 150.), view), vec![Action::MoveCursor(0.5 + 100. * 1.4 / 1000., 0.5 + 50. * 1.4 / 500.)]);
        assert!(t.end(t0 + Duration::from_millis(400)).is_empty(), "a move is not a tap");
        let (cx, cy) = t.cursor;
        let t1 = t0 + Duration::from_secs(2);
        t.start(p(900., 400.), t1);
        assert_eq!(t.end(t1 + Duration::from_millis(80)), vec![Action::MoveCursor(cx, cy), Action::Down(Btn::Left), Action::Up(Btn::Left)]);
    }

    #[test]
    fn trackpad_tap_then_drag_drags() {
        let view = size(px(1000.), px(500.));
        let mut t = TouchPointer::new(Mode::Trackpad);
        let t0 = Instant::now();
        t.start(p(10., 10.), t0);
        t.end(t0 + Duration::from_millis(50));
        let t1 = t0 + Duration::from_millis(200);
        t.start(p(10., 10.), t1);
        let a = t.move_to(p(60., 10.), view);
        assert_eq!(a[0], Action::Down(Btn::Left));
        assert!(matches!(a[1], Action::MoveCursor(..)));
        assert_eq!(t.end(t1 + Duration::from_millis(500)), vec![Action::Up(Btn::Left)]);
    }

    #[test]
    fn direct_drags_and_long_press_right_clicks() {
        let view = size(px(1000.), px(500.));
        let mut t = TouchPointer::new(Mode::Direct);
        let t0 = Instant::now();
        t.start(p(10., 10.), t0);
        assert_eq!(t.move_to(p(40., 10.), view), vec![Action::MoveTo(p(10., 10.)), Action::Down(Btn::Left), Action::MoveTo(p(40., 10.))]);
        assert_eq!(t.end(t0 + Duration::from_millis(300)), vec![Action::Up(Btn::Left)]);
        t.start(p(70., 80.), t0 + Duration::from_secs(1));
        assert_eq!(t.long_press(), vec![Action::MoveTo(p(70., 80.)), Action::Down(Btn::Right), Action::Up(Btn::Right)]);
        assert!(t.long_press().is_empty(), "once");
        assert!(t.move_to(p(200., 80.), view).is_empty(), "after a long press nothing drags");
        assert!(t.end(t0 + Duration::from_secs(2)).is_empty());
    }
}
