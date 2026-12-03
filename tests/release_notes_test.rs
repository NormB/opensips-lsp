//! Release gate: a release is cut only when it changes something a
//! user gets.
//!
//! Every release asks each extension user to download an update. A
//! release whose changelog section says "no behavior change" asks that
//! for nothing, so `scripts/release-notes.sh`, which the release
//! workflow's `verify` job runs on the pushed tag, refuses one. It also
//! refuses a tag with no section at all: the marketplace "Changes" tab
//! would show the previous release.

mod common;

use std::path::Path;
use std::process::Command;

/// Runs the gate on `changelog` for `version`, and returns whether it
/// accepted and what it printed.
fn gate(tag: &str, version: &str, changelog: &str) -> (bool, String) {
    let scratch = common::Scratch::new(&format!("oslsp-release-notes-{tag}"));
    std::fs::create_dir_all(scratch.path()).expect("the scratch directory");
    let file = scratch.path().join("CHANGELOG.md");
    std::fs::write(&file, changelog).expect("the fixture is written");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/release-notes.sh");
    let out = Command::new("bash")
        .arg(&script)
        .arg(version)
        .arg(&file)
        .output()
        .expect("bash runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

/// A changelog with a 1.2.0 section holding `entry`, above an older
/// 1.1.0 section that says there was no behavior change.
fn changelog(entry: &str) -> String {
    format!(
        "# Changelog\n\n## [1.2.0] — 2026-12-03\n\n### Fixed\n\n{entry}\n\n\
         ## [1.1.0] — 2026-11-01\n\n### Changed\n\n\
         - **No behavior change: a release of the current source.**\n  - Effect: none.\n"
    )
}

#[test]
fn a_section_with_a_change_is_accepted() {
    let (ok, out) = gate(
        "ok",
        "1.2.0",
        &changelog("- **Hover shows the module's version.**\n  - Effect: you see it."),
    );
    assert!(ok, "refused a release with a change: {out}");
}

#[test]
fn a_section_saying_no_behavior_change_is_refused() {
    for (tag, entry) in [
        (
            "us",
            "- **No behavior change: a rebuild.**\n  - Effect: none.",
        ),
        (
            "uk",
            "- **A rebuild; no behaviour change.**\n  - Effect: none.",
        ),
        (
            "sub",
            "- **Built with foo 1.2.**\n  - Effect: no Behavior Change for you.",
        ),
    ] {
        let (ok, out) = gate(tag, "1.2.0", &changelog(entry));
        assert!(!ok, "{tag}: accepted a release that changes nothing");
        assert!(
            out.contains("no behavior change"),
            "{tag}: the refusal does not say why: {out}"
        );
    }
}

#[test]
fn the_phrase_in_an_older_section_does_not_count() {
    let (ok, out) = gate(
        "older",
        "1.2.0",
        &changelog("- **Completion offers `xlog` levels.**\n  - Effect: fewer typos."),
    );
    assert!(ok, "an older section's text refused this release: {out}");
}

#[test]
fn a_tag_with_no_section_is_refused() {
    let (ok, out) = gate(
        "missing",
        "1.3.0",
        &changelog("- **A fix.**\n  - Effect: x."),
    );
    assert!(!ok, "accepted a tag the changelog does not describe");
    assert!(
        out.contains("has no '## [1.3.0]' section"),
        "the refusal does not say why: {out}"
    );
}

#[test]
fn a_version_is_matched_whole() {
    // 1.2.0 must not match the section of 1.2.01 or 11.2.0
    let text = "# Changelog\n\n## [11.2.0] — 2026-12-03\n\n- **x**\n  - Effect: y.\n";
    let (ok, _) = gate("whole", "1.2.0", text);
    assert!(!ok, "1.2.0 matched the section of 11.2.0");
}

/// The release workflow runs the gate on the pushed tag, before any
/// artefact is built.
#[test]
fn the_release_workflow_runs_the_gate() {
    let yml = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/release.yml"),
    )
    .expect("release.yml");
    let (_, verify) = yml.split_once("\n  verify:").expect("a `verify` job");
    let verify = verify.split("\n  server:").next().unwrap_or(verify);
    assert!(
        verify.contains("scripts/release-notes.sh \"$tag\" client/CHANGELOG.md"),
        "the verify job does not run scripts/release-notes.sh on the tag"
    );
}
