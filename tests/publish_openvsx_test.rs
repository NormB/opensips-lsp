//! Every build of the extension is published to Open VSX and served there
//! before the job is green.
//!
//! `scripts/publish-openvsx.sh` runs here with an `npx` and a `curl` on PATH
//! that keep what they were asked for. The files are archives with the two
//! members the script reads.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

struct Case {
    dir: common::Scratch,
    files: Vec<String>,
    /// What the stand-in `npx` does for `ovsx publish`.
    publish: &'static str,
    /// What the stand-in `curl` answers.
    served: &'static str,
    token: &'static str,
}

impl Case {
    /// The builds for `platforms`; "" is the universal one.
    fn new(platforms: &[&str]) -> Self {
        let dir = common::Scratch::numbered_dir("publish-openvsx");
        let mut files = Vec::new();
        for platform in platforms {
            let file = format!("{}/x{platform}.vsix", dir.path().display());
            let made = Command::new("python3")
                .args(["-I", "-c"])
                .arg(
                    "import sys, zipfile\n\
                     z = zipfile.ZipFile(sys.argv[1], 'w')\n\
                     z.writestr('extension/package.json', '{\"publisher\": \"P\", \"name\": \"n\", \"version\": \"1.2.3\"}')\n\
                     t = f' TargetPlatform=\"{sys.argv[2]}\"' if sys.argv[2] else ''\n\
                     z.writestr('extension.vsixmanifest', f'<Identity Id=\"n\" Version=\"1.2.3\"{t} />')\n\
                     z.close()",
                )
                .args([&file, *platform])
                .status()
                .expect("python3 runs");
            assert!(made.success(), "{file}");
            files.push(file);
        }
        Case {
            dir,
            files,
            publish: "echo 'Published P.n v1.2.3'",
            served: "echo 200",
            token: "secret",
        }
    }

    /// Exit code, output, what was published, and what was asked for.
    fn run(&self) -> (i32, String, Vec<String>, Vec<String>) {
        let at = self.dir.path();
        for (name, body) in [
            (
                "npx",
                format!(
                    "case \"$3\" in publish) echo \"$4\" >>'{0}/published'; {1} ;; esac",
                    at.display(),
                    self.publish
                ),
            ),
            (
                "curl",
                format!(
                    "for url; do :; done; echo \"$url\" >>'{0}/asked'; cd '{0}'; {1}",
                    at.display(),
                    self.served
                ),
            ),
        ] {
            std::fs::write(at.join(name), format!("#!/bin/sh\n{body}\n")).expect(name);
            std::fs::set_permissions(at.join(name), std::fs::Permissions::from_mode(0o755))
                .expect("executable");
        }
        let path = format!("{}:{}", at.display(), std::env::var("PATH").expect("PATH"));
        let out = Command::new("bash")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/publish-openvsx.sh"))
            .args(&self.files)
            .env("PATH", path)
            .env("OVSX_PAT", self.token)
            .env("OVSX_POLLS", "3")
            .env("OVSX_PAUSE", "0")
            .output()
            .expect("bash runs");
        let lines = |name: &str| -> Vec<String> {
            std::fs::read_to_string(at.join(name))
                .unwrap_or_default()
                .lines()
                .map(String::from)
                .collect()
        };
        (
            out.status.code().expect("an exit code"),
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
            lines("published"),
            lines("asked"),
        )
    }
}

#[test]
fn each_build_is_published_and_asked_for_at_its_own_address() {
    let case = Case::new(&["linux-x64", ""]);
    let (code, out, published, asked) = case.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(published, case.files, "{out}");
    assert_eq!(
        asked,
        [
            "https://open-vsx.org/api/P/n/linux-x64/1.2.3",
            "https://open-vsx.org/api/P/n/universal/1.2.3"
        ],
        "{out}"
    );
}

