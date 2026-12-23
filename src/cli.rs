//! `opensips-lsp check` — the analyzer (plus the real `opensips -C`
//! when a binary is configured) as a CLI for CI pipelines and git
//! hooks.  Exit codes: 0 clean (warnings allowed), 1 findings
//! (errors, or warnings under `--strict`), 2 usage/read failures.

use crate::catalog::CatalogOrigin;
use crate::diag::Severity;
use crate::logic::IncludeGraph;
use crate::{catalog, diag, logic};
use std::path::{Path, PathBuf};
use std::process::Command;

fn disk_loader(p: &Path) -> Option<String> {
    logic::read_config(p)
}

/// The include graph the given files sit in.
///
/// `check` is what a git hook and a CI job run, and it has to reach
/// the same conclusion the editor does about which file is part of
/// which — otherwise a configuration is green in one and red in the
/// other.  The server scans the workspace folders; here the workspace
/// is the directory holding the files that were named, so passing a
/// fragment alone still finds the root sitting beside it.  `files` are
/// absolute: a relative name has no directory above it to look in.
fn graph_for(files: &[PathBuf]) -> IncludeGraph {
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in files.iter().filter_map(|f| f.parent()) {
        if !roots.iter().any(|r| r == dir) {
            roots.push(dir.to_path_buf());
        }
    }
    let (mut configs, _) = logic::scan_configs(&roots, logic::MAX_CONFIG_FILES);
    // and the directories above, without recursing into them: the
    // root that includes `inc/routes.cfg` is almost always the config
    // sitting one level up, and a hook is often handed the fragment
    // alone because that is the file that changed
    for dir in &roots {
        let mut up = dir.parent();
        for _ in 0..3 {
            let Some(parent) = up else { break };
            for c in logic::configs_in_dir(parent) {
                if !configs.contains(&c) {
                    configs.push(c);
                }
            }
            up = parent.parent();
        }
    }
    let scanned: Vec<(PathBuf, String)> = configs
        .into_iter()
        .filter_map(|p| logic::read_config(&p).map(|t| (p, t)))
        .collect();
    IncludeGraph::build(&scanned)
}

