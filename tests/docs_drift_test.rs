//! Documentation drift gate.
//!
//! The docs are the product for everyone who has not read
//! `src/server.rs`, so a page that undersells a shipped capability is
//! a defect exactly like a page that promises a missing one.  This
//! gate derives the truth from the running server and the source —
//! the capabilities a real `initialize` answers with, the options the
//! server reads, the settings the client contributes, the size of the
//! built-in catalogue — and fails when a page does not document it.

mod common;

use std::collections::BTreeSet;
use std::process::{Command, Stdio};

fn root() -> &'static str {
    env!("CARGO_MANIFEST_DIR")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(format!("{}/{rel}", root())).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The `capabilities` object of the server's answer to `initialize`,
/// from a client that supports pull diagnostics.
fn advertised(tag: &str) -> serde_json::Value {
    let scratch = common::Scratch::new(&format!("oslsp-docs-drift-{tag}"));
    std::fs::create_dir_all(scratch.path()).expect("the scratch directory");
    let mut child = common::Server::new(
        Command::new(env!("CARGO_BIN_EXE_opensips-lsp"))
            .env("OPENSIPS_LSP_BIN", "")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server starts"),
        scratch.path(),
    );
    let rx = common::spawn_reader(&mut child);
    let mut stdin = child.stdin.take().expect("the server's stdin");
    common::write_msg(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "capabilities": {
            "textDocument": {"diagnostic": {"dynamicRegistration": false}},
            "workspace": {"diagnostics": {"refreshSupport": true}}
        }}}),
    );
    let init = common::wait_for(&rx, |v| v["id"] == 1, "initialize");
    init["result"]["capabilities"].clone()
}

/// Every top-level `*Provider` capability the server advertises.
fn advertised_providers(caps: &serde_json::Value) -> BTreeSet<String> {
    caps.as_object()
        .expect("capabilities is an object")
        .iter()
        .filter(|(name, value)| name.ends_with("Provider") && !value.is_null())
        .map(|(name, _)| name.clone())
        .collect()
}

/// One documented feature: a heading, table row or bullet lead whose
/// title names the feature, and the text that belongs to it.
#[derive(Debug)]
struct Section {
    title: String,
    body: String,
}

/// The features a page documents, one [`Section`] each, lower-cased:
/// every table row whose first cell is bold (`| **Hover** | ... |`),
/// every heading with the text up to the next heading, and every bullet
/// with a bold lead (`- **Hover** ...`) with its continuation lines.
fn sections(page: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    // the heading whose section runs to the next heading, and the
    // bullet whose section runs to its last indented continuation line;
    // a bullet or table row under a heading is part of the heading's
    // section too
    let mut heading: Option<usize> = None;
    let mut bullet: Option<usize> = None;
    let bold_lead = |text: &str| {
        text.strip_prefix("**")
            .and_then(|rest| rest.split_once("**"))
            .map(|(title, _)| title.to_string())
    };
    for line in page.to_lowercase().lines() {
        if line.starts_with('#') {
            out.push(Section {
                title: line.trim_start_matches('#').trim().to_string(),
                body: String::new(),
            });
            heading = Some(out.len() - 1);
            bullet = None;
            continue;
        }
        if let Some(title) = line.strip_prefix("| ").and_then(bold_lead) {
            out.push(Section {
                title,
                body: line.to_string(),
            });
            bullet = None;
        } else if let Some(title) = line.strip_prefix("- ").and_then(bold_lead) {
            out.push(Section {
                title,
                body: line.to_string(),
            });
            bullet = Some(out.len() - 1);
        } else if let Some(at) = bullet {
            if line.starts_with(' ') {
                out[at].body.push('\n');
                out[at].body.push_str(line);
            } else {
                bullet = None;
            }
        }
        if let Some(at) = heading {
            out[at].body.push('\n');
            out[at].body.push_str(line);
        }
    }
    out
}

/// What a page must hold for one capability: a section whose title
/// contains `title`, and whose title or body contains each of `body`.
struct Required {
    provider: &'static str,
    title: &'static str,
    body: &'static [&'static str],
}

