//! Small shared helpers: paths, time, JSON lookups, formatting, atomic writes.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Days, Local, TimeZone};
use serde_json::Value;

// ── paths ──────────────────────────────────────────────────────────────────

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Where the refresher keeps its state: `$XDG_CACHE_HOME/tachline`.
pub fn cache_dir() -> PathBuf {
    env_dir("XDG_CACHE_HOME")
        .unwrap_or_else(|| home().join(".cache"))
        .join("tachline")
}

/// `$TACHLINE_CONFIG`, else `$XDG_CONFIG_HOME/tachline.toml`.
pub fn config_file() -> PathBuf {
    env_dir("TACHLINE_CONFIG").unwrap_or_else(|| {
        env_dir("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home().join(".config"))
            .join("tachline.toml")
    })
}

/// Claude Code's own directory, honouring `$CLAUDE_CONFIG_DIR`.
pub fn claude_dir() -> PathBuf {
    env_dir("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home().join(".claude"))
}

/// Write via a temporary file and rename, so a reader never sees half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

// ── time ───────────────────────────────────────────────────────────────────

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Epoch seconds for an RFC 3339 / ISO 8601 timestamp with an offset.
pub fn parse_iso(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp())
}

/// Local calendar day (`YYYY-MM-DD`) containing an epoch second.
pub fn local_day(epoch: i64) -> String {
    Local
        .timestamp_opt(epoch, 0)
        .earliest()
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// The local calendar day `back` days before the one containing `epoch`.
/// Calendar arithmetic rather than `epoch - n * 86400`, which lands on the
/// wrong day near midnight across a DST change.
pub fn local_day_back(epoch: i64, back: u64) -> String {
    Local
        .timestamp_opt(epoch, 0)
        .earliest()
        .and_then(|d| d.date_naive().checked_sub_days(Days::new(back)))
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// Compact duration: `6d3h`, `2h14m`, `47m`.
pub fn compact_duration(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 86400 {
        format!("{}d{}h", s / 86400, s % 86400 / 3600)
    } else if s >= 3600 {
        format!("{}h{}m", s / 3600, s % 3600 / 60)
    } else {
        format!("{}m", s / 60)
    }
}

/// Spaced duration for the report: `1d 23h`, `2h 05m`, `47m`, `12s`.
pub fn spaced_duration(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 86400 {
        format!("{}d {}h", s / 86400, s % 86400 / 3600)
    } else if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s % 3600 / 60)
    } else if s >= 60 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

// ── JSON lookups ───────────────────────────────────────────────────────────

/// Follow a dotted path; JSON `null` counts as absent.
pub fn get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for key in path.split('.') {
        cur = cur.get(key)?;
    }
    (!cur.is_null()).then_some(cur)
}

pub fn get_str<'a>(v: &'a Value, path: &str) -> Option<&'a str> {
    get(v, path)?.as_str()
}

pub fn get_f64(v: &Value, path: &str) -> Option<f64> {
    get(v, path)?.as_f64()
}

pub fn get_bool(v: &Value, path: &str) -> Option<bool> {
    get(v, path)?.as_bool()
}

// ── formatting ─────────────────────────────────────────────────────────────

/// Dollars at a precision that suits the size: `$4.27`, `$128`, `$1.3k`.
pub fn money(x: f64) -> String {
    if x >= 1000.0 {
        format!("${:.1}k", x / 1000.0)
    } else if x >= 100.0 {
        format!("${x:.0}")
    } else {
        format!("${x:.2}")
    }
}

/// A currency amount, with `$` for USD and the ISO code otherwise.
pub fn amount(x: f64, currency: &str, compact: bool) -> String {
    match (currency, compact) {
        ("USD", true) => money(x),
        ("USD", false) => format!("${x:.2}"),
        (cur, _) => format!("{cur} {x:.2}"),
    }
}

/// Token counts: `999`, `34.2k`, `270.2M`.
pub fn tokens(n: u64) -> String {
    let x = n as f64;
    if x >= 1e9 {
        format!("{:.1}B", x / 1e9)
    } else if x >= 1e6 {
        format!("{:.1}M", x / 1e6)
    } else if x >= 1e3 {
        format!("{:.1}k", x / 1e3)
    } else {
        n.to_string()
    }
}

// ── hashing ────────────────────────────────────────────────────────────────

/// FNV-1a over the parts, with a separator byte between them. Stable across
/// builds and Rust releases, unlike `DefaultHasher`, which matters because
/// these hashes are persisted.
pub fn fnv64(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            h ^= 0xff;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for b in part.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(compact_duration(47 * 60 + 5), "47m");
        assert_eq!(compact_duration(2 * 3600 + 14 * 60), "2h14m");
        assert_eq!(compact_duration(6 * 86400 + 3 * 3600), "6d3h");
        assert_eq!(compact_duration(-5), "0m");
    }

    #[test]
    fn money_precision() {
        assert_eq!(money(4.271), "$4.27");
        assert_eq!(money(128.4), "$128");
        assert_eq!(money(1290.0), "$1.3k");
    }

    #[test]
    fn json_paths() {
        let v: Value = serde_json::json!({"a": {"b": 1.5, "n": null}});
        assert_eq!(get_f64(&v, "a.b"), Some(1.5));
        assert!(get(&v, "a.n").is_none());
        assert!(get(&v, "a.x.y").is_none());
    }

    #[test]
    fn fnv_separates_parts() {
        assert_ne!(fnv64(&["ab", "c"]), fnv64(&["a", "bc"]));
    }
}
