//! Notional API-list-price costing of transcript token usage.
//!
//! On a subscription nothing here is billed; it is a volume proxy and a
//! "what would that have cost" number.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::util;

const CACHE_READ_RATE: f64 = 0.1;
const CACHE_WRITE_5M_RATE: f64 = 1.25;
const CACHE_WRITE_1H_RATE: f64 = 2.0;

/// US dollars per million tokens.
#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    /// Explicit cache-read rate; defaults to 0.1 × input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    /// Multiplier applied to fast-mode requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<f64>,
    /// Higher rates once a request's prompt passes a size threshold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_context: Option<LongContext>,
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LongContext {
    pub threshold: u64,
    pub input: f64,
    pub output: f64,
}

/// Token counts for one API response.
#[derive(Default, Clone, Copy, Debug)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub write_5m: u64,
    pub write_1h: u64,
    pub fast: bool,
}

pub struct Pricing {
    table: BTreeMap<String, Price>,
}

impl Pricing {
    pub fn new(table: BTreeMap<String, Price>) -> Self {
        Self { table }
    }

    /// Longest listed prefix of the model ID, so `claude-opus-5-5` beats
    /// `claude-opus-5` and dated IDs resolve to their family.
    pub fn lookup(&self, model: &str) -> Option<&Price> {
        self.table
            .iter()
            .filter(|(id, _)| model.starts_with(id.as_str()))
            .max_by_key(|(id, _)| id.len())
            .map(|(_, p)| p)
    }

    pub fn cost(&self, model: &str, t: &Tokens) -> Option<f64> {
        let p = self.lookup(model)?;
        let prompt = t.input + t.cache_read + t.write_5m + t.write_1h;
        let (input, output, cache_read) = match &p.long_context {
            Some(lc) if prompt > lc.threshold => (lc.input, lc.output, lc.input * CACHE_READ_RATE),
            _ => (
                p.input,
                p.output,
                p.cache_read.unwrap_or(p.input * CACHE_READ_RATE),
            ),
        };
        let mult = if t.fast { p.fast.unwrap_or(1.0) } else { 1.0 };
        let dollars = t.input as f64 * input
            + t.output as f64 * output
            + t.cache_read as f64 * cache_read
            + t.write_5m as f64 * input * CACHE_WRITE_5M_RATE
            + t.write_1h as f64 * input * CACHE_WRITE_1H_RATE;
        Some(mult * dollars / 1e6)
    }

    /// Changes whenever any price does. Costs are fixed at scan time, so the
    /// scanner rebuilds its totals when this moves.
    pub fn fingerprint(&self) -> u64 {
        util::fnv64(&[&serde_json::to_string(&self.table).unwrap_or_default()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn pricing() -> Pricing {
        config::defaults().pricing()
    }

    #[test]
    fn longest_prefix_wins() {
        let p = pricing();
        assert_eq!(p.lookup("claude-opus-5-5").unwrap().input, 4.0);
        assert_eq!(p.lookup("claude-opus-5").unwrap().input, 5.0);
        assert_eq!(p.lookup("claude-haiku-4-5-20251001").unwrap().input, 1.0);
        assert!(p.lookup("claude-unknown-9").is_none());
    }

    #[test]
    fn costs() {
        let p = pricing();
        let t = Tokens {
            input: 1_000_000,
            output: 1_000_000,
            ..Default::default()
        };
        assert!((p.cost("claude-opus-5-5", &t).unwrap() - 24.0).abs() < 1e-9);
        let fast = Tokens { fast: true, ..t };
        assert!((p.cost("claude-opus-5-5", &fast).unwrap() - 48.0).abs() < 1e-9);
        // Explicit cache-read rate, and the 1-hour cache-write multiplier.
        let c = Tokens {
            cache_read: 1_000_000,
            write_1h: 1_000_000,
            ..Default::default()
        };
        assert!((p.cost("claude-fable-5-1", &c).unwrap() - (0.25 + 20.0)).abs() < 1e-9);
    }

    #[test]
    fn long_context_tier() {
        let p = pricing();
        let short = Tokens {
            input: 50_000,
            output: 1_000_000,
            ..Default::default()
        };
        let long = Tokens {
            input: 200_000,
            output: 1_000_000,
            ..Default::default()
        };
        assert!((p.cost("claude-haiku-5-5", &short).unwrap() - (0.005 + 0.5)).abs() < 1e-9);
        assert!((p.cost("claude-haiku-5-5", &long).unwrap() - (0.1 + 2.5)).abs() < 1e-9);
    }
}
