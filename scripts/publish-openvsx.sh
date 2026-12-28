#!/usr/bin/env bash
# scripts/publish-openvsx.sh FILE.vsix...
#
# Publishes the given builds of the extension to Open VSX with OVSX_PAT, and
# ends when the registry serves each of them. Publisher, name, version and
# platform are read from each file, so they are those of what was built.
#
# Every platform is a build of its own there, and more can be added to a
# version later: release.yml publishes Linux and Windows first and macOS when
# it is built. An editor takes the newest version that has a build for its
# platform OR a universal one, so the universal build must come after the
# macOS builds: before them it would move a Mac to an extension without a
# server.
#
# OVSX_POLLS and OVSX_PAUSE change how often and how far apart it asks.
# tests/publish_openvsx_test.rs drives it.
set -euo pipefail
polls="${OVSX_POLLS:-270}" pause="${OVSX_PAUSE:-20}"
[ $# -gt 0 ] || { echo "usage: scripts/publish-openvsx.sh FILE.vsix..." >&2; exit 2; }

# A release that quietly publishes nothing is worse than one that fails:
# every editor would stay on the version before, under a green tick.
if [ -z "${OVSX_PAT:-}" ]; then
  echo "::error::OVSX_PAT is not set, so nothing can be published. Set the secret (gh secret set OVSX_PAT) and re-run this job."
  exit 1
fi

# <publisher> <name> <version> <platform> of a .vsix
read_vsix() {
  python3 -I - "$1" <<'EOF'
import json, re, sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    m = json.loads(z.read("extension/package.json"))
    target = re.search(r'\bTargetPlatform="([^"]+)"', z.read("extension.vsixmanifest").decode())
print(m["publisher"], m["name"], m["version"], target[1] if target else "universal")
EOF
}

pending=()
for file in "$@"; do
  described="$(read_vsix "$file")"
  read -r publisher name version target <<<"$described"
  echo "publishing $publisher.$name $version for $target"
  if [ "${#pending[@]}" -eq 0 ]; then
    # needed for a first publish, and harmless after it
    npx --yes ovsx create-namespace "$publisher" -p "$OVSX_PAT" || true
  fi
  rc=0
  out="$(npx --yes ovsx publish "$file" -p "$OVSX_PAT" 2>&1)" || rc=$?
  echo "$out"
  if [ "$rc" -ne 0 ]; then
    # a re-run of a publish that was accepted is not a failure
    grep -q "already published" <<<"$out" || exit 1
    echo "$file was published before"
  elif ! grep -qF -- "$version" <<<"$out"; then
    # `ovsx` exits 0 having uploaded something; it must be this version
    echo "::error::the publish of $file reported success without naming $version"
    exit 1
  fi
  pending+=("$publisher/$name/$target/$version")
done

# Uploaded is not installable. The registry indexes each platform on its own:
# after every one was logged as published, some answered 404 for up to about an
# hour. Until then editors on that platform are offered the version before.
for _ in $(seq 1 "$polls"); do
  left=()
  for build in "${pending[@]}"; do
    code="$(curl -s --max-time 30 -o /dev/null -w '%{http_code}' "https://open-vsx.org/api/$build")" || true
    [ "$code" = 200 ] || left+=("$build")
  done
  if [ "${#left[@]}" -eq 0 ]; then
    echo "all $# builds are served after $SECONDS seconds"
    exit 0
  fi
  pending=("${left[@]}")
  sleep "$pause"
done
echo "::error::accepted, but still not served after $((polls * pause / 60)) minutes: ${pending[*]}. The upload is complete; when https://open-vsx.org/extension/$publisher/$name shows it, re-run this job."
exit 1
