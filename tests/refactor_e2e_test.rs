//! Refactorings over real LSP stdio, and the proof that the edits are
//! applicable: each one is applied to the buffer here and the result
//! checked, because a `WorkspaceEdit` that looks right in JSON and
//! corrupts the file is the failure that matters.

mod common;
use common::Server;
use std::cmp::Reverse;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::Receiver;

fn boot(
    tag: &str,
    text: &str,
) -> (
    common::Scratch,
    Server,
    Receiver<serde_json::Value>,
    ChildStdin,
    String,
) {
    let dir_scratch = common::Scratch::new(&format!("oslsp-rf-{tag}"));
    let dir = dir_scratch.path().to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("t.cfg");
    std::fs::write(&cfg, text).unwrap();
    let uri = format!("file://{}", cfg.display());

    let mut child = Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env("OPENSIPS_LSP_BIN", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        &dir,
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
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
            "textDocument":{"uri":uri,"languageId":"opensips-cfg","version":1,"text":text}}}),
    );
    (dir_scratch, child, rx, stdin, uri)
}

fn actions(
    stdin: &mut ChildStdin,
    rx: &Receiver<serde_json::Value>,
    uri: &str,
    id: i64,
    from: u32,
    to: u32,
) -> Vec<serde_json::Value> {
    common::write_msg(
        stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":id,"method":"textDocument/codeAction","params":{
            "textDocument":{"uri":uri},
            "range":{"start":{"line":from,"character":0},"end":{"line":to,"character":0}},
            "context":{"diagnostics":[]}}}),
    );
    common::wait_for(rx, |v| v["id"] == id, "codeAction")["result"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Apply a `WorkspaceEdit`'s line-oriented edits to `text`, the way a
/// client does: last edit first, so earlier ranges stay valid.
fn apply(text: &str, action: &serde_json::Value, uri: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut edits: Vec<&serde_json::Value> = action["edit"]["changes"][uri]
        .as_array()
        .expect("edits")
        .iter()
        .collect();
    edits.sort_by_key(|e| Reverse(e["range"]["start"]["line"].as_u64().unwrap()));
    for e in edits {
        let s = e["range"]["start"]["line"].as_u64().unwrap() as usize;
        let el = e["range"]["end"]["line"].as_u64().unwrap() as usize;
        let ec = e["range"]["end"]["character"].as_u64().unwrap();
        let new = e["newText"].as_str().unwrap();
        if ec == 0 && el > s {
            // a whole-line range: replace those lines outright
            lines.splice(s..el, new.lines().map(str::to_string));
        } else if ec == 0 && el == s {
            // an insertion at the start of a line
            lines.splice(s..s, new.lines().map(str::to_string));
        } else {
            lines.splice(s..=el, new.lines().map(str::to_string));
        }
    }
    lines.join("\n") + "\n"
}

#[test]
fn extracting_a_selection_produces_an_applicable_edit() {
    let src =
        "loadmodule \"tm.so\"\nroute {\n    xlog(\"one\");\n    xlog(\"two\");\n    exit;\n}\n";
    let (_scratch, mut child, rx, mut stdin, uri) = boot("extract", src);
    let acts = actions(&mut stdin, &rx, &uri, 2, 2, 4);
    let extract = acts
        .iter()
        .find(|a| a["kind"] == "refactor.extract")
        .expect("an extract action");
    assert_eq!(extract["title"], "Extract into route[EXTRACTED]");

    let out = apply(src, extract, &uri);
    assert_eq!(
        out,
        "loadmodule \"tm.so\"\nroute {\n    route(EXTRACTED);\n    exit;\n}\n\
         route[EXTRACTED] {\n    xlog(\"one\");\n    xlog(\"two\");\n}\n",
        "applied result:\n{out}"
    );
    let _ = child.kill();
}

#[test]
fn a_selection_that_would_change_behaviour_offers_no_extraction() {
    let src = "route {\n    xlog(\"x\");\n    return;\n}\n";
    let (_scratch, mut child, rx, mut stdin, uri) = boot("return", src);
    let acts = actions(&mut stdin, &rx, &uri, 2, 1, 3);
    assert!(
        !acts.iter().any(|a| a["kind"] == "refactor.extract"),
        "a selection containing `return` must not be extractable: {acts:?}"
    );
    let _ = child.kill();
}

#[test]
fn duplicate_loadmodules_can_be_removed_and_the_result_is_clean() {
    let src =
        "loadmodule \"tm.so\"\nloadmodule \"sl.so\"\nloadmodule \"tm.so\"\nroute {\n    exit;\n}\n";
    let (_scratch, mut child, rx, mut stdin, uri) = boot("dupes", src);
    let acts = actions(&mut stdin, &rx, &uri, 2, 0, 0);
    let organize = acts
        .iter()
        .find(|a| a["kind"] == "source.organizeImports")
        .expect("an organize action");
    assert_eq!(organize["title"], "Remove 1 duplicate loadmodule line");

    let out = apply(src, organize, &uri);
    assert_eq!(
        out, "loadmodule \"tm.so\"\nloadmodule \"sl.so\"\nroute {\n    exit;\n}\n",
        "applied result:\n{out}"
    );
    // the surviving order is the original order: nothing was sorted
    assert!(
        out.find("tm.so").unwrap() < out.find("sl.so").unwrap(),
        "load order must not change"
    );
    let _ = child.kill();
}

#[test]
fn a_document_without_duplicates_offers_no_removal() {
    let src = "loadmodule \"tm.so\"\nroute {\n    exit;\n}\n";
    let (_scratch, mut child, rx, mut stdin, uri) = boot("nodupes", src);
    let acts = actions(&mut stdin, &rx, &uri, 2, 0, 0);
    assert!(
        !acts.iter().any(|a| a["kind"] == "source.organizeImports"),
        "{acts:?}"
    );
    let _ = child.kill();
}

/// `cfg.y:1650`: a `loadmodule` is the keyword and a string, with no
/// terminator, so one line can hold several. Only the repeated
/// statement goes; the line goes with it when nothing else is on it.
#[test]
fn removing_a_duplicate_loadmodule_keeps_the_rest_of_its_line() {
    let src = "loadmodule \"sl.so\" loadmodule \"tm.so\" loadmodule \"sl.so\"\n\
               loadmodule \"tm.so\" # transactions, é\n\
               /* é */ loadmodule \"tm.so\"\n\
               \x20 loadmodule \"sl.so\" \n\
               route {\n    exit;\n}\n";
    let (_scratch, mut child, rx, mut stdin, uri) = boot("inline", src);
    let acts = actions(&mut stdin, &rx, &uri, 2, 0, 0);
    let organize = acts
        .iter()
        .find(|a| a["kind"] == "source.organizeImports")
        .expect("an organize action");
    assert_eq!(organize["title"], "Remove 4 duplicate loadmodule lines");
    let edits = organize["edit"]["changes"][&uri].as_array().expect("edits");
    let mut lines: Vec<Vec<u16>> = src
        .split_inclusive('\n')
        .map(|l| l.encode_utf16().collect())
        .collect();
    let mut at: Vec<(usize, usize, usize, usize)> = edits
        .iter()
        .map(|e| {
            let n = |p: &str, f: &str| e["range"][p][f].as_u64().unwrap() as usize;
            (
                n("start", "line"),
                n("start", "character"),
                n("end", "line"),
                n("end", "character"),
            )
        })
        .collect();
    at.sort_by_key(|e| Reverse((e.0, e.1)));
    for (sl, sc, el, ec) in at {
        let tail = lines[el][ec..].to_vec();
        lines[sl].truncate(sc);
        lines[sl].extend(tail);
        lines.drain(sl + 1..=el);
    }
    let out: String = lines
        .iter()
        .map(|l| String::from_utf16(l).unwrap())
        .collect();
    assert_eq!(
        out,
        "loadmodule \"sl.so\" loadmodule \"tm.so\" \n \
         # transactions, é\n\
         /* é */ \n\
         route {\n    exit;\n}\n",
        "applied result:\n{out}"
    );
    let _ = child.kill();
}

/// Clicking a line number selects from its first column to the first
/// column of the next line.
#[test]
fn one_whole_line_can_be_extracted_and_a_cursor_cannot() {
    let src = "loadmodule \"tm.so\"\nroute {\n    xlog(\"one\");\n    exit;\n}\n";
    let (_scratch, mut child, rx, mut stdin, uri) = boot("extract-line", src);
    let mut offered = |id, from, to| {
        actions(&mut stdin, &rx, &uri, id, from, to)
            .into_iter()
            .find(|a| a["kind"] == "refactor.extract")
    };
    let extract = offered(2, 2, 3).expect("an extract action for one line");
    assert_eq!(
        apply(src, &extract, &uri),
        "loadmodule \"tm.so\"\nroute {\n    route(EXTRACTED);\n    exit;\n}\n\
         route[EXTRACTED] {\n    xlog(\"one\");\n}\n",
        "only the selected line moves"
    );
    assert!(offered(3, 2, 2).is_none(), "a cursor selects nothing");
    let _ = child.kill();
}
