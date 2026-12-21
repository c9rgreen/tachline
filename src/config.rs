//! Configuration: a built-in default TOML with the user's file merged over it.
//!
//! The defaults live in `default-config.toml`, which is both the source of
//! truth and what `tachline config` prints, so the documentation
//! can never drift from the behavior.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;

use serde::Deserialize;

use crate::powerline::Paint;
use crate::pricing::{Price, Pricing};
use crate::util;

pub const DEFAULT_TOML: &str = include_str!("default-config.toml");

/// Every field a module name can be; used to flag typos in the config.
pub const MODULES: &[&str] = &[
    "model",
    "directory",
    "git",
    "cost",
    "context",
    "effort",
    "output_style",
    "lines",
    "duration",
    "session",
    "weekly",
    "weekly_scoped",
    "extra_usage",
    "today",
    "week",
    "usage_error",
];

/// `[colors]` names that are not fields.
const COLOR_ROLES: &[&str] = &["default"];

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub separator: String,
    pub reserve: usize,
    pub fallback_columns: usize,
    pub warn: f64,
    pub critical: f64,
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub priority: HashMap<String, i32>,
    pub git: Git,
    pub fetch: Fetch,
    pub powerline: PowerlineCfg,
    pub pill: PillCfg,
    pub colors: HashMap<String, ColorPair>,
    pub pricing: BTreeMap<String, Price>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Git {
    pub max_length: usize,
    pub min_length: usize,
}

/// Glyphs for `--powerline`.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct PowerlineCfg {
    pub separator: String,
    pub thin: String,
    pub right_separator: String,
    pub right_thin: String,
    pub left_cap: String,
    pub right_cap: String,
    pub gap: bool,
    pub notch: String,
    pub right_notch: String,
}

/// Glyphs for `--pill` and `--capsule`.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct PillCfg {
    pub left_cap: String,
    pub right_cap: String,
    pub spacing: String,
}

/// One `[colors]` entry. A missing side comes from `colors.default`.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ColorPair {
    pub bg: Option<String>,
    pub fg: Option<String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Fetch {
    pub enabled: bool,
    pub limits_interval: i64,
    pub min_gap: i64,
    pub scan_interval: i64,
    pub stale_after: i64,
    pub keychain_service: String,
}

impl Config {
    pub fn pricing(&self) -> Pricing {
        Pricing::new(self.pricing.clone())
    }

    pub fn priority(&self, module: &str) -> i32 {
        self.priority.get(module).copied().unwrap_or(50)
    }
}

pub fn defaults() -> Config {
    toml::from_str(DEFAULT_TOML).expect("built-in default config parses")
}

/// The effective config, and an error message when the user's file could not
/// be used. A broken file falls back to the defaults wholesale: half-applying
/// it would make a typo's effect hard to see.
pub fn load() -> (Config, Option<String>) {
    let path = util::config_file();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return (defaults(), None),
        Err(e) => return (defaults(), Some(format!("{}: {e}", path.display()))),
    };
    match merge(&text) {
        Ok(c) => (c, None),
        Err(e) => (defaults(), Some(format!("{}: {e}", path.display()))),
    }
}

/// Overlay `user` on the defaults. Top-level scalars and arrays replace;
/// top-level tables merge one level deep, so `[pricing]` with one model
/// keeps every other model's price.
pub fn merge(user: &str) -> Result<Config, String> {
    toml::Value::Table(merged_table(user)?)
        .try_into()
        .map_err(|e| format!("{e}"))
}

/// The table `merge` builds its config from: the defaults with `user` laid
/// over them.
pub fn merged_table(user: &str) -> Result<toml::Table, String> {
    let mut base: toml::Table = DEFAULT_TOML.parse().map_err(|e| format!("{e}"))?;
    let over: toml::Table = user.parse().map_err(|e| format!("{e}"))?;
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => b.extend(o),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
    Ok(base)
}

/// Problems with an otherwise valid config that would silently do nothing.
pub fn lint(cfg: &Config) -> Vec<String> {
    let mut out = Vec::new();
    for name in cfg.left.iter().chain(&cfg.right) {
        if !MODULES.contains(&name.as_str()) {
            out.push(format!("unknown field {name:?} in left/right"));
        }
    }
    for name in cfg.priority.keys() {
        if !MODULES.contains(&name.as_str()) {
            out.push(format!("unknown field {name:?} in [priority]"));
        }
    }
    for (name, pair) in &cfg.colors {
        if !MODULES.contains(&name.as_str()) && !COLOR_ROLES.contains(&name.as_str()) {
            out.push(format!("unknown name {name:?} in [colors]"));
        }
        for (side, c) in [("bg", &pair.bg), ("fg", &pair.fg)] {
            if let Some(c) = c
                && Paint::parse(c).is_none()
            {
                out.push(format!("colors.{name}.{side}: {c:?} is not a color"));
            }
        }
        if let (Some(bg), Some(fg)) = (&pair.bg, &pair.fg)
            && Paint::parse(bg).is_some()
            && Paint::parse(bg) == Paint::parse(fg)
        {
            out.push(format!(
                "colors.{name}: text is the same color as the segment"
            ));
        }
    }
    if cfg.fetch.limits_interval < 60 {
        out.push("fetch.limits_interval under 60s will hit the endpoint's rate limit".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_and_lint_clean() {
        let cfg = defaults();
        assert!(lint(&cfg).is_empty(), "{:?}", lint(&cfg));
        assert_eq!(cfg.priority("model"), 100);
    }

    #[test]
    fn tables_merge_one_level_deep() {
        let cfg = merge(
            r#"
            reserve = 2
            [priority]
            directory = 1
            [pricing]
            "claude-opus-5-5" = { input = 1.0, output = 2.0 }
            "#,
        )
        .unwrap();
        assert_eq!(cfg.reserve, 2);
        assert_eq!(cfg.priority("directory"), 1);
        assert_eq!(cfg.priority("model"), 100);
        assert_eq!(cfg.pricing["claude-opus-5-5"].input, 1.0);
        assert_eq!(cfg.pricing["claude-fable-5-1"].input, 10.0);
    }

    #[test]
    fn bad_colors_are_flagged() {
        let cfg = merge("[colors]\nmodel = { bg = \"#12345\" }\nmodle = { fg = \"red\" }").unwrap();
        let w = lint(&cfg);
        assert_eq!(w.len(), 2, "{w:?}");
    }

    #[test]
    fn typos_are_rejected() {
        assert!(merge("resrve = 2").is_err());
        assert!(merge("[fetch]\nlimit_interval = 2").is_err());
    }
}