/// One requirement per advertised capability. The coverage assertion
/// below forces a new capability to add its row here, so this table
/// cannot quietly fall behind the server.
const REQUIRED: &[Required] = &[
    Required {
        provider: "callHierarchyProvider",
        title: "call hierarchy",
        body: &[],
    },
    Required {
        provider: "codeActionProvider",
        title: "quick fix",
        body: &[],
    },
    Required {
        provider: "codeLensProvider",
        title: "code lens",
        body: &[],
    },
    Required {
        provider: "completionProvider",
        title: "completion",
        body: &[],
    },
    Required {
        provider: "definitionProvider",
        title: "definition",
        body: &[],
    },
    Required {
        provider: "diagnosticProvider",
        title: "pull diagnostic",
        body: &[],
    },
    Required {
        provider: "documentFormattingProvider",
        title: "format",
        body: &[],
    },
    Required {
        provider: "documentRangeFormattingProvider",
        title: "format",
        body: &["range formatting"],
    },
    Required {
        provider: "documentHighlightProvider",
        title: "highlights",
        body: &[],
    },
    Required {
        provider: "documentLinkProvider",
        title: "include link",
        body: &[],
    },
    Required {
        provider: "documentSymbolProvider",
        title: "document symbol",
        body: &[],
    },
    Required {
        provider: "foldingRangeProvider",
        title: "fold",
        body: &[],
    },
    Required {
        provider: "hoverProvider",
        title: "hover",
        body: &[],
    },
    Required {
        provider: "inlayHintProvider",
        title: "inlay hint",
        body: &[],
    },
    Required {
        provider: "referencesProvider",
        title: "reference",
        body: &[],
    },
    Required {
        provider: "renameProvider",
        title: "rename",
        body: &[],
    },
    Required {
        provider: "selectionRangeProvider",
        title: "selection range",
        body: &[],
    },
    Required {
        provider: "semanticTokensProvider",
        title: "semantic",
        body: &[],
    },
    Required {
        provider: "signatureHelpProvider",
        title: "signature help",
        body: &[],
    },
    Required {
        provider: "workspaceSymbolProvider",
        title: "workspace symbol",
        body: &[],
    },
];

/// The pages a capability must be documented on. client/README.md is
/// the marketplace listing, the page a prospective user reads before
/// installing anything; it had once fallen seven features behind while
/// the other pages stayed current.
const PAGES: [&str; 3] = ["README.md", "docs/FEATURES.md", "client/README.md"];

/// The requirements `page` does not meet, one line each.
fn unmet(name: &str, page: &str, required: &[Required]) -> Vec<String> {
    let found = sections(page);
    required
        .iter()
        .filter(|r| {
            !found.iter().any(|s| {
                s.title.contains(r.title)
                    && r.body
                        .iter()
                        .all(|b| s.title.contains(b) || s.body.contains(b))
            })
        })
        .map(|r| {
            format!(
                "{name}: no heading, table row or bullet titled {:?}{} documents {}",
                r.title,
                if r.body.is_empty() {
                    String::new()
                } else {
                    format!(" mentioning {:?}", r.body)
                },
                r.provider
            )
        })
        .collect()
}

#[test]
fn every_advertised_capability_is_documented() {
    let caps = advertised("providers");
    let providers = advertised_providers(&caps);
    assert!(
        providers.len() >= 12,
        "only {} providers in the initialize response: {providers:?}",
        providers.len()
    );
    let mapped: BTreeSet<String> = REQUIRED.iter().map(|r| r.provider.to_string()).collect();
    assert_eq!(
        providers, mapped,
        "the advertised capabilities and the documentation map disagree"
    );
    let missing: Vec<String> = PAGES
        .iter()
        .flat_map(|name| unmet(name, &read(name), REQUIRED))
        .collect();
    assert!(
        missing.is_empty(),
        "advertised but undocumented:\n  {}",
        missing.join("\n  ")
    );
}

/// Capabilities that are not top-level providers still ship, and
/// still have to be findable by a reader: rename's prepare step and
/// the semantic-token range request, each in the section of its
/// provider.
#[test]
fn nested_capabilities_are_documented() {
    let caps = advertised("nested");
    let mut required = Vec::new();
    if caps["renameProvider"]["prepareProvider"] == serde_json::json!(true) {
        required.push(Required {
            provider: "renameProvider.prepareProvider",
            title: "rename",
            body: &["preparerename"],
        });
    }
    if caps["semanticTokensProvider"]["range"] == serde_json::json!(true) {
        required.push(Required {
            provider: "semanticTokensProvider.range",
            title: "semantic",
            body: &["semantictokens/range"],
        });
    }
    assert_eq!(
        required.len(),
        2,
        "the server no longer advertises prepareRename or semanticTokens/range; retire their rows"
    );
    let missing: Vec<String> = ["README.md", "docs/FEATURES.md"]
        .iter()
        .flat_map(|name| unmet(name, &read(name), &required))
        .collect();
    assert!(
        missing.is_empty(),
        "shipped but undocumented:\n  {}",
        missing.join("\n  ")
    );
}

