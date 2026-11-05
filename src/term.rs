//! Test-only terminal emulation: apply a line's SGR escapes against a real
//! palette and report the colour each character is drawn in, so tests can
//! measure text contrast the way a reader sees it.

/// A terminal colour theme: default background and foreground, and the 16
/// ANSI colours, as `0xRRGGBB`.
pub struct Palette {
    pub name: &'static str,
    pub bg: u32,
    pub fg: u32,
    pub ansi: [u32; 16],
}

/// The light and dark themes of Rex, the terminal this was tuned in, taken
/// from its `themes.json`. These are hard cases: Rex derives the ANSI
/// colours to sit close to the theme's own brightness, so the light theme's
/// colours are mid-tones and its "black" is dark brown.
pub const PALETTES: &[Palette] = &[
    Palette {
        name: "terracotta-noon (light)",
        bg: 0xf9efe6,
        fg: 0x4a382c,
        ansi: [
            0x4a382c, 0xbd4a2d, 0x5f8a3a, 0xa97a16, 0x47709f, 0x9d5680, 0x3e8570, 0xead9c8,
            0x857262, 0xd55c3c, 0x72a248, 0xc18f22, 0x5985b5, 0xb36b95, 0x4d9d86, 0xfefaf5,
        ],
    },
    Palette {
        name: "sonoran-dusk (dark)",
        bg: 0x171412,
        fg: 0xddd0bf,
        ansi: [
            0x26201c, 0xd96e56, 0xa0b06a, 0xe0a45c, 0x8598b0, 0xbd8aa2, 0x92b39c, 0xc2b4a3,
            0x6e6355, 0xe88a72, 0xb8c786, 0xefbc7c, 0xa0b2c8, 0xd1a5b8, 0xaccab4, 0xf2e9dc,
        ],
    },
];

pub struct Cell {
    pub ch: char,
    pub fg: u32,
    pub bg: u32,
}

#[derive(Clone, Copy)]
enum Spec {
    Default,
    Index(u8),
    Rgb(u32),
}

impl Palette {
    fn resolve(&self, s: Spec, default: u32) -> u32 {
        match s {
            Spec::Default => default,
            Spec::Rgb(c) => c,
            Spec::Index(n @ 0..=15) => self.ansi[n as usize],
            Spec::Index(n @ 16..=231) => {
                let n = n - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v as u32 };
                (level(n / 36) << 16) | (level(n / 6 % 6) << 8) | level(n % 6)
            }
            Spec::Index(n) => {
                let v = 8 + 10 * (n as u32 - 232);
                (v << 16) | (v << 8) | v
            }
        }
    }

    /// Every printed character with the colours it is drawn in.
    pub fn cells(&self, line: &str) -> Vec<Cell> {
        let (mut fg, mut bg, mut reverse) = (Spec::Default, Spec::Default, false);
        let mut out = Vec::new();
        let mut chars = line.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch != '\x1b' {
                let (f, b) = (self.resolve(fg, self.fg), self.resolve(bg, self.bg));
                let (f, b) = if reverse { (b, f) } else { (f, b) };
                out.push(Cell { ch, fg: f, bg: b });
                continue;
            }
            assert_eq!(chars.next(), Some('['), "only CSI sequences expected");
            let mut params = String::new();
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
                assert!(c.is_ascii_digit() || c == ';', "only SGR expected: {c:?}");
                params.push(c);
            }
            let p: Vec<u32> = params.split(';').map(|x| x.parse().unwrap_or(0)).collect();
            let mut i = 0;
            while i < p.len() {
                let extended = |i: usize| match p.get(i + 1) {
                    Some(5) => (Spec::Index(p[i + 2] as u8), 3),
                    Some(2) => (Spec::Rgb((p[i + 2] << 16) | (p[i + 3] << 8) | p[i + 4]), 5),
                    other => panic!("bad extended colour {other:?}"),
                };
                match p[i] {
                    0 => (fg, bg, reverse) = (Spec::Default, Spec::Default, false),
                    7 => reverse = true,
                    27 => reverse = false,
                    n @ 30..=37 => fg = Spec::Index((n - 30) as u8),
                    n @ 90..=97 => fg = Spec::Index((n - 90 + 8) as u8),
                    n @ 40..=47 => bg = Spec::Index((n - 40) as u8),
                    n @ 100..=107 => bg = Spec::Index((n - 100 + 8) as u8),
                    39 => fg = Spec::Default,
                    49 => bg = Spec::Default,
                    38 | 48 => {
                        let (s, used) = extended(i);
                        if p[i] == 38 {
                            fg = s
                        } else {
                            bg = s
                        }
                        i += used - 1;
                    }
                    n => panic!("unexpected SGR {n}"),
                }
                i += 1;
            }
        }
        out
    }
}

/// WCAG 2 contrast ratio between two colours.
pub fn contrast(a: u32, b: u32) -> f64 {
    let lum = |c: u32| {
        let ch = |v: u32| {
            let x = v as f64 / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c >> 16 & 0xff) + 0.7152 * ch(c >> 8 & 0xff) + 0.0722 * ch(c & 0xff)
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// The powerline separators, caps and Nerd Font extras (U+E0B0 to
/// U+E0D7): shapes, held to the graphics bar rather than the text one. The
/// branch glyph (U+E0A0) is an icon read like text and stays text.
pub fn is_separator(ch: char) -> bool {
    ('\u{e0b0}'..='\u{e0d7}').contains(&ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulates_reverse_and_resets() {
        let p = &PALETTES[0];
        let cells = p.cells("\x1b[7m\x1b[34m\x1b[49mA\x1b[27m\x1b[40m\x1b[97mB\x1b[0mC");
        assert_eq!((cells[0].fg, cells[0].bg), (p.bg, p.ansi[4]));
        assert_eq!((cells[1].fg, cells[1].bg), (p.ansi[15], p.ansi[0]));
        assert_eq!((cells[2].fg, cells[2].bg), (p.fg, p.bg));
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((contrast(0x000000, 0xffffff) - 21.0).abs() < 1e-9);
        assert!((contrast(0x777777, 0xffffff) - 4.48).abs() < 0.01);
    }
}