#[test]
fn a_build_that_is_served_late_is_waited_for() {
    // the first answer is a time-out, the second a 404
    let mut case = Case::new(&["darwin-arm64"]);
    case.served = "echo x >>n; case $(wc -l <n | tr -d ' ') in 1) exit 28 ;; 2) echo 404 ;; *) echo 200 ;; esac";
    let (code, out, _, asked) = case.run();
    assert_eq!((code, asked.len()), (0, 3), "{out}");
}

#[test]
fn a_build_that_is_never_served_fails_and_is_named() {
    let mut case = Case::new(&["linux-x64", "win32-x64"]);
    case.served = "case \"$url\" in *linux-x64*) echo 200 ;; *) echo 404 ;; esac";
    let (code, out, _, _) = case.run();
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("::error::accepted, but still not served")
            && out.contains("P/n/win32-x64/1.2.3"),
        "{out}"
    );
    assert!(
        !out.contains("minutes: P/n/linux-x64"),
        "only what is missing is named: {out}"
    );
}

#[test]
fn a_rerun_of_an_accepted_publish_passes_and_another_refusal_does_not() {
    let mut case = Case::new(&["linux-x64"]);
    case.publish = "echo 'P.n v1.2.3 is already published.'; exit 1";
    let (code, out, _, _) = case.run();
    assert_eq!(code, 0, "{out}");
    case.publish = "echo 'Invalid access token.'; exit 1";
    let (code, out, _, _) = case.run();
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Invalid access token"), "{out}");
}

/// `ovsx` exits 0 having uploaded something: it has to be this version, or a
/// packaging slip that ships the version before would pass as a release.
#[test]
fn a_publish_that_names_another_version_fails() {
    let mut case = Case::new(&["linux-x64"]);
    case.publish = "echo 'Published P.n v1.2.2'";
    let (code, out, _, _) = case.run();
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("without naming 1.2.3"), "{out}");
}

/// A missing secret used to print a line and pass: the release was cut and
/// nothing was published, under a green tick.
#[test]
fn without_the_token_the_job_fails() {
    let mut case = Case::new(&["linux-x64"]);
    case.token = "";
    let (code, out, published, _) = case.run();
    assert_eq!((code, published.len()), (1, 0), "{out}");
    assert!(out.contains("OVSX_PAT is not set"), "{out}");
}

/// An editor takes a universal build when its own is missing, and the
/// universal one has no server. So it has a job of its own, after every
/// platform build is served, and the issue says when it did not run.
#[test]
fn the_universal_build_is_published_after_every_platform_build() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/release.yml");
    let release = std::fs::read_to_string(path).expect("release.yml");
    let job = |id: &str| {
        let (_, rest) = release.split_once(&format!("\n  {id}:\n")).expect(id);
        let lines = rest
            .lines()
            .take_while(|l| !l.starts_with("  ") || l.starts_with("   "));
        lines.collect::<Vec<_>>().join("\n")
    };
    let universal = "-ext-${GITHUB_REF_NAME}.vsix";
    // the files each job gives the script: a wider pattern would take it along
    for (id, files) in [
        ("openvsx", "dist/*-linux-*.vsix dist/*-win32-*.vsix"),
        ("openvsx-macos", "macos/*.vsix"),
    ] {
        let text = job(id);
        let calls: Vec<_> = text
            .lines()
            .filter_map(|l| l.split_once("scripts/publish-openvsx.sh "))
            .map(|(_, given)| given)
            .collect();
        assert_eq!(calls, [files], "{id}");
    }
    let text = job("openvsx-universal");
    assert!(text.contains(universal), "it publishes the universal build");
    assert!(
        text.contains("    needs: [verify, openvsx, openvsx-macos]\n"),
        "it waits for both: {text}"
    );
    for part in [
        "needs.openvsx.result == 'success'",
        "needs.openvsx-macos.result == 'success'",
        "needs.openvsx-universal.result == 'success'",
    ] {
        let at = if part.contains("universal") {
            job("macos-issue")
        } else {
            text.clone()
        };
        assert!(at.contains(part), "{part}");
    }
}
