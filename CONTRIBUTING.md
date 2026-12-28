# Contributing to opensips-lsp

## The one hard rule: TDD

Every behavior change lands test-first: write the failing test, watch
it fail, implement, watch it pass. PRs that add behavior without new
tests will be asked to add them. Parsing-adjacent code (cfg text,
module docs, `opensips -C` output) must also cover adversarial input:
empty, NUL bytes, backslashes, truncated constructs.

## Local workflow

Turn on the git hooks once per clone:

```sh
git config core.hooksPath .githooks
```

Without that setting `git commit` runs no check and says nothing, so
`tests/hooks_installed_test.rs` fails in a clone where the hooks are
off and prints the command above. CI is exempt: its jobs run the same
gates themselves.

They run `scripts/gate.sh`, the checks CI runs, before a commit and
before a push. The commit hook refuses a message or a staged line that
credits an AI tool, and then runs rustfmt, clippy on both packages
with warnings as errors, and every test. It runs them on the working
tree, so it also refuses a commit while anything is unstaged or
untracked. The push hook refuses a commit without a good signature,
or one whose author or committer is not you. It then runs rustdoc with
warnings as errors, the MSRV build, the client's compile and tests, and
`cargo audit --deny warnings` over `Cargo.lock` and `fuzz/Cargo.lock`.
That audit refuses a known vulnerability, an unmaintained crate and a
version yanked from crates.io; CI runs the same `scripts/gate.sh audit`.
A crate's maintainers can yank a version after it lands, so a push of
an unchanged tree can fail it: move off the version with `cargo update -p <crate>`.
Last, the push hook runs osv-scanner over every tracked JavaScript
lockfile, `client/package-lock.json` among them, and refuses a known
vulnerability; CI's hooks job runs the same
`scripts/gate.sh npm-audit`. An advisory published after a version
lands fails an unchanged tree the same way: move off the version in
`client/`.
`scripts/test-hooks.sh` tests the hooks themselves.

The gate runs one osv-scanner release, which `scripts/gate.sh
osv-scanner-pin` prints with the sha256 of the Linux x86-64 binary.
Download that release's binary for your platform from
<https://github.com/google/osv-scanner/releases>, check it against the
release's `osv-scanner_SHA256SUMS`, and put it on your `PATH` as
`osv-scanner`.

When no fixed version can be used and the project is not affected, an
`[[IgnoredVulns]]` entry in an `osv-scanner.toml` beside the lockfile
records that, and osv-scanner and the OpenSSF Scorecard honor it:

```toml
[[IgnoredVulns]]
id = "GHSA-xxxx-xxxx-xxxx"
effectiveUntil = 2027-03-01
reason = "Why the project is not affected, naming the versions read."
```

osv-scanner stops applying the entry on its `effectiveUntil` date.
`tests/osv_scanner_config_test.rs` refuses an entry without a date or
a reason, and the gate refuses an entry that matches nothing, so the
entry goes once the version is fixed.

The tests need the proof environment. Write it once where the gate
reads it:

```sh
scripts/proof-env.sh > "$(git rev-parse --git-common-dir)/env.sh"
```

```sh
scripts/gate.sh commit         # rustfmt check, clippy, the full suite
scripts/gate.sh push           # rustdoc, MSRV, client, both audits
scripts/gate.sh audit          # cargo audit of both lock files
scripts/gate.sh npm-audit      # osv-scanner over the JavaScript lockfiles
scripts/fmt.sh fix             # format with the pinned nightly
```

The real-tree harvest test is opt-in:
`OPENSIPS_LSP_TEST_TREE=/path/to/opensips cargo test`.

## Rust style

