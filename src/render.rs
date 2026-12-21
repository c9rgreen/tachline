//! The status line itself: modules in, one width-fitted line out.
//!
//! The plain style has no colors and no escape sequences: everything
//! renders in the terminal's default style, fields divided by the
//! separator. The powerline style draws each field as a colored segment,
//! the pill style as a rounded pill of its own, and the capsule style as
//! pills joined into one capsule per side.
//! Both carry warnings as text markers (● dirty tree, ! warning,
//! !! critical, ~ stale), so a mark never depends on color alone.

use std::path::Path;

use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use crate::config::Config;
use crate::git;
use crate::powerline::{self, Powerline, Segment};
use crate::status::{Limit, Status};
use crate::util::{self, get_bool, get_f64, get_str};

/// Powerline branch glyph (U+E0A0). Written as an escape: it lives in the
/// private use area, where an editor can silently drop a literal copy.
const BRANCH_GLYPH: &str = "\u{e0a0}";

/// Fewest spaces allowed between the left and right sides.
const MIN_GAP: usize = 3;

struct Ctx<'a> {
    input: &'a Value,
    cfg: &'a Config,
    st: &'a Status,
    now: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Plain,
    Powerline,
    Pill,
    Capsule,
}

/// What a module produces: the text, and how it can shrink.
struct Item {
    text: String,
    shrink: Option<Shrink>,
}

impl From<String> for Item {
    fn from(text: String) -> Self {
        Item { text, shrink: None }
    }
}

/// A field that can give up width before it is dropped: `body` is cut with
/// an ellipsis, down to `min` columns, and `prefix` and `suffix` stay whole.
#[derive(Clone)]
struct Shrink {
    prefix: String,
    body: String,
    suffix: String,
    min: usize,
}

impl Shrink {
    fn text(&self) -> String {
        format!("{}{}{}", self.prefix, self.body, self.suffix)
    }

    /// Cut `by` columns, or as many as `min` allows. False when it is
    /// already at `min`.
    fn cut(&mut self, by: usize) -> bool {
        let w = self.body.width();
        if w <= self.min {
            return false;
        }
        self.body = clip(&self.body, w.saturating_sub(by).max(self.min));
        true
    }
}

#[derive(Clone)]
struct Field {
    text: String,
    priority: i32,
    module: String,
    shrink: Option<Shrink>,
}

pub fn render(input: &Value, cfg: &Config, st: &Status, style: Style) -> String {
    render_at(input, cfg, st, style, columns(cfg))
}

/// `render` for a terminal `columns` wide, whatever `$COLUMNS` says.
pub fn render_at(input: &Value, cfg: &Config, st: &Status, style: Style, columns: usize) -> String {
    let c = Ctx {
        input,
        cfg,
        st,
        now: util::now(),
    };
    let left = fields(&c, &cfg.left);
    let right = fields(&c, &cfg.right);
    let avail = columns.saturating_sub(cfg.reserve).max(1);
    compose(left, right, &Painter::new(cfg, style), avail)
}

fn columns(cfg: &Config) -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| n > 20)
        .unwrap_or(cfg.fallback_columns)
}

fn fields(c: &Ctx, names: &[String]) -> Vec<Field> {
    let mut out = Vec::new();
    for name in names {
        let priority = c.cfg.priority(name);
        for Item {
            mut text,
            mut shrink,
        } in module(c, name)
        {
            // A directory or branch name can hold control characters;
            // printed raw, they would be escape sequences in the line.
            text.retain(|ch| !ch.is_control());
            if let Some(s) = &mut shrink {
                s.body.retain(|ch| !ch.is_control());
            }
            out.push(Field {
                text,
                priority,
                module: name.clone(),
                shrink,
            });
        }
    }
    out
}

