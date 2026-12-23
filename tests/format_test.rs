//! Formatter contract.
//!
//! The formatter is deliberately line-preserving: it rewrites the
//! leading and trailing whitespace of a line and nothing else.  It
//! never joins, splits or reorders lines, and it never touches a byte
//! inside a string literal or a comment.  That restraint is what makes
//! the safety proof cheap — a config that reformatted into a
//! different parse would be worse than no formatter at all.

mod common;

use opensips_lsp::format;

use opensips_lsp::format::Options;
use std::path::Path;

fn tabs() -> Options {
    Options {
        insert_spaces: false,
        tab_size: 4,
    }
}
fn spaces(n: u32) -> Options {
    Options {
        insert_spaces: true,
        tab_size: n,
    }
}

/// Every line, stripped of leading and trailing whitespace.  Two
/// documents agreeing on this agree on everything the parser can see
/// except indentation — the formatter must never change it.
fn skeleton(text: &str) -> Vec<String> {
    text.lines().map(|l| l.trim().to_string()).collect()
}

#[test]
fn indents_route_bodies_by_brace_depth() {
    let src = "route {\nxlog(\"hi\");\nif (1) {\nexit;\n}\n}\n";
    assert_eq!(
        format::format(src, &tabs()),
        "route {\n\txlog(\"hi\");\n\tif (1) {\n\t\texit;\n\t}\n}\n"
    );
}

#[test]
fn honours_the_clients_indent_settings() {
    let src = "route {\nexit;\n}\n";
    assert_eq!(format::format(src, &spaces(2)), "route {\n  exit;\n}\n");
    assert_eq!(format::format(src, &spaces(4)), "route {\n    exit;\n}\n");
    assert_eq!(format::format(src, &tabs()), "route {\n\texit;\n}\n");
}

#[test]
fn a_closing_brace_dedents_itself() {
    let src = "route {\nif (1) {\nexit;\n}\n}\n";
    let out = format::format(src, &spaces(2));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[3], "  }", "inner close dedents to its opener");
    assert_eq!(lines[4], "}", "outer close returns to column 0");
}

#[test]
fn strips_trailing_whitespace() {
    let src = "route {   \n\texit;\t\n}  \n";
    let out = format::format(src, &tabs());
    assert!(
        out.lines().all(|l| l == l.trim_end()),
        "trailing whitespace survived: {out:?}"
    );
}

#[test]
fn braces_inside_strings_and_comments_do_not_move_the_depth() {
    // a `{` that is not code must not indent everything after it
    let src = "route {\nxlog(\"a { b\");\n# a } here\nexit;\n}\n";
    let out = format::format(src, &spaces(2));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[1], "  xlog(\"a { b\");");
    assert_eq!(lines[2], "  # a } here");
    assert_eq!(lines[3], "  exit;", "depth survived the decorative braces");
    assert_eq!(lines[4], "}");
}

#[test]
fn string_interiors_are_never_reindented() {
    // a literal newline inside a string: the second line belongs to
    // the string's value, so its leading whitespace is data
    let src = "route {\nxlog(\"first\n    second\");\nexit;\n}\n";
    let out = format::format(src, &tabs());
    assert!(
        out.contains("\n    second\");"),
        "string interior was reindented: {out:?}"
    );
}

#[test]
fn block_comment_interiors_keep_their_own_alignment() {
    let src = "route {\n/* aligned\n   like this\n   and this */\nexit;\n}\n";
    let out = format::format(src, &spaces(2));
    assert!(
        out.contains("\n   like this\n   and this */"),
        "comment body was reindented: {out:?}"
    );
}

#[test]
fn is_idempotent() {
    let src = "route {\n   xlog(\"x\");\n\t\tif (1) {\nexit;\n   }\n}\n";
    for opts in [tabs(), spaces(2), spaces(8)] {
        let once = format::format(src, &opts);
        let twice = format::format(&once, &opts);
        assert_eq!(once, twice, "second pass changed the document");
    }
}

#[test]
fn changes_nothing_but_leading_and_trailing_whitespace() {
    let src = "# comment\nloadmodule \"tm.so\"\nmodparam(\"tm\", \"fr_timeout\", 3)\n\
               route {\n  if ($rU == \"x\") {\n t_relay();\n}\n}\n";
    for opts in [tabs(), spaces(2)] {
        let out = format::format(src, &opts);
        assert_eq!(
            skeleton(&out),
            skeleton(src),
            "the formatter altered document content, not just indentation"
        );
    }
}

