//! Feature-exercise e2e: every advertised capability driven over real
//! stdio LSP against a SYNTHETIC OpenSIPS tree — hermetic, no gating.

mod common;
use common::Server;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn mk_tree(root: &Path) {
    let w = |p: PathBuf, c: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, c).unwrap();
    };
    w(
        root.join("modules/mymod/README.md"),
        "# mymod\n\n### Exported Parameters\n\n#### my_param (string)\n\nA parameter.\n\n### Exported Functions\n\n#### my_func(arg)\n\nDoes things.\n",
    );
    w(
        root.join("modules/othermod/README.md"),
        "# othermod\n\n### Exported Functions\n\n#### other_func()\n\nOther things.\n\n\
         #### my_func(first, second)\n\nThe other one.\n",
    );
    w(
        root.join("docs/manual/Script-CoreFunctions.md"),
        "# Core\n\n## core_fn(x)\n\nA core function.\n",
    );
    w(
        root.join("docs/manual/Script-CoreParameters.md"),
        "# Core\n\n## Core parameters\n\n### core_param\n\nA core parameter.\n",
    );
    w(
        root.join("docs/manual/Script-CoreVar.md"),
        "# Vars\n\n## Reference Variables\n\n### Request URI - $ru\n\nThe request URI.\n",
    );
}

const DOC: &str = "loadmodule \"mymod.so\"\nroute[helper] {\n    my_func(\"x\");\n}\nroute {\n    route(helper);\n}\n";

fn labels(v: &serde_json::Value) -> Vec<String> {
    v["result"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|i| i["label"].as_str().unwrap_or("").to_string())
        .collect()
}

