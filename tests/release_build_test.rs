//! A tag publishes what its pull request built and tested, and only that.
//!
//! `scripts/release-build.py find` decides what the tag's run may take over
//! from the pull request, and `check` holds the downloaded files to what their
//! build wrote. `find` is driven here with a `gh` on PATH that answers from
//! files, `describe` and `check` in a repository of the test's own.

mod common;

use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const TAGGED: &str = "3909a1edbb8c9ce56a136ace692b90ea9ca5e03b";
const HEAD: &str = "b11600c40485f4b205a97492c18bc03914824b1e";
const BEFORE: &str = "2900c23cfaa77f4fa12b997d11b13eee3ab26367";
const TREE: &str = "b72300d3bfbb1914ca04c8ba362ef1aaf02f8821";
const CI_RUN: u64 = 51;
const BUILD_RUN: u64 = 52;

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts")
        .join(name)
}

/// The last part of the path of a run's jobs.
fn jobs_of(run: u64) -> String {
    format!("actions/runs/{run}/jobs?per_page=100")
}

fn runs_of(workflow: &str) -> String {
    format!("actions/workflows/{workflow}/runs?event=pull_request&head_sha={HEAD}&per_page=100")
}

/// Every pull request from the merged one's branch.
const FROM_BRANCH: &str = "pulls?state=all&head=o:release%2F9.8.7&per_page=100";

/// A run as GitHub lists it.
fn run(id: u64, workflow: &str) -> Value {
    json!({
        "id": id, "event": "pull_request", "head_sha": HEAD,
        "head_branch": "release/9.8.7", "pull_requests": [],
        "path": format!(".github/workflows/{workflow}"),
        "head_repository": { "full_name": "o/r" },
    })
}

/// A job of the latest attempt: it ran from :10 to :20.
fn job(name: &str, conclusion: &str) -> Value {
    json!({
        "name": name, "conclusion": conclusion,
        "started_at": "2026-12-23T05:10:00Z", "completed_at": "2026-12-23T05:20:00Z",
    })
}

fn artifact(name: &str, made: &str) -> Value {
    json!({ "name": name, "expired": false, "created_at": made })
}

/// What GitHub answers, by path below `repos/o/r/`.
struct GitHub(Vec<(String, Value)>);

impl GitHub {
    /// A pull request of this repository, merged as the tagged commit, on
    /// which the tests and both builds passed.
    fn proven() -> Self {
        let made = "2026-12-23T05:19:00Z";
        GitHub(vec![
            (
                format!("compare/main...{TAGGED}?per_page=1"),
                json!({ "status": "behind" }),
            ),
            (
                format!("commits/{TAGGED}/pulls"),
                json!([{
                    "number": 160, "merged_at": "2026-12-23T05:16:38Z",
                    "merge_commit_sha": TAGGED, "base": { "ref": "main" },
                    "head": { "sha": HEAD, "ref": "release/9.8.7", "repo": { "full_name": "o/r" } },
                }]),
            ),
            (
                FROM_BRANCH.to_string(),
                json!([{ "number": 160, "base": { "ref": "main" }, "head": { "sha": HEAD } }]),
            ),
            (
                format!("git/commits/{TAGGED}"),
                json!({ "tree": { "sha": TREE }, "parents": [{ "sha": BEFORE }] }),
            ),
            (
                format!("git/commits/{HEAD}"),
                json!({ "tree": { "sha": TREE } }),
            ),
            (
                format!("compare/{BEFORE}...{HEAD}?per_page=1"),
                json!({ "status": "ahead" }),
            ),
            (
                runs_of("ci.yml"),
                json!({ "workflow_runs": [run(CI_RUN, "ci.yml")] }),
            ),
            (
                jobs_of(CI_RUN),
                json!({ "jobs": [job("fuzz targets", "success"), job("CI success", "success")] }),
            ),
            (
                runs_of("release-build.yml"),
                json!({ "workflow_runs": [run(BUILD_RUN, "release-build.yml")] }),
            ),
            (
                jobs_of(BUILD_RUN),
                json!({ "jobs": [
                    job("Linux and Windows files", "success"), job("macOS files", "success"),
                ] }),
            ),
            (
                format!("actions/runs/{BUILD_RUN}/artifacts?per_page=100"),
                json!({ "artifacts": [
                    artifact("release-files", made), artifact("release-files-macos", made),
                ] }),
            ),
        ])
    }

    fn answer(&mut self, path: &str) -> &mut Value {
        let found = self.0.iter_mut().find(|(at, _)| at == path);
        &mut found.unwrap_or_else(|| panic!("no answer for {path}")).1
    }

