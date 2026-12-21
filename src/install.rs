//! `tachline install` and `tachline uninstall`: point Claude Code's
//! `statusLine` setting at this binary, or take it away again.
//!
//! The settings file belongs to the user and to Claude Code, so the edit is
//! careful: key order and every other setting are kept, a `statusLine` that
//! isn't tachline's is replaced only with `--force`, the file as it was
//! before tachline first touched it is kept as `settings.json.before-tachline`,
//! and a symlinked `settings.json` (a dotfiles repo) is written
//! through rather than replaced.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::util;

const BIN: &str = "tachline";

pub fn install_main(args: &[String]) -> i32 {
    let mut style: Option<&str> = None;
    let mut force = false;
    let mut dry_run = false;
    for a in args {
        match a.as_str() {
            flag @ ("--powerline" | "--pill" | "--capsule") => {
                if style.is_some_and(|s| s != flag) {
                    eprintln!("install: pick one of --powerline, --pill and --capsule");
                    return 2;
                }
                style = Some(flag);
            }
            "--force" => force = true,
            "--dry-run" => dry_run = true,
            other => {
                eprintln!("install: unknown option {other:?}");
                return 2;
            }
        }
    }
    let Some(exe) = own_path() else {
        eprintln!("install: can't find this binary's path");
        return 1;
    };
    let mut command = shell_word(&tilde(&exe));
    if let Some(flag) = style {
        command.push(' ');
        command.push_str(flag);
    }

    let path = settings_path();
    let settings = match read_settings(&path) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("install: {e}");
            eprintln!("Add this to {} by hand:", show(&path));
            eprintln!("  {}", snippet(&command));
            return 1;
        }
    };
    let (settings, change) = match apply_install(settings, &command, force) {
        Ok(r) => r,
        Err(existing) => {
            eprintln!(
                "install: {} already has a statusLine that isn't tachline's:\n  {existing}\n\
                 Run `tachline install --force` to replace it (the old file is backed up).",
                show(&path)
            );
            return 1;
        }
    };
    if change == Change::None {
        println!("Already installed: {command}");
        return 0;
    }
    if dry_run {
        println!(
            "Would set statusLine in {}:\n  {}",
            show(&path),
            snippet(&command)
        );
        return 0;
    }
    // Back up only the file as it was before tachline's entry went in; edits
    // to tachline's own entry are undone by running install again, and must
    // not overwrite that copy.
    let keep = matches!(change, Change::Added | Change::Replaced);
    match write_settings(&path, &settings, keep) {
        Ok(backup) => {
            let verb = if change == Change::Added {
                "Set"
            } else {
                "Updated"
            };
            println!(
                "{verb} statusLine in {}:\n  {}",
                show(&path),
                snippet(&command)
            );
            if let Some(b) = backup {
                println!("The previous file is at {}", show(&b));
            }
            println!("Start a new Claude Code session to see it.");
            if cfg!(target_os = "macos") {
                println!(
                    "macOS may ask once for Keychain access: tachline reads Claude Code's \
                     login token to fetch your usage limits."
                );
            }
            0
        }
        Err(e) => {
            eprintln!("install: can't write {}: {e}", show(&path));
            1
        }
    }
}

pub fn uninstall_main(args: &[String]) -> i32 {
    if let Some(a) = args.first() {
        eprintln!("uninstall: unknown option {a:?}");
        return 2;
    }
    let path = settings_path();
    let settings = match read_settings(&path) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("uninstall: {e}");
            return 1;
        }
    };
    match apply_uninstall(settings) {
        Uninstall::Absent => println!("No statusLine in {}; nothing to remove.", show(&path)),
        Uninstall::Foreign(cmd) => {
            eprintln!(
                "uninstall: the statusLine in {} isn't tachline's:\n  {cmd}\nLeft it alone.",
                show(&path)
            );
            return 1;
        }
        Uninstall::Removed(settings) => match write_settings(&path, &settings, false) {
            Ok(_) => {
                println!("Removed statusLine from {}.", show(&path));
                let b = backup_path(&path);
                if let Ok(Some(old)) = read_settings(&b).map(|m| m.get("statusLine").map(describe))
                {
                    println!(
                        "Your status line from before tachline was:\n  {old}\n\
                         The whole file from then is at {}",
                        show(&b)
                    );
                }
            }
            Err(e) => {
                eprintln!("uninstall: can't write {}: {e}", show(&path));
                return 1;
            }
        },
    }
    let exe = own_path().map(|p| show(&p)).unwrap_or_else(|| BIN.into());
    println!(
        "To remove tachline itself, delete {exe} and {}.",
        show(&util::cache_dir())
    );
    0
}

// ── the settings edit, kept pure for testing ──────────────────────────────

