//! Powerline drawing, as in starship's powerline presets: every field is a
//! colored segment, and arrow glyphs join the segments. The left side
//! points right and the right side points left. Two neighbors with the same
//! background get the thin glyph instead of the solid one.

use std::collections::HashMap;

use crate::config::{ColorPair, Config};

const RESET: &str = "\x1b[0m";
const BG_DEFAULT: &str = "\x1b[49m";
const REVERSE: &str = "\x1b[7m";
const REVERSE_OFF: &str = "\x1b[27m";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Color {
    Rgb(u8, u8, u8),
    Index(u8),
}

const NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

impl Color {
    /// `#rrggbb`, `#rgb`, a 256-color index (`"214"`), or one of the 16
    /// ANSI names (`"red"`, `"bright_red"`).
    pub fn parse(s: &str) -> Option<Color> {
        let s = s.trim();
        if let Some(hex) = s.strip_prefix('#') {
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let v = u32::from_str_radix(hex, 16).ok()?;
            return match hex.len() {
                6 => Some(Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)),
                3 => {
                    let d = |n: u32| ((n & 0xf) * 17) as u8;
                    Some(Color::Rgb(d(v >> 8), d(v >> 4), d(v)))
                }
                _ => None,
            };
        }
        if let Ok(n) = s.parse::<u8>() {
            return Some(Color::Index(n));
        }
        let (bright, base) = match s.strip_prefix("bright_") {
            Some(b) => (8, b),
            None => (0, s),
        };
        let i = NAMES.iter().position(|n| *n == base)? as u8;
        Some(Color::Index(i + bright))
    }

    /// The 16 ANSI colors use the basic codes (30–37, 90–97 and their
    /// backgrounds), which every color terminal understands and which
    /// follow the terminal's theme; higher indexes need 256-color support.
    fn sgr(self, background: bool) -> String {
        let bg = if background { 10 } else { 0 };
        match self {
            Color::Index(n @ 0..=7) => format!("\x1b[{}m", 30 + bg + n),
            Color::Index(n @ 8..=15) => format!("\x1b[{}m", 90 + bg + n - 8),
            Color::Rgb(r, g, b) => format!("\x1b[{};2;{r};{g};{b}m", 38 + bg),
            Color::Index(n) => format!("\x1b[{};5;{n}m", 38 + bg),
        }
    }

    fn fg(self) -> String {
        self.sgr(false)
    }

    fn bg(self) -> String {
        self.sgr(true)
    }
}

/// A segment or text color: a real color, or one of the terminal's own
/// two colors, which follow its theme.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paint {
    Color(Color),
    /// The terminal's background color. As text it is light on light
    /// themes and dark on dark ones, which gives it contrast on a theme's
    /// ANSI colors: those are mid-tones on light themes and pastels on dark
    /// ones.
    Background,
    /// The terminal's foreground color: the theme's own text color, so it
    /// contrasts with the background on every theme. As a segment color it
    /// is the one neutral that is dark on light themes and light on dark
    /// ones.
    Foreground,
}

impl Paint {
    /// `"background"`, `"foreground"`, or anything `Color::parse` takes.
    pub fn parse(s: &str) -> Option<Paint> {
        match s.trim() {
            "background" => Some(Paint::Background),
            "foreground" => Some(Paint::Foreground),
            other => Color::parse(other).map(Paint::Color),
        }
    }

    /// As the SGR foreground. `Background` has no such code; the caller
    /// avoids asking for it (see `cell`).
    fn fg(self) -> String {
        match self {
            Paint::Color(c) => c.fg(),
            Paint::Foreground | Paint::Background => "\x1b[39m".into(),
        }
    }

    /// As the SGR background. `Foreground` has no such code; see `cell`.
    fn bg(self) -> String {
        match self {
            Paint::Color(c) => c.bg(),
            Paint::Background | Paint::Foreground => BG_DEFAULT.into(),
        }
    }
}

