//! `tachline explore`: a terminal UI for trying the options.
//!
//! The screen is a stand-in for Claude Code: a transcript, a prompt box,
//! and under it the status line, where Claude Code draws it. A panel above
//! the prompt lists every option that changes how the line looks. A change
//! is applied to a table of overrides, which is merged over the defaults
//! exactly as a config file is, so the line is the real renderer on the
//! real config. The overrides are shown in the transcript as TOML and
//! printed on exit, ready for the config file. Nothing is written anywhere.

use std::io::{self, IsTerminal};

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use serde_json::{Value, json};
use toml::{Table, Value as Toml};

use crate::config::{self, Config};
use crate::powerline::{self, Paint};
use crate::render;
use crate::status::{Extra, Limit, LimitsState, SpendSummary, Status, Totals};
use crate::term::{self, PALETTES, Spec};
use crate::util;

/// The color Claude Code gives a status line's default foreground. Read off
/// its output on a light theme; it may use another on other themes.
const CLAUDE_FG: u32 = 0x5f5f5f;
/// Columns Claude Code indents the status line by.
const CLAUDE_INDENT: usize = 2;

/// The accent Claude Code marks its own output with.
const ACCENT: Color = Color::Rgb(215, 119, 87);

/// The status line commands, and the style each draws.
const STYLES: [(&str, render::Style); 4] = [
    ("tachline", render::Style::Plain),
    ("tachline --powerline", render::Style::Powerline),
    ("tachline --pill", render::Style::Pill),
    ("tachline --capsule", render::Style::Capsule),
];

/// The keys of `[powerline]` a shape sets, and the shapes.
const SHAPE_KEYS: [&str; 4] = ["separator", "thin", "right_separator", "right_thin"];
const SHAPES: [(&str, [&str; 4]); 3] = [
    ("arrows", ["\u{e0b0}", "\u{e0b1}", "\u{e0b2}", "\u{e0b3}"]),
    ("rounded", ["\u{e0b4}", "\u{e0b5}", "\u{e0b6}", "\u{e0b7}"]),
    ("slanted", ["\u{e0bc}", "\u{e0bd}", "\u{e0ba}", "\u{e0bb}"]),
];

/// What the arrow keys step a color through. The empty one leaves the side
/// to `colors.default`. Anything else `Paint::parse` takes can be typed.
const COLORS: [&str; 19] = [
    "",
    "foreground",
    "background",
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

enum Kind {
    /// Preview settings, which are not config.
    Command,
    Width,
    Claude,
    Theme,
    Scenario,
    /// Config values.
    Bool,
    Int {
        step: i64,
        min: i64,
        max: i64,
    },
    Text {
        choices: &'static [&'static str],
    },
    Shape,
    Color {
        side: &'static str,
    },
    Place,
}

/// One row of the list. `table` is empty for a top-level key. For a color,
/// `key` is the field under `[colors]`; for a placement it is the field.
struct Opt {
    section: &'static str,
    label: String,
    table: &'static str,
    key: String,
    kind: Kind,
    help: &'static str,
}

#[derive(Clone, Copy)]
enum Row {
    Header(&'static str),
    Opt(usize),
}

/// What the prompt box is taking.
enum Mode {
    Browse,
    /// A value for the selected option.
    Value(String),
    /// Text the list is narrowed to.
    Search(String),
}

struct Scenario {
    name: &'static str,
    input: Value,
    status: Status,
}

struct App {
    defaults: Table,
    /// What the user's file held when the explorer started.
    initial: Table,
    over: Table,
    effective: Table,
    cfg: Config,
    opts: Vec<Opt>,
    rows: Vec<Row>,
    selected: usize,
    scroll: usize,
    /// Only options that mention this are listed.
    filter: String,
    mode: Mode,
    /// Index into `STYLES`.
    style: usize,
    width: Option<usize>,
    /// The screen's width when it was last drawn.
    pane: usize,
    claude: bool,
    /// 0 is the terminal's own colors; `n` is `PALETTES[n - 1]`.
    theme: usize,
    scenario: usize,
    scenarios: Vec<Scenario>,
    message: Option<String>,
    /// The rendered line and the width it was rendered at.
    cache: Option<(usize, String)>,
}

pub fn run() -> io::Result<()> {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return Err(io::Error::other("it needs a terminal to draw on"));
    }
    let mut app = App::new();
    let mut terminal = ratatui::try_init()?;
    let result = (|| {
        loop {
            terminal.draw(|f| app.draw(f))?;
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
                && !app.key(key.code, key.modifiers)
            {
                return Ok(());
            }
        }
    })();
    ratatui::restore();
    if result.is_ok() && app.over != app.initial {
        println!(
            "# Chosen in `tachline explore`. To keep them, put these in\n# {}\n",
            util::config_file().display()
        );
        print!("{}", app.overrides_toml());
    }
    result
}

impl App {
    fn new() -> App {
        let (mut over, mut message) = (Table::new(), None);
        if let Ok(text) = std::fs::read_to_string(util::config_file()) {
            match (text.parse::<Table>(), config::merge(&text)) {
                (Ok(t), Ok(_)) => over = t,
                (Err(e), _) => message = Some(format!("config file ignored: {e}")),
                (_, Err(e)) => message = Some(format!("config file ignored: {e}")),
            }
        }
        let mut app = App::with(over);
        app.message = app.message.take().or(message);
        app
    }

    /// The explorer started from a config file that held `over`.
    fn with(over: Table) -> App {
        let defaults: Table = config::DEFAULT_TOML.parse().expect("default config parses");
        let (opts, rows) = options();
        let mut app = App {
            effective: defaults.clone(),
            defaults,
            initial: over.clone(),
            over: Table::new(),
            cfg: config::defaults(),
            opts,
            rows,
            selected: 0,
            scroll: 0,
            filter: String::new(),
            mode: Mode::Browse,
            style: 1,
            width: None,
            pane: 100,
            claude: true,
            theme: 0,
            scenario: 0,
            scenarios: scenarios(),
            message: None,
            cache: None,
        };
        app.apply(over);
        app
    }

    // ── the overrides ──────────────────────────────────────────────────────

