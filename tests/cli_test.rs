//! The `opensips-lsp check` CLI mode: the same analyzer (plus the
//! real `-C` when a binary is configured) as a CI/git-hook command.

mod common;

use std::process::Command;

fn setup(tag: &str) -> common::Scratch {
    let dir = common::Scratch::new(&format!("oslsp-cli-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn check_reports_analyzer_warnings_and_exits_zero() {
    let dir = setup("warn");
    let cfg = dir.join("w.cfg");
    std::fs::write(&cfg, "route {\n    route(missing);\n}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", cfg.to_str().unwrap()])
        .env("OPENSIPS_LSP_BIN", "")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    // 1-based positions for humans, grep-able shape
    assert!(
        stdout.contains("w.cfg:2:11: warning: route 'missing' is not defined"),
        "got: {stdout}"
    );
    assert_eq!(out.status.code(), Some(0), "warnings alone exit 0");
    // --strict promotes warnings to failure
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", "--strict", cfg.to_str().unwrap()])
        .env("OPENSIPS_LSP_BIN", "")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "--strict fails on warnings");
}

#[test]
fn check_runs_the_configured_binary_and_fails_on_errors() {
    let dir = setup("bin");
    let cfg = dir.join("b.cfg");
    std::fs::write(&cfg, "route {\n    exit;\n}\n").unwrap();
    // stub checker: one positioned error, rc=255
    let stub = dir.join("stub.sh");
    std::fs::write(
        &stub,
        "#!/bin/sh\nfor a in \"$@\"; do cfg=\"$a\"; done\necho \"CRITICAL:core:yyerror: parse error in $cfg:2:5-9: planted error\" >&2\nexit 255\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut p = std::fs::metadata(&stub).unwrap().permissions();
    p.set_mode(0o755);
    std::fs::set_permissions(&stub, p).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args([
            "check",
            "--bin",
            stub.to_str().unwrap(),
            cfg.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("b.cfg:2:5: error: planted error"),
        "got: {stdout}"
    );
    assert_eq!(out.status.code(), Some(1), "errors exit 1");
}

#[test]
fn check_clean_file_exits_zero_and_bad_usage_exits_two() {
    let dir = setup("clean");
    let cfg = dir.join("c.cfg");
    std::fs::write(
        &cfg,
        "route[a] {\n    exit;\n}\nroute {\n    route(a);\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", cfg.to_str().unwrap()])
        .env("OPENSIPS_LSP_BIN", "")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    // missing file → usage-style failure, not a panic
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", "/nonexistent/x.cfg"])
        .env("OPENSIPS_LSP_BIN", "")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "unreadable file exits 2");
    // no files at all
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// The CLI must know about fragments too.
///
/// `check` is what a git hook and a CI job run, and the analyzer it
/// runs is the same one the server runs — but it had no idea a file
/// might be part of something larger.  Hand it a correct split
/// configuration and it reported the parent's routes as undefined;
/// with `--strict` those warnings are errors, so a green
/// configuration failed the build.
#[test]
fn check_understands_a_split_configuration() {
    let dir = setup("split");
    std::fs::create_dir_all(dir.join("inc")).unwrap();
    let root = dir.join("opensips.cfg");
    std::fs::write(
        &root,
        "include_file \"inc/routes.cfg\"\nroute[helper] {\n    exit;\n}\nroute {\n    route(entry);\n}\n",
    )
    .unwrap();
    let frag = dir.join("inc/routes.cfg");
    std::fs::write(&frag, "route[entry] {\n    route(helper);\n}\n").unwrap();

    // the whole configuration, as a hook would pass it
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", "--strict", "--bin", ""])
        .arg(&root)
        .arg(&frag)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        !stdout.contains("helper"),
        "the fragment's parent defines helper; reporting it undefined fails a \
         correct configuration:\n{stdout}"
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "--strict must not fail a correct split configuration:\n{stdout}"
    );

    // and the fragment on its own, which is what a hook passes when
    // only that file changed
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", "--strict", "--bin", ""])
        .arg(&frag)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        !stdout.contains("helper"),
        "the root is right there beside it:\n{stdout}"
    );
    assert_eq!(out.status.code(), Some(0), "{stdout}");

    // a route defined nowhere is still reported, so the silence above
    // is analysis and not a disabled analyzer
    std::fs::write(
        &frag,
        "route[entry] {\n    route(helper);\n    route(NOWHERE);\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", "--bin", ""])
        .arg(&frag)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(stdout.contains("NOWHERE"), "{stdout}");
}

