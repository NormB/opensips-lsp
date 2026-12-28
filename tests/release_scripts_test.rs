//! The small scripts of the build: the version files agree, the server that
//! was built starts, the extension of each platform carries that platform's
//! server, and a fuzz target that fails is not lost among those that pass.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

fn repo_script(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts")
        .join(name)
}

/// `scripts/release-version.sh` in a tree whose three files say these.
fn version(cargo: &str, extension: &str, locked: &str) -> (i32, String) {
    let dir = common::Scratch::numbered_dir("release-version");
    let at = dir.path();
    for sub in ["scripts", "client", "fuzz"] {
        std::fs::create_dir_all(at.join(sub)).expect(sub);
    }
    std::fs::copy(
        repo_script("release-version.sh"),
        at.join("scripts/release-version.sh"),
    )
    .expect("the script");
    for (file, body) in [
        (
            "Cargo.toml",
            format!("[package]\nname = \"demo\"\nversion = \"{cargo}\"\n"),
        ),
        (
            "client/package.json",
            format!("{{\"version\": \"{extension}\"}}"),
        ),
        (
            "fuzz/Cargo.lock",
            format!(
                "version = 4\n\n[[package]]\nname = \"demo-fuzz\"\nversion = \"0.0.0\"\n\n\
                 [[package]]\nname = \"demo\"\nversion = \"{locked}\"\n"
            ),
        ),
    ] {
        std::fs::write(at.join(file), body).expect(file);
    }
    let out = Command::new("bash")
        .arg(at.join("scripts/release-version.sh"))
        .output()
        .expect("bash runs");
    (out.status.code().expect("an exit code"), text(&out))
}

#[test]
fn a_tree_that_agrees_prints_its_version() {
    assert_eq!(version("1.2.3", "1.2.3", "1.2.3"), (0, "1.2.3\n".into()));
}

#[test]
fn a_file_left_at_another_version_is_refused_and_named() {
    let (code, out) = version("1.2.3", "1.2.2", "1.2.3");
    assert!(
        code == 1 && out.contains("client/package.json says 1.2.2"),
        "{out}"
    );
    let (code, out) = version("1.2.3", "1.2.3", "1.2.2");
    assert!(
        code == 1 && out.contains("fuzz/Cargo.lock says 1.2.2"),
        "{out}"
    );
}

/// `scripts/start-check.sh` on a stand-in server.
fn start(server: &str) -> (i32, String) {
    let dir = common::Scratch::numbered_dir("start-check");
    std::fs::create_dir_all(dir.path()).expect("the directory");
    let binary = dir.path().join("server");
    std::fs::write(&binary, format!("#!/bin/sh\n{server}\n")).expect("the stand-in");
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let out = Command::new("bash")
        .arg(repo_script("start-check.sh"))
        .arg(&binary)
        .args(["1.2.3", "a.cfg"])
        .output()
        .expect("bash runs");
    (out.status.code().expect("an exit code"), text(&out))
}

const ANSWERS: &str = r#"cat >/dev/null; echo '{"serverInfo":{"name":"x","version":"1.2.3"}}'"#;

#[test]
fn a_server_that_answers_and_checks_passes() {
    let (code, out) = start(&format!("[ \"$1\" = check ] && exit 0\n{ANSWERS}"));
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_server_of_another_version_or_that_does_not_start_is_refused() {
    for server in [
        ANSWERS.replace("1.2.3", "1.2.2"),
        "echo 'GLIBC_2.39 not found' >&2; exit 1".to_string(),
        "exit 0".to_string(),
        // it answers, and cannot check a configuration
        format!("[ \"$1\" = check ] && exit 1\n{ANSWERS}"),
    ] {
        let (code, out) = start(&server);
        assert_eq!(code, 1, "{server}: {out}");
    }
}

/// Every platform's server is started before it is packaged, but the x86_64
/// macOS one: no Intel Mac is there to run it, and the job says so.
#[test]
fn each_build_starts_its_server_before_it_packages_it() {
    let yml = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows/release-build.yml"),
    )
    .expect("release-build.yml");
    assert_eq!(yml.matches("scripts/start-check.sh ").count(), 3);
    assert_eq!(yml.matches("the x86_64 server is not started").count(), 1);
}

