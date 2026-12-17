#!/usr/bin/env bash
# scripts/ci-full-gate.sh verdict <sha>             < check-runs JSON
# scripts/ci-full-gate.sh wait <owner/repo> <sha> [minutes]
#
# The release gate on CI: the release workflow's verify job refuses a
# tag unless the `CI full success` check (ci-full.yml) passed on the
# tagged commit. A pull request does not build the macOS servers; that
# check is where they are built, so without it a tag could release a
# macOS row nobody built.
#
#   verdict  reads the GitHub check-runs response for the commit on stdin
#            and prints one line: `pass`, `wait` or `refuse`, and why.
#            Exit 0 pass, 3 wait (no run of the check, or one still
#            running), 1 refuse (every run of it finished, none passed).
#            Only GitHub Actions' own check of that name counts.
#   wait     asks GitHub every 30 seconds until the verdict is not
#            `wait`, for at most <minutes> (default 120): the tag is
#            usually pushed right after the merge, while ci-full.yml is
#            still running on that commit.
# tests/ci_full_gate_test.rs drives it.
set -euo pipefail

check="CI full success"

verdict() {
  local sha="${1:?usage: scripts/ci-full-gate.sh verdict <sha>}"
  CHECK="$check" SHA="$sha" python3 -I -c '
import json, os, sys
check, sha = os.environ["CHECK"], os.environ["SHA"]
runs = [
    r for r in json.load(sys.stdin).get("check_runs", [])
    if r.get("name") == check and (r.get("app") or {}).get("slug") == "github-actions"
]
if any(r.get("conclusion") == "success" for r in runs):
    print(f"pass: {check} passed on {sha}")
    sys.exit(0)
running = [r for r in runs if r.get("status") != "completed"]
if not runs or running:
    state = "is still running" if running else "has not reported yet"
    print(f"wait: {check} {state} on {sha}")
    sys.exit(3)
seen = ", ".join(sorted({str(r.get("conclusion")) for r in runs}))
links = " ".join(sorted({r.get("details_url") or "" for r in runs} - {""}))
print(f"refuse: {check} did not pass on {sha} ({seen}) {links}".rstrip())
sys.exit(1)
'
}

wait_for() {
  local repo="${1:?usage: scripts/ci-full-gate.sh wait <owner/repo> <sha> [minutes]}"
  local sha="${2:?usage: scripts/ci-full-gate.sh wait <owner/repo> <sha> [minutes]}"
  local minutes="${3:-120}"
  local deadline=$((SECONDS + minutes * 60)) line rc
  while :; do
    rc=0
    line="$(gh api "repos/$repo/commits/$sha/check-runs?check_name=CI%20full%20success&per_page=100" |
      verdict "$sha")" || rc=$?
    echo "ci-full-gate: $line"
    case "$rc" in
      0) return 0 ;;
      3) ;;
      *)
        echo "ci-full-gate: refused: the tag points at $sha, where $check did not pass." >&2
        echo "Re-run the failed jobs of ci-full.yml on that commit, then re-run this release." >&2
        return 1
        ;;
    esac
    if [ "$SECONDS" -ge "$deadline" ]; then
      echo "ci-full-gate: refused: $check has not passed on $sha after $minutes minutes." >&2
      echo "Run ci-full.yml on that commit (Actions > CI full > Run workflow on main), then re-run this release." >&2
      return 1
    fi
    sleep 30
  done
}

case "${1:-}" in
  verdict) shift; verdict "$@" ;;
  wait) shift; wait_for "$@" ;;
  *)
    echo "usage: scripts/ci-full-gate.sh verdict <sha> | wait <owner/repo> <sha> [minutes]" >&2
    exit 2
    ;;
esac