    fn silent_about(mut self, path: &str) -> Self {
        self.answer(path);
        self.0.retain(|(at, _)| at != path);
        self
    }

    /// Exit code, what was printed, and what was written to GITHUB_OUTPUT.
    fn find(&self) -> (i32, String, String) {
        let dir = common::Scratch::numbered_dir("release-build-find");
        let at = dir.path();
        for (path, body) in &self.0 {
            let name = format!("repos/o/r/{path}").replace(['/', '?', '&', '='], "_");
            std::fs::write(at.join(name), body.to_string()).expect("an answer");
        }
        let gh = at.join("gh");
        std::fs::write(
            &gh,
            format!(
                "#!/bin/sh\nname=$(printf %s \"$2\" | tr '/?&=' '____')\n\
                 cat '{}'/\"$name\" 2>/dev/null || {{ echo 'gh: HTTP 502' >&2; exit 1; }}\n",
                at.display()
            ),
        )
        .expect("the stand-in gh");
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("executable");
        let path = format!("{}:{}", at.display(), std::env::var("PATH").expect("PATH"));
        let output = at.join("output");
        let out = Command::new("python3")
            .arg("-I")
            .arg(script("release-build.py"))
            .args(["find", "--repo", "o/r", "--sha", TAGGED])
            .env("PATH", path)
            .env("GITHUB_OUTPUT", &output)
            .env("GITHUB_REF_NAME", "v9.8.7")
            .env("GITHUB_RUN_ID", "77")
            .env("RELEASE_BUILD_RETRY_DELAYS", "0")
            .output()
            .expect("python3 runs");
        (
            out.status.code().expect("an exit code"),
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
            std::fs::read_to_string(&output).unwrap_or_default(),
        )
    }

    /// `find` allows the tag, and takes over exactly `tested`, `files` and
    /// `macos`, saying `because`.
    fn assert_takes(&self, tested: bool, files: &str, macos: &str, because: &str) {
        let (code, out, wrote) = self.find();
        assert_eq!(code, 0, "{out}");
        for line in [
            format!("tested={tested}\n"),
            format!("files={files}\n"),
            format!("macos={macos}\n"),
        ] {
            assert!(wrote.contains(&line), "want {line:?}, got {wrote:?}: {out}");
        }
        assert!(out.contains(because), "want {because:?} in {out}");
    }
}

#[test]
fn a_tag_takes_over_what_its_pull_request_built_and_tested() {
    let github = GitHub::proven();
    github.assert_takes(true, "52", "52", "has the same tree");
    let (_, _, wrote) = github.find();
    assert!(wrote.contains(&format!("head={HEAD}\n")), "{wrote}");
}

#[test]
fn a_red_macos_build_holds_back_the_macos_files_alone() {
    for conclusion in ["failure", "cancelled", "skipped"] {
        let mut github = GitHub::proven();
        github.answer(&jobs_of(BUILD_RUN))["jobs"][1]["conclusion"] = json!(conclusion);
        github.assert_takes(true, "52", "", &format!("macOS files is {conclusion}"));
    }
}

#[test]
fn a_job_that_was_skipped_or_is_missing_proves_nothing() {
    for conclusion in [json!("skipped"), json!("failure"), json!(null)] {
        let mut github = GitHub::proven();
        github.answer(&jobs_of(CI_RUN))["jobs"][1]["conclusion"] = conclusion.clone();
        github.answer(&jobs_of(BUILD_RUN))["jobs"][0]["conclusion"] = conclusion;
        github.assert_takes(false, "", "52", "tests: CI success is");
    }
    let mut github = GitHub::proven();
    github.answer(&jobs_of(CI_RUN))["jobs"] = json!([job("fuzz targets", "success")]);
    github.assert_takes(false, "52", "52", "CI success is missing");
}

#[test]
fn nothing_that_a_fork_ran_counts() {
    let mut github = GitHub::proven();
    github.answer(&format!("commits/{TAGGED}/pulls"))[0]["head"]["repo"]["full_name"] =
        json!("someone/r");
    github.assert_takes(false, "", "", "came from a fork");
    // the pull request is ours, and a fork ran the same commit
    let mut github = GitHub::proven();
    for workflow in ["ci.yml", "release-build.yml"] {
        github.answer(&runs_of(workflow))["workflow_runs"][0]["head_repository"]["full_name"] =
            json!("someone/r");
    }
    github.assert_takes(false, "", "", "ci.yml did not run on it");
}

