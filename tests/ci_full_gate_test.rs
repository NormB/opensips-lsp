//! Release gate: a tag is released only when `CI full success` passed on
//! the tagged commit.
//!
//! A pull request does not build the macOS servers; ci-full.yml does, on
//! every push to `main`. `scripts/ci-full-gate.sh`, which the release
//! workflow's `verify` job runs, reads the commit's check runs and refuses
//! the tag unless that check passed there.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

const SHA: &str = "3efd78bfb7160017adee9bca1684322256b1d612";

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/ci-full-gate.sh")
}

/// One check run as the GitHub API returns it.
fn run(name: &str, app: &str, status: &str, conclusion: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "app": { "slug": app },
        "status": status,
        "conclusion": conclusion,
        "details_url": format!("https://github.com/o/r/actions/runs/1/job/{status}"),
    })
}

fn checks(runs: &[serde_json::Value]) -> String {
    serde_json::json!({ "total_count": runs.len(), "check_runs": runs }).to_string()
}

/// Runs `verdict` on `body`; returns the exit code and what it printed.
fn verdict(body: &str) -> (i32, String) {
    use std::io::Write;
    let mut child = Command::new("bash")
        .arg(script())
        .args(["verdict", SHA])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("bash runs");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(body.as_bytes())
        .expect("the check runs are written");
    let out = child.wait_with_output().expect("the gate finishes");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().expect("an exit code"), text)
}

const FULL: &str = "CI full success";
const ACTIONS: &str = "github-actions";

#[test]
fn a_passed_check_lets_the_tag_through() {
    let (code, out) = verdict(&checks(&[run(FULL, ACTIONS, "completed", Some("success"))]));
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("pass:"), "{out}");
}

#[test]
fn a_failed_check_refuses_the_tag_and_says_why() {
    let (code, out) = verdict(&checks(&[run(FULL, ACTIONS, "completed", Some("failure"))]));
    assert_eq!(code, 1, "{out}");
    assert!(
        out.starts_with("refuse:") && out.contains(SHA) && out.contains("failure"),
        "{out}"
    );
    assert!(
        out.contains("https://github.com/o/r/actions/runs/1"),
        "names the run: {out}"
    );
}

#[test]
fn a_rerun_that_passed_counts_over_the_attempt_that_failed() {
    let (code, out) = verdict(&checks(&[
        run(FULL, ACTIONS, "completed", Some("failure")),
        run(FULL, ACTIONS, "completed", Some("success")),
    ]));
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_running_or_missing_check_is_waited_for() {
    for body in [
        checks(&[]),
        checks(&[run(FULL, ACTIONS, "in_progress", None)]),
        checks(&[
            run(FULL, ACTIONS, "completed", Some("cancelled")),
            run(FULL, ACTIONS, "queued", None),
        ]),
    ] {
        let (code, out) = verdict(&body);
        assert_eq!(code, 3, "{body}: {out}");
        assert!(out.starts_with("wait:"), "{out}");
    }
}

#[test]
fn a_skipped_or_cancelled_check_is_not_a_pass() {
    for conclusion in ["skipped", "cancelled", "neutral", "timed_out"] {
        let (code, out) = verdict(&checks(&[run(
            FULL,
            ACTIONS,
            "completed",
            Some(conclusion),
        )]));
        assert_eq!(code, 1, "{conclusion}: {out}");
    }
}

#[test]
fn only_github_actions_own_check_of_that_name_counts() {
    let (code, out) = verdict(&checks(&[
        run("CI success", ACTIONS, "completed", Some("success")),
        run("CI / CI success", ACTIONS, "completed", Some("success")),
        run(FULL, "some-other-app", "completed", Some("success")),
    ]));
    assert_eq!(code, 3, "another check passed, not this one: {out}");
}

/// `wait` gives up at its deadline with the command that unblocks the
/// release; GitHub is stood in for by a `gh` on PATH.
#[test]
fn wait_refuses_at_the_deadline_and_says_what_to_run() {
    let scratch = common::Scratch::new("oslsp-ci-full-gate-wait");
    std::fs::create_dir_all(scratch.path()).expect("the scratch directory");
    let gh = scratch.path().join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/bin/sh\ncase \"$*\" in *'commits/{SHA}/check-runs'*) echo '{}' ;; *) exit 9 ;; esac\n",
            checks(&[run(FULL, ACTIONS, "in_progress", None)])
        ),
    )
    .expect("the stand-in gh");
    std::process::Command::new("chmod")
        .args(["+x"])
        .arg(&gh)
        .status()
        .expect("chmod runs");
    let path = format!(
        "{}:{}",
        scratch.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new("bash")
        .arg(script())
        .args(["wait", "o/r", SHA, "0"])
        .env("PATH", path)
        .output()
        .expect("bash runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("wait: CI full success is still running") && text.contains("has not passed"),
        "{text}"
    );
    assert!(text.contains("Run ci-full.yml"), "{text}");
}

/// The gate looks for the check by name, so the name in ci-full.yml and
/// the one the gate reads must stay the same, and the release must run
/// the gate before it builds anything.
#[test]
fn the_release_waits_for_the_check_ci_full_yml_reports() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let full =
        std::fs::read_to_string(root.join(".github/workflows/ci-full.yml")).expect("ci-full.yml");
    assert!(
        full.contains(&format!("    name: {FULL}\n")),
        "ci-full.yml reports `{FULL}`"
    );
    let gate = std::fs::read_to_string(script()).expect("the gate");
    assert!(
        gate.contains(&format!("check=\"{FULL}\""))
            && gate.contains("check_name=CI%20full%20success"),
        "the gate reads `{FULL}`"
    );
    let release =
        std::fs::read_to_string(root.join(".github/workflows/release.yml")).expect("release.yml");
    let (_, verify) = release.split_once("\n  verify:").expect("a `verify` job");
    let verify = verify.split("\n  server:").next().unwrap_or(verify);
    assert!(
        verify.contains("scripts/ci-full-gate.sh wait \"$GITHUB_REPOSITORY\" \"$GITHUB_SHA\""),
        "the verify job runs the gate on the tagged commit"
    );
    assert!(
        verify.contains("checks: read"),
        "the verify job may read check runs"
    );
}
