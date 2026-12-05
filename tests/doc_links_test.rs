//! Each catalogue entry links to the section of docs.opensips.org that
//! documents it, and the generators that write the vendored catalogues
//! keep the description text out of them.
//!
//! The anchors are the ids docs.opensips.org gives its sections, read
//! off the live pages of 3.5, 3.6 and 4.0 on 2026-12-05: a module
//! parameter is `param_` and the names of its heading joined by `_`
//! (`param_private_key_local_certificate_ca_certificates`,
//! `param_compat_mode_2_4`), a module function is `func_` and the
//! first function its heading names, the same on the docbook-built and
//! the README-built releases. A module's page drops what a path segment
//! cannot hold: `rtp.io` is `modules/rtpio/`.

mod common;
use opensips_lsp::catalog::{self, CoreDocs, Item, ModuleDoc};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn readme(module: &str, md: &str) -> ModuleDoc {
    catalog::parse_readme_md(module, md).expect("a fixture README parses")
}

fn link_of<'a>(items: &'a [Item], name: &str) -> &'a str {
    &items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("{name} must be harvested: {items:?}"))
        .link
}

#[test]
fn a_readme_parameter_links_to_its_heading_with_every_name_joined() {
    let m = readme(
        "osp",
        "### Exported Parameters\n\n\
         #### work_mode (integer)\n\nText.\n\n\
         #### private_key, local_certificate, ca_certificates (string)\n\nText.\n\n\
         #### sp1_uri, sp2_uri, ..., sp16_uri (string)\n\nText.\n\n\
         #### compat_mode_2.4 (int)\n\nText.\n",
    );
    assert_eq!(
        link_of(&m.params, "work_mode"),
        "modules/osp/#param_work_mode"
    );
    for name in ["private_key", "local_certificate", "ca_certificates"] {
        assert_eq!(
            link_of(&m.params, name),
            "modules/osp/#param_private_key_local_certificate_ca_certificates",
            "{name} shares its heading, so it shares the heading's anchor"
        );
    }
    assert_eq!(
        link_of(&m.params, "sp16_uri"),
        "modules/osp/#param_sp1_uri_sp2_uri_sp16_uri",
        "the elision is not part of the anchor"
    );
    assert_eq!(
        link_of(&m.params, "compat_mode_2.4"),
        "modules/osp/#param_compat_mode_2_4",
        "a dot in a name becomes `_` in the anchor"
    );
}

#[test]
fn a_readme_function_links_to_the_first_function_of_its_heading() {
    let m = readme(
        "uac",
        "### Exported Functions\n\n\
         #### uac_replace_from([display],uri) uac_replace_to([display],uri)\n\nText.\n\n\
         #### is_peer_verified\n\nText.\n\n\
         #### uac_auth([algorithms])\n\nText.\n",
    );
    assert_eq!(
        link_of(&m.functions, "uac_auth"),
        "modules/uac/#func_uac_auth"
    );
    assert_eq!(
        link_of(&m.functions, "uac_replace_to"),
        "modules/uac/#func_uac_replace_from"
    );
    assert_eq!(
        link_of(&m.functions, "is_peer_verified"),
        "modules/uac/#func_is_peer_verified"
    );
}

#[test]
fn a_module_page_drops_what_a_path_segment_cannot_hold() {
    let m = readme(
        "rtp.io",
        "### Exported Parameters\n\n#### rtpproxy_args (string)\n\nText.\n",
    );
    assert_eq!(
        link_of(&m.params, "rtpproxy_args"),
        "modules/rtpio/#param_rtpproxy_args"
    );
}

/// The docbook releases have ids of their own, and the site does not
/// use them: `rtpproxy_stream2xxx` is `func_rtpproxy_stream2uac` there,
/// and a section with no id at all still has an anchor.
#[test]
fn a_docbook_entry_links_by_its_title_not_by_its_section_id() {
    let xml = r#"<chapter>
  <section id="exported_parameters"><title>Exported Parameters</title>
    <section id="param_compat_mode_2.4"><title><varname>compat_mode_2.4</varname> (int)</title>
      <para>Text.</para></section>
  </section>
  <section id="exported_functions"><title>Exported Functions</title>
    <section id="rtpproxy_stream2xxx">
      <title><function>rtpproxy_stream2uac(prompt, count)</function>,
        <function>rtpproxy_stream2uas(prompt, count)</function></title>
      <para>Text.</para></section>
    <section><title><function>lua_exec(func, [param])</function></title>
      <para>Text.</para></section>
  </section>
</chapter>"#;
    let m = catalog::parse_admin_xml("rtpproxy", xml).expect("the fixture parses");
    assert_eq!(
        link_of(&m.params, "compat_mode_2.4"),
        "modules/rtpproxy/#param_compat_mode_2_4"
    );
    for name in ["rtpproxy_stream2uac", "rtpproxy_stream2uas"] {
        assert_eq!(
            link_of(&m.functions, name),
            "modules/rtpproxy/#func_rtpproxy_stream2uac"
        );
    }
    assert_eq!(
        link_of(&m.functions, "lua_exec"),
        "modules/rtpproxy/#func_lua_exec"
    );
}