#[test]
fn only_a_run_the_pull_request_started_counts() {
    for (key, other) in [
        ("event", "workflow_dispatch"),
        ("head_sha", TAGGED),
        ("head_branch", "other"),
        ("path", ".github/workflows/other.yml"),
    ] {
        let mut github = GitHub::proven();
        github.answer(&runs_of("ci.yml"))["workflow_runs"][0][key] = json!(other);
        github.assert_takes(false, "52", "52", "ci.yml did not run on it");
    }
}

/// `CI success` of a pull request into another branch was won on another
/// merge. The files are built from the head itself, so they still count.
#[test]
fn a_head_that_was_offered_to_another_branch_has_no_tests() {
    let mut github = GitHub::proven();
    let pulls = github.answer(FROM_BRANCH).as_array_mut().expect("pulls");
    pulls.push(json!({ "number": 161, "base": { "ref": "next" }, "head": { "sha": HEAD } }));
    github.assert_takes(false, "52", "52", "#161 offered the same head to next");
    // an earlier pull request of a branch that was used again
    github.answer(FROM_BRANCH)[1]["head"]["sha"] = json!(BEFORE);
    github.assert_takes(true, "52", "52", "CI success passed in run 51");
}

#[test]
fn the_newest_run_counts_and_an_older_green_one_does_not() {
    let mut github = GitHub::proven();
    github.answer(&runs_of("ci.yml"))["workflow_runs"] =
        json!([run(CI_RUN, "ci.yml"), run(60, "ci.yml")]);
    github.0.push((
        jobs_of(60),
        json!({ "jobs": [job("CI success", "failure")] }),
    ));
    github.assert_takes(false, "52", "52", "CI success is failure");
}

#[test]
fn files_of_an_attempt_that_failed_are_not_published() {
    let artifacts = format!("actions/runs/{BUILD_RUN}/artifacts?per_page=100");
    // made before the job of the latest attempt began
    let mut github = GitHub::proven();
    github.answer(&artifacts)["artifacts"][0]["created_at"] = json!("2026-12-23T04:59:00Z");
    github.assert_takes(true, "", "52", "is not of the attempt in which");
    // GitHub no longer keeps them
    let mut github = GitHub::proven();
    github.answer(&artifacts)["artifacts"][0]["expired"] = json!(true);
    github.assert_takes(true, "", "52", "GitHub does not keep release-files");
    // both attempts left a file of that name: a download takes the newest
    let mut github = GitHub::proven();
    github.answer(&artifacts)["artifacts"]
        .as_array_mut()
        .expect("artifacts")
        .push(artifact("release-files", "2026-12-23T04:59:00Z"));
    github.assert_takes(true, "52", "52", "files: run 52 built them");
}

#[test]
fn a_pull_request_of_another_tree_proves_nothing() {
    let mut github = GitHub::proven();
    github.answer(&format!("git/commits/{HEAD}"))["tree"]["sha"] = json!(BEFORE);
    github.assert_takes(false, "", "", "has another tree");
    let mut github = GitHub::proven();
    github.answer(&format!("compare/{BEFORE}...{HEAD}?per_page=1"))["status"] = json!("diverged");
    github.assert_takes(false, "", "", "was not up to date with main");
    let mut github = GitHub::proven();
    *github.answer(&format!("commits/{TAGGED}/pulls")) = json!([]);
    github.assert_takes(false, "", "", "no pull request was merged as");
}

#[test]
fn when_github_does_not_answer_the_tag_does_its_own_work() {
    GitHub::proven()
        .silent_about(&format!("commits/{TAGGED}/pulls"))
        .assert_takes(false, "", "", "GitHub could not be read");
    // what was already proven stays proven
    GitHub::proven()
        .silent_about(&runs_of("release-build.yml"))
        .assert_takes(true, "", "", "GitHub could not be read");
}

#[test]
fn a_commit_that_main_does_not_contain_is_refused_with_the_command() {
    let on_main = format!("compare/main...{TAGGED}?per_page=1");
    let mut github = GitHub::proven();
    github.answer(&on_main)["status"] = json!("diverged");
    let (code, out, wrote) = github.find();
    assert_eq!((code, wrote.as_str()), (1, ""), "{out}");
    assert!(
        out.contains("git push origin :refs/tags/v9.8.7"),
        "the refusal names the command: {out}"
    );
    let (code, out, wrote) = GitHub::proven().silent_about(&on_main).find();
    assert_eq!((code, wrote.as_str()), (1, ""), "{out}");
    assert!(
        out.contains("gh run rerun 77 --failed --repo o/r"),
        "the refusal names the command: {out}"
    );
}

// --- describe and check ---