#[test]
fn all_features_over_stdio_against_a_synthetic_tree() {
    let base_scratch = common::Scratch::new("oslsp-feat");
    let base = base_scratch.path().to_path_buf();
    let tree = base.join("tree");
    mk_tree(&tree);
    let cache = base.join("cache");
    let cfg = base.join("t.cfg");
    std::fs::write(&cfg, DOC).unwrap();
    let uri = format!("file://{}", cfg.display());

    let mut child = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            // config via initializationOptions below, NOT env: proves the
            // option path; env supplies only the cache dir (env-only knob)
            .env_remove("OPENSIPS_LSP_BIN")
            .env_remove("OPENSIPS_LSP_SRC")
            .env("OPENSIPS_LSP_CACHE_DIR", cache.display().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        &base,
    );
    let rx = common::spawn_reader(&mut child);
    let mut stdin = child.stdin.take().unwrap();

    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "capabilities":{},
        "initializationOptions":{
            "opensipsPath":"",
            "opensipsSrc": tree.display().to_string(),
            "checkTimeoutMs": 1234
        }}}),
    );
    common::wait_for(&rx, |v| v["id"] == 1, "initialize");
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    let ready = common::wait_for(
        &rx,
        |v| {
            v["method"] == "window/logMessage"
                && v["params"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ready (")
        },
        "readiness",
    );
    let msg = ready["params"]["message"].as_str().unwrap().to_string();
    assert!(msg.contains("2 documented modules"), "harvest count: {msg}");
    assert!(msg.contains("1 core functions"), "core count: {msg}");

    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":DOC}}}),
    );

    // completion in code offers loaded-module + core functions + core params
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{
            "textDocument":{"uri":uri},"position":{"line":2,"character":6}}}),
    );
    let l = labels(&common::wait_for(&rx, |v| v["id"] == 2, "code completion"));
    assert!(l.contains(&"my_func".to_string()), "{l:?}");
    assert!(
        l.contains(&"core_fn".to_string()),
        "code completion must offer core functions: {l:?}"
    );
    assert!(
        l.contains(&"core_param".to_string()),
        "code completion must offer core params: {l:?}"
    );
    assert!(
        !l.contains(&"other_func".to_string()),
        "othermod is NOT loaded: {l:?}"
    );

    // hover over a module function
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":4,"method":"textDocument/hover","params":{
            "textDocument":{"uri":uri},"position":{"line":2,"character":5}}}),
    );
    let h = common::wait_for(&rx, |v| v["id"] == 4, "hover");
    assert!(
        h["result"]["contents"]["value"]
            .as_str()
            .unwrap_or("")
            .contains("my_func(arg)"),
        "hover: {h}"
    );

    // goto definition: route(helper) on line 5, cursor on 'helper' (col 11)
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":5,"method":"textDocument/definition","params":{
            "textDocument":{"uri":uri},"position":{"line":5,"character":11}}}),
    );
    let d = common::wait_for(&rx, |v| v["id"] == 5, "definition");
    assert_eq!(d["result"]["range"]["start"]["line"], 1, "definition: {d}");

    // didChange: load othermod too and reference $ru; completion follows the LIVE buffer
    let doc2 = format!("loadmodule \"othermod.so\"\n{DOC}route {{ xlog(\"$\"); }}\n");
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
            "textDocument":{"uri":uri,"version":2},
            "contentChanges":[{"text": doc2}]}}),
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":6,"method":"textDocument/completion","params":{
            "textDocument":{"uri":uri},"position":{"line":3,"character":6}}}),
    );
    let l = labels(&common::wait_for(
        &rx,
        |v| v["id"] == 6,
        "post-change completion",
    ));
    assert!(
        l.contains(&"other_func".to_string()),
        "didChange must update the live buffer: {l:?}"
    );

    // pvar completion right after the '$' in the appended route (line 8)
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":7,"method":"textDocument/completion","params":{
            "textDocument":{"uri":uri},"position":{"line":8,"character":15}}}),
    );
    let l = labels(&common::wait_for(&rx, |v| v["id"] == 7, "pvar completion"));
    assert_eq!(l, vec!["$ru".to_string()], "pvar completion: {l:?}");

    // didClose: the document store forgets the file → hover yields null
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didClose","params":{
            "textDocument":{"uri":uri}}}),
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":8,"method":"textDocument/hover","params":{
            "textDocument":{"uri":uri},"position":{"line":2,"character":5}}}),
    );
    let h = common::wait_for(&rx, |v| v["id"] == 8, "post-close hover");
    assert!(h["result"].is_null(), "closed docs must be forgotten: {h}");

    // second server against the same tree must hit the cache
    child.kill().ok();
    let mut child2 = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env_remove("OPENSIPS_LSP_BIN")
            .env_remove("OPENSIPS_LSP_SRC")
            .env("OPENSIPS_LSP_CACHE_DIR", cache.display().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        &base,
    );
    let rx2 = common::spawn_reader(&mut child2);
    let mut stdin2 = child2.stdin.take().unwrap();
    common::write_msg(
        &mut stdin2,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "capabilities":{},
            "initializationOptions":{"opensipsPath":"","opensipsSrc": tree.display().to_string()}}}),
    );
    common::wait_for(&rx2, |v| v["id"] == 1, "init 2");
    common::write_msg(
        &mut stdin2,
        &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    let ready2 = common::wait_for(
        &rx2,
        |v| {
            v["method"] == "window/logMessage"
                && v["params"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ready (")
        },
        "readiness 2",
    );
    assert!(
        ready2["params"]["message"]
            .as_str()
            .unwrap()
            .contains(", cached"),
        "second start must hit the cache: {ready2}"
    );
    child2.kill().ok();
}

#[test]
fn signature_help_and_pvar_text_edits() {
    let base_scratch = common::Scratch::new("oslsp-sig");
    let base = base_scratch.path().to_path_buf();
    let tree = base.join("tree");
    mk_tree(&tree);
    let doc = "loadmodule \"mymod.so\"\nroute {\n    my_func(\n    $r\n}\n";
    let cfg = base.join("s.cfg");
    std::fs::write(&cfg, doc).unwrap();
    let uri = format!("file://{}", cfg.display());

    let mut child = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env_remove("OPENSIPS_LSP_BIN")
            .env_remove("OPENSIPS_LSP_SRC")
            .env(
                "OPENSIPS_LSP_CACHE_DIR",
                base.join("cache").display().to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        &base,
    );
    let rx = common::spawn_reader(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "capabilities":{},
        "initializationOptions":{"opensipsPath":"","opensipsSrc": tree.display().to_string()}}}),
    );
    let init = common::wait_for(&rx, |v| v["id"] == 1, "init");
    let sig_caps = &init["result"]["capabilities"]["signatureHelpProvider"];
    assert!(
        sig_caps["triggerCharacters"]
            .as_array()
            .map(|a| a.iter().any(|c| c == "(") && a.iter().any(|c| c == ","))
            .unwrap_or(false),
        "signatureHelp triggers ( and , must be advertised: {init}"
    );
    let comp_triggers = &init["result"]["capabilities"]["completionProvider"]["triggerCharacters"];
    assert!(
        comp_triggers
            .as_array()
            .map(|a| a.iter().any(|c| c == "$"))
            .unwrap_or(false),
        "completion must trigger on $"
    );
    // each directory of an include path opens the next list
    assert!(
        comp_triggers
            .as_array()
            .map(|a| a.iter().any(|c| c == "/"))
            .unwrap_or(false),
        "completion must trigger on / inside an include path: {comp_triggers}"
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    common::wait_for(
        &rx,
        |v| {
            v["method"] == "window/logMessage"
                && v["params"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ready")
        },
        "ready log",
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":doc}}}),
    );
    // signature help just after `my_func(`
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/signatureHelp","params":{
        "textDocument":{"uri":uri},"position":{"line":2,"character":12}}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 2, "signatureHelp");
    assert_eq!(v["result"]["signatures"][0]["label"], "my_func(arg)");
    assert_eq!(v["result"]["activeParameter"], 0);
    // pvar completion replaces the typed `$r`, not appends to it
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"textDocument/completion","params":{
        "textDocument":{"uri":uri},"position":{"line":3,"character":6}}}),
    );
    let v = common::wait_for(&rx, |v| v["id"] == 3, "completion");
    let items = v["result"].as_array().expect("items");
    let ru = items
        .iter()
        .find(|i| i["label"] == "$ru")
        .expect("$ru item");
    let te = &ru["textEdit"];
    assert_eq!(te["newText"], "$ru", "insert the full pvar: {ru}");
    assert_eq!(te["range"]["start"]["line"], 3);
    assert_eq!(te["range"]["start"]["character"], 4, "edit starts at the $");
    assert_eq!(
        te["range"]["end"]["character"], 6,
        "edit ends at the cursor"
    );
    child.kill().ok();
}

