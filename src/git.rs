//! Branch and dirty state from a single `git status --porcelain=v2 --branch`.

use std::process::{Command, Stdio};

/// Branch name (or short commit when detached) and whether the tree has
/// changes, including untracked files. None outside a repository.
pub fn info(cwd: &str) -> Option<(String, bool)> {
    let out = Command::new("git")
        .args([
            "-C",
            cwd,
            // Don't take index.lock: a status line must never make a
            // concurrent `git commit` fail.
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=normal",
            "--ignore-submodules",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse(&String::from_utf8_lossy(&out.stdout))
}

fn parse(text: &str) -> Option<(String, bool)> {
    let (mut head, mut oid, mut dirty) = (None, None, false);
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("# branch.head ") {
            head = Some(h);
        } else if let Some(o) = line.strip_prefix("# branch.oid ") {
            oid = Some(o);
        } else if !line.is_empty() && !line.starts_with('#') {
            dirty = true;
        }
    }
    let name = match head {
        Some("(detached)") | None => oid
            .filter(|o| *o != "(initial)")
            .map(|o| o.chars().take(7).collect())?,
        Some(h) => h.to_string(),
    };
    Some((name, dirty))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn branches() {
        assert_eq!(
            parse("# branch.oid abc\n# branch.head main\n"),
            Some(("main".into(), false))
        );
        assert_eq!(
            parse("# branch.oid (initial)\n# branch.head main\n? new.txt\n"),
            Some(("main".into(), true))
        );
        assert_eq!(
            parse("# branch.oid 0123456789abcdef\n# branch.head (detached)\n"),
            Some(("0123456".into(), false))
        );
    }
}
