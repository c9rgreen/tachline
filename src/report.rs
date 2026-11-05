//! `tachline usage`: everything the cache knows, in full.

use crate::config::Config;
use crate::status::{ModelTotals, Status, Totals};
use crate::util;

pub fn print(cfg: &Config, st: &Status) {
    let now = util::now();
    let l = &st.limits;

    let updated = l
        .fetched_at
        .map(|t| format!("   (updated {} ago)", util::spaced_duration(now - t)))
        .unwrap_or_default();
    println!("Limits{updated}");
    if let Some(e) = l.error_detail.as_deref().or(l.error.as_deref()) {
        println!("  ! {e}");
    }
    if !cfg.fetch.enabled {
        println!("  (fetching disabled in config)");
    } else if l.limits.is_empty() {
        println!("  (nothing fetched yet)");
    }
    for b in &l.limits {
        let mut line = format!("  {:<24}{:>6.1}%", b.label, b.percent);
        match b.resets_at {
            Some(r) if r > now => {
                line.push_str(&format!("   resets in {}", util::spaced_duration(r - now)))
            }
            Some(_) => line.push_str("   window over; awaiting refresh"),
            None => {}
        }
        if b.active {
            line.push_str("   · binding");
        }
        if let Some(sev) = b.severity.as_deref().filter(|s| *s != "normal") {
            line.push_str(&format!("   · {sev}"));
        }
        println!("{line}");
    }
    if let Some(x) = &l.extra {
        println!(
            "  {:<24}{} of {}{}",
            "Extra usage",
            util::amount(x.used, &x.currency, false),
            util::amount(x.limit, &x.currency, false),
            if x.reached { "   (limit reached)" } else { "" }
        );
    }
    if l.next_fetch_at > now {
        println!(
            "  next fetch in {}",
            util::spaced_duration(l.next_fetch_at - now)
        );
    }

    println!();
    match &st.spend {
        None => println!("Spend\n  (transcripts not scanned yet)"),
        Some(s) => {
            println!(
                "Spend at API list prices, not billed   (scanned {} ago)",
                util::spaced_duration(now - s.scanned_at)
            );
            if s.day == util::local_day(now) {
                block("Today", &s.today, &s.today_models);
            }
            block(&format!("Last {} days", s.days), &s.week, &s.week_models);
        }
    }
}

fn block(title: &str, t: &Totals, models: &[ModelTotals]) {
    println!(
        "  {:<24}{:>10}   {:>7} tokens   {} responses",
        title,
        format!("${:.2}", t.cost),
        util::tokens(t.tokens),
        t.messages
    );
    for m in models {
        println!(
            "    {:<22}{:>10}   {:>7} tokens{}",
            m.model.trim_start_matches("claude-"),
            format!("${:.2}", m.totals.cost),
            util::tokens(m.totals.tokens),
            if m.priced { "" } else { "   (unpriced)" }
        );
    }
}
