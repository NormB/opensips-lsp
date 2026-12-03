#!/usr/bin/env bash
# The local gate: the checks CI runs, run here first so that a failure costs
# seconds instead of a CI round. The hooks run it; so can anyone.
#
#   scripts/gate.sh commit   rustfmt (the pinned nightly), clippy on both
#                            packages with warnings as errors, and every test
#   scripts/gate.sh push     rustdoc with warnings as errors, the MSRV build,
#                            the VS Code client's compile and tests, and
#                            the two audits below
#   scripts/gate.sh audit    cargo audit --deny warnings over Cargo.lock and
#                            fuzz/Cargo.lock: a known vulnerability, an
#                            unmaintained crate or a version yanked from
#                            crates.io fails it; CI's audit job runs this
#   scripts/gate.sh npm-audit
#                            osv-scanner over every tracked JavaScript
#                            lockfile, client/package-lock.json among them:
#                            a known vulnerability fails it, and so does an
#                            osv-scanner.toml ignore entry that matches
#                            nothing; CI's npm-audit job runs this
#   scripts/gate.sh osv-scanner-pin
#                            prints the osv-scanner release the gate runs
#                            and the sha256 CI checks its download against
#
# The lints come from the [lints] tables in Cargo.toml and fuzz/Cargo.toml,
# so clippy here and in CI denies the same ones.
#
# The tests need the proof environment (a skipped test is a failed test in
# this repo). It is read from env.sh in the repository's git directory when
# that file exists; write it once with
#   scripts/proof-env.sh > "$(git rev-parse --git-common-dir)/env.sh"
# Otherwise the variables must already be set.
#
# Left to CI, because each needs a download or minutes of its own: the
# tree-sitter grammar build and its sanitizer run, the fuzz targets, and
# packaging the client with vsce.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

step() {
  local name="$1"
  shift
  echo "gate: $name" >&2
  if ! "$@"; then
    echo "gate: refused: $name failed" >&2
    exit 1
  fi
}

commit_gate() {
  local env_file
  env_file="$(git rev-parse --path-format=absolute --git-common-dir)/env.sh"
  if [ -f "$env_file" ]; then
    # shellcheck disable=SC1090
    . "$env_file"
  fi
  step "rustfmt" scripts/fmt.sh check
  step "clippy" cargo clippy --all-targets --quiet -- -D warnings
  step "clippy (fuzz)" cargo clippy --manifest-path fuzz/Cargo.toml --all-targets --quiet -- -D warnings
  step "tests" cargo test --all-targets --quiet
}

# The installed toolchain for the rust-version in Cargo.toml: that version
# itself, or its newest patch release.
msrv_toolchain() {
  local want
  want="$(grep -m1 '^rust-version' Cargo.toml | cut -d'"' -f2)"
  rustup toolchain list | cut -d' ' -f1 | sed -E 's/-[a-z].*$//' |
    grep -E "^${want//./\\.}(\.[0-9]+)?$" | sort -V | tail -1
}

push_gate() {
  step "rustdoc" env RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --quiet
  local msrv
  msrv="$(msrv_toolchain || true)"
  if [ -z "$msrv" ]; then
    echo "gate: refused: no toolchain for the MSRV in Cargo.toml; rustup toolchain install $(grep -m1 '^rust-version' Cargo.toml | cut -d'"' -f2)" >&2
    exit 1
  fi
  step "MSRV ($msrv)" cargo "+$msrv" check --all-targets --quiet
  if [ ! -d client/node_modules ]; then
    echo "gate: refused: client/node_modules is missing; run npm ci in client/" >&2
    exit 1
  fi
  # The behavior suites load the compiled client, so compile first.
  step "client compile" npm --prefix client run --silent compile
  step "client tests" npm --prefix client test --silent
  audit_gate
  npm_audit_gate
}

# cargo audit reports a yanked version as a warning, so --deny warnings is
# what refuses one. fuzz/Cargo.lock is a lock file of its own: a crate only
# the fuzz package depends on is in no other.
audit_gate() {
  step "cargo audit" cargo audit --deny warnings --quiet
  step "cargo audit (fuzz/Cargo.lock)" cargo audit --deny warnings --quiet --file fuzz/Cargo.lock
}

