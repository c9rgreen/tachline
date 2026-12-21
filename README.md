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

By default there are no colors and no escape sequences. `--powerline`
draws colored segments instead (see [Powerline](#powerline)), and `--pill`
draws each field as a rounded pill in the same colors, and `--capsule`
joins those pills into one per side (see [Pill](#pill)).
In every style, warnings are text markers: `●` means the tree is dirty, `!` is a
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

For colored segments, pass `--powerline` (or `--pill` or `--capsule`) to
the script:

```sh
curl -fsSL https://github.com/c9rgreen/tachline/releases/latest/download/install.sh | sh -s -- --powerline
```

The script also takes `--force`, `--bin-dir DIR`, `--version X.Y.Z`, and
`--no-settings` to install the binary without touching your settings.

Builds exist for macOS and Linux, each on arm64 and x86_64. Windows isn't
supported yet.

### What `tachline install` changes

It sets one entry in `~/.claude/settings.json` (under `$CLAUDE_CONFIG_DIR`
if you set it):

```json
"statusLine": { "type": "command", "command": "~/.local/bin/tachline" }
```

- `--powerline`, `--pill` or `--capsule` adds that flag to the command.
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
| `tachline --powerline` | The same, drawn as colored powerline segments |
| `tachline --pill` | The same, drawn as colored rounded pills |
| `tachline --capsule` | The same, with the pills joined into one per side |
| `tachline usage` | Every cached number in full: all limits, extra usage, per-model spend |
| `tachline usage --refresh` | The same, after fetching and rescanning now |
| `tachline usage --raw` | The last raw endpoint response, for when its shape changes |
| `tachline refresh` | Fetch limits and rescan transcripts now |
| `tachline config` | Check your config file and print the commented defaults |
| `tachline explore` | Try the options in a terminal UI; see [Exploring the options](#exploring-the-options) |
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

`tachline --powerline` draws every field as a colored segment joined by
arrow glyphs, like starship's powerline presets. The left side points right
and the right side points left. Segments meet wedge to wedge, with no gaps:
an arrow in one segment's color on the next one's. Two neighbors with the
same background, such as `today` and `week`, get a thin divider instead,
drawn in their text color. The line's two outer edges are notched: the
first and last segments start and end with an inverse arrow, so they read
as chevrons too. Set `left_cap` and `right_cap` under `[powerline]` to
`""` for square ends. Colors don't change with state: a field near its
limit says so with its `!` or `!!` mark.

The defaults use four fills:

| Fill | Fields | Colors |
|---|---|---|
| orange | `model` | `bright_red` with background-colored text |
| gray | `directory`, `session`, `weekly_scoped` | ANSI `black` with ordinary text |
| full | the rest of the left side, `weekly` | the terminal's foreground color with background-colored text |
| magenta | the rest of the right side | `magenta` with background-colored text |

They are tuned for the Cyclotron themes, which put orange in the
bright-red slot and make ANSI black a border tone a step off the
background. On a theme whose black is a true black, the gray segments are
unreadable in light mode; give those fields another color there.

To split neighbors with a notched gap instead, set `gap = true` under
`[powerline]`: the first segment's arrow points into a column of terminal
background, and the next segment is notched to fit. Use it if you pick
colors that are hard to tell apart where they touch.

To use it, run `tachline install --powerline`. To set it by hand, add the
flag to the command in `~/.claude/settings.json`:

```json
"command": "~/.local/bin/tachline --powerline"
```

You need a Powerline-patched font or a Nerd Font. The default colors are
ANSI colors and the terminal's own foreground and background, so they
follow your terminal's color theme and need no 256-color or 24-bit support.

## Pill

`tachline --pill` draws every field as its own rounded pill, in the
`[colors]` the powerline style uses, with a column of the terminal's
background between pills. Both sides look the same; there are no arrows
or dividers. Set `[pill]` to change the end caps or the spacing.

To use it, run `tachline install --pill`. It needs the same fonts as the
powerline style. Each pill takes five more columns than the plain field,
so in a narrow terminal it sheds fields sooner than `--powerline`.

`tachline --capsule` joins the pills: each side is one capsule with rounded
outer ends, and its segments meet at rounded joints that bulge the way the
powerline arrows point, right on the left side and left on the right side.
Two neighbors with the same background have no divider, just a blank
column of their fill. It takes the same width as `--powerline`. The joints
come from the same `[pill]` caps. Run `tachline install --capsule` to use it.

### Contrast

On both Cyclotron themes, the default colors keep text at a WCAG contrast
of 4.5:1 or more and every separator at 3:1, WCAG's bar for graphics: thin
dividers against their segment, and each arrow against the fill or the
background behind it, except a gray segment's arrow against the background
(see below). A test checks both. It renders every field next to
itself and next to every field that can follow it in the default layout,
and whole lines. It applies the escape codes against the real palettes,
with reverse video, and measures each character as drawn. Add a palette to
`src/term.rs` to hold the defaults to another theme.

Wedge to wedge, two fills that touch must differ in brightness. Orange,
full and magenta sit at about one brightness and gray at the other end, so
the gray directory sits between the orange model and the full fill, and
the limits on the right run gray, full, gray before the magenta. Two cases
fall short:

- Gray is faint against the background, so a gray segment at the open end
  of a side has a faint edge: the arrow that opens the right side before
  the first limit, and the directory's closing arrow when it is last on the
  left (fields are shed in a narrow terminal).
- Two fills of one brightness meet with no visible edge when the gray
  between them is missing: orange and full when a narrow terminal drops the
  directory before the branch, and the weekly limit's full fill and magenta
  when no model-specific weekly cap is shown.

Both terminal colors are drawn with reverse video where SGR has no code
for them.

### Changing colors

```toml
[colors]
git = { bg = "yellow", fg = "black" }
weekly_scoped = { bg = "33", fg = "#ffffff" }
```

A color is an ANSI name (`red`, `bright_red`), a 256-color index, or
`#rrggbb` / `#rgb`, or `background` / `foreground` for the terminal's own
colors. Names and
indexes 0–15 are written as the basic ANSI codes; other indexes need a
256-color terminal and hex needs 24-bit color. `default` colors every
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

### Exploring the options

`tachline explore` is a terminal UI for trying the options before you
write any of them down. Its screen is a stand-in for Claude Code: a
transcript, a prompt box, and under it the status line, drawn where Claude
Code draws it and in the colors Claude Code gives it. A panel lists the
style, every glyph and color, each field's side, order and priority, and
the thresholds. Change one and the line changes with it.

The line is fitted to the width you choose and filled with your cached
usage or with made-up numbers, such as a session with its limits nearly
spent. It can be drawn in your terminal's own colors or in a light or a
dark theme's.

What you change is shown as TOML and printed when you quit, ready for
your config file. The explorer starts from that file but never writes it.

The explorer is left out of the default build and the release archives, so
that the status line binary stays small. Build it in:

```sh
cargo install --git https://github.com/c9rgreen/tachline --features explore
```

In a checkout, `just explore` runs it.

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
