//! Subscription limits from `GET https://api.anthropic.com/api/oauth/usage`,
//! the endpoint Claude Code itself polls.
//!
//! Claude Code's status-line JSON carries only the 5-hour and 7-day windows.
//! This endpoint adds model-scoped weekly caps (e.g. Fable), severities, the
//! binding flag, and extra-usage credit. It is undocumented and rate-limits
//! aggressively, so only the background refresher calls it, on a slow timer.
//!
//! The token is Claude Code's OAuth access token, read and never refreshed:
//! rotating it is Claude Code's job, and two processes rotating one
//! credential is how it gets corrupted.

use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::config::Config;
use crate::status::{Extra, Limit};
use crate::util::{self, get_str};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const OAUTH_BETA: &str = "oauth-2025-04-20";

pub struct Fetched {
    pub limits: Vec<Limit>,
    pub extra: Option<Extra>,
    pub raw: String,
}

pub enum FetchError {
    NoToken,
    TokenExpired,
    RateLimited(Option<i64>),
    Http(u16),
    Network(String),
    BadBody,
}

impl FetchError {
    /// Short form for the status line.
    pub fn short(&self) -> String {
        match self {
            Self::NoToken => "no token".into(),
            Self::TokenExpired => "token expired".into(),
            Self::RateLimited(_) => "rate limited".into(),
            Self::Http(code) => format!("HTTP {code}"),
            Self::Network(_) => "offline".into(),
            Self::BadBody => "bad response".into(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::NoToken => {
                "no claudeAiOauth.accessToken in the Keychain item or .credentials.json".into()
            }
            Self::TokenExpired => "OAuth token expired; using Claude Code refreshes it".into(),
            Self::RateLimited(Some(s)) => format!("rate limited by endpoint (Retry-After {s}s)"),
            Self::RateLimited(None) => "rate limited by endpoint".into(),
            Self::Http(401) => "HTTP 401: token rejected (expired or revoked)".into(),
            Self::Http(code) => format!("HTTP {code} from usage endpoint"),
            Self::Network(e) => format!("request failed: {e}"),
            Self::BadBody => "response was not JSON".into(),
        }
    }

    /// Seconds until the next attempt is allowed.
    pub fn backoff(&self, cfg: &Config) -> i64 {
        let f = &cfg.fetch;
        match self {
            Self::RateLimited(ra) => ra.unwrap_or(0).max(f.limits_interval),
            Self::NoToken | Self::Http(401 | 403) => f.limits_interval,
            Self::TokenExpired | Self::Http(_) | Self::Network(_) | Self::BadBody => f.min_gap,
        }
    }
}

pub fn fetch(cfg: &Config, now: i64) -> Result<Fetched, FetchError> {
    let (token, expires_at) = read_token(&cfg.fetch.keychain_service).ok_or(FetchError::NoToken)?;
    // Sending a known-expired token would only burn a rate-limited request.
    if expires_at.is_some_and(|e| e <= now) {
        return Err(FetchError::TokenExpired);
    }

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .user_agent(concat!("tachline/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut resp = agent
        .get(USAGE_URL)
        .header("Authorization", format!("Bearer {token}"))
        .header("anthropic-beta", OAUTH_BETA)
        .header("Accept", "application/json")
        .call()
        .map_err(|e| FetchError::Network(e.to_string()))?;

    let status = resp.status().as_u16();
    if status == 429 {
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse().ok());
        return Err(FetchError::RateLimited(retry_after));
    }
    if status != 200 {
        return Err(FetchError::Http(status));
    }
    let raw = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| FetchError::Network(e.to_string()))?;
    let body: Value = serde_json::from_str(&raw).map_err(|_| FetchError::BadBody)?;
    Ok(Fetched {
        limits: parse_limits(&body),
        extra: parse_extra(&body),
        raw,
    })
}

// ── credentials ────────────────────────────────────────────────────────────

/// Claude Code's OAuth token: the macOS Keychain first (where Claude Code
/// keeps it), then `.credentials.json`.
fn read_token(service: &str) -> Option<(String, Option<i64>)> {
    if cfg!(target_os = "macos") {
        let out = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-w"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        if let Ok(out) = out
            && out.status.success()
            && let Some(t) = token_from_blob(&String::from_utf8_lossy(&out.stdout))
        {
            return Some(t);
        }
    }
    let file = fs::read_to_string(util::claude_dir().join(".credentials.json")).ok()?;
    token_from_blob(&file)
}

/// The token at exactly `claudeAiOauth.accessToken`, and its expiry.
///
/// Only that path is read. The same credential blob holds an `mcpOAuth` map
/// with a separate `accessToken` for every connected MCP server; taking the
/// first `accessToken` found anywhere would send a third party's credential
/// to api.anthropic.com.
fn token_from_blob(raw: &str) -> Option<(String, Option<i64>)> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let oauth = v.get("claudeAiOauth")?;
    let token = oauth.get("accessToken")?.as_str()?.to_string();
    // expiresAt is milliseconds since the epoch.
    let expires = oauth
        .get("expiresAt")
        .and_then(Value::as_f64)
        .map(|ms| (ms / 1000.0) as i64);
    (!token.is_empty()).then_some((token, expires))
}

