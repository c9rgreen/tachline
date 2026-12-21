//! tachline: a single-binary status line for Claude Code.
//!
//! Run with no arguments, it reads Claude Code's session JSON on stdin and
//! prints one line. Usage numbers Claude Code doesn't pass along (scoped
//! weekly caps, extra usage, transcript spend) come from a cache that a
//! detached copy of this binary refreshes in the background.

mod config;
#[cfg(feature = "explore")]
mod explore;
mod git;
mod install;
mod limits;
mod powerline;
mod pricing;
mod refresh;
mod render;
mod report;
mod scan;
mod status;
#[cfg(any(test, feature = "explore"))]
mod term;
mod util;

use std::io::{IsTerminal, Read, Write};

const HELP: &str = "\
tachline — a status line for Claude Code

USAGE
  tachline                 render from session JSON on stdin
      --powerline          draw fields as colored powerline segments
      --pill               draw fields as colored rounded pills
      --capsule            the same pills, joined into one per side
  tachline usage           print every cached usage number in full
      --refresh            fetch limits and rescan transcripts first
      --raw                print the last raw usage-endpoint response
      --json               print the cache as JSON
  tachline refresh         fetch limits and rescan transcripts now
  tachline config          check your config and print the defaults
  tachline explore         try every option in a terminal UI, with live
                           previews (needs a build with `--features explore`)
  tachline install         set Claude Code's statusLine to this binary
      --powerline          use the powerline style
      --pill               use the pill style
      --capsule            use the capsule style
      --force              replace a statusLine that isn't tachline's
      --dry-run            show the change without writing it
  tachline uninstall       remove tachline's statusLine
  tachline --version

SETUP
  `tachline install` writes this to ~/.claude/settings.json:
    \"statusLine\": { \"type\": \"command\",
                    \"command\": \"~/.local/bin/tachline --powerline\" }

FILES
  ~/.config/tachline.toml  config ($TACHLINE_CONFIG)
  ~/.cache/tachline/       cache and refresh lock
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None => {
            render_main(render::Style::Plain);
            0
        }
        Some("--powerline") if args.len() == 1 => {
            render_main(render::Style::Powerline);
            0
        }
        Some("--pill") if args.len() == 1 => {
            render_main(render::Style::Pill);
            0
        }
        Some("--capsule") if args.len() == 1 => {
            render_main(render::Style::Capsule);
            0
        }
        Some("usage") => usage_main(&args[1..]),
        Some("refresh") => refresh_main(&args[1..]),
        Some("config") => config_main(),
        Some("explore") => explore_main(),
        Some("install") => install::install_main(&args[1..]),
        Some("uninstall") => install::uninstall_main(&args[1..]),
        Some("-h" | "--help" | "help") => {
            print!("{HELP}");
            0
        }
        Some("-V" | "--version") => {
            println!("tachline {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some(other) => {
            eprintln!("tachline: unknown command {other:?}\n\n{HELP}");
            2
        }
    };
    std::process::exit(code);
}

/// Unusable input prints nothing rather than an error: a broken status line
/// shouldn't put a message, let alone a panic, in Claude Code's UI.
fn render_main(style: render::Style) {
    if std::io::stdin().is_terminal() {
        print!("{HELP}");
        return;
    }
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::panic::catch_unwind(|| {
        let mut buf = String::new();
        if std::io::stdin().read_to_string(&mut buf).is_err() {
            return;
        }
        let Ok(input) = serde_json::from_str::<serde_json::Value>(&buf) else {
            return;
        };
        if !input.is_object() {
            return;
        }
        let (cfg, _) = config::load();
        let st = status::Status::load();
        let mut out = std::io::stdout();
        let _ = out.write_all(render::render(&input, &cfg, &st, style).as_bytes());
        let _ = out.flush();
        refresh::spawn_if_due(&cfg, &st);
    });
}

fn load_config_or_warn() -> config::Config {
    let (cfg, err) = config::load();
    if let Some(e) = err {
        eprintln!("config error, using defaults: {e}");
    }
    cfg
}

fn usage_main(args: &[String]) -> i32 {
    let cfg = load_config_or_warn();
    for a in args {
        match a.as_str() {
            "--refresh" => {
                if let Err(e) = refresh::run(&cfg, true, false) {
                    eprintln!("refresh failed: {e}");
                }
            }
            "--raw" => {
                return match std::fs::read_to_string(util::cache_dir().join("usage-raw.json")) {
                    Ok(s) => {
                        println!("{s}");
                        0
                    }
                    Err(_) => {
                        eprintln!("nothing fetched yet");
                        1
                    }
                };
            }
            "--json" => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&status::Status::load()).unwrap_or_default()
                );
                return 0;
            }
            other => {
                eprintln!("usage: unknown option {other:?}");
                return 2;
            }
        }
    }
    report::print(&cfg, &status::Status::load());
    0
}

fn refresh_main(args: &[String]) -> i32 {
    let background = args.iter().any(|a| a == "--background");
    let cfg = if background {
        config::load().0
    } else {
        load_config_or_warn()
    };
    match refresh::run(&cfg, !background, background) {
        Ok(o) if !background => {
            match o.fetched {
                Some(Ok(n)) => println!("limits: fetched {n} buckets"),
                Some(Err(e)) => println!("limits: {e}"),
                None => println!("limits: fetching disabled"),
            }
            if o.scanned {
                println!("spend: transcripts scanned");
            }
            0
        }
        Ok(_) => 0,
        Err(e) => {
            eprintln!("refresh failed: {e}");
            1
        }
    }
}

#[cfg(feature = "explore")]
fn explore_main() -> i32 {
    match explore::run() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("explore: {e}");
            1
        }
    }
}

#[cfg(not(feature = "explore"))]
fn explore_main() -> i32 {
    eprintln!(
        "tachline: this build has no explorer. Build one with\n  \
         cargo install --git https://github.com/c9rgreen/tachline --features explore"
    );
    2
}

fn config_main() -> i32 {
    let path = util::config_file();
    let (cfg, err) = config::load();
    match (&err, path.exists()) {
        (Some(e), _) => println!("# {}: ERROR, using defaults\n#   {e}", path.display()),
        (None, true) => println!("# {}: ok", path.display()),
        (None, false) => println!("# {}: not found, using defaults", path.display()),
    }
    for w in config::lint(&cfg) {
        println!("# warning: {w}");
    }
    println!("#\n# Defaults follow; copy only what you want to change.\n");
    print!("{}", config::DEFAULT_TOML);
    if err.is_some() { 1 } else { 0 }
}
