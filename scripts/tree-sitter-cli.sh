#!/usr/bin/env bash
# scripts/tree-sitter-cli.sh
#
# Prints the path of the pinned tree-sitter CLI, after downloading it into
# the user's cache when it is not there yet. CI, scripts/grammar-sanitize.sh
# and the grammar tests all run this one.
#
# npm's tree-sitter-cli package is not used: its install script fetches the
# newest matching binary from GitHub at job time, with no token, no retry and
# no checksum, and a refused download failed CI jobs that passed on a re-run.
# With `gh` and GH_TOKEN the download here uses that token.
# tests/tree_sitter_pin_test.rs holds this in place.
set -euo pipefail

# The release and the sha256 of its tree-sitter-<platform>.gz files.
VERSION=0.26.13

fail() { printf 'tree-sitter-cli: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) platform=linux-x64 sha256=c9c8bef027658d60249ca4fc0663578ceb2e2029346bb8702e091e20d7716475 ;;
  Linux-aarch64) platform=linux-arm64 sha256=088c5ebf4b4b558c8abfd167c9c4f9669c2f9070da3edd9c0157dc051d77ac5d ;;
  Darwin-x86_64) platform=macos-x64 sha256=41fa2bdfb77fa76d0f821d47bdc9c52285adb61a4c41ed21a902aee65d8de2b5 ;;
  Darwin-arm64) platform=macos-arm64 sha256=0a13c53d178d4cca22d2da220d5841c76cba0c39c220b789b64d752ae5d31864 ;;
  *) fail "no pinned binary for $(uname -s) $(uname -m)" ;;
esac

cache="${XDG_CACHE_HOME:-$HOME/.cache}/tree-sitter-cli/$VERSION-${sha256:0:12}"
if [ ! -x "$cache/tree-sitter" ]; then
  mkdir -p "$cache"
  # beside the target, so that the rename is atomic for callers started together
  work="$(mktemp -d "$cache/download.XXXXXX")"
  trap 'rm -rf "$work"' EXIT
  asset="tree-sitter-$platform.gz"
  if [ -n "${GH_TOKEN:-}" ] && command -v gh >/dev/null; then
    gh release download "v$VERSION" --repo tree-sitter/tree-sitter --pattern "$asset" --dir "$work" >&2 ||
      fail "gh could not download $asset of v$VERSION"
  else
    curl -fsSL --retry 5 --retry-delay 5 --retry-all-errors --max-time 300 -o "$work/$asset" \
      "https://github.com/tree-sitter/tree-sitter/releases/download/v$VERSION/$asset" ||
      fail "curl could not download $asset of v$VERSION"
  fi
  sum="$( (sha256sum "$work/$asset" 2>/dev/null || shasum -a 256 "$work/$asset") | cut -d' ' -f1)"
  [ "$sum" = "$sha256" ] || fail "$asset of v$VERSION has the sha256 $sum, expected $sha256"
  gunzip "$work/$asset"
  chmod +x "$work/${asset%.gz}"
  mv -f "$work/${asset%.gz}" "$cache/tree-sitter"
fi
echo "$cache/tree-sitter"
