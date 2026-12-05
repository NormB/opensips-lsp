//! Catalog cache: harvest results are cached per source tree and
//! invalidated when the tree changes.

mod common;

use opensips_lsp::catalog;

use opensips_lsp::catalog::{CoreDocs, Item, ModuleDoc};
use std::time::Duration;

fn mk_tree(tag: &str) -> common::Scratch {
    let root = common::Scratch::new(&format!("oslsp-cache-tree-{tag}"));
    std::fs::create_dir_all(root.join("modules").join("m")).unwrap();
    std::fs::create_dir_all(root.join("docs").join("manual")).unwrap();
    root
}

fn sample() -> (Vec<ModuleDoc>, CoreDocs) {
    (
        vec![ModuleDoc {
            name: "tm".into(),
            params: vec![Item {
                name: "fr_timeout".into(),
                detail: "integer".into(),
                doc: "d".into(),
                ..Default::default()
            }],
            functions: vec![],
        }],
        CoreDocs {
            functions: vec![Item {
                name: "cache_store".into(),
                detail: "sig".into(),
                doc: "d".into(),
                ..Default::default()
            }],
            params: vec![],
            pvars: vec![],
            statements: vec![],
            routes: vec![],
            socket_modifiers: vec![],
            log_levels: vec![],
        },
    )
}

#[test]
fn cache_roundtrips_and_invalidates_on_tree_change() {
    let tree = mk_tree("rt");
    let cache_scratch = common::Scratch::new("oslsp-cache");
    let cache = cache_scratch.path().to_path_buf();
    let (mods, core) = sample();

    // nothing cached yet
    assert!(
        catalog::load_cached(&tree, &cache).is_none(),
        "nothing was saved yet, so the cache must miss: {}",
        cache.display()
    );

    catalog::save_cache(&tree, &cache, &mods, &core).expect("save");
    let (m2, c2) = catalog::load_cached(&tree, &cache).expect("hit");
    assert_eq!(m2, mods);
    assert_eq!(c2.functions[0].name, "cache_store");

    // an EMPTY new module dir harvests nothing — still a valid cache
    std::fs::create_dir_all(tree.join("modules").join("new_mod")).unwrap();
    assert!(
        catalog::load_cached(&tree, &cache).is_some(),
        "an empty module dir changes nothing harvestable"
    );
    // a new module WITH docs => new fingerprint => miss
    std::fs::write(
        tree.join("modules").join("new_mod").join("README.md"),
        "### Exported Parameters\n\n#### x (string)\n\nDoc.\n",
    )
    .unwrap();
    assert!(
        catalog::load_cached(&tree, &cache).is_none(),
        "stale cache must miss after the tree changes"
    );
}

#[test]
fn corrupt_cache_is_a_miss_not_a_panic() {
    let tree = mk_tree("corrupt");
    let cache_scratch = common::Scratch::new("oslsp-cache-c");
    let cache = cache_scratch.path().to_path_buf();
    std::fs::create_dir_all(&cache).unwrap();
    let fp = catalog::tree_fingerprint(&tree);
    std::fs::write(cache.join(format!("{fp}.json")), b"{not json").unwrap();
    assert!(
        catalog::load_cached(&tree, &cache).is_none(),
        "a corrupt {fp}.json must read as a cache miss: {}",
        cache.display()
    );
}

#[test]
fn distinct_trees_have_distinct_fingerprints() {
    let a = mk_tree("a");
    let b = mk_tree("b");
    assert_ne!(catalog::tree_fingerprint(&a), catalog::tree_fingerprint(&b));
}

#[test]
fn cache_writes_are_atomic_and_leave_no_temp_files() {
    let tree = mk_tree("atomic");
    let cache_scratch = common::Scratch::new("oslsp-cache-a");
    let cache = cache_scratch.path().to_path_buf();
    let (mods, core) = sample();

    // hammer: concurrent writers and readers; a torn write would make
    // a reader parse a partial file (load must be Some(valid) or None,
    // and must never panic)
    let tree2 = tree.to_path_buf();
    let cache2 = cache.clone();
    let writer = std::thread::spawn(move || {
        for _ in 0..200 {
            catalog::save_cache(&tree2, &cache2, &mods, &core).unwrap();
        }
    });
    for _ in 0..200 {
        if let Some((m, _)) = catalog::load_cached(&tree, &cache) {
            assert_eq!(m[0].name, "tm");
        }
    }
    writer.join().unwrap();

    // after the dust settles: exactly the final artifact, no temp litter
    let leftovers: Vec<String> = std::fs::read_dir(&cache)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with(".json"))
        .collect();
    assert!(leftovers.is_empty(), "temp files leaked: {leftovers:?}");

    // a stray temp file from a crashed writer must be ignored by load
    std::fs::write(cache.join("deadbeef.json.tmp"), b"{torn").unwrap();
    assert!(
        catalog::load_cached(&tree, &cache).is_some(),
        "a stray deadbeef.json.tmp from a crashed writer must not hide the final artifact: {}",
        cache.display()
    );
}

