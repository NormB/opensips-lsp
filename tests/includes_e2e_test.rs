//! Include-awareness + analyzer diagnostics over real stdio LSP:
//! cross-file definition, include-aware completion, and fast
//! (no-save, debounced) analyzer diagnostics.

mod common;
use common::Server;
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::Duration;

fn setup(base: &Path) -> (String, String) {
    std::fs::create_dir_all(base).unwrap();
    std::fs::write(base.join("inc.cfg"), "route[helper] {\n    exit;\n}\n").unwrap();
    let main_text = "include_file \"inc.cfg\"\nroute {\n    route(helper);\n}\n";
    let main = base.join("main.cfg");
    std::fs::write(&main, main_text).unwrap();
    (format!("file://{}", main.display()), main_text.to_string())
}

fn start(
    base: &Path,
    init_opts: serde_json::Value,
) -> (Server, Receiver<serde_json::Value>, ChildStdin) {
    let mut child = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env("OPENSIPS_LSP_BIN", "")
            .env("OPENSIPS_LSP_ANALYZER_DEBOUNCE_MS", "10")
            .env(
                "OPENSIPS_LSP_CACHE_DIR",
                base.join("cache").display().to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        base,
    );
    let rx = common::spawn_reader(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "capabilities":{}, "initializationOptions": init_opts}}),
    );
    common::wait_for(&rx, |v| v["id"] == 1, "init");
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    (child, rx, stdin)
}

#[test]
fn cross_file_definition_and_route_completion() {
    let base_scratch = common::Scratch::new("oslsp-inc");
    let base = base_scratch.path().to_path_buf();
    let (uri, text) = setup(&base);
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    // definition of `helper` (line 2, inside the name) → inc.cfg
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/definition","params":{
        "textDocument":{"uri":uri},"position":{"line":2,"character":11}}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 2, "definition");
    let target = v["result"]["uri"].as_str().expect("cross-file location");
    assert!(
        target.ends_with("inc.cfg"),
        "definition must be in the include: {v}"
    );
    assert_eq!(v["result"]["range"]["start"]["line"], 0);
    // route( completion offers the include's route
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"textDocument/completion","params":{
        "textDocument":{"uri":uri},"position":{"line":2,"character":10}}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 3, "completion");
    let labels: Vec<&str> = v["result"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert!(
        labels.contains(&"helper"),
        "include-defined route completes: {labels:?}"
    );
    child.kill().ok();
}

#[test]
fn analyzer_diags_appear_on_change_without_save() {
    let base_scratch = common::Scratch::new("oslsp-and");
    let base = base_scratch.path().to_path_buf();
    let (uri, text) = setup(&base);
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    // break the ref WITHOUT saving: analyzer diag must arrive
    let broken = "include_file \"inc.cfg\"\nroute {\n    route(gone);\n}\n";
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":2},
        "contentChanges":[{"text":broken}]}}),
    );
    let diag = common::wait_for(
        &rx,
        |v| {
            v["method"] == "textDocument/publishDiagnostics"
                && !v["params"]["diagnostics"]
                    .as_array()
                    .unwrap_or(&vec![])
                    .is_empty()
        },
        "analyzer diagnostics",
    );
    let ds = diag["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert!(
        ds[0]["message"].as_str().unwrap().contains("gone"),
        "the analyzer diagnostic must name the undefined route gone: {ds:?}"
    );
    assert_eq!(ds[0]["source"], "opensips-lsp");
    assert_eq!(ds[0]["severity"], 2, "warning");
    assert_eq!(ds[0]["range"]["start"]["line"], 2);
    assert_eq!(diag["params"]["version"], 2);
    // fix it again: diags must clear
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":3},
        "contentChanges":[{"text":text}]}}),
    );
    let clear = common::wait_for(
        &rx,
        |v| v["method"] == "textDocument/publishDiagnostics" && v["params"]["version"] == 3,
        "clear",
    );
    assert!(
        clear["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty(),
        "restoring the route ref must clear the diagnostics: {clear}"
    );
    child.kill().ok();
}