    /// Make `over` the overrides, if the config it gives is valid. An
    /// invalid one is refused, with the reason shown.
    fn apply(&mut self, over: Table) {
        let text = toml::to_string(&over).unwrap_or_default();
        match (config::merge(&text), config::merged_table(&text)) {
            (Ok(cfg), Ok(effective)) => {
                self.cfg = cfg;
                self.effective = effective;
                self.over = over;
                self.message = None;
                self.cache = None;
            }
            (Err(e), _) | (_, Err(e)) => {
                self.message = Some(e.lines().next().unwrap_or("invalid").to_string())
            }
        }
    }

    fn value(&self, table: &str, key: &str) -> Option<&Toml> {
        lookup(&self.effective, table, key)
    }

    fn text(&self, table: &str, key: &str) -> String {
        self.value(table, key)
            .and_then(Toml::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// Set values in `table`. One that is the default again is dropped from
    /// the overrides, and so is a table left empty.
    fn set(&mut self, table: &str, values: Vec<(String, Option<Toml>)>) {
        let mut over = self.over.clone();
        for (key, value) in values {
            let default = lookup(&self.defaults, table, &key);
            let value = value.filter(|v| Some(v) != default);
            let target = if table.is_empty() {
                &mut over
            } else {
                match over
                    .entry(table.to_string())
                    .or_insert_with(|| Toml::Table(Table::new()))
                {
                    Toml::Table(t) => t,
                    _ => return,
                }
            };
            match value {
                Some(v) => {
                    target.insert(key, v);
                }
                None => {
                    target.remove(&key);
                }
            }
        }
        if over
            .get(table)
            .and_then(Toml::as_table)
            .is_some_and(Table::is_empty)
        {
            over.remove(table);
        }
        self.apply(over);
    }

    fn set_one(&mut self, table: &str, key: &str, value: Option<Toml>) {
        self.set(table, vec![(key.to_string(), value)]);
    }

    /// One side of a field's `[colors]` entry, empty when it is left to
    /// `colors.default`.
    fn color(&self, field: &str, side: &str) -> String {
        self.value("colors", field)
            .and_then(|pair| pair.get(side))
            .and_then(Toml::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// A `[colors]` entry replaces the default one whole, so the other side
    /// is carried over.
    fn set_color(&mut self, field: &str, side: &str, color: &str) {
        let color = color.trim();
        if !color.is_empty() && Paint::parse(color).is_none() {
            self.message = Some(format!("{color:?} is not a color"));
            return;
        }
        let mut pair = match self.value("colors", field) {
            Some(Toml::Table(t)) => t.clone(),
            _ => Table::new(),
        };
        if color.is_empty() {
            pair.remove(side);
        } else {
            pair.insert(side.to_string(), Toml::String(color.to_string()));
        }
        self.set_one("colors", field, Some(Toml::Table(pair)));
    }

    fn set_sides(&mut self, left: Vec<String>, right: Vec<String>) {
        let list = |v: Vec<String>| Some(Toml::Array(v.into_iter().map(Toml::String).collect()));
        self.set(
            "",
            vec![("left".into(), list(left)), ("right".into(), list(right))],
        );
    }

    /// The overrides as TOML. Private-use glyphs are written as escapes: an
    /// editor can drop a literal one without a trace.
    fn overrides_toml(&self) -> String {
        let text = toml::to_string(&self.over).unwrap_or_default();
        text.lines()
            .map(|line| {
                // Escapes mean nothing in a literal ('...') string.
                if line.contains('\'') {
                    return format!("{line}\n");
                }
                let mut out = String::new();
                for ch in line.chars() {
                    if is_private(ch) {
                        out.push_str(&format!("\\u{:04x}", ch as u32));
                    } else {
                        out.push(ch);
                    }
                }
                out.push('\n');
                out
            })
            .collect()
    }

    // ── one option ─────────────────────────────────────────────────────────

    fn shape(&self) -> &'static str {
        let now = SHAPE_KEYS.map(|k| self.text("powerline", k));
        SHAPES
            .iter()
            .find(|(_, glyphs)| glyphs.iter().zip(&now).all(|(a, b)| a == b))
            .map_or("custom", |(name, _)| name)
    }

    /// Where a field is shown: the side and its place there.
    fn place(&self, field: &str) -> String {
        for (side, list) in [("left", &self.cfg.left), ("right", &self.cfg.right)] {
            if let Some(i) = list.iter().position(|f| f == field) {
                return format!("{side}, {} of {}", i + 1, list.len());
            }
        }
        "off".into()
    }

    fn shown(&self, o: &Opt) -> String {
        let pane = self.pane;
        match &o.kind {
            Kind::Command => STYLES[self.style].0.into(),
            Kind::Width => match self.width {
                Some(w) => format!("{w} columns"),
                None => format!("auto ({pane} columns)"),
            },
            Kind::Claude => if self.claude {
                "Claude Code"
            } else {
                "a plain terminal"
            }
            .into(),
            Kind::Theme => match self.theme {
                0 => "this terminal's colors".into(),
                n => PALETTES[n - 1].name.into(),
            },
            Kind::Scenario => self.scenarios[self.scenario].name.into(),
            Kind::Bool | Kind::Int { .. } => self
                .value(o.table, &o.key)
                .map(|v| v.to_string())
                .unwrap_or_else(|| self.cfg.priority(&o.key).to_string()),
            Kind::Text { .. } => show(&self.text(o.table, &o.key)),
            Kind::Shape => self.shape().into(),
            Kind::Color { side } => match self.color(&o.key, side).as_str() {
                "" => "(colors.default)".into(),
                c => c.into(),
            },
            Kind::Place => self.place(&o.key),
        }
    }

    fn changed(&self, o: &Opt) -> bool {
        match &o.kind {
            Kind::Command | Kind::Width | Kind::Claude | Kind::Theme | Kind::Scenario => false,
            Kind::Shape => SHAPE_KEYS
                .iter()
                .any(|k| lookup(&self.over, "powerline", k).is_some()),
            Kind::Color { .. } => lookup(&self.over, "colors", &o.key).is_some(),
            Kind::Place => self.over.contains_key("left") || self.over.contains_key("right"),
            _ => lookup(&self.over, o.table, &o.key).is_some(),
        }
    }

    /// Step the selected option forwards or backwards.
    fn step(&mut self, by: i64) {
        let pane = self.pane;
        let o = &self.opts[self.selected];
        let (table, key) = (o.table, o.key.clone());
        let cycle = |len: usize, at: Option<usize>| match at {
            Some(i) => (i as i64 + by).rem_euclid(len as i64) as usize,
            None => 0,
        };
        match &o.kind {
            Kind::Command => {
                self.style = cycle(STYLES.len(), Some(self.style));
            }
            Kind::Width => {
                let w = self.width.unwrap_or(pane) as i64 + by * 5;
                self.width = Some(w.clamp(20, 400) as usize);
                self.cache = None;
            }
            Kind::Claude => {
                self.claude = !self.claude;
            }
            Kind::Theme => {
                self.theme = cycle(PALETTES.len() + 1, Some(self.theme));
            }
            Kind::Scenario => {
                self.scenario = cycle(self.scenarios.len(), Some(self.scenario));
                self.cache = None;
            }
            Kind::Bool => {
                let now = self.value(table, &key).and_then(Toml::as_bool) == Some(true);
                self.set_one(table, &key, Some(Toml::Boolean(!now)));
            }
            &Kind::Int { step, min, max } => {
                let now = self.int(table, &key);
                self.set_one(
                    table,
                    &key,
                    Some(Toml::Integer((now + by * step).clamp(min, max))),
                );
            }
            Kind::Text { choices } => {
                let now = self.text(table, &key);
                let i = cycle(choices.len(), choices.iter().position(|c| *c == now));
                self.set_one(table, &key, Some(Toml::String(choices[i].into())));
            }
            Kind::Shape => {
                let now = self.shape();
                let i = cycle(SHAPES.len(), SHAPES.iter().position(|(n, _)| *n == now));
                let values = SHAPE_KEYS
                    .iter()
                    .zip(SHAPES[i].1)
                    .map(|(k, g)| (k.to_string(), Some(Toml::String(g.into()))))
                    .collect();
                self.set("powerline", values);
            }
            &Kind::Color { side } => {
                let now = self.color(&key, side);
                let i = cycle(COLORS.len(), COLORS.iter().position(|c| *c == now));
                self.set_color(&key, side, COLORS[i]);
            }
            Kind::Place => {
                let (mut left, mut right) = (self.cfg.left.clone(), self.cfg.right.clone());
                let at = if left.contains(&key) {
                    0
                } else if right.contains(&key) {
                    1
                } else {
                    2
                };
                left.retain(|f| *f != key);
                right.retain(|f| *f != key);
                match (at + by).rem_euclid(3) {
                    0 => left.push(key),
                    1 => right.push(key),
                    _ => {}
                }
                self.set_sides(left, right);
            }
        }
    }

    fn int(&self, table: &str, key: &str) -> i64 {
        match self.value(table, key) {
            Some(Toml::Integer(n)) => *n,
            Some(Toml::Float(x)) => x.round() as i64,
            _ => self.cfg.priority(key) as i64,
        }
    }

    /// Move the selected field earlier or later on its side.
    fn reorder(&mut self, by: i64) {
        let o = &self.opts[self.selected];
        if !matches!(o.kind, Kind::Place) {
            return;
        }
        let (mut left, mut right) = (self.cfg.left.clone(), self.cfg.right.clone());
        for list in [&mut left, &mut right] {
            if let Some(i) = list.iter().position(|f| *f == o.key) {
                let j = (i as i64 + by).clamp(0, list.len() as i64 - 1) as usize;
                list.swap(i, j);
            }
        }
        self.set_sides(left, right);
    }

    /// Put the selected option back to its default.
    fn reset(&mut self) {
        let o = &self.opts[self.selected];
        let (table, key) = (o.table, o.key.clone());
        match &o.kind {
            Kind::Width => {
                self.width = None;
                self.cache = None;
            }
            Kind::Command => self.style = 1,
            Kind::Claude => self.claude = true,
            Kind::Theme => self.theme = 0,
            Kind::Scenario => {
                self.scenario = 0;
                self.cache = None;
            }
            Kind::Shape => self.set(
                "powerline",
                SHAPE_KEYS.iter().map(|k| (k.to_string(), None)).collect(),
            ),
            Kind::Color { .. } => self.set_one("colors", &key, None),
            Kind::Place => self.set("", vec![("left".into(), None), ("right".into(), None)]),
            _ => self.set_one(table, &key, None),
        }
    }

    /// What typing starts from, or `None` for an option that isn't typed.
    fn editable(&self) -> Option<String> {
        let o = &self.opts[self.selected];
        match &o.kind {
            Kind::Width => Some(self.width.map(|w| w.to_string()).unwrap_or_default()),
            Kind::Int { .. } => Some(self.int(o.table, &o.key).to_string()),
            Kind::Text { .. } => Some(escaped(&self.text(o.table, &o.key))),
            Kind::Color { side } => Some(self.color(&o.key, side)),
            _ => None,
        }
    }

    fn commit(&mut self, typed: &str) {
        let o = &self.opts[self.selected];
        let (table, key) = (o.table, o.key.clone());
        match &o.kind {
            Kind::Width => {
                self.width = typed.trim().parse::<usize>().ok().map(|w| w.clamp(20, 400));
                self.cache = None;
            }
            &Kind::Int { min, max, .. } => match typed.trim().parse::<i64>() {
                Ok(n) => self.set_one(table, &key, Some(Toml::Integer(n.clamp(min, max)))),
                Err(_) => self.message = Some(format!("{typed:?} is not a number")),
            },
            Kind::Text { .. } => {
                // Read as the inside of a TOML string, so that `\ue0b0`
                // works; anything that isn't one is taken as it is.
                let parsed = format!("v = \"{typed}\"")
                    .parse::<Table>()
                    .ok()
                    .and_then(|t| t.get("v").and_then(Toml::as_str).map(str::to_string));
                let text = parsed.unwrap_or_else(|| typed.to_string());
                self.set_one(table, &key, Some(Toml::String(text)));
            }
            &Kind::Color { side } => self.set_color(&key, side, typed),
            _ => {}
        }
    }

    // ── the list, narrowed ─────────────────────────────────────────────────

    fn matches(&self, i: usize) -> bool {
        let o = &self.opts[i];
        let hay = format!("{} {} {}", o.section, o.label, o.table).to_lowercase();
        self.filter
            .to_lowercase()
            .split_whitespace()
            .all(|word| hay.contains(word))
    }

    /// The rows the filter leaves, a header only above options of its own.
    fn visible(&self) -> Vec<Row> {
        let mut out = Vec::new();
        let mut header = None;
        for row in &self.rows {
            match *row {
                Row::Header(_) => header = Some(*row),
                Row::Opt(i) if self.matches(i) => {
                    out.extend(header.take());
                    out.push(*row);
                }
                Row::Opt(_) => {}
            }
        }
        out
    }

    /// The listed options, in order.
    fn listed(&self) -> Vec<usize> {
        (0..self.opts.len()).filter(|&i| self.matches(i)).collect()
    }

    /// Move the selection `by` listed options, onto a listed one.
    fn go(&mut self, by: i64) {
        let listed = self.listed();
        let Some(last) = listed.len().checked_sub(1) else {
            return;
        };
        let at = listed
            .iter()
            .position(|&i| i >= self.selected)
            .unwrap_or(last);
        let at = if listed[at] == self.selected {
            (at as i64 + by).clamp(0, last as i64) as usize
        } else {
            at
        };
        self.selected = listed[at];
    }

    // ── keys ───────────────────────────────────────────────────────────────

    /// False to quit.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        if mods.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return false;
        }
        match std::mem::replace(&mut self.mode, Mode::Browse) {
            Mode::Browse => return self.browse(code),
            Mode::Value(mut typed) => match code {
                KeyCode::Enter => {
                    self.commit(&typed);
                    self.cache = None;
                }
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    typed.pop();
                    self.mode = Mode::Value(typed);
                }
                KeyCode::Char(c) => {
                    typed.push(c);
                    self.mode = Mode::Value(typed);
                }
                _ => self.mode = Mode::Value(typed),
            },
            Mode::Search(mut typed) => {
                match code {
                    KeyCode::Enter => {}
                    KeyCode::Esc => typed.clear(),
                    KeyCode::Backspace => {
                        typed.pop();
                        self.mode = Mode::Search(typed.clone());
                    }
                    KeyCode::Char(c) => {
                        typed.push(c);
                        self.mode = Mode::Search(typed.clone());
                    }
                    KeyCode::Up => {
                        self.mode = Mode::Search(typed.clone());
                        self.go(-1);
                    }
                    KeyCode::Down => {
                        self.mode = Mode::Search(typed.clone());
                        self.go(1);
                    }
                    _ => self.mode = Mode::Search(typed.clone()),
                }
                self.filter = typed;
                self.go(0);
            }
        }
        true
    }