/// The CLI runs the same `modparam` catalogue check the editor does.
///
/// It did not, so a configuration was green in CI and warned about in
/// the editor — the two surfaces disagreeing about the same file.
#[test]
fn check_runs_the_catalogue_check_and_names_the_catalogue() {
    let dir = setup("catalogue");
    let cfg = dir.join("m.cfg");
    // a real usrloc parameter and one no OpenSIPS release exports
    std::fs::write(
        &cfg,
        "route {\n    xlog(\"x\");\n}\nmodparam(\"usrloc\", \"user_column\", \"username\")\nmodparam(\"usrloc\", \"not_a_real_parameter\", 1)\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", cfg.to_str().unwrap()])
        .env("OPENSIPS_LSP_BIN", "")
        .env("OPENSIPS_LSP_SRC", "")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        stdout.contains("not_a_real_parameter"),
        "the catalogue check must run in the CLI; stdout: {stdout}"
    );
    // the version belongs in the message, so a pasted line explains
    // itself without the header
    assert!(
        stdout.contains("is not exported by module 'usrloc' in OpenSIPS"),
        "the finding must name the catalogue; stdout: {stdout}"
    );
    assert!(
        !stdout.contains("user_column"),
        "a real parameter must not warn; stdout: {stdout}"
    );
    // findings are `file:line:col: sev: msg` for other tools to parse,
    // so the header goes to stderr rather than among them
    assert!(
        stderr.contains("modparam checks against OpenSIPS"),
        "the run must say what it judged against; stderr: {stderr}"
    );
}

/// The release checked against is selectable, and selecting one the
/// catalogue really covers changes the answer.
///
/// `proto_bin::bin_async_local_connect_timeout` exists in 3.5.9 and
/// 3.6.9 and was dropped by 4.0: on the newest release it warns and
/// says where it exists, and on 3.6.9 it is simply correct. A test
/// that only checked the header would pass even if the selection
/// changed nothing.
#[test]
fn the_checked_release_is_selectable() {
    let dir = setup("version");
    let cfg = dir.join("v.cfg");
    std::fs::write(
        &cfg,
        "route {\n    xlog(\"x\");\n}\nmodparam(\"proto_bin\", \"bin_async_local_connect_timeout\", 5)\n",
    )
    .unwrap();
    let run = |version: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .args(["check", cfg.to_str().unwrap()])
            .env("OPENSIPS_LSP_BIN", "")
            .env("OPENSIPS_LSP_SRC", "")
            .env("OPENSIPS_LSP_VERSION", version)
            .output()
            .unwrap();
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // the newest release: warns, and says which releases do have it
    let (newest_out, newest_err) = run("");
    assert!(
        newest_out.contains("bin_async_local_connect_timeout"),
        "stdout: {newest_out}"
    );
    assert!(
        newest_out.contains("it exists in"),
        "a parameter another release exports must say so; stdout: {newest_out}"
    );
    assert!(newest_err.contains("4.0.2"), "stderr: {newest_err}");

    // a release that really exports it: silent
    let (older_out, older_err) = run("3.6.9");
    assert!(older_err.contains("3.6.9"), "stderr: {older_err}");
    assert!(
        !older_out.contains("bin_async_local_connect_timeout"),
        "3.6.9 exports it, so there is nothing to warn about; stdout: {older_out}"
    );
}

/// An unsupported release must not quietly become the newest — the
/// run would then report on a release nobody asked about.
#[test]
fn an_unsupported_release_is_reported_not_swallowed() {
    let dir = setup("badversion");
    let cfg = dir.join("b.cfg");
    std::fs::write(&cfg, "route {\n    xlog(\"x\");\n}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", cfg.to_str().unwrap()])
        .env("OPENSIPS_LSP_BIN", "")
        .env("OPENSIPS_LSP_SRC", "")
        .env("OPENSIPS_LSP_VERSION", "9.9.9")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("no built-in catalogue for OpenSIPS 9.9.9"),
        "stderr: {stderr}"
    );
    // and it must say what it DID use, and what it could have used
    assert!(stderr.contains("supported:"), "stderr: {stderr}");
    assert!(stderr.contains("using"), "stderr: {stderr}");
}

