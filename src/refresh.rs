//! Background refresh: polls the usage endpoint and scans transcripts.
//!
//! The render path never does either; it only reads `status.json`. When that
//! is due for a refresh, render starts `tachline refresh
//! --background` detached and exits. The refresher holds an exclusive lock on
//! `refresh.lock` for its whole run, so overlapping status-line updates can't
//! start a second one, and a background run that finds the lock taken quits.

use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use crate::config::Config;
use crate::limits;
use crate::scan::{self, ScanState};
use crate::status::Status;
use crate::util;

fn limits_due(cfg: &Config, st: &Status, now: i64) -> bool {
    cfg.fetch.enabled && now >= st.limits.next_fetch_at
}

fn spend_due(cfg: &Config, st: &Status, now: i64) -> bool {
    cfg.fetch.enabled
        && match &st.spend {
            None => true,
            Some(s) => {
                now - s.scanned_at >= cfg.fetch.scan_interval || s.day != util::local_day(now)
            }
        }
}

fn open_lock() -> Option<File> {
    let dir = util::cache_dir();
    fs::create_dir_all(&dir).ok()?;
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("refresh.lock"))
        .ok()
}

/// Start a detached refresher if anything is due and none is running.
pub fn spawn_if_due(cfg: &Config, st: &Status) {
    let now = util::now();
    if !limits_due(cfg, st, now) && !spend_due(cfg, st, now) {
        return;
    }
    let Some(lock) = open_lock() else { return };
    if lock.try_lock().is_err() {
        return; // a refresh is already running
    }
    drop(lock);
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    // Its own process group, and no inherited stdio, so Claude Code neither
    // waits on it nor kills it along with the status-line command.
    let _ = Command::new(exe)
        .args(["refresh", "--background"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}

/// What a refresh did, for the foreground command to report.
pub struct Outcome {
    pub fetched: Option<Result<usize, String>>,
    pub scanned: bool,
}

/// `force` ignores the schedule (an explicit "refresh now"); `background`
/// quits instead of waiting when another refresh holds the lock.
pub fn run(cfg: &Config, force: bool, background: bool) -> Result<Outcome, String> {
    let lock = open_lock().ok_or("cannot open refresh lock")?;
    if background {
        if lock.try_lock().is_err() {
            return Ok(Outcome {
                fetched: None,
                scanned: false,
            });
        }
    } else {
        lock.lock().map_err(|e| format!("refresh lock: {e}"))?;
    }

    let now = util::now();
    let mut st = Status::load();
    let mut out = Outcome {
        fetched: None,
        scanned: false,
    };

    if cfg.fetch.enabled && (force || limits_due(cfg, &st, now)) {
        let l = &mut st.limits;
        l.attempted_at = Some(now);
        match limits::fetch(cfg, now) {
            Ok(f) => {
                let _ =
                    util::write_atomic(&util::cache_dir().join("usage-raw.json"), f.raw.as_bytes());
                l.next_fetch_at = now + cfg.fetch.limits_interval;
                if f.limits.is_empty() {
                    // Keep the old numbers; usage-raw.json shows the new shape.
                    l.error = Some("unknown shape".into());
                    l.error_detail = Some(
                        "usage response had no recognizable limits; see usage-raw.json".into(),
                    );
                    out.fetched = Some(Err(l.error_detail.clone().unwrap_or_default()));
                } else {
                    out.fetched = Some(Ok(f.limits.len()));
                    l.limits = f.limits;
                    l.extra = f.extra;
                    l.fetched_at = Some(now);
                    l.error = None;
                    l.error_detail = None;
                }
            }
            Err(e) => {
                // Old numbers stay, and fetched_at doesn't move: a failure
                // must not make stale limits look fresh.
                l.error = Some(e.short());
                l.error_detail = Some(e.detail());
                l.next_fetch_at = now + e.backoff(cfg);
                out.fetched = Some(Err(e.detail()));
            }
        }
        st.save().map_err(|e| format!("saving status: {e}"))?;
    }

    if cfg.fetch.enabled && (force || spend_due(cfg, &st, now)) {
        let pricing = cfg.pricing();
        let mut state = ScanState::load();
        let summary = scan::scan(&mut state, &pricing, util::now());
        state
            .save()
            .map_err(|e| format!("saving scan state: {e}"))?;
        st.spend = Some(summary);
        st.save().map_err(|e| format!("saving status: {e}"))?;
        out.scanned = true;
    }
    Ok(out)
}