#[test]
fn analyzer_diags_can_be_disabled() {
    let base_scratch = common::Scratch::new("oslsp-anoff");
    let base = base_scratch.path().to_path_buf();
    let (uri, _) = setup(&base);
    let (mut child, rx, mut stdin) = start(
        &base,
        serde_json::json!({"opensipsPath":"", "analyzerDiagnostics": false}),
    );
    let broken = "route {\n    route(gone);\n}\n";
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":broken}}}),
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":2},
        "contentChanges":[{"text":broken.replace("gone", "also_gone")}]}}),
    );
    // bounded negative check: a hover round-trip after the debounce
    // window; no non-empty publish may precede its response
    std::thread::sleep(Duration::from_millis(150));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":9,"method":"textDocument/hover","params":{
        "textDocument":{"uri":uri},"position":{"line":0,"character":1}}}),
    );
    loop {
        let v = common::wait_for(
            &rx,
            |v| v["id"] == 9 || v["method"] == "textDocument/publishDiagnostics",
            "hover or diags",
        );
        if v["id"] == 9 {
            break;
        }
        assert!(
            v["params"]["diagnostics"].as_array().unwrap().is_empty(),
            "no analyzer diagnostics when disabled: {v}"
        );
    }
    child.kill().ok();
}

#[test]
fn references_and_rename_cross_include_files() {
    let base_scratch = common::Scratch::new("oslsp-xref");
    let base = base_scratch.path().to_path_buf();
    let (uri, text) = setup(&base);
    let inc_path = base.join("inc.cfg");
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    // references from the call site must include the include's def
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/references","params":{
        "textDocument":{"uri":uri},"position":{"line":2,"character":11},
        "context":{"includeDeclaration":true}}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 2, "references");
    let locs = v["result"].as_array().expect("locations");
    assert_eq!(locs.len(), 2, "1 ref in main + 1 def in include: {locs:?}");
    assert!(
        locs.iter()
            .any(|l| l["uri"].as_str().unwrap().ends_with("inc.cfg")),
        "the include's definition must be listed: {locs:?}"
    );
    // rename must edit BOTH files
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"textDocument/rename","params":{
        "textDocument":{"uri":uri},"position":{"line":2,"character":11},"newName":"assist"}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 3, "rename");
    let changes = v["result"]["changes"].as_object().expect("changes");
    assert_eq!(
        changes.len(),
        2,
        "edits in main.cfg AND inc.cfg: {changes:?}"
    );
    let inc_uri = format!("file://{}", inc_path.display());
    let inc_edits = changes
        .get(&inc_uri)
        .and_then(|e| e.as_array())
        .expect("include edits");
    assert_eq!(inc_edits.len(), 1);
    assert_eq!(inc_edits[0]["newText"], "assist");
    child.kill().ok();
}

#[test]
fn include_file_errors_surface_on_the_root_document() {
    let base_scratch = common::Scratch::new("oslsp-fdiag");
    let base = base_scratch.path().to_path_buf();
    let (uri, text) = setup(&base);
    // stub checker attributing the error to the INCLUDE's absolute
    // path, exactly like the real parser does
    let stub = base.join("stub.sh");
    let sub = base.join("inc.cfg");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho \"CRITICAL:core:yyerror: parse error in {}:2:7-11: syntax error\" >&2\nexit 255\n",
            sub.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mut perm = std::fs::metadata(&stub).unwrap().permissions();
    perm.set_mode(0o755);
    std::fs::set_permissions(&stub, perm).unwrap();

    let (mut child, rx, mut stdin) = start(
        &base,
        serde_json::json!({"opensipsPath": stub.display().to_string()}),
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    let diag = common::wait_for(
        &rx,
        |v| {
            v["method"] == "textDocument/publishDiagnostics"
                && !v["params"]["diagnostics"]
                    .as_array()
                    .unwrap_or(&vec![])
                    .is_empty()
        },
        "re-attributed diagnostic",
    );
    assert_eq!(diag["params"]["uri"], serde_json::json!(uri));
    let ds = diag["params"]["diagnostics"].as_array().unwrap();
    let m = ds[0]["message"].as_str().unwrap();
    assert!(m.contains("inc.cfg"), "names the include: {m}");
    assert!(m.contains("line 2"), "carries the include-local line: {m}");
    assert!(m.contains("syntax error"), "{m}");
    // anchored at the include_file directive (line 0)
    assert_eq!(ds[0]["range"]["start"]["line"], 0);
    child.kill().ok();
}

/// Go-to-definition on a route defined in the 91st of 97 includes.
///
/// The include closure stopped at 64 files, so the editor answered
/// `null` here and listed the call as undefined.
#[test]
fn definition_reaches_a_route_in_the_91st_include() {
    let base_scratch = common::Scratch::new("oslsp-inc-wide");
    let base = base_scratch.path().to_path_buf();
    std::fs::create_dir_all(base.join("inc")).unwrap();
    const N: usize = 97;
    let mut text = String::new();
    for i in 0..N {
        text.push_str(&format!("include_file \"inc/c{i}.cfg\"\n"));
        std::fs::write(
            base.join(format!("inc/c{i}.cfg")),
            format!("route[C{i}] {{\n    exit;\n}}\n"),
        )
        .unwrap();
    }
    // line N + 1 is the call
    text.push_str("route {\n    route(C90);\n}\n");
    let main = base.join("opensips.cfg");
    std::fs::write(&main, &text).unwrap();
    let uri = format!("file://{}", main.display());
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/definition","params":{
        "textDocument":{"uri":uri},"position":{"line":N + 1,"character":11}}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 2, "definition");
    let target = v["result"]["uri"]
        .as_str()
        .unwrap_or_else(|| panic!("a cross-file location: {v}"));
    assert!(target.ends_with("inc/c90.cfg"), "{v}");
    let _ = child.kill();
}