/// The core manual's ids, read off the 4.0 pages: a function, a
/// setting and a route by name; a statement by its heading with spaces
/// as `-`; a named variable by the variable; a variable kind by its
/// section, with spaces as `_`.
#[test]
fn a_core_entry_links_to_its_section_of_the_manual() {
    let functions =
        catalog::parse_core_functions_md("## assert(statement, [description])\n\nText.\n")
            .expect("parses");
    assert_eq!(
        link_of(&functions, "assert"),
        "script-corefunctions/#assert"
    );

    let params = catalog::parse_core_params_md("### log_level\n\nText.\n\nDefault value is 2.\n")
        .expect("parses");
    assert_eq!(
        link_of(&params, "log_level"),
        "script-coreparameters/#log_level"
    );

    let routes = catalog::parse_core_routes_md("## failure_route\n\nText.\n").expect("parses");
    assert_eq!(
        link_of(&routes, "failure_route"),
        "script-routes/#failure_route"
    );

    let statements = catalog::parse_core_statements_md("## if\n\nText.\n\n## for each\n\nText.\n")
        .expect("parses");
    assert_eq!(link_of(&statements, "if"), "script-statements/#if");
    assert_eq!(link_of(&statements, "for"), "script-statements/#for-each");
    assert_eq!(
        link_of(&statements, "else"),
        "script-statements/#if",
        "a keyword explained under another links to that section"
    );

    let asyncs = catalog::parse_core_async_md(
        "## async() statement\n\nText.\n\n## launch() statement\n\nText.\n",
    )
    .expect("parses");
    assert_eq!(link_of(&asyncs, "async"), "script-async/#async-statement");
    assert_eq!(link_of(&asyncs, "launch"), "script-async/#launch-statement");

    let vars = catalog::parse_core_vars_md(
        "## Script variables\n\n**Naming**: `$var(name)`\n\nText.\n\n\
         ## Reference Variables\n\n\
         ### URI in SIP Request's P-Asserted-Identity header - $ai\n\nText.\n\n\
         ### Fields of a contact instance - $ct.fields(field)\n\nText.\n\n\
         ### Socket inbound - $socket_in / $socket_in(field)\n\nText.\n",
    )
    .expect("parses");
    assert_eq!(link_of(&vars, "$ai"), "script-corevar/#ai");
    assert_eq!(
        link_of(&vars, "$ct.fields(field)"),
        "script-corevar/#ct.fields"
    );
    assert_eq!(
        link_of(&vars, "$socket_in / $socket_in(field)"),
        "script-corevar/#socket_in"
    );
    assert_eq!(link_of(&vars, "$var"), "script-corevar/#script_variables");

    let modifiers = catalog::parse_socket_modifiers_md(
        "### socket\n\nText.\n\n* `anycast` - text.\n* `tag ID` - text.\n",
    );
    assert_eq!(link_of(&modifiers, "tag"), "script-coreparameters/#socket");
}

/// A named variable's heading is a description: it is not its detail.
#[test]
fn a_named_variable_has_a_kind_not_a_description_as_its_detail() {
    let vars = catalog::parse_core_vars_md(
        "### URI in SIP Request's P-Asserted-Identity header - $ai\n\nText.\n",
    )
    .expect("parses");
    let ai = vars
        .iter()
        .find(|v| v.name == "$ai")
        .expect("$ai harvested");
    assert_eq!(ai.detail, "pseudo-variable");
}

