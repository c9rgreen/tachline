# tachline

A single-binary status line for [Claude Code](https://claude.com/claude-code),
in the spirit of [starship](https://starship.rs): one fast executable, a
modular line, and an optional TOML config.

The name: a tachometer shows how hard an engine is running and how close it
is to the redline. tachline does the same for your Claude usage limits.

```
Opus 5.5 · myapp/src ·  main ● · $3.43 · ctx 38%      5h 6% 2h1m · 7d 53% 4h51m · Fable 85%! · today $8.75 · week $375
```

Session information sits on the left and every usage number sits on the right:

- the 5-hour and 7-day limits, with reset times
- each model-scoped weekly cap (such as Fable)
- extra-usage credit
- today's and the last week's token spend at API list prices

By default there are no colours and no escape sequences. `--powerline`
draws coloured segments instead (see [Powerline](#powerline)). In both
styles, warnings are text markers: `●` means the tree is dirty, `!` is a
warning, `!!` is critical, and `~` means a number is stale.

## Why a separate fetcher

Claude Code passes status-line commands only the 5-hour and 7-day windows.
Everything else needs one of two other sources:

- **Limits** come from `GET https://api.anthropic.com/api/oauth/usage`, the
  endpoint Claude Code itself polls. This adds model-scoped caps, the
  server's severities, the binding flag, and extra-usage credit. The endpoint
  is undocumented and rate-limits aggressively.
- **Spend** comes from Claude Code's transcripts under `~/.claude/projects`.

The status line must stay fast, so the render path never touches either one.
It reads a small cache (`~/.cache/tachline/status.json`). When the
cache is due, render starts `tachline refresh --background` as a
detached process and exits. That process holds a file lock, so overlapping
status-line updates never start a second one. It then does two things:

- It polls the endpoint every 5 minutes. After a 429 it waits for
  `Retry-After` or 5 minutes, whichever is longer.
- It rescans transcripts every minute, reading only the bytes appended since
  the last pass.

When Claude Code's own JSON has the 5-hour or 7-day numbers, render uses them,
because they come from the latest response's headers and are fresher than any
poll.

### Spend is counted once per response

Claude Code writes one transcript line per content block. A response with
thinking, text and a tool call becomes three lines, and each repeats the
same `message.id`, `requestId` and usage. Resumed sessions also copy earlier
records into new files. Summing every line overcounts by about 2–3×. This tool
counts each `message.id` + `requestId` once.

The dollar figures are notional. On a subscription you are not billed per
token; this is what the same tokens would cost at list prices:

- Cache reads use each model's listed rate, or 0.1× input when none is listed.
- Cache writes cost 1.25× input with the 5-minute TTL and 2× with the 1-hour TTL.
- Fast mode and long-context tiers are priced where the table defines them.

Models with no price are counted in the token totals and marked `(unpriced)`
in `tachline usage`.

## Install

```sh
curl -fsSL https://github.com/c9rgreen/tachline/releases/latest/download/install.sh | sh
```

This puts the binary for your machine in `~/.local/bin`, next to `claude`,
after checking its SHA-256. It then runs `tachline install`, which points
Claude Code's status line at it. Start a new Claude Code session to see it.

For coloured segments, pass `--powerline` to the script:

```sh
curl -fsSL https://github.com/c9rgreen/tachline/releases/latest/download/install.sh | sh -s -- --powerline
```

The script also takes `--force`, `--bin-dir DIR`, `--version X.Y.Z`, and
`--no-settings` to install the binary without touching your settings.

Builds exist for macOS and Linux, each on arm64 and x86_64. Windows isn't
supported yet.

### Other ways to install

Each of these installs only the binary. Run `tachline install` afterwards.

| With | Command |
|---|---|
| Homebrew | `brew install c9rgreen/tap/tachline` |
| cargo-binstall | `cargo binstall tachline` |
| Cargo, from source | `cargo install --locked tachline` |

### What `tachline install` changes

It sets one entry in `~/.claude/settings.json` (under `$CLAUDE_CONFIG_DIR`
if you set it):

```json
"statusLine": { "type": "command", "command": "~/.local/bin/tachline" }
```

- `--powerline` adds the flag to the command.
- `--dry-run` shows the change without writing it.
- Every other setting stays as it was, in the same order. A symlinked
  `settings.json` is written through, not replaced.
- If you already have a status line that isn't tachline's, it stops and
  changes nothing. With `--force` it replaces it, and first saves the
  whole file as `settings.json.before-tachline`.
- Running it again updates tachline's own entry, such as after a move or
  with a new flag, and keeps any `padding` or `refreshInterval` you added.

`tachline uninstall` removes the entry. If you replaced a status line, it
shows what that one was.

The binary needs `git` on `PATH` for the branch field. On macOS it reads the
OAuth token with `/usr/bin/security`, and the first read may raise a Keychain
prompt.

## Commands

| Command | What it does |
|---|---|
| `tachline` | Render from session JSON on stdin (what Claude Code runs) |
| `tachline --powerline` | The same, drawn as coloured powerline segments |
| `tachline usage` | Every cached number in full: all limits, extra usage, per-model spend |
| `tachline usage --refresh` | The same, after fetching and rescanning now |
| `tachline usage --raw` | The last raw endpoint response, for when its shape changes |
| `tachline refresh` | Fetch limits and rescan transcripts now |
| `tachline config` | Check your config file and print the commented defaults |
| `tachline install` | Point Claude Code's status line at this binary; see [Install](#what-tachline-install-changes) |
| `tachline uninstall` | Remove tachline's status line from Claude Code's settings |

## Fields

| Field | Example | Notes |
|---|---|---|
| `model` | `Opus 5.5 FAST [N]` | `FAST` in fast mode, `[N]`/`[V]` for vim modes other than insert |
| `directory` | `myapp/src` | Relative to the project root, else `~`-shortened |
| `git` | ` main ●` | Short commit when detached; `●` for changes, untracked files included |
| `cost` | `$3.43` | This session, as Claude Code reports it |
| `context` | `ctx 38%` | Context window used; `!` past the warning threshold |
| `effort` | `medium` | Only when not `high` |
| `output_style` | `explanatory` | Only when not `default` |
| `lines` | `+120 −8` | Off by default |
| `duration` | `1h12m` | Off by default |
| `session` | `5h 6% 2h1m` | Percent used, time to reset |
| `weekly` | `7d 53% 4h51m` | Percent used, time to reset |
| `weekly_scoped` | `Fable 85%!` | One per model-scoped cap; the reset is shown only if it differs from the weekly one |
| `today` | `today $8.75` | Today's tokens at list price |
| `week` | `week $375` | Last 7 calendar days at list price |
| `extra_usage` | `extra $12.50/$150` | Only once a limit is set or credit is spent |
| `usage_error` | `usage: rate limited` | Only when the limits have gone stale |

The mark on a limit is the higher of two signals: the server's own
`severity` and the `warn`/`critical` thresholds. That is why Fable shows `!` at
85%: the server already calls it a warning.

## Powerline

`tachline --powerline` draws every field as a coloured segment
joined by arrow glyphs, like starship's powerline presets. The left side
points right and the right side points left. Two neighbours with exactly the
same background, such as `today` and `week`, get a thin divider instead of a
solid arrow, drawn in the terminal's background colour. Any other two are
split by a notched gap: the first segment's arrow points into a column of
terminal background, and the next segment is notched to fit, so a
background-coloured chevron runs between them. Many themes give their ANSI
colours almost the same brightness, so two segments that touch can be hard
to tell apart; with the gap, each edge only has to stand out from the
background. Set `gap = false` under `[powerline]` for plain arrows. A field marked `!` or `!!` takes the `warning` or `critical`
colours, so a limit near its cap stands out whatever its usual colour is.

To use it, run `tachline install --powerline`. To set it by hand, add the
flag to the command in `~/.claude/settings.json`:

```json
"command": "~/.local/bin/tachline --powerline"
```

You need a Powerline-patched font or a Nerd Font. The default colours are
the 16 ANSI colours, so they follow your terminal's colour theme and need no
256-colour or 24-bit support.

### Contrast

Every default pair keeps text at a WCAG contrast of 4.5:1 or more on both a
light and a dark theme, and every separator at 3:1, WCAG's bar for
graphics: thin dividers against their segment, and each arrow's edge
against the background or the gap. A test checks both. It renders every
field at every mark level next to every other, on both sides, and whole
lines. It applies the escape codes against real palettes, with reverse
video, and measures each character as drawn.
Add a palette to `src/term.rs` to hold the defaults to another theme.

That bar leaves few choices. Many themes give their ANSI colours about the
same brightness as the theme: mid-tones on light themes, pastels on dark
ones. Then black text fails on light themes and white text on dark ones,
and black and white segments each vanish into the background on one kind
of theme, taking their dividers with them. What passes on both:

- blue and magenta with text in the terminal's background colour
  (`fg = "background"`), which is light on a light theme and dark on a dark
  one
- a fill in the terminal's foreground colour (`bg = "foreground"`) with
  background-coloured text: the theme's own text and background colours,
  swapped. It is the one neutral that is dark on light themes and light on
  dark ones.

Bright black comes closest among the ANSI neutrals but misses (4.4:1 for
text on a light theme); red misses narrowly too, and cyan, green and yellow
miss on light themes. So fields alternate between the foreground colour and
blue, and magenta is kept for warnings and critical limits, which differ by
their `!` or `!!` mark. Both terminal colours are drawn with reverse video
where SGR has no code for them.

### Changing colours

```toml
[colors]
git = { bg = "yellow", fg = "black" }
weekly_scoped = { bg = "33", fg = "#ffffff" }
```

A colour is an ANSI name (`red`, `bright_red`), a 256-colour index, or
`#rrggbb` / `#rgb`, or `background` / `foreground` for the terminal's own
colours. Names and
indexes 0–15 are written as the basic ANSI codes; other indexes need a
256-colour terminal and hex needs 24-bit colour. `default` colours every
field that has no entry. Set `[powerline]` to change the glyph shapes, for
example rounded or slanted arrows, or rounded end caps.
`tachline config` lists them all.

Shedding fields in narrow terminals uses the visible width, so the padding
and arrows count. Each segment takes three more columns than in the plain
style, so fewer fields fit at a given width.

## Narrow terminals

When the line doesn't fit, fields drop by priority, lowest first. The defaults
keep the model, then the usage limits, then the branch, then the directory.
When the branch's turn comes, its name is first cut with `…`, down to
`git.min_length` columns, and only then dropped. Names longer than
`git.max_length` are always cut. Spend,
cost, effort and style go before any of those. Change the order with
`[priority]` in the config.

## Configuration

`~/.config/tachline.toml`, or the file named by
`$TACHLINE_CONFIG`. Every key is optional. Tables merge key by key,
so one override leaves everything else at its default:

```toml
right = ["session", "weekly", "weekly_scoped", "today", "extra_usage"]

[priority]
git = 99          # keep the branch over everything but the model

[pricing]
"claude-opus-5-5" = { input = 4.0, output = 20.0, cache_read = 0.20, fast = 2.0 }
```

`tachline config` prints the full commented defaults. It also
reports a broken file and flags unknown field names. A broken file never
breaks the line: the line falls back to the defaults.

## Files

`~/.cache/tachline/` (or `$XDG_CACHE_HOME/tachline/`):

| File | Contents |
|---|---|
| `status.json` | What render reads: limits and the spend summary |
| `scan-state.json` | Per-file offsets, per-day buckets and dedupe keys |
| `usage-raw.json` | The last raw endpoint response |
| `refresh.lock` | Held by a running refresh |

Deleting the directory is safe. The next render rebuilds it.

## Authentication

The token is read from the exact path `claudeAiOauth.accessToken`. It comes
from the `Claude Code-credentials` Keychain item, or from
`~/.claude/.credentials.json`.

The same item also holds an `mcpOAuth` map with a separate `accessToken` for
every connected MCP server. Taking the first `accessToken` found anywhere
would send a third party's credential to `api.anthropic.com`, so only that
exact path is read.

The token is never refreshed. That is Claude Code's job, and two processes
rotating one credential is how it gets corrupted. An expired token shows as
`usage: token expired` once the cached limits go stale. Using Claude Code
refreshes it.

## License

MIT; see [LICENSE](LICENSE).

tachline is an independent project. It is not affiliated with or endorsed
by Anthropic. Claude and Claude Code are trademarks of Anthropic.
