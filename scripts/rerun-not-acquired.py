#!/usr/bin/env python3
"""Re-run a workflow run that failed only because jobs never started.

GitHub cancels a job when no hosted runner takes it: the job ends with the
conclusion `cancelled`, no steps, and the annotation in NOT_ACQUIRED, and its
run ends as failed although nothing ran red. The macOS builds of
release-build.yml end so when macOS runners are short, and then the macOS
files of a release are missing until they are built.

The answer is `rerun` only when every job of the attempt succeeded, was
skipped, or never started. One kind of failed job does not block it: the
aggregate jobs in AGGREGATES, which only read the results of the jobs they
need, so one of them fails whenever a job it needs never started. A job it
needs that failed is in the same list and blocks by itself.

Everything else is left for a person: a job that failed or timed out, a job
cancelled after its first step began, a job a person cancelled (no such
annotation), a pull request's run that a newer one has replaced, which the
re-run would cancel (they share a concurrency group), and a run past its
limit: MAX_ELAPSED_S from its creation to its last update, or MAX_ATTEMPTS
attempts. Each attempt that loses a job waits in
GitHub's queue for about 15 minutes, so the time is reached first.

Usage:
    rerun-not-acquired.py --repo OWNER/NAME --run-id N [--attempt N] [--apply]

Without --apply the decision is printed and nothing is changed. --attempt is
the attempt the caller was told about; when the run has moved on since, the
answer is `leave`. Exit status: 0 for either decision; 1 when GitHub could not
be read, when the re-run was refused, or when a run that would be re-run is
past its limit, so that a person hears of it; 2 for wrong arguments.

With GITHUB_OUTPUT set, `again=true` is written there when another attempt is
certain: the re-run was started, or the run has moved on by itself. Whoever
reads anything else must take the failure as the last word.

A read is retried after each of RETRY_DELAYS when GitHub answers 5xx or not at
all. The request that starts a re-run is made once: a 5xx does not say that
nothing was started.
"""

import argparse
import datetime
import json
import os
import re
import subprocess
import sys
import time
import urllib.parse

NOT_ACQUIRED = "The job was not acquired by Runner of type hosted even after multiple attempts"
AGGREGATES = ("CI success", "CI / CI success", "CI full success")
MAX_ELAPSED_S = 6 * 3600
MAX_ATTEMPTS = 25
PER_PAGE = 100
RETRY_DELAYS = [int(s) for s in os.environ.get("RERUN_RETRY_DELAYS", "5,15,45").split(",")]
NO_ANSWER = (
    "connection reset", "connection refused", "no such host", "i/o timeout",
    "TLS handshake timeout", "unexpected EOF", "context deadline exceeded",
)


class ApiError(Exception):
    """GitHub could not be read, or answered in an unknown shape."""


def transient(stderr):
    """Whether the same read may pass when made again."""
    statuses = re.findall(r"\bHTTP (\d{3})\b", stderr)
    if statuses:
        return statuses[-1].startswith("5")
    return any(e in stderr for e in NO_ANSWER)


def gh_api(*args, read=True):
    waits = list(RETRY_DELAYS) if read else []
    while True:
        out = subprocess.run(["gh", "api", *args], capture_output=True, text=True)
        if out.returncode == 0:
            return out.stdout
        err = out.stderr.strip()
        if not waits or not transient(err):
            raise ApiError(f"gh api {' '.join(args)}: {err}")
        wait = waits.pop(0)
        print(f"gh api {' '.join(args)}: {err}; retrying in {wait} s", file=sys.stderr)
        time.sleep(wait)


def gh_json(path):
    try:
        return json.loads(gh_api(path))
    except json.JSONDecodeError as err:
        raise ApiError(f"{path}: not JSON ({err})") from err


def read_jobs(repo, run_id, attempt):
    jobs, page = [], 1
    while True:
        path = f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page={PER_PAGE}&page={page}"
        answer = gh_json(path)
        if not isinstance(answer, dict) or not isinstance(answer.get("jobs"), list):
            raise ApiError(f"{path}: no jobs list")
        jobs += answer["jobs"]
        if len(answer["jobs"]) < PER_PAGE:
            break
        page += 1
    if len(jobs) != answer.get("total_count"):
        raise ApiError(f"read {len(jobs)} jobs of the {answer.get('total_count')} GitHub counted")
    return jobs


def never_started(repo, job):
    """Cancelled with no steps, and annotated as taken by no hosted runner."""
    if job.get("conclusion") != "cancelled" or job.get("steps") != []:
        return False
    notes = gh_json(f"repos/{repo}/check-runs/{job['id']}/annotations?per_page={PER_PAGE}")
    return any((note.get("message") or "").strip() == NOT_ACQUIRED for note in notes)


