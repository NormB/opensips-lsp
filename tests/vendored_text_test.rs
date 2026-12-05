//! What the vendored catalogues may hold.
//!
//! `src/modules_builtin.json` and `src/core_builtin.json` ship inside the
//! binary. Each entry holds facts a configuration needs: its name, its
//! type or signature, a note this server writes when there is one, and
//! a link to the page on docs.opensips.org that documents it. The
//! description text stays upstream, and these tests fail if any of it
//! comes back: as a `doc` field, as any field this list does not name,
//! or as prose inside a field that should hold a type or a signature.
//!
//! The files are read as raw JSON rather than through the catalogue
//! types, so a field the types would ignore still fails here.

use regex::Regex;
use serde_json::Value;

const MODULES: &str = include_str!("../src/modules_builtin.json");
const CORE: &str = include_str!("../src/core_builtin.json");

/// The fields an entry may carry.
const ENTRY_FIELDS: &[&str] = &["name", "detail", "note", "link"];

/// The pages of the core manual an entry may link to, as
/// docs.opensips.org names them under a release.
const CORE_PAGES: &[&str] = &[
    "script-corefunctions/",
    "script-coreparameters/",
    "script-corevar/",
    "script-routes/",
    "script-statements/",
    "script-async/",
];

/// Which list an entry sits in, which decides what its detail may say.
#[derive(Debug, Clone, Copy, PartialEq)]
enum List {
    ModuleParams,
    ModuleFunctions,
    CoreFunctions,
    CoreParams,
    Pvars,
    Routes,
    Statements,
    SocketModifiers,
}

/// One vendored entry, with where it sits.
struct Entry<'a> {
    list: List,
    /// the module it belongs to; empty for a core entry
    module: String,
    fields: &'a serde_json::Map<String, Value>,
}

impl Entry<'_> {
    fn text(&self, key: &str) -> &str {
        self.fields.get(key).and_then(Value::as_str).unwrap_or("")
    }

    fn label(&self) -> String {
        format!("{:?} {}/{}", self.list, self.module, self.text("name"))
    }
}

fn parse(text: &str, what: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{what} must parse as JSON: {e}"))
}

fn as_entries<'a>(v: &'a Value, list: List, module: &str, out: &mut Vec<Entry<'a>>) {
    let items = v
        .as_array()
        .unwrap_or_else(|| panic!("{list:?} of {module} must be an array: {v}"));
    for it in items {
        let fields = it
            .as_object()
            .unwrap_or_else(|| panic!("an entry of {list:?} in {module} must be an object: {it}"));
        out.push(Entry {
            list,
            module: module.to_string(),
            fields,
        });
    }
}

/// A surface change in a delta: the whole list, or the entries it
/// adds or alters.
fn surface<'a>(v: &'a Value, list: List, module: &str, out: &mut Vec<Entry<'a>>) {
    if v.is_null() {
        return;
    }
    if let Some(whole) = v.get("Whole") {
        as_entries(whole, list, module, out);
    } else if let Some(upserted) = v.get("Edits").and_then(|e| e.get("upserted")) {
        as_entries(upserted, list, module, out);
    } else {
        panic!("a change of {module} is neither Whole nor Edits: {v}");
    }
}

fn module_entries<'a>(m: &'a Value, out: &mut Vec<Entry<'a>>) {
    let name = m["name"].as_str().expect("a module has a name");
    as_entries(&m["params"], List::ModuleParams, name, out);
    as_entries(&m["functions"], List::ModuleFunctions, name, out);
}

/// Every entry of the vendored module catalogue: the base release, and
/// every entry each delta adds or alters.
fn vendored_module_entries(root: &Value) -> Vec<Entry<'_>> {
    let mut out = Vec::new();
    for m in root["base"]["modules"].as_array().expect("base.modules") {
        module_entries(m, &mut out);
    }
    for d in root["deltas"].as_array().expect("deltas") {
        for m in d["modules_added"].as_array().expect("modules_added") {
            module_entries(m, &mut out);
        }
        for c in d["changes"].as_array().expect("changes") {
            let module = c["module"].as_str().expect("a change names its module");
            surface(&c["params"], List::ModuleParams, module, &mut out);
            surface(&c["functions"], List::ModuleFunctions, module, &mut out);
        }
    }
    out
}

