//! Spend from Claude Code's session transcripts under `~/.claude/projects`.
//!
//! Each assistant response records its token usage. Two things make naive
//! summing wrong:
//!
//! * A response with several content blocks (thinking, text, tool use) is
//!   written as several lines, each repeating the same `message.id`,
//!   `requestId` and usage. Summing every line counts it two or three times.
//! * Resumed and forked sessions copy earlier records into a new file.
//!
//! So every response is counted once, keyed on `message.id` + `requestId`.
//!
//! Scans are incremental: each file's byte offset is persisted and only bytes
//! appended since the last pass are read, stopping at the last complete line
//! (Claude Code is often mid-write, and a half-read record must be picked up
//! whole next time rather than skipped).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::pricing::{Pricing, Tokens};
use crate::status::{ModelTotals, SpendSummary, Totals};
use crate::util;

/// Bump to discard persisted state written by an incompatible version.
const STATE_VERSION: u32 = 1;
/// Days reported as "week", today included.
pub const WINDOW_DAYS: u64 = 7;
/// Days of buckets kept: the window plus one of slack.
const RETAIN_DAYS: u64 = WINDOW_DAYS + 1;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ScanState {
    version: u32,
    pricing_fp: u64,
    offsets: HashMap<String, u64>,
    /// Local day → model → counters.
    days: BTreeMap<String, HashMap<String, Counter>>,
    /// Dedupe key → epoch of the record, so old keys can be pruned.
    seen: HashMap<u64, i64>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
struct Counter {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cost: f64,
    messages: u64,
}

impl Counter {
    fn add(&mut self, o: &Counter) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cost += o.cost;
        self.messages += o.messages;
    }

    fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

// Only the fields used; serde skips the rest of each (large) record.
#[derive(Deserialize)]
struct Record {
    timestamp: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<CacheCreation>,
    speed: Option<String>,
}

#[derive(Deserialize)]
struct CacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

impl Usage {
    fn tokens(&self) -> Tokens {
        let (write_5m, write_1h) = match &self.cache_creation {
            Some(cc) => (
                cc.ephemeral_5m_input_tokens.unwrap_or(0),
                cc.ephemeral_1h_input_tokens.unwrap_or(0),
            ),
            // No TTL breakdown: price the lot as 5-minute writes.
            None => (self.cache_creation_input_tokens.unwrap_or(0), 0),
        };
        Tokens {
            input: self.input_tokens.unwrap_or(0),
            output: self.output_tokens.unwrap_or(0),
            cache_read: self.cache_read_input_tokens.unwrap_or(0),
            write_5m,
            write_1h,
            fast: self.speed.as_deref() == Some("fast"),
        }
    }
}

impl ScanState {
    fn path() -> PathBuf {
        util::cache_dir().join("scan-state.json")
    }

    pub fn load() -> Self {
        fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        util::write_atomic(&Self::path(), &bytes)
    }

    fn reset(&mut self, pricing_fp: u64) {
        *self = ScanState {
            version: STATE_VERSION,
            pricing_fp,
            ..Default::default()
        };
    }
}

/// Fold newly appended transcript bytes into `state` and summarise.
pub fn scan(state: &mut ScanState, pricing: &Pricing, now: i64) -> SpendSummary {
    scan_dir(state, pricing, now, &util::claude_dir().join("projects"))
}

fn scan_dir(state: &mut ScanState, pricing: &Pricing, now: i64, root: &Path) -> SpendSummary {
    // Costs are fixed when a record is counted, so new prices need a rebuild.
    let fp = pricing.fingerprint();
    if state.version != STATE_VERSION || state.pricing_fp != fp {
        state.reset(fp);
    }

    let cutoff_day = util::local_day_back(now, RETAIN_DAYS);
    // Files untouched since before the retained window can hold nothing in it.
    let cutoff_mtime = now - (RETAIN_DAYS as i64 + 1) * 86400;
    let mut files = Vec::new();
    collect(root, cutoff_mtime, &mut files);

    // A file shorter than its offset was truncated or replaced. Buckets only
    // accumulate, so re-reading that one file would double-count it; the
    // only safe response is a full rebuild. Rare, and just one full pass.
    if files
        .iter()
        .any(|(p, size)| state.offsets.get(p).is_some_and(|&off| *size < off))
    {
        state.reset(fp);
    }

    // Forget offsets for files gone or aged out. If an aged-out file is later
    // appended to, re-reading it from the start is harmless: its old records
    // fall before the cutoff day and are skipped.
    let listed: HashSet<&String> = files.iter().map(|(p, _)| p).collect();
    state.offsets.retain(|p, _| listed.contains(p));

    for (path, size) in &files {
        let off = state.offsets.get(path).copied().unwrap_or(0);
        if *size > off
            && let Some(new_off) = scan_file(state, path, off, &cutoff_day, pricing)
        {
            state.offsets.insert(path.clone(), new_off);
        }
    }

    state
        .days
        .retain(|day, _| day.as_str() >= cutoff_day.as_str());
    let keep_after = now - (RETAIN_DAYS as i64 + 1) * 86400;
    state.seen.retain(|_, t| *t >= keep_after);

    summarize(state, pricing, now)
}

fn collect(dir: &Path, cutoff_mtime: i64, out: &mut Vec<(String, u64)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            collect(&path, cutoff_mtime, out);
        } else if ft.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            let Ok(meta) = entry.metadata() else { continue };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if mtime >= cutoff_mtime {
                out.push((path.to_string_lossy().into_owned(), meta.len()));
            }
        }
    }
}