#[derive(Debug, PartialEq)]
enum Change {
    None,
    Added,
    /// tachline's own entry, pointed somewhere new.
    Updated,
    /// Another status line, replaced with `--force`.
    Replaced,
}

/// Point `statusLine` at `command`. A tachline entry keeps its other keys
/// (padding, refreshInterval); any other entry is an `Err` carrying its
/// command, unless `force`.
fn apply_install(
    mut settings: Map<String, Value>,
    command: &str,
    force: bool,
) -> Result<(Map<String, Value>, Change), String> {
    let change = match settings.get_mut("statusLine") {
        Some(Value::Object(sl)) if is_ours(sl) => {
            if sl.get("command").and_then(Value::as_str) == Some(command) {
                return Ok((settings, Change::None));
            }
            sl.insert("type".into(), "command".into());
            sl.insert("command".into(), command.into());
            Change::Updated
        }
        Some(other) if !force => return Err(describe(other)),
        Some(_) => {
            settings.insert("statusLine".into(), entry(command));
            Change::Replaced
        }
        None => {
            settings.insert("statusLine".into(), entry(command));
            Change::Added
        }
    };
    Ok((settings, change))
}

enum Uninstall {
    Absent,
    Foreign(String),
    Removed(Map<String, Value>),
}

fn apply_uninstall(mut settings: Map<String, Value>) -> Uninstall {
    match settings.get("statusLine") {
        None => Uninstall::Absent,
        Some(Value::Object(sl)) if is_ours(sl) => {
            settings.remove("statusLine");
            Uninstall::Removed(settings)
        }
        Some(other) => Uninstall::Foreign(describe(other)),
    }
}

fn entry(command: &str) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), "command".into());
    m.insert("command".into(), command.into());
    Value::Object(m)
}

/// Whether a `statusLine` runs tachline: the command's first word names a
/// file called `tachline`, wherever it lives.
fn is_ours(sl: &Map<String, Value>) -> bool {
    sl.get("command")
        .and_then(Value::as_str)
        .map(first_word)
        .is_some_and(|w| Path::new(&w).file_name().is_some_and(|f| f == BIN))
}

fn describe(v: &Value) -> String {
    v.get("command")
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| v.to_string())
}

/// The first shell word, with single or double quotes removed. Enough for
/// the commands people write here, not a shell parser.
fn first_word(cmd: &str) -> String {
    let cmd = cmd.trim_start();
    let mut out = String::new();
    let mut quote: Option<char> = None;
    for c in cmd.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => out.push(c),
            (None, '\'' | '"') => quote = Some(c),
            (None, c) if c.is_whitespace() => break,
            (None, c) => out.push(c),
        }
    }
    out
}

// ── paths ─────────────────────────────────────────────────────────────────

fn settings_path() -> PathBuf {
    util::claude_dir().join("settings.json")
}

/// The path to write into the setting. A copy reached through `PATH`, such
/// as Homebrew's `/opt/homebrew/bin/tachline`, is preferred over the path
/// the OS reports, which can be a versioned directory that an upgrade
/// deletes (`…/Cellar/tachline/0.1.0/bin/tachline`).
fn own_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let real = fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone());
    let on_path = std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(BIN))
            .find(|c| fs::canonicalize(c).is_ok_and(|r| r == real))
    });
    Some(on_path.unwrap_or(exe))
}

/// `~/…` for a path under the home directory: Claude Code runs the command
/// through a shell, and the setting then survives a synced dotfiles repo.
fn tilde(p: &Path) -> String {
    let home = util::home();
    match p.strip_prefix(&home) {
        Ok(rest) if home != Path::new("/") && is_plain(&rest.to_string_lossy()) => {
            format!("~/{}", rest.display())
        }
        _ => p.display().to_string(),
    }
}

/// The display form of a path, `~`-shortened.
fn show(p: &Path) -> String {
    let home = util::home();
    match p.strip_prefix(&home) {
        Ok(rest) if home != Path::new("/") => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

fn is_plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+@%:,=".contains(c))
}

/// A path as one shell word. A leading `~/` must stay unquoted to expand,
/// and `tilde` only produces one for a plain path.
fn shell_word(s: &str) -> String {
    if s.starts_with("~/") || is_plain(s) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn snippet(command: &str) -> String {
    format!(
        "\"statusLine\": {}",
        serde_json::to_string(&entry(command)).unwrap_or_default()
    )
}

// ── reading and writing ───────────────────────────────────────────────────

fn read_settings(path: &Path) -> Result<Map<String, Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(format!("can't read {}: {e}", show(path))),
    };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(&text) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(format!("{} isn't a JSON object", show(path))),
        Err(e) => Err(format!(
            "{} isn't valid JSON ({e}); left it unchanged",
            show(path)
        )),
    }
}