fn module(c: &Ctx, name: &str) -> Vec<Item> {
    fn one<T: Into<Item>>(s: Option<T>) -> Vec<Item> {
        s.into_iter().map(Into::into).collect()
    }
    match name {
        "model" => one(model(c)),
        "directory" => one(directory(c)),
        "git" => one(git_field(c)),
        "cost" => one(get_f64(c.input, "cost.total_cost_usd").map(|x| format!("${x:.2}"))),
        "context" => one(context(c)),
        "effort" => one(get_str(c.input, "effort.level")
            .filter(|e| *e != "high")
            .map(str::to_string)),
        "output_style" => one(get_str(c.input, "output_style.name")
            .filter(|s| !s.is_empty() && *s != "default")
            .map(str::to_string)),
        "lines" => one(lines(c)),
        "duration" => one(get_f64(c.input, "cost.total_duration_ms")
            .map(|ms| util::compact_duration((ms / 1000.0) as i64))),
        "session" => one(window(c, "five_hour", "session", "5h")),
        "weekly" => one(window(c, "seven_day", "weekly_all", "7d")),
        "weekly_scoped" => scoped(c),
        "extra_usage" => one(extra(c)),
        "today" => one(spend(c, true)),
        "week" => one(spend(c, false)),
        "usage_error" => one(usage_error(c)),
        _ => Vec::new(),
    }
}

// ── session modules ────────────────────────────────────────────────────────

fn model(c: &Ctx) -> Option<String> {
    let mut s = get_str(c.input, "model.display_name")
        .unwrap_or("claude")
        .to_string();
    if get_bool(c.input, "fast_mode") == Some(true) {
        s.push_str(" FAST");
    }
    if let Some(mode) = get_str(c.input, "vim.mode").filter(|m| *m != "INSERT")
        && let Some(ch) = mode.chars().next()
    {
        s.push_str(&format!(" [{ch}]"));
    }
    Some(s)
}

fn cwd<'a>(c: &'a Ctx) -> &'a str {
    get_str(c.input, "workspace.current_dir")
        .or_else(|| get_str(c.input, "cwd"))
        .unwrap_or(".")
}

/// Relative to the project root when inside it, else `~`-shortened. The
/// match is anchored at a `/` so a project `.../app` doesn't claim `.../app2`.
fn directory(c: &Ctx) -> Option<String> {
    let cwd = cwd(c);
    let project = get_str(c.input, "workspace.project_dir")
        .unwrap_or("")
        .trim_end_matches('/');
    if !project.is_empty() && (cwd == project || cwd.starts_with(&format!("{project}/"))) {
        let base = Path::new(project)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Some(format!("{base}{}", &cwd[project.len()..]));
    }
    let home = util::home();
    let home = home.to_string_lossy();
    let home = home.trim_end_matches('/');
    if !home.is_empty() && (cwd == home || cwd.starts_with(&format!("{home}/"))) {
        return Some(format!("~{}", &cwd[home.len()..]));
    }
    Some(cwd.to_string())
}

/// The branch glyph and name, and `●` when the tree is dirty. A long name
/// is cut to `git.max_length`, and cut further, down to `git.min_length`,
/// before the field is dropped from a narrow line.
fn git_field(c: &Ctx) -> Option<Item> {
    let (branch, dirty) = git::info(cwd(c))?;
    let g = &c.cfg.git;
    let shrink = Shrink {
        prefix: format!("{BRANCH_GLYPH} "),
        body: clip(&branch, g.max_length.max(1)),
        suffix: if dirty { " ●" } else { "" }.into(),
        min: g.min_length.max(1),
    };
    Some(Item {
        text: shrink.text(),
        shrink: Some(shrink),
    })
}

fn context(c: &Ctx) -> Option<Item> {
    if let Some(p) = get_f64(c.input, "context_window.used_percentage") {
        let level = level(p, None, c.cfg);
        return Some(Item {
            text: format!("ctx {p:.0}%{}", marker(level)),
            shrink: None,
        });
    }
    (get_bool(c.input, "exceeds_200k_tokens") == Some(true)).then(|| Item {
        text: "200k+".into(),
        shrink: None,
    })
}

fn lines(c: &Ctx) -> Option<String> {
    let added = get_f64(c.input, "cost.total_lines_added").unwrap_or(0.0);
    let removed = get_f64(c.input, "cost.total_lines_removed").unwrap_or(0.0);
    (added > 0.0 || removed > 0.0).then(|| format!("+{added:.0} −{removed:.0}"))
}

// ── usage modules ──────────────────────────────────────────────────────────

