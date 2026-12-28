#!/usr/bin/env bash
# scripts/package-extension.sh <dir> <tag> "<target> <arch> <os>"... [universal]
#
# Packages the VS Code extension once for each target, with the server that
# <dir> holds for it inside, and leaves the .vsix files in <dir>. `universal`
# is the build without a server: it finds one on PATH.
set -euo pipefail
dir="$(cd "${1:?usage: scripts/package-extension.sh <dir> <tag> <target>...}" && pwd)"
tag="${2:?}"
shift 2
cd "$(dirname "$0")/../client"
name="$(node -p 'require("./package.json").name')"

npm ci --no-audit --no-fund
npm run compile
for build in "$@"; do
  read -r target arch os <<<"$build"
  rm -rf server
  if [ "$target" = universal ]; then
    npx --yes @vscode/vsce package --out "$dir/$name-ext-$tag.vsix"
    continue
  fi
  mkdir server
  if [ "$os" = windows ]; then
    unzip -q -d server "$dir/$name-$tag-$arch-windows.zip"
  else
    tar -C server -xzf "$dir/$name-$tag-$arch-$os.tar.gz"
  fi
  npx --yes @vscode/vsce package --target "$target" --out "$dir/$name-ext-$tag-$target.vsix"
done
rm -rf server
