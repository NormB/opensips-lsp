#!/usr/bin/env python3
"""The release files that release-build.yml builds once and a tag publishes.

    release-build.py describe --what WHAT --tag vX.Y.Z DIR
    release-build.py find --repo OWNER/NAME --sha COMMIT
    release-build.py check --what WHAT --tag vX.Y.Z --commit ID [--run ID] DIR

WHAT is `files` (Linux, Windows and the universal extension) or `macos`. The
version pull request builds both from its head commit, and a pull request is
squashed onto main, so the tagged commit is another commit with the same tree.

`describe` writes DIR/BUILD.json where the files were built: the commit, its
tree, the tag they are named for and the sha256 of each. It refuses a DIR that
does not hold exactly the files `expected` names.

`find` decides what the tag's run can take over instead of doing it again, and
writes it to GITHUB_OUTPUT:

    head     the head commit of the pull request merged as COMMIT
    tested   `true` when `CI success` passed on it
    files    the run whose `release-files` can be published
    macos    the run whose `release-files-macos` can be published

A value is empty (`tested` is `false`) when there is nothing to take over, and
when GitHub does not answer: the tag's run then tests or builds by itself. That
is slower and never wrong. The rules:

  - COMMIT is the merge of one pull request, whose branch is in this repository;
    nothing a fork ran counts.
  - The head's tree is COMMIT's tree, and the head contains COMMIT's parent, so
    what ran on the pull request ran on this tree.
  - A run is the pull request's when its event is `pull_request` and it ran on the
    head commit, from the head branch. (GitHub empties a run's `pull_requests`
    after the merge.) If another pull request offered the same head to another
    branch than main, the tests may be of that merge, and prove nothing here;
    the files are built from the head itself.
  - Of those runs the newest counts, and of that run its latest attempt. The job must have ended `success`; skipped is
    not success.
  - The artifact was made while that job ran. A run started again can be green
    and still hold the files of an attempt that failed.

`find` refuses, with the command that repairs it, a COMMIT that main does not
contain.

`check` compares what was downloaded with BUILD.json: the commit, the tree of
this checkout, the tag, and exactly the expected files with their sha256.

Exit 0 when it did what it was asked, 1 when it refuses, 2 for wrong arguments.
tests/release_build_test.rs drives it with a `gh` on PATH.
"""

import argparse
import hashlib
import json
import os
import pathlib
import subprocess
import sys
import time
import tomllib
import urllib.parse

ROOT = pathlib.Path(__file__).resolve().parent.parent
MANIFEST = "BUILD.json"
CI = ("ci.yml", "CI success")
BUILD = "release-build.yml"
# What release-build.yml leaves: the job that is green only when every build
# before it was, and the artifact that job uploads.
SOURCES = {
    "files": ("Linux and Windows files", "release-files"),
    "macos": ("macOS files", "release-files-macos"),
}
RETRY_DELAYS = [int(s) for s in os.environ.get("RELEASE_BUILD_RETRY_DELAYS", "5,15,45").split(",")]


class Unknown(Exception):
    """GitHub did not answer, or not in the shape that was expected."""


def ask(path):
    waits = list(RETRY_DELAYS)
    while True:
        out = subprocess.run(["gh", "api", path], capture_output=True, text=True)
        if out.returncode == 0:
            try:
                return json.loads(out.stdout)
            except json.JSONDecodeError as err:
                raise Unknown(f"{path}: not JSON ({err})") from err
        if not waits or "HTTP 404" in out.stderr:
            raise Unknown(f"gh api {path}: {out.stderr.strip()}")
        time.sleep(waits.pop(0))


def git(*args):
    return subprocess.run(["git", "-C", str(ROOT), *args], capture_output=True, text=True, check=True).stdout.strip()


def expected(what, tag):
    """The names of the files of a release, without the manifest."""
    name = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["name"]
    server, extension = f"{name}-{tag}", f"{name}-ext-{tag}"
    if what == "macos":
        return {f"{server}-{arch}-darwin.tar.gz" for arch in ("aarch64", "x86_64")} | {
            f"{extension}-darwin-{arch}.vsix" for arch in ("arm64", "x64")}
    return ({f"{server}-{arch}-linux-gnu.tar.gz" for arch in ("aarch64", "x86_64")}
            | {f"{server}-{arch}-windows.zip" for arch in ("aarch64", "x86_64")}
            | {f"{extension}-{system}-{arch}.vsix" for system in ("linux", "win32") for arch in ("arm64", "x64")}
            | {f"{extension}.vsix"})


