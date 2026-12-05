//! Regenerate the built-in core catalogue from a pinned source tree.
//!
//!     cargo run --example gen_core_catalog -- <tree> <version> > src/core_builtin.json
//!
//! The result is vendored so core-language completion works before the
//! user has configured anything. It holds names, details, notes and a
//! link to docs.opensips.org per entry, never the manual's text: see
//! `catalog::vendor_core`. A test asserts the vendored file still
//! equals `vendor_core` of the pinned tree, so it cannot drift.
#![deny(clippy::unwrap_used)]

use std::path::Path;

fn main() {
    let mut args = std::env::args().skip(1);
    let tree = args
        .next()
        .expect("usage: gen_core_catalog <tree> <version>");
    let version = args
        .next()
        .expect("usage: gen_core_catalog <tree> <version>");
    let out = opensips_lsp::catalog::vendor_core(Path::new(&tree), &version);
    println!(
        "{}",
        serde_json::to_string_pretty(&out).expect("a catalog of strings serializes to JSON")
    );
}
