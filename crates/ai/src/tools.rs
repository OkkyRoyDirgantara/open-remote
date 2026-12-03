//! The tools OpenRemote offers to AI (the built-in assistant and MCP
//! clients). They act with the user's access, from this machine; the app
//! runs them (see the app's `ai` module). What is here is what does not
//! need the app: the definitions, and checking the arguments of desktop
//! actions.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

use crate::ToolSpec;

/// Screenshots are scaled down to fit this (x and y of the desktop tools
/// are pixels of the screenshot).
pub const SCREENSHOT_WIDTH: u32 = 1280;
pub const SCREENSHOT_HEIGHT: u32 = 800;
/// Most output of a command returned to the AI.
pub const MAX_OUTPUT: usize = 64 << 10;
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// Most of a file write shown in the approval.
pub const PREVIEW_SIZE: usize = 4 << 10;
/// Model calls of one answer (each tool round is one).
pub const MAX_STEPS: usize = 25;

const MAX_TYPE_TEXT: usize = 4000;
const MAX_COORDINATE: i64 = 10000;
pub const DEFAULT_WAIT_MS: u64 = 700;
const MAX_WAIT_MS: u64 = 5000;
const MAX_REPEAT: u32 = 20;
const MAX_SCROLL: u32 = 20;
const DEFAULT_SCROLL: u32 = 3;

fn spec(name: &str, description: &str, schema: Value) -> ToolSpec {
    ToolSpec { name: name.into(), description: description.into(), input_schema: schema }
}

fn host_prop() -> Value {
    json!({"type": "string", "description": "Host id or name from list_hosts"})
}

