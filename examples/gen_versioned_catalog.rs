//! Regenerate the built-in module catalogue from several pinned trees.
//!
//!     cargo run --example gen_versioned_catalog -- \
//!         3.5.9=/path/to/3.5.9 3.6.9=/path/to/3.6.9 4.0.2=/path/to/4.0.2 \
//!         > src/modules_builtin.json
//!
//! Releases must be given oldest first: the first becomes the base and
//! each later one becomes a delta against the release before it. The
//! trees need only to be checked out — nothing is built, because the
//! catalogue is harvested from source files alone. It holds names,
//! details, notes and a link to docs.opensips.org per entry, never the
//! documentation's text: see `catalog::vendor_versioned`.
//!
//! `scripts/proof-env.sh` provisions exactly these trees and exports
//! them as `OPENSIPS_LSP_TEST_TREES` in this same `<version>=<path>`
//! form, so the vendored file and the suite that checks it derive from
//! one list.
#![deny(clippy::unwrap_used)]

use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!(
            "usage: gen_versioned_catalog <version>=<tree> <version>=<tree> [...]  (oldest first)"
        );
        std::process::exit(2);
    }

    let mut trees: Vec<(String, PathBuf)> = Vec::with_capacity(args.len());
    for arg in &args {
        let Some((version, tree)) = arg.split_once('=') else {
            eprintln!("expected <version>=<tree>, got '{arg}'");
            std::process::exit(2);
        };
        trees.push((version.to_string(), PathBuf::from(tree)));
    }
    let out = match opensips_lsp::catalog::vendor_versioned(&trees) {
        Ok(out) => out,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    for version in out.versions() {
        let modules = out.at(version).unwrap_or_default();
        eprintln!(
            "{version}: {} modules, {} parameters",
            modules.len(),
            modules.iter().map(|m| m.params.len()).sum::<usize>()
        );
    }
    println!(
        "{}",
        serde_json::to_string(&out).expect("a catalog of strings serializes to JSON")
    );
}
