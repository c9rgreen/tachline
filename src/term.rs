//! Terminal emulation for the tests and for `tachline explore`: apply a
//! line's SGR escapes and report the colors each character is drawn in,
//! against a real palette when one is wanted. The tests measure text
//! contrast with it, the way a reader sees it; the explorer draws its
//! previews with it.

/// A terminal color theme: default background and foreground, and the 16
/// ANSI colors, as `0xRRGGBB`.
pub struct Palette {
    pub name: &'static str,
    pub bg: u32,
    pub fg: u32,
    pub ansi: [u32; 16],
}

/// The Cyclotron light and dark themes, which the default colors are
/// tuned for. Their ANSI black is a border tone a step off the background,
/// and their bright red is orange.
pub const PALETTES: &[Palette] = &[
    Palette {
        name: "cyclotron (light)",
        bg: 0xf2f0e8,
        fg: 0x2a2920,
        ansi: [
            0xd4d1c7, 0xb83a2e, 0x3a7a4a, 0x8a7520, 0x3a6a90, 0x6a558a, 0x188580, 0x2a2920,
            0x4a4538, 0xb84820, 0x3a7a4a, 0x8a7520, 0x3a6a90, 0xa85878, 0x188580, 0x2a2920,
        ],
    },
    Palette {
        name: "cyclotron (dark)",
        bg: 0x1a1813,
        fg: 0xcfcec3,
        ansi: [
            0x323028, 0xfe7a6a, 0x77b884, 0xc8b362, 0x75a6cf, 0xa690c9, 0x64c3bd, 0xcfcec3,
            0xc4beaf, 0xfd8760, 0x77b884, 0xc8b362, 0x75a6cf, 0xeb94b5, 0x64c3bd, 0xcfcec3,
        ],
    },
];

#[cfg(test)]
pub struct Cell {
    pub ch: char,
    pub fg: u32,
    pub bg: u32,
}

/// A color as SGR names it, before any palette gives it a value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Spec {
    Default,
    Index(u8),
    Rgb(u32),
}

/// A printed character and the SGR state it is printed in. With `reverse`
/// set the two colors are shown the other way round.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Styled {
    pub ch: char,
    pub fg: Spec,
    pub bg: Spec,
    pub reverse: bool,
}

/// Every printed character of `line` with its SGR state. `strict` panics on
/// anything but the SGR codes the renderer is known to write, so that a
/// test never measures a line this emulation misreads. Otherwise such a
/// sequence is skipped, as a config's glyphs can hold anything.
pub fn parse(line: &str, strict: bool) -> Vec<Styled> {
    let (mut fg, mut bg, mut reverse) = (Spec::Default, Spec::Default, false);
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            if !ch.is_control() {
                out.push(Styled {
                    ch,
                    fg,
                    bg,
                    reverse,
                });
            }
            continue;
        }
        if chars.peek() != Some(&'[') {
            assert!(!strict, "only CSI sequences expected");
            continue;
        }
        chars.next();
        let mut params = String::new();
        let mut sgr = false;
        for c in chars.by_ref() {
            if c == 'm' {
                sgr = true;
                break;
            }
            if !(c.is_ascii_digit() || c == ';') {
                assert!(!strict, "only SGR expected: {c:?}");
                break;
            }
            params.push(c);
        }
        if !sgr {
            continue;
        }
        let p: Vec<u32> = params.split(';').map(|x| x.parse().unwrap_or(0)).collect();
        let at = |i: usize| p.get(i).copied().unwrap_or(0);
        let mut i = 0;
        while i < p.len() {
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
                n @ (38 | 48) => {
                    let (s, used) = match at(i + 1) {
                        5 => (Spec::Index(at(i + 2) as u8), 3),
                        2 => (
                            Spec::Rgb(
                                (at(i + 2) & 0xff) << 16
                                    | (at(i + 3) & 0xff) << 8
                                    | at(i + 4) & 0xff,
                            ),
                            5,
                        ),
                        other => {
                            assert!(!strict, "bad extended color {other:?}");
                            break;
                        }
                    };
                    if n == 38 {
                        fg = s
                    } else {
                        bg = s
                    }
                    i += used - 1;
                }
                n => assert!(!strict, "unexpected SGR {n}"),
            }
            i += 1;
        }
    }
    out
}

impl Palette {
    pub fn resolve(&self, s: Spec, default: u32) -> u32 {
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

    /// Every printed character with the colors it is drawn in.
    #[cfg(test)]
    pub fn cells(&self, line: &str) -> Vec<Cell> {
        parse(line, true)
            .into_iter()
            .map(|s| {
                let (f, b) = (self.resolve(s.fg, self.fg), self.resolve(s.bg, self.bg));
                let (fg, bg) = if s.reverse { (b, f) } else { (f, b) };
                Cell { ch: s.ch, fg, bg }
            })
            .collect()
    }
}

/// WCAG 2 contrast ratio between two colors.
#[cfg(test)]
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
#[cfg(test)]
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
