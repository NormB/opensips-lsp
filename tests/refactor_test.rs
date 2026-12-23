//! Extract-route and duplicate-loadmodule removal.
//!
//! Both refuse more than they accept, on purpose. A refactoring that
//! silently changes what a config does is worse than one that declines.

mod common;
use opensips_lsp::logic;

const CFG: &str = "\
loadmodule \"tm.so\"
route {
    xlog(\"one\");
    xlog(\"two\");
    exit;
}
route[EXTRACTED] {
    exit;
}
";

#[test]
fn a_selection_becomes_a_new_route_and_a_call_in_its_place() {
    // lines 2..3 are the two xlog calls
    let plan = logic::extract_route(CFG, 2, 3).expect("extractable");
    assert_eq!(
        plan.name, "EXTRACTED_2",
        "the obvious name is taken, so the next free one is used"
    );
    assert_eq!(plan.start_line, 2);
    assert_eq!(plan.end_line, 3);
    assert_eq!(
        plan.call_line, "    route(EXTRACTED_2);",
        "the call keeps the indentation of what it replaces"
    );
    assert!(
        plan.block.starts_with("route[EXTRACTED_2] {"),
        "{:?}",
        plan.block
    );
    assert!(
        plan.block.contains("xlog(\"one\");"),
        "selected line 2 moves into the new route block: {:?}",
        plan.block
    );
    assert!(
        plan.block.contains("xlog(\"two\");"),
        "selected line 3 moves into the new route block: {:?}",
        plan.block
    );
    // the new block goes after the enclosing one, never inside it
    assert_eq!(plan.insert_line, 6);
}

#[test]
fn a_selection_outside_any_route_block_is_not_extractable() {
    assert!(logic::extract_route(CFG, 0, 0).is_none(), "loadmodule line");
}

#[test]
fn a_selection_covering_the_blocks_own_braces_is_refused() {
    // line 1 opens the block, line 5 closes it
    assert!(
        logic::extract_route(CFG, 1, 3).is_none(),
        "includes the opener"
    );
    assert!(
        logic::extract_route(CFG, 3, 5).is_none(),
        "includes the closer"
    );
}

#[test]
fn an_unbalanced_selection_is_refused() {
    let text = "route {\n    if (1) {\n        exit;\n    }\n}\n";
    // just the `if (1) {` line: taking it alone would strand its brace
    assert!(
        logic::extract_route(text, 1, 1).is_none(),
        "the if (1) {{ line alone would leave its closing brace behind: {text:?}"
    );
    // the whole balanced if-block is fine
    assert!(
        logic::extract_route(text, 1, 3).is_some(),
        "lines 1..3 hold the whole if-block with both braces, so it can move: {text:?}"
    );
}

/// `return` leaves the route it is written in.  Move it into a new
/// route and it returns to the caller instead — the flow after the
/// extracted call now runs when it did not before.  That is a
/// behaviour change no editor should make silently.
#[test]
fn a_selection_containing_return_is_refused() {
    let text = "route {\n    xlog(\"x\");\n    return;\n    exit;\n}\n";
    assert!(
        logic::extract_route(text, 1, 2).is_none(),
        "contains return"
    );
    assert!(
        logic::extract_route(text, 1, 1).is_some(),
        "the same selection without return is fine"
    );
    // a `return` inside a string or comment is not a return
    let text = "route {\n    xlog(\"return\");\n    # return\n    exit;\n}\n";
    assert!(
        logic::extract_route(text, 1, 2).is_some(),
        "decorative returns"
    );
}

#[test]
fn a_blank_selection_is_refused() {
    let text = "route {\n\n\n    exit;\n}\n";
    assert!(
        logic::extract_route(text, 1, 2).is_none(),
        "lines 1..2 are blank, so there is nothing to move into a new route: {text:?}"
    );
}

#[test]
fn duplicate_loadmodules_are_found_after_the_first() {
    let text = "loadmodule \"tm.so\"\nloadmodule \"sl.so\"\nloadmodule \"tm.so\"\n\
                # loadmodule \"tm.so\"\nloadmodule \"sl.so\"\nroute { exit; }\n";
    assert_eq!(
        logic::duplicate_loadmodules(text)
            .iter()
            .map(|s| (s.start_line, s.start_col, s.end_line, s.end_col))
            .collect::<Vec<_>>(),
        vec![(2, 0, 3, 0), (4, 0, 5, 0)],
        "the first occurrence stays; a commented one is not a load"
    );
}

#[test]
fn a_document_without_duplicates_reports_none() {
    assert!(
        logic::duplicate_loadmodules(CFG).is_empty(),
        "the fixture loads tm.so once, so no loadmodule line is a duplicate"
    );
}

#[test]
fn adversarial_input_does_not_panic() {
    for s in [
        "",
        "route {",
        "}",
        "route {\n\n}",
        "loadmodule",
        "route {\n é;\n :\n case:\n else\n",
        "route {\n\0;\n}}\n{\n",
    ] {
        for first in 0..5 {
            for last in 0..5 {
                let _ = logic::extract_route(s, first, last);
            }
        }
        let _ = logic::extract_route(s, 0, 99);
        let _ = logic::duplicate_loadmodules(s);
    }
}

/// A CRLF line ends with two bytes. An offset that counts one drifts by
/// a byte a line, and the `return` below is then looked up in the string
/// above it.
#[test]
fn a_return_is_seen_in_a_crlf_document() {
    let mut text = String::from("route {\n");
    for i in 0..12 {
        text.push_str(&format!("    xlog(\"{i}\");\n"));
    }
    text.push_str("    if ($rm == \"INVITE\") {\n");
    text.push_str("        xlog(\"request $rm is not for this proxy, handing it back\");\n");
    text.push_str("        return;\n    }\n    t_relay();\n}\n");
    let crlf = text.replace('\n', "\r\n");
    for doc in [&text, &crlf] {
        assert!(
            logic::extract_route(doc, 14, 15).is_none(),
            "the selection holds a `return`: {doc:?}"
        );
        assert!(
            logic::extract_route(doc, 14, 14).is_some(),
            "the xlog line alone can move: {doc:?}"
        );
    }
}

#[test]
fn the_new_block_has_the_line_ending_of_the_document() {
    let text = "route {\r\n    xlog(\"one\");\r\n    exit;\r\n}\r\n";
    let plan = logic::extract_route(text, 1, 1).expect("extractable");
    assert_eq!(
        plan.block,
        "route[EXTRACTED] {\r\n    xlog(\"one\");\r\n}\r\n"
    );
}

/// A closing brace on the last line, with no newline after it: the new
/// block still starts on a line of its own.
#[test]
fn the_new_block_starts_its_own_line_at_the_end_of_the_text() {
    let plan = logic::extract_route("route {\n    xlog(\"one\");\n    exit;\n}", 1, 1)
        .expect("extractable");
    assert_eq!(plan.block, "\nroute[EXTRACTED] {\n    xlog(\"one\");\n}\n");
}

/// `cfg.y:2122-2141`: only a `brk_action`, a statement inside a
/// `while`, `for` or `switch` body, can be a `break`; `cfg.y:2217-2251`:
/// `case` and `default` stand only in a `switch` body; `cfg.y:2161-2177`:
/// `else` belongs to the `if` before it.
#[test]
fn a_selection_that_depends_on_the_code_around_it_is_refused() {
    // the selected lines carry a `>` in column 0
    for text in [
        "route {\n    while ($var(i) < 3) {\n>        xlog(\"x\");\n>        break;\n    }\n}\n",
        "route {\n    while ($var(i) < 3) {\n>        if ($var(i) == 2) {\n>            break;\n>        }\n    }\n}\n",
        "route {\n    switch ($rm) {\n>        case \"INVITE\":\n>            xlog(\"x\");\n    }\n}\n",
        "route {\n    switch ($rm) {\n        case 1:\n            exit;\n>        default:\n>            xlog(\"x\");\n    }\n}\n",
        // the second half of an if/else
        "route {\n    if ($rm == \"INVITE\")\n        xlog(\"a\");\n>    else\n>        xlog(\"b\");\n}\n",
        "route {\n    if ($rm == \"INVITE\") {\n        xlog(\"a\");\n    }\n>    else {\n>        xlog(\"b\");\n>    }\n}\n",
        // the first half
        "route {\n>    if ($rm == \"INVITE\") {\n>        xlog(\"a\");\n>    }\n    # why\n    else {\n        xlog(\"b\");\n    }\n}\n",
        // the body of a braceless `if`, `else` and `while`
        "route {\n    if ($rm == \"INVITE\")\n>        xlog(\"a\");\n    exit;\n}\n",
        "route {\n    if ($rm == \"INVITE\") {\n        exit;\n    } else # c\n>        xlog(\"b\");\n    exit;\n}\n",
        "route {\n    while ($var(i) < 3)\n>        $var(i) = $var(i) + 1;\n    exit;\n}\n",
        // half a statement, at either end
        "route {\n>    xlog(\"L_INFO\",\n        \"x\");\n    exit;\n}\n",
        "route {\n    xlog(\"L_INFO\",\n>        \"x\");\n    exit;\n}\n",
        // inside a string and inside a comment
        "route {\n    xlog(\"one;\n>two;\n>\");\n    exit;\n}\n",
        "route {\n>    xlog(\"one\"); xlog(\"two;\n three\");\n    exit;\n}\n",
        "route {\n    /* off;\n>    xlog(\"x\");\n    */\n    exit;\n}\n",
        "route {\n>    xlog(\"x\"); /* why\n    not */\n    exit;\n}\n",
        // a `break` of the loop outside, after a braceless loop ended
        "route {\n    while ($var(i) < 3) {\n>        while ($var(j) < 3) xlog(\"x\");\n>        break;\n    }\n}\n",
        // the closing brace shares its line with the next route
        "route {\n>    xlog(\"x\");\n    exit;\n} route[b] {\n    exit;\n}\n",
    ] {
        assert!(
            selected(text).is_none(),
            "moving the marked lines changes what the config does:\n{text}"
        );
    }
}

/// The marked lines of `text`, planned for extraction.
fn selected(text: &str) -> Option<logic::ExtractPlan> {
    let marked: Vec<u32> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with('>'))
        .map(|(i, _)| i as u32)
        .collect();
    let doc = text.replace("\n>", "\n");
    let (first, last) = (marked[0], marked[marked.len() - 1]);
    logic::extract_route(&doc, first, last)
}

#[test]
fn a_whole_loop_or_switch_with_its_own_breaks_is_extractable() {
    for text in [
        "route {\n>    while ($var(i) < 3) {\n>        if ($var(i) == 2) {\n>            break;\n>        }\n>    }\n    exit;\n}\n",
        "route {\n>    switch ($rm) {\n>        case \"INVITE\":\n>            xlog(\"x\");\n>            break;\n>        default:\n>            exit;\n>    }\n    exit;\n}\n",
        // braceless bodies: `cfg.y:2102` takes a lone `brk_action`
        "route {\n>    while ($var(i) < 3)\n>        if ($var(i) == 2)\n>            xlog(\"x\");\n>        else\n>            break;\n    exit;\n}\n",
        // the first statements under a label, and a whole if/else
        "route {\n    switch ($rm) {\n        case \"INVITE\":\n>            xlog(\"x\");\n            break;\n    }\n}\n",
        "route {\n>    if ($rm == \"INVITE\") {\n>        xlog(\"a\");\n>    } else {\n>        xlog(\"b\");\n>    }\n    exit;\n}\n",
        // the words in a string, a comment and a variable name
        "route {\n>    # break; return; else\n>    xlog(\"break; case 1: $avp(default)\");\n    exit;\n}\n",
    ] {
        assert!(
            selected(text).is_some(),
            "the marked lines stand on their own:\n{text}"
        );
    }
}

/// Every extraction the planner accepts, over every range of lines of a
/// config with loops, a switch and braceless bodies, leaves a config the
/// real parser accepts.
#[test]
fn every_accepted_extraction_still_parses() {
    let bin = common::required_env("OPENSIPS_LSP_TEST_BIN");
    let dir = common::Scratch::numbered_dir("oslsp-rf-proof");
    let text = "\
route {
    $var(i) = 0;
    while ($var(i) < 3) {
        if ($var(i) == 2) {
            xlog(\"two\");
            break;
        }
        $var(i) = $var(i) + 1;
    }
    if ($rm == \"INVITE\")
        xlog(\"a\");
    else
        xlog(\"b\");
    switch ($rm) {
        case \"BYE\":
            xlog(\"bye\");
            break;
        default:
            xlog(\"other\");
    }
    if ($rm == \"ACK\") {
        exit;
    }
    else {
        xlog(\"L_INFO\",
            \"c\");
    }
    exit;
}
";
    let cfg = dir.join("t.cfg");
    std::fs::write(&cfg, text).unwrap();
    assert!(
        !common::syntax_error(&bin, &cfg),
        "the fixture itself must parse"
    );
    let lines: Vec<&str> = text.lines().collect();
    let mut accepted = 0;
    for first in 0..lines.len() {
        for last in first..lines.len() {
            let Some(plan) = logic::extract_route(text, first as u32, last as u32) else {
                continue;
            };
            accepted += 1;
            let mut out: Vec<&str> = lines[..first].to_vec();
            out.push(&plan.call_line);
            out.extend(&lines[last + 1..]);
            let after = format!("{}\n{}", out.join("\n"), plan.block);
            std::fs::write(&cfg, &after).unwrap();
            assert!(
                !common::syntax_error(&bin, &cfg),
                "extracting lines {first}..={last} broke the config:\n{after}"
            );
        }
    }
    assert!(accepted > 20, "only {accepted} ranges were extractable");
}