# The osv-scanner release the gate runs, and the sha256 of its
# osv-scanner_linux_amd64 binary, which CI installs (the release's
# osv-scanner_SHA256SUMS). One release everywhere, because releases read
# the same files differently: 2.7.0 skips a package-lock.json entry that
# has no "resolved" URL, and refuses an osv-scanner.toml that uses
# effectiveUntil.
OSV_SCANNER_VERSION=2.7.1
OSV_SCANNER_LINUX_AMD64_SHA256=fb7dab19a8bd9bbe5c3189f09d4b7ee1820c9553a23bac202648a56efd2f6ee8

# The tracked files with one of the JavaScript lockfile names osv-scanner
# reads, one per line.
js_lockfiles() {
  git ls-files | awk -F/ '$NF ~ /^(package-lock\.json|npm-shrinkwrap\.json|yarn\.lock|pnpm-lock\.yaml|bun\.lock)$/'
}

# osv-scanner reads the osv-scanner.toml beside each lockfile. An
# [[IgnoredVulns]] entry there filters one advisory out until its
# effectiveUntil date; tests/osv_scanner_config_test.rs requires the date
# and a reason. osv-scanner only warns about an entry that matches
# nothing, so this refuses one: the advisory is fixed, and the entry would
# hide its return.
osv_scan() {
  if ! command -v osv-scanner >/dev/null; then
    echo "gate: osv-scanner is not on PATH; CONTRIBUTING.md says how to install it" >&2
    return 1
  fi
  local locks=() args=() lock config dir seen out rc version
  version="$(osv-scanner --version | awk '/^osv-scanner version:/ { print $3; exit }')"
  if [ "$version" != "$OSV_SCANNER_VERSION" ]; then
    echo "gate: osv-scanner ${version:-of an unknown version} is on PATH; the gate runs $OSV_SCANNER_VERSION (CONTRIBUTING.md)" >&2
    return 1
  fi
  mapfile -t locks < <(js_lockfiles)
  seen=0
  for lock in "${locks[@]}"; do
    [ "$lock" = client/package-lock.json ] && seen=1
    args+=(--lockfile "$lock")
  done
  if [ "$seen" -ne 1 ]; then
    echo "gate: client/package-lock.json is not tracked, so the client's dependencies are not scanned" >&2
    return 1
  fi
  while IFS= read -r config; do
    dir="$(dirname "$config")"
    seen=0
    for lock in "${locks[@]}"; do
      [ "$(dirname "$lock")" = "$dir" ] && seen=1
    done
    if [ "$seen" -ne 1 ]; then
      echo "gate: $config sits beside no tracked lockfile, so osv-scanner never reads it" >&2
      return 1
    fi
  done < <(git ls-files | awk -F/ '$NF == "osv-scanner.toml"')
  rc=0
  out="$(osv-scanner scan source "${args[@]}" 2>&1)" || rc=$?
  printf '%s\n' "$out" >&2
  if [ "$rc" -eq 1 ]; then
    echo "gate: osv-scanner found a known vulnerability" >&2
    return 1
  elif [ "$rc" -ne 0 ]; then
    echo "gate: osv-scanner could not scan (exit status $rc)" >&2
    return 1
  fi
  case "$out" in
    *"has unused ignores"*)
      echo "gate: an osv-scanner.toml entry matches nothing; remove it" >&2
      return 1
      ;;
  esac
}

npm_audit_gate() {
  step "osv-scanner (JavaScript lockfiles)" osv_scan
}

case "${1:-}" in
  commit) commit_gate ;;
  push) push_gate ;;
  audit) audit_gate ;;
  npm-audit) npm_audit_gate ;;
  # for CI's install step: the release and the sha256 to check it with
  osv-scanner-pin) echo "$OSV_SCANNER_VERSION $OSV_SCANNER_LINUX_AMD64_SHA256" ;;
  *)
    echo "usage: scripts/gate.sh commit|push|audit|npm-audit|osv-scanner-pin" >&2
    exit 2
    ;;
esac