    fn browse(&mut self, code: KeyCode) -> bool {
        // Nothing listed: only the search can be changed.
        let none = self.listed().is_empty();
        match code {
            KeyCode::Char('q') => return false,
            KeyCode::Esc if self.filter.is_empty() => return false,
            KeyCode::Esc => {
                self.filter.clear();
                self.go(0);
            }
            KeyCode::Char('/') => self.mode = Mode::Search(self.filter.clone()),
            KeyCode::Char('R') => self.apply(Table::new()),
            _ if none => {}
            KeyCode::Up | KeyCode::Char('k') => self.go(-1),
            KeyCode::Down | KeyCode::Char('j') => self.go(1),
            KeyCode::PageUp => self.go(-10),
            KeyCode::PageDown => self.go(10),
            KeyCode::Home | KeyCode::Char('g') => self.go(i64::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => self.go(i64::MAX / 2),
            KeyCode::Left | KeyCode::Char('h') => self.step(-1),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => self.step(1),
            KeyCode::Enter => match self.editable() {
                Some(text) => {
                    self.message = None;
                    self.mode = Mode::Value(text)
                }
                None => self.step(1),
            },
            KeyCode::Char('[') => self.reorder(-1),
            KeyCode::Char(']') => self.reorder(1),
            KeyCode::Char('d') | KeyCode::Backspace | KeyCode::Delete => self.reset(),
            _ => {}
        }
        self.cache = None;
        true
    }

    // ── drawing ────────────────────────────────────────────────────────────

    /// The theme the screen is drawn in, when it isn't the terminal's own.
    fn palette(&self) -> Option<&'static term::Palette> {
        self.theme.checked_sub(1).map(|i| &PALETTES[i])
    }

