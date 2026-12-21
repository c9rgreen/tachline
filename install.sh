#!/bin/sh
# Install tachline, a status line for Claude Code.
#
#   curl -fsSL https://github.com/c9rgreen/tachline/releases/latest/download/install.sh | sh
#
# Downloads the prebuilt binary for this machine into ~/.local/bin (where
# Claude Code's own installer puts `claude`), checks its SHA-256, and runs
# `tachline install` to point Claude Code's statusLine at it.
#
# Options, passed after `sh -s --`:
#   --powerline        use the powerline style
#   --pill             use the pill style
#   --capsule          use the capsule (joined pill) style
#   --force            replace a statusLine that isn't tachline's
#   --bin-dir DIR      install somewhere other than ~/.local/bin
#   --version X.Y.Z    a specific release instead of the latest
#   --no-settings      install the binary only; leave settings.json alone
#
#   curl -fsSL …/install.sh | sh -s -- --powerline

set -eu

REPO="c9rgreen/tachline"
BIN_DIR="${TACHLINE_BIN_DIR:-$HOME/.local/bin}"
VERSION=""
SETTINGS=1
INSTALL_ARGS=""

say() { printf '%s\n' "$*"; }
die() { printf 'tachline install: %s\n' "$*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case "$1" in
        --powerline | --pill | --capsule | --force) INSTALL_ARGS="$INSTALL_ARGS $1" ;;
        --bin-dir) [ $# -ge 2 ] || die "--bin-dir needs a directory"; BIN_DIR="$2"; shift ;;
        --bin-dir=*) BIN_DIR="${1#*=}" ;;
        --version) [ $# -ge 2 ] || die "--version needs a version"; VERSION="$2"; shift ;;
        --version=*) VERSION="${1#*=}" ;;
        --no-settings) SETTINGS=0 ;;
        -h | --help)
            say "usage: install.sh [--powerline | --pill | --capsule] [--force] [--bin-dir DIR] [--version X.Y.Z] [--no-settings]"
            exit 0 ;;
        *) die "unknown option $1" ;;
    esac
    shift
done

# ── which build ────────────────────────────────────────────────────────────

os=$(uname -s)
arch=$(uname -m)
case "$os" in
    Darwin)
        # A shell under Rosetta reports x86_64 on Apple silicon; the native
        # build is the better choice there.
        if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = 1 ]; then
            arch=arm64
        fi
        case "$arch" in
            arm64 | aarch64) target=aarch64-apple-darwin ;;
            x86_64) target=x86_64-apple-darwin ;;
            *) die "no build for macOS on $arch" ;;
        esac
        ;;
    Linux)
        case "$arch" in
            x86_64 | amd64) target=x86_64-unknown-linux-musl ;;
            aarch64 | arm64) target=aarch64-unknown-linux-musl ;;
            *) die "no build for Linux on $arch" ;;
        esac
        ;;
    MINGW* | MSYS* | CYGWIN*) die "Windows isn't supported yet" ;;
    *) die "no build for $os" ;;
esac

if [ -n "$VERSION" ]; then
    base="https://github.com/$REPO/releases/download/v${VERSION#v}"
else
    base="https://github.com/$REPO/releases/latest/download"
fi
archive="tachline-$target.tar.gz"

# ── download and check ─────────────────────────────────────────────────────

if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL --proto '=https' --tlsv1.2 -o "$2" "$1"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q --https-only -O "$2" "$1"; }
else
    die "needs curl or wget"
fi

if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
    die "needs sha256sum or shasum to check the download"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Downloading $archive"
fetch "$base/$archive" "$tmp/$archive" || die "download failed: $base/$archive"
fetch "$base/$archive.sha256" "$tmp/$archive.sha256" || die "download failed: $base/$archive.sha256"

want=$(cut -d' ' -f1 <"$tmp/$archive.sha256")
got=$(sha256 "$tmp/$archive")
[ "$want" = "$got" ] || die "checksum mismatch for $archive (expected $want, got $got)"

tar -xzf "$tmp/$archive" -C "$tmp"
[ -f "$tmp/tachline" ] || die "the archive has no tachline binary"

# ── install ────────────────────────────────────────────────────────────────

mkdir -p "$BIN_DIR"
# Move into place, so a status line running the old binary never sees a
# half-written file.
cp "$tmp/tachline" "$BIN_DIR/.tachline.new"
chmod 755 "$BIN_DIR/.tachline.new"
mv -f "$BIN_DIR/.tachline.new" "$BIN_DIR/tachline"
say "Installed $("$BIN_DIR/tachline" --version) to $BIN_DIR/tachline"

case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) say "Note: $BIN_DIR isn't on your PATH. The status line doesn't need it, but to run tachline yourself, add it." ;;
esac

if [ "$SETTINGS" = 1 ]; then
    say ""
    # shellcheck disable=SC2086 # INSTALL_ARGS holds separate flags
    if ! "$BIN_DIR/tachline" install $INSTALL_ARGS; then
        say ""
        say "The binary is installed, but settings.json wasn't changed. To replace"
        say "the existing status line, run the installer again with --force:"
        say "  curl -fsSL https://github.com/$REPO/releases/latest/download/install.sh | sh -s -- --force"
        exit 1
    fi
fi
