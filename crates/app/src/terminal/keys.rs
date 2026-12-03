//! Keystrokes to the bytes an xterm sends.

use gpui_kit::Keystroke;

/// The bytes for a keystroke, or None when the terminal does not handle it.
/// `app_cursor`: the program asked for application cursor keys (DECCKM).
pub fn to_bytes(k: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    // xterm modifier parameter: 1 + shift + 2*alt + 4*ctrl
    let modp = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let csi = |final_: char| -> Vec<u8> {
        if modp > 1 {
            format!("\x1b[1;{modp}{final_}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{final_}").into_bytes()
        } else {
            format!("\x1b[{final_}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> { if modp > 1 { format!("\x1b[{n};{modp}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() } };
    let f14 = |final_: char| -> Vec<u8> { if modp > 1 { format!("\x1b[1;{modp}{final_}").into_bytes() } else { format!("\x1bO{final_}").into_bytes() } };
    let named = match k.key.as_str() {
        "enter" => Some(if m.alt { b"\x1b\r".to_vec() } else { b"\r".to_vec() }),
        "backspace" => Some(if m.control {
            vec![0x08]
        } else if m.alt {
            b"\x1b\x7f".to_vec()
        } else {
            vec![0x7f]
        }),
        "tab" => Some(if m.shift { b"\x1b[Z".to_vec() } else { b"\t".to_vec() }),
        "escape" => Some(vec![0x1b]),
        "up" => Some(csi('A')),
        "down" => Some(csi('B')),
        "right" => Some(csi('C')),
        "left" => Some(csi('D')),
        "home" => Some(csi('H')),
        "end" => Some(csi('F')),
        "pageup" => Some(tilde(5)),
        "pagedown" => Some(tilde(6)),
        "insert" => Some(tilde(2)),
        "delete" => Some(tilde(3)),
        "f1" => Some(f14('P')),
        "f2" => Some(f14('Q')),
        "f3" => Some(f14('R')),
        "f4" => Some(f14('S')),
        "f5" => Some(tilde(15)),
        "f6" => Some(tilde(17)),
        "f7" => Some(tilde(18)),
        "f8" => Some(tilde(19)),
        "f9" => Some(tilde(20)),
        "f10" => Some(tilde(21)),
        "f11" => Some(tilde(23)),
        "f12" => Some(tilde(24)),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    if m.platform || m.function {
        return None;
    }
    if m.control && !m.shift || (m.control && k.key.len() == 1 && !k.key.chars().next().unwrap().is_ascii_alphabetic()) {
        let c = k.key.chars().next()?;
        if k.key.chars().count() != 1 && k.key != "space" {
            return None;
        }
        let byte = match if k.key == "space" { ' ' } else { c } {
            'a'..='z' => c as u8 - b'a' + 1,
            ' ' | '@' | '2' => 0,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '-' | '7' => 0x1f,
            '/' => 0x1f,
            '8' | '?' => 0x7f,
            _ => return None,
        };
        return Some(if m.alt { vec![0x1b, byte] } else { vec![byte] });
    }
    if m.control {
        // ctrl+shift+letter is the app's (copy, paste…).
        return None;
    }
    let text = match &k.key_char {
        Some(t) => t.clone(),
        None if k.key == "space" => " ".to_string(),
        None if k.key.chars().count() == 1 => {
            if m.shift { k.key.to_uppercase() } else { k.key.clone() }
        }
        None => return None,
    };
    let mut out = Vec::new();
    if m.alt {
        out.push(0x1b);
    }
    out.extend_from_slice(text.as_bytes());
    Some(out)
}

// --- the key bar of touch screens (MyRemote's lib/terminalKeys.ts) ----------
// Phones have no Esc, Tab, Ctrl or arrow keys; the bar above the on-screen
// keyboard sends what those keys would (xterm sequences).

/// The key bar's sticky Ctrl and Alt.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
}

/// The special keys of the bar: Esc, Tab, the arrows, Home/End, PgUp/PgDn, F1-F12.
pub const FUNCTION_KEYS: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];

/// What a special key ("Escape", "Tab", "ArrowUp", "Home", "PageUp", "F5"…)
/// sends with the modifiers held.
pub fn special_key(key: &str, m: Mods) -> String {
    let p = 1 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    match key {
        "Escape" => return if m.alt { "\x1b\x1b".into() } else { "\x1b".into() },
        "Tab" => return format!("{}\t", if m.alt { "\x1b" } else { "" }),
        _ => {}
    }
    let arrow = match key {
        "ArrowUp" => Some('A'),
        "ArrowDown" => Some('B'),
        "ArrowRight" => Some('C'),
        "ArrowLeft" => Some('D'),
        "Home" => Some('H'),
        "End" => Some('F'),
        _ => None,
    };
    if let Some(a) = arrow {
        return if p > 1 { format!("\x1b[1;{p}{a}") } else { format!("\x1b[{a}") };
    }
    // F1 to F4 are SS3 sequences (ESC O P), or CSI 1;mod P with modifiers.
    let ss3 = match key {
        "F1" => Some('P'),
        "F2" => Some('Q'),
        "F3" => Some('R'),
        "F4" => Some('S'),
        _ => None,
    };
    if let Some(f) = ss3 {
        return if p > 1 { format!("\x1b[1;{p}{f}") } else { format!("\x1bO{f}") };
    }
    let n = match key {
        "PageUp" => 5,
        "PageDown" => 6,
        "F5" => 15,
        "F6" => 17,
        "F7" => 18,
        "F8" => 19,
        "F9" => 20,
        "F10" => 21,
        "F11" => 23,
        "F12" => 24,
        _ => return String::new(),
    };
    if p > 1 { format!("\x1b[{n};{p}~") } else { format!("\x1b[{n}~") }
}

/// The control character of c (Ctrl+C is ETX), or c when it has none.
pub fn ctrl_char(c: char) -> char {
    let lower = c.to_ascii_lowercase();
    if lower.is_ascii_lowercase() {
        return (lower as u8 - b'a' + 1) as char;
    }
    match c {
        '@' | ' ' | '2' => '\0',
        '[' | '3' => '\x1b',
        '\\' | '4' => '\x1c',
        ']' | '5' => '\x1d',
        '^' | '6' => '\x1e',
        '_' | '7' | '/' => '\x1f',
        '?' | '8' => '\x7f',
        _ => c,
    }
}

/// Typed text with the sticky Ctrl and Alt applied. One character is one key
/// press; longer input (paste, IME) is left as is.
pub fn with_modifiers(text: &str, m: Mods) -> String {
    if !m.ctrl && !m.alt {
        return text.to_string();
    }
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return text.to_string() };
    let c = if m.ctrl { ctrl_char(c) } else { c };
    if m.alt { format!("\x1b{c}") } else { c.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &'static str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn keys() {
        assert_eq!(to_bytes(&ks("ctrl-c"), false), Some(vec![3]));
        assert_eq!(to_bytes(&ks("up"), false), Some(b"\x1b[A".to_vec()));
        assert_eq!(to_bytes(&ks("up"), true), Some(b"\x1bOA".to_vec()));
        assert_eq!(to_bytes(&ks("ctrl-right"), false), Some(b"\x1b[1;5C".to_vec()));
        assert_eq!(to_bytes(&ks("enter"), false), Some(b"\r".to_vec()));
        assert_eq!(to_bytes(&ks("shift-tab"), false), Some(b"\x1b[Z".to_vec()));
        assert_eq!(to_bytes(&ks("f5"), false), Some(b"\x1b[15~".to_vec()));
        assert_eq!(to_bytes(&ks("alt-b"), false), Some(b"\x1bb".to_vec()));
        assert_eq!(to_bytes(&ks("ctrl-shift-c"), false), None, "the app's copy");
    }

    #[test]
    fn key_bar() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, alt: false };
        let alt = Mods { ctrl: false, alt: true };
        assert_eq!(special_key("Escape", none), "\x1b");
        assert_eq!(special_key("Escape", alt), "\x1b\x1b");
        assert_eq!(special_key("Tab", alt), "\x1b\t");
        assert_eq!(special_key("ArrowUp", none), "\x1b[A");
        assert_eq!(special_key("ArrowLeft", ctrl), "\x1b[1;5D");
        assert_eq!(special_key("End", none), "\x1b[F");
        assert_eq!(special_key("PageDown", none), "\x1b[6~");
        assert_eq!(special_key("F1", none), "\x1bOP");
        assert_eq!(special_key("F4", ctrl), "\x1b[1;5S");
        assert_eq!(special_key("F12", alt), "\x1b[24;3~");
        assert_eq!(with_modifiers("c", ctrl), "\x03");
        assert_eq!(with_modifiers("C", ctrl), "\x03");
        assert_eq!(with_modifiers("b", alt), "\x1bb");
        assert_eq!(with_modifiers("/", ctrl), "\x1f");
        assert_eq!(with_modifiers("ls", ctrl), "ls");
        assert_eq!(with_modifiers("x", none), "x");
    }
}
