#!/bin/sh
# Print a Homebrew formula for a tachline release that installs the
# prebuilt binaries, so `brew install` needs no Rust toolchain.
#
#   packaging/homebrew-formula.sh 0.1.0 dist/ > tachline.rb
#
# DIST holds the release's tachline-<target>.tar.gz.sha256 files.

set -eu

[ $# -eq 2 ] || { echo "usage: $0 VERSION DIST" >&2; exit 2; }
version=${1#v}
dist=$2
repo="c9rgreen/tachline"
base="https://github.com/$repo/releases/download/v$version"

# Read every checksum first: an `exit` inside the heredoc's $(…) would
# only leave the subshell and print a formula with an empty sha256.
sum() {
    f="$dist/tachline-$1.tar.gz.sha256"
    [ -f "$f" ] || { echo "missing $f" >&2; exit 1; }
    s=$(cut -d' ' -f1 <"$f")
    [ ${#s} -eq 64 ] || { echo "bad checksum in $f" >&2; exit 1; }
    printf '%s' "$s"
}
mac_arm=$(sum aarch64-apple-darwin)
mac_intel=$(sum x86_64-apple-darwin)
linux_arm=$(sum aarch64-unknown-linux-musl)
linux_intel=$(sum x86_64-unknown-linux-musl)

cat <<EOF
class Tachline < Formula
  desc "Status line for Claude Code showing usage limits, spend and session details"
  homepage "https://github.com/$repo"
  version "$version"
  license "MIT"

  on_macos do
    on_arm do
      url "$base/tachline-aarch64-apple-darwin.tar.gz"
      sha256 "$mac_arm"
    end
    on_intel do
      url "$base/tachline-x86_64-apple-darwin.tar.gz"
      sha256 "$mac_intel"
    end
  end

  on_linux do
    on_arm do
      url "$base/tachline-aarch64-unknown-linux-musl.tar.gz"
      sha256 "$linux_arm"
    end
    on_intel do
      url "$base/tachline-x86_64-unknown-linux-musl.tar.gz"
      sha256 "$linux_intel"
    end
  end

  def install
    bin.install "tachline"
  end

  def caveats
    <<~EOS
      To make tachline Claude Code's status line, run:
        tachline install
      Add --powerline for colored segments, --pill for rounded pills,
      or --capsule for pills joined into one per side.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/tachline --version")
    ENV["CLAUDE_CONFIG_DIR"] = testpath
    assert_match "Would set statusLine", shell_output("#{bin}/tachline install --dry-run")
  end
end
EOF