#[test]
fn blank_lines_survive_as_empty_lines() {
    let src = "route {\n\n\texit;\n\n}\n";
    let out = format::format(src, &tabs());
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[1], "", "a blank line stays blank, never indented");
    assert_eq!(lines[3], "");
    assert_eq!(out.lines().count(), src.lines().count(), "line count moved");
}

#[test]
fn unbalanced_braces_never_produce_negative_indent() {
    let src = "}\n}\nroute {\nexit;\n";
    let out = format::format(src, &spaces(2));
    assert_eq!(out.lines().next().unwrap(), "}");
    assert!(!out.contains("  }"), "depth went negative: {out:?}");
}

#[test]
fn adversarial_input_does_not_panic() {
    for s in [
        "",
        "\n",
        "{",
        "}",
        "\"unterminated",
        "/* unterminated",
        "route {\n\u{1F600} = 1;\n}\n",
        "#",
        "\t\t\t",
    ] {
        let _ = format::format(s, &tabs());
        let _ = format::format(s, &spaces(2));
    }
}

#[test]
fn only_changed_lines_are_edited() {
    // an already-correct line must not be rewritten: a whole-document
    // replace would collapse the client's folding and cursor state
    let src = "route {\n\texit;\n}\n";
    assert!(
        format::format_lines(src, &tabs()).is_empty(),
        "a correctly formatted document produced edits"
    );

    let src = "route {\nexit;\n}\n";
    let edits = format::format_lines(src, &tabs());
    assert_eq!(edits.len(), 1, "only the misindented line needs an edit");
    assert_eq!(edits[0].line, 1);
    assert_eq!(edits[0].text, "\texit;");
}

/// The safety proof, in the form the formatter can carry on every
/// run: reformatting must not move a single thing the analyzer can
/// see.  If indentation changed what counts as a route, a load or a
/// modparam, the formatter has rewritten the config's meaning.
#[test]
fn reformatting_preserves_everything_the_analyzer_sees() {
    use opensips_lsp::analyze;
    let src = "# a config with messy indentation\n\
        loadmodule \"tm.so\"\n\
           loadmodule \"sl.so\"\n\
        modparam(\"tm\", \"fr_timeout\", 3)\n\
        \t\tmodparam(\"tm\", \"fr_timeout\", 3)\n\
        route {\n\
        xlog(\"a { brace } in a string\");\n\
        # a } comment brace\n\
        /* block { with\n\
           braces } inside */\n\
        if ($rU == \"x\") {\n\
        route(RELAY);\n\
        } else {\n\
        route(\"OTHER\");\n\
        }\n\
        }\n\
        route[RELAY] {\n\
        t_relay();\n\
        }\n\
        failure_route[RELAY] {\n\
        exit;\n\
        }\n";

    let before = (
        analyze::route_blocks(src),
        analyze::route_refs(src),
        analyze::loaded_modules(src),
        analyze::modparam_calls(src),
    );
    for opts in [tabs(), spaces(2), spaces(8)] {
        let out = format::format(src, &opts);
        let after = (
            analyze::route_blocks(&out),
            analyze::route_refs(&out),
            analyze::loaded_modules(&out),
            analyze::modparam_calls(&out),
        );
        assert_eq!(
            before.0.len(),
            after.0.len(),
            "route block count changed: {out}"
        );
        assert_eq!(
            before.0.iter().map(|b| &b.name).collect::<Vec<_>>(),
            after.0.iter().map(|b| &b.name).collect::<Vec<_>>(),
            "route block names changed"
        );
        assert_eq!(
            before.1.iter().map(|r| &r.name).collect::<Vec<_>>(),
            after.1.iter().map(|r| &r.name).collect::<Vec<_>>(),
            "route references changed"
        );
        assert_eq!(
            before.2.iter().map(|m| &m.name).collect::<Vec<_>>(),
            after.2.iter().map(|m| &m.name).collect::<Vec<_>>(),
            "loaded modules changed"
        );
        assert_eq!(before.3.len(), after.3.len(), "modparam call count changed");
    }
}