fn vendored_core_entries(root: &Value) -> Vec<Entry<'_>> {
    let core = &root["core"];
    let mut out = Vec::new();
    for (key, list) in [
        ("functions", List::CoreFunctions),
        ("params", List::CoreParams),
        ("pvars", List::Pvars),
        ("routes", List::Routes),
        ("statements", List::Statements),
        ("socket_modifiers", List::SocketModifiers),
    ] {
        as_entries(&core[key], list, "", &mut out);
    }
    out
}

/// Every key, at any depth, with the path to it.
fn keys(v: &Value, path: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, child) in m {
                out.push(format!("{path}.{k}"));
                keys(child, &format!("{path}.{k}"), out);
            }
        }
        Value::Array(a) => {
            for child in a {
                keys(child, &format!("{path}[]"), out);
            }
        }
        _ => {}
    }
}

/// Three plain words in a row: prose, which no type, signature or
/// syntax line is.
fn prose() -> Regex {
    Regex::new(r"(?:^|[^A-Za-z0-9_$.])[A-Za-z]+\s+[A-Za-z]+\s+[A-Za-z]+(?:$|[^A-Za-z0-9_(])")
        .expect("a literal pattern compiles")
}

/// The notes this server writes. Anything else in a note is text from
/// somewhere else.
fn notes() -> Vec<Regex> {
    [
        r"^Exported by `[a-z0-9_.]+`; not documented in the module README\.$",
        r"^Alias of `[A-Za-z0-9_]+`: the C sources export both names with the same handler\.$",
        r"^The grammar accepts `[A-Za-z0-9_-]+`\. No manual page describes it\.$",
        r"^The grammar accepts `[A-Za-z0-9_]+` on a `socket` line\. The manual does not describe it\.$",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("a literal pattern compiles"))
    .collect()
}

/// What an entry's detail may say, by the list it sits in.
fn detail_problem(e: &Entry, prose: &Regex) -> Option<String> {
    let d = e.text("detail");
    let exactly = |allowed: &[&str]| -> Option<String> {
        (!allowed.contains(&d))
            .then(|| format!("{}: detail {d:?} is none of {allowed:?}", e.label()))
    };
    let matching = |pattern: &str| -> Option<String> {
        let re = Regex::new(pattern).expect("a literal pattern compiles");
        (!re.is_match(d)).then(|| format!("{}: detail {d:?} does not match {pattern}", e.label()))
    };
    let no_prose = || -> Option<String> {
        prose
            .is_match(d)
            .then(|| format!("{}: detail {d:?} reads as prose", e.label()))
    };
    match e.list {
        List::ModuleParams => {
            if d.len() > 40 {
                return Some(format!("{}: a type of {} bytes: {d:?}", e.label(), d.len()));
            }
            no_prose()
        }
        List::ModuleFunctions => {
            matching(r"^[A-Za-z_][A-Za-z0-9_]*").or_else(no_prose)
        }
        List::CoreFunctions => matching(
            r"^(?:[A-Za-z_][A-Za-z0-9_]*\(.*\)|core function — `[A-Za-z_][A-Za-z0-9_]*\(\.\.\.\)`|core function — the manual spells it `[A-Za-z_][A-Za-z0-9_]*`)$",
        )
        .or_else(|| no_prose_unless_ours(d, e, prose)),
        List::CoreParams => matching(
            r"^core parameter(?: — the manual spells it `[A-Za-z_][A-Za-z0-9_-]*`)?$",
        ),
        List::Routes => exactly(&["route type"]),
        List::Statements => {
            matching(r"^control statement(?: — documented under `[a-z]+`)?$")
        }
        List::SocketModifiers => {
            matching(r"^socket modifier(?: — `[a-z_]+(?: [A-Za-z\[\]:]+)?`)?$")
        }
        List::Pvars => matching(r"^(?:pseudo-variable|\$.*)$").or_else(no_prose),
    }
}