/// A repository with the script and a manifest, and beside it `dist`.
struct Built {
    dir: common::Scratch,
}

const FILES: [&str; 9] = [
    "demo-v1.2.3-aarch64-linux-gnu.tar.gz",
    "demo-v1.2.3-aarch64-windows.zip",
    "demo-v1.2.3-x86_64-linux-gnu.tar.gz",
    "demo-v1.2.3-x86_64-windows.zip",
    "demo-ext-v1.2.3-linux-arm64.vsix",
    "demo-ext-v1.2.3-linux-x64.vsix",
    "demo-ext-v1.2.3-win32-arm64.vsix",
    "demo-ext-v1.2.3-win32-x64.vsix",
    "demo-ext-v1.2.3.vsix",
];

impl Built {
    fn new() -> Self {
        let dir = common::Scratch::numbered_dir("release-build-files");
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("scripts")).expect("the repository");
        std::fs::create_dir_all(dir.path().join("dist")).expect("dist");
        std::fs::copy(
            script("release-build.py"),
            repo.join("scripts/release-build.py"),
        )
        .expect("the script");
        std::fs::write(
            repo.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"1.2.3\"\n",
        )
        .expect("Cargo.toml");
        let built = Built { dir };
        built.git(&["init", "-q"]);
        built.commit("one");
        for file in FILES {
            std::fs::write(built.dist().join(file), file).expect(file);
        }
        built
    }

    fn dist(&self) -> PathBuf {
        self.dir.path().join("dist")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.dir.path().join("repo"))
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Commits with `content` in a file: the same content is the same tree.
    fn commit(&self, content: &str) -> String {
        std::fs::write(self.dir.path().join("repo/content"), content).expect("content");
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", "x"]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new("python3")
            .arg("-I")
            .arg(self.dir.path().join("repo/scripts/release-build.py"))
            .args(args)
            .arg(self.dist())
            .output()
            .expect("python3 runs");
        (
            out.status.code().expect("an exit code"),
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
        )
    }

    fn describe(&self) -> (i32, String) {
        self.run(&["describe", "--what", "files", "--tag", "v1.2.3"])
    }

    fn check(&self, commit: &str) -> (i32, String) {
        self.run(&[
            "check", "--what", "files", "--tag", "v1.2.3", "--commit", commit, "--run", "52",
        ])
    }
}

#[test]
fn files_built_from_the_head_pass_at_the_squashed_commit_of_the_same_tree() {
    let built = Built::new();
    let head = built.git(&["rev-parse", "HEAD"]);
    let (code, out) = built.describe();
    assert_eq!(code, 0, "{out}");
    // what a squash merge makes: another commit, the same tree
    let tagged = built.commit("one");
    assert_ne!(head, tagged);
    let (code, out) = built.check(&head);
    assert_eq!(code, 0, "{out}");
    let (code, out) = built.check(&tagged);
    assert_eq!(code, 1, "another commit than the one named: {out}");
}

#[test]
fn files_of_another_tree_are_refused_with_the_command_that_builds_them_again() {
    let built = Built::new();
    let head = built.git(&["rev-parse", "HEAD"]);
    built.describe();
    built.commit("two");
    let (code, out) = built.check(&head);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("names the tree") && out.contains("gh run rerun 52"),
        "{out}"
    );
}

#[test]
fn a_changed_missing_or_added_file_is_refused() {
    let built = Built::new();
    let head = built.git(&["rev-parse", "HEAD"]);
    built.describe();
    let first = built.dist().join(FILES[0]);
    std::fs::write(&first, "other bytes").expect("write");
    let (code, out) = built.check(&head);
    assert!(code == 1 && out.contains("has the sha256"), "{out}");
    std::fs::remove_file(&first).expect("remove");
    let (code, out) = built.check(&head);
    assert!(
        code == 1 && out.contains(&format!("{} is missing", FILES[0])),
        "{out}"
    );
    std::fs::write(&first, FILES[0]).expect("write");
    assert_eq!(built.check(&head).0, 0, "the file is back as it was built");
    std::fs::write(built.dist().join("extra.zip"), "x").expect("write");
    let (code, out) = built.check(&head);
    assert!(
        code == 1 && out.contains("extra.zip is not a file of this release"),
        "{out}"
    );
}

#[test]
fn a_build_that_lacks_a_file_writes_no_manifest() {
    let built = Built::new();
    std::fs::remove_file(built.dist().join(FILES[4])).expect("remove");
    let (code, out) = built.describe();
    assert!(code == 1 && out.contains(FILES[4]), "{out}");
    assert!(
        !built.dist().join("BUILD.json").exists(),
        "no manifest for half a release"
    );
}