#[test]
fn a_link_becomes_a_url_under_its_release() {
    assert_eq!(
        catalog::manual_url("4.0.2", "modules/tm/#func_t_relay").as_deref(),
        Some("https://docs.opensips.org/manual/4-0/modules/tm/#func_t_relay")
    );
    assert_eq!(
        catalog::manual_url("3.5.9", "script-corevar/#ai").as_deref(),
        Some("https://docs.opensips.org/manual/3-5/script-corevar/#ai")
    );
    for not_a_release in ["", "4", "devel", "4.x.1"] {
        assert_eq!(
            catalog::manual_url(not_a_release, "modules/tm/"),
            None,
            "{not_a_release:?} names no release of the manual"
        );
    }
    assert_eq!(
        catalog::manual_url("4.0.2", ""),
        None,
        "an empty link is no link"
    );
}

/// What a built-in entry shows: the note this server writes when it
/// has one, and the link.
#[test]
fn a_built_in_entry_shows_its_note_and_its_link() {
    let mut modules = vec![ModuleDoc {
        name: "tm".into(),
        params: vec![Item {
            name: "undocumented".into(),
            note: "Exported by `tm`; not documented in the module README.".into(),
            link: "modules/tm/".into(),
            ..Default::default()
        }],
        functions: vec![Item {
            name: "t_relay".into(),
            detail: "t_relay([flags])".into(),
            link: "modules/tm/#func_t_relay".into(),
            ..Default::default()
        }],
    }];
    catalog::link_modules(&mut modules, "4.0.2");
    assert_eq!(
        modules[0].functions[0].doc,
        "[OpenSIPS 4.0 documentation](https://docs.opensips.org/manual/4-0/modules/tm/#func_t_relay)"
    );
    assert_eq!(
        modules[0].params[0].doc,
        "Exported by `tm`; not documented in the module README.\n\n\
         [OpenSIPS 4.0 documentation](https://docs.opensips.org/manual/4-0/modules/tm/)"
    );

    let mut core = CoreDocs {
        functions: vec![Item {
            name: "error".into(),
            detail: "core function — `error(...)`".into(),
            note: "The grammar accepts `error`. No manual page describes it.".into(),
            ..Default::default()
        }],
        pvars: vec![Item {
            name: "$ai".into(),
            detail: "pseudo-variable".into(),
            link: "script-corevar/#ai".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    catalog::link_core(&mut core, "4.0.2");
    assert_eq!(
        core.functions[0].doc,
        "The grammar accepts `error`. No manual page describes it."
    );
    assert_eq!(
        core.pvars[0].doc,
        "[OpenSIPS 4.0 documentation](https://docs.opensips.org/manual/4-0/script-corevar/#ai)"
    );
}

/// Write `files` (path, content) under `root`.
fn write_tree(root: &Path, files: &[(&str, &str)]) {
    for (rel, text) in files {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().expect("a fixture path has a parent"))
            .expect("the fixture directory is writable");
        fs::write(&p, text).expect("the fixture file is writable");
    }
}

/// The text every description in the fixtures carries.
const SENTINEL: &str = "Upstream description sentence";

fn fixture_tree(root: &Path, newer: bool) {
    let extra = if newer {
        format!("#### gamma(x)\n\n{SENTINEL} for a function added later.\n\n")
    } else {
        String::new()
    };
    write_tree(
        root,
        &[
            (
                "modules/alpha/README.md",
                &format!(
                    "### Exported Parameters\n\n#### beta (string)\n\n{SENTINEL} for beta{}.\n\n\
                     ### Exported Functions\n\n#### alpha_do(x, [y])\n\n{SENTINEL} for alpha_do.\n\n{extra}",
                    if newer { ", changed" } else { "" }
                ),
            ),
            (
                "modules/delta/doc/delta_admin.xml",
                &format!(
                    r#"<chapter>
  <section id="exported_parameters"><title>Exported Parameters</title>
    <section id="param_epsilon"><title><varname>epsilon</varname> (int)</title>
      <para>{SENTINEL} for epsilon.</para></section>
  </section>
  <section id="exported_functions"><title>Exported Functions</title>
    <section id="func_delta_do"><title><function>delta_do()</function></title>
      <para>{SENTINEL} for delta_do.</para></section>
  </section>
</chapter>"#
                ),
            ),
            (
                "docs/manual/Script-CoreFunctions.md",
                &format!("## drop()\n\n{SENTINEL} for drop.\n"),
            ),
            (
                "docs/manual/Script-CoreParameters.md",
                &format!(
                    "### log_level\n\n{SENTINEL} for log_level.\n\nDefault value is 2.\n\n\
                     ### socket\n\n{SENTINEL} for socket.\n\n* `anycast` - {SENTINEL} for anycast.\n"
                ),
            ),
            (
                "docs/manual/Script-CoreVar.md",
                &format!("### Request URI - $ru\n\n{SENTINEL} for ru.\n"),
            ),
            (
                "docs/manual/Script-Routes.md",
                &format!("## route\n\n{SENTINEL} for route.\n"),
            ),
            (
                "docs/manual/Script-Statements.md",
                &format!("## if\n\n{SENTINEL} for if.\n"),
            ),
        ],
    );
}

/// Every key at any depth ending in `.doc`.
fn doc_keys(v: &Value, path: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, child) in m {
                let p = format!("{path}.{k}");
                if k == "doc" {
                    out.push(p.clone());
                }
                doc_keys(child, &p, out);
            }
        }
        Value::Array(a) => a
            .iter()
            .for_each(|c| doc_keys(c, &format!("{path}[]"), out)),
        _ => {}
    }
}