/// The section rule on pages that break it. A rule that cannot fail
/// proves nothing.
#[test]
fn a_word_outside_a_title_does_not_document_a_capability() {
    let one = &[Required {
        provider: "foldingRangeProvider",
        title: "fold",
        body: &[],
    }];
    // the word in prose, under another heading, in a plain bullet and in
    // a table row whose first cell is not bold: none is a section on it
    let prose = "## Editing\n\nBlocks fold.\n\n- fold a block\n| fold | x |\n";
    assert_eq!(unmet("p", prose, one).len(), 1, "{prose:?}");
    for page in [
        "#### Folding\n\nBlocks fold.\n",
        "| **Folding** | Route blocks fold. |\n",
        "- **Folding** — route blocks fold.\n",
    ] {
        assert_eq!(unmet("p", page, one), Vec::<String>::new(), "{page:?}");
    }
    // a body requirement is met only inside the titled section
    let ranged = &[Required {
        provider: "documentRangeFormattingProvider",
        title: "format",
        body: &["range formatting"],
    }];
    let elsewhere = "#### Formatting\n\nWhole files.\n\n#### Other\n\nrange formatting\n";
    assert_eq!(unmet("p", elsewhere, ranged).len(), 1, "{elsewhere:?}");
    let bullet_end = "- **Formatting** — whole files.\nrange formatting\n";
    assert_eq!(unmet("p", bullet_end, ranged).len(), 1, "{bullet_end:?}");
    let inside = "- **Formatting** — whole files;\n  range formatting too.\n";
    assert_eq!(
        unmet("p", inside, ranged),
        Vec::<String>::new(),
        "{inside:?}"
    );
    // a bullet inside a heading's section does not end that section
    let after_bullet =
        "#### Formatting\n\n- **Note** — on save.\nWhole files, and range formatting.\n";
    assert_eq!(
        unmet("p", after_bullet, ranged),
        Vec::<String>::new(),
        "{after_bullet:?}"
    );
}

/// Every count a page states as `<N> modules`, `<N> documented
/// modules` or `<N> core functions`, as `(N, "modules" or "core
/// functions")`.
fn count_claims(text: &str) -> Vec<(usize, &'static str)> {
    // a count and its noun may sit on two lines of wrapped prose
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = Vec::new();
    for (phrase, what) in [
        (" documented modules", "modules"),
        (" modules", "modules"),
        (" core functions", "core functions"),
    ] {
        for (at, _) in text.match_indices(phrase) {
            let digits: String = text[..at]
                .chars()
                .rev()
                .take_while(char::is_ascii_digit)
                .collect::<Vec<char>>()
                .into_iter()
                .rev()
                .collect();
            if let Ok(n) = digits.parse() {
                out.push((n, what));
            }
        }
    }
    out
}