/// 1 (warning) or 2 (critical): whichever is higher of the server's
/// severity and the configured thresholds.
fn level(pct: f64, severity: Option<&str>, cfg: &Config) -> u8 {
    let from_server = match severity.map(str::to_ascii_lowercase).as_deref() {
        Some("critical" | "exceeded" | "rejected") => 2,
        Some("warning" | "allowed_warning") => 1,
        _ => 0,
    };
    let from_threshold = if pct >= cfg.critical {
        2
    } else if pct >= cfg.warn {
        1
    } else {
        0
    };
    from_server.max(from_threshold)
}

fn marker(level: u8) -> &'static str {
    match level {
        2.. => "!!",
        1 => "!",
        _ => "",
    }
}

fn limits_stale(c: &Ctx) -> bool {
    c.st.limits
        .fetched_at
        .is_none_or(|t| c.now - t > c.cfg.fetch.stale_after)
}

/// A cached limit still in its window; past `resets_at` its number is void.
fn cached<'a>(c: &'a Ctx, kind: &str) -> Option<&'a Limit> {
    c.st.limits
        .limits
        .iter()
        .find(|l| l.kind == kind && l.resets_at.is_none_or(|r| r > c.now))
}

fn limit_text(
    c: &Ctx,
    short: &str,
    pct: f64,
    severity: Option<&str>,
    resets: Option<i64>,
    stale: bool,
) -> Item {
    let level = level(pct, severity, c.cfg);
    let mut text = format!(
        "{short} {}{pct:.0}%{}",
        if stale { "~" } else { "" },
        marker(level)
    );
    if let Some(r) = resets.filter(|&r| r > c.now) {
        text.push(' ');
        text.push_str(&util::compact_duration(r - c.now));
    }
    Item { text, shrink: None }
}

/// The 5-hour or 7-day window. Claude Code's own JSON comes from the
/// response headers of the latest request, so it is fresher than the cache
/// and wins when present; the cache fills in before the first request and
/// supplies the server's severity.
fn window(c: &Ctx, live_key: &str, kind: &str, default_short: &str) -> Option<Item> {
    let cache = cached(c, kind);
    let live = get_f64(c.input, &format!("rate_limits.{live_key}.used_percentage"));
    let (pct, resets, stale) = match live {
        Some(p) => (
            p,
            get_f64(c.input, &format!("rate_limits.{live_key}.resets_at")).map(|r| r as i64),
            false,
        ),
        None => {
            let l = cache?;
            (l.percent, l.resets_at, limits_stale(c))
        }
    };
    let short = cache.map_or(default_short, |l| l.short.as_str());
    Some(limit_text(
        c,
        short,
        pct,
        cache.and_then(|l| l.severity.as_deref()),
        resets,
        stale,
    ))
}

fn weekly_reset(c: &Ctx) -> Option<i64> {
    get_f64(c.input, "rate_limits.seven_day.resets_at")
        .map(|r| r as i64)
        .or_else(|| cached(c, "weekly_all").and_then(|l| l.resets_at))
}

/// Every limit other than the two windows Claude Code reports: model-scoped
/// weekly caps today, and any new kind of limit the server adds. A reset
/// time matching the weekly one is left off as redundant.
fn scoped(c: &Ctx) -> Vec<Item> {
    let weekly = weekly_reset(c);
    let stale = limits_stale(c);
    c.st.limits
        .limits
        .iter()
        .filter(|l| l.kind != "session" && l.kind != "weekly_all")
        .filter(|l| l.resets_at.is_none_or(|r| r > c.now))
        .map(|l| {
            let same_as_weekly =
                matches!((l.resets_at, weekly), (Some(a), Some(b)) if (a - b).abs() < 300);
            let resets = if same_as_weekly { None } else { l.resets_at };
            limit_text(c, &l.short, l.percent, l.severity.as_deref(), resets, stale)
        })
        .collect()
}

/// Shown only once there is something to say: a limit set or credit spent.
fn extra(c: &Ctx) -> Option<Item> {
    let x = c.st.limits.extra.as_ref()?;
    if x.limit <= 0.0 && x.used <= 0.0 {
        return None;
    }
    let level = if x.reached { 2 } else { 0 };
    let text = format!(
        "extra {}/{}{}",
        util::amount(x.used, &x.currency, true),
        util::amount(x.limit, &x.currency, true),
        marker(level)
    );
    Some(Item { text, shrink: None })
}

