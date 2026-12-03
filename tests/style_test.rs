//! Style gate for the rules that rustfmt and clippy do not hold.
//!
//! The Google Rust Style Guide, which binds this repository together with
//! the Rust Style Guide and the Rust API Guidelines, asks for things that
//! clippy holds through the `[lints.clippy]` tables of `Cargo.toml` and
//! `fuzz/Cargo.toml`: no glob imports (`wildcard_imports`), a `SAFETY:`
//! comment on every `unsafe` block (`undocumented_unsafe_blocks`; the
//! server's package also forbids `unsafe_code`), and a message on every
//! assertion outside the tests (`missing_assert_message`). This test holds
//! the rest:
//!
//! 1. Every `assert!` and `debug_assert!` carries a context message, in
//!    the tests too: clippy's `missing_assert_message` skips `#[test]`
//!    functions and `#[cfg(test)]` modules.
//! 2. A function is called through its module (`analyze::calls(..)`), so
//!    no `use` imports a function this repository defines.
//! 3. Outside the tests a panic says why, so every crate root that is not
//!    a test denies `clippy::unwrap_used`: the library, the binary, the
//!    examples and the fuzz targets.
//! 4. No `panic::catch_unwind`: the guide prohibits it in first-party code.
//! 5. Never reach inside a poisoned lock: no `PoisonError::into_inner`,
//!    and no `.unwrap_or_else(|e| e.into_inner())` on a lock result.
//!
//! The checks read the syntax tree, so a rule named in a comment or a
//! string is not mistaken for code. Each rule is a pure function of a
//! source text, driven both by the fixtures below and by every Rust file
//! in the repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Expr, Macro, Token, UseTree};

/// Which of the rules a finding breaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Rule {
    /// An `assert!` or `debug_assert!` with no message.
    AssertWithoutMessage,
    /// A `use` that imports a function this repository defines.
    FunctionImport,
    /// A crate root outside the tests that does not deny `unwrap()`.
    UnwrapNotDenied,
    /// A path that names `catch_unwind`.
    CatchUnwind,
    /// Code that takes the value out of a poisoned lock.
    PoisonReached,
}

/// Whether a file is a crate root that must deny `clippy::unwrap_used`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnwrapRule {
    /// The library, the binary, an example or a fuzz target.
    MustDeny,
    /// A test, or a module that is not a crate root.
    NotApplicable,
}

/// The top-level functions this repository defines, as
/// `(module, function)`: those of `src/<module>.rs`, and of the tests'
/// shared `common` module.
type FnIndex = BTreeSet<(String, String)>;

/// One rule broken at one line.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Finding {
    line: usize,
    rule: Rule,
}

/// Every finding in `source`, in source order.
///
/// # Errors
///
/// Returns the parse error when `source` is not a Rust file.
fn check_source(
    source: &str,
    unwrap: UnwrapRule,
    fns: &FnIndex,
) -> Result<Vec<Finding>, syn::Error> {
    let file = syn::parse_file(source)?;
    let mut checker = Checker {
        fns,
        found: Vec::new(),
    };
    if unwrap == UnwrapRule::MustDeny && !denies_unwrap(&file) {
        checker.flag(1, Rule::UnwrapNotDenied);
    }
    checker.visit_file(&file);
    checker.found.sort_by_key(|f| (f.line, f.rule));
    checker.found.dedup();
    Ok(checker.found)
}

/// Walks one file's syntax tree and records each rule it breaks.
struct Checker<'a> {
    fns: &'a FnIndex,
    found: Vec<Finding>,
}