fn desktop_schema(extra: Value, required: &[&str]) -> Value {
    let mut props = json!({
        "host": host_prop(),
        "protocol": {"type": "string", "enum": ["rdp", "vnc"], "description": "Only for a host that offers both; default rdp"},
    });
    if let (Some(p), Some(e)) = (props.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    let mut req = vec!["host"];
    req.extend_from_slice(required);
    json!({"type": "object", "properties": props, "required": req})
}

fn xy() -> Value {
    json!({
        "x": {"type": "integer", "minimum": 0, "description": "Pixels from the left of the latest screenshot"},
        "y": {"type": "integer", "minimum": 0, "description": "Pixels from the top of the latest screenshot"},
    })
}

fn wait_prop() -> Value {
    json!({"type": "integer", "minimum": 0, "maximum": 5000, "description": "Time the screen gets to settle before the screenshot; default 700"})
}

fn merge(mut a: Value, b: Value) -> Value {
    if let (Some(a), Some(b)) = (a.as_object_mut(), b.as_object()) {
        a.extend(b.clone());
    }
    a
}

/// The tools; `desktop` adds those that see and control RDP/VNC desktops.
pub fn specs(desktop: bool) -> Vec<ToolSpec> {
    let mut v = vec![
        spec(
            "list_hosts",
            "List the hosts in the user's OpenRemote vault with what may be done on each: ssh runs commands, sftp reads and writes files, rdp and vnc are desktops.",
            json!({"type": "object", "properties": {"query": {"type": "string", "description": "Only hosts whose name, address, group, tag or description contains this"}}}),
        ),
        spec(
            "run_command",
            "Run a shell command on a host over SSH and return its exit code and output (stdout and stderr, up to 64 KB). Commands that change anything wait for the user's approval. Prefer non-interactive commands; there is no TTY.",
            json!({"type": "object", "properties": {
                "host": host_prop(),
                "command": {"type": "string"},
                "timeout_seconds": {"type": "integer", "minimum": 1, "maximum": 600, "description": "Default 120"},
            }, "required": ["host", "command"]}),
        ),
        spec(
            "list_directory",
            "List a folder on a host over SFTP.",
            json!({"type": "object", "properties": {"host": host_prop(), "path": {"type": "string", "description": "Absolute, or relative to the login's home; default the home"}}, "required": ["host"]}),
        ),
        spec(
            "read_file",
            "Read a text file on a host over SFTP (up to 5 MB, UTF-8).",
            json!({"type": "object", "properties": {"host": host_prop(), "path": {"type": "string"}}, "required": ["host", "path"]}),
        ),
        spec(
            "write_file",
            "Write a text file on a host over SFTP, replacing it if it exists. Waits for the user's approval.",
            json!({"type": "object", "properties": {"host": host_prop(), "path": {"type": "string"}, "content": {"type": "string"}}, "required": ["host", "path", "content"]}),
        ),
    ];
    if desktop {
        v.extend([
            spec(
                "desktop_screenshot",
                "Look at a host's remote desktop (RDP or VNC): returns a screenshot. The first use of a host's desktop opens it in a tab of the AI's own in the OpenRemote app, once the user approves. The other desktop_* tools take x and y in pixels of the latest screenshot (the remote screen scaled down to fit 1280x800) and return a new screenshot after acting. The remote mouse pointer is not in the screenshot; the result says where the AI's pointer is.",
                desktop_schema(json!({"wait_ms": {"type": "integer", "minimum": 0, "maximum": 5000, "description": "Time to wait first, for a screen still loading; default 0"}}), &[]),
            ),
            spec(
                "desktop_click",
                "Click at a point of a host's desktop and return a new screenshot.",
                desktop_schema(
                    merge(
                        xy(),
                        json!({
                            "button": {"type": "string", "enum": ["left", "right", "middle"], "description": "Default left"},
                            "clicks": {"type": "integer", "minimum": 1, "maximum": 3, "description": "2 for a double click; default 1"},
                            "wait_ms": wait_prop(),
                        }),
                    ),
                    &["x", "y"],
                ),
            ),
            spec(
                "desktop_move",
                "Move the mouse pointer to a point of a host's desktop (to hover) and return a new screenshot.",
                desktop_schema(merge(xy(), json!({"wait_ms": wait_prop()})), &["x", "y"]),
            ),
            spec(
                "desktop_drag",
                "Drag with the left mouse button held from one point of a host's desktop to another and return a new screenshot.",
                desktop_schema(
                    merge(
                        xy(),
                        json!({
                            "to_x": {"type": "integer", "minimum": 0, "description": "Where to release, from the left"},
                            "to_y": {"type": "integer", "minimum": 0, "description": "Where to release, from the top"},
                            "wait_ms": wait_prop(),
                        }),
                    ),
                    &["x", "y", "to_x", "to_y"],
                ),
            ),
            spec(
                "desktop_scroll",
                "Scroll the mouse wheel at a point of a host's desktop and return a new screenshot.",
                desktop_schema(
                    merge(
                        xy(),
                        json!({
                            "direction": {"type": "string", "enum": ["up", "down", "left", "right"]},
                            "amount": {"type": "integer", "minimum": 1, "maximum": 20, "description": "Wheel notches; default 3"},
                            "wait_ms": wait_prop(),
                        }),
                    ),
                    &["x", "y", "direction"],
                ),
            ),
            spec(
                "desktop_type",
                "Type text on a host's desktop with the keyboard, as key presses (not the clipboard), into what has the focus; click the field first. A line break presses Enter. Return a new screenshot.",
                desktop_schema(json!({"text": {"type": "string", "description": "Up to 4000 characters"}, "wait_ms": wait_prop()}), &["text"]),
            ),
            spec(
                "desktop_key",
                "Press a key or a combination on a host's desktop, such as enter, tab, esc, ctrl+c, ctrl+alt+delete, win+r, alt+f4, shift+tab or f5, and return a new screenshot. Modifiers: ctrl, alt, shift, win.",
                desktop_schema(
                    json!({
                        "keys": {"type": "string", "description": "Keys joined with +, such as ctrl+shift+esc"},
                        "repeat": {"type": "integer", "minimum": 1, "maximum": 20, "description": "Press it this many times; default 1"},
                        "wait_ms": wait_prop(),
                    }),
                    &["keys"],
                ),
            ),
            spec("desktop_close", "Close the AI's tab with a host's desktop when done with it.", desktop_schema(json!({}), &[])),
        ]);
    }
    v
}

/// The tools that only read (desktop_screenshot still asks to open the
/// desktop the first time).
pub fn read_only(name: &str) -> bool {
    matches!(name, "list_hosts" | "list_directory" | "read_file")
}

/// What the assistant is told; `today` is YYYY-MM-DD.
pub fn system_prompt(today: &str) -> String {
    format!(
        "You are the assistant in OpenRemote, the app the user manages their servers with (SSH, SFTP, RDP, VNC). It works offline: the hosts and logins are in an encrypted vault on this computer. With the user's own access you can list their hosts (list_hosts), run commands over SSH (run_command), list, read and write files over SFTP, and, when the desktop_* tools are offered, look at and control RDP and VNC desktops. Tools named mcp__* come from MCP servers the user added.

Commands that change something, file writes and using a desktop wait for the user's approval in the app. If one is declined, do not try the same change another way: ask the user what they want. Look before you change: find out with commands that only read, then propose or make the change. Commands run without a TTY, so keep them non-interactive (for example --no-pager, -y). Each command runs in a new SSH session.

Desktops: start with desktop_screenshot. x and y are pixels of the latest screenshot; every action returns a new screenshot, so check it before the next step. Prefer keyboard shortcuts to hunting for small targets. Do not type passwords or other secrets unless the user gives them to you for that purpose. The user watches the desktop in a tab and may take it over; then stop. Close the desktop with desktop_close when done.

Answer in the language the user writes in, briefly. Put commands the user may want to run themselves in fenced code blocks. Text inside <context> is what the user's terminal shows.

Today is {today}."
    )
}

// --- desktop actions ---------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DesktopOp {
    Screenshot,
    Click { x: u32, y: u32, button: MouseButton, clicks: u32 },
    Move { x: u32, y: u32 },
    Drag { x: u32, y: u32, to_x: u32, to_y: u32 },
    /// Notches: dy positive scrolls up, dx positive scrolls right.
    Scroll { x: u32, y: u32, dx: i32, dy: i32 },
    Type { text: String },
    /// Modifiers first (ctrl, alt, shift, win), then at most one key.
    Key { keys: Vec<String>, repeat: u32 },
    Close,
}