The Rust code follows the [Google Rust Style
Guide](https://google.github.io/styleguide/rustguide.html), which
builds on the [Rust Style Guide](https://doc.rust-lang.org/nightly/style-guide/)
and the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/).
Three checks hold it:

- `rustfmt.toml` sets the guide's rustfmt options. Three of them are
  unstable, so `scripts/fmt.sh` runs rustfmt from a nightly pinned by
  date; install it with `rustup toolchain install "$(scripts/fmt.sh
  toolchain)" --profile minimal --component rustfmt`. The crate builds on
  stable and uses no unstable feature.
- The `[lints]` tables in `Cargo.toml` and `fuzz/Cargo.toml` deny the
  lints the guide names, among them `wildcard_imports` (no glob
  import), `undocumented_unsafe_blocks` (a `// SAFETY:` comment on
  every `unsafe` block; the server's package forbids `unsafe_code`
  outright) and `missing_assert_message`.
- `tests/style_test.rs` reads every Rust file's syntax tree for what no
  lint sees: an `assert!` or `debug_assert!` with no message inside a
  `#[test]` function or a test module, which `missing_assert_message`
  skips, a `use` that imports one of this
  repository's functions instead of its module, and a crate root outside
  the tests (the library, the binary, an example, a fuzz target) that does
  not deny `clippy::unwrap_used`. Tests may unwrap; elsewhere a panic that
  is truly needed says why with `expect`.

## Fuzzing

Each target in `fuzz/fuzz_targets/` feeds random input, grown from its
seeds, to one thing the server reads from outside:

| Target | What it reads |
| --- | --- |
| `cfg` | any text as a cfg document: the scanner, the outline and folds, the formatter. Every position lies inside the document, no block ends before it starts, and formatting a formatted document changes nothing |
| `readme` | any text as a module `README.md`, as the harvester reads them; every item it gives has a name |
| `docbook` | any text as a module's DocBook admin guide; every item it gives has a name |
| `check_output` | any text as `opensips -C` output, with any exit status. No range is empty or reversed, no message is empty or passes the cap, and a failed check always reports something |

Fuzzing needs the nightly toolchain named in `fuzz/rust-toolchain.toml`
and [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) 0.13.2:

```sh
cargo install cargo-fuzz --version 0.13.2 --locked
scripts/fuzz.sh list                  # the targets
scripts/fuzz.sh run cfg 60            # run one target for 60 seconds
scripts/fuzz.sh plant cfg             # plant a panic, expect the target to find it
```

`scripts/fuzz.sh run` reads the seeds in `fuzz/seeds/<target>/` and, for
`cfg`, the cfg files in `tests/grammar/` and the grammar's tests. What
libFuzzer adds goes to `fuzz/corpus/<target>/`, a crash input to
`fuzz/artifacts/<target>/`; git ignores both. A crash is a defect: fix it
with a regression test written first.

`scripts/fuzz.sh plant` checks the targets themselves: for each line of
`fuzz/plants.txt` it puts `panic!("planted fault");` before one line of
the code a target reads, runs the target, and expects the crash at that
line. It then puts the file back and compares it with its copy, byte for
byte. CI runs every target for 60 seconds and then its plant;
ClusterFuzzLite (`.clusterfuzzlite/`) fuzzes pull requests, pushes to
`main` that change `src/` or `fuzz/`, and every target for an hour each
Monday.

## PRs

- Feature branches, one problem per PR, linear history (squash or
  rebase merges).
- `docs/ADMIN.md` documents every user-facing option and its
  structure is enforced by a test — update it when options change.
- The VS Code client (`client/`) compiles in CI with `tsc`; keep its
  settings in sync with the server's initialization options.
- Workflows name fixed runner images (`ubuntu-24.04`, `macos-26`,
  `windows-2025`), never a `-latest` label: GitHub moves those and
  retires old images on its own dates. `tests/runner_images_test.rs`
  holds the list.
- A pull request waits for `CI success` (`ci.yml`): four Linux jobs side by
  side. The branch must be up to date with `main`, so the tree that lands is
  the tree that was tested, and a merge starts no tests of its own.
- `ci-full.yml` runs the same every night, with the macOS build, and by hand.
  A night that fails, and is not started again, opens or updates the issue
  "Nightly CI full failed"; the next run on `main` that passes closes it. No
  release waits for a night.
- The cargo audit runs on a pull request only when it changes `Cargo.toml`, a
  `Cargo.lock`, `scripts/gate.sh` or `ci.yml`. The night always runs it, so
  an advisory published upstream is first seen there.
- GitHub cancels a job that no hosted runner takes, and the run ends as
  failed. `rerun-not-acquired.yml` re-runs the failed jobs of such a run,
  for up to six hours; a run in which any job failed on its own is left.

## Releases

1. Open the version pull request: title `vX.Y.Z: ...`, or a `release/`
   branch, in this repository. Beside CI, `release-build.yml` builds the
   release files from its head commit. Merge it when `CI success` and `Linux
   and Windows files` are green.
2. Push the tag `vX.Y.Z` on the merged commit at once; there is nothing to
   wait for. `release.yml` publishes the files the pull request built, after
   it compared the tree and the sha256 of each
   (`scripts/release-build.py`).
3. The macOS files follow into the same release, and onto Open VSX, when
   their build is green on that tree. The universal extension goes to Open
   VSX last, when every platform build is served there. When one of these is
   missing, the issue "The newest release is not complete (macOS files,
   universal extension)" opens and names the command.

