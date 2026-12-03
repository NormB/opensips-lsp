//! The ignore entries osv-scanner reads.
//!
//! `scripts/gate.sh npm-audit` runs osv-scanner over every tracked
//! JavaScript lockfile, in CI's npm-audit job and before every push. An
//! `[[IgnoredVulns]]` entry in the `osv-scanner.toml` beside a lockfile
//! filters one advisory out of that scan. osv-scanner stops applying an
//! entry once its `effectiveUntil` date has passed, and the gate refuses
//! an entry that matches nothing; `scripts/test-hooks.sh` shows both.
//!
//! This test refuses what osv-scanner accepts:
//!
//! * an entry with no end date, which osv-scanner applies forever;
//! * an entry with no reason, which leaves nothing to read again when the
//!   date passes;
//! * any table but `[[IgnoredVulns]]`: a `[[PackageOverrides]]` entry
//!   can drop a whole package from the scan.
//!
//! The gate itself refuses an `osv-scanner.toml` beside no tracked
//! lockfile, which osv-scanner would never read.
//!
//! The rule is a function of the file's text, so the tests drive it with
//! entries that break it as well as with the repository's files.

use std::path::Path;

/// The keys osv-scanner reads as an entry's end date. `ignoreUntil` is
/// the older name, which osv-scanner 2.7 still reads and warns about.
const UNTIL_KEYS: [&str; 2] = ["effectiveUntil", "ignoreUntil"];

/// What is wrong with the text of one `osv-scanner.toml`, one line per
/// problem. Empty when every entry names an advisory, gives a reason and
/// an end date, and the file holds nothing else.
fn config_problems(text: &str) -> Vec<String> {
    let table: toml::Table = match text.parse() {
        Ok(table) => table,
        Err(e) => return vec![format!("not TOML: {e}")],
    };
    let mut problems = Vec::new();
    for (key, value) in &table {
        let entries = match (key.as_str(), value.as_array()) {
            ("IgnoredVulns", Some(entries)) => entries,
            _ => {
                problems.push(format!(
                    "{key} is not read by this test; widen it before using {key}"
                ));
                continue;
            }
        };
        for entry in entries {
            let text = |field: &str| {
                entry
                    .get(field)
                    .and_then(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            };
            let Some(id) = text("id") else {
                problems.push("an entry names no advisory".to_string());
                continue;
            };
            match UNTIL_KEYS.iter().find_map(|k| entry.get(*k)) {
                None => problems.push(format!("{id} has no effectiveUntil")),
                Some(toml::Value::Datetime(d)) if d.date.is_some() => {}
                Some(_) => problems.push(format!("{id}: effectiveUntil is not a date")),
            }
            if text("reason").is_none() {
                problems.push(format!("{id} gives no reason"));
            }
        }
    }
    problems
}

/// The repository's tracked files.
fn tracked(root: &Path) -> Vec<String> {
    let out = std::process::Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root)
        .output()
        .expect("git ls-files runs");
    assert!(out.status.success(), "git ls-files failed");
    String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// The file name part of a repository path.
fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[test]
fn every_tracked_osv_scanner_config_is_justified() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut problems = Vec::new();
    for config in tracked(root)
        .iter()
        .filter(|f| name_of(f) == "osv-scanner.toml")
    {
        let text = std::fs::read_to_string(root.join(config))
            .unwrap_or_else(|e| panic!("{config} is readable: {e}"));
        problems.extend(
            config_problems(&text)
                .into_iter()
                .map(|p| format!("{config}: {p}")),
        );
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn an_entry_with_an_id_a_reason_and_an_end_date_passes() {
    for text in [
        "[[IgnoredVulns]]\nid = \"GHSA-g3hv-75wg-m249\"\neffectiveUntil = 2027-02-01\nreason = \"why\"\n",
        "# a note\n[[IgnoredVulns]]\nid = \"GHSA-a\"\nignoreUntil = 2027-02-01T00:00:00Z\nreason = \"\"\"\nwhy,\nat length\n\"\"\"\n",
        "",
    ] {
        assert_eq!(config_problems(text), Vec::<String>::new(), "{text:?}");
    }
}

#[test]
fn an_entry_without_an_end_date_is_refused() {
    let found = config_problems("[[IgnoredVulns]]\nid = \"GHSA-a\"\nreason = \"why\"\n");
    assert!(
        found.len() == 1 && found[0].contains("GHSA-a has no effectiveUntil"),
        "{found:?}"
    );
}

#[test]
fn an_end_date_that_is_not_a_date_is_refused() {
    for until in ["\"2027-02-01\"", "20270201", "true"] {
        let text = format!(
            "[[IgnoredVulns]]\nid = \"GHSA-a\"\neffectiveUntil = {until}\nreason = \"why\"\n"
        );
        let found = config_problems(&text);
        assert!(
            found.len() == 1 && found[0].contains("GHSA-a: effectiveUntil is not a date"),
            "{until}: {found:?}"
        );
    }
}

#[test]
fn an_entry_without_a_reason_is_refused() {
    for reason in ["", "reason = \"\"\n", "reason = \"  \"\n", "reason = 1\n"] {
        let text =
            format!("[[IgnoredVulns]]\nid = \"GHSA-a\"\neffectiveUntil = 2027-02-01\n{reason}");
        let found = config_problems(&text);
        assert!(
            found.len() == 1 && found[0].contains("GHSA-a gives no reason"),
            "{reason:?}: {found:?}"
        );
    }
}

#[test]
fn an_entry_without_an_id_is_refused() {
    for id in ["", "id = \"\"\n", "id = 7\n"] {
        let text = format!("[[IgnoredVulns]]\n{id}effectiveUntil = 2027-02-01\nreason = \"why\"\n");
        let found = config_problems(&text);
        assert!(
            found.len() == 1 && found[0].contains("an entry names no advisory"),
            "{id:?}: {found:?}"
        );
    }
}

#[test]
fn every_entry_is_checked_not_only_the_first() {
    let text = "[[IgnoredVulns]]\nid = \"GHSA-a\"\neffectiveUntil = 2027-02-01\nreason = \"why\"\n\n\
                [[IgnoredVulns]]\nid = \"GHSA-b\"\n";
    let found = config_problems(text);
    assert_eq!(
        found,
        vec![
            "GHSA-b has no effectiveUntil".to_string(),
            "GHSA-b gives no reason".to_string()
        ],
        "the second entry's problems"
    );
}

#[test]
fn a_table_other_than_ignored_vulns_is_refused() {
    for text in [
        "[[PackageOverrides]]\nname = \"minimatch\"\necosystem = \"npm\"\nignore = true\n",
        "GoVersionOverride = \"1.22\"\n",
        "IgnoredVulns = 1\n",
    ] {
        let found = config_problems(text);
        assert!(
            found.len() == 1 && found[0].contains("not read by this test"),
            "{text:?}: {found:?}"
        );
    }
}

#[test]
fn text_that_is_not_toml_is_refused() {
    let found = config_problems("[[IgnoredVulns]\nid = \"GHSA-a\"\n");
    assert!(
        found.len() == 1 && found[0].starts_with("not TOML"),
        "{found:?}"
    );
}