/// Read from `off` through the last complete line; the new offset, or None
/// when there is no complete line yet.
fn scan_file(
    state: &mut ScanState,
    path: &str,
    off: u64,
    cutoff_day: &str,
    pricing: &Pricing,
) -> Option<u64> {
    let mut f = File::open(path).ok()?;
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let end = buf.iter().rposition(|&b| b == b'\n')? + 1;

    for line in buf[..end].split(|&b| b == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        // Most lines carry no usage; skip them before paying for a parse.
        if !line.contains("\"usage\"") {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<Record>(line) {
            count(state, rec, cutoff_day, pricing);
        }
    }
    Some(off + end as u64)
}

fn count(state: &mut ScanState, rec: Record, cutoff_day: &str, pricing: &Pricing) {
    let Some(msg) = rec.message else { return };
    let (Some(model), Some(usage)) = (msg.model, msg.usage) else {
        return;
    };
    // "<synthetic>" placeholders carry no real usage.
    if model.starts_with('<') {
        return;
    }
    let Some(ts) = rec.timestamp.as_deref().and_then(util::parse_iso) else {
        return;
    };
    let day = util::local_day(ts);
    if day.as_str() < cutoff_day {
        return;
    }
    if let Some(id) = msg.id.as_deref() {
        let key = util::fnv64(&[id, rec.request_id.as_deref().unwrap_or("")]);
        if state.seen.insert(key, ts).is_some() {
            return;
        }
    }

    let t = usage.tokens();
    let c = state
        .days
        .entry(day)
        .or_default()
        .entry(model.clone())
        .or_default();
    c.input += t.input;
    c.output += t.output;
    c.cache_read += t.cache_read;
    c.cache_write += t.write_5m + t.write_1h;
    c.cost += pricing.cost(&model, &t).unwrap_or(0.0);
    c.messages += 1;
}

fn summarize(state: &ScanState, pricing: &Pricing, now: i64) -> SpendSummary {
    let today = util::local_day(now);
    let mut today_m: BTreeMap<&str, Counter> = BTreeMap::new();
    let mut week_m: BTreeMap<&str, Counter> = BTreeMap::new();
    for back in 0..WINDOW_DAYS {
        let day = util::local_day_back(now, back);
        let Some(models) = state.days.get(&day) else {
            continue;
        };
        for (model, c) in models {
            week_m.entry(model).or_default().add(c);
            if day == today {
                today_m.entry(model).or_default().add(c);
            }
        }
    }

    let totals = |m: &BTreeMap<&str, Counter>| -> (Totals, Vec<ModelTotals>) {
        let mut all = Counter::default();
        let mut rows: Vec<ModelTotals> = m
            .iter()
            .map(|(model, c)| {
                all.add(c);
                ModelTotals {
                    model: model.to_string(),
                    priced: pricing.lookup(model).is_some(),
                    totals: Totals {
                        cost: c.cost,
                        tokens: c.tokens(),
                        messages: c.messages,
                    },
                }
            })
            .collect();
        rows.sort_by(|a, b| b.totals.cost.total_cmp(&a.totals.cost));
        (
            Totals {
                cost: all.cost,
                tokens: all.tokens(),
                messages: all.messages,
            },
            rows,
        )
    };
    let (today_t, today_models) = totals(&today_m);
    let (week_t, week_models) = totals(&week_m);

    SpendSummary {
        scanned_at: now,
        day: today,
        days: WINDOW_DAYS as u32,
        today: today_t,
        week: week_t,
        today_models,
        week_models,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use std::io::Write;

    fn line(id: &str, req: &str, ts: &str, out: u64, block: &str) -> String {
        format!(
            r#"{{"type":"assistant","requestId":"{req}","timestamp":"{ts}","message":{{"id":"{id}","model":"claude-opus-5-5","content":[{{"type":"{block}"}}],"usage":{{"input_tokens":0,"output_tokens":{out},"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
        ) + "\n"
    }

    #[test]
    fn dedupes_split_messages_and_resumes_mid_line() {
        let dir = std::env::temp_dir().join(format!("cs-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("proj")).unwrap();
        let file = dir.join("proj/s.jsonl");
        let now = util::now();
        let ts = chrono::DateTime::from_timestamp(now - 60, 0)
            .unwrap()
            .to_rfc3339();
        let pricing = config::defaults().pricing();

        // One response split across two lines, then a second response.
        let mut f = File::create(&file).unwrap();
        f.write_all(line("m1", "r1", &ts, 1_000_000, "thinking").as_bytes())
            .unwrap();
        f.write_all(line("m1", "r1", &ts, 1_000_000, "tool_use").as_bytes())
            .unwrap();
        // Half-written third line: must not be consumed yet.
        let third = line("m2", "r2", &ts, 500_000, "text");
        f.write_all(&third.as_bytes()[..40]).unwrap();
        drop(f);

        let mut st = ScanState::default();
        let s = scan_dir(&mut st, &pricing, now, &dir);
        assert_eq!(s.today.messages, 1);
        assert_eq!(s.today.tokens, 1_000_000);
        assert!((s.today.cost - 20.0).abs() < 1e-9);

        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(&third.as_bytes()[40..]).unwrap();
        drop(f);
        let s = scan_dir(&mut st, &pricing, now, &dir);
        assert_eq!(s.today.messages, 2);
        assert_eq!(s.week.tokens, 1_500_000);

        // A copy of the same records in another file (a resumed session).
        fs::copy(&file, dir.join("proj/copy.jsonl")).unwrap();
        let s = scan_dir(&mut st, &pricing, now, &dir);
        assert_eq!(s.today.messages, 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
