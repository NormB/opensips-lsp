//! Drift gates for the GitHub workflows: fence the release traps that
//! past reruns proved real.  Distribution targets are GitHub releases
//! and Open VSX only — the Microsoft VS Code Marketplace is not a
//! target and no publish logic for it may be added here.

use regex::Regex;

fn workflow(name: &str) -> Option<String> {
    std::fs::read_to_string(format!(
        "{}/.github/workflows/{}",
        env!("CARGO_MANIFEST_DIR"),
        name
    ))
    .ok()
}

#[test]
fn release_reruns_refresh_assets_instead_of_failing() {
    let y = workflow("release.yml").expect("release.yml must exist");
    assert!(
        y.contains("gh release view") && y.contains("--clobber"),
        "a rerun must upload --clobber onto the existing release"
    );
}

#[test]
fn workflows_use_action_versions_that_exist() {
    // actions/upload-artifact@v8 does not exist (v7 is current);
    // referencing it fails every job at "Set up job"
    for f in [
        "release.yml",
        "release-build.yml",
        "ci.yml",
        "wiki-sync.yml",
    ] {
        let Some(y) = workflow(f) else { continue };
        assert!(
            !y.contains("upload-artifact@v8"),
            "{f}: actions/upload-artifact@v8 does not exist — use v7"
        );
    }
}

#[test]
fn no_ms_marketplace_publish_logic_exists() {
    // decision 2026-08-20: GitHub releases + Open VSX are the only
    // distribution targets — MS Marketplace logic must not come back
    for f in [
        "release.yml",
        "release-build.yml",
        "ci.yml",
        "wiki-sync.yml",
    ] {
        let Some(y) = workflow(f) else { continue };
        for needle in ["VSCE_PAT", "vsce publish"] {
            assert!(
                !y.contains(needle),
                "{f}: '{needle}' found — MS Marketplace publishing is not a target"
            );
        }
    }
}

/// Every workflow file, by name and text.
fn all_workflows() -> Vec<(String, String)> {
    let dir = format!("{}/.github/workflows", env!("CARGO_MANIFEST_DIR"));
    let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
        .expect(".github/workflows")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "yml" || x == "yaml"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    assert!(out.len() >= 3, "workflows not found under {dir}");
    out
}

/// A tag or a branch is a moving reference: whoever controls the
/// action's repository changes what runs here, with this repository's
/// token and secrets (`OVSX_PAT`). A full commit SHA does not move.
/// The comment names the release, so Dependabot can raise it and a
/// reader can see what it is.
#[test]
fn every_action_is_pinned_to_a_full_commit_sha() {
    let pinned = Regex::new(r"^[^@\s]+@[0-9a-f]{40} # v[0-9][0-9.]*$").unwrap();
    let mut bad = Vec::new();
    let mut seen = 0usize;
    for (f, y) in all_workflows() {
        for (n, line) in y.lines().enumerate() {
            let t = line.trim_start().trim_start_matches("- ");
            let Some(r) = t.strip_prefix("uses:") else {
                continue;
            };
            let r = r.trim();
            if r.starts_with("./") {
                continue;
            }
            seen += 1;
            if !pinned.is_match(r) {
                bad.push(format!("{f}:{}: {r}", n + 1));
            }
        }
    }
    assert!(seen > 20, "too few `uses:` lines read: {seen}");
    assert!(
        bad.is_empty(),
        "not pinned to a commit SHA:\n{}",
        bad.join("\n")
    );
}

