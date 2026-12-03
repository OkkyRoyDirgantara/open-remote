//! Terminal colour schemes and alacritty colours to GPUI colours.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use gpui_kit::{Hsla, Rgba};

/// A colour scheme: 16 ANSI colours plus foreground, background, cursor
/// and selection.
#[derive(Clone)]
pub struct Scheme {
    pub name: &'static str,
    pub label: &'static str,
    pub ansi: [u32; 16],
    pub fg: u32,
    pub bg: u32,
    pub cursor: u32,
    pub selection: u32,
}

/// MyRemote's terminal themes (lib/terminalThemes.ts), same colours.
pub const SCHEMES: &[Scheme] = &[
    Scheme {
        name: "openremote",
        label: "OpenRemote",
        ansi: [0x27272a, 0xf87171, 0x4ade80, 0xfacc15, 0x60a5fa, 0xc084fc, 0x22d3ee, 0xe4e4e7, 0x52525b, 0xfca5a5, 0x86efac, 0xfde047, 0x93c5fd, 0xd8b4fe, 0x67e8f9, 0xfafafa],
        fg: 0xe4e4e7,
        bg: 0x141416,
        cursor: 0xe4e4e7,
        selection: 0x71717a,
    },
    Scheme {
        name: "dracula",
        label: "Dracula",
        ansi: [0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff],
        fg: 0xf8f8f2,
        bg: 0x282a36,
        cursor: 0xf8f8f2,
        selection: 0x44475a,
    },
    Scheme {
        name: "nord",
        label: "Nord",
        ansi: [0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4],
        fg: 0xd8dee9,
        bg: 0x2e3440,
        cursor: 0xd8dee9,
        selection: 0x434c5e,
    },
    Scheme {
        name: "solarized-dark",
        label: "Solarized Dark",
        ansi: [0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x586e75, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3],
        fg: 0x839496,
        bg: 0x002b36,
        cursor: 0x93a1a1,
        selection: 0x073642,
    },
    Scheme {
        name: "gruvbox",
        label: "Gruvbox Dark",
        ansi: [0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2],
        fg: 0xebdbb2,
        bg: 0x282828,
        cursor: 0xebdbb2,
        selection: 0x504945,
    },
    Scheme {
        name: "one-dark",
        label: "One Dark",
        ansi: [0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xabb2bf, 0x5c6370, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff],
        fg: 0xabb2bf,
        bg: 0x282c34,
        cursor: 0x528bff,
        selection: 0x3e4451,
    },
    Scheme {
        name: "solarized-light",
        label: "Solarized Light",
        ansi: [0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3],
        fg: 0x657b83,
        bg: 0xfdf6e3,
        cursor: 0x586e75,
        selection: 0xeee8d5,
    },
    Scheme {
        name: "light",
        label: "Terang",
        ansi: [0x27272a, 0xdc2626, 0x16a34a, 0xca8a04, 0x2563eb, 0x9333ea, 0x0891b2, 0xd4d4d8, 0x71717a, 0xef4444, 0x22c55e, 0xeab308, 0x3b82f6, 0xa855f7, 0x06b6d4, 0xf4f4f5],
        fg: 0x27272a,
        bg: 0xffffff,
        cursor: 0x27272a,
        selection: 0xd4d4d8,
    },
];

pub fn scheme(name: &str) -> &'static Scheme {
    SCHEMES.iter().find(|s| s.name == name).unwrap_or(&SCHEMES[0])
}

pub fn hex(c: u32) -> Hsla {
    Rgba { r: ((c >> 16) & 0xff) as f32 / 255., g: ((c >> 8) & 0xff) as f32 / 255., b: (c & 0xff) as f32 / 255., a: 1. }.into()
}

fn rgb(c: Rgb) -> Hsla {
    Rgba { r: c.r as f32 / 255., g: c.g as f32 / 255., b: c.b as f32 / 255., a: 1. }.into()
}

/// The 256-colour palette entry `i` (16-255; 0-15 come from the scheme).
fn indexed(i: u8) -> Hsla {
    if i >= 232 {
        let v = 8 + (i - 232) as u32 * 10;
        return hex(v << 16 | v << 8 | v);
    }
    let i = i as u32 - 16;
    let step = |x: u32| if x == 0 { 0 } else { 55 + x * 40 };
    hex(step(i / 36) << 16 | step((i / 6) % 6) << 8 | step(i % 6))
}

/// Resolves a cell colour. `bold` brightens the eight normal colours.
pub fn resolve(c: Color, s: &Scheme, overrides: &Colors, bold: bool) -> Hsla {
    match c {
        Color::Spec(rgbv) => rgb(rgbv),
        Color::Indexed(i) => {
            if let Some(o) = overrides[i as usize] {
                return rgb(o);
            }
            let i = if bold && i < 8 { i + 8 } else { i };
            if i < 16 { hex(s.ansi[i as usize]) } else { indexed(i) }
        }
        Color::Named(n) => {
            if let Some(o) = overrides[n as usize] {
                return rgb(o);
            }
            let ix = n as usize;
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground => hex(s.fg),
                NamedColor::Background => hex(s.bg),
                NamedColor::Cursor => hex(s.cursor),
                NamedColor::DimForeground => hex(s.fg).opacity(0.7),
                _ if ix < 8 && bold => hex(s.ansi[ix + 8]),
                _ if ix < 16 => hex(s.ansi[ix]),
                _ if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&ix) => hex(s.ansi[ix - NamedColor::DimBlack as usize]).opacity(0.7),
                _ => hex(s.fg),
            }
        }
    }
}