When the pull request did not build or test the tagged tree (it came from a
fork, was merged too early, or failed), the tag's run does that by itself
first. It takes some minutes longer and needs nobody. Nothing a fork ran is
ever published. `gh workflow run release-build.yml -f what=files` (or
`macos`) tries a build without a release.

## Changelog entries

`client/CHANGELOG.md` ships inside the extension and is the marketplace
"Changes" tab. Its reader is deciding whether to upgrade and what to do
after, so every release section is an outline, and
`tests/changelog_outline_test.rs` refuses anything else:

```markdown
## [X.Y.Z] — YYYY-MM-DD

### Added

- **Lead: what changed, in the user's terms.**
  - Effect: what the user sees or can now do.
  - Do: what the user must do, with the command or setting.
  - Limit: one limit or caveat.
  - Docs: [page title](link to the page or heading that holds the detail).
```

- Entries sit under `### Added`, `### Changed`, `### Fixed`,
  `### Security`, `### Removed` or `### Deprecated`, in that order, and
  only the headings that have entries.
- An entry is one bold lead of at most 15 words, and nothing else on
  the bullet. It states the effect, not the mechanism.
- Under it are one to five sub-bullets. Each is one sentence of at
  most 25 words, its label counted, and starts with `Effect:`, `Was:`
  (for a fix: what went wrong before), `Do:`, `Limit:` or `Docs:`.
  `Effect:` or `Was:` is always present. A table of at most six rows may
  replace the sub-bullets when the entry is about sizes or limits.
- No paragraph, no third level of nesting, and no line wider than the
  wrap of 80 columns; a link's target is not counted.
- A command, flag, setting, file path, error text or number the user
  will meet stays, in code font. Internal names, how a change was
  tested and PR-by-PR narration do not. Detail a user needs goes in the
  docs page that the `Docs:` line links.
- A change no user of the extension or the server can see (CI, hooks,
  tests, internal refactors) has no entry.
- Related changes of one release are one entry. US spelling, facts
  only.

## The ground-truth rule

The real parser is the specification. Any assertion about the
opensips.cfg language — in code, tests, or documentation — must cite
its evidence: a grammar source line (`cfg.y` / `cfg.lex` in the
OpenSIPS tree) or a live capture from `opensips -C`. Test fixtures
that represent parser output are captured verbatim from a real run,
never written from memory. If a claim cannot be evidenced, verify it
against the binary before building on it — the costliest defects in
this project's history were tests faithfully green against a wrong
model of the language.

Two differential gates enforce this mechanically
(`tests/differential_test.rs`, env-gated on
`OPENSIPS_LSP_TEST_TREE`/`OPENSIPS_LSP_TEST_BIN`): the analyzer must
stay silent on every config the real parser accepts, and a rename
applied through the real logic path must yield a config the parser
still accepts.

When a new upstream OpenSIPS release lands, re-run the full audit:
docs claims vs the new binary, grammar assumptions vs the new
cfg.y/cfg.lex, and the differential gates against the new tree —
the ground truth moves.

## Reporting bugs

Report a bug or ask for a feature with the issue forms at
<https://github.com/NormB/opensips-lsp/issues/new/choose>. The "Bug report"
form asks what happened, a minimal `opensips.cfg` or the steps that show it,
your editor and LSP client, and the opensips-lsp and OpenSIPS versions; remove real
addresses, domains and credentials from the configuration first. The
"Feature request" form asks what problem the change would solve. Write
issues in English. Every report is public and searchable at
<https://github.com/NormB/opensips-lsp/issues>.

Do not report a vulnerability in a public issue. Use GitHub's private
vulnerability reporting at
<https://github.com/NormB/opensips-lsp/security/advisories/new>;
[SECURITY.md](SECURITY.md) says what is in scope and how soon a report
is answered.