/// The module and core-function counts the pages state are the ones
/// the built-in catalogue holds, which the server also prints when it
/// starts ("opensips-lsp ready (N documented modules, M core
/// functions ...)"). The changelog is history and is not checked.
#[test]
fn every_stated_count_matches_the_built_in_catalogue() {
    let modules = opensips_lsp::catalog::builtin_modules().modules.len();
    let functions = opensips_lsp::catalog::builtin_core().core.functions.len();
    let pages: Vec<&str> = [
        "README.md",
        "client/README.md",
        "docs/ADMIN.md",
        "docs/EDITORS.md",
        "docs/FEATURES.md",
        "docs/GETTING_STARTED.md",
        "docs/ZED.md",
    ]
    .into_iter()
    .collect();
    let mut claims = 0;
    let mut wrong = Vec::new();
    for page in pages {
        for (n, what) in count_claims(&read(page)) {
            claims += 1;
            let truth = if what == "modules" {
                modules
            } else {
                functions
            };
            if n != truth {
                wrong.push(format!("{page}: {n} {what}, the catalogue holds {truth}"));
            }
        }
    }
    // POSITIVE CONTROL: the pages do state both counts today, so a scan
    // that found none has stopped reading them.
    assert!(claims >= 6, "only {claims} count claim(s) found");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn count_claims_are_read_from_prose() {
    assert_eq!(
        count_claims("all 193\n  documented modules, 68 core functions and 3 modules"),
        vec![(193, "modules"), (3, "modules"), (68, "core functions")],
        "each count is read once: ' modules' after 'documented' has no number before it"
    );
    assert_eq!(
        count_claims("many modules"),
        Vec::<(usize, &str)>::new(),
        "no number, no claim"
    );
}

/// Live reconfiguration ships, and a reader has to be able to find it.
#[test]
fn live_reconfiguration_is_documented() {
    let src = read("src/server.rs");
    assert!(
        src.contains("async fn did_change_configuration"),
        "the server no longer handles didChangeConfiguration; retire this gate"
    );
    let required = &[Required {
        provider: "workspace/didChangeConfiguration",
        title: "live settings",
        body: &[],
    }];
    let missing: Vec<String> = PAGES
        .iter()
        .flat_map(|name| unmet(name, &read(name), required))
        .collect();
    assert!(
        missing.is_empty(),
        "shipped but undocumented:\n  {}",
        missing.join("\n  ")
    );
}

/// Everything the server reads has to appear in the settings page:
/// initialization options, `OPENSIPS_LSP_*` environment fallbacks,
/// and the VS Code settings the client contributes.
#[test]
fn every_setting_the_server_reads_is_documented() {
    let server = read("src/server.rs");
    let features = read("docs/FEATURES.md");

    // initialization options: `opts.get("name")`.  Whitespace is
    // stripped first because rustfmt wraps the call as
    // `opts\n.get("name")`, and a scan for the literal `opts.get("`
    // silently finds nothing there — a gate defeated by the formatter
    // CI itself enforces.
    let flat: String = server.chars().filter(|c| !c.is_whitespace()).collect();
    let mut opts: BTreeSet<String> = BTreeSet::new();
    for (i, _) in flat.match_indices("opts.get(\"") {
        if let Some(name) = flat[i + 10..].split('"').next() {
            opts.insert(name.to_string());
        }
    }
    // the client namespace key is a wrapper, not a setting
    opts.remove("opensipsLsp");

    // environment fallbacks read anywhere in the crate (test-only
    // hooks are not user-facing settings)
    let mut envs: BTreeSet<String> = BTreeSet::new();
    for entry in std::fs::read_dir(format!("{}/src", root())).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap();
        for (i, _) in text.match_indices("OPENSIPS_LSP_") {
            let name: String = text[i..]
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || *c == '_' || c.is_ascii_digit())
                .collect();
            if !name.contains("_TEST_") {
                envs.insert(name);
            }
        }
    }

    // VS Code settings contributed by the client
    let pkg: serde_json::Value = serde_json::from_str(&read("client/package.json")).unwrap();
    let vscode: BTreeSet<String> = pkg["contributes"]["configuration"]["properties"]
        .as_object()
        .expect("client contributes configuration properties")
        .keys()
        .cloned()
        .collect();

    assert!(
        !opts.is_empty() && !envs.is_empty() && !vscode.is_empty(),
        "each source scan must find settings, or the drift check proves nothing: \
         opts {opts:?}, envs {envs:?}, vscode {vscode:?}"
    );

    let mut missing = Vec::new();
    for o in &opts {
        if !features.contains(&format!("`{o}`")) {
            missing.push(format!("init option {o}"));
        }
    }
    for e in &envs {
        if !features.contains(e.as_str()) {
            missing.push(format!("environment variable {e}"));
        }
    }
    for v in &vscode {
        if !features.contains(&format!("`{v}`")) {
            missing.push(format!("VS Code setting {v}"));
        }
    }
    assert!(
        missing.is_empty(),
        "read by the server but absent from docs/FEATURES.md:\n  {}",
        missing.join("\n  ")
    );
}

/// A paragraph wedged between two rows ends the Markdown table.  The
/// rows below it become a second, header-less table — on GitHub and
/// on the Open VSX listing the first orphan is rendered as a header
/// row and the rest lose their column meaning.  A blank line before
/// the paragraph hides this from the eye, so the gate is: inside the
/// Settings section every table row belongs to ONE contiguous block.
#[test]
fn the_settings_table_renders_as_one_table() {
    let features = read("docs/FEATURES.md");
    let section: Vec<&str> = features
        .lines()
        .skip_while(|l| !l.starts_with("## Settings"))
        .take_while(|l| !l.starts_with("## Notes"))
        .collect();
    let header = section
        .iter()
        .position(|l| l.starts_with("| VS Code setting"))
        .expect("settings table header row");

    let contiguous = section[header..]
        .iter()
        .take_while(|l| l.starts_with('|'))
        .count();
    let total = section.iter().filter(|l| l.starts_with('|')).count();

    assert_eq!(
        contiguous,
        total,
        "the settings table is split: {} of its {total} rows sit below a non-table line, \
         so they render outside the table.  First stray line:\n  {:?}",
        total - contiguous,
        section[header + contiguous..]
            .iter()
            .find(|l| !l.trim().is_empty())
            .unwrap_or(&"")
    );
    assert!(total > 8, "settings table has only {total} rows");
}