// ── response parsing ───────────────────────────────────────────────────────

/// The `limits` array: one entry per meter, each with a `kind`, `percent`,
/// ISO `resets_at`, `severity`, `is_active`, and for scoped meters a `scope`
/// naming the model. Rendering whatever the array holds means a new kind of
/// limit shows up without a code change. Responses without the array fall
/// back to the older top-level windows.
pub fn parse_limits(body: &Value) -> Vec<Limit> {
    let mut out = Vec::new();
    for e in body
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(percent) = e.get("percent").and_then(Value::as_f64) else {
            continue;
        };
        let kind = e.get("kind").and_then(Value::as_str).unwrap_or("unknown");
        let scope = get_str(e, "scope.model.display_name").filter(|s| !s.is_empty());
        let (label, short) = labels(kind, scope);
        out.push(Limit {
            kind: kind.to_string(),
            label,
            short,
            percent,
            resets_at: e
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(util::parse_iso),
            severity: e
                .get("severity")
                .and_then(Value::as_str)
                .map(str::to_string),
            active: e.get("is_active").and_then(Value::as_bool).unwrap_or(false),
        });
    }
    if !out.is_empty() {
        return out;
    }
    for (key, kind, scope) in [
        ("five_hour", "session", None),
        ("seven_day", "weekly_all", None),
        ("seven_day_opus", "weekly_scoped", Some("Opus")),
        ("seven_day_sonnet", "weekly_scoped", Some("Sonnet")),
    ] {
        let Some(w) = body.get(key) else { continue };
        let Some(percent) = w.get("utilization").and_then(Value::as_f64) else {
            continue;
        };
        let (label, short) = labels(kind, scope);
        out.push(Limit {
            kind: kind.to_string(),
            label,
            short,
            percent,
            resets_at: w
                .get("resets_at")
                .and_then(Value::as_str)
                .and_then(util::parse_iso),
            severity: None,
            active: false,
        });
    }
    out
}

fn labels(kind: &str, scope: Option<&str>) -> (String, String) {
    match (kind, scope) {
        ("session", _) => ("Session (5h)".into(), "5h".into()),
        ("weekly_all", _) => ("Weekly (all models)".into(), "7d".into()),
        // "Weekly (scoped)" says nothing about which cap is filling; name the model.
        ("weekly_scoped", Some(m)) => (format!("Weekly ({m})"), m.to_string()),
        ("weekly_scoped", None) => ("Weekly (scoped)".into(), "7d*".into()),
        (k, Some(m)) => (format!("{} ({m})", pretty(k)), m.to_string()),
        (k, None) => (pretty(k), k.to_string()),
    }
}

fn pretty(kind: &str) -> String {
    let s = kind.replace('_', " ");
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => s,
    }
}