#[test]
fn range_formatting_touches_only_the_requested_lines() {
    use opensips_lsp::format;
    let src = "route {\nexit;\n}\nroute[A] {\nexit;\n}\n";
    let edits = format::format_range(src, &tabs(), 3, 5);
    assert!(
        edits.iter().all(|e| (3..=5).contains(&e.line)),
        "edits escaped the range: {edits:?}"
    );
    assert!(
        edits.iter().any(|e| e.line == 4),
        "the misindented line in range was not edited"
    );
}

/// Brace depth is not the whole story about indentation, which real
/// configs demonstrate immediately: a call whose arguments span lines,
/// a condition broken across lines, and the body of a braceless `if`
/// are all positioned by the author to show what they belong to, and
/// none of it shows up in the brace count.
#[test]
fn a_line_continuing_the_previous_statement_keeps_its_own_indent() {
    // arguments spanning lines: the hanging indent is the author's
    let src = "route {\nnats_publish(\"topic\",\n        \"payload\");\nexit;\n}\n";
    let out = format::format(src, &spaces(4));
    assert!(
        out.contains("\n        \"payload\");"),
        "a hanging argument indent was flattened: {out:?}"
    );
    // and the statement after it is back under brace depth
    assert!(out.contains("\n    exit;"), "{out:?}");
}

#[test]
fn a_condition_broken_across_lines_keeps_its_own_indent() {
    let src = "route {\nif ($rU == \"a\"\n        || $rU == \"b\") {\nexit;\n}\n}\n";
    let out = format::format(src, &spaces(4));
    assert!(
        out.contains("\n        || $rU == \"b\") {"),
        "a continued condition was flattened: {out:?}"
    );
    // the body still indents from the brace that opened
    assert!(out.contains("\n        exit;"), "{out:?}");
}

/// The one that matters most: dedenting a braceless `if` body makes it
/// READ as though it runs unconditionally.  The parse would not change
/// — which is exactly why a formatter must not do it.
#[test]
fn a_braceless_if_body_is_not_dedented_into_a_lie() {
    let src = "route {\nif (!($rU =~ \"x\"))\n        return;\nexit;\n}\n";
    let out = format::format(src, &spaces(4));
    assert!(
        out.contains("\n        return;"),
        "the braceless if body was dedented, so it now reads as unconditional: {out:?}"
    );
}

#[test]
fn blank_and_comment_lines_do_not_end_a_statement() {
    // a comment between a call and its continuation must not make the
    // continuation look like a fresh statement
    let src = "route {\nf(\"a\",\n# why\n        \"b\");\nexit;\n}\n";
    let out = format::format(src, &spaces(4));
    assert!(out.contains("\n        \"b\");"), "{out:?}");
}

#[test]
fn a_statement_ending_line_still_reindents_the_next() {
    // each terminator, in a fixture where it makes sense
    let cases = [
        // after `;`
        ("route {\nx;\nexit;\n}\n", 2, "    exit;"),
        // after `{`
        ("route {\nif (1) {\nexit;\n}\n}\n", 2, "        exit;"),
        // after `}`
        ("route {\nif (1) {\n}\nexit;\n}\n", 3, "    exit;"),
    ];
    for (src, line, want) in cases {
        let out = format::format(src, &spaces(4));
        assert_eq!(
            out.lines().nth(line).unwrap(),
            want,
            "a line after a statement terminator must be re-indented: {out:?}"
        );
    }
}

/// A CRLF document's carriage returns belong to the line endings, and
/// a `LineEdit` carries the line WITHOUT its ending (see its docs): an
/// edit whose text ended in `\r` doubled every reformatted line's
/// carriage return once the server applied it up to, not over, the
/// existing one.
#[test]
fn crlf_edits_carry_no_line_ending() {
    let src = "route {\r\nexit;\r\n}\r\n";
    let edits = format::format_lines(src, &tabs());
    assert_eq!(edits.len(), 1, "{edits:?}");
    assert_eq!(edits[0].line, 1);
    assert_eq!(edits[0].text, "\texit;");
    // and the whole-document form keeps the CRLF endings intact
    assert_eq!(format::format(src, &tabs()), "route {\r\n\texit;\r\n}\r\n");
}

