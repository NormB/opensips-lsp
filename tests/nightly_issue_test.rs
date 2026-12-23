//! The issue "Nightly CI full failed" is opened once, names each failed run
//! once, and is closed by the next run that passes.
//!
//! `scripts/nightly-issue.sh` is driven with a `gh` on PATH that keeps what
//! it was asked to change.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const RUN: &str = "https://github.com/o/r/actions/runs/5";

/// Runs the script; `open` is the open issue's body, if there is one.
/// Returns the exit code and the requests that change something.
fn nightly(outcome: &str, open: Option<&str>) -> (i32, String) {
    let dir = common::Scratch::numbered_dir("nightly-issue");
    let at = dir.path();
    std::fs::write(at.join("number"), if open.is_some() { "157\n" } else { "" }).expect("number");
    std::fs::write(at.join("body"), open.unwrap_or("")).expect("body");
    let gh = at.join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/usr/bin/env bash\ncd '{}'\ncase \"$2\" in\n\
             list) cat number ;;\nview) cat body ;;\n*) echo \"$*\" >>changes ;;\nesac\n",
            at.display()
        ),
    )
    .expect("the stand-in gh");
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let path = format!("{}:{}", at.display(), std::env::var("PATH").expect("PATH"));
    let out = Command::new("bash")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/nightly-issue.sh"))
        .arg(outcome)
        .env("PATH", path)
        .env("GITHUB_REPOSITORY", "o/r")
        .env("GITHUB_SHA", "abc")
        .env("RUN", RUN)
        .output()
        .expect("bash runs");
    let changes = std::fs::read_to_string(at.join("changes")).unwrap_or_default();
    (out.status.code().expect("an exit code"), changes)
}

#[test]
fn the_first_failure_opens_the_issue() {
    let (code, changes) = nightly("failed", None);
    assert_eq!(code, 0);
    assert!(changes.starts_with("issue create "), "{changes}");
    assert!(changes.contains(RUN), "{changes}");
}

#[test]
fn another_failed_run_is_added_and_the_same_run_is_not() {
    let (code, changes) = nightly("failed", Some("The nightly CI full run on 123 failed: x"));
    assert_eq!(code, 0);
    assert!(changes.starts_with("issue comment 157 "), "{changes}");
    let same = format!("The nightly CI full run on abc failed: {RUN}");
    let (code, changes) = nightly("failed", Some(&same));
    assert_eq!((code, changes.as_str()), (0, ""));
}

#[test]
fn a_run_that_passes_closes_the_issue_when_there_is_one() {
    let (code, changes) = nightly("passed", Some("x"));
    assert_eq!(code, 0);
    assert!(
        changes.starts_with("issue close 157 ") && changes.contains(RUN),
        "{changes}"
    );
    let (code, changes) = nightly("passed", None);
    assert_eq!((code, changes.as_str()), (0, ""));
}

#[test]
fn another_word_is_refused() {
    assert_eq!(nightly("maybe", None), (2, String::new()));
}