def sums(directory):
    return {p.name: hashlib.sha256(p.read_bytes()).hexdigest()
            for p in sorted(directory.iterdir()) if p.is_file() and p.name != MANIFEST}


def incomplete(what, tag, names):
    """What DIR lacks or has too much, as lines."""
    want = expected(what, tag)
    return [f"{n} is missing" for n in sorted(want - set(names))] + [
        f"{n} is not a file of this release" for n in sorted(set(names) - want)]


def problems(what, tag, commit, tree, directory):
    try:
        said = json.loads((directory / MANIFEST).read_text(encoding="utf-8"))
        listed = dict(said["files"])
        named = {key: said[key] for key in ("what", "tag", "commit", "tree")}
    except (OSError, ValueError, KeyError, TypeError) as err:
        return [f"{MANIFEST} cannot be read: {err}"]
    want = {"what": what, "tag": tag, "commit": commit, "tree": tree}
    found = [f"{MANIFEST} names the {key} {named[key]}, not {want[key]}" for key in want if named[key] != want[key]]
    there = sums(directory)
    found += incomplete(what, tag, there)
    found += [f"{n} has the sha256 {there[n]}, and its build wrote {listed.get(n)}"
              for n in sorted(there) if there[n] != listed.get(n)]
    return found


def merged_as(repo, commit):
    """The pull request merged as COMMIT, or None; and why."""
    merged = [p for p in ask(f"repos/{repo}/commits/{commit}/pulls")
              if p["merged_at"] and p["merge_commit_sha"] == commit and p["base"]["ref"] == "main"]
    if len(merged) != 1:
        return None, f"no pull request was merged as {commit}"
    number, head = merged[0]["number"], merged[0]["head"]
    if (head["repo"] or {}).get("full_name") != repo:
        return None, f"#{number} came from a fork"
    tagged = ask(f"repos/{repo}/git/commits/{commit}")
    if ask(f"repos/{repo}/git/commits/{head['sha']}")["tree"]["sha"] != tagged["tree"]["sha"]:
        return None, f"the head of #{number} has another tree than {commit}"
    before = tagged["parents"][0]["sha"]
    if ask(f"repos/{repo}/compare/{before}...{head['sha']}?per_page=1")["status"] != "ahead":
        return None, f"#{number} was not up to date with main when it was merged"
    return merged[0], f"#{number} was merged as {commit}; its head {head['sha']} has the same tree"


def offered_elsewhere(repo, pull):
    """Why a test run on the head may be of another merge than into main, or None."""
    owner, branch = repo.split("/")[0], urllib.parse.quote(pull["head"]["ref"], safe="")
    for other in ask(f"repos/{repo}/pulls?state=all&head={owner}:{branch}&per_page=100"):
        if other["head"]["sha"] == pull["head"]["sha"] and other["base"]["ref"] != "main":
            return f"#{other['number']} offered the same head to {other['base']['ref']}"
    return None


def newest_run(repo, workflow, pull):
    head = pull["head"]["sha"]
    runs = ask(f"repos/{repo}/actions/workflows/{workflow}/runs?event=pull_request&head_sha={head}&per_page=100")
    ours = [r["id"] for r in runs["workflow_runs"]
            if r["event"] == "pull_request" and r["head_sha"] == head and r["head_branch"] == pull["head"]["ref"]
            and r["path"].split("@")[0] == f".github/workflows/{workflow}"
            and (r["head_repository"] or {}).get("full_name") == repo]
    return max(ours, default=None)


def not_passed(jobs, name):
    """(why the job NAME did not pass, or None; the job)."""
    named = [j for j in jobs if j["name"] == name]
    if [j["conclusion"] for j in named] != ["success"]:
        return f"{name} is {', '.join(str(j['conclusion']) for j in named) or 'missing'}", None
    return None, named[0]


