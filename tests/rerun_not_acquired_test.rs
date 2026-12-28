//! A run that failed only because no hosted runner took a job is re-run;
//! any other failure is left for a person.
//!
//! `scripts/rerun-not-acquired.py` decides, and is driven here with a `gh`
//! on PATH that answers from files. tests/fixtures/not_acquired holds what
//! GitHub answered for the nightly run of 2026-12-18, where neither macOS
//! job was taken.

mod common;

use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const RUN: u64 = 77;

fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/not_acquired")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).expect(name)).expect(name)
}

/// One attempt of a run as GitHub describes it.
struct Case {
    run: Value,
    jobs: Value,
    annotations: Value,
    /// The newest run of the same workflow and branch.
    newest: u64,
    newest_from: &'static str,
    /// What the stand-in `gh` does before it answers.
    first: &'static str,
}

impl Case {
    fn captured() -> Self {
        Case {
            run: json!({
                "status": "completed", "conclusion": "failure", "run_attempt": 1,
                "created_at": "2026-12-18T10:40:36Z", "updated_at": "2026-12-18T11:10:28Z",
            }),
            jobs: fixture("jobs.json"),
            annotations: fixture("annotations.json"),
            newest: RUN,
            newest_from: "o/r",
            first: "",
        }
    }

    fn job(&mut self, name: &str) -> &mut Value {
        self.jobs["jobs"]
            .as_array_mut()
            .expect("jobs")
            .iter_mut()
            .find(|job| job["name"] == name)
            .expect(name)
    }

    /// Exit code, output, and the requests that change something.
    fn decide(&self, args: &[&str]) -> (i32, String, String) {
        let (code, text, posts, _) = self.run_script(args);
        (code, text, posts)
    }

    /// What `decide` gives, and what was written to GITHUB_OUTPUT.
    fn run_script(&self, args: &[&str]) -> (i32, String, String, String) {
        let dir = common::Scratch::numbered_dir("not-acquired");
        let at = dir.path();
        for (name, body) in [
            ("run", &self.run),
            ("jobs", &self.jobs),
            ("annotations", &self.annotations),
            (
                "newer",
                &json!({ "workflow_runs": [{ "id": RUN, "head_repository": { "full_name": "o/r" } },
                    { "id": self.newest, "head_repository": { "full_name": self.newest_from } }] }),
            ),
        ] {
            std::fs::write(at.join(name), body.to_string()).expect(name);
        }
        let gh = at.join("gh");
        std::fs::write(
            &gh,
            format!(
                "#!/usr/bin/env bash\ncd '{}'\n{}\ncase \"$*\" in\n\
                 *POST*) echo \"$*\" >>posts ;;\n\
                 */workflows/9/runs*branch=fix%2Fx*) cat newer ;;\n\
                 */jobs*) cat jobs ;;\n\
                 */annotations*) cat annotations ;;\n\
                 *) cat run ;;\nesac\n",
                at.display(),
                self.first
            ),
        )
        .expect("the stand-in gh");
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("executable");
        let path = format!("{}:{}", at.display(), std::env::var("PATH").expect("PATH"));
        let out = Command::new("python3")
            .arg("-I")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/rerun-not-acquired.py"))
            .args(["--repo", "o/r", "--run-id", &RUN.to_string()])
            .args(args)
            .env("PATH", path)
            .env("GITHUB_OUTPUT", at.join("output"))
            .env("RERUN_RETRY_DELAYS", "0,0")
            .output()
            .expect("python3 runs");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let read = |name: &str| std::fs::read_to_string(at.join(name)).unwrap_or_default();
        let code = out.status.code().expect("an exit code");
        (code, text, read("posts"), read("output"))
    }

    fn assert_left(&self, why: &str) {
        let (code, out, posts) = self.decide(&["--apply"]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("leave") && out.contains(why), "{why}: {out}");
        assert!(posts.is_empty(), "nothing may be re-run: {posts}");
    }
}