// --- the names the script looks for ---

fn workflow(name: &str) -> String {
    let path = format!("{}/.github/workflows/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The text of a job, from its key to the next one.
fn job_text(workflow: &str, name: &str) -> String {
    let (_, rest) = workflow
        .split_once(&format!("\n  {name}:\n"))
        .unwrap_or_else(|| panic!("no `{name}` job"));
    let is_key = |l: &&str| l.starts_with("  ") && !l.starts_with("   ") && !l.starts_with("  #");
    let end = rest.lines().take_while(|l| !is_key(l)).count();
    rest.lines().take(end).collect::<Vec<_>>().join("\n")
}

/// `find` goes by the names of jobs and artifacts. A job that is renamed in
/// the workflow alone would make every tag build again, in silence.
#[test]
fn the_script_looks_for_the_jobs_and_artifacts_the_workflow_has() {
    let script = std::fs::read_to_string(script("release-build.py")).expect("the script");
    let build = workflow("release-build.yml");
    for (id, needs, name, artifact) in [
        (
            "files",
            "server",
            "Linux and Windows files",
            "release-files",
        ),
        (
            "macos-files",
            "macos-server",
            "macOS files",
            "release-files-macos",
        ),
    ] {
        let job = job_text(&build, id);
        assert!(
            script.contains(&format!("(\"{name}\", \"{artifact}\")")),
            "{name}"
        );
        assert!(job.contains(&format!("    name: {name}\n")), "{id}");
        assert!(
            job.contains(&format!("          name: {artifact}\n")),
            "{id}"
        );
        assert!(
            job.contains(&format!("    needs: [{needs}]\n")),
            "{id} is green only when every {needs} is, and waits for nothing else"
        );
        assert!(
            job.contains("release-build.py describe"),
            "{id} writes down what it built"
        );
    }
    assert!(
        script.contains("CI = (\"ci.yml\", \"CI success\")")
            && workflow("ci.yml").contains("    name: CI success\n"),
        "the script reads the aggregate check of ci.yml"
    );
    assert_eq!(
        build
            .matches("ref: ${{ github.event.pull_request.head.sha || github.sha }}")
            .count(),
        build.matches("uses: actions/checkout@").count(),
        "each job builds the head of the pull request, not GitHub's test merge"
    );
}

/// Nothing of the Linux and Windows release waits for a macOS job, and each
/// file that is published was checked in the job that publishes it.
#[test]
fn only_the_macos_jobs_of_a_release_wait_for_macos() {
    let release = workflow("release.yml");
    for (job, macos) in [
        ("ci", false),
        ("build", false),
        ("publish", false),
        ("openvsx", false),
        ("publish-macos", true),
        ("openvsx-macos", true),
        ("openvsx-universal", true),
        ("macos-issue", true),
    ] {
        let text = job_text(&release, job);
        let needs = text
            .lines()
            .find(|l| l.trim_start().starts_with("needs:"))
            .unwrap_or_else(|| panic!("{job} has needs"));
        assert_eq!(needs.contains("macos"), macos, "{job}: {needs}");
    }
    for job in [
        "publish",
        "openvsx",
        "publish-macos",
        "openvsx-macos",
        "openvsx-universal",
    ] {
        let text = job_text(&release, job);
        let check = text.find("release-build.py check").expect(job);
        let out = text
            .find("gh release create")
            .or(text.find("gh release upload"))
            .or(text.find("scripts/publish-openvsx.sh"))
            .expect(job);
        assert!(check < out, "{job} checks its files before it publishes");
    }
}

/// A job that `needs` skipped has not passed: what is published was proven by
/// the pull request, or its job in this run ended `success`.
#[test]
fn a_skipped_test_or_build_publishes_nothing_by_itself() {
    let release = workflow("release.yml");
    for job in ["publish", "openvsx"] {
        let text = job_text(&release, job);
        for part in [
            "needs.verify.result == 'success'",
            "(needs.verify.outputs.tested == 'true' || needs.ci.result == 'success')",
            "(needs.verify.outputs.files != '' || needs.build.result == 'success')",
        ] {
            assert!(text.contains(part), "{job} lacks {part}");
        }
    }
    for job in ["publish-macos", "openvsx-macos"] {
        let text = job_text(&release, job);
        for part in [
            "needs.publish.result == 'success'",
            "(needs.verify.outputs.macos != '' || needs.macos.result == 'success')",
        ] {
            assert!(text.contains(part), "{job} lacks {part}");
        }
    }
}