def not_left(artifacts, name, job):
    """Why the newest artifact NAME is not what JOB left when it passed, or None."""
    kept = sorted((a["created_at"], a["expired"]) for a in artifacts if a["name"] == name)
    if not kept or kept[-1][1]:
        return f"GitHub does not keep {name}"
    if not job["started_at"] <= kept[-1][0] <= job["completed_at"]:
        return f"{name} is not of the attempt in which {job['name']} passed"
    return None


def find(repo, commit):
    """What can be taken over: head, tested, files, macos. Prints why."""
    out = {"head": "", "tested": "false", "files": "", "macos": ""}
    try:
        pull, why = merged_as(repo, commit)
        print(why)
        if not pull:
            return out
        out["head"] = pull["head"]["sha"]
        jobs_of = lambda run: ask(f"repos/{repo}/actions/runs/{run}/jobs?per_page=100")["jobs"]
        run = newest_run(repo, CI[0], pull)
        why = not_passed(jobs_of(run), CI[1])[0] if run else f"{CI[0]} did not run on it"
        why = why or offered_elsewhere(repo, pull)
        out["tested"] = "false" if why else "true"
        print(f"tests: {why or f'{CI[1]} passed in run {run}'}")
        run = newest_run(repo, BUILD, pull)
        if not run:
            print(f"files: {BUILD} did not run on it")
            return out
        jobs = jobs_of(run)
        artifacts = ask(f"repos/{repo}/actions/runs/{run}/artifacts?per_page=100")["artifacts"]
        for what, (gate, artifact) in SOURCES.items():
            why, job = not_passed(jobs, gate)
            why = why or not_left(artifacts, artifact, job)
            out[what] = "" if why else run
            print(f"{what}: {why or f'run {run} built them'}")
    except (Unknown, KeyError, TypeError, IndexError) as err:
        print(f"GitHub could not be read: {err}")
    return out


def not_on_main(repo, commit):
    """Why COMMIT is not taken for one of main's, or None."""
    try:
        state = ask(f"repos/{repo}/compare/main...{commit}?per_page=1")["status"]
    except (Unknown, KeyError, TypeError) as err:
        return (f"GitHub did not say whether main contains {commit} ({err}); ask again: "
                f"gh run rerun {os.environ.get('GITHUB_RUN_ID', '<run>')} --failed --repo {repo}")
    if state in ("behind", "identical"):
        return None
    return (f"main does not contain {commit} ({state}); take the tag back and tag the merged commit: "
            f"git push origin :refs/tags/{os.environ.get('GITHUB_REF_NAME', '<tag>')}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="command", required=True)
    for command in ("describe", "check"):
        p = sub.add_parser(command)
        p.add_argument("--what", required=True, choices=sorted(SOURCES))
        p.add_argument("--tag", required=True)
        p.add_argument("dir", type=pathlib.Path)
        if command == "check":
            p.add_argument("--commit", required=True)
            p.add_argument("--run")
    p = sub.add_parser("find")
    p.add_argument("--repo", required=True)
    p.add_argument("--sha", required=True)
    args = ap.parse_args()

    if args.command == "find":
        why = not_on_main(args.repo, args.sha)
        if why:
            print(f"::error::{why}")
            return 1
        out = find(args.repo, args.sha)
        if out["tested"] != "true" or not out["files"]:
            print("::notice::This run does by itself what the pull request did not prove; see the lines above")
        with open(os.environ.get("GITHUB_OUTPUT", os.devnull), "a", encoding="utf-8") as to:
            to.writelines(f"{key}={value}\n" for key, value in out.items())
        return 0

    tree = git("rev-parse", "HEAD^{tree}")
    if args.command == "describe":
        files = sums(args.dir)
        bad = incomplete(args.what, args.tag, files)
        if not bad:
            said = {"what": args.what, "tag": args.tag, "commit": git("rev-parse", "HEAD"), "tree": tree, "files": files}
            (args.dir / MANIFEST).write_text(json.dumps(said, indent=2) + "\n", encoding="utf-8")
            print(json.dumps(said, indent=2))
    else:
        bad = problems(args.what, args.tag, args.commit, tree, args.dir)
        if bad and args.run:
            bad.append(f"build them again: gh run rerun {args.run}; when it is green, start this job again")
        if not bad:
            print(f"the {args.what} files are those built from {args.commit}, whose tree {tree} is the tagged one")
    for line in bad:
        print(f"::error::{line}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