impl Checker<'_> {
    fn flag(&mut self, line: usize, rule: Rule) {
        self.found.push(Finding { line, rule });
    }

    /// Records each name in `tree` that imports `catch_unwind` or one of
    /// this repository's functions.
    fn check_use(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.check_use(&path.tree, prefix);
                prefix.pop();
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.check_use(item, prefix);
                }
            }
            UseTree::Glob(_) => {}
            UseTree::Name(name) => {
                if name.ident == "catch_unwind" {
                    self.flag(name.ident.span().start().line, Rule::CatchUnwind);
                }
                if self.names_function(prefix, &name.ident) {
                    self.flag(name.ident.span().start().line, Rule::FunctionImport);
                }
            }
            UseTree::Rename(rename) => {
                if rename.ident == "catch_unwind" {
                    self.flag(rename.ident.span().start().line, Rule::CatchUnwind);
                }
                if self.names_function(prefix, &rename.ident) {
                    self.flag(rename.ident.span().start().line, Rule::FunctionImport);
                }
            }
        }
    }

    /// Whether `prefix::ident` is a function this repository defines.
    fn names_function(&self, prefix: &[String], ident: &syn::Ident) -> bool {
        let module = match prefix {
            [krate, module] if krate == "opensips_lsp" || krate == "crate" => module,
            [module] if module == "common" => module,
            _ => return false,
        };
        self.fns.contains(&(module.clone(), ident.to_string()))
    }

    /// Records an `assert!` or `debug_assert!` with no message, then looks
    /// inside the macro's arguments for more.
    fn check_macro(&mut self, mac: &Macro) {
        let name = mac.path.segments.last().map(|s| s.ident.to_string());
        if matches!(name.as_deref(), Some("assert" | "debug_assert"))
            && !has_message(mac.tokens.clone())
        {
            self.flag(mac.path.span().start().line, Rule::AssertWithoutMessage);
        }
        // A macro's arguments are tokens to syn; read them as expressions
        // or as statements so that an assert inside another macro is seen.
        let parser = Punctuated::<Expr, Token![,]>::parse_terminated;
        if let Ok(args) = mac.parse_body_with(parser) {
            for arg in &args {
                self.visit_expr(arg);
            }
        } else if let Ok(stmts) = mac.parse_body_with(syn::Block::parse_within) {
            for stmt in &stmts {
                self.visit_stmt(stmt);
            }
        }
    }
}

/// Whether a crate root holds `#![deny(clippy::unwrap_used)]` (or
/// `forbid`).
fn denies_unwrap(file: &syn::File) -> bool {
    file.attrs.iter().any(|attr| {
        let level = attr.path().is_ident("deny") || attr.path().is_ident("forbid");
        let names_lint = attr.meta.require_list().is_ok_and(|list| {
            list.tokens
                .to_string()
                .replace(' ', "")
                .contains("clippy::unwrap_used")
        });
        matches!(attr.style, syn::AttrStyle::Inner(_)) && level && names_lint
    })
}

/// The top-level functions of `src/*.rs` and `tests/common/mod.rs`.
fn function_index(root: &Path) -> FnIndex {
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let src = root.join("src");
    let entries =
        fs::read_dir(&src).unwrap_or_else(|e| panic!("{} is not readable: {e}", src.display()));
    for entry in entries {
        let path = entry.expect("a directory entry is readable").path();
        let stem = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned);
        if let Some(stem) = stem.filter(|_| path.extension().is_some_and(|e| e == "rs")) {
            files.push((stem, path));
        }
    }
    files.push(("common".to_owned(), root.join("tests/common/mod.rs")));
    let mut index = FnIndex::new();
    for (module, path) in files {
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{} is not readable: {e}", path.display()));
        let file = syn::parse_file(&source)
            .unwrap_or_else(|e| panic!("{} does not parse: {e}", path.display()));
        for item in file.items {
            if let syn::Item::Fn(f) = item {
                index.insert((module.clone(), f.sig.ident.to_string()));
            }
        }
    }
    index
}

/// Whether an assertion's tokens hold anything after the condition.
fn has_message(tokens: TokenStream) -> bool {
    let mut after_comma = false;
    for token in tokens {
        match token {
            TokenTree::Punct(p) if p.as_char() == ',' && !after_comma => after_comma = true,
            _ if after_comma => return true,
            _ => {}
        }
    }
    false
}

impl<'ast> Visit<'ast> for Checker<'_> {
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        self.check_use(&node.tree, &mut Vec::new());
        syn::visit::visit_item_use(self, node);
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        if let Some(last) = node.segments.last().filter(|s| s.ident == "catch_unwind") {
            self.flag(last.ident.span().start().line, Rule::CatchUnwind);
        }
        let names: Vec<String> = node.segments.iter().map(|s| s.ident.to_string()).collect();
        if names
            .windows(2)
            .any(|w| w[0] == "PoisonError" && w[1] == "into_inner")
        {
            self.flag(node.span().start().line, Rule::PoisonReached);
        }
        syn::visit::visit_path(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if node.method == "unwrap_or_else"
            && let Some(Expr::Closure(closure)) = node.args.first()
            && let Expr::MethodCall(inner) = &*closure.body
            && inner.method == "into_inner"
        {
            self.flag(inner.method.span().start().line, Rule::PoisonReached);
        }
        syn::visit::visit_expr_method_call(self, node);
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        self.check_macro(node);
        syn::visit::visit_macro(self, node);
    }
}

