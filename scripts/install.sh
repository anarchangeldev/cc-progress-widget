#!/bin/sh
# Installs dl on macOS / Linux into ~/.local/bin.
# Prefers a prebuilt binary from the GitHub release (needs `gh` logged in,
# the repo is private); falls back to building from this checkout with cargo.
set -eu
REPO="anarchangeldev/cc-progress-widget"
DEST="${DL_INSTALL_DIR:-$HOME/.local/bin}"
HERE="$(cd "$(dirname "$0")/.." && pwd)"

os="$(uname -s)"; arch="$(uname -m)"
case "$os" in
  Darwin) case "$arch" in arm64) asset=dl-macos-aarch64 ;; *) asset=dl-macos-x86_64 ;; esac ;;
  Linux) asset=dl-linux-x86_64 ;;
  *) echo "unsupported OS: $os" >&2; exit 1 ;;
esac

mkdir -p "$DEST"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
ok=0
if [ "${DL_FROM_SOURCE:-0}" != 1 ] && command -v gh >/dev/null 2>&1; then
  for tag in $(gh release list --repo "$REPO" --limit 5 --json tagName -q '.[].tagName' 2>/dev/null); do
    if gh release download "$tag" --repo "$REPO" --pattern "$asset" --dir "$tmp" --clobber >/dev/null 2>&1; then
      install -m 755 "$tmp/$asset" "$DEST/dl"; ok=1; echo "installed release $tag -> $DEST/dl"; break
    fi
  done
fi
if [ "$ok" = 0 ]; then
  if ! command -v cargo >/dev/null 2>&1; then
    echo "No release binary found and cargo is missing. Install Rust (https://rustup.rs) or gh, then rerun." >&2
    exit 1
  fi
  echo "building from source with cargo..."
  (cd "$HERE/dl" && cargo build --release)
  install -m 755 "$HERE/dl/target/release/dl" "$DEST/dl"
  echo "built -> $DEST/dl"
fi

"$DEST/dl" --version
case ":$PATH:" in
  *":$DEST:"*) ;;
  *) echo
     echo "NOTE: $DEST is not on PATH. Add this line to ~/.zprofile (macOS) or ~/.profile:"
     echo "  export PATH=\"$DEST:\$PATH\"" ;;
esac
echo
echo "Claude panel: in Claude Code run"
echo "  /plugin install progress-panel --marketplace $REPO"