/// Run the `check` subcommand over `args` (everything after `check`).
/// Prints findings as `file:line:col: severity: message` (1-based).
pub fn run_check(args: &[String]) -> i32 {
    let mut strict = false;
    let mut bin_flag: Option<String> = None;
    let mut files: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--strict" => strict = true,
            "--bin" => match it.next() {
                Some(b) => bin_flag = Some(b.clone()),
                None => {
                    eprintln!("--bin needs a path");
                    return 2;
                }
            },
            _ if a.starts_with("--") => {
                eprintln!("unknown flag {a}");
                return 2;
            }
            _ => files.push(a.clone()),
        }
    }
    if files.is_empty() {
        eprintln!("usage: opensips-lsp check [--strict] [--bin <opensips>] <file>...");
        return 2;
    }
    // No binary named: the analyzer alone. The checker runs in the
    // config's directory, so a relative path is resolved from here; a
    // bare name is left for the `PATH` lookup.
    let bin = bin_flag
        .or_else(|| std::env::var("OPENSIPS_LSP_BIN").ok())
        .filter(|b| !b.is_empty())
        .map(PathBuf::from)
        .map(|b| match std::path::absolute(&b) {
            Ok(abs) if b.components().count() > 1 => abs,
            _ => b,
        });

    // Every spelling of one file is one path, folded as the include
    // graph folds it. The names in the output stay as they were given.
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|f| {
            let abs = std::path::absolute(f).unwrap_or_else(|_| PathBuf::from(f));
            logic::lexically_normal(&abs)
        })
        .collect();
    let graph = graph_for(&paths);

    // The editor checks `modparam` against a catalogue; a CI job and a
    // git hook running `check` were not, so the same configuration was
    // green here and warned about in the editor. `OPENSIPS_LSP_SRC` is
    // the same fallback the server reads, so both resolve one source.
    let (modules, origin) = match std::env::var("OPENSIPS_LSP_SRC")
        .ok()
        .filter(|s| !s.trim().is_empty())
    {
        Some(src) => {
            let harvested = catalog::harvest_tree(Path::new(&src));
            if harvested.is_empty() {
                eprintln!(
                    "opensips-lsp: '{src}' yields no module documentation — \
                     falling back to the built-in catalogue"
                );
                (
                    catalog::builtin_modules().modules.clone(),
                    CatalogOrigin::BuiltIn(catalog::builtin_modules().version.clone()),
                )
            } else {
                (harvested, CatalogOrigin::ConfiguredTree)
            }
        }
        // no tree: the built-in catalogue, at the release the user
        // named if they named a supported one
        None => {
            let wanted = std::env::var("OPENSIPS_LSP_VERSION")
                .ok()
                .filter(|v| !v.trim().is_empty());
            let chosen = match &wanted {
                Some(v) => catalog::builtin_modules_at(v).unwrap_or_else(|| {
                    // silently using a different release would have
                    // the run report on something nobody asked about
                    eprintln!(
                        "opensips-lsp: no built-in catalogue for OpenSIPS {v} — \
                         supported: {}; using {}",
                        catalog::builtin_versioned().versions().join(", "),
                        catalog::builtin_versioned().newest()
                    );
                    catalog::builtin_modules().clone()
                }),
                None => catalog::builtin_modules().clone(),
            };
            let version = chosen.version.clone();
            (chosen.modules, CatalogOrigin::BuiltIn(version))
        }
    };
    // Findings go to stdout as `file:line:col: sev: msg` and are
    // parsed by other tools; a header among them would break that, so
    // what the run judged against goes to stderr.
    eprintln!(
        "opensips-lsp: modparam checks against {}",
        origin.describe()
    );

    let mut errors = 0usize;
    let mut warnings = 0usize;
    for (f, path) in files.iter().zip(&paths) {
        // the editor's and the include graph's reader, so the three
        // agree about what a file says
        let Some(text) = disk_loader(path) else {
            eprintln!(
                "{f}: cannot read (missing, not a regular file, or over {} bytes)",
                logic::MAX_CONFIG_BYTES
            );
            return 2;
        };
        let mut findings: Vec<(u32, u32, bool, String)> = Vec::new();
        // A file another config includes is a fragment, not a
        // program: analysed on its own it reports every route its
        // parent defines as undefined, and under `--strict` that
        // fails the build for a configuration that is correct.
        let root = graph.analysis_root(path);
        let (closure, truncated) = match root.as_ref().and_then(|r| disk_loader(r).map(|t| (r, t)))
        {
            Some((r, rt)) => {
                let (mut files, cut) = logic::include_closure_bounded(r, &rt, &disk_loader);
                match files.iter().position(|(p, _)| p == path) {
                    Some(i) => {
                        files[i].1 = text.clone();
                        let own = files.remove(i);
                        files.insert(0, own);
                        (files, cut)
                    }
                    // past the closure's bounds: its own context still
                    // counts, the root's is added to it
                    None => {
                        let (mut merged, own_cut) =
                            logic::include_closure_bounded(path, &text, &disk_loader);
                        for (p, t) in files {
                            if !merged.iter().any(|(q, _)| *q == p) {
                                merged.push((p, t));
                            }
                        }
                        (merged, cut || own_cut)
                    }
                }
            }
            None => logic::include_closure_bounded(path, &text, &disk_loader),
        };
        if truncated {
            let d = logic::closure_bound_diagnostic();
            findings.push((d.line, d.col_start, false, d.message));
        }
        // fast analyzer pass (warnings)
        for d in logic::analyzer_diagnostics_in_closure(&closure, path, &text) {
            findings.push((d.line, d.col_start, false, d.message));
        }
        // the same catalogue check the editor runs
        for d in logic::catalog_diagnostics(&modules, &origin, &text) {
            findings.push((d.line, d.col_start, false, d.message));
        }
        // the real parser, when configured
        if let Some(bin) = &bin {
            // the checker runs in the config's directory
            let out = Command::new(bin)
                .arg("-C")
                .arg("-f")
                .arg(path)
                .current_dir(path.parent().unwrap_or(Path::new("/")))
                .output();
            match out {
                Ok(out) => {
                    let rc = out.status.code().unwrap_or(-1);
                    let all = format!(
                        "{}{}",
                        String::from_utf8_lossy(&out.stdout),
                        String::from_utf8_lossy(&out.stderr)
                    );
                    for d in diag::parse_check_output(&all, rc) {
                        let is_err = d.severity == Severity::Error;
                        if logic::diag_matches_file(&d.file, path) {
                            findings.push((d.line, d.col_start, is_err, d.message));
                        } else {
                            let fd = logic::attribute_foreign_diag(
                                path, &text, &d.file, d.line, &d.message,
                            );
                            findings.push((fd.line, fd.col_start, is_err, fd.message));
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{f}: cannot run '{} -C': {e}", bin.display());
                    return 2;
                }
            }
        }
        findings.sort_by_key(|(l, c, _, _)| (*l, *c));
        for (line, col, is_err, msg) in findings {
            let sev = if is_err { "error" } else { "warning" };
            println!("{f}:{}:{}: {sev}: {msg}", line + 1, col + 1);
            if is_err {
                errors += 1;
            } else {
                warnings += 1;
            }
        }
    }
    if errors > 0 || (strict && warnings > 0) {
        1
    } else {
        0
    }
}