#[test]
fn undocumented_modparam_warns_between_saves() {
    let base_scratch = common::Scratch::new("oslsp-catv");
    let base = base_scratch.path().to_path_buf();
    let tree = base.join("tree");
    mk_tree(&tree); // mymod documents my_param
    let doc = "loadmodule \"mymod.so\"\nroute {\n    exit;\n}\n";
    let cfg = base.join("c.cfg");
    std::fs::write(&cfg, doc).unwrap();
    let uri = format!("file://{}", cfg.display());
    let mut child = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env_remove("OPENSIPS_LSP_BIN")
            .env_remove("OPENSIPS_LSP_SRC")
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
        &base,
    );
    let rx = common::spawn_reader(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "capabilities":{},
        "initializationOptions":{"opensipsPath":"","opensipsSrc": tree.display().to_string()}}}),
    );
    common::wait_for(&rx, |v| v["id"] == 1, "init");
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    common::wait_for(
        &rx,
        |v| {
            v["method"] == "window/logMessage"
                && v["params"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ready")
        },
        "ready",
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":doc}}}),
    );
    // type an undocumented param: warning must arrive without a save
    let broken =
        "loadmodule \"mymod.so\"\nmodparam(\"mymod\", \"bad_param\", 1)\nroute {\n    exit;\n}\n";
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
        "catalog warning",
    );
    let ds = diag["params"]["diagnostics"].as_array().unwrap();
    let m = ds[0]["message"].as_str().unwrap();
    assert!(m.contains("bad_param") && m.contains("mymod"), "{m}");
    assert_eq!(ds[0]["severity"], 2);
    assert_eq!(ds[0]["range"]["start"]["line"], 1);
    // a DOCUMENTED param clears it
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":3},
        "contentChanges":[{"text": broken.replace("bad_param", "my_param")}]}}),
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
        "a documented param must clear the catalog warning: {clear}"
    );
    child.kill().ok();
}