def judge_jobs(repo, jobs):
    """("rerun" or "leave", why), from the jobs of one attempt alone."""
    never, blocking = [], []
    for job in jobs:
        conclusion, name = job.get("conclusion"), job.get("name")
        if job.get("status") == "completed":
            if conclusion in ("success", "skipped"):
                continue
            if conclusion == "failure" and name in AGGREGATES:
                continue
            if never_started(repo, job):
                never.append(name)
                continue
        blocking.append(f"{name} ({conclusion})")
    if blocking:
        return "leave", "not only jobs that never started: " + "; ".join(blocking)
    if not never:
        return "leave", "no job ended because no runner took it"
    return "rerun", "no hosted runner took: " + "; ".join(never)


def elapsed_seconds(run):
    """From the run's creation to its last update, as GitHub reports them."""
    try:
        created, updated = (
            datetime.datetime.strptime(run[key], "%Y-%m-%dT%H:%M:%SZ") for key in ("created_at", "updated_at")
        )
    except (KeyError, TypeError, ValueError) as err:
        raise ApiError(f"the run's times cannot be read ({err})") from err
    return int((updated - created).total_seconds())


def replaced(repo, run):
    """The newer run of the same workflow and pull request branch, or None."""
    if run.get("event") != "pull_request":
        return None
    path = (f"repos/{repo}/actions/workflows/{run['workflow_id']}/runs"
            f"?event=pull_request&branch={urllib.parse.quote(run['head_branch'], safe='')}&per_page={PER_PAGE}")
    answer = gh_json(path)
    if not isinstance(answer, dict) or not isinstance(answer.get("workflow_runs"), list):
        raise ApiError(f"{path}: no runs list")
    # a fork's branch can have the same name
    source = lambda r: (r.get("head_repository") or {}).get("full_name")
    newest = max((r["id"] for r in answer["workflow_runs"] if source(r) == source(run)), default=run["id"])
    return newest if newest > run["id"] else None


def past_limit(run):
    """Why the run gets no further attempt without a person, or None."""
    if run["run_attempt"] >= MAX_ATTEMPTS:
        return f"it is on attempt {run['run_attempt']} of at most {MAX_ATTEMPTS}"
    spent = elapsed_seconds(run)
    if spent >= MAX_ELAPSED_S:
        return f"it was created {spent // 60} minutes before its last update, at most {MAX_ELAPSED_S // 60}"
    return None


def say_again():
    """Tell the workflow that another attempt is certain."""
    if path := os.environ.get("GITHUB_OUTPUT"):
        with open(path, "a", encoding="utf-8") as out:
            out.write("again=true\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--repo", required=True)
    ap.add_argument("--run-id", required=True, type=int)
    ap.add_argument("--attempt", type=int)
    ap.add_argument("--apply", action="store_true")
    args = ap.parse_args()
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*/[A-Za-z0-9][A-Za-z0-9._-]*", args.repo):
        ap.error(f"{args.repo!r} is not OWNER/NAME")

    run = gh_json(f"repos/{args.repo}/actions/runs/{args.run_id}")
    attempt = run.get("run_attempt")
    if args.attempt is not None and (attempt or 0) > args.attempt:
        say_again()
    limit = None
    if run.get("status") != "completed" or run.get("conclusion") not in ("failure", "cancelled"):
        verdict, why = "leave", f"the run is {run.get('status')}, {run.get('conclusion')}"
    elif args.attempt not in (None, attempt):
        verdict, why = "leave", f"the run has moved on from attempt {args.attempt} to attempt {attempt}"
    else:
        verdict, why = judge_jobs(args.repo, read_jobs(args.repo, args.run_id, attempt))
        newer = replaced(args.repo, run) if verdict == "rerun" else None
        if newer:
            verdict, why = "leave", f"run {newer} has replaced it"
        limit = past_limit(run) if verdict == "rerun" else None
        if limit:
            verdict = "leave"
    print(f"run {args.run_id} attempt {attempt}: {verdict}: {why}")
    if limit:
        print(f"::error::Run {args.run_id} failed only because {why}, but {limit}: re-run it by hand")
        return 1
    if verdict == "rerun" and args.apply:
        gh_api("-X", "POST", f"repos/{args.repo}/actions/runs/{args.run_id}/rerun-failed-jobs", read=False)
        say_again()
        print(f"::notice::Re-ran the failed jobs of run {args.run_id} after attempt {attempt}: {why}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except ApiError as err:
        print(f"error: {err}", file=sys.stderr)
        sys.exit(1)
