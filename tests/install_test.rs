//! The installers fetch the files a release really has, and the
//! extension they install brings its server along.
//!
//! `install.sh` runs here with only stub `curl`, `uname` and `code`
//! commands beside the tools it needs. No PowerShell runs in CI, so
//! `install.ps1` is read, not run.

mod common;
use regex::Regex;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const TAG: &str = "v9.8.7";

fn repo_file(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The builds of a release: the extension's platform, the server's
/// architecture and its system, as `release-build.yml` packages them.
fn builds() -> Vec<(String, String, String)> {
    let triple = Regex::new(r#""((?:linux|darwin|win32)-\w+) (\w+) ([\w-]+)""#).unwrap();
    let found: Vec<_> = triple
        .captures_iter(&repo_file(".github/workflows/release-build.yml"))
        .map(|c| (c[1].to_string(), c[2].to_string(), c[3].to_string()))
        .collect();
    assert_eq!(found.len(), 6, "the platform builds of release-build.yml");
    found
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// What one run of `install.sh` did.
struct Run {
    /// The names of the release files it asked for.
    asked: Vec<String>,
    /// The name of the extension file each editor was given.
    installed: Vec<String>,
    stdout: String,
}

/// Run `install.sh` on a machine that answers `uname -s` and `uname -m`
/// with `system` and `machine`, against a release that has every file
/// except those whose name contains `missing`.
fn install(system: &str, machine: &str, editor: bool, missing: &str) -> Run {
    let dir = common::Scratch::numbered_dir("oslsp-install");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for tool in [
        "sh", "cat", "cut", "grep", "gzip", "install", "mkdir", "mktemp", "rm", "tar", "tr",
    ] {
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join(tool))
            .find(|p| p.is_file())
            .unwrap_or_else(|| panic!("{tool} is needed to run install.sh"));
        std::os::unix::fs::symlink(real, bin.join(tool)).unwrap();
    }
    std::fs::write(dir.join("opensips-lsp"), "server").unwrap();
    let packed = Command::new("tar")
        .arg("-C")
        .arg(&*dir)
        .args(["-czf", "server.tar.gz", "opensips-lsp"])
        .current_dir(&*dir)
        .status()
        .unwrap();
    assert!(packed.success(), "the server archive");
    script(
        &bin.join("uname"),
        &format!("case $1 in -s) echo {system} ;; *) echo {machine} ;; esac\n"),
    );
    // `curl -fsSL -o FILE URL`: an extension file holds its own name
    script(
        &bin.join("curl"),
        &format!(
            "name=${{4##*/}}\n\
             echo \"$name\" >> '{0}/asked'\n\
             case $name in\n\
             *{missing}*) exit 22 ;;\n\
             *.tar.gz) cat '{0}/server.tar.gz' > \"$3\" ;;\n\
             *) echo \"$name\" > \"$3\" ;;\n\
             esac\n",
            dir.display()
        ),
    );
    if editor {
        script(
            &bin.join("code"),
            &format!("cat \"$2\" >> '{}/installed'\n", dir.display()),
        );
    }
    let out = Command::new(bin.join("sh"))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
        .env_clear()
        .env("PATH", &bin)
        .env("HOME", &*dir)
        .env("OPENSIPS_LSP_RELEASE", TAG)
        // the server's own setting: the OpenSIPS release to check for
        .env("OPENSIPS_LSP_VERSION", "4.0.2")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "install.sh on {system} {machine}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines = |name: &str| -> Vec<String> {
        std::fs::read_to_string(dir.join(name))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    };
    Run {
        asked: lines("asked"),
        installed: lines("installed"),
        stdout: String::from_utf8(out.stdout).unwrap(),
    }
}

#[test]
fn install_sh_installs_the_extension_built_for_the_machine() {
    let mut seen = 0;
    for (target, arch, os) in builds() {
        let (system, machine) = match target.as_str() {
            "linux-x64" => ("Linux", "x86_64"),
            "linux-arm64" => ("Linux", "aarch64"),
            "darwin-x64" => ("Darwin", "x86_64"),
            "darwin-arm64" => ("Darwin", "arm64"),
            _ => continue,
        };
        seen += 1;
        let run = install(system, machine, true, "nothing-is-missing");
        let ext = format!("opensips-lsp-ext-{TAG}-{target}.vsix");
        assert_eq!(
            run.asked,
            vec![
                format!("opensips-lsp-{TAG}-{arch}-{os}.tar.gz"),
                ext.clone()
            ]
        );
        assert_eq!(run.installed, vec![ext]);
    }
    assert_eq!(seen, 4, "every build install.sh serves");
}

#[test]
fn install_sh_falls_back_to_the_universal_extension() {
    let run = install("Linux", "x86_64", true, "linux-x64");
    assert_eq!(run.installed, vec![format!("opensips-lsp-ext-{TAG}.vsix")]);
}

#[test]
fn install_sh_names_the_platform_build_for_a_manual_install() {
    let run = install("Darwin", "arm64", false, "nothing-is-missing");
    assert!(
        run.stdout
            .contains(&format!("/opensips-lsp-ext-{TAG}-darwin-arm64.vsix")),
        "{}",
        run.stdout
    );
}

#[test]
fn install_ps1_installs_the_extension_built_for_the_machine() {
    let ps1 = repo_file("install.ps1");
    for (target, arch, _) in builds().iter().filter(|b| b.2 == "windows") {
        assert!(
            ps1.contains(&format!("'{arch}', '{target}'")),
            "{arch} must install the {target} build"
        );
    }
    assert!(
        ps1.contains("/opensips-lsp-ext-$tag-$target.vsix\""),
        "the file name of a platform build"
    );
    assert!(
        !ps1.contains("ext-$tag.vsix"),
        "the universal build has no server for Windows to run"
    );
    // a file left by an earlier run is the earlier release
    assert!(
        !ps1.contains("Test-Path $vsix"),
        "the download must not depend on what is in %TEMP%"
    );
    let (_, after) = ps1
        .split_once("Invoke-WebRequest $vsixUrl -OutFile $vsix")
        .expect("the download");
    assert!(
        after.contains("finally {\n        Remove-Item $vsix"),
        "the file is removed whether or not the install succeeds"
    );
}