fn spend(c: &Ctx, today: bool) -> Option<String> {
    let s = c.st.spend.as_ref()?;
    if today {
        // A summary from yesterday says nothing about today.
        (s.day == util::local_day(c.now)).then(|| format!("today {}", util::money(s.today.cost)))
    } else {
        Some(format!("week {}", util::money(s.week.cost)))
    }
}

/// Why the limits are stale, once they are. Silent while fresh, so a single
/// failed poll between good ones doesn't flicker into view.
fn usage_error(c: &Ctx) -> Option<String> {
    let e = c.st.limits.error.as_deref()?;
    limits_stale(c).then(|| format!("usage: {e}"))
}

// ── layout ─────────────────────────────────────────────────────────────────

enum Painter<'a> {
    Plain(&'a str),
    Powerline(Box<Powerline>),
    Pill(Box<Powerline>),
    Capsule(Box<Powerline>),
}

impl<'a> Painter<'a> {
    fn new(cfg: &'a Config, style: Style) -> Self {
        match style {
            Style::Plain => Painter::Plain(&cfg.separator),
            Style::Powerline => Painter::Powerline(Box::new(Powerline::new(cfg))),
            Style::Pill => Painter::Pill(Box::new(Powerline::new(cfg))),
            Style::Capsule => Painter::Capsule(Box::new(Powerline::new(cfg))),
        }
    }

    fn draw(&self, fields: &[Field], right: bool) -> String {
        match self {
            Painter::Plain(sep) => fields
                .iter()
                .map(|f| f.text.as_str())
                .collect::<Vec<_>>()
                .join(sep),
            Painter::Powerline(pl) => {
                let segs = segments(fields);
                if right {
                    pl.right(&segs)
                } else {
                    pl.left(&segs)
                }
            }
            Painter::Pill(pl) => pl.pills(&segments(fields)),
            Painter::Capsule(pl) => pl.capsule(&segments(fields), right),
        }
    }
}

fn segments(fields: &[Field]) -> Vec<Segment<'_>> {
    fields
        .iter()
        .map(|f| Segment {
            text: &f.text,
            module: &f.module,
        })
        .collect()
}

/// Fit both sides into `avail` columns, left flush left and right flush
/// right, dropping the lowest-priority field (rightmost on a tie) until they
/// fit, and clipping only as a last resort. A field that can shrink (the
/// branch) shrinks when its turn to be dropped comes, and is dropped only
/// once it is as short as it goes.
fn compose(mut left: Vec<Field>, mut right: Vec<Field>, p: &Painter, avail: usize) -> String {
    loop {
        let l = p.draw(&left, false);
        let r = p.draw(&right, true);
        let (lw, rw) = (powerline::visible_width(&l), powerline::visible_width(&r));
        // Enough space between the sides that they read as two groups, not
        // as one run of fields with a missing separator.
        let gap = if left.is_empty() || right.is_empty() {
            0
        } else {
            MIN_GAP
        };
        if lw + rw + gap <= avail {
            return if right.is_empty() {
                l
            } else {
                format!("{l}{}{r}", " ".repeat(avail - lw - rw))
            };
        }
        if left.len() + right.len() <= 1 {
            // One field too wide on its own: clip its text so that it and
            // its decoration fit.
            let is_right = left.is_empty();
            let Some(mut f) = left.pop().or_else(|| right.pop()) else {
                return String::new();
            };
            let drawn = powerline::visible_width(&p.draw(std::slice::from_ref(&f), is_right));
            let overhead = drawn.saturating_sub(f.text.width());
            f.text = clip(&f.text, avail.saturating_sub(overhead));
            return p.draw(&[f], is_right);
        }
        // Scan left then right; `<=` makes the rightmost minimum win.
        let mut victim = (0usize, 0usize, i32::MAX);
        for (side, fields) in [&left, &right].into_iter().enumerate() {
            for (i, f) in fields.iter().enumerate() {
                if f.priority <= victim.2 {
                    victim = (side, i, f.priority);
                }
            }
        }
        let side = if victim.0 == 0 { &mut left } else { &mut right };
        let f = &mut side[victim.1];
        if let Some(s) = &mut f.shrink
            && s.cut(lw + rw + gap - avail)
        {
            f.text = s.text();
            continue;
        }
        side.remove(victim.1);
    }
}