    /// Secondary text: faint, on whatever the screen's colors are.
    fn dim(&self) -> Style {
        match self.palette() {
            Some(p) => Style::new().fg(rgb(mix(p.fg, p.bg))),
            None => Style::new().add_modifier(Modifier::DIM),
        }
    }

    /// The screen, top to bottom as Claude Code lays it out: the transcript,
    /// a panel as its dialogs are drawn, the prompt box, the status line,
    /// and the hints under it.
    fn draw(&mut self, f: &mut Frame) {
        self.pane = f.area().width as usize;
        if let Some(p) = self.palette() {
            let base = Style::new().fg(rgb(p.fg)).bg(rgb(p.bg));
            f.render_widget(Block::new().style(base), f.area());
        }
        let [transcript, panel, prompt, status, hints] = Layout::vertical([
            Constraint::Fill(2),
            Constraint::Fill(3),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(f.area());
        self.draw_transcript(f, transcript);
        self.draw_panel(f, panel);
        self.draw_prompt(f, prompt);
        self.draw_status(f, status);
        self.draw_hints(f, hints);
    }

    /// A short exchange: what this is, and the overrides so far as the
    /// reply. Like a terminal, it keeps its end in view.
    fn draw_transcript(&self, f: &mut Frame, area: Rect) {
        let dim = self.dim();
        let accent = Style::new().fg(ACCENT);
        let mut lines = vec![
            Line::from(vec![
                Span::styled(" ✻ ", accent),
                Span::styled(
                    "tachline explore",
                    Style::new().add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::styled(
                "   A stand-in for Claude Code. The status line under the prompt is the",
                dim,
            ),
            Line::styled(
                "   real one, drawn where Claude Code draws it. Nothing here is saved.",
                dim,
            ),
            Line::raw(""),
            Line::styled(" ❯ what have I changed?", dim),
            Line::raw(""),
        ];
        let path = util::config_file();
        let reply = |text: String| Line::from(vec![Span::styled(" ⏺ ", accent), Span::raw(text)]);
        if self.over.is_empty() {
            lines.push(reply("Nothing: every option is at its default.".into()));
        } else {
            lines.push(reply(format!(
                "To keep these, put them in {}:",
                path.display()
            )));
            lines.push(Line::raw(""));
            for l in self.overrides_toml().lines() {
                lines.push(Line::raw(format!("   {l}")));
            }
        }
        let over = lines.len().saturating_sub(area.height as usize);
        f.render_widget(Paragraph::new(lines).scroll((over as u16, 0)), area);
    }

    fn draw_panel(&mut self, f: &mut Frame, area: Rect) {
        let dim = self.dim();
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(dim)
            .title(" Status line options ");
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [list, notes] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(2)]).areas(inner);

        let rows = self.visible();
        let height = list.height as usize;
        let at = rows
            .iter()
            .position(|r| matches!(r, Row::Opt(i) if *i == self.selected))
            .unwrap_or(0);
        // Keep the selection in view, and its header when it is the first
        // of a section.
        if at <= self.scroll {
            self.scroll = at.saturating_sub(1);
        } else if at >= self.scroll + height {
            self.scroll = at + 1 - height;
        }
        let label_width = 26.min(list.width as usize / 2);
        let mut lines: Vec<Line> = rows
            .iter()
            .skip(self.scroll)
            .take(height)
            .map(|row| match *row {
                Row::Header(name) => Line::styled(
                    format!(" {name}"),
                    Style::new().add_modifier(Modifier::BOLD),
                ),
                Row::Opt(i) => {
                    let o = &self.opts[i];
                    let selected = i == self.selected;
                    let pointer = if selected { " ❯ " } else { "   " };
                    let mark = if self.changed(o) { "*" } else { " " };
                    let mut spans = vec![
                        Span::styled(pointer, Style::new().fg(ACCENT)),
                        Span::raw(format!("{:<label_width$}", o.label)),
                        Span::styled(format!("{mark} "), Style::new().fg(ACCENT)),
                    ];
                    if let Kind::Color { side } = o.kind {
                        spans.push(self.swatch(&o.key, side));
                        spans.push(Span::raw(" "));
                    }
                    spans.push(Span::raw(self.shown(o)));
                    let line = Line::from(spans);
                    if selected {
                        line.style(Style::new().add_modifier(Modifier::BOLD))
                    } else {
                        line
                    }
                }
            })
            .collect();
        if rows.is_empty() {
            lines.push(Line::styled(
                format!(" No option mentions {:?}.", self.filter),
                dim,
            ));
        }
        f.render_widget(Paragraph::new(lines), list);

        let help = match rows.is_empty() {
            true => String::new(),
            false => format!(" {}", self.opts[self.selected].help),
        };
        let note = match (&self.message, config::lint(&self.cfg).first()) {
            (Some(m), _) => Line::styled(format!(" {m}"), Style::new().fg(ACCENT)),
            (None, Some(w)) => Line::styled(format!(" warning: {w}"), Style::new().fg(ACCENT)),
            (None, None) => Line::raw(""),
        };
        f.render_widget(Paragraph::new(vec![Line::styled(help, dim), note]), notes);
    }

    /// The prompt box: a rule above and below. It takes a typed value or
    /// the search, and otherwise says how to start either.
    fn draw_prompt(&self, f: &mut Frame, area: Rect) {
        let dim = self.dim();
        let o = &self.opts[self.selected];
        let mut spans = vec![Span::raw(" ❯ ")];
        match &self.mode {
            Mode::Value(typed) => {
                spans.push(Span::styled(format!("{} = ", option_name(o)), dim));
                spans.push(Span::raw(format!("{typed}▏")));
            }
            Mode::Search(typed) => spans.push(Span::raw(format!("/{typed}▏"))),
            Mode::Browse if !self.filter.is_empty() => {
                spans.push(Span::raw(format!("/{}", self.filter)));
                spans.push(Span::styled("  (esc clears the search)", dim));
            }
            Mode::Browse => spans.push(Span::styled(
                "/ to search the options, enter to type a value",
                dim,
            )),
        }
        f.render_widget(
            Paragraph::new(Line::from(spans)).block(
                Block::new()
                    .borders(Borders::TOP | Borders::BOTTOM)
                    .border_style(dim),
            ),
            area,
        );
    }

    fn draw_status(&mut self, f: &mut Frame, area: Rect) {
        let cols = self.width.unwrap_or(self.pane).max(1);
        if self.cache.as_ref().is_none_or(|(w, _)| *w != cols) {
            let s = &self.scenarios[self.scenario];
            let style = STYLES[self.style].1;
            let line = render::render_at(&s.input, &self.cfg, &s.status, style, cols);
            self.cache = Some((cols, line));
        }
        let mut spans = vec![Span::raw(" ".repeat(CLAUDE_INDENT))];
        spans.extend(self.spans(&self.cache.as_ref().expect("just filled").1));
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    /// A rendered line as spans: in the terminal's own colors, or resolved
    /// against a theme. Claude Code's grey stands in for the default
    /// foreground when the line is drawn as Claude Code draws it.
    fn spans(&self, text: &str) -> Vec<Span<'static>> {
        let palette = self.palette();
        let style = |s: &term::Styled| match palette {
            Some(p) => {
                let fg = p.resolve(s.fg, if self.claude { CLAUDE_FG } else { p.fg });
                let bg = p.resolve(s.bg, p.bg);
                let (fg, bg) = if s.reverse { (bg, fg) } else { (fg, bg) };
                Style::new().fg(rgb(fg)).bg(rgb(bg))
            }
            None => {
                let color = |spec: Spec| match spec {
                    Spec::Default => Color::Reset,
                    Spec::Index(n) => Color::Indexed(n),
                    Spec::Rgb(c) => rgb(c),
                };
                let fg = match s.fg {
                    Spec::Default if self.claude => rgb(CLAUDE_FG),
                    spec => color(spec),
                };
                let style = Style::new().fg(fg).bg(color(s.bg));
                if s.reverse {
                    style.add_modifier(Modifier::REVERSED)
                } else {
                    style
                }
            }
        };
        let mut spans: Vec<Span> = Vec::new();
        for cell in term::parse(text, false) {
            let style = style(&cell);
            match spans.last_mut() {
                Some(last) if last.style == style => last.content.to_mut().push(cell.ch),
                _ => spans.push(Span::styled(cell.ch.to_string(), style)),
            }
        }
        spans
    }

    /// Two cells in the color a field's side resolves to.
    fn swatch(&self, field: &str, side: &str) -> Span<'static> {
        let own = self.color(field, side);
        let name = if own.is_empty() {
            self.color("default", side)
        } else {
            own
        };
        let style = match Paint::parse(&name) {
            Some(Paint::Color(powerline::Color::Rgb(r, g, b))) => {
                Style::new().bg(Color::Rgb(r, g, b))
            }
            Some(Paint::Color(powerline::Color::Index(n))) => Style::new().bg(Color::Indexed(n)),
            Some(Paint::Foreground) => Style::new().add_modifier(Modifier::REVERSED),
            _ => Style::new(),
        };
        Span::styled("  ", style)
    }

    /// Under the status line, where Claude Code puts its own hints.
    fn draw_hints(&self, f: &mut Frame, area: Rect) {
        let o = &self.opts[self.selected];
        let keys = match &self.mode {
            Mode::Value(_) => "enter accept · esc cancel",
            Mode::Search(_) => "↑↓ move · enter keep · esc clear",
            Mode::Browse if matches!(o.kind, Kind::Place) => {
                "↑↓ move · ←→ side · [ ] order · d default · / search · R reset all · q quit"
            }
            Mode::Browse if self.editable().is_some() => {
                "↑↓ move · ←→ change · enter type · d default · / search · R reset all · q quit"
            }
            Mode::Browse => "↑↓ move · ←→ change · d default · / search · R reset all · q quit",
        };
        f.render_widget(
            Paragraph::new(Line::styled(format!("  {keys}"), self.dim())),
            area,
        );
    }
}

/// An option as the config names it.
fn option_name(o: &Opt) -> String {
    match &o.kind {
        Kind::Color { side } => format!("colors.{}.{side}", o.key),
        _ if o.table.is_empty() => o.label.clone(),
        _ => format!("{}.{}", o.table, o.key),
    }
}

// ── the list ───────────────────────────────────────────────────────────────

fn options() -> (Vec<Opt>, Vec<Row>) {
    let mut opts = Vec::new();
    let mut rows = Vec::new();
    let mut section = |name: &'static str, items: Vec<Opt>| {
        rows.push(Row::Header(name));
        for mut o in items {
            o.section = name;
            rows.push(Row::Opt(opts.len()));
            opts.push(o);
        }
    };
    let opt = |label: &str, table: &'static str, key: &str, kind: Kind, help: &'static str| Opt {
        section: "",
        label: label.into(),
        table,
        key: key.into(),
        kind,
        help,
    };
    let text =
        |label: &str,
         table: &'static str,
         key: &str,
         choices: &'static [&'static str],
         help: &'static str| opt(label, table, key, Kind::Text { choices }, help);

