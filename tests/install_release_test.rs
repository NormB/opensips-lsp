//! `install.sh` installs the newest release that has this machine's server.
//!
//! The macOS files are added to a release after the others, so for some
//! minutes the latest release has none. A Mac then gets the one before,
//! instead of a failed download. `install.sh` runs here with a stand-in
//! `curl` that answers with a list of two releases.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const NAME: &str = env!("CARGO_PKG_NAME");

/// The release list GitHub gives, newest first: v2.0.0 has no macOS files.
fn releases() -> String {
    let asset = |tag: &str, platform: &str| {
        let url = format!(
            "https://github.com/NormB/{NAME}/releases/download/{tag}/{NAME}-{tag}-{platform}.tar.gz"
        );
        serde_json::json!({ "name": "x", "browser_download_url": url })
    };
    serde_json::to_string_pretty(&serde_json::json!([
        { "tag_name": "v2.0.0", "assets": [asset("v2.0.0", "x86_64-linux-gnu")] },
        { "tag_name": "v1.9.0", "assets": [
            asset("v1.9.0", "aarch64-darwin"), asset("v1.9.0", "x86_64-linux-gnu"),
        ] },
    ]))
    .expect("JSON")
}

/// The output of `install.sh` on `system` and `machine`, and its exit code.
fn install(system: &str, machine: &str) -> (i32, String) {
    let dir = common::Scratch::numbered_dir("install-release");
    let at = dir.path();
    std::fs::create_dir_all(at.join("bin")).expect("bin");
    std::fs::write(at.join("releases"), releases()).expect("releases");
    std::fs::write(at.join(NAME), "server").expect("the server");
    let packed = Command::new("tar")
        .arg("-C")
        .arg(at)
        .arg("-czf")
        .arg(at.join("server.tar.gz"))
        .arg(NAME)
        .status()
        .expect("tar runs");
    assert!(packed.success(), "the server archive");
    let here = at.display();
    for (tool, body) in [
        (
            "uname",
            format!("case $1 in -s) echo {system} ;; *) echo {machine} ;; esac"),
        ),
        // `curl -fsSL URL` lists the releases, `curl -fsSL -o FILE URL` loads one
        (
            "curl",
            format!(
                "case $2 in http*) cat '{here}/releases' ;; *) cat '{here}/server.tar.gz' >\"$3\" ;; esac"
            ),
        ),
        // no editor: only the server is installed
        ("code", "exit 1".to_string()),
    ] {
        let path = at.join("bin").join(tool);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect(tool);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect(tool);
    }
    std::fs::remove_file(at.join("bin/code")).expect("no editor");
    let out = Command::new("sh")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
        .env_clear()
        .env("PATH", format!("{here}/bin:/usr/bin:/bin"))
        .env("HOME", at)
        .output()
        .expect("sh runs");
    (
        out.status.code().expect("an exit code"),
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
    )
}

#[test]
fn linux_gets_the_latest_release() {
    let (code, out) = install("Linux", "x86_64");
    assert!(
        code == 0
            && out.contains(&format!("Installing {NAME} v2.0.0 for x86_64"))
            && !out.contains("newest release"),
        "{out}"
    );
}

#[test]
fn a_mac_gets_the_newest_release_that_has_its_files() {
    let (code, out) = install("Darwin", "arm64");
    assert!(
        code == 0
            && out.contains(&format!("Installing {NAME} v1.9.0 for aarch64"))
            && out.contains("the newest release is v2.0.0, but its macOS files are not out yet"),
        "{out}"
    );
}

#[test]
fn a_machine_no_release_has_files_for_is_told() {
    let (code, out) = install("Darwin", "x86_64");
    assert!(
        code == 1 && out.contains("could not determine the latest release"),
        "{out}"
    );
}
