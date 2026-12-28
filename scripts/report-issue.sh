#!/usr/bin/env bash
# scripts/report-issue.sh failed|passed <title> <text>
#
# Keeps one open issue for something that failed and that nothing waits for,
# so that it is seen. `failed` opens the issue <title>, or adds <text> to it
# once: a run that is re-run and fails again adds nothing. `passed` closes it
# with <text>. <text> is one line and names the run. For the night,
# rerun-not-acquired.yml runs `failed` and ci-full.yml `passed`; release.yml runs
# both for the macOS files. GITHUB_REPOSITORY must be set.
# tests/report_issue_test.rs drives it.
set -euo pipefail

usage="usage: scripts/report-issue.sh failed|passed <title> <text>"
[ $# -eq 3 ] || { echo "$usage" >&2; exit 2; }
title="$2" body="$3"

open_issue() {
  gh issue list --repo "$GITHUB_REPOSITORY" --state open --search "\"$title\" in:title" --json number,title \
    --jq "map(select(.title == \"$title\")) | .[0].number // empty"
}

number="$(open_issue)"
case "$1" in
  failed)
    if [ -z "$number" ]; then
      gh issue create --repo "$GITHUB_REPOSITORY" --title "$title" --body "$body"
    elif gh issue view "$number" --repo "$GITHUB_REPOSITORY" --json body,comments \
      --jq '.body, .comments[].body' | grep -qxF "$body"; then
      echo "issue #$number names this run already"
    else
      gh issue comment "$number" --repo "$GITHUB_REPOSITORY" --body "$body"
    fi
    ;;
  passed)
    [ -n "$number" ] || { echo "no open issue"; exit 0; }
    gh issue close "$number" --repo "$GITHUB_REPOSITORY" --comment "$body"
    ;;
  *)
    echo "$usage" >&2
    exit 2
    ;;
esac