/// The functions the fixtures may import: `analyze::calls` and
/// `common::wait_for`.
fn fixture_fns() -> FnIndex {
    [
        ("analyze", "calls"),
        ("analyze", "classify"),
        ("common", "wait_for"),
    ]
    .iter()
    .map(|(m, f)| ((*m).to_owned(), (*f).to_owned()))
    .collect()
}

/// The rules `source` breaks, as `(line, rule)` pairs.
fn findings(source: &str) -> Vec<(usize, Rule)> {
    findings_as(source, UnwrapRule::NotApplicable)
}

/// The rules `source` breaks as a file with the given unwrap rule.
fn findings_as(source: &str, unwrap: UnwrapRule) -> Vec<(usize, Rule)> {
    check_source(source, unwrap, &fixture_fns())
        .expect("each fixture is a Rust file")
        .into_iter()
        .map(|f| (f.line, f.rule))
        .collect()
}

#[test]
fn an_assert_without_a_message_is_found() {
    let source = "\
fn f() {
    assert!(true);
    debug_assert!(1 < 2,);
    std::assert!(matches!(Some(1), Some(_)));
}
";
    assert_eq!(
        findings(source),
        [
            (2, Rule::AssertWithoutMessage),
            (3, Rule::AssertWithoutMessage),
            (4, Rule::AssertWithoutMessage)
        ]
    );
}

#[test]
fn an_assert_with_a_message_is_not_found() {
    let source = "\
fn f(v: &[u8]) {
    assert!(v.is_empty(), \"{} bytes\", v.len());
    debug_assert!(f(&[1, 2]), \"a call with commas inside\");
    assert_eq!(1, 1);
}
";
    assert_eq!(findings(source), []);
}

#[test]
fn an_assert_inside_another_macro_is_found() {
    let source = "\
fn f() {
    let v = vec![{ assert!(true); 1 }];
    tokio::spawn(async { assert!(false) });
    my_macro! {
        let x = 1;
        assert!(x == 1);
    }
}
";
    assert_eq!(
        findings(source),
        [
            (2, Rule::AssertWithoutMessage),
            (3, Rule::AssertWithoutMessage),
            (6, Rule::AssertWithoutMessage)
        ]
    );
}

#[test]
fn a_rule_named_in_a_comment_or_string_is_not_code() {
    let source = "\
// use std::io::*; and unsafe { } and assert!(x)
const S: &str = \"assert!(x); use a::*; unsafe {}\";
";
    assert_eq!(findings(source), []);
}

#[test]
fn an_imported_function_is_found() {
    let source = "\
use opensips_lsp::analyze::calls;
use crate::analyze::{self, Class, classify};
use common::wait_for as wait;
";
    assert_eq!(
        findings(source),
        [
            (1, Rule::FunctionImport),
            (2, Rule::FunctionImport),
            (3, Rule::FunctionImport)
        ]
    );
}

#[test]
fn a_module_or_a_type_import_is_not_a_function_import() {
    // `calls` is a function of `analyze`, but not of `logic`, and a
    // path from another crate is not one of this repository's functions.
    let source = "\
use opensips_lsp::analyze;
use opensips_lsp::analyze::Class;
use opensips_lsp::logic::calls;
use common::Server;
use other::analyze::calls;
fn f() {
    analyze::calls(\"\");
}
";
    assert_eq!(findings(source), []);
}

#[test]
fn a_crate_root_outside_the_tests_must_deny_unwrap() {
    let bare = "//! A crate.\nfn main() {}\n";
    let warned = "#![warn(clippy::unwrap_used)]\nfn main() {}\n";
    let denied = "#![deny(missing_docs, clippy::unwrap_used)]\nfn main() {}\n";
    let forbidden = "#![forbid(clippy::unwrap_used)]\nfn main() {}\n";
    let must = UnwrapRule::MustDeny;
    assert_eq!(findings_as(bare, must), [(1, Rule::UnwrapNotDenied)]);
    assert_eq!(findings_as(warned, must), [(1, Rule::UnwrapNotDenied)]);
    assert_eq!(findings_as(denied, must), []);
    assert_eq!(findings_as(forbidden, must), []);
    assert_eq!(findings_as(bare, UnwrapRule::NotApplicable), []);
}

#[test]
fn catch_unwind_is_found_however_it_is_named() {
    let source = "\
use std::panic::catch_unwind;
fn f() {
    let _ = std::panic::catch_unwind(|| 1);
    let _ = panic::catch_unwind(|| 2);
}
";
    assert_eq!(
        findings(source),
        [
            (1, Rule::CatchUnwind),
            (3, Rule::CatchUnwind),
            (4, Rule::CatchUnwind)
        ]
    );
}

#[test]
fn reaching_into_a_poisoned_lock_is_found() {
    let source = "\
fn f(m: &std::sync::Mutex<u8>) {
    let a = m.lock().unwrap_or_else(|e| e.into_inner());
    let b = m.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
}
";
    assert_eq!(
        findings(source),
        [(2, Rule::PoisonReached), (3, Rule::PoisonReached)]
    );
}

