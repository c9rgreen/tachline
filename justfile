# Common tasks for tachline. Run `just` to list them.

bin := "target/release/tachline"
bin_dir := env("TACHLINE_BIN_DIR", home_directory() / ".local/bin")

# A stand-in for the session JSON Claude Code sends on stdin. The usage
# numbers on the right come from the cache, not from this.
sample := '{"model":{"display_name":"Opus 5.5"},"workspace":{"current_dir":"' + justfile_directory() + '","project_dir":"' + justfile_directory() + '"},"cost":{"total_cost_usd":0.43},"context_window":{"used_percentage":42}}'

# List the recipes
default:
    @just --list --unsorted

# Build the release binary
build:
    cargo build --locked --release

# Run the tests
test:
    cargo test --locked

# Format the code
fmt:
    cargo fmt

# Check formatting and run clippy, as CI does
lint:
    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings

# Run everything CI runs
ci: lint test
    shellcheck install.sh packaging/homebrew-formula.sh

# Preview the plain status line at a given width
preview cols="140": build
    @echo '{{sample}}' | COLUMNS={{cols}} {{bin}}
    @echo

# Preview the powerline status line at a given width
preview-powerline cols="140": build
    @echo '{{sample}}' | COLUMNS={{cols}} {{bin}} --powerline
    @echo

# Preview both styles at several widths, to see fields shed
preview-widths: build
    #!/usr/bin/env sh
    for cols in 160 120 90 60 40; do
        echo "── $cols columns"
        echo '{{sample}}' | COLUMNS=$cols {{bin}}; echo
        echo '{{sample}}' | COLUMNS=$cols {{bin}} --powerline; echo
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

# Copy the binary to the bin dir and point Claude Code at it (pass --powerline, --force or --dry-run)
install *flags: build
    mkdir -p {{bin_dir}}
    install -m 755 {{bin}} {{bin_dir}}/tachline
    {{bin_dir}}/tachline install {{flags}}

# Remove tachline's status line from Claude Code's settings
uninstall:
    {{bin_dir}}/tachline uninstall