/// The checker runs in the config's directory, so relative includes
/// resolve as they do for the real server, and is handed the config
/// by a path that is valid from there.  A bare `fn.cfg` used to make
/// the working directory the empty path (the spawn failed: "cannot
/// run"), and `sub/fn.cfg` was handed over unchanged while the
/// checker already ran inside `sub/`, so it could not open it.
#[test]
fn check_accepts_relative_paths() {
    let dir = setup("relative");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("fn.cfg"), "route {\n    exit;\n}\n").unwrap();
    std::fs::write(dir.join("sub/fn.cfg"), "route {\n    exit;\n}\n").unwrap();
    // stub checker: fails unless the last argument opens from its cwd
    let stub = dir.join("stub.sh");
    std::fs::write(
        &stub,
        "#!/bin/sh\nfor a in \"$@\"; do cfg=\"$a\"; done\n[ -f \"$cfg\" ] && exit 0\necho \"CRITICAL:core:yyerror: parse error in $cfg:1:1-2: cannot open from $(pwd)\" >&2\nexit 255\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut p = std::fs::metadata(&stub).unwrap().permissions();
    p.set_mode(0o755);
    std::fs::set_permissions(&stub, p).unwrap();
    for rel in ["fn.cfg", "sub/fn.cfg", "./sub/fn.cfg"] {
        let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .current_dir(&dir)
            .args(["check", "--bin", stub.to_str().unwrap(), rel])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{rel}: stdout {} stderr {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn check_reads_a_config_that_is_not_utf8() {
    // one latin-1 byte in a comment is not a reason to refuse the file:
    // the editor and the include graph read it, so `check` must too
    let dir = setup("latin1");
    let cfg = dir.join("l.cfg");
    std::fs::write(&cfg, b"# caf\xe9\nroute {\n    route(missing);\n}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", cfg.to_str().unwrap()])
        .env("OPENSIPS_LSP_BIN", "")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("l.cfg:3:11: warning: route 'missing' is not defined"),
        "stdout: {stdout} stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
}

/// `check` on a 98-file configuration: one root, one include per
/// carrier. The routes defined in the 65th and later files were
/// reported as undefined, because the include closure stopped at 64
/// files.
#[test]
fn check_sees_every_include_of_a_wide_configuration() {
    let dir = setup("wide");
    std::fs::create_dir_all(dir.join("inc")).unwrap();
    const N: usize = 97;
    let mut root = String::new();
    for i in 0..N {
        root.push_str(&format!("include_file \"inc/c{i}.cfg\"\n"));
        std::fs::write(
            dir.join(format!("inc/c{i}.cfg")),
            format!("route[C{i}] {{\n    exit;\n}}\n"),
        )
        .unwrap();
    }
    root.push_str("route {\n");
    for i in 0..N {
        root.push_str(&format!("    route(C{i});\n"));
    }
    root.push_str("}\n");
    let cfg = dir.join("opensips.cfg");
    std::fs::write(&cfg, &root).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", "--strict", "--bin", ""])
        .arg(&cfg)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        !stdout.contains("is not defined"),
        "every route is defined in an included file:\n{stdout}"
    );
    assert_eq!(out.status.code(), Some(0), "{stdout}");

    // the negative control: a route defined nowhere is still reported
    root.push_str("route[extra] {\n    route(NOWHERE);\n}\n");
    std::fs::write(&cfg, &root).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .args(["check", "--bin", ""])
        .arg(&cfg)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.contains("route 'NOWHERE' is not defined"),
        "{stdout}"
    );
    assert_eq!(
        stdout.matches("is not defined").count(),
        1,
        "only NOWHERE:\n{stdout}"
    );
}

/// `check` warns when a configuration's include closure stops at the
/// 500-file bound, on the checked file's first line; at 500 files in
/// all, nothing is left out and nothing is said.
#[test]
fn check_says_when_the_include_closure_stops_at_its_bound() {
    for (includes, warned) in [(500usize, true), (499, false)] {
        let dir = setup(&format!("bound-{includes}"));
        std::fs::create_dir_all(dir.join("inc")).unwrap();
        let mut root = String::new();
        for i in 0..includes {
            root.push_str(&format!("include_file \"inc/c{i}.cfg\"\n"));
            std::fs::write(
                dir.join(format!("inc/c{i}.cfg")),
                "route[x] {\n    exit;\n}\n",
            )
            .unwrap();
        }
        let cfg = dir.join("opensips.cfg");
        std::fs::write(&cfg, &root).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .args(["check", "--bin", ""])
            .arg(&cfg)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let said =
            stdout.contains("opensips.cfg:1:1: warning: the include closure stopped at 500 files");
        assert_eq!(said, warned, "{includes} includes:\n{stdout}");
    }
}