#[test]
fn into_inner_elsewhere_is_not_a_poisoned_lock() {
    let source = "\
fn f(c: std::cell::Cell<u8>, m: &std::sync::Mutex<u8>) {
    let n = c.into_inner();
    let g = m.lock().expect(\"poisoned: a test panicked while holding it\");
    let v = r.unwrap_or_else(|e| e.len());
}
";
    assert_eq!(findings(source), []);
}

/// Every Rust file the repository tracks under the directories that hold
/// Rust code.
fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs: Vec<PathBuf> = ["src", "tests", "examples", "fuzz/fuzz_targets"]
        .iter()
        .map(|d| root.join(d))
        .collect();
    while let Some(dir) = dirs.pop() {
        let entries =
            fs::read_dir(&dir).unwrap_or_else(|e| panic!("{} is not readable: {e}", dir.display()));
        for entry in entries {
            let path = entry.expect("a directory entry is readable").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// Findings the tree still holds, by file and rule, while the judgment
/// changes that remove them land. The count must match exactly: a new
/// finding fails, and so does a fix that does not lower its entry here.
const PENDING: &[(&str, Rule, usize)] = &[];

/// Whether a file must deny `unwrap()`: it is a crate root, and not a test.
fn unwrap_rule(shown: &str) -> UnwrapRule {
    let root = shown == "src/lib.rs"
        || shown == "src/main.rs"
        || (shown.starts_with("examples/") && shown.matches('/').count() == 1)
        || shown.starts_with("fuzz/fuzz_targets/");
    if root {
        UnwrapRule::MustDeny
    } else {
        UnwrapRule::NotApplicable
    }
}

#[test]
fn every_rust_file_follows_the_rules_lints_cannot_see() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fns = function_index(root);
    assert!(
        fns.len() > 100,
        "only {} functions indexed; the index is not seeing src/",
        fns.len()
    );
    let files = rust_files(root);
    assert!(
        files.len() > 50,
        "only {} Rust files found; the walk is not seeing the tree",
        files.len()
    );
    let mut listed = Vec::new();
    let mut counts: BTreeMap<(String, Rule), usize> = BTreeMap::new();
    for path in &files {
        let source = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("{} is not readable: {e}", path.display()));
        let shown = path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string();
        let found = check_source(&source, unwrap_rule(&shown), &fns)
            .unwrap_or_else(|e| panic!("{shown} does not parse: {e}"));
        for f in found {
            listed.push(format!("{shown}:{} {:?}", f.line, f.rule));
            *counts.entry((shown.clone(), f.rule)).or_default() += 1;
        }
    }
    let allowed: BTreeMap<(String, Rule), usize> = PENDING
        .iter()
        .map(|(file, rule, n)| (((*file).to_owned(), *rule), *n))
        .collect();
    let keys: BTreeSet<&(String, Rule)> = counts.keys().chain(allowed.keys()).collect();
    let mut wrong = Vec::new();
    for key in keys {
        let found = counts.get(key).copied().unwrap_or(0);
        let pending = allowed.get(key).copied().unwrap_or(0);
        if found != pending {
            wrong.push(format!(
                "{} {:?}: {found} found, PENDING holds {pending}",
                key.0, key.1
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "the findings differ from PENDING:\n  {}\nall {} findings:\n  {}",
        wrong.join("\n  "),
        listed.len(),
        listed.join("\n  ")
    );
}
