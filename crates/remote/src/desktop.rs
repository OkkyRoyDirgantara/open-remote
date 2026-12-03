//! What RDP and VNC sessions share: the events the UI receives (frames,
//! clipboard, the end) and the input it sends, plus the key map from UI key
//! names to RDP scancodes and X11 keysyms.

use std::sync::Arc;

use crate::log::LogLine;

/// A whole screen, BGRA, row by row.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.width, self.height)
    }
}

#[derive(Debug)]
pub enum DesktopEvent {
    Log(LogLine),
    /// Connected; the remote screen has this size.
    Ready { width: u32, height: u32 },
    Frame(Frame),
    /// The remote side copied text.
    ClipboardText(String),
    /// RDP: how many files the remote copied (0: none any more).
    RemoteFiles(usize),
    /// RDP: a file transfer's progress ("data.csv 40%"), "" when idle.
    Transfer(String),
    /// RDP: a download finished (how many files) or failed.
    Downloaded(Result<usize, String>),
    Bell,
    /// The remote pointer's shape changed (it is this machine's cursor, so
    /// it moves with the mouse at once).
    Pointer(crate::pointer::PointerShape),
    Closed { reason: String, failed: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone)]
pub enum DesktopInput {
    /// Pointer position in remote pixels.
    MouseMove { x: u16, y: u16 },
    MouseButton { button: Button, down: bool, x: u16, y: u16 },
    /// Wheel notches (positive: up / right).
    Wheel { dy: i16, dx: i16, x: u16, y: u16 },
    /// A non-text key (or a key pressed with Ctrl/Alt/Super).
    Key { key: Key, down: bool },
    /// Text typed (sent as Unicode, which works whatever the remote layout).
    Text(String),
    /// Local text copied, offered to the remote clipboard.
    ClipboardText(String),
    /// The view's size changed (RDP follows it when its resolution is automatic).
    Resize { width: u16, height: u16 },
    /// RDP: local files offered on the remote clipboard (paste them there).
    SendFiles(Vec<std::path::PathBuf>),
    /// RDP: the files the remote copied, saved into this folder.
    DownloadFiles(std::path::PathBuf),
    CtrlAltDel,
    Close,
}

/// A physical key: its RDP scancode (set 1, `0xE0xx` for extended keys) and
/// X11 keysym.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub scancode: u16,
    pub keysym: u32,
}

const fn k(scancode: u16, keysym: u32) -> Key {
    Key { scancode, keysym }
}

pub const CONTROL: Key = k(0x1D, 0xffe3);
pub const SHIFT: Key = k(0x2A, 0xffe1);
pub const ALT: Key = k(0x38, 0xffe9);
pub const SUPER: Key = k(0xE05B, 0xffeb);
pub const DELETE: Key = k(0xE053, 0xffff);
pub const ESCAPE: Key = k(0x01, 0xff1b);
pub const TAB: Key = k(0x0F, 0xff09);

/// The key for a UI key name ("a", "enter", "f5", "left", "control"…).
pub fn key(name: &str) -> Option<Key> {
    let letters = "qwertyuiopasdfghjklzxcvbnm";
    let letter_codes: [u16; 26] = [
        0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x2C, 0x2D, 0x2E, 0x2F, 0x30, 0x31,
        0x32,
    ];
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        let c = c.to_ascii_lowercase();
        if let Some(i) = letters.find(c) {
            return Some(k(letter_codes[i], c as u32));
        }
        let code = match c {
            '1'..='9' => 0x02 + (c as u16 - '1' as u16),
            '0' => 0x0B,
            '-' => 0x0C,
            '=' => 0x0D,
            '[' => 0x1A,
            ']' => 0x1B,
            ';' => 0x27,
            '\'' => 0x28,
            '`' => 0x29,
            '\\' => 0x2B,
            ',' => 0x33,
            '.' => 0x34,
            '/' => 0x35,
            ' ' => 0x39,
            _ => return None,
        };
        return Some(k(code, c as u32));
    }
    let named = match name {
        "escape" => ESCAPE,
        "enter" => k(0x1C, 0xff0d),
        "backspace" => k(0x0E, 0xff08),
        "tab" => TAB,
        "space" => k(0x39, 0x20),
        "control" | "ctrl" => CONTROL,
        "shift" => SHIFT,
        "alt" => ALT,
        "platform" | "super" | "cmd" | "win" => SUPER,
        "capslock" => k(0x3A, 0xffe5),
        "up" => k(0xE048, 0xff52),
        "down" => k(0xE050, 0xff54),
        "left" => k(0xE04B, 0xff51),
        "right" => k(0xE04D, 0xff53),
        "home" => k(0xE047, 0xff50),
        "end" => k(0xE04F, 0xff57),
        "pageup" => k(0xE049, 0xff55),
        "pagedown" => k(0xE051, 0xff56),
        "insert" => k(0xE052, 0xff63),
        "delete" => DELETE,
        "menu" => k(0xE05D, 0xff67),
        "printscreen" => k(0xE037, 0xff61),
        _ => {
            let n: u16 = name.strip_prefix('f')?.parse().ok()?;
            return match n {
                1..=10 => Some(k(0x3B + n - 1, 0xffbe + (n as u32 - 1))),
                11 => Some(k(0x57, 0xffc8)),
                12 => Some(k(0x58, 0xffc9)),
                _ => None,
            };
        }
    };
    Some(named)
}

/// The X11 keysym of a typed character (Latin-1 as is, other Unicode with
/// the 0x01000000 prefix).
pub fn char_keysym(c: char) -> u32 {
    let u = c as u32;
    if (0x20..=0x7e).contains(&u) || (0xa0..=0xff).contains(&u) { u } else { 0x0100_0000 | u }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(key("a"), Some(k(0x1E, 'a' as u32)));
        assert_eq!(key("Q").unwrap().scancode, 0x10);
        assert_eq!(key("5").unwrap().scancode, 0x06);
        assert_eq!(key("f1").unwrap(), k(0x3B, 0xffbe));
        assert_eq!(key("f12").unwrap(), k(0x58, 0xffc9));
        assert_eq!(key("left").unwrap().scancode, 0xE04B);
        assert!(key("f13").is_none());
        assert_eq!(char_keysym('é'), 0xe9);
        assert_eq!(char_keysym('ä'), 0xe4);
        assert_eq!(char_keysym('€'), 0x0100_20ac);
    }
}