fn backup_path(settings: &Path) -> PathBuf {
    settings.with_file_name("settings.json.before-tachline")
}

/// Write the settings, returning where the old file was copied when
/// `backup` is set and there was one. A symlink is followed so its target
/// is rewritten, and the file keeps its mode.
fn write_settings(
    path: &Path,
    settings: &Map<String, Value>,
    backup: bool,
) -> io::Result<Option<PathBuf>> {
    let mut text = serde_json::to_string_pretty(settings)?;
    text.push('\n');
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let old = fs::metadata(&target).ok();

    let backup = if backup && old.is_some() {
        let b = backup_path(path);
        fs::copy(&target, &b)?;
        Some(b)
    } else {
        None
    };

    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = target.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, text)?;
    if let Some(m) = old {
        fs::set_permissions(&tmp, m.permissions())?;
    }
    fs::rename(&tmp, &target)?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    #[test]
    fn adds_to_empty_settings_and_keeps_key_order() {
        let s = map(json!({"zeta": 1, "alpha": {"b": 2, "a": 1}}));
        let (s, c) = apply_install(s, "~/.local/bin/tachline", false).unwrap();
        assert_eq!(c, Change::Added);
        let keys: Vec<_> = s.keys().cloned().collect();
        assert_eq!(keys, ["zeta", "alpha", "statusLine"]);
        assert_eq!(
            serde_json::to_string(&s["alpha"]).unwrap(),
            r#"{"b":2,"a":1}"#
        );
        assert_eq!(s["statusLine"]["command"], "~/.local/bin/tachline");
    }

    #[test]
    fn updates_own_entry_and_keeps_its_other_keys() {
        let s = map(json!({"statusLine": {
            "type": "command", "command": "/old/path/tachline", "padding": 1, "refreshInterval": 5}}));
        let (s, c) = apply_install(s, "~/.local/bin/tachline --powerline", false).unwrap();
        assert_eq!(c, Change::Updated);
        assert_eq!(
            s["statusLine"]["command"],
            "~/.local/bin/tachline --powerline"
        );
        assert_eq!(s["statusLine"]["padding"], 1);
        assert_eq!(s["statusLine"]["refreshInterval"], 5);
    }

    #[test]
    fn same_command_is_no_change() {
        let s = map(json!({"statusLine": {"type": "command", "command": "~/.local/bin/tachline"}}));
        let (_, c) = apply_install(s, "~/.local/bin/tachline", false).unwrap();
        assert_eq!(c, Change::None);
    }

    #[test]
    fn foreign_entry_needs_force() {
        let s = map(
            json!({"statusLine": {"type": "command", "command": "~/.claude/statusline.sh", "padding": 2}}),
        );
        assert_eq!(
            apply_install(s.clone(), "tachline", false).unwrap_err(),
            "~/.claude/statusline.sh"
        );
        let (s, c) = apply_install(s, "tachline", true).unwrap();
        assert_eq!(c, Change::Replaced);
        assert_eq!(
            s["statusLine"],
            json!({"type": "command", "command": "tachline"})
        );
    }

    #[test]
    fn uninstall_only_removes_own_entry() {
        let ours = map(
            json!({"a": 1, "statusLine": {"type": "command", "command": "'/My Tools/tachline' --powerline"}}),
        );
        assert!(
            matches!(apply_uninstall(ours), Uninstall::Removed(m) if !m.contains_key("statusLine"))
        );
        let theirs =
            map(json!({"statusLine": {"type": "command", "command": "npx -y ccstatusline"}}));
        assert!(matches!(apply_uninstall(theirs), Uninstall::Foreign(_)));
        assert!(matches!(apply_uninstall(Map::new()), Uninstall::Absent));
    }

    #[test]
    fn recognizes_tachline_by_file_name_only() {
        let ours = |c: &str| is_ours(&map(json!({"command": c})));
        assert!(ours("tachline"));
        assert!(ours("~/.cargo/bin/tachline --powerline"));
        assert!(ours("\"/Users/x/My Tools/tachline\""));
        assert!(!ours("~/.claude/statusline.sh tachline"));
        assert!(!ours("/usr/bin/tachline-fork"));
    }

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_word("~/.local/bin/tachline"), "~/.local/bin/tachline");
        assert_eq!(
            shell_word("/opt/homebrew/bin/tachline"),
            "/opt/homebrew/bin/tachline"
        );
        assert_eq!(
            shell_word("/Users/x/My Tools/tachline"),
            "'/Users/x/My Tools/tachline'"
        );
        assert_eq!(shell_word("/tmp/it's/tachline"), r"'/tmp/it'\''s/tachline'");
    }
}