/// Extra-usage credit. The `spend` block carries minor units plus an
/// exponent ($150.00 is `{amount_minor: 15000, exponent: 2}`); the older
/// `extra_usage` block carries minor units and `decimal_places`.
pub fn parse_extra(body: &Value) -> Option<Extra> {
    let reached_flag = |v: Option<&Value>| {
        v.and_then(|v| v.get("spend_limit_reached"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let reached = reached_flag(body.get("spend")) || reached_flag(body.get("extra_usage"));

    if let Some(s) = body
        .get("spend")
        .filter(|s| s.get("enabled").and_then(Value::as_bool) == Some(true))
    {
        let major = |m: Option<&Value>| -> Option<f64> {
            let m = m?;
            let minor = m.get("amount_minor")?.as_f64()?;
            let exp = m.get("exponent").and_then(Value::as_i64).unwrap_or(2);
            Some(minor / 10f64.powi(exp as i32))
        };
        if let (Some(used), Some(limit)) = (major(s.get("used")), major(s.get("limit"))) {
            let currency = get_str(s, "limit.currency")
                .or_else(|| get_str(s, "used.currency"))
                .or_else(|| get_str(s, "currency"))
                .unwrap_or("USD");
            return Some(Extra {
                used,
                limit,
                currency: currency.into(),
                reached,
            });
        }
    }

    let x = body.get("extra_usage")?;
    if x.get("is_enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let scale = 10f64.powi(x.get("decimal_places").and_then(Value::as_i64).unwrap_or(2) as i32);
    Some(Extra {
        used: x.get("used_credits")?.as_f64()? / scale,
        limit: x.get("monthly_limit")?.as_f64()? / scale,
        currency: get_str(x, "currency").unwrap_or("USD").into(),
        reached,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "five_hour": {"utilization": 3.0, "resets_at": "2026-11-05T18:10:00.454519+00:00"},
      "extra_usage": {"is_enabled": true, "monthly_limit": 50000, "used_credits": 27140,
                      "currency": "USD", "decimal_places": 2, "spend_limit_reached": false},
      "limits": [
        {"kind": "session", "percent": 3, "severity": "normal",
         "resets_at": "2026-11-05T18:10:00.454519+00:00", "scope": null, "is_active": false},
        {"kind": "weekly_all", "percent": 52, "severity": "normal",
         "resets_at": "2026-11-05T21:00:00.454539+00:00", "scope": null, "is_active": false},
        {"kind": "weekly_scoped", "percent": 85, "severity": "warning",
         "resets_at": "2026-11-05T21:00:00.454785+00:00",
         "scope": {"model": {"id": null, "display_name": "Fable"}, "surface": null},
         "is_active": true}
      ],
      "spend": {"used": {"amount_minor": 0, "currency": "USD", "exponent": 2},
                "limit": {"amount_minor": 15000, "currency": "USD", "exponent": 2},
                "enabled": true}
    }"#;

    #[test]
    fn limits_array() {
        let body: Value = serde_json::from_str(SAMPLE).unwrap();
        let l = parse_limits(&body);
        assert_eq!(l.len(), 3);
        assert_eq!(l[2].short, "Fable");
        assert_eq!(l[2].label, "Weekly (Fable)");
        assert_eq!(l[2].severity.as_deref(), Some("warning"));
        assert!(l[2].active);
        assert_eq!(l[0].resets_at, Some(1_793_902_200));
    }

    #[test]
    fn spend_block_wins() {
        let body: Value = serde_json::from_str(SAMPLE).unwrap();
        let x = parse_extra(&body).unwrap();
        assert_eq!((x.used, x.limit), (0.0, 150.0));
    }

    #[test]
    fn extra_usage_fallback() {
        let mut body: Value = serde_json::from_str(SAMPLE).unwrap();
        body.as_object_mut().unwrap().remove("spend");
        let x = parse_extra(&body).unwrap();
        assert_eq!((x.used, x.limit), (271.40, 500.0));
    }

    #[test]
    fn legacy_windows() {
        let body: Value = serde_json::from_str(
            r#"{"five_hour": {"utilization": 3.0, "resets_at": "2026-11-05T18:10:00+00:00"},
                "seven_day_opus": {"utilization": 40.0, "resets_at": null}}"#,
        )
        .unwrap();
        let l = parse_limits(&body);
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].short, "Opus");
    }

    #[test]
    fn token_only_from_exact_path() {
        let blob = r#"{"mcpOAuth": {"slack": {"accessToken": "WRONG"}},
                       "claudeAiOauth": {"accessToken": "right", "expiresAt": 1793988600000}}"#;
        assert_eq!(
            token_from_blob(blob),
            Some(("right".into(), Some(1_793_988_600)))
        );
        assert_eq!(
            token_from_blob(r#"{"mcpOAuth": {"x": {"accessToken": "WRONG"}}}"#),
            None
        );
    }
}