/// `s` drawn in `fg` on `bg`. SGR has codes for the terminal's default
/// foreground and background only in their own places, so showing the
/// background color as text, or the foreground color as a fill, takes
/// reverse video: the two are set the other way round and swapped. Reverse
/// video is switched off again afterwards.
fn cell(out: &mut String, fg: Paint, bg: Paint, s: &str) {
    if fg == Paint::Background || bg == Paint::Foreground {
        out.push_str(REVERSE);
        out.push_str(&bg.fg());
        out.push_str(&fg.bg());
        out.push_str(s);
        out.push_str(REVERSE_OFF);
    } else {
        out.push_str(&bg.bg());
        out.push_str(&fg.fg());
        out.push_str(s);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Pair {
    bg: Paint,
    fg: Paint,
}

/// What a segment needs: its text and the module that made it, which
/// picks its colors.
pub struct Segment<'a> {
    pub text: &'a str,
    pub module: &'a str,
}

pub struct Powerline {
    separator: String,
    thin: String,
    right_separator: String,
    right_thin: String,
    left_cap: String,
    right_cap: String,
    gap: bool,
    notch: String,
    right_notch: String,
    colors: HashMap<String, Pair>,
    fallback: Pair,
}

/// Used only if `colors.default` itself is missing or unparseable.
const LAST_RESORT: Pair = Pair {
    bg: Paint::Foreground,
    fg: Paint::Background,
};

impl Powerline {
    pub fn new(cfg: &Config) -> Self {
        let fallback = cfg
            .colors
            .get("default")
            .map(|p| resolve(p, LAST_RESORT))
            .unwrap_or(LAST_RESORT);
        let colors = cfg
            .colors
            .iter()
            .map(|(name, p)| (name.clone(), resolve(p, fallback)))
            .collect();
        let p = &cfg.powerline;
        Powerline {
            separator: p.separator.clone(),
            thin: p.thin.clone(),
            right_separator: p.right_separator.clone(),
            right_thin: p.right_thin.clone(),
            left_cap: p.left_cap.clone(),
            right_cap: p.right_cap.clone(),
            gap: p.gap,
            notch: p.notch.clone(),
            right_notch: p.right_notch.clone(),
            colors,
            fallback,
        }
    }

    fn pair(&self, s: &Segment) -> Pair {
        self.colors.get(s.module).copied().unwrap_or(self.fallback)
    }

    /// A thin divider between two segments of the same color, drawn in
    /// their text color, which is the one color known to show on the fill.
    fn divider(out: &mut String, p: Pair, glyph: &str) {
        cell(out, p.fg, p.bg, glyph);
    }

    fn body(out: &mut String, p: Pair, text: &str) {
        cell(out, p.fg, p.bg, &format!(" {text} "));
    }

    /// Left side: segments pointing right, ending in an arrow into the
    /// terminal's own background.
    pub fn left(&self, segs: &[Segment]) -> String {
        let pairs: Vec<Pair> = segs.iter().map(|s| self.pair(s)).collect();
        let mut out = String::new();
        if let Some(first) = pairs.first()
            && !self.left_cap.is_empty()
        {
            cell(&mut out, first.bg, Paint::Background, &self.left_cap);
        }
        for (i, (s, &p)) in segs.iter().zip(&pairs).enumerate() {
            Self::body(&mut out, p, s.text);
            match pairs.get(i + 1) {
                Some(next) if next.bg == p.bg => Self::divider(&mut out, p, &self.thin),
                Some(next) if self.gap => {
                    // p's point on the background, then next notched to
                    // fit: the inverse arrow, in next's color.
                    cell(&mut out, p.bg, Paint::Background, &self.separator);
                    cell(&mut out, next.bg, Paint::Background, &self.notch);
                }
                Some(next) => cell(&mut out, p.bg, next.bg, &self.separator),
                None => cell(&mut out, p.bg, Paint::Background, &self.separator),
            }
        }
        if !out.is_empty() {
            out.push_str(RESET);
        }
        out
    }

    /// Right side: segments pointing left, starting with an arrow out of the
    /// terminal's own background and running to the right edge.
    pub fn right(&self, segs: &[Segment]) -> String {
        let pairs: Vec<Pair> = segs.iter().map(|s| self.pair(s)).collect();
        let mut out = String::new();
        let mut prev: Option<Pair> = None;
        for (s, &p) in segs.iter().zip(&pairs) {
            match prev {
                None => cell(&mut out, p.bg, Paint::Background, &self.right_separator),
                Some(q) if q.bg == p.bg => Self::divider(&mut out, p, &self.right_thin),
                Some(q) if self.gap => {
                    // q notched to fit (the inverse arrow, in q's color),
                    // then p's point on the background.
                    cell(&mut out, q.bg, Paint::Background, &self.right_notch);
                    cell(&mut out, p.bg, Paint::Background, &self.right_separator);
                }
                Some(q) => cell(&mut out, p.bg, q.bg, &self.right_separator),
            }
            Self::body(&mut out, p, s.text);
            prev = Some(p);
        }
        if let Some(last) = prev {
            if !self.right_cap.is_empty() {
                cell(&mut out, last.bg, Paint::Background, &self.right_cap);
            }
            out.push_str(RESET);
        }
        out
    }
}

fn resolve(p: &ColorPair, fallback: Pair) -> Pair {
    let pick = |s: &Option<String>, d: Paint| s.as_deref().and_then(Paint::parse).unwrap_or(d);
    Pair {
        bg: pick(&p.bg, fallback.bg),
        fg: pick(&p.fg, fallback.fg),
    }
}

/// Display width, ignoring SGR escape sequences.
pub fn visible_width(s: &str) -> usize {
    use unicode_width::UnicodeWidthChar;
    let mut w = 0;
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            // CSI: ESC [ parameters, then one final byte in @..~.
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        w += ch.width().unwrap_or(0);
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    #[test]
    fn color_formats() {
        assert_eq!(Color::parse("#1e1e2e"), Some(Color::Rgb(0x1e, 0x1e, 0x2e)));
        assert_eq!(Color::parse("#fa0"), Some(Color::Rgb(0xff, 0xaa, 0x00)));
        assert_eq!(Color::parse("214"), Some(Color::Index(214)));
        assert_eq!(Color::parse("bright_red"), Some(Color::Index(9)));
        assert_eq!(Color::parse("blue"), Some(Color::Index(4)));
        assert_eq!(Color::parse("#+fffff"), None);
        assert_eq!(Color::parse("256"), None);
        assert_eq!(Color::parse("teal"), None);
    }

    #[test]
    fn ansi_colors_use_basic_codes() {
        assert_eq!(Color::Index(3).fg(), "\x1b[33m");
        assert_eq!(Color::Index(3).bg(), "\x1b[43m");
        assert_eq!(Color::Index(8).fg(), "\x1b[90m");
        assert_eq!(Color::Index(14).bg(), "\x1b[106m");
        assert_eq!(Color::Index(214).fg(), "\x1b[38;5;214m");
        assert_eq!(Color::Rgb(1, 2, 3).bg(), "\x1b[48;2;1;2;3m");
    }

    #[test]
    fn cells_use_reverse_video_only_when_needed() {
        let blue = Paint::Color(Color::Index(4));
        let cases = [
            // Background text on a color.
            (Paint::Background, blue, "\x1b[7m\x1b[34m\x1b[49mx\x1b[27m"),
            // Background text on a foreground-colored fill.
            (
                Paint::Background,
                Paint::Foreground,
                "\x1b[7m\x1b[39m\x1b[49mx\x1b[27m",
            ),
            // A color on a foreground-colored fill, e.g. an arrow into it.
            (blue, Paint::Foreground, "\x1b[7m\x1b[39m\x1b[44mx\x1b[27m"),
            // Plain cases need no reverse video.
            (Paint::Foreground, blue, "\x1b[44m\x1b[39mx"),
            (blue, Paint::Background, "\x1b[49m\x1b[34mx"),
        ];
        for (fg, bg, want) in cases {
            let mut out = String::new();
            cell(&mut out, fg, bg, "x");
            assert_eq!(out, want, "{fg:?} on {bg:?}");
        }
        assert_eq!(Paint::parse("background"), Some(Paint::Background));
        assert_eq!(Paint::parse("foreground"), Some(Paint::Foreground));
        assert_eq!(Color::parse("background"), None);
    }

    #[test]
    fn dividers_on_knockout_fills_use_reverse_video() {
        let pl = Powerline::new(&mixed());
        let s = pl.right(&[seg("5h", "session"), seg("5h", "session")]);
        assert!(
            s.contains("\x1b[7m\x1b[34m\x1b[49m\u{e0b3}\x1b[27m"),
            "{s:?}"
        );
        let s = pl.left(&[seg("$1", "cost"), seg("ctx", "context")]);
        assert!(
            s.contains("\x1b[7m\x1b[39m\x1b[49m\u{e0b1}\x1b[27m"),
            "{s:?}"
        );
    }

    #[test]
    fn width_skips_escapes() {
        assert_eq!(visible_width("\x1b[38;2;1;2;3mab\x1b[0m\u{e0b0}"), 3);
    }

    fn seg<'a>(text: &'a str, module: &'a str) -> Segment<'a> {
        Segment { text, module }
    }

    /// One neutral fill, with `model` and `session` in blue so that
    /// segments of two colors meet, and the notched gap on.
    fn mixed() -> config::Config {
        let pair = |bg: &str| config::ColorPair {
            bg: Some(bg.into()),
            fg: Some("background".into()),
        };
        let mut cfg = config::defaults();
        cfg.powerline.gap = true;
        cfg.colors.clear();
        cfg.colors.insert("default".into(), pair("foreground"));
        cfg.colors.insert("model".into(), pair("blue"));
        cfg.colors.insert("session".into(), pair("blue"));
        cfg
    }

    #[test]
    fn defaults_leave_no_gaps() {
        let pl = Powerline::new(&config::defaults());
        let segs: Vec<Segment> = config::MODULES.iter().map(|m| seg("x", m)).collect();
        for s in [pl.left(&segs), pl.right(&segs)] {
            assert_eq!(s.matches(['\u{e0d6}', '\u{e0d7}']).count(), 0, "{s:?}");
        }
    }

    #[test]
    fn dividers_take_the_text_color() {
        let mut cfg = config::defaults();
        cfg.colors.insert(
            "cost".into(),
            config::ColorPair {
                bg: Some("black".into()),
                fg: Some("foreground".into()),
            },
        );
        let s = Powerline::new(&cfg).left(&[seg("a", "cost"), seg("b", "cost")]);
        assert!(s.contains("\x1b[40m\x1b[39m\u{e0b1}"), "{s:?}");
    }

    #[test]
    fn same_color_neighbors_get_thin_glyph() {
        let pl = Powerline::new(&mixed());
        let s = pl.left(&[seg("a", "model"), seg("$1", "cost"), seg("ctx", "context")]);
        // model to cost: a notched gap, an arrow and a notch. cost to
        // context: thin.
        assert_eq!(s.matches('\u{e0b0}').count(), 2, "{s:?}");
        assert_eq!(s.matches('\u{e0d7}').count(), 1, "{s:?}");
        assert_eq!(s.matches('\u{e0b1}').count(), 1, "{s:?}");
        assert_eq!(visible_width(&s), 3 + 2 + 4 + 1 + 5 + 1);
        assert!(s.ends_with(RESET));
    }

    #[test]
    fn only_identical_backgrounds_get_thin_glyph() {
        let pl = Powerline::new(&mixed());
        // blue to foreground: a notched gap. foreground to foreground: thin.
        let r = pl.right(&[
            seg("5h", "session"),
            seg("7d", "weekly"),
            seg("$1", "today"),
        ]);
        assert_eq!(r.matches('\u{e0b2}').count(), 2, "{r:?}");
        assert_eq!(r.matches('\u{e0d6}').count(), 1, "{r:?}");
        assert_eq!(r.matches('\u{e0b3}').count(), 1, "{r:?}");
        // magenta next to blue looks alike on many themes, but still solid.
        let mut cfg = mixed();
        cfg.colors.insert(
            "weekly".into(),
            config::ColorPair {
                bg: Some("magenta".into()),
                fg: Some("background".into()),
            },
        );
        let r = Powerline::new(&cfg).right(&[seg("5h", "session"), seg("7d", "weekly")]);
        assert_eq!(r.matches('\u{e0b3}').count(), 0, "{r:?}");
    }

    #[test]
    fn gap_notches_the_next_segment() {
        let blue = Paint::Color(Color::Index(4));
        let mut want = String::new();
        // Left: blue's point on the background, then the foreground fill
        // notched to fit: the inverse arrow in its color.
        cell(&mut want, blue, Paint::Background, "\u{e0b0}");
        cell(&mut want, Paint::Foreground, Paint::Background, "\u{e0d7}");
        let mut cfg = mixed();
        let s = Powerline::new(&cfg).left(&[seg("a", "model"), seg("b", "directory")]);
        assert!(s.contains(&want), "{s:?}");
        // Right, mirrored.
        let mut want = String::new();
        cell(&mut want, blue, Paint::Background, "\u{e0d6}");
        cell(&mut want, Paint::Foreground, Paint::Background, "\u{e0b2}");
        let s = Powerline::new(&cfg).right(&[seg("5h", "session"), seg("7d", "weekly")]);
        assert!(s.contains(&want), "{s:?}");
        // Without the gap, one arrow in the two segment colors.
        cfg.powerline.gap = false;
        let s = Powerline::new(&cfg).left(&[seg("a", "model"), seg("b", "directory")]);
        let mut want = String::new();
        cell(&mut want, blue, Paint::Foreground, "\u{e0b0}");
        assert!(
            s.contains(&want) && s.matches('\u{e0b0}').count() == 2,
            "{s:?}"
        );
    }
}