#[test]
fn completion_offers_nothing_inside_a_comment() {
    let base_scratch = common::Scratch::new("oslsp-feat-cmt");
    let base = base_scratch.path().to_path_buf();
    let tree = base.join("tree");
    mk_tree(&tree);
    let doc = "loadmodule \"mymod.so\"\nroute {\n    # my_\n    /* my_\n    */ my_\n}\n";
    let cfg = base.join("c.cfg");
    std::fs::write(&cfg, doc).unwrap();
    let uri = format!("file://{}", cfg.display());
    let mut child = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env("OPENSIPS_LSP_BIN", "")
            .env("OPENSIPS_LSP_SRC", tree.display().to_string())
            .env(
                "OPENSIPS_LSP_CACHE_DIR",
                base.join("cache").display().to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        &base,
    );
    let rx = common::spawn_reader(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),
    );
    common::wait_for(&rx, |v| v["id"] == 1, "initialize");
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    common::wait_for(
        &rx,
        |v| {
            v["method"] == "window/logMessage"
                && v["params"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ready (")
        },
        "readiness",
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":doc}}}),
    );
    // (line, character, expect my_func offered)
    for (id, (line, ch, offered)) in [
        (2, 9, false),
        // a column past the end of the line stays on that line
        (2, 99, false),
        (3, 10, false),
        (4, 10, true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = 10 + id as i64;
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"textDocument/completion","params":{
                "textDocument":{"uri":uri},"position":{"line":line,"character":ch}}}),
        );
        let l = labels(&common::wait_for(&rx, |v| v["id"] == id, "completion"));
        assert_eq!(
            l.contains(&"my_func".to_string()),
            offered,
            "line {line} col {ch}: {l:?}"
        );
    }
    let _ = child.kill();
}

/// Boots the server on `doc` with the synthetic tree and the given
/// client capabilities.
fn boot(
    tag: &str,
    doc: &str,
    capabilities: serde_json::Value,
) -> (
    common::Scratch,
    Server,
    std::sync::mpsc::Receiver<serde_json::Value>,
    std::process::ChildStdin,
    String,
) {
    let base = common::Scratch::new(&format!("oslsp-feat-{tag}"));
    let tree = base.join("tree");
    mk_tree(&tree);
    let uri = format!("file://{}", base.join("c.cfg").display());
    let mut child = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env("OPENSIPS_LSP_BIN", "")
            .env("OPENSIPS_LSP_SRC", tree.display().to_string())
            .env(
                "OPENSIPS_LSP_CACHE_DIR",
                base.join("cache").display().to_string(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        &base,
    );
    let rx = common::spawn_reader(&mut child);
    let mut stdin = child.stdin.take().unwrap();
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"capabilities":capabilities}}),
    );
    common::wait_for(&rx, |v| v["id"] == 1, "initialize");
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"initialized","params":{}}),
    );
    common::wait_for(
        &rx,
        |v| {
            v["method"] == "window/logMessage"
                && v["params"]["message"]
                    .as_str()
                    .unwrap_or("")
                    .contains("ready (")
        },
        "readiness",
    );
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":doc}}}),
    );
    (base, child, rx, stdin, uri)
}