/// What the generators write is what ships, so this is the gate on
/// the generators themselves: harvested text must not reach their
/// output, in the base release or in a delta.
#[test]
fn the_generators_write_no_description_text() {
    let older = common::Scratch::new("doc-links-older");
    let newer = common::Scratch::new("doc-links-newer");
    fixture_tree(&older, false);
    fixture_tree(&newer, true);

    // POSITIVE CONTROL: the harvest reads the descriptions, so their
    // absence below is the generators' doing.
    let harvested = catalog::harvest_tree(&newer);
    assert!(
        harvested
            .iter()
            .flat_map(|m| m.params.iter().chain(m.functions.iter()))
            .any(|i| i.doc.contains(SENTINEL)),
        "the fixture's descriptions must be harvested: {harvested:?}"
    );
    let harvested_core = catalog::harvest_core(&newer);
    assert!(
        harvested_core
            .params
            .iter()
            .any(|i| i.doc.contains(SENTINEL)),
        "the fixture's core descriptions must be harvested: {harvested_core:?}"
    );

    let trees: Vec<(String, PathBuf)> = vec![
        ("3.6.9".into(), older.to_path_buf()),
        ("4.0.2".into(), newer.to_path_buf()),
    ];
    let modules = catalog::vendor_versioned(&trees).expect("the fixture trees vendor");
    let core = catalog::vendor_core(&newer, "4.0.2");

    for (what, json) in [
        (
            "modules",
            serde_json::to_string(&modules).expect("the catalogue serializes"),
        ),
        (
            "core",
            serde_json::to_string(&core).expect("the catalogue serializes"),
        ),
    ] {
        assert!(
            !json.contains(SENTINEL),
            "the {what} generator wrote harvested text: {json}"
        );
        let mut docs = Vec::new();
        doc_keys(
            &serde_json::from_str(&json).expect("it parses back"),
            what,
            &mut docs,
        );
        assert!(
            docs.is_empty(),
            "the {what} generator wrote doc fields: {docs:?}"
        );
    }

    // and what it does write: names, details and links
    assert_eq!(modules.deltas.len(), 1, "one delta for the second release");
    let at = modules.at("4.0.2").expect("the newer release resolves");
    let alpha = at
        .iter()
        .find(|m| m.name == "alpha")
        .expect("alpha vendored");
    assert_eq!(link_of(&alpha.params, "beta"), "modules/alpha/#param_beta");
    assert_eq!(
        link_of(&alpha.functions, "gamma"),
        "modules/alpha/#func_gamma"
    );
    let delta = at
        .iter()
        .find(|m| m.name == "delta")
        .expect("delta vendored");
    assert_eq!(
        link_of(&delta.params, "epsilon"),
        "modules/delta/#param_epsilon"
    );
    let change = modules.deltas[0]
        .changes
        .iter()
        .find(|c| c.module == "alpha")
        .expect("alpha gained a function, so it changed");
    assert!(
        change.params.is_none(),
        "a description edit alone is no change once descriptions are not vendored: {change:?}"
    );
    assert_eq!(core.version, "4.0.2");
    assert_eq!(
        link_of(&core.core.params, "log_level"),
        "script-coreparameters/#log_level"
    );
}

/// A tree with no module documentation is refused, not vendored as an
/// empty release.
#[test]
fn the_module_generator_refuses_a_tree_with_no_modules() {
    let empty = common::Scratch::new("doc-links-empty");
    fs::create_dir_all(empty.join("modules")).expect("the fixture directory is writable");
    let err = catalog::vendor_versioned(&[("4.0.2".to_string(), empty.to_path_buf())])
        .expect_err("an empty tree must be refused");
    assert!(err.contains("no module documentation"), "{err}");
}