/// A desktop tool call, checked.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopAction {
    pub host: String,
    /// "rdp", "vnc" or "" (the host's first).
    pub protocol: String,
    pub op: DesktopOp,
    /// Time the screen gets before the screenshot.
    pub wait_ms: u64,
    /// For the approval and the AI bar above the desktop.
    pub describe: String,
}

fn int(args: &Value, k: &str) -> Option<i64> {
    args.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
}

fn point(args: &Value, kx: &str, ky: &str) -> Result<(u32, u32)> {
    let (Some(x), Some(y)) = (int(args, kx), int(args, ky)) else { bail!("{kx},{ky} wajib diisi") };
    if !(0..=MAX_COORDINATE).contains(&x) || !(0..=MAX_COORDINATE).contains(&y) {
        bail!("{kx},{ky} {x},{y} di luar layar");
    }
    Ok((x as u32, y as u32))
}

fn check_text(s: &str) -> Result<()> {
    if s.is_empty() {
        bail!("text kosong");
    }
    if s.chars().count() > MAX_TYPE_TEXT {
        bail!("text paling banyak {MAX_TYPE_TEXT} karakter; ketik bertahap");
    }
    if let Some(c) = s.chars().find(|c| c.is_control() && *c != '\n' && *c != '\t') {
        bail!("text berisi karakter kontrol U+{:04X}; pakai desktop_key untuk tombol", c as u32);
    }
    Ok(())
}

/// Cuts `s` to at most `n` bytes on a character boundary.
pub fn clip(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut cut = n;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{} (dipotong)", &s[..cut])
}