    section(
        "Preview (not part of the config)",
        vec![
            opt(
                "command",
                "",
                "",
                Kind::Command,
                "The status line command Claude Code runs: tachline alone, or with a style.",
            ),
            opt(
                "width",
                "",
                "",
                Kind::Width,
                "The terminal width the line is fitted to. Narrow it to see fields shed.",
            ),
            opt(
                "colors as in",
                "",
                "",
                Kind::Claude,
                "Claude Code draws the terminal's default foreground in its own grey.",
            ),
            opt(
                "theme",
                "",
                "",
                Kind::Theme,
                "This terminal's own colors, or a theme's, to see the line on light and dark.",
            ),
            opt(
                "sample data",
                "",
                "",
                Kind::Scenario,
                "What the fields show: your cached numbers, or made-up ones.",
            ),
        ],
    );

    section(
        "Line",
        vec![
            text(
                "separator",
                "",
                "separator",
                &[" · ", " | ", " │ ", " / ", "  "],
                "Between fields in the plain style.",
            ),
            opt(
                "reserve",
                "",
                "reserve",
                Kind::Int {
                    step: 1,
                    min: 0,
                    max: 40,
                },
                "Columns held back from the terminal's width.",
            ),
            opt(
                "warn",
                "",
                "warn",
                Kind::Int {
                    step: 5,
                    min: 0,
                    max: 100,
                },
                "Percent at which a usage field is marked \"!\".",
            ),
            opt(
                "critical",
                "",
                "critical",
                Kind::Int {
                    step: 5,
                    min: 0,
                    max: 100,
                },
                "Percent at which a usage field is marked \"!!\".",
            ),
            opt(
                "git.max_length",
                "git",
                "max_length",
                Kind::Int {
                    step: 1,
                    min: 1,
                    max: 80,
                },
                "Branch names longer than this are cut with an ellipsis.",
            ),
            opt(
                "git.min_length",
                "git",
                "min_length",
                Kind::Int {
                    step: 1,
                    min: 1,
                    max: 80,
                },
                "How short the branch is cut on a narrow line before it is dropped.",
            ),
        ],
    );

