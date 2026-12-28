//! An issue such as "Nightly CI full failed" is opened once, names each failed run
//! once, and is closed by the next run that passes.
//!
//! `scripts/report-issue.sh` is driven with a `gh` on PATH that keeps what
//! it was asked to change.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const RUN: &str = "https://github.com/o/r/actions/runs/5";

/// Runs the script; `open` is the open issue's body, if there is one.
/// Returns the exit code and the requests that change something.
fn report(outcome: &str, open: Option<&str>) -> (i32, String) {
    let dir = common::Scratch::numbered_dir("report-issue");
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
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/report-issue.sh"))
        .args([outcome, "It failed", &format!("run on abc: {RUN}")])
        .env("PATH", path)
        .env("GITHUB_REPOSITORY", "o/r")
        .output()
        .expect("bash runs");
    let changes = std::fs::read_to_string(at.join("changes")).unwrap_or_default();
    (out.status.code().expect("an exit code"), changes)
}

#[test]
fn the_first_failure_opens_the_issue() {
    let (code, changes) = report("failed", None);
    assert_eq!(code, 0);
    assert!(
        changes.starts_with("issue create ") && changes.contains("It failed"),
        "{changes}"
    );
    assert!(changes.contains(RUN), "{changes}");
}

#[test]
fn another_failed_run_is_added_and_the_same_run_is_not() {
    let (code, changes) = report("failed", Some("run on 123: x"));
    assert_eq!(code, 0);
    assert!(changes.starts_with("issue comment 157 "), "{changes}");
    let same = format!("run on abc: {RUN}");
    let (code, changes) = report("failed", Some(&same));
    assert_eq!((code, changes.as_str()), (0, ""));
}

#[test]
fn a_run_that_passes_closes_the_issue_when_there_is_one() {
    let (code, changes) = report("passed", Some("x"));
    assert_eq!(code, 0);
    assert!(
        changes.starts_with("issue close 157 ") && changes.contains(RUN),
        "{changes}"
    );
    let (code, changes) = report("passed", None);
    assert_eq!((code, changes.as_str()), (0, ""));
}

#[test]
fn another_word_is_refused() {
    assert_eq!(report("maybe", None), (2, String::new()));
}

/// Every call names the run, so that a person finds it. A night is filed by
/// one workflow and closed by another, under the same title.
#[test]
fn the_workflows_report_the_night_and_the_macos_files() {
    let read = |file: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows");
        std::fs::read_to_string(path.join(file)).expect(file)
    };
    for (file, failed, passed) in [
        ("rerun-not-acquired.yml", 1, 0),
        ("ci-full.yml", 0, 1),
        ("release.yml", 1, 1),
    ] {
        let yml = read(file);
        let calls = |outcome: &str| {
            yml.matches(&format!("scripts/report-issue.sh {outcome} "))
                .count()
        };
        assert_eq!(
            (calls("failed"), calls("passed")),
            (failed, passed),
            "{file}"
        );
        assert_eq!(
            yml.matches("$RUN").count(),
            failed + passed,
            "{file} names the run"
        );
    }
    for file in ["rerun-not-acquired.yml", "ci-full.yml"] {
        assert!(
            read(file).contains(" \"Nightly CI full failed\"\n"),
            "{file} names the night's issue"
        );
    }
}