#[test]
fn the_captured_nightly_failure_is_rerun_once() {
    let (code, out, posts) = Case::captured().decide(&["--attempt", "1", "--apply"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        posts.trim(),
        "api -X POST repos/o/r/actions/runs/77/rerun-failed-jobs"
    );
    assert!(out.contains("macOS server (x86_64)"), "{out}");
}

#[test]
fn without_apply_nothing_is_rerun() {
    let (code, out, posts) = Case::captured().decide(&[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("rerun") && posts.is_empty(), "{out}{posts}");
}

/// The runs of one pull request share a concurrency group, and the one that
/// starts last cancels the others: a re-run of an old one would stop the run
/// of the newest push.
#[test]
fn a_run_that_a_newer_push_replaced_is_left() {
    let mut case = Case::captured();
    case.run["id"] = json!(RUN);
    case.run["workflow_id"] = json!(9);
    case.run["event"] = json!("pull_request");
    case.run["head_branch"] = json!("fix/x");
    case.run["head_repository"] = json!({ "full_name": "o/r" });
    let (code, out, posts) = case.decide(&["--apply"]);
    assert!(
        code == 0 && !posts.is_empty(),
        "the newest run is re-run: {out}"
    );
    case.newest = RUN + 1;
    case.assert_left("run 78 has replaced it");
    // a fork's branch of the same name is another pull request
    case.newest_from = "someone/r";
    let (code, out, posts) = case.decide(&["--apply"]);
    assert!(
        code == 0 && !posts.is_empty(),
        "a fork replaces nothing: {out}"
    );
}

#[test]
fn a_job_that_failed_blocks_the_rerun_although_the_aggregate_may_fail() {
    let mut case = Case::captured();
    case.job("CI / fuzz cfg")["conclusion"] = json!("failure");
    case.job("CI / CI success")["conclusion"] = json!("failure");
    case.assert_left("CI / fuzz cfg");
}

#[test]
fn an_aggregate_that_failed_alone_is_not_a_reason_to_rerun() {
    let mut case = Case::captured();
    for name in ["macOS server (x86_64)", "macOS server (aarch64)"] {
        case.job(name)["conclusion"] = json!("success");
    }
    case.assert_left("no job ended because no runner took it");
}

#[test]
fn a_job_cancelled_after_it_started_is_left() {
    let mut case = Case::captured();
    case.job("macOS server (x86_64)")["steps"] = json!([{ "name": "Set up job", "number": 1 }]);
    case.assert_left("macOS server (x86_64)");
}

#[test]
fn a_job_a_person_cancelled_in_the_queue_is_left() {
    let mut case = Case::captured();
    case.annotations = json!([{ "message": "The run was canceled by @someone." }]);
    case.assert_left("macOS server (x86_64)");
}

#[test]
fn a_run_that_passed_is_still_running_or_moved_on_is_left() {
    let mut case = Case::captured();
    case.run["conclusion"] = json!("success");
    case.assert_left("success");
    let mut case = Case::captured();
    case.run["status"] = json!("in_progress");
    case.assert_left("in_progress");
    let mut case = Case::captured();
    case.run["run_attempt"] = json!(2);
    let (code, out, posts) = case.decide(&["--attempt", "1", "--apply"]);
    assert_eq!((code, posts.as_str()), (0, ""), "{out}");
    assert!(
        out.contains("moved on from attempt 1 to attempt 2"),
        "{out}"
    );
}

#[test]
fn a_run_past_its_limit_fails_so_that_a_person_hears_of_it() {
    for (key, value) in [
        ("run_attempt", json!(25)),
        ("updated_at", json!("2026-12-18T16:40:36Z")),
    ] {
        let mut case = Case::captured();
        case.run[key] = value;
        let (code, out, posts) = case.decide(&["--apply"]);
        assert_eq!(code, 1, "{key}: {out}");
        assert!(
            out.contains("::error::") && posts.is_empty(),
            "{key}: {out}"
        );
    }
}

#[test]
fn a_read_is_retried_on_a_5xx_and_not_on_a_4xx() {
    let mut case = Case::captured();
    case.first = "[ -e seen ] || { touch seen; echo 'gh: HTTP 502' >&2; exit 1; }";
    let (code, out, posts) = case.decide(&["--apply"]);
    assert_eq!(code, 0, "{out}");
    assert!(!posts.is_empty(), "the retried read leads to the re-run");
    case.first = "[ -e seen ] || { touch seen; echo 'gh: HTTP 404' >&2; exit 1; }";
    let (code, out, posts) = case.decide(&["--apply"]);
    assert_eq!((code, posts.as_str()), (1, ""), "{out}");
}

#[test]
fn a_refused_rerun_is_made_once_and_fails() {
    let mut case = Case::captured();
    case.first =
        "case \"$*\" in *POST*) echo \"$*\" >>posts; echo 'gh: HTTP 502' >&2; exit 1 ;; esac";
    let (code, out, posts) = case.decide(&["--apply"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(posts.lines().count(), 1, "{posts}");
}

/// rerun-not-acquired.yml files a failed night unless it reads `again=true`,
/// so the script writes that only when another attempt is certain.
#[test]
fn again_is_written_only_when_another_attempt_is_certain() {
    let captured = Case::captured;
    let changed = |change: fn(&mut Case)| {
        let mut case = captured();
        change(&mut case);
        case
    };
    let apply = ["--attempt", "1", "--apply"];
    for (what, case) in [
        ("it was started here", captured()),
        (
            "it was started before",
            changed(|c| c.run["run_attempt"] = json!(2)),
        ),
        (
            "it runs already",
            changed(|c| {
                c.run["run_attempt"] = json!(2);
                c.run["status"] = json!("in_progress");
                c.run["conclusion"] = json!(null);
            }),
        ),
    ] {
        let (code, out, _, wrote) = case.run_script(&apply);
        assert_eq!((code, wrote.as_str()), (0, "again=true\n"), "{what}: {out}");
    }
    for (what, case) in [
        (
            "a job failed by itself",
            changed(|c| c.job("CI / fuzz cfg")["conclusion"] = json!("failure")),
        ),
        (
            "the run is past its limit",
            changed(|c| c.run["updated_at"] = json!("2026-12-18T16:40:36Z")),
        ),
        (
            "the re-run is refused",
            changed(|c| c.first = "case \"$*\" in *POST*) echo 'gh: HTTP 403' >&2; exit 1 ;; esac"),
        ),
        (
            "GitHub cannot be read",
            changed(|c| c.first = "echo 'gh: HTTP 502' >&2; exit 1"),
        ),
        (
            "GitHub answers with an older attempt",
            changed(|c| c.run["run_attempt"] = json!(0)),
        ),
    ] {
        let (_, out, _, wrote) = case.run_script(&apply);
        assert_eq!(wrote, "", "{what}: {out}");
    }
    let (_, out, _, wrote) = captured().run_script(&[]);
    assert_eq!(wrote, "", "nothing was started: {out}");
}

/// Only the workflow that runs after a night knows whether another attempt
/// comes, so it files the night, and ci-full.yml only closes the issue.
#[test]
fn a_failed_night_is_filed_only_when_no_further_attempt_comes() {
    let read = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows");
        std::fs::read_to_string(path.join(name)).expect(name)
    };
    let night = read("ci-full.yml");
    assert!(
        night.contains("-issue.sh passed") && !night.contains("-issue.sh failed"),
        "ci-full.yml closes the issue and never files it"
    );
    let watcher = read("rerun-not-acquired.yml");
    let (before, step) = watcher
        .split_once("      - name: File the failed night\n")
        .expect("the step that files the night");
    assert!(
        before.contains("      - id: decide\n"),
        "the decision has an id"
    );
    let (condition, rest) = step.split_once("        env:\n").expect("env");
    let condition = condition.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(
        condition,
        "if: >- ${{ !cancelled() && github.event_name == 'workflow_run' \
         && github.event.workflow_run.name == 'CI full' \
         && github.event.workflow_run.event == 'schedule' \
         && github.event.workflow_run.head_branch == 'main' \
         && steps.decide.outputs.again != 'true' }}"
    );
    let (env, command) = rest.split_once("        run: ").expect("run");
    for value in ["workflow_run.head_sha }}", "workflow_run.html_url }}"] {
        assert!(env.contains(value), "it names the failed run: {value}");
    }
    assert!(
        command.contains("-issue.sh failed") && !command.contains("${{"),
        "the values reach the shell through env: {command}"
    );
}

/// The script names the aggregates by their job names, and the workflow
/// names the workflows it watches by theirs.
#[test]
fn the_names_are_the_workflows_own() {
    let read = |path: &str| {
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).expect(path)
    };
    let script = read("scripts/rerun-not-acquired.py");
    let watcher = read(".github/workflows/rerun-not-acquired.yml");
    for (file, workflow, aggregate) in [
        ("ci.yml", "CI", Some("CI success")),
        ("ci-full.yml", "CI full", Some("CI full success")),
        ("release-build.yml", "Release build", None),
        ("release.yml", "Release", None),
    ] {
        let text = read(&format!(".github/workflows/{file}"));
        assert!(text.starts_with(&format!("name: {workflow}\n")), "{file}");
        if let Some(name) = aggregate {
            assert!(text.contains(&format!("    name: {name}\n")), "{file}");
            assert!(script.contains(&format!("\"{name}\"")), "{name}");
        }
    }
    assert!(
        watcher.contains("workflows: [CI, CI full, Release build, Release]"),
        "rerun-not-acquired.yml does not watch the four workflows"
    );
}