    section(
        "Fields: side and order",
        config::MODULES
            .iter()
            .map(|m| {
                opt(
                    m,
                    "",
                    m,
                    Kind::Place,
                    "Which side the field is on, or off. A field with nothing to say stays hidden.",
                )
            })
            .collect(),
    );

    section(
        "Fields: priority",
        config::MODULES
            .iter()
            .map(|m| {
                opt(
                    m,
                    "priority",
                    m,
                    Kind::Int {
                        step: 5,
                        min: 0,
                        max: 100,
                    },
                    "On a line too wide for the terminal, the lowest priority is dropped first.",
                )
            })
            .collect(),
    );

    const P: &str = "powerline";
    section(
        "Powerline glyphs",
        vec![
            opt(
                "shape",
                P,
                "",
                Kind::Shape,
                "Sets the four separators below together.",
            ),
            text(
                "separator",
                P,
                "separator",
                &["\u{e0b0}", "\u{e0b4}", "\u{e0bc}", "\u{e0b8}"],
                "After each left-side segment.",
            ),
            text(
                "thin",
                P,
                "thin",
                &["\u{e0b1}", "\u{e0b5}", "\u{e0bd}", "\u{e0b9}"],
                "Between two left-side neighbors of the same color.",
            ),
            text(
                "right_separator",
                P,
                "right_separator",
                &["\u{e0b2}", "\u{e0b6}", "\u{e0ba}", "\u{e0be}"],
                "Before each right-side segment.",
            ),
            text(
                "right_thin",
                P,
                "right_thin",
                &["\u{e0b3}", "\u{e0b7}", "\u{e0bb}", "\u{e0bf}"],
                "Between two right-side neighbors of the same color.",
            ),
            text(
                "left_cap",
                P,
                "left_cap",
                &["\u{e0d7}", "", "\u{e0b6}", "\u{e0b2}", "\u{e0ba}"],
                "Before the first left segment. Empty is a square end.",
            ),
            text(
                "right_cap",
                P,
                "right_cap",
                &["\u{e0d6}", "", "\u{e0b4}", "\u{e0b0}", "\u{e0bc}"],
                "After the last right segment. Empty is a square end.",
            ),
            opt(
                "gap",
                P,
                "gap",
                Kind::Bool,
                "A column of background between segments of different colors.",
            ),
            text(
                "notch",
                P,
                "notch",
                &["\u{e0d7}", "\u{e0b6}", "\u{e0ba}", ""],
                "With gap on: what opens a left-side segment after the gap.",
            ),
            text(
                "right_notch",
                P,
                "right_notch",
                &["\u{e0d6}", "\u{e0b4}", "\u{e0bc}", ""],
                "With gap on: what closes a right-side segment before the gap.",
            ),
        ],
    );