/// A core function's detail is a signature, or one of the two lines
/// this server writes; only a signature is checked for prose.
fn no_prose_unless_ours(d: &str, e: &Entry, prose: &Regex) -> Option<String> {
    (!d.starts_with("core function — ") && prose.is_match(d))
        .then(|| format!("{}: detail {d:?} reads as prose", e.label()))
}

/// A module's page under a release, as docs.opensips.org names it: the
/// module name with what a URL path segment drops removed (`rtp.io`
/// is `rtpio`).
fn module_page(module: &str) -> String {
    module
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// What an entry's link may say.
fn link_problem(e: &Entry) -> Option<String> {
    let link = e.text("link");
    let noted = !e.text("note").is_empty();
    let anchor = Regex::new(r"^[A-Za-z0-9_.-]+$").expect("a literal pattern compiles");
    match e.list {
        List::ModuleParams | List::ModuleFunctions => {
            let page = format!("modules/{}/", module_page(&e.module));
            let Some(rest) = link.strip_prefix(&page) else {
                return Some(format!("{}: link {link:?} is not under {page}", e.label()));
            };
            if rest.is_empty() {
                // only an entry no section documents links to the
                // page alone, and it says why
                return (!noted).then(|| {
                    format!(
                        "{}: links to its module's page without an anchor and carries no note",
                        e.label()
                    )
                });
            }
            let prefix = if e.list == List::ModuleParams {
                "#param_"
            } else {
                "#func_"
            };
            match rest.strip_prefix(prefix) {
                Some(a) if anchor.is_match(a) && !a.contains('.') => None,
                _ => Some(format!(
                    "{}: anchor {rest:?} is not {prefix}<name>",
                    e.label()
                )),
            }
        }
        _ => {
            if link.is_empty() {
                return (!noted).then(|| format!("{}: no link and no note", e.label()));
            }
            let Some(page) = CORE_PAGES.iter().find(|p| link.starts_with(**p)) else {
                return Some(format!(
                    "{}: link {link:?} names no core manual page",
                    e.label()
                ));
            };
            match link[page.len()..].strip_prefix('#') {
                Some(a) if anchor.is_match(a) => None,
                _ => Some(format!("{}: link {link:?} has no anchor", e.label())),
            }
        }
    }
}

#[test]
fn no_vendored_entry_carries_a_doc_field_or_any_field_not_listed() {
    let modules = parse(MODULES, "src/modules_builtin.json");
    let core = parse(CORE, "src/core_builtin.json");

    let mut all_keys = Vec::new();
    keys(&modules, "modules", &mut all_keys);
    keys(&core, "core", &mut all_keys);
    let docs: Vec<&String> = all_keys.iter().filter(|k| k.ends_with(".doc")).collect();
    assert!(
        docs.is_empty(),
        "{} vendored entries carry a doc field, the first at {}",
        docs.len(),
        docs.first().map_or("", |k| k.as_str())
    );

    let mut entries = vendored_module_entries(&modules);
    entries.extend(vendored_core_entries(&core));
    // POSITIVE CONTROL: the walk reached the entries.
    assert!(
        entries.len() > 2500,
        "only {} entries walked",
        entries.len()
    );
    let extra: Vec<String> = entries
        .iter()
        .flat_map(|e| {
            e.fields
                .keys()
                .filter(|k| !ENTRY_FIELDS.contains(&k.as_str()))
                .map(move |k| format!("{}: {k}", e.label()))
        })
        .collect();
    assert!(
        extra.is_empty(),
        "{} entries carry a field outside {ENTRY_FIELDS:?}, the first {:?}",
        extra.len(),
        extra.first()
    );
}

#[test]
fn every_vendored_detail_is_a_type_a_signature_or_a_line_this_server_writes() {
    let modules = parse(MODULES, "src/modules_builtin.json");
    let core = parse(CORE, "src/core_builtin.json");
    let mut entries = vendored_module_entries(&modules);
    entries.extend(vendored_core_entries(&core));
    let prose = prose();
    let bad: Vec<String> = entries
        .iter()
        .filter_map(|e| detail_problem(e, &prose))
        .collect();
    assert!(
        bad.is_empty(),
        "{} vendored details are not what their list allows: {:?}",
        bad.len(),
        bad.iter().take(10).collect::<Vec<_>>()
    );
}

/// A signature ends where its argument list does. Text a heading puts
/// after it — `call_transfer(leg, destination) or`, `add_rcv_param([flag]),`
/// — is the heading's, and a signature help popup showing it reads as
/// broken.
#[test]
fn no_vendored_function_detail_ends_in_text_after_its_signature() {
    let modules = parse(MODULES, "src/modules_builtin.json");
    let core = parse(CORE, "src/core_builtin.json");
    let mut entries = vendored_module_entries(&modules);
    entries.extend(vendored_core_entries(&core));
    let dangling = Regex::new(r"(?:\s(?:or|and)|[,;])\s*$").expect("a literal pattern compiles");
    // a stray `)` past the argument list leaves the parentheses unbalanced
    let unbalanced = |d: &str| d.matches('(').count() != d.matches(')').count();
    let mut checked = 0usize;
    let bad: Vec<String> = entries
        .iter()
        .filter(|e| matches!(e.list, List::ModuleFunctions | List::CoreFunctions))
        .inspect(|_| checked += 1)
        .filter(|e| dangling.is_match(e.text("detail")) || unbalanced(e.text("detail")))
        .map(|e| format!("{}: {:?}", e.label(), e.text("detail")))
        .collect();
    // POSITIVE CONTROL: the functions were reached.
    assert!(checked > 500, "only {checked} function details checked");
    assert!(
        bad.is_empty(),
        "{} function details carry text after their signature: {bad:?}",
        bad.len()
    );
}

#[test]
fn every_vendored_note_is_one_this_server_writes() {
    let modules = parse(MODULES, "src/modules_builtin.json");
    let core = parse(CORE, "src/core_builtin.json");
    let mut entries = vendored_module_entries(&modules);
    entries.extend(vendored_core_entries(&core));
    let notes = notes();
    let mut noted = 0usize;
    let mut bad = Vec::new();
    for e in &entries {
        let note = e.text("note");
        if note.is_empty() {
            continue;
        }
        noted += 1;
        if !notes.iter().any(|re| re.is_match(note)) {
            bad.push(format!("{}: {note:?}", e.label()));
        }
    }
    // POSITIVE CONTROL: the undocumented parameters and the aliases
    // carry notes, so some must be there to check.
    assert!(noted > 50, "only {noted} notes found");
    assert!(
        bad.is_empty(),
        "{} notes are not ones this server writes: {:?}",
        bad.len(),
        bad.iter().take(10).collect::<Vec<_>>()
    );
}

#[test]
fn every_vendored_entry_links_to_the_page_that_documents_it() {
    let modules = parse(MODULES, "src/modules_builtin.json");
    let core = parse(CORE, "src/core_builtin.json");
    let mut entries = vendored_module_entries(&modules);
    entries.extend(vendored_core_entries(&core));
    let bad: Vec<String> = entries.iter().filter_map(link_problem).collect();
    assert!(
        bad.is_empty(),
        "{} vendored entries link nowhere useful: {:?}",
        bad.len(),
        bad.iter().take(10).collect::<Vec<_>>()
    );
}

/// The prose rule must tell a description from a type or a signature,
/// or the detail test above proves nothing.
#[test]
fn the_prose_rule_tells_a_description_from_a_signature() {
    let prose = prose();
    for description in [
        "URL of the diameter client",
        "URI in SIP Request's P-Asserted-Identity header",
        "Time, in milliseconds, after which a function call times out",
    ] {
        assert!(
            prose.is_match(description),
            "{description:?} must read as prose"
        );
    }
    for fact in [
        "string",
        "integer, deprecated",
        "CSV string",
        "record_route() and record_route(string)",
        "call_transfer(leg, transfer_callid, transfer_leg[, destination]) or",
        "$avp(name) or $(avp(name)[N])",
        "dm_send_request(app_id, cmd_code, avps_json, [rpl_avps_pv])",
    ] {
        assert!(!prose.is_match(fact), "{fact:?} must not read as prose");
    }
}
