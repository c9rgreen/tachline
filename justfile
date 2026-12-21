# Common tasks for tachline. Run `just` to list them.

bin := "target/release/tachline"
bin_dir := env("TACHLINE_BIN_DIR", home_directory() / ".local/bin")

# The color Claude Code gives the default foreground in a status line, as
# the r;g;b of an SGR color. See `preview-claude`.
claude_fg := "95;95;95"

# A stand-in for the session JSON Claude Code sends on stdin. The usage
# numbers on the right come from the cache, not from this.
sample := '{"model":{"display_name":"Opus 5.5"},"workspace":{"current_dir":"' + justfile_directory() + '","project_dir":"' + justfile_directory() + '"},"cost":{"total_cost_usd":0.43},"context_window":{"used_percentage":42}}'

# List the recipes
default:
    @just --list --unsorted

# Build the release binary
build:
    cargo build --locked --release

# Build the release binary with `tachline explore` in it
build-explore:
    cargo build --locked --release --features explore

# Run the tests
test:
    cargo test --locked --all-features

# Format the code
fmt:
    cargo fmt

# Check formatting and run clippy, as CI does
lint:
    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo clippy --locked --all-targets --all-features -- -D warnings

# Run everything CI runs
ci: lint test
    shellcheck install.sh packaging/homebrew-formula.sh

# Preview the plain status line at a given width
preview cols="140": build
    @echo '{{sample}}' | COLUMNS={{cols}} {{bin}}
    @echo

# The powerline previews are indented one column, as Claude Code indents
# the status line: the left cap is a filled cell, and a terminal that
# extends the edge cells' background into the window padding would smear
# its color there from column 0.

# Preview the powerline status line at a given width
preview-powerline cols="140": build
    @printf ' '
    @echo '{{sample}}' | COLUMNS={{cols}} {{bin}} --powerline
    @echo

# Preview the pill status line at a given width
preview-pill cols="140": build
    @echo '{{sample}}' | COLUMNS={{cols}} {{bin}} --pill
    @echo

# Preview the capsule (joined pill) status line at a given width
preview-capsule cols="140": build
    @echo '{{sample}}' | COLUMNS={{cols}} {{bin}} --capsule
    @echo

# Claude Code indents the status line two columns and gives everything in
# the terminal's default foreground its own grey, so the "foreground"
# color, as text or as a fill, is that grey there and not the theme's. The
# grey was read off Claude Code's output on a light theme; for another,
# run `just claude_fg="r;g;b" preview-claude`.

# Preview a style (plain, powerline, pill, capsule) as Claude Code draws it
preview-claude style="powerline" cols="140": build
    #!/usr/bin/env sh
    esc=$(printf '\033')
    grey="${esc}[38;2;{{claude_fg}}m"
    case '{{style}}' in plain) flag= ;; *) flag='--{{style}}' ;; esac
    printf '  %s' "$grey"
    echo '{{sample}}' | COLUMNS={{cols}} {{bin}} $flag |
        sed -e "s/${esc}\[39m/${grey}/g" -e "s/${esc}\[0m/${esc}[0m${grey}/g"
    printf '%s\n' "${esc}[0m"

# Try the options in a terminal UI that stands in for Claude Code
explore:
    cargo run --locked --features explore -- explore

# Preview every style at several widths, to see fields shed
preview-widths: build
    #!/usr/bin/env sh
    for cols in 160 120 90 60 40; do
        echo "── $cols columns"
        echo '{{sample}}' | COLUMNS=$cols {{bin}}; echo
        printf ' '; echo '{{sample}}' | COLUMNS=$cols {{bin}} --powerline; echo
        echo '{{sample}}' | COLUMNS=$cols {{bin}} --pill; echo
        echo '{{sample}}' | COLUMNS=$cols {{bin}} --capsule; echo
    done

# Fetch limits and rescan transcripts now
refresh: build
    {{bin}} refresh

# Show every cached number in full
usage: build
    {{bin}} usage

# Check the config file and print the commented defaults
config: build
    {{bin}} config

# Copy the binary to the bin dir and point Claude Code at it (pass --powerline, --pill, --capsule, --force or --dry-run)
install *flags: build
    mkdir -p {{bin_dir}}
    install -m 755 {{bin}} {{bin_dir}}/tachline
    {{bin_dir}}/tachline install {{flags}}

# Remove tachline's status line from Claude Code's settings
uninstall:
    {{bin_dir}}/tachline uninstall