/// `case` and `default` labels sit one level inside the switch and
/// what they guard one level further, as the samples OpenSIPS ships
/// lay it out (`modules/event_rabbitmq/samples/event_rabbitmq.cfg`).
#[test]
fn a_case_body_is_indented_under_its_label() {
    let src = "route {\nswitch ($rU) {\ncase \"1\":\ncase \"2\":\nexit;\ndefault:\nif ($rd) {\ndrop;\n}\n}\nexit;\n}\n";
    assert_eq!(
        format::format(src, &tabs()),
        "route {\n\tswitch ($rU) {\n\t\tcase \"1\":\n\t\tcase \"2\":\n\t\t\texit;\n\t\tdefault:\n\t\t\tif ($rd) {\n\t\t\t\tdrop;\n\t\t\t}\n\t}\n\texit;\n}\n"
    );
    // a switch inside a case nests the same way
    let nested =
        "route {\nswitch ($rU) {\ncase 1:\nswitch ($rd) {\ndefault:\nexit;\n}\nbreak;\n}\n}\n";
    assert_eq!(
        format::format(nested, &tabs()),
        "route {\n\tswitch ($rU) {\n\t\tcase 1:\n\t\t\tswitch ($rd) {\n\t\t\t\tdefault:\n\t\t\t\t\texit;\n\t\t\t}\n\t\t\tbreak;\n\t}\n}\n"
    );
    // `default` and `case` as parts of other words are not labels
    let words = "route {\n$var(default_x) = 1;\ncase_x();\ncasex();\nexit;\n}\n";
    assert_eq!(
        format::format(words, &tabs()),
        "route {\n\t$var(default_x) = 1;\n\tcase_x();\n\tcasex();\n\texit;\n}\n"
    );
}

/// The shipped sample is already laid out this way: formatting it
/// moves nothing inside its switch.
#[test]
fn the_shipped_samples_switch_is_left_as_it_is() {
    let tree = common::required_env("OPENSIPS_LSP_TEST_TREE");
    let text = std::fs::read_to_string(
        Path::new(&tree).join("modules/event_rabbitmq/samples/event_rabbitmq.cfg"),
    )
    .unwrap();
    let at = text
        .lines()
        .position(|l| l.trim() == "switch ($retcode) {")
        .expect("the sample has its switch");
    let moved: Vec<u32> = format::format_lines(&text, &tabs())
        .into_iter()
        .map(|e| e.line)
        .filter(|&l| l as usize >= at && (l as usize) < at + 12)
        .collect();
    assert_eq!(moved, Vec::<u32>::new());
}

/// A line that starts inside a string or comment keeps its own layout,
/// but the code after the literal counts for the lines below it.
#[test]
fn code_after_a_multi_line_literal_counts() {
    let src = "route {\nif ($var(a) == \"one\ntwo\") {\nexit;\n}\n/* why\n*/ if (1) {\nxlog(\"a\nb\");\nexit;\n}\n}\nroute[x] {\nexit;\n}\n";
    let want = "route {\n\tif ($var(a) == \"one\ntwo\") {\n\t\texit;\n\t}\n\t/* why\n*/ if (1) {\n\t\txlog(\"a\nb\");\n\t\texit;\n\t}\n}\nroute[x] {\n\texit;\n}\n";
    assert_eq!(format::format(src, &tabs()), want);
}

/// `cfg.lex:735`: a string holds every byte up to its closing quote,
/// blanks before a newline included, and a block comment's text is the
/// author's.
#[test]
fn trailing_blanks_inside_a_string_or_a_comment_stay() {
    for eol in ["\n", "\r\n"] {
        let src = "route {\nxlog(\"line one   \n   line two\t\n end\");  \n/* why  \n  not  \n*/  \nexit; # done  \n}\n"
            .replace('\n', eol);
        let want = "route {\n\txlog(\"line one   \n   line two\t\n end\");  \n/* why  \n  not  \n*/  \n\texit; # done\n}\n"
            .replace('\n', eol);
        let out = format::format(&src, &tabs());
        // the lines a literal continues into are left as they are, so
        // only the line that opens one is at stake here
        let line = |t: &str, n: usize| t.split(eol).nth(n).unwrap_or("").to_string();
        assert_eq!(line(&out, 1), line(&want, 1), "the string's first line");
        assert_eq!(line(&out, 2), line(&want, 2), "the string's second line");
        assert_eq!(
            line(&out, 4).trim_start(),
            line(&want, 4),
            "the comment's first line"
        );
        assert_eq!(line(&out, 5), line(&want, 5), "the comment's second line");
        assert_eq!(
            line(&out, 7).trim_start(),
            "exit; # done",
            "blanks after code and after a `#` comment go"
        );
    }
}