/// Behaviour a user meets on a fresh install has to be on the pages a
/// fresh user reads.
///
/// The vendored core catalogue shipped in 0.17.0 and was described in
/// `docs/FEATURES.md` and the marketplace listing, while `README.md`
/// still presented `opensipsSrc` as the only way to get documentation
/// and the getting-started guide told people to go and set it.  The
/// capability gate above cannot see that: a built-in catalogue is not
/// an LSP capability, so nothing tied it to a page.
///
/// The claim is checked per PARAGRAPH, not per page or per line.  Per
/// page is too loose — `docs/GETTING_STARTED.md` already said "ships
/// with" about the server binary and would have passed while saying
/// nothing about documentation.  Per line is too tight, because the
/// prose is hard-wrapped and the words land on different lines.
#[test]
fn the_built_in_core_catalogue_is_documented_where_a_new_user_reads() {
    // derived from the source, so removing the fallback retires the
    // requirement instead of leaving a gate demanding a dead feature
    assert!(
        read("src/server.rs").contains("catalog::builtin_core()"),
        "the fallback is gone — retire this gate with it"
    );

    const MARKERS: &[&str] = &[
        "built-in",
        "built in",
        "ships with",
        "out of the box",
        "without configuring",
    ];
    let mut missing = Vec::new();
    for page in [
        "README.md",
        "docs/FEATURES.md",
        "docs/GETTING_STARTED.md",
        "client/README.md",
    ] {
        let text = read(page).to_lowercase();
        let claimed = text
            .split("\n\n")
            .any(|para| para.contains("core") && MARKERS.iter().any(|m| para.contains(m)));
        if !claimed {
            missing.push(page);
        }
    }
    assert!(
        missing.is_empty(),
        "no paragraph on these pages tells the reader the core language is \
         documented without configuring anything: {missing:?}"
    );
}

/// The text of the `### Caching` section of docs/ADMIN.md, up to the
/// next heading.
fn caching_section() -> String {
    let admin = read("docs/ADMIN.md");
    let section: Vec<&str> = admin
        .lines()
        .skip_while(|l| *l != "### Caching")
        .skip(1)
        .take_while(|l| !l.starts_with('#'))
        .collect();
    assert!(
        !section.is_empty(),
        "docs/ADMIN.md has no `### Caching` section"
    );
    section.join("\n")
}

/// Every input of the harvest cache's fingerprint, as docs/ADMIN.md
/// names it: each built from the constants `tree_fingerprint` reads,
/// so a file the fingerprint starts to stat is a file the page has to
/// name.
fn fingerprint_inputs() -> Vec<String> {
    use opensips_lsp::catalog::{
        ADMIN_DOC_SUFFIX, C_HEADER_EXT, C_SOURCE_EXT, CORE_FILES, LIB_DIR, MODULE_DOC_DIR,
        MODULE_README, MODULES_DIR,
    };
    let mut inputs = vec![
        format!("`{MODULES_DIR}/*/{MODULE_README}`"),
        format!("`{MODULES_DIR}/*/{MODULE_DOC_DIR}/*{ADMIN_DOC_SUFFIX}`"),
        format!("`*.{C_SOURCE_EXT}`"),
        format!("`*.{C_HEADER_EXT}`"),
        format!("`{LIB_DIR}/`"),
    ];
    inputs.extend(CORE_FILES.iter().map(|f| format!("`{f}`")));
    inputs
}

/// The Caching section says which edits invalidate a cached harvest.
/// From 0.28.8 the fingerprint stats the grammar, the lexer, `route.c`
/// and the C sources too, while the section still named the module
/// documentation and the manual pages only: a reader who edited `cfg.y`
/// had no way to learn that the cache would notice.
#[test]
fn the_caching_section_names_every_fingerprint_input() {
    let section = caching_section();
    let missing: Vec<String> = fingerprint_inputs()
        .into_iter()
        .filter(|input| !section.contains(input.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "the harvest cache's fingerprint stats these, but the Caching section of \
         docs/ADMIN.md does not name them:\n  {}",
        missing.join("\n  ")
    );
}