    section(
        "Pill and capsule glyphs",
        vec![
            text(
                "left_cap",
                "pill",
                "left_cap",
                &["\u{e0b6}", "", "\u{e0b2}", "\u{e0ba}"],
                "Before each pill. Empty, with right_cap, gives square pills.",
            ),
            text(
                "right_cap",
                "pill",
                "right_cap",
                &["\u{e0b4}", "", "\u{e0b0}", "\u{e0bc}"],
                "After each pill.",
            ),
            text(
                "spacing",
                "pill",
                "spacing",
                &[" ", "", "  "],
                "Between two pills, in the terminal's own colors.",
            ),
        ],
    );

    let mut colors = Vec::new();
    for field in ["default"].iter().chain(config::MODULES) {
        for (side, what) in [("bg", "fill"), ("fg", "text")] {
            colors.push(opt(
                &format!("{field} {what}"),
                "colors",
                field,
                Kind::Color { side },
                "An ANSI name, \"foreground\", \"background\", or type #rrggbb or a 256-color index.",
            ));
        }
    }
    section("Colors (powerline, pill and capsule)", colors);

    (opts, rows)
}

// ── sample data ────────────────────────────────────────────────────────────

fn scenarios() -> Vec<Scenario> {
    let now = util::now();
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/".into());
    let input = json!({
        "model": {"display_name": "Fable 5.2"},
        "workspace": {"current_dir": cwd, "project_dir": cwd},
        "cost": {"total_cost_usd": 0.43},
        "context_window": {"used_percentage": 42},
    });
    let limit = |kind: &str, short: &str, percent: f64, severity: &str, hours: f64| Limit {
        kind: kind.into(),
        label: short.into(),
        short: short.into(),
        percent,
        resets_at: Some(now + (hours * 3600.0) as i64),
        severity: Some(severity.into()),
        active: false,
    };
    let spend = |today: f64, week: f64| {
        let totals = |cost| Totals {
            cost,
            tokens: 1,
            messages: 1,
        };
        Some(SpendSummary {
            scanned_at: now,
            day: util::local_day(now),
            days: 7,
            today: totals(today),
            week: totals(week),
            ..Default::default()
        })
    };
    let quiet = LimitsState {
        fetched_at: Some(now - 30),
        limits: vec![
            limit("session", "5h", 21.0, "normal", 1.55),
            limit("weekly_all", "7d", 34.0, "normal", 118.0),
            limit("weekly_scoped", "Fable", 12.0, "normal", 118.0),
        ],
        ..Default::default()
    };
    let mut busy_input = input.clone();
    for (key, value) in [
        ("fast_mode", json!(true)),
        ("vim", json!({"mode": "NORMAL"})),
        ("effort", json!({"level": "medium"})),
        ("output_style", json!({"name": "Explanatory"})),
        ("context_window", json!({"used_percentage": 88})),
        (
            "cost",
            json!({
                "total_cost_usd": 18.72,
                "total_lines_added": 1240,
                "total_lines_removed": 86,
                "total_duration_ms": 8_040_000,
            }),
        ),
    ] {
        busy_input[key] = value;
    }
    vec![
        Scenario {
            name: "your cached usage",
            input: input.clone(),
            status: Status::load(),
        },
        Scenario {
            name: "a quiet session",
            input: input.clone(),
            status: Status {
                limits: quiet.clone(),
                spend: spend(13.9, 289.0),
            },
        },
        Scenario {
            name: "every field, limits nearly spent",
            input: busy_input,
            status: Status {
                limits: LimitsState {
                    fetched_at: Some(now - 30),
                    limits: vec![
                        limit("session", "5h", 97.0, "critical", 0.4),
                        limit("weekly_all", "7d", 85.0, "warning", 30.0),
                        limit("weekly_scoped", "Fable", 91.0, "warning", 30.0),
                        limit("weekly_scoped", "Opus", 40.0, "normal", 30.0),
                    ],
                    extra: Some(Extra {
                        used: 120.0,
                        limit: 150.0,
                        currency: "USD".into(),
                        reached: false,
                    }),
                    ..Default::default()
                },
                spend: spend(212.4, 1840.0),
            },
        },
        Scenario {
            name: "stale usage, fetch failing",
            input,
            status: Status {
                limits: LimitsState {
                    fetched_at: Some(now - 3 * 3600),
                    error: Some("rate limited".into()),
                    ..quiet
                },
                spend: spend(13.9, 289.0),
            },
        },
    ]
}

// ── helpers ────────────────────────────────────────────────────────────────

fn lookup<'a>(root: &'a Table, table: &str, key: &str) -> Option<&'a Toml> {
    if table.is_empty() {
        root.get(key)
    } else {
        root.get(table)?.as_table()?.get(key)
    }
}