fn clip(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::status::{Extra, LimitsState, SpendSummary, Totals};

    fn status(now: i64) -> Status {
        let lim = |kind: &str, short: &str, pct: f64, sev: &str, resets: i64| Limit {
            kind: kind.into(),
            label: short.into(),
            short: short.into(),
            percent: pct,
            resets_at: Some(resets),
            severity: Some(sev.into()),
            active: false,
        };
        Status {
            limits: LimitsState {
                fetched_at: Some(now - 30),
                limits: vec![
                    lim(
                        "session",
                        "5h",
                        3.0,
                        "normal",
                        now + 2 * 3600 + 50 * 60 + 30,
                    ),
                    lim(
                        "weekly_all",
                        "7d",
                        52.0,
                        "normal",
                        now + 5 * 3600 + 50 * 60 + 30,
                    ),
                    lim(
                        "weekly_scoped",
                        "Fable",
                        85.0,
                        "warning",
                        now + 5 * 3600 + 50 * 60 + 30,
                    ),
                ],
                extra: Some(Extra {
                    used: 12.5,
                    limit: 150.0,
                    currency: "USD".into(),
                    reached: false,
                }),
                ..Default::default()
            },
            spend: Some(SpendSummary {
                scanned_at: now,
                day: util::local_day(now),
                days: 7,
                today: Totals {
                    cost: 28.1,
                    tokens: 1,
                    messages: 1,
                },
                week: Totals {
                    cost: 669.49,
                    tokens: 1,
                    messages: 1,
                },
                ..Default::default()
            }),
        }
    }

    fn input() -> Value {
        serde_json::json!({
            "model": {"display_name": "Opus 5.5"},
            "workspace": {"current_dir": "/x/app/src", "project_dir": "/x/app/"},
            "cost": {"total_cost_usd": 0.4321},
            "context_window": {"used_percentage": 42.4}
        })
    }

    fn styled(input: &Value, st: &Status, cols: usize, style: Style) -> String {
        let cfg = config::defaults();
        let c = Ctx {
            input,
            cfg: &cfg,
            st,
            now: util::now(),
        };
        let left = fields(&c, &cfg.left);
        let right = fields(&c, &cfg.right);
        compose(left, right, &Painter::new(&cfg, style), cols)
    }

    fn line(input: &Value, st: &Status, cols: usize) -> String {
        styled(input, st, cols, Style::Plain)
    }

    /// The powerline line with its escapes removed.
    fn strip(s: &str) -> String {
        let mut out = String::new();
        let mut it = s.chars();
        while let Some(ch) = it.next() {
            if ch == '\x1b' {
                it.by_ref().find(|c| c.is_ascii_alphabetic());
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    fn full_line() {
        let now = util::now();
        let s = line(&input(), &status(now), 200);
        assert!(s.starts_with("Opus 5.5 · app/src · $0.43 · ctx 42%"), "{s}");
        assert!(
            s.ends_with("5h 3% 2h50m · 7d 52% 5h50m · Fable 85%! · today $28.10 · week $669 · extra $12.50/$150"),
            "{s}"
        );
        assert_eq!(s.width(), 200);
    }

    #[test]
    fn live_json_beats_cache() {
        let now = util::now();
        let mut i = input();
        i["rate_limits"] = serde_json::json!({
            "five_hour": {"used_percentage": 91.2, "resets_at": now + 630}
        });
        let s = line(&i, &status(now), 200);
        assert!(s.contains("5h 91%! 10m"), "{s}");
    }

    #[test]
    fn narrow_sheds_by_priority() {
        let now = util::now();
        let s = line(&input(), &status(now), 60);
        assert!(s.width() <= 60, "{s}");
        assert!(s.starts_with("Opus 5.5 · app/src"), "{s}");
        assert!(s.contains("5h 3%") && s.contains("Fable 85%!"), "{s}");
        assert!(!s.contains("extra"), "{s}");
    }

    #[test]
    fn stale_and_error() {
        let now = util::now();
        let mut st = status(now);
        st.limits.fetched_at = Some(now - 3600);
        st.limits.error = Some("rate limited".into());
        let s = line(&input(), &st, 220);
        assert!(s.contains("Fable ~85%!"), "{s}");
        assert!(s.ends_with("usage: rate limited"), "{s}");
    }

    #[test]
    fn expired_window_is_dropped() {
        let now = util::now();
        let mut st = status(now);
        st.limits.limits[0].resets_at = Some(now - 1);
        let s = line(&input(), &st, 200);
        assert!(!s.contains("5h "), "{s}");
    }

    #[test]
    fn tiny_terminal_clips_model() {
        let s = line(&input(), &Status::default(), 5);
        assert_eq!(s, "Opus…");
    }

    #[test]
    fn powerline_full_line() {
        let now = util::now();
        let s = styled(&input(), &status(now), 200, Style::Powerline);
        assert_eq!(powerline::visible_width(&s), 200, "{s:?}");
        let plain = strip(&s);
        assert!(
            plain.starts_with(
                "\u{e0b0} Opus 5.5 \u{e0b0} app/src \u{e0b0} $0.43 \u{e0b1} ctx 42% \u{e0b0}"
            ),
            "{plain}"
        );
        assert!(
            plain.ends_with(
                "\u{e0b2} 5h 3% 2h50m \u{e0b2} 7d 52% 5h50m \u{e0b2} Fable 85%! \
                 \u{e0b2} today $28.10 \u{e0b3} week $669 \u{e0b3} extra $12.50/$150 \u{e0b2}"
            ),
            "{plain}"
        );
        // A marked field keeps its gray; only its text says so.
        assert!(s.contains("\x1b[40m\x1b[39m Fable 85%! "), "{s:?}");
    }

    /// Every character a colored style can draw, in every palette in
    /// `term::PALETTES`: on each side, every field next to itself (so thin
    /// dividers are drawn) and next to every field that can follow it in
    /// the default layout, and whole lines. Fields the layout doesn't list
    /// are tried at the end of the left side. Two fields can be neighbors
    /// when every field between them can be absent; the model and the
    /// directory are always there, so pairs that span one of them are left
    /// out. So are pairs that span the model-specific weekly caps, which
    /// the default colors count on. (Shedding in a narrow terminal can
    /// still drop the directory, and an account can have no such cap; see
    /// the caveats in the default config.) Text must meet WCAG's 4.5:1
    /// for normal text. Separators are graphics and must meet WCAG's 3:1:
    /// a thin divider against its segment, and an arrow cell's two colors,
    /// so that every segment edge shows, against the terminal background
    /// or against a neighbor. The one exception is a gray segment's arrow
    /// against the terminal background.
    #[test]
    fn powerline_contrast() {
        contrast(Style::Powerline);
    }

    #[test]
    fn pill_contrast() {
        contrast(Style::Pill);
    }

    #[test]
    fn capsule_contrast() {
        contrast(Style::Capsule);
    }

    fn contrast(style: Style) {
        use crate::term::{self, PALETTES};
        const ALWAYS: &[&str] = &["model", "directory", "weekly_scoped"];
        let cfg = config::defaults();
        let p = Painter::new(&cfg, style);
        let field = |module: &str| Field {
            text: format!("{BRANCH_GLYPH} {module} 85%! ● $1.2k"),
            priority: 50,
            module: module.to_string(),
            shrink: None,
        };
        let mut left: Vec<&str> = cfg.left.iter().map(String::as_str).collect();
        for m in config::MODULES {
            if !cfg.left.iter().chain(&cfg.right).any(|n| n == m) {
                left.push(m);
            }
        }
        let right: Vec<&str> = cfg.right.iter().map(String::as_str).collect();
        let mut lines: Vec<(String, String)> = Vec::new();
        let draw = |pair: [&str; 2], is_right: bool| {
            let fields: Vec<Field> = pair.iter().map(|m| field(m)).collect();
            p.draw(&fields, is_right)
        };
        for (side, names, is_right) in [("left", &left, false), ("right", &right, true)] {
            for (i, a) in names.iter().enumerate() {
                lines.push((
                    format!("{a} next to itself, {side}"),
                    draw([a, a], is_right),
                ));
                for (j, b) in names.iter().enumerate().skip(i + 1) {
                    if names[i + 1..j].iter().any(|n| ALWAYS.contains(n)) {
                        continue;
                    }
                    lines.push((format!("{a} next to {b}, {side}"), draw([a, b], is_right)));
                }
            }
        }
        let now = util::now();
        let mut st = status(now);
        lines.push(("full line".into(), styled(&input(), &st, 220, style)));
        st.limits.limits[0].percent = 97.0;
        st.limits.fetched_at = Some(now - 3600);
        st.limits.error = Some("rate limited".into());
        lines.push((
            "critical, stale, usage error".into(),
            styled(&input(), &st, 240, style),
        ));

        const TEXT: f64 = 4.5;
        const GRAPHIC: f64 = 3.0;
        let mut separators_seen = 0;
        let mut failures = Vec::new();
        for pal in PALETTES {
            for (label, line) in &lines {
                // The worst text character and the worst separator per line.
                let mut worst: [Option<(f64, char)>; 2] = [None, None];
                for c in pal.cells(line) {
                    let kind = if term::is_separator(c.ch) {
                        // The gray fill is a border tone, a step off the
                        // background by design, so the arrow where a gray
                        // segment opens or closes a side is faint. That is
                        // the accepted price of the gray; see the caveats
                        // in the default config.
                        let gray = pal.ansi[0];
                        if (c.fg, c.bg) == (gray, pal.bg) || (c.fg, c.bg) == (pal.bg, gray) {
                            continue;
                        }
                        separators_seen += 1;
                        1
                    } else if c.ch.is_whitespace() {
                        continue;
                    } else {
                        0
                    };
                    let r = term::contrast(c.fg, c.bg);
                    if worst[kind].is_none_or(|(w, _)| r < w) {
                        worst[kind] = Some((r, c.ch));
                    }
                }
                for (kind, (what, min)) in
                    [("text", TEXT), ("separator", GRAPHIC)].iter().enumerate()
                {
                    if let Some((r, ch)) = worst[kind]
                        && r < *min
                    {
                        failures.push(format!(
                            "{}: {label}: {what} {ch:?} at {r:.2}:1, needs {min}:1",
                            pal.name
                        ));
                    }
                }
            }
        }
        assert!(separators_seen > 0, "{style:?}: no separators were drawn");
        failures.truncate(40);
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn powerline_sheds_on_visible_width() {
        let now = util::now();
        for cols in [60, 80, 100, 120] {
            let s = styled(&input(), &status(now), cols, Style::Powerline);
            assert!(powerline::visible_width(&s) <= cols, "{cols}: {s:?}");
            assert!(strip(&s).contains("Fable 85%!"), "{cols}: {s:?}");
        }
    }

    #[test]
    fn pill_full_line() {
        let now = util::now();
        let s = styled(&input(), &status(now), 200, Style::Pill);
        assert_eq!(powerline::visible_width(&s), 200, "{s:?}");
        let plain = strip(&s);
        assert!(
            plain.starts_with(
                "\u{e0b6} Opus 5.5 \u{e0b4} \u{e0b6} app/src \u{e0b4} \u{e0b6} $0.43 \u{e0b4}"
            ),
            "{plain}"
        );
        assert!(
            plain.ends_with("\u{e0b6} week $669 \u{e0b4} \u{e0b6} extra $12.50/$150 \u{e0b4}"),
            "{plain}"
        );
    }

    #[test]
    fn capsule_full_line() {
        let now = util::now();
        let s = styled(&input(), &status(now), 200, Style::Capsule);
        assert_eq!(powerline::visible_width(&s), 200, "{s:?}");
        let plain = strip(&s);
        assert!(
            plain.starts_with(
                "\u{e0b6} Opus 5.5 \u{e0b4} app/src \u{e0b4} $0.43   ctx 42% \u{e0b4}"
            ),
            "{plain}"
        );
        assert!(
            plain.ends_with(
                "\u{e0b6} 5h 3% 2h50m \u{e0b6} 7d 52% 5h50m \u{e0b6} Fable 85%! \
                 \u{e0b6} today $28.10   week $669   extra $12.50/$150 \u{e0b4}"
            ),
            "{plain}"
        );
        let s = styled(&input(), &Status::default(), 9, Style::Capsule);
        assert_eq!(strip(&s), "\u{e0b6} Opus… \u{e0b4}");
        for cols in [60, 80, 100, 120] {
            let s = styled(&input(), &status(now), cols, Style::Capsule);
            assert!(powerline::visible_width(&s) <= cols, "{cols}: {s:?}");
        }
    }

    #[test]
    fn pill_sheds_and_clips_on_visible_width() {
        let now = util::now();
        for cols in [60, 80, 100, 120] {
            let s = styled(&input(), &status(now), cols, Style::Pill);
            assert!(powerline::visible_width(&s) <= cols, "{cols}: {s:?}");
            assert!(strip(&s).contains("5h 3%"), "{cols}: {s:?}");
        }
        let s = styled(&input(), &Status::default(), 9, Style::Pill);
        assert_eq!(strip(&s), "\u{e0b6} Opus… \u{e0b4}");
    }

    #[test]
    fn powerline_tiny_terminal_clips_inside_segment() {
        let s = styled(&input(), &Status::default(), 9, Style::Powerline);
        assert_eq!(strip(&s), "\u{e0b0} Opus… \u{e0b0}");
    }

    fn git(branch: &str, priority: i32) -> Field {
        let shrink = Shrink {
            prefix: format!("{BRANCH_GLYPH} "),
            body: branch.into(),
            suffix: " ●".into(),
            min: 8,
        };
        Field {
            text: shrink.text(),
            priority,
            module: "git".into(),
            shrink: Some(shrink),
        }
    }

    fn plain(text: &str, module: &str, priority: i32) -> Field {
        Field {
            text: text.into(),
            priority,
            module: module.into(),
            shrink: None,
        }
    }

    #[test]
    fn branch_shrinks_before_it_is_dropped() {
        let cfg = config::defaults();
        let branch = "feature/a-really-long-branch-name";
        let left = || {
            vec![
                plain("Opus 5.5", "model", 100),
                git(branch, 85),
                plain("myapp", "directory", 80),
            ]
        };
        let right = || vec![plain("5h 3% 2h50m", "session", 95)];
        for style in [Style::Plain, Style::Powerline, Style::Pill, Style::Capsule] {
            let p = Painter::new(&cfg, style);
            // Wide: everything whole.
            let s = strip(&compose(left(), right(), &p, 120));
            assert!(s.contains(&format!("{BRANCH_GLYPH} {branch} ●")), "{s}");
            // Narrower: the directory goes first, then the branch is cut,
            // keeping the glyph and the dirty marker.
            let s = compose(left(), right(), &p, 50);
            assert!(powerline::visible_width(&s) <= 50, "{s:?}");
            let s = strip(&s);
            assert!(!s.contains("myapp"), "{s}");
            assert!(s.contains(&format!("{BRANCH_GLYPH} feature/")), "{s}");
            assert!(s.contains("… ●"), "{s}");
            // Too narrow even for 8 columns of branch: dropped.
            let s = strip(&compose(left(), right(), &p, 30));
            assert!(!s.contains(BRANCH_GLYPH), "{s}");
        }
    }

    #[test]
    fn branch_is_capped_at_max_length() {
        let mut sh = Shrink {
            prefix: String::new(),
            body: "abcdefghij".into(),
            suffix: String::new(),
            min: 4,
        };
        assert!(sh.cut(3));
        assert_eq!(sh.body, "abcdef…");
        assert!(sh.cut(100));
        assert_eq!(sh.body, "abc…");
        assert!(!sh.cut(1));
    }

    #[test]
    fn control_characters_are_dropped() {
        let mut i = input();
        i["workspace"] = serde_json::json!({"current_dir": "/x/a\u{1b}[31mb", "project_dir": "/x"});
        let s = line(&i, &Status::default(), 200);
        assert!(s.contains("x/a[31mb") && !s.contains('\x1b'), "{s:?}");
    }
}
