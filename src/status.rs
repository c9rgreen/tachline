//! The small cache the render path reads: limits from the usage endpoint and
//! a summary of transcript spend. Only the refresher writes it (under the
//! refresh lock); every render reads it.

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::util;

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Status {
    pub limits: LimitsState,
    pub spend: Option<SpendSummary>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct LimitsState {
    /// Last fetch that produced usable limits.
    pub fetched_at: Option<i64>,
    pub attempted_at: Option<i64>,
    /// Earliest time the refresher may hit the endpoint again.
    pub next_fetch_at: i64,
    /// Short reason the last attempt failed, for the status line.
    pub error: Option<String>,
    /// The long form, for `tachline usage`.
    pub error_detail: Option<String>,
    pub limits: Vec<Limit>,
    pub extra: Option<Extra>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Limit {
    /// The server's meter kind: `session`, `weekly_all`, `weekly_scoped`, …
    pub kind: String,
    /// Long label, e.g. `Weekly (Fable)`.
    pub label: String,
    /// Status-line label, e.g. `Fable`.
    pub short: String,
    pub percent: f64,
    pub resets_at: Option<i64>,
    pub severity: Option<String>,
    /// The server marks the window(s) currently binding.
    pub active: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Extra {
    pub used: f64,
    pub limit: f64,
    pub currency: String,
    pub reached: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct SpendSummary {
    pub scanned_at: i64,
    /// Local day the summary was computed on; `today` is only valid then.
    pub day: String,
    pub days: u32,
    pub today: Totals,
    pub week: Totals,
    pub today_models: Vec<ModelTotals>,
    pub week_models: Vec<ModelTotals>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Totals {
    pub cost: f64,
    pub tokens: u64,
    pub messages: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ModelTotals {
    pub model: String,
    pub priced: bool,
    #[serde(flatten)]
    pub totals: Totals,
}

impl Status {
    pub fn path() -> PathBuf {
        util::cache_dir().join("status.json")
    }

    /// Missing or unreadable state is just an empty cache.
    pub fn load() -> Self {
        fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        util::write_atomic(&Self::path(), &bytes)
    }
}
