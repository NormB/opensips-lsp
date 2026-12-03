#!/usr/bin/env bash
# scripts/release-notes.sh <version> [changelog]
#
# The release gate on the changelog, which the release workflow's verify
# job runs on the pushed tag. It refuses:
#   - a version with no "## [<version>]" section, because the
#     marketplace "Changes" tab would show the previous release;
#   - a section that says "no behavior change" (or "no behaviour
#     change"), in any case: a release asks every user to download an
#     update, so one is cut only when a shipped artifact changes for them.
# The changelog defaults to client/CHANGELOG.md. tests/release_notes_test.rs
# drives it.
set -euo pipefail
version="${1:?usage: scripts/release-notes.sh <version> [changelog]}"
changelog="${2:-client/CHANGELOG.md}"

section="$(awk -v head="## [$version]" '
  index($0, "## [") == 1 { on = (index($0, head) == 1) }
  on { print }
' "$changelog")"

if [ -z "$section" ]; then
  echo "release-notes: refused: $changelog has no '## [$version]' section" >&2
  exit 1
fi
if printf '%s\n' "$section" | awk '{ t = tolower($0) } t ~ /no behaviou?r change/ { found = 1 } END { exit !found }'; then
  echo "release-notes: refused: the $version section of $changelog says there is no behavior change; release when a shipped artifact changes" >&2
  exit 1
fi
echo "release-notes: $version: section found, and it describes a change"
