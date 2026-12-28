#!/bin/sh
# opensips-lsp one-command installer.
#
#   curl -fsSL https://raw.githubusercontent.com/NormB/opensips-lsp/main/install.sh | sh
#
# Downloads the latest release for this machine, installs the server
# to ~/.local/bin/opensips-lsp, and — when the `code` command is
# available — installs the VS Code extension too. Overrides:
#   OPENSIPS_LSP_RELEASE   release tag        (default: latest)
#   OPENSIPS_LSP_PREFIX    server install dir (default: ~/.local/bin)
set -eu

REPO="NormB/opensips-lsp"
PREFIX="${OPENSIPS_LSP_PREFIX:-$HOME/.local/bin}"

say()  { printf '%s\n' "$*"; }
fail() { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null 2>&1 || fail "curl is required"
command -v tar  >/dev/null 2>&1 || fail "tar is required"

case "$(uname -s)" in
    Linux)  OS=linux-gnu; EXT_OS=linux ;;
    Darwin) OS=darwin; EXT_OS=darwin ;;
    *) fail "no prebuilt binaries for $(uname -s); see README 'Build & test'" ;;
esac
case "$(uname -m)" in
    x86_64|amd64)   ARCH=x86_64; EXT_ARCH=x64 ;;
    aarch64|arm64)  ARCH=aarch64; EXT_ARCH=arm64 ;;
    *) fail "no prebuilt binary for $(uname -m); see README 'Build & test'" ;;
esac

if [ -n "${OPENSIPS_LSP_RELEASE:-}" ]; then
    TAG="$OPENSIPS_LSP_RELEASE"
else
    # The newest release that has this machine's server: the macOS files
    # follow a release, so on a Mac that can be the one before the latest.
    RELEASES=$(curl -fsSL "https://api.github.com/repos/$REPO/releases?per_page=10" | tr ',' '\n')
    TAG=$(printf '%s\n' "$RELEASES" | grep '"browser_download_url"' \
        | grep -e "-$ARCH-$OS\.tar\.gz\"" | sed -n 1p | cut -d/ -f8)
    [ -n "$TAG" ] || fail "could not determine the latest release"
    NEWEST=$(printf '%s\n' "$RELEASES" | grep '"tag_name"' | sed -n 1p | cut -d'"' -f4)
    if [ "$OS" = darwin ] && [ "$NEWEST" != "$TAG" ]; then
        say "NOTE: the newest release is $NEWEST, but its macOS files are not out yet; this installs $TAG."
    fi
fi
say "Installing opensips-lsp $TAG for $ARCH ..."

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

BASE="https://github.com/$REPO/releases/download/$TAG"
curl -fsSL -o "$TMP/server.tar.gz" \
    "$BASE/opensips-lsp-$TAG-$ARCH-$OS.tar.gz" \
    || fail "download failed: $BASE/opensips-lsp-$TAG-$ARCH-$OS.tar.gz"
tar -C "$TMP" -xzf "$TMP/server.tar.gz"
mkdir -p "$PREFIX"
install -m755 "$TMP/opensips-lsp" "$PREFIX/opensips-lsp"
say "Server installed: $PREFIX/opensips-lsp"

case ":$PATH:" in
    *":$PREFIX:"*) ;;
    *) say "NOTE: $PREFIX is not on your PATH — add it, e.g.:"
       say "      echo 'export PATH=\"$PREFIX:\$PATH\"' >> ~/.profile" ;;
esac

# The build for this platform carries the server inside the extension.
# The universal one has none and finds the server on PATH; it serves a
# release that has no build for this platform.
EXT="$BASE/opensips-lsp-ext-$TAG-$EXT_OS-$EXT_ARCH.vsix"
EXT_ANY="$BASE/opensips-lsp-ext-$TAG.vsix"

INSTALLED_EDITOR=""
for editor in code code-insiders codium; do
    command -v "$editor" >/dev/null 2>&1 || continue
    if [ ! -f "$TMP/ext.vsix" ]; then
        curl -fsSL -o "$TMP/ext.vsix" "$EXT" 2>/dev/null \
            || curl -fsSL -o "$TMP/ext.vsix" "$EXT_ANY" \
            || fail "download failed: $EXT_ANY"
    fi
    "$editor" --install-extension "$TMP/ext.vsix" --force >/dev/null
    say "Extension installed into $editor."
    INSTALLED_EDITOR=yes
done
if [ -n "$INSTALLED_EDITOR" ]; then
    say
    say "Done. Open any opensips.cfg and it just works."
    say "Optional settings (File > Preferences > Settings, search 'opensips'):"
    say "  - Opensips Path: your opensips binary (enables live error checking)"
    say "  - Opensips Src:  an OpenSIPS source tree (richer completion docs)"
    say
    say "NOTE: installing from a file means your editor will NOT"
    say "      offer updates for this extension — a sideloaded VSIX"
    say "      carries no marketplace metadata. To get updates, either"
    say "      re-run this script, or install it from the Extensions"
    say "      view instead (Open VSX editors: VSCodium, Cursor, ...)."
else
    say
    say "No 'code'/'code-insiders'/'codium' command was found, so the"
    say "extension was not installed automatically."
    say "To add it by hand:"
    say "  1. Download: $EXT"
    say "  2. In VS Code press Ctrl+Shift+X, click the '...' menu"
    say "     (top-right of the Extensions panel), choose"
    say "     'Install from VSIX...' and pick the downloaded file."
fi