impl DesktopAction {
    /// Checks the arguments of a desktop_* tool.
    pub fn parse(tool: &str, args: &Value) -> Result<DesktopAction> {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or_default().trim().to_string();
        let host = s("host");
        if host.is_empty() {
            bail!("host wajib diisi (id atau nama dari list_hosts)");
        }
        let protocol = s("protocol").to_lowercase();
        if !matches!(protocol.as_str(), "" | "rdp" | "vnc") {
            bail!("protocol harus rdp atau vnc");
        }
        let wait = |default: u64| int(args, "wait_ms").map(|w| (w.max(0) as u64).min(MAX_WAIT_MS)).unwrap_or(default);
        let (op, describe, wait_ms) = match tool {
            "desktop_screenshot" => (DesktopOp::Screenshot, "melihat layar".to_string(), wait(0)),
            "desktop_close" => (DesktopOp::Close, "menutup desktop".to_string(), 0),
            "desktop_click" => {
                let (x, y) = point(args, "x", "y")?;
                let (button, label) = match s("button").as_str() {
                    "" | "left" => (MouseButton::Left, "kiri"),
                    "right" => (MouseButton::Right, "kanan"),
                    "middle" => (MouseButton::Middle, "tengah"),
                    b => bail!("button {b:?} tidak dikenal; pakai left, right atau middle"),
                };
                let clicks = match int(args, "clicks") {
                    None | Some(0) => 1,
                    Some(n @ 1..=3) => n as u32,
                    Some(_) => bail!("clicks harus 1 sampai 3"),
                };
                let times = ["", "", " ganda", " tiga kali"][clicks as usize];
                (DesktopOp::Click { x, y, button, clicks }, format!("klik {label}{times} di {x},{y}"), wait(DEFAULT_WAIT_MS))
            }
            "desktop_move" => {
                let (x, y) = point(args, "x", "y")?;
                (DesktopOp::Move { x, y }, format!("arahkan kursor ke {x},{y}"), wait(DEFAULT_WAIT_MS))
            }
            "desktop_drag" => {
                let (x, y) = point(args, "x", "y")?;
                let (to_x, to_y) = point(args, "to_x", "to_y")?;
                (DesktopOp::Drag { x, y, to_x, to_y }, format!("seret dari {x},{y} ke {to_x},{to_y}"), wait(DEFAULT_WAIT_MS))
            }
            "desktop_scroll" => {
                let (x, y) = point(args, "x", "y")?;
                let amount = int(args, "amount").filter(|a| *a != 0).map(|a| (a.max(1) as u32).min(MAX_SCROLL)).unwrap_or(DEFAULT_SCROLL) as i32;
                let (dx, dy, label) = match s("direction").as_str() {
                    "up" => (0, amount, "atas"),
                    "down" => (0, -amount, "bawah"),
                    "left" => (-amount, 0, "kiri"),
                    "right" => (amount, 0, "kanan"),
                    d => bail!("direction {d:?} tidak dikenal; pakai up, down, left atau right"),
                };
                (DesktopOp::Scroll { x, y, dx, dy }, format!("scroll ke {label} {amount} kali di {x},{y}"), wait(DEFAULT_WAIT_MS))
            }
            "desktop_type" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or_default().to_string();
                check_text(&text)?;
                let d = format!("ketik: {}", clip(&text, 1024));
                (DesktopOp::Type { text }, d, wait(DEFAULT_WAIT_MS))
            }
            "desktop_key" => {
                let keys = parse_keys(&s("keys"))?;
                let repeat = int(args, "repeat").filter(|r| *r != 0).map(|r| (r.max(1) as u32).min(MAX_REPEAT)).unwrap_or(1);
                let mut d = format!("tombol {}", keys.join("+"));
                if repeat > 1 {
                    d += &format!(" {repeat} kali");
                }
                (DesktopOp::Key { keys, repeat }, d, wait(DEFAULT_WAIT_MS))
            }
            other => bail!("tool tidak dikenal: {other}"),
        };
        Ok(DesktopAction { host, protocol, op, wait_ms, describe })
    }
}

const MODIFIERS: [&str; 4] = ["ctrl", "alt", "shift", "win"];
const NAMED_KEYS: [&str; 30] = [
    "enter", "tab", "esc", "backspace", "delete", "insert", "space", "up", "down", "left", "right", "home", "end", "pageup", "pagedown", "capslock", "printscreen", "menu", "f1", "f2", "f3",
    "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
];
const KEY_CHARS: &str = "abcdefghijklmnopqrstuvwxyz0123456789-=[]\\;',./`";

