#!/usr/bin/env bash
# scripts/nightly-issue.sh failed|passed
#
# The one open issue "Nightly CI full failed". `failed` opens it, or adds
# the run to it once: a run that is re-run and fails again adds nothing.
# `passed` closes it, naming the run that passed. ci-full.yml runs it with
# GITHUB_REPOSITORY, GITHUB_SHA and RUN (the run's address) set.
# tests/nightly_issue_test.rs drives it.
set -euo pipefail

title="Nightly CI full failed"

open_issue() {
  gh issue list --repo "$GITHUB_REPOSITORY" --state open --search "\"$title\" in:title" --json number,title \
    --jq "map(select(.title == \"$title\")) | .[0].number // empty"
}

number="$(open_issue)"
case "${1:-}" in
  failed)
    body="The nightly CI full run on $GITHUB_SHA failed: $RUN"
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
    gh issue close "$number" --repo "$GITHUB_REPOSITORY" --comment "CI full passed on $GITHUB_SHA: $RUN"
    ;;
  *)
    echo "usage: scripts/nightly-issue.sh failed|passed" >&2
    exit 2
    ;;
esac