/// Every workflow starts from a read-only token, and a job that needs
/// more asks for it in its own `permissions:` block. Without a
/// top-level block a push event gets the repository default, which
/// can be write on everything.
#[test]
fn every_workflow_starts_from_a_read_only_token() {
    let mut bad = Vec::new();
    for (f, y) in all_workflows() {
        let head = y.split("\njobs:").next().unwrap_or("");
        let top: Vec<&str> = head
            .split("\npermissions:")
            .nth(1)
            .map(|p| {
                p.lines()
                    .take_while(|l| l.is_empty() || l.starts_with(' ') || l.starts_with('{'))
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                    .collect()
            })
            .unwrap_or_default();
        let read_only = head.contains("\npermissions: {}")
            || (!top.is_empty() && top.iter().all(|l| l.ends_with(": read")));
        if !read_only {
            bad.push(format!("{f}: top-level permissions {top:?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The checkouts in one workflow that leave the job's token in
/// `.git/config` without a recorded reason, as `<file>:<line>`.
///
/// `actions/checkout` keeps the token for later git commands unless the
/// step says `persist-credentials: false`, and then every later step in
/// the job, third-party actions included, can read it.  No checkout here
/// needs it: the wiki-sync job pushes the wiki with the token in the
/// push URL, not the checkout's stored credentials, and the release
/// publish job has no checkout and calls `gh` with `GH_TOKEN`.  A
/// checkout that does need the token says `persist-credentials: true`
/// and records why on a comment line in the step:
/// `# keeps the token: <reason>`.
fn checkouts_keeping_the_token(file: &str, yaml: &str) -> Vec<String> {
    let lines: Vec<&str> = yaml.lines().collect();
    let mut bad = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        if !line.contains("uses: actions/checkout@") {
            continue;
        }
        // The step begins at its `- ` line: this one in the `- uses:`
        // form, or the nearest one above in the `- name:` then `uses:`
        // form, where `with:` sits at the same indent as `uses:`.
        let indent_of = |l: &str| l.len() - l.trim_start().len();
        let start = (0..=n)
            .rev()
            .find(|&k| lines[k].trim_start().starts_with("- "))
            .unwrap_or(n);
        let dash = indent_of(lines[start]);
        let step: Vec<&str> = lines[start + 1..]
            .iter()
            .take_while(|l| l.trim().is_empty() || indent_of(l) > dash)
            .map(|l| l.trim())
            .collect();
        let off = step.contains(&"persist-credentials: false");
        let kept_with_reason = step.contains(&"persist-credentials: true")
            && step.iter().any(|l| {
                l.strip_prefix("# keeps the token:")
                    .is_some_and(|why| !why.trim().is_empty())
            });
        if !off && !kept_with_reason {
            bad.push(format!("{file}:{}", n + 1));
        }
    }
    bad
}

#[test]
fn no_checkout_leaves_the_token_without_a_reason() {
    let bad: Vec<String> = all_workflows()
        .iter()
        .flat_map(|(f, y)| checkouts_keeping_the_token(f, y))
        .collect();
    assert!(
        bad.is_empty(),
        "checkout without persist-credentials: false or a recorded reason:\n{}",
        bad.join("\n")
    );
}

#[test]
fn checkouts_keeping_the_token_reads_each_step() {
    let co = "      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n";
    let next = "      - run: make\n";
    // off
    let y = format!("{co}        with:\n          persist-credentials: false\n{next}");
    assert!(
        checkouts_keeping_the_token("a.yml", &y).is_empty(),
        "persist-credentials: false on the checkout drops the token, so it is not reported:\n{y}"
    );
    // not said: the default keeps the token
    let y = format!("{co}{next}");
    assert_eq!(checkouts_keeping_the_token("a.yml", &y), ["a.yml:1"]);
    // the next step's setting does not count for this checkout
    let y = format!("{co}{next}        with:\n          persist-credentials: false\n");
    assert_eq!(checkouts_keeping_the_token("a.yml", &y), ["a.yml:1"]);
    // kept, but with no reason, or an empty one
    let y = format!("{co}        with:\n          persist-credentials: true\n{next}");
    assert_eq!(checkouts_keeping_the_token("a.yml", &y), ["a.yml:1"]);
    let y = format!(
        "{co}        # keeps the token:\n        with:\n          persist-credentials: true\n{next}"
    );
    assert_eq!(checkouts_keeping_the_token("a.yml", &y), ["a.yml:1"]);
    // the `- name:` then `uses:` form, with `with:` beside `uses:`
    let named = "      - name: Checkout\n        uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7\n";
    let y = format!("{named}        with:\n          persist-credentials: false\n{next}");
    assert!(
        checkouts_keeping_the_token("a.yml", &y).is_empty(),
        "persist-credentials: false in the with: beside the named step's uses: applies to that checkout:\n{y}"
    );
    let y = format!("{named}{next}        with:\n          persist-credentials: false\n");
    assert_eq!(checkouts_keeping_the_token("a.yml", &y), ["a.yml:2"]);
    // kept, with its reason
    let y = format!(
        "{co}        # keeps the token: pushes the tag\n        with:\n          persist-credentials: true\n{next}"
    );
    assert!(
        checkouts_keeping_the_token("a.yml", &y).is_empty(),
        "a checkout that keeps the token with a non-empty recorded reason is allowed:\n{y}"
    );
}

/// Code scanning analyses all three languages in the repository, and
/// the OpenSSF Scorecard reports the supply-chain checks to the same
/// Security tab. Before these, code scanning said "no analysis found".
#[test]
fn code_scanning_covers_rust_typescript_and_actions() {
    let codeql = workflow("codeql.yml").expect("codeql.yml must exist");
    for lang in ["rust", "javascript-typescript", "actions"] {
        assert!(
            codeql.contains(&format!("language: {lang}")),
            "CodeQL does not analyse {lang}"
        );
    }
    assert!(
        codeql.contains("github/codeql-action/analyze@"),
        "codeql.yml must run the CodeQL analyze action to produce code scanning results"
    );
    assert!(
        codeql.contains("security-events: write"),
        "codeql.yml needs security-events: write to upload its results to the Security tab"
    );
    let scorecard = workflow("scorecard.yml").expect("scorecard.yml must exist");
    assert!(
        scorecard.contains("ossf/scorecard-action@"),
        "scorecard.yml must run the OpenSSF Scorecard action"
    );
    assert!(
        scorecard.contains("github/codeql-action/upload-sarif@"),
        "scorecard.yml must upload its SARIF so Scorecard findings reach the Security tab"
    );
    assert!(
        scorecard.contains("publish_results: true"),
        "scorecard.yml must set publish_results: true so the Scorecard results are published"
    );
}

/// `publish` creates the GitHub release and `publish-macos` adds to it, so
/// they alone ask for `contents: write`; what builds, tests or publishes to
/// Open VSX keeps the read-only token. A write grant on a build job hands it
/// to every action that job runs.
#[test]
fn only_the_two_release_jobs_may_write_contents() {
    let mut writers = Vec::new();
    for (file, y) in all_workflows() {
        let mut job = String::new();
        for line in y.lines() {
            if let Some(name) = line.strip_prefix("  ").and_then(|l| l.strip_suffix(':'))
                && !name.starts_with([' ', '#'])
            {
                job = name.to_string();
            }
            if line.trim() == "contents: write" {
                writers.push(format!("{file} {job}"));
            }
        }
    }
    assert_eq!(
        writers,
        [
            "release.yml publish",
            "release.yml publish-macos",
            "wiki-sync.yml sync"
        ],
        "the jobs with contents: write"
    );
}

/// Dependabot raises the three ecosystems this repository pins:
/// the crate, the VS Code client and the workflow actions, which are
/// pinned by commit and so are never raised by anything else. The
/// `@types/vscode` ignore stays: that range is the API floor
/// `engines.vscode` promises, and `vsce package` refuses a higher one.
#[test]
fn dependabot_watches_cargo_npm_and_actions() {
    let path = format!("{}/.github/dependabot.yml", env!("CARGO_MANIFEST_DIR"));
    let y = std::fs::read_to_string(&path).expect(".github/dependabot.yml");
    for (eco, dir) in [("cargo", "/"), ("npm", "/client"), ("github-actions", "/")] {
        let entry = y
            .split("- package-ecosystem:")
            .find(|s| s.trim_start().starts_with(&format!("\"{eco}\"")))
            .unwrap_or_else(|| panic!("dependabot.yml has no {eco} entry"));
        assert!(
            entry.contains(&format!("directory: \"{dir}\"")),
            "the {eco} entry must watch {dir}"
        );
    }
    assert!(
        y.contains("dependency-name: \"@types/vscode\""),
        "the @types/vscode ignore is gone"
    );
    // the fuzz package keeps its own Cargo.lock, and ClusterFuzzLite's
    // builder image is pinned by digest: both go stale unless watched
    for (eco, dir) in [("cargo", "/fuzz"), ("docker", "/.clusterfuzzlite")] {
        assert!(
            y.split("- package-ecosystem:").any(|s| {
                s.trim_start().starts_with(&format!("\"{eco}\""))
                    && s.contains(&format!("directory: \"{dir}\""))
            }),
            "dependabot.yml should watch {dir} for {eco}"
        );
    }
}

/// actionlint checks every workflow, shell scripts included through
/// shellcheck, on every push. It found 13 places in release.yml where
/// an unquoted expansion would be split or globbed; a gate that reads
/// the workflows as text cannot see those. The binary is pinned by
/// version and sha256 so the check is the same on every run, and
/// shellcheck must be present, because without it actionlint skips the
/// script checks and passes.
#[test]
fn ci_runs_a_pinned_actionlint_over_every_workflow() {
    let y = workflow("ci.yml").expect("ci.yml must exist");
    let (_, job) = y
        .split_once("\n  hooks:")
        .expect("ci.yml has a `hooks` job");
    let job = job.split("\n  fuzz:").next().unwrap_or(job);
    assert!(
        job.contains("actionlint_1.7.12_linux_amd64.tar.gz"),
        "actionlint is pinned to a release artefact"
    );
    let sha = Regex::new(r"[0-9a-f]{64}  actionlint_1\.7\.12_linux_amd64\.tar\.gz").unwrap();
    assert!(
        sha.is_match(job) && job.contains("sha256sum -c"),
        "the artefact's sha256 is pinned and checked"
    );
    assert!(
        job.contains("command -v shellcheck"),
        "the job fails when shellcheck is missing"
    );
    assert!(
        job.contains("./actionlint -color") || job.contains("./actionlint\n"),
        "actionlint runs with no file list, so it reads every workflow"
    );
    let needs = y
        .split_once("\n  ci-success:")
        .and_then(|(_, rest)| rest.lines().find(|l| l.trim_start().starts_with("needs:")))
        .expect("ci-success has needs");
    assert!(
        needs.contains("hooks"),
        "CI success waits for the job that runs actionlint: {needs}"
    );
}

/// The tag is compared with the version all files that record the release
/// agree on (`scripts/release-version.sh`), before anything is looked up or
/// built, and so is the version pull request.
#[test]
fn the_release_tag_is_checked_against_the_version_files() {
    let y = workflow("release.yml").expect("release.yml must exist");
    let (_, verify) = y.split_once("\n  verify:").expect("a `verify` job");
    let verify = verify.split("\n  ci:").next().unwrap_or(verify);
    let agree = verify
        .find("version=\"$(scripts/release-version.sh)\"")
        .expect("the verify job asks for the tree's version");
    let compare = verify
        .find("[ \"$tag\" = \"$version\" ]")
        .expect("the verify job compares the tag with it");
    let find = verify
        .find("release-build.py find")
        .expect("the verify job looks for the pull request's work");
    assert!(agree < compare && compare < find, "in this order");
    let build = workflow("release-build.yml").expect("release-build.yml must exist");
    assert_eq!(
        build.matches("scripts/release-version.sh").count(),
        2,
        "both halves of the build name their files for the agreed version"
    );
}