#[test]
fn editing_a_harvested_files_content_invalidates_the_cache() {
    // directory mtimes do NOT change when an existing file is edited
    // in place — the fingerprint must track the harvested files
    // themselves
    let tree = mk_tree("edit");
    std::fs::write(
        tree.join("modules").join("m").join("README.md"),
        "### Exported Parameters\n\n#### p1 (string)\n\nOld doc.\n",
    )
    .unwrap();
    let cache_scratch = common::Scratch::new("oslsp-cache-e");
    let cache = cache_scratch.path().to_path_buf();
    let (mods, core) = sample();
    catalog::save_cache(&tree, &cache, &mods, &core).expect("save");
    assert!(catalog::load_cached(&tree, &cache).is_some(), "warm hit");

    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(
        tree.join("modules").join("m").join("README.md"),
        "### Exported Parameters\n\n#### p2 (string)\n\nNew doc.\n",
    )
    .unwrap();
    assert!(
        catalog::load_cached(&tree, &cache).is_none(),
        "in-place edit of a harvested file must miss"
    );

    // creating a previously-absent doc file invalidates too
    catalog::save_cache(&tree, &cache, &mods, &core).expect("resave");
    assert!(
        catalog::load_cached(&tree, &cache).is_some(),
        "a cache saved after the edit must hit before the doc file is created: {}",
        cache.display()
    );
    std::fs::create_dir_all(tree.join("modules").join("m").join("doc")).unwrap();
    std::fs::write(
        tree.join("modules")
            .join("m")
            .join("doc")
            .join("m_admin.xml"),
        "<chapter/>",
    )
    .unwrap();
    assert!(
        catalog::load_cached(&tree, &cache).is_none(),
        "a new harvested file must miss"
    );
}

/// Editing the routes page must invalidate the cache.
///
/// The fingerprint lists every file the harvest reads, and
/// `Script-Routes.md` was added to that harvest without being added
/// to the list. A cache written before an edit to it would keep being
/// served afterwards, so a corrected route description would never
/// reach the reader — and a cache written by a build that did not
/// harvest routes at all would serve none, silently.
#[test]
fn editing_the_routes_page_invalidates_the_cache() {
    let tree = mk_tree("routes");
    let page = tree.join("docs").join("manual").join("Script-Routes.md");
    std::fs::write(&page, "## startup_route\n\nBefore.\n").unwrap();
    let before = catalog::tree_fingerprint(&tree);

    // Same length, different content: size alone cannot see this, so
    // the manifest carries mtime — and mtime has a granularity, which
    // is why the sleep is here rather than being flaky without it.
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(&page, "## startup_route\n\nAfterX.\n").unwrap();
    let after = catalog::tree_fingerprint(&tree);

    assert_ne!(
        before, after,
        "an edit to Script-Routes.md must change the fingerprint"
    );
}

/// Whether a change to `rel` under a fresh tree changes its fingerprint.
/// The second write has another length, so the size in the manifest
/// differs whatever the clock's granularity.
fn edit_changes_fingerprint(tag: &str, rel: &str) -> bool {
    let tree = mk_tree(tag);
    let path = tree.join(rel);
    std::fs::create_dir_all(path.parent().expect("a file under the tree")).unwrap();
    std::fs::write(&path, "a").unwrap();
    let before = catalog::tree_fingerprint(&tree);
    std::fs::write(&path, "ab").unwrap();
    before != catalog::tree_fingerprint(&tree)
}

/// The harvest reads more than the manual pages: the grammar and lexer
/// (`cfg.y`, `cfg.lex`), the log-level switch (`route.c`), every
/// module's C sources and headers (parameter tables and function
/// aliases), and the macros under `lib/`. An edit to any of them, a
/// checkout of another release for one, must reach the reader, so each
/// must change the fingerprint.
#[test]
fn every_source_the_harvest_reads_is_fingerprinted() {
    let mut missed = Vec::new();
    for (i, rel) in [
        "cfg.y",
        "cfg.lex",
        "route.c",
        "modules/m/m.c",
        "modules/m/m.h",
        "modules/m/sub/part.c",
        "lib/reg.h",
        "docs/manual/Script-CoreParameters.md",
    ]
    .iter()
    .enumerate()
    {
        if !edit_changes_fingerprint(&format!("src-{i}"), rel) {
            missed.push(*rel);
        }
    }
    assert!(
        missed.is_empty(),
        "an edit to these left the fingerprint unchanged, so a stale cache would be served: {missed:?}"
    );
}

/// A file the harvest does not read does not invalidate the cache.
#[test]
fn an_unharvested_file_leaves_the_fingerprint_alone() {
    assert!(
        !edit_changes_fingerprint("unread", "modules/m/notes.txt"),
        "a file no harvest reads changed the fingerprint"
    );
}

/// Every file the core harvest reads is in the fingerprint.
/// `harvest_core` reads only through `catalog::CORE_FILES` (a debug
/// build refuses any other read, and the harvest tests run one), so a
/// page added to the harvest cannot be left out of the fingerprint.
#[test]
fn every_core_file_is_fingerprinted() {
    assert!(
        catalog::CORE_FILES.len() >= 9,
        "CORE_FILES lists {} files; the harvest reads six manual pages, the grammar, the lexer and route.c",
        catalog::CORE_FILES.len()
    );
    let missed: Vec<&str> = catalog::CORE_FILES
        .iter()
        .enumerate()
        .filter(|(i, rel)| !edit_changes_fingerprint(&format!("core-{i}"), rel))
        .map(|(_, rel)| *rel)
        .collect();
    assert!(missed.is_empty(), "not fingerprinted: {missed:?}");
}

/// The schema version is part of what the fingerprint hashes.
///
/// The routes field arrived with `#[serde(default)]`, so a cache
/// written before routes were harvested still deserializes — with an
/// empty route list. Bumping the schema is what turns that into a
/// miss, and it only works if the version is mixed into the hash.
#[test]
fn another_schema_version_gives_another_fingerprint() {
    let tree = mk_tree("schema");
    let now = catalog::CACHE_SCHEMA_VERSION;
    assert_eq!(
        catalog::tree_fingerprint(&tree),
        catalog::tree_fingerprint_at_schema(&tree, now),
        "tree_fingerprint is the fingerprint at the current schema"
    );
    assert_ne!(
        catalog::tree_fingerprint_at_schema(&tree, now),
        catalog::tree_fingerprint_at_schema(&tree, now - 1),
        "a cache from the previous schema must miss"
    );
}