fn rgb(c: u32) -> Color {
    Color::Rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Halfway between two colors.
fn mix(a: u32, b: u32) -> u32 {
    let ch = |shift: u32| ((a >> shift & 0xff) + (b >> shift & 0xff)) / 2;
    ch(16) << 16 | ch(8) << 8 | ch(0)
}

fn is_private(ch: char) -> bool {
    ('\u{e000}'..='\u{f8ff}').contains(&ch)
}

/// A string as the inside of a TOML basic string, private-use glyphs as
/// escapes.
fn escaped(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if is_private(c) || c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// A string value for the list: quoted, and with the escape after it when
/// it holds a glyph a font may not have.
fn show(s: &str) -> String {
    if s.chars().any(is_private) {
        format!("\"{s}\"  {}", escaped(s))
    } else {
        format!("\"{s}\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::with(Table::new())
    }

    fn select(app: &mut App, table: &str, label: &str) {
        app.selected = app
            .opts
            .iter()
            .position(|o| o.table == table && o.label == label)
            .unwrap_or_else(|| panic!("no option {table}.{label}"));
    }

    #[test]
    fn a_value_back_at_its_default_leaves_no_override() {
        let mut app = app();
        select(&mut app, "powerline", "gap");
        app.step(1);
        assert!(app.cfg.powerline.gap);
        assert_eq!(app.overrides_toml(), "[powerline]\ngap = true\n");
        app.step(1);
        assert!(app.over.is_empty(), "{:?}", app.over);
    }

    #[test]
    fn every_option_steps_and_resets() {
        let mut app = app();
        for i in 0..app.opts.len() {
            app.selected = i;
            for by in [1, 1, -1] {
                app.step(by);
                assert_eq!(app.message, None, "{}", app.opts[i].label);
            }
            app.reorder(1);
            app.reset();
            assert!(app.over.is_empty(), "{}: {:?}", app.opts[i].label, app.over);
        }
    }

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn the_status_line_sits_under_the_prompt() {
        let mut app = app();
        app.scenario = 1;
        let rows = screen(&mut app, 140, 40);
        // Bottom up: the hints, the status line (indented, notched), and
        // the prompt box's lower rule.
        assert!(rows[39].contains("q quit"), "{:?}", rows[39]);
        assert!(
            rows[38].starts_with("  \u{e0b0} Fable 5.2 "),
            "{:?}",
            rows[38]
        );
        assert!(rows[38].contains("5h 21%"), "{:?}", rows[38]);
        assert!(rows[37].starts_with("────"), "{:?}", rows[37]);
        assert!(rows[36].contains('❯'), "{:?}", rows[36]);
        // It draws at any size without panicking.
        for (w, h) in [(20, 5), (1, 1), (60, 12), (300, 80)] {
            screen(&mut app, w, h);
        }
    }

    #[test]
    fn search_narrows_the_list_and_keeps_a_selection() {
        let mut app = app();
        app.key(KeyCode::Char('/'), KeyModifiers::NONE);
        for c in "pill _cap".chars() {
            app.key(KeyCode::Char(c), KeyModifiers::NONE);
        }
        app.key(KeyCode::Enter, KeyModifiers::NONE);
        let listed: Vec<&str> = app
            .listed()
            .iter()
            .map(|&i| app.opts[i].key.as_str())
            .collect();
        assert_eq!(listed, ["left_cap", "right_cap"]);
        assert_eq!(app.opts[app.selected].table, "pill");
        app.key(KeyCode::Down, KeyModifiers::NONE);
        app.key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.opts[app.selected].key, "right_cap");
        // A search nothing matches lists nothing, and the keys do nothing.
        app.filter = "zzz".into();
        app.key(KeyCode::Right, KeyModifiers::NONE);
        assert!(app.over.is_empty());
        screen(&mut app, 100, 30);
        // Esc clears the search before it quits.
        assert!(app.key(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.filter.is_empty());
        assert!(!app.key(KeyCode::Esc, KeyModifiers::NONE));
    }

    #[test]
    fn a_typed_value_goes_through_the_prompt() {
        let mut app = app();
        select(&mut app, "", "reserve");
        app.key(KeyCode::Enter, KeyModifiers::NONE);
        app.key(KeyCode::Backspace, KeyModifiers::NONE);
        app.key(KeyCode::Char('9'), KeyModifiers::NONE);
        assert!(screen(&mut app, 100, 30)[26].contains("reserve = 9"));
        app.key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.cfg.reserve, 9);
    }

    #[test]
    fn shapes_set_the_four_separators() {
        let mut app = app();
        select(&mut app, "powerline", "shape");
        assert_eq!(app.shape(), "arrows");
        app.step(1);
        assert_eq!(app.shape(), "rounded");
        assert_eq!(app.cfg.powerline.right_thin, "\u{e0b7}");
        assert!(app.overrides_toml().contains("separator = \"\\ue0b4\""));
    }

    #[test]
    fn a_color_keeps_the_entry_s_other_side() {
        let mut app = app();
        select(&mut app, "colors", "model fill");
        app.commit("#123456");
        let pair = &app.cfg.colors["model"];
        assert_eq!(pair.bg.as_deref(), Some("#123456"));
        assert_eq!(pair.fg.as_deref(), Some("background"));
        app.commit("no such color");
        assert!(app.message.is_some());
        assert_eq!(app.cfg.colors["model"].bg.as_deref(), Some("#123456"));
    }

    #[test]
    fn fields_move_between_sides_and_within_them() {
        let mut app = app();
        select(&mut app, "", "cost");
        app.step(1);
        assert_eq!(app.cfg.right.last().map(String::as_str), Some("cost"));
        assert!(!app.cfg.left.iter().any(|f| f == "cost"));
        app.reorder(-1);
        assert_eq!(app.cfg.right[app.cfg.right.len() - 2], "cost");
        app.step(1);
        assert_eq!(app.place("cost"), "off");
    }

    #[test]
    fn typed_glyphs_take_toml_escapes() {
        let mut app = app();
        select(&mut app, "pill", "left_cap");
        assert_eq!(app.editable().as_deref(), Some("\\ue0b6"));
        app.commit("\\ue0ba");
        assert_eq!(app.cfg.pill.left_cap, "\u{e0ba}");
    }

    #[test]
    fn claude_code_greys_the_default_foreground() {
        let mut app = app();
        app.claude = false;
        let plain = app.spans("\x1b[40m\x1b[39m a ");
        assert_eq!(plain[0].style.fg, Some(Color::Reset));
        assert_eq!(plain[0].style.bg, Some(Color::Indexed(0)));
        app.claude = true;
        assert_eq!(
            app.spans("\x1b[40m\x1b[39m a ")[0].style.fg,
            Some(rgb(CLAUDE_FG))
        );
        // Against a theme, a reversed cell's colors are swapped for it.
        app.theme = 1;
        let s = app.spans("\x1b[7m\x1b[39m\x1b[49m a \x1b[27m");
        assert_eq!(s[0].style.bg, Some(rgb(CLAUDE_FG)));
        assert_eq!(s[0].style.fg, Some(rgb(PALETTES[0].bg)));
    }
}
