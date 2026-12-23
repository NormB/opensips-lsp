//! The tree-sitter CLI is one pinned release, checked by sha256.
//!
//! `npx tree-sitter-cli@0.26` fetched the newest matching binary from
//! GitHub at job time without a token, and a refused download failed the
//! grammar jobs of two release pull requests on 2026-12-01, with an empty
//! path as the only message. `scripts/tree-sitter-cli.sh` replaced it.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

/// Runs the script on an empty cache, with a `gh` that runs `body`.
fn install_with_gh(body: &str) -> (Output, bool) {
    let dir = common::Scratch::numbered_dir("ts-pin");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).expect("a directory for the stand-in gh");
    let gh = bin.join("gh");
    std::fs::write(&gh, format!("#!/usr/bin/env bash\n{body}\n")).expect("the stand-in gh");
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let cache = dir.path().join("cache");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").expect("PATH is set")
    );
    let out =
        Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/tree-sitter-cli.sh"))
            .env("PATH", path)
            .env("XDG_CACHE_HOME", &cache)
            .env("GH_TOKEN", "unused")
            .output()
            .expect("the script runs");
    let left_behind = std::fs::read_dir(cache.join("tree-sitter-cli"))
        .into_iter()
        .flatten()
        .flat_map(|version| std::fs::read_dir(version.unwrap().path()).unwrap())
        .count()
        > 0;
    (out, left_behind)
}

#[test]
fn a_file_with_another_sha256_is_refused_and_not_kept() {
    // the last argument of `gh release download` is the --dir value, and
    // the --pattern value names the file
    let (out, left_behind) = install_with_gh(
        r#"while [ $# -gt 0 ]; do
  case "$1" in --pattern) asset="$2" ;; --dir) dir="$2" ;; esac
  shift
done
echo planted | gzip > "$dir/$asset""#,
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "a planted binary was accepted");
    assert!(err.contains("expected"), "says why: {err}");
    assert!(out.stdout.is_empty(), "no path may be printed");
    assert!(!left_behind, "a refused download was kept in the cache");
}

#[test]
fn a_failed_download_fails_and_shows_what_the_tool_said() {
    let (out, left_behind) = install_with_gh("echo 'HTTP 403: rate limited' >&2; exit 1");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "a failed download passed");
    assert!(err.contains("HTTP 403: rate limited"), "{err}");
    assert!(out.stdout.is_empty(), "no path may be printed");
    assert!(!left_behind, "a failed download left files in the cache");
}

/// The sanitizer check calls the installer where `set -e` is off, and once
/// went on with an empty path.
#[test]
fn the_sanitizer_check_stops_when_the_cli_cannot_be_installed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = common::Scratch::new("ts-pin-sanitize");
    let scripts = dir.path().join("scripts");
    std::fs::create_dir_all(&scripts).expect("a scripts directory");
    std::fs::copy(
        root.join("scripts/grammar-sanitize.sh"),
        scripts.join("grammar-sanitize.sh"),
    )
    .expect("a copy of the check");
    let cli = scripts.join("tree-sitter-cli.sh");
    std::fs::write(&cli, "#!/usr/bin/env bash\necho 'HTTP 403' >&2\nexit 1\n").expect("stand-in");
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).expect("executable");
    let out = Command::new("bash")
        .arg(scripts.join("grammar-sanitize.sh"))
        .arg("plant")
        .arg(root.join("tree-sitter-opensips"))
        .arg(root.join("tests/grammar"))
        .output()
        .expect("the check runs");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "the check passed without a CLI");
    assert!(
        err.contains("HTTP 403") && err.contains("could not be installed"),
        "says why: {err}"
    );
}

#[test]
fn nothing_runs_the_unpinned_npm_package() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut read = 0;
    for dir in ["scripts", ".github/workflows"] {
        for entry in std::fs::read_dir(root.join(dir)).expect(dir) {
            let path = entry.expect("an entry").path();
            let text = std::fs::read_to_string(&path).expect("a text file");
            read += 1;
            for (n, line) in text.lines().enumerate() {
                assert!(
                    !line.contains("tree-sitter-cli@"),
                    "{}:{}: runs npm's tree-sitter-cli; use scripts/tree-sitter-cli.sh",
                    path.display(),
                    n + 1
                );
            }
        }
    }
    assert!(read > 10, "only {read} files read");
}