/// Two modules export `my_func`, and the one the configuration loads is
/// loaded by a file it includes.
#[test]
fn a_module_loaded_in_an_included_file_is_loaded() {
    let doc = "include_file \"modules.inc\"\nroute {\n    my_func(\"x\", \"y\");\n}\n";
    let (base, mut child, rx, mut stdin, uri) = boot("included", doc, serde_json::json!({}));
    std::fs::write(base.join("modules.inc"), "loadmodule \"othermod.so\"\n").unwrap();
    let mut ask = |id: i64, method: &str, params: serde_json::Value| {
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        );
        common::wait_for(&rx, |v| v["id"] == id, method)["result"].clone()
    };
    let doc = serde_json::json!({"uri":uri});
    let hover = ask(
        10,
        "textDocument/hover",
        serde_json::json!({"textDocument":doc,"position":{"line":2,"character":6}}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("module othermod")),
        "{hover}"
    );
    let help = ask(
        11,
        "textDocument/signatureHelp",
        serde_json::json!({"textDocument":doc,"position":{"line":2,"character":12}}),
    );
    assert_eq!(help["signatures"][0]["label"], "my_func(first, second)");
    let hints = ask(
        12,
        "textDocument/inlayHint",
        serde_json::json!({"textDocument":doc,
            "range":{"start":{"line":0,"character":0},"end":{"line":4,"character":0}}}),
    );
    let hints: Vec<&str> = hints
        .as_array()
        .expect("hints")
        .iter()
        .map(|h| h["label"].as_str().expect("a label"))
        .collect();
    assert_eq!(hints, vec!["first:", "second:"]);
    child.kill().ok();
}

/// Whether a position is in a string depends on the lines above it.
#[test]
fn completion_reads_a_string_that_spans_lines() {
    let doc = "loadmodule \"mymod.so\"\nroute {\n    xlog(\"one\n    my_\n    two\"); my_\n}\n";
    let (_scratch, mut child, rx, mut stdin, uri) = boot("span", doc, serde_json::json!({}));
    for (id, line, ch, offered) in [(10, 3, 7, false), (11, 4, 14, true)] {
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"textDocument/completion","params":{
                "textDocument":{"uri":uri},"position":{"line":line,"character":ch}}}),
        );
        let l = labels(&common::wait_for(&rx, |v| v["id"] == id, "completion"));
        assert_eq!(
            l.contains(&"my_func".to_string()),
            offered,
            "line {line} col {ch}: {l:?}"
        );
    }
    let _ = child.kill();
}

/// LSP 3.17, `completionItem.snippetSupport`: a client that does not
/// declare it inserts `$1` as text.
#[test]
fn a_client_without_snippet_support_gets_plain_completions() {
    let doc = "loadmodule \"mymod.so\"\nroute {\n    my_\n}\n";
    for (tag, capabilities, snippet) in [
        ("plain", serde_json::json!({}), false),
        (
            "snippets",
            serde_json::json!({"textDocument":{"completion":{"completionItem":{"snippetSupport":true}}}}),
            true,
        ),
    ] {
        let (_scratch, mut child, rx, mut stdin, uri) = boot(tag, doc, capabilities);
        // the live setting does not override what the client can do
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","method":"workspace/didChangeConfiguration","params":{
                "settings":{"snippetCompletions":true}}}),
        );
        common::write_msg(
            &mut stdin,
            &serde_json::json!({"jsonrpc":"2.0","id":10,"method":"textDocument/completion","params":{
                "textDocument":{"uri":uri},"position":{"line":2,"character":7}}}),
        );
        let v = common::wait_for(&rx, |v| v["id"] == 10, "completion");
        let item = v["result"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["label"] == "my_func")
            .expect("my_func offered");
        assert_eq!(item["insertTextFormat"] == 2, snippet, "{tag}: {item}");
        let _ = child.kill();
    }
}