/// A git hook passes the path as it stands in the repository. Every
/// spelling of a fragment finds the root one level up.
#[test]
fn a_fragment_finds_its_root_from_every_spelling_of_its_path() {
    let dir = setup("spelling");
    std::fs::create_dir_all(dir.join("inc")).unwrap();
    std::fs::write(
        dir.join("opensips.cfg"),
        "include_file \"inc/r.cfg\"\nroute[main_helper] {\n    exit;\n}\nroute {\n    route(r);\n}\n",
    )
    .unwrap();
    let frag = dir.join("inc/r.cfg");
    std::fs::write(&frag, "route[r] {\n    route(main_helper);\n}\n").unwrap();
    let absolute = frag.display().to_string();
    for (cwd, spelled) in [
        (dir.to_path_buf(), "inc/r.cfg"),
        (dir.to_path_buf(), "./inc/r.cfg"),
        (dir.join("inc"), "r.cfg"),
        (dir.join("inc"), "../inc/r.cfg"),
        (dir.to_path_buf(), absolute.as_str()),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .current_dir(&cwd)
            .args(["check", "--strict", "--bin", "", spelled])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "{spelled}: {stdout}");
    }
    // a finding is printed under the name the user gave
    std::fs::write(&frag, "route[r] {\n    route(gone);\n}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
        .current_dir(&*dir)
        .args(["check", "--bin", "", "inc/r.cfg"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.starts_with("inc/r.cfg:2:11: warning: route 'gone'"),
        "{stdout}"
    );
}

/// The checker runs in the config's directory and names an included
/// file the way the include wrote it. The error lands on the directive,
/// also when the include has the name of the config itself.
#[test]
fn an_error_in_a_relative_include_lands_on_its_directive() {
    let bin = common::required_env("OPENSIPS_LSP_TEST_BIN");
    for name in ["r.cfg", "opensips.cfg"] {
        let dir = setup(&format!("relinc-{name}"));
        std::fs::create_dir_all(dir.join("inc")).unwrap();
        std::fs::write(
            dir.join("opensips.cfg"),
            format!("log_level=2\n\n\ninclude_file \"inc/{name}\"\nroute {{\n    exit;\n}}\n"),
        )
        .unwrap();
        std::fs::write(
            dir.join("inc").join(name),
            "route[r] {\n    exit exit;\n}\n",
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .current_dir("/")
            .args(["check", "--bin", &bin])
            .arg(dir.join("opensips.cfg"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let errors: Vec<&str> = stdout.lines().filter(|l| l.contains(": error: ")).collect();
        assert!(!errors.is_empty(), "the include is broken: {stdout}");
        assert!(
            errors
                .iter()
                .filter(|l| l.contains("in included file"))
                .all(|l| l.contains("opensips.cfg:4:1: "))
                && errors.iter().any(|l| l.contains("in included file")),
            "the include stands on line 4: {stdout}"
        );
    }
}

/// A stub checker at `path` that finds one error in any config.
fn failing_checker(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        "#!/bin/sh\nfor a in \"$@\"; do cfg=\"$a\"; done\necho \"CRITICAL:core:yyerror: parse error in $cfg:2:5-9: planted error\" >&2\nexit 255\n",
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// No binary named: static analysis alone, whether or not an `opensips`
/// is on `PATH`.
#[test]
fn check_without_a_binary_runs_the_analyzer_only() {
    let dir = setup("nobin");
    std::fs::write(dir.join("a.cfg"), "route {\n    route(missing);\n}\n").unwrap();
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    failing_checker(&dir.join("full/opensips"));
    for path in ["empty", "full"] {
        let out = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .current_dir(&dir)
            .args(["check", "a.cfg"])
            .env_remove("OPENSIPS_LSP_BIN")
            .env("PATH", format!("{}:/bin", dir.join(path).display()))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "a.cfg:2:11: warning: route 'missing' is not defined here or in included files\n",
            "PATH={path}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(0), "PATH={path}");
    }
}

/// A relative path to the binary starts where the command was run, and a
/// bare name is looked up on `PATH`.
#[test]
fn check_finds_the_binary_from_the_callers_directory() {
    let dir = setup("relbin");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/a.cfg"), "route {\n    exit;\n}\n").unwrap();
    failing_checker(&dir.join("tools/checker"));
    let path = format!("{}:/bin", dir.join("tools").display());
    for bin in ["tools/checker", "./tools/checker", "checker"] {
        for by_flag in [true, false] {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_opensips-lsp"));
            cmd.current_dir(&dir)
                .arg("check")
                .env_remove("OPENSIPS_LSP_BIN")
                .env("PATH", &path);
            if by_flag {
                cmd.args(["--bin", bin]);
            } else {
                cmd.env("OPENSIPS_LSP_BIN", bin);
            }
            let out = cmd.arg("sub/a.cfg").output().unwrap();
            assert!(
                String::from_utf8_lossy(&out.stdout)
                    .contains("sub/a.cfg:2:5: error: planted error"),
                "{bin}, by flag {by_flag}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