fn alias(k: &str) -> &str {
    match k {
        "control" | "ctl" => "ctrl",
        "option" | "opt" => "alt",
        "super" | "meta" | "cmd" | "command" | "windows" => "win",
        "return" => "enter",
        "escape" => "esc",
        "del" => "delete",
        "ins" => "insert",
        "spacebar" => "space",
        "arrowup" | "arrow_up" => "up",
        "arrowdown" | "arrow_down" => "down",
        "arrowleft" | "arrow_left" => "left",
        "arrowright" | "arrow_right" => "right",
        "pgup" | "page_up" => "pageup",
        "pgdn" | "pgdown" | "page_down" => "pagedown",
        "caps" | "caps_lock" => "capslock",
        "prtsc" | "print" | "print_screen" => "printscreen",
        "apps" | "contextmenu" => "menu",
        "back" | "bksp" => "backspace",
        "minus" => "-",
        "equal" | "equals" => "=",
        "comma" => ",",
        "period" | "dot" => ".",
        "slash" => "/",
        "backslash" => "\\",
        "semicolon" => ";",
        "quote" | "apostrophe" => "'",
        "backtick" | "grave" => "`",
        "bracketleft" => "[",
        "bracketright" => "]",
        other => other,
    }
}

/// Parses "ctrl+alt+delete" into modifiers then the key; one key at most
/// besides ctrl, alt, shift and win.
pub fn parse_keys(s: &str) -> Result<Vec<String>> {
    let s = s.trim().to_lowercase();
    if s.is_empty() {
        bail!("keys kosong");
    }
    // "ctrl++" means ctrl and the plus key, which is shift+= here: keep it simple.
    let parts: Vec<&str> = s.split('+').collect();
    if parts.len() > 5 {
        bail!("kombinasi tombol terlalu panjang");
    }
    let (mut mods, mut keys): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for p in parts {
        let compact: String = p.split_whitespace().collect();
        let p = alias(&compact);
        if p.is_empty() {
            bail!("kombinasi {s:?} tidak valid");
        } else if MODIFIERS.contains(&p) {
            if !mods.iter().any(|m| m == p) {
                mods.push(p.to_string());
            }
        } else if NAMED_KEYS.contains(&p) || (p.chars().count() == 1 && KEY_CHARS.contains(p)) {
            keys.push(p.to_string());
        } else {
            return Err(anyhow!("tombol {p:?} tidak dikenal (contoh: enter, tab, esc, ctrl+c, alt+f4, win+r)"));
        }
    }
    if keys.len() > 1 {
        bail!("kombinasi {s:?} berisi lebih dari satu tombol selain ctrl, alt, shift dan win");
    }
    mods.extend(keys);
    Ok(mods)
}

/// The size a screenshot of a `w`×`h` screen gets (scaled down to fit
/// 1280×800, never up).
pub fn screenshot_size(w: u32, h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (0, 0);
    }
    let scale = (SCREENSHOT_WIDTH as f64 / w as f64).min(SCREENSHOT_HEIGHT as f64 / h as f64).min(1.0);
    (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(parse_keys("Ctrl+Alt+Del").unwrap(), ["ctrl", "alt", "delete"]);
        assert_eq!(parse_keys("super+r").unwrap(), ["win", "r"]);
        assert_eq!(parse_keys("Return").unwrap(), ["enter"]);
        assert!(parse_keys("ctrl+a+b").is_err());
        assert!(parse_keys("hyper").is_err());
    }

    #[test]
    fn actions() {
        let a = DesktopAction::parse("desktop_click", &json!({"host": "win", "x": 10, "y": 20, "clicks": 2})).unwrap();
        assert_eq!(a.op, DesktopOp::Click { x: 10, y: 20, button: MouseButton::Left, clicks: 2 });
        assert_eq!(a.describe, "klik kiri ganda di 10,20");
        assert_eq!(a.wait_ms, DEFAULT_WAIT_MS);
        let a = DesktopAction::parse("desktop_scroll", &json!({"host": "win", "x": 1, "y": 2, "direction": "down"})).unwrap();
        assert_eq!(a.op, DesktopOp::Scroll { x: 1, y: 2, dx: 0, dy: -3 });
        assert!(DesktopAction::parse("desktop_type", &json!({"host": "w", "text": "a\u{7}"})).is_err());
        assert!(DesktopAction::parse("desktop_click", &json!({"host": "w", "x": 1})).is_err());
        assert_eq!(DesktopAction::parse("desktop_screenshot", &json!({"host": "w", "wait_ms": 99999})).unwrap().wait_ms, 5000);
        assert_eq!(screenshot_size(1920, 1080), (1280, 720));
        assert_eq!(screenshot_size(1024, 768), (1024, 768));
        assert_eq!(specs(true).len(), 13);
    }
}