/// Completion inside `include_file "inc/` offers the files in `inc/`,
/// and the edit replaces only the part typed after the last `/`.
#[test]
fn include_paths_complete_from_the_including_files_directory() {
    let base_scratch = common::Scratch::new("oslsp-inc-paths");
    let base = base_scratch.path().to_path_buf();
    std::fs::create_dir_all(base.join("inc/routes")).unwrap();
    std::fs::write(base.join("inc/globals.inc"), "log_level = 3\n").unwrap();
    std::fs::write(base.join("inc/notes.txt"), "not a config\n").unwrap();
    let text = "include_file \"inc/gl\"\n";
    let main = base.join("opensips.cfg");
    std::fs::write(&main, text).unwrap();
    let uri = format!("file://{}", main.display());
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    // the cursor after `inc/gl`
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{
        "textDocument":{"uri":uri},"position":{"line":0,"character":20}}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 2, "completion");
    let items = v["result"].as_array().unwrap_or_else(|| panic!("{v}"));
    let labels: Vec<&str> = items.iter().filter_map(|i| i["label"].as_str()).collect();
    assert_eq!(labels, vec!["globals.inc", "routes/"], "{v}");
    let globals = &items[0];
    assert_eq!(globals["kind"], 17, "CompletionItemKind.File: {globals}");
    assert_eq!(items[1]["kind"], 19, "CompletionItemKind.Folder");
    assert_eq!(
        globals["textEdit"]["range"],
        serde_json::json!({"start":{"line":0,"character":18},"end":{"line":0,"character":20}}),
        "only `gl` is replaced: {globals}"
    );
    assert_eq!(globals["textEdit"]["newText"], "globals.inc");
    let _ = child.kill();
}

/// The editor shows the same warning: a root whose include closure
/// stopped at the 500-file bound carries it on its first line.
#[test]
fn a_root_whose_closure_stops_at_the_bound_is_told_so() {
    let base_scratch = common::Scratch::new("oslsp-inc-bound");
    let base = base_scratch.path().to_path_buf();
    std::fs::create_dir_all(base.join("inc")).unwrap();
    let mut text = String::new();
    for i in 0..500 {
        text.push_str(&format!("include_file \"inc/c{i}.cfg\"\n"));
        std::fs::write(
            base.join(format!("inc/c{i}.cfg")),
            "route[x] {\n    exit;\n}\n",
        )
        .unwrap();
    }
    let main = base.join("opensips.cfg");
    std::fs::write(&main, &text).unwrap();
    let uri = format!("file://{}", main.display());
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    let v = common::wait_for(
        &rx,
        |v| v["method"] == "textDocument/publishDiagnostics" && v["params"]["uri"] == uri,
        "diagnostics on the root",
    );
    let hit = v["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| {
            d["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("the include closure stopped at 500 files"))
        })
        .cloned();
    let d = hit.unwrap_or_else(|| panic!("no bound warning: {v}"));
    assert_eq!(d["range"]["start"]["line"], 0, "{d}");
    let _ = child.kill();
}