/// A directory with `scripts/<name>` and stand-in commands in `bin`.
fn with_stand_ins(name: &str, commands: &[(&str, &str)]) -> common::Scratch {
    let dir = common::Scratch::numbered_dir("release-scripts");
    let at = dir.path();
    for sub in ["scripts", "bin", "client", "dist", "fuzz"] {
        std::fs::create_dir_all(at.join(sub)).expect(sub);
    }
    std::fs::copy(repo_script(name), at.join("scripts").join(name)).expect(name);
    for (command, body) in commands {
        let path = at.join("bin").join(command);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect(command);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect(command);
    }
    dir
}

fn run_in(dir: &Path, script: &str, args: &[&str]) -> (i32, String) {
    let path = std::env::var("PATH").expect("PATH");
    let out = Command::new("bash")
        .arg(dir.join("scripts").join(script))
        .args(args)
        .current_dir(dir)
        .env("PATH", format!("{}/bin:{path}", dir.display()))
        .output()
        .expect("bash runs");
    (out.status.code().expect("an exit code"), text(&out))
}

/// The stand-in `vsce` writes what `client/server` holds into the .vsix.
#[test]
fn each_extension_carries_the_server_of_its_own_platform() {
    let dir = with_stand_ins(
        "package-extension.sh",
        &[
            ("node", "echo demo"),
            ("npm", "exit 0"),
            (
                "npx",
                "for out; do :; done; cat server/* >\"$out\" 2>/dev/null || echo none >\"$out\"",
            ),
        ],
    );
    let at = dir.path();
    for arch in ["x86_64", "aarch64"] {
        std::fs::write(at.join("demo"), arch).expect("a server");
        let packed = Command::new("tar")
            .arg("-C")
            .arg(at)
            .arg("-czf")
            .arg(at.join(format!("dist/demo-v1.2.3-{arch}-linux-gnu.tar.gz")))
            .arg("demo")
            .status()
            .expect("tar runs");
        assert!(packed.success(), "{arch}");
    }
    let (code, out) = run_in(
        at,
        "package-extension.sh",
        &[
            "dist",
            "v1.2.3",
            "linux-x64 x86_64 linux-gnu",
            "linux-arm64 aarch64 linux-gnu",
            "universal",
        ],
    );
    assert_eq!(code, 0, "{out}");
    for (file, holds) in [
        ("demo-ext-v1.2.3-linux-x64.vsix", "x86_64"),
        ("demo-ext-v1.2.3-linux-arm64.vsix", "aarch64"),
        ("demo-ext-v1.2.3.vsix", "none\n"),
    ] {
        let got = std::fs::read_to_string(at.join("dist").join(file)).expect(file);
        assert_eq!(got, holds, "{file}: {out}");
    }
    let (code, _) = run_in(
        at,
        "package-extension.sh",
        &["dist", "v1.2.3", "darwin-x64 x86_64 darwin"],
    );
    assert_ne!(code, 0, "a server that is missing is no extension");
}

/// `fuzz.sh smoke` runs the targets side by side. One that fails, or that
/// does not run at all, makes the whole fail and is named; the others run.
#[test]
fn a_fuzz_target_that_fails_side_by_side_is_reported() {
    let run = |fails: &str| {
        let cargo = format!(
            "[ \"$2\" = build ] && exit 0\n\
             case \"$*\" in *' {fails} '*) echo 'panicked at x'; exit 77 ;; esac\n\
             echo 'stat::number_of_executed_units: 5'"
        );
        let dir = with_stand_ins(
            "fuzz.sh",
            &[("cargo", &cargo), ("rustc", "echo 'host: demo'")],
        );
        std::fs::write(
            dir.path().join("fuzz/Cargo.toml"),
            "[[bin]]\nname = \"one\"\n[[bin]]\nname = \"two\"\n",
        )
        .expect("fuzz/Cargo.toml");
        run_in(dir.path(), "fuzz.sh", &["smoke", "1"])
    };
    let (code, out) = run("neither");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("passed: one") && out.contains("passed: two"),
        "{out}"
    );
    let (code, out) = run("two");
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("passed: one")
            && out.contains("fuzz target two failed")
            && out.contains("panicked at x"),
        "{out}"
    );
}