/// The name in `t_on_failure("fwd")` is a failure route's, here and in
/// the included files; a `route[fwd]` is a different thing.
#[test]
fn a_failure_route_name_is_not_a_route_name_in_an_include() {
    let base_scratch = common::Scratch::new("oslsp-ns");
    let base = base_scratch.path().to_path_buf();
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(
        base.join("inc.cfg"),
        "route[fwd] {\n    exit;\n}\nroute[only] {\n    exit;\n}\nfailure_route[far] {\n    exit;\n}\n",
    )
    .unwrap();
    let text = "include_file \"inc.cfg\"\nroute {\n    t_on_failure(\"fwd\");\n    t_on_failure(\"far\");\n    t_on_failure(\"only\");\n}\nfailure_route[fwd] {\n    exit;\n}\n";
    let uri = format!("file://{}", base.join("main.cfg").display());
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    for (id, line, ch, want) in [
        (10, 2, 19, Some(("main.cfg", 6))),
        (11, 6, 15, Some(("main.cfg", 6))),
        (12, 3, 19, Some(("inc.cfg", 6))),
        (13, 4, 19, None),
    ] {
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"textDocument/definition","params":{
            "textDocument":{"uri":uri},"position":{"line":line,"character":ch}}}),
        );
        let v = common::wait_for(&rx, |v| v["id"] == id, "definition");
        let got = v["result"]["uri"].as_str().map(|u| {
            (
                u.rsplit('/').next().unwrap_or(""),
                v["result"]["range"]["start"]["line"].as_i64().unwrap(),
            )
        });
        assert_eq!(got, want, "line {line}: {v}");
    }
    child.kill().ok();
}

/// An edit that adds or removes a route, or an include, changes what
/// the other open files of the configuration may call.
#[test]
fn an_edit_to_a_fragment_republishes_the_open_root() {
    let base_scratch = common::Scratch::new("oslsp-l3");
    let base = base_scratch.path().to_path_buf();
    let (uri, text) = setup(&base);
    let inc = base.join("inc.cfg");
    std::fs::write(&inc, "route[other] {\n    exit;\n}\n").unwrap();
    std::fs::write(base.join("deep.cfg"), "route[helper] {\n    exit;\n}\n").unwrap();
    let inc_uri = format!("file://{}", inc.display());
    let (mut child, rx, mut stdin) = start(&base, serde_json::json!({"opensipsPath":""}));
    for (u, t) in [
        (&uri, text.as_str()),
        (&inc_uri, "route[other] {\n    exit;\n}\n"),
    ] {
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":u,"languageId":"opensips-cfg","version":1,"text":t}}}),
        );
    }
    let root_says = |helper_missing: bool, what: &str| {
        common::wait_for(
            &rx,
            |v| {
                v["method"] == "textDocument/publishDiagnostics"
                    && v["params"]["uri"] == uri
                    && v["params"]["diagnostics"].to_string().contains("helper") == helper_missing
            },
            what,
        )
    };
    root_says(true, "the root's own warning");
    for (version, fragment, missing) in [
        // two edits in a row: the pass that runs compares with the text
        // before the first
        (2, "route[helper] {\n    exit;\n}\n", None),
        (3, "route[helper] {\n    exit;\n}\n#\n", Some(false)),
        (4, "route[other] {\n    exit;\n}\n", Some(true)),
        (5, "include_file \"deep.cfg\"\n", Some(false)),
    ] {
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
            "textDocument":{"uri":inc_uri,"version":version},
            "contentChanges":[{"text":fragment}]}}),
        );
        if let Some(missing) = missing {
            root_says(missing, &format!("the root after edit {version}"));
        }
    }
    // an edit that leaves the routes alone says nothing about the root
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":inc_uri,"version":6},
        "contentChanges":[{"text":"include_file \"deep.cfg\"\n# more\n"}]}}),
    );
    common::wait_for(
        &rx,
        |v| {
            assert_ne!(
                v["params"]["uri"], uri,
                "the root was published again for an edit that defines nothing new"
            );
            v["params"]["uri"] == inc_uri && v["params"]["version"] == 6
        },
        "the fragment's own publish",
    );
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        rx.try_iter().all(|v| v["params"]["uri"] != uri),
        "the root was published again for an edit that defines nothing new"
    );
    child.kill().ok();
}
