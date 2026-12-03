#!/usr/bin/env bash
# Tests the git hooks in .githooks/ in a throwaway repository with a small
# crate, a fuzz package and a client of its own, a local bare remote and its
# own SSH signing keys. Each case either commits or pushes, and must be
# accepted or refused as it says. The hooks and the scripts they run are this
# tree's own copies; only the crate, the fuzz package and the client are
# stand-ins, small enough to build in seconds.
#
# The forbidden samples are put together at run time, so this file does not
# contain them and can be committed through the hooks it tests.
set -euo pipefail
# The tree this script belongs to, from its own path: from inside a hook,
# git rev-parse would name the hook's repository.
src="$(cd "$(dirname "$0")/.." && pwd -P)"
while IFS= read -r var; do
  unset "$var"
done < <(env | sed -n 's/^\(GIT_[A-Za-z0-9_]*\)=.*/\1/p')
work="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR="$work/target"
# The cases match text the gate prints. CI sets CARGO_TERM_COLOR=always, and
# cargo audit then puts escape codes inside "Warning:   yanked", so a case's
# result would depend on the caller. Plain output makes it the same anywhere.
export CARGO_TERM_COLOR=never

# git exports GIT_INDEX_FILE, the author, and in a linked worktree GIT_DIR, to
# a hook. Run from one, the git commands below would act on the repository
# that ran the hook: its config, its index, its commits. So the script clears
# every GIT_ variable, and checks that each repository it makes is its own.
#
# The first case proves it. This script's setup, up to the stand-in's first
# commit, runs from a real pre-commit hook of a scratch repository, from one
# of that repository's linked worktrees, and with GIT_DIR and GIT_WORK_TREE
# set by hand. The scratch repository's config, and what its commits hold,
# must come out as they went in. TEST_HOOKS_SETUP_ONLY=1 stops the script
# after the stand-in's first commit.
if [ "${TEST_HOOKS_SETUP_ONLY:-}" != 1 ]; then
  outer="$work/outer"
  git init -q -b main "$outer"
  git -C "$outer" config user.name "Outer User"
  git -C "$outer" config user.email "outer@example.com"
  git -C "$outer" config commit.gpgsign false
  git -C "$outer" config core.hooksPath "$work/outer-hooks"
  mkdir -p "$work/outer-hooks"
  printf '#!/usr/bin/env bash\nTEST_HOOKS_SETUP_ONLY=1 exec "%s/scripts/test-hooks.sh"\n' "$src" >"$work/outer-hooks/pre-commit"
  chmod +x "$work/outer-hooks/pre-commit"
  echo x >"$outer/f"
  git -C "$outer" add f
  git -C "$outer" -c core.hooksPath=/dev/null commit -q -m "Start the scratch repository"
  git -C "$outer" worktree add -q -b side "$work/outer-side"
  cp "$outer/.git/config" "$work/outer-config"
  outer_run() { # outer_run <what> <command...>
    if ! "${@:2}" >"$work/out" 2>&1; then
      echo "FAIL: the setup failed when run $1"
      sed 's/^/    /' "$work/out" | tail -8
      exit 1
    fi
  }
  echo y >"$outer/f" && git -C "$outer" add f
  outer_run "from a hook" git -C "$outer" commit -q -m "Run the setup from a hook"
  echo z >"$work/outer-side/f" && git -C "$work/outer-side" add f
  outer_run "from a hook in a linked worktree" git -C "$work/outer-side" commit -q -m "Run it from a worktree"
  outer_run "with GIT_DIR set" env GIT_DIR="$outer/.git" GIT_WORK_TREE="$outer" TEST_HOOKS_SETUP_ONLY=1 "$src/scripts/test-hooks.sh"
  if ! cmp -s "$work/outer-config" "$outer/.git/config"; then
    echo "FAIL: run from a hook, the setup changed the config of the hook's repository:"
    diff "$work/outer-config" "$outer/.git/config" | sed 's/^/    /'
    exit 1
  fi
  for b in main side; do
    held="$(git -C "$outer" ls-tree -r --name-only "$b")"
    if [ "$held" != f ]; then
      echo "FAIL: run from a hook, the setup put files in the hook's repository ($b holds: ${held//$'\n'/ })"
      exit 1
    fi
  done
fi

ssh-keygen -q -t ed25519 -N '' -C test -f "$work/good"
ssh-keygen -q -t ed25519 -N '' -C test -f "$work/stranger"
printf 'test@example.com %s\n' "$(cut -d' ' -f1,2 "$work/good.pub")" >"$work/allowed_signers"
git init -q --bare "$work/remote.git"
[ "$(git -C "$work/remote.git" rev-parse --absolute-git-dir)" = "$work/remote.git" ] ||
  { echo "FAIL: git did not make the throwaway remote; refusing to go on"; exit 1; }

repo="$work/repo"
mkdir -p "$repo/src" "$repo/scripts" "$repo/fuzz/src" "$repo/client/node_modules"
cd "$repo"
git init -q -b main
# Every git command from here on must act on this repository and no other.
if [ "$(git rev-parse --absolute-git-dir)" != "$repo/.git" ]; then
  echo "FAIL: git acts on $(git rev-parse --absolute-git-dir), not the throwaway repository; refusing to go on"
  exit 1
fi
git config user.name "Test User"
git config user.email "test@example.com"
git config gpg.format ssh
git config user.signingkey "$work/good.pub"
git config gpg.ssh.allowedSignersFile "$work/allowed_signers"
git config commit.gpgsign true
git config core.hooksPath .githooks
git remote add origin "$work/remote.git"

cp -R "$src/.githooks" .
cp "$src/rustfmt.toml" .
for s in attribution-scan.py fmt.sh gate.sh; do cp "$src/scripts/$s" scripts/; done

# The real manifest's [lints] tables, so the stand-in crate is linted with
# exactly the lints the server is.
lints="$(awk '/^\[lints/ { on = 1 } /^\[/ && !/^\[lints/ { on = 0 } on' "$src/Cargo.toml")"
[ -n "$lints" ] || { echo "FAIL: Cargo.toml has no [lints] table to copy"; exit 1; }
msrv="$(grep -m1 '^rust-version' "$src/Cargo.toml")"
cat >Cargo.toml <<TOML
[package]
name = "hook-fixture"
version = "0.1.0"
edition = "2024"
$msrv
publish = false

$lints
TOML
good_lib='//! A stand-in crate.

/// Adds one.
pub fn add_one(x: u32) -> u32 {
    x + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn adds_one() {
        assert_eq!(super::add_one(1), 2, "one more than one");
    }
}'
printf '%s\n' "$good_lib" >src/lib.rs
cat >fuzz/Cargo.toml <<TOML
[package]
name = "hook-fixture-fuzz"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

$lints
TOML
printf '%s\n' '//! A stand-in fuzz package.' '' 'fn main() {}' >fuzz/src/main.rs
cat >client/package.json <<'JSON'
{
  "name": "hook-fixture-client",
  "version": "0.0.0",
  "private": true,
  "scripts": {
    "compile": "node compile.js",
    "test": "node test.js"
  }
}
JSON
printf '%s\n' 'process.exit(0);' >client/compile.js
printf '%s\n' 'process.exit(0);' >client/test.js
# client_lock <minimatch version>: a lockfile that resolves one package from
# the registry, as npm writes it (osv-scanner 2.7.0 skipped an entry with no
# "resolved" URL). minimatch 11.0.10 is the release the real client
# resolves, which no advisory covered when this was written (2026-12-03);
# 10.2.6 is covered by GHSA-g3hv-75wg-m249 and GHSA-c859-jr93-m5j4.
client_lock() {
  printf '%s\n' '{' '  "name": "hook-fixture-client",' '  "version": "0.0.0",' \
    '  "lockfileVersion": 3,' '  "requires": true,' '  "packages": {' \
    '    "": { "name": "hook-fixture-client", "version": "0.0.0", "dependencies": { "minimatch": "*" } },' \
    "    \"node_modules/minimatch\": { \"version\": \"$1\", \"resolved\": \"https://registry.npmjs.org/minimatch/-/minimatch-$1.tgz\" }" \
    '  }' '}'
}
client_lock 11.0.10 >client/package-lock.json
printf '%s\n' '/target' '/fuzz/target' 'client/node_modules/' >.gitignore
cargo generate-lockfile -q
cargo generate-lockfile -q --manifest-path fuzz/Cargo.toml
git add -A
if ! git commit -q -m "Start the fixture" >"$work/out" 2>&1; then
  echo "FAIL: the clean first commit was refused"
  sed 's/^/    /' "$work/out"
  exit 1
fi
if [ "${TEST_HOOKS_SETUP_ONLY:-}" = 1 ]; then
  exit 0
fi

pass=0
fail=0
n=0
# result <accept|refuse> <what> <got> [text a refusal must print]
# Every refusal must come from a hook, which says "refused", and not from
# something else failing on the way: a push the remote rejects, say.
result() {
  local needle="${4:-refused}"
  n=$((n + 1))
  if [ "$3" = "$1" ] && { [ "$1" = accept ] || grep -qF -- "$needle" "$work/out"; }; then
    pass=$((pass + 1))
  elif [ "$3" = "$1" ]; then
    fail=$((fail + 1))
    echo "FAIL (refused, but without \"$needle\"): $2"
    sed 's/^/    /' "$work/out" | tail -8
  else
    fail=$((fail + 1))
    echo "FAIL ($1 expected, got $3): $2"
    sed 's/^/    /' "$work/out" | tail -8
  fi
}
reset() {
  git reset -q --hard "${1:-HEAD}"
  git clean -qfdx -e target -e client/node_modules
}

# commit <accept|refuse> <what> <file> <content> [message] [text a refusal must print]
commit() {
  local want="$1" what="$2" file="$3" content="$4" msg="${5:-Change a file}" needle="${6:-refused}" got
  mkdir -p "$(dirname "$file")"
  printf '%s\n' "$content" >"$file"
  git add -f -- "$file"
  if git commit -q -m "$msg" >"$work/out" 2>&1; then got=accept; else got=refuse; fi
  result "$want" "$what" "$got" "$needle"
  reset
}

c=cl; a=an
tool="${c}aude"
vendor="${a}thropic"
helper="Copi""lot"
robot="$(printf '\xf0\x9f\xa4\x96')"

# ── commit-msg and the staged-text scan ──────────────────────────────
commit accept "clean change" notes.txt "plain words"
commit refuse "AI tool named in a file" notes.txt "written with ${tool^}"
commit refuse "AI vendor named in a file" notes.txt "see ${vendor}.com"
commit refuse "robot emoji in a file" notes.txt "done $robot"
commit accept "agent file ignored in .gitignore" .gitignore "/target
/fuzz/target
client/node_modules/
${tool^^}.md"
commit refuse "AI tool named elsewhere in .gitignore" .gitignore "# for ${tool^}"
commit refuse "AI trailer in the message" notes.txt "message one" "Fix it

Co-Authored-By: ${tool^} Opus <noreply@${vendor}.com>"
commit refuse "other AI tool's trailer in the message" notes.txt "message two" "Fix it

Co-authored-by: ${helper} <${helper,,}@example.com>"
commit refuse "generated-with footer in the message" notes.txt "message three" "Fix it

Generated with ${tool^} Code"
commit refuse "robot emoji in the message" notes.txt "message four" "Fix it $robot"
commit accept "human co-author in the message" notes.txt "message five" "Fix it

Co-authored-by: Test User <test@example.com>"
# git commit -m keeps a line that starts with #, so the hook reads it too.
commit refuse "AI tool named on a #-line of the message" notes.txt "message six" "Fix it
# ${tool^} helped"

# ── what pre-commit builds and runs ──────────────────────────────────
commit refuse "unformatted code" src/lib.rs "pub fn add_one(x:u32)->u32{x+1}" "Change a file" "Diff in"
commit refuse "upper-case hex literal (unstable rustfmt option)" src/lib.rs "//! A stand-in crate.

/// A mask.
pub const MASK: u32 = 0xFF;" "Change a file" "+pub const MASK: u32 = 0xff;"
commit refuse "imports not one module per use (unstable rustfmt option)" src/lib.rs "//! A stand-in crate.

use std::{collections::BTreeMap, fmt::Write};

/// A map.
pub fn map() -> BTreeMap<u8, String> {
    let mut s = String::new();
    let _ = write!(s, \"x\");
    BTreeMap::new()
}" "Change a file" "+use std::fmt::Write;"
commit refuse "clippy warning" src/lib.rs "//! A stand-in crate.

/// Adds one.
pub fn add_one(x: u32) -> u32 {
    return x + 1;
}"
# unsafe_code is allowed unless [lints] forbids it, so this proves the
# stand-in crate is linted with the real tables.
commit refuse "a lint from [lints]: unsafe_code is forbidden" src/lib.rs "//! A stand-in crate.

/// The letter a.
pub fn a() -> &'static str {
    // SAFETY: b\"a\" is one ASCII byte, which is valid UTF-8.
    unsafe { std::str::from_utf8_unchecked(b\"a\") }
}" "Change a file" "usage of an \`unsafe\` block"
# The style guide's rules that clippy holds through [lints]: no glob import,
# and an assert outside the tests says what failed.
commit refuse "a lint from [lints]: a glob import" src/lib.rs "//! A stand-in crate.

mod inner {
    /// One.
    pub const ONE: u32 = 1;
}
use inner::*;

/// One.
pub fn one() -> u32 {
    ONE
}" "Change a file" "usage of wildcard import"
commit refuse "a lint from [lints]: an assert without a message" src/lib.rs "//! A stand-in crate.

/// Adds one to a number below the maximum.
pub fn add_one(x: u32) -> u32 {
    assert!(x < u32::MAX);
    x + 1
}" "Change a file" "assert without any message"
commit refuse "clippy warning in the fuzz package" fuzz/src/main.rs "//! A stand-in fuzz package.

fn main() {
    let x = 1;
    return assert_eq!(x, 1, \"one\");
}"
commit refuse "failing test" src/lib.rs "${good_lib/x + 1/x + 2}"
commit accept "formatted, lint-clean, passing" src/lib.rs "${good_lib/Adds one/Adds one to x}"

# A change left out of the index would be committed unchecked, or checked
# without being committed.
printf '%s\n' "${good_lib/Adds one/Adds one, unstaged}" >src/lib.rs
printf '%s\n' "words" >notes.txt
git add notes.txt
if git commit -q -m "Change a file" >"$work/out" 2>&1; then got=accept; else got=refuse; fi
result refuse "unstaged change to a tracked file" "$got"
reset
printf '%s\n' "fn stray() {}" >src/stray.rs
printf '%s\n' "words" >notes.txt
git add notes.txt
if git commit -q -m "Change a file" >"$work/out" 2>&1; then got=accept; else got=refuse; fi
result refuse "untracked file" "$got"
reset

# ── pre-push ─────────────────────────────────────────────────────────
base="$(git rev-parse HEAD)"
git push -q origin main >"$work/out" 2>&1 && got=accept || got=refuse
result accept "first push of good commits" "$got"

# push <accept|refuse> <what> [text a refusal must print]: pushes HEAD to a
# branch of its own, so no case depends on what an earlier one pushed.
push() {
  if git push -q origin "HEAD:refs/heads/case-$n" >"$work/out" 2>&1; then got=accept; else got=refuse; fi
  result "$1" "$2" "$got" "${3:-refused}"
  reset "$base"
}
quick() { git -c core.hooksPath=/dev/null commit -q "$@" >/dev/null 2>&1; }

echo a >notes.txt && git add notes.txt && quick -m "Add a note"
push accept "signed, own identity"

echo b >notes.txt && git add notes.txt
git -c core.hooksPath=/dev/null -c commit.gpgsign=false commit -q -m "Add a note" >/dev/null 2>&1
push refuse "unsigned commit"

echo c >notes.txt && git add notes.txt && quick -S"$work/stranger.pub" -m "Add a note"
push refuse "signed by a key that is not an allowed signer"

echo d >notes.txt && git add notes.txt
GIT_AUTHOR_NAME=Other GIT_AUTHOR_EMAIL=other@example.com quick -m "Add a note"
push refuse "author is not the configured identity"

echo e >notes.txt && git add notes.txt
GIT_COMMITTER_NAME=Other GIT_COMMITTER_EMAIL=other@example.com quick -m "Add a note"
push refuse "committer is not the configured identity"

echo f >notes.txt && git add notes.txt
quick -m "Add a note

Co-Authored-By: ${tool^} <noreply@${vendor}.com>"
push refuse "AI trailer in an outgoing message (committed past commit-msg)"

echo g >notes.txt && git add notes.txt && quick -m "Add a note"
echo h >notes.txt && git add notes.txt && quick -m "Add another note"
if git push -q origin "HEAD~1:refs/heads/case-$n" >"$work/out" 2>&1; then got=accept; else got=refuse; fi
result refuse "pushing a commit that is not the checked-out one" "$got"
reset "$base"

printf '%s\n' "${good_lib/Adds one./Adds one, see [\`missing\`].}" >src/lib.rs
git add src/lib.rs && quick -m "Link a missing item"
push refuse "broken rustdoc link"

printf '%s\n' 'process.exit(1);' >client/test.js
git add client/test.js && quick -m "Break the client test"
push refuse "failing client test"

rm -rf client/node_modules
echo i >notes.txt && git add notes.txt && quick -m "Add a note"
push refuse "client dependencies not installed"
mkdir -p client/node_modules

# A crate version yanked from crates.io, in either lock file, refuses the
# push: scripts/gate.sh audit runs cargo audit --deny warnings over
# Cargo.lock and fuzz/Cargo.lock. cargo audit reports a yank as a warning, so
# without --deny warnings it passes the first case, and a gate that audits
# only Cargo.lock passes the second. autocfg 0.1.3 is a version crates.io
# lists as yanked (checked 2026-11-27); cargo keeps a yanked version only
# when a lock file already holds it, so the lock file is written here.
# plant_yanked <manifest directory> <package> <version>
plant_yanked() {
  printf '\n[dependencies]\nautocfg = "=0.1.3"\n' >>"$1/Cargo.toml"
  printf '%s\n' 'version = 4' '' '[[package]]' 'name = "autocfg"' 'version = "0.1.3"' \
    'source = "registry+https://github.com/rust-lang/crates.io-index"' \
    'checksum = "dfb37ca32a3d9d88f18d08bac8d28368b8ee1f14f8b08eb62999c51720035b55"' '' \
    '[[package]]' "name = \"$2\"" "version = \"$3\"" 'dependencies = [' ' "autocfg",' ']' >"$1/Cargo.lock"
  git add "$1/Cargo.toml" "$1/Cargo.lock"
}
plant_yanked . hook-fixture 0.1.0 && quick -m "Depend on a yanked version"
push refuse "a yanked crate version in Cargo.lock" "Warning:   yanked"
plant_yanked fuzz hook-fixture-fuzz 0.0.0 && quick -m "Fuzz with a yanked version"
push refuse "a yanked crate version in fuzz/Cargo.lock" "Warning:   yanked"

# An npm version a known advisory covers refuses the push: scripts/gate.sh
# npm-audit runs osv-scanner over every tracked JavaScript lockfile. The
# needles are rows of osv-scanner's table, which it prints only for an
# advisory no ignore entry filters out.
client_lock 10.2.6 >client/package-lock.json
git add client/package-lock.json && quick -m "Lock an advised minimatch"
push refuse "an advised npm version in client/package-lock.json" "https://osv.dev/GHSA-g3hv-75wg-m249"
mkdir -p tools && client_lock 10.2.6 >tools/package-lock.json
git add tools/package-lock.json && quick -m "Lock an advised minimatch elsewhere"
push refuse "an advised npm version in another tracked lockfile" "https://osv.dev/GHSA-g3hv-75wg-m249"
# With another lockfile left to scan, so the refusal is the gate's own
# check and not osv-scanner finding nothing to read.
git rm -q client/package-lock.json
mkdir -p tools && client_lock 11.0.10 >tools/package-lock.json && git add tools/package-lock.json
quick -m "Move the client lockfile out of client/"
push refuse "client/package-lock.json not tracked" "client/package-lock.json is not tracked"

# osv_ignore <id> <effectiveUntil> <reason>: one osv-scanner.toml entry.
osv_ignore() {
  printf '%s\n' '[[IgnoredVulns]]' "id = \"$1\"" "effectiveUntil = $2" "reason = \"$3\"" ''
}
# An entry in force filters its advisory out; an expired one does not.
client_lock 10.2.6 >client/package-lock.json
{ osv_ignore GHSA-g3hv-75wg-m249 2099-01-01 "in force"
  osv_ignore GHSA-c859-jr93-m5j4 2026-01-01 "expired"; } >client/osv-scanner.toml
git add client && quick -m "Ignore one advisory, with an expired entry for the other"
push refuse "an entry in force filters its advisory out" "filtered out because: in force"
client_lock 10.2.6 >client/package-lock.json
{ osv_ignore GHSA-g3hv-75wg-m249 2026-01-01 "expired"
  osv_ignore GHSA-c859-jr93-m5j4 2026-01-01 "expired"; } >client/osv-scanner.toml
git add client && quick -m "Ignore both advisories with expired entries"
push refuse "an expired ignore entry filters nothing" "https://osv.dev/GHSA-g3hv-75wg-m249"
# An entry that matches nothing the lockfile resolves is stale: the
# advisory was fixed, and the entry would hide its return.
osv_ignore GHSA-g3hv-75wg-m249 2099-01-01 "stale" >client/osv-scanner.toml
git add client && quick -m "Keep an ignore entry after the fix"
push refuse "an ignore entry that matches nothing" "has unused ignores"
# osv-scanner reads an osv-scanner.toml only beside a lockfile it scans.
mkdir -p tools && osv_ignore GHSA-g3hv-75wg-m249 2099-01-01 "unread" >tools/osv-scanner.toml
git add tools && quick -m "Add an ignore file beside no lockfile"
push refuse "an osv-scanner.toml beside no lockfile" "sits beside no tracked lockfile"
# Another osv-scanner release reads the same files differently, so the gate
# runs only the one it names.
mkdir -p "$work/old-osv"
printf '%s\n' '#!/usr/bin/env bash' 'echo "osv-scanner version: 2.7.0"' >"$work/old-osv/osv-scanner"
chmod +x "$work/old-osv/osv-scanner"
echo n >notes.txt && git add notes.txt && quick -m "Add a note"
if PATH="$work/old-osv:$PATH" git push -q origin "HEAD:refs/heads/case-$n" >"$work/out" 2>&1; then got=accept; else got=refuse; fi
result refuse "another osv-scanner release on PATH" "$got" "osv-scanner 2.7.0 is on PATH; the gate runs $(scripts/gate.sh osv-scanner-pin | cut -d' ' -f1)"
reset "$base"

# A branch that exists on the remote and has merged the remote's main. The
# commits main brought are the remote's own: on GitHub a squash merge is
# committed and signed by GitHub, not by an allowed signer. Only commits on no
# branch of the remote are judged, or a branch could never be brought up to
# main from here.
for b in behind behind-unsigned behind-identity behind-stranger; do
  git push -q origin "$base:refs/heads/$b" >"$work/out" 2>&1 || { echo "FAIL: could not push the branch $b"; cat "$work/out"; exit 1; }
done
echo j >server.txt && git add server.txt
GIT_AUTHOR_NAME=Server GIT_AUTHOR_EMAIL=server@example.com GIT_COMMITTER_NAME=Server GIT_COMMITTER_EMAIL=server@example.com \
  git -c core.hooksPath=/dev/null -c commit.gpgsign=false commit -q -m "Land a change on the remote's main" >/dev/null 2>&1
landed="$(git rev-parse HEAD)"
git -c core.hooksPath=/dev/null push -q origin "$landed:refs/heads/main" >"$work/out" 2>&1 || { echo "FAIL: could not land the remote's own commit"; cat "$work/out"; exit 1; }
reset "$base"
# behind_push <accept|refuse> <branch> <what> [text a refusal must print]
behind_push() {
  if git push -q origin "HEAD:refs/heads/$2" >"$work/out" 2>&1; then got=accept; else got=refuse; fi
  result "$1" "$3" "$got" "${4:-refused}"
  reset "$base"
}
merge_main() { git -c core.hooksPath=/dev/null merge -q --no-ff -m "Merge the remote's main" "$landed" >/dev/null 2>&1; }

merge_main
behind_push accept behind "a remote branch that merged the remote's main"

merge_main
echo k >notes.txt && git add notes.txt
git -c core.hooksPath=/dev/null -c commit.gpgsign=false commit -q -m "Add a note" >/dev/null 2>&1
behind_push refuse behind-unsigned "unsigned commit on top of the remote's main" "no good signature"

merge_main
echo l >notes.txt && git add notes.txt
GIT_COMMITTER_NAME=Other GIT_COMMITTER_EMAIL=other@example.com quick -m "Add a note"
behind_push refuse behind-identity "wrong committer on top of the remote's main" "committer is not the configured identity"

# A commit that is on no branch of the remote is judged on an existing
# branch as on a new one.
echo m >notes.txt && git add notes.txt && quick -S"$work/stranger.pub" -m "Add a note"
behind_push refuse behind-stranger "a stranger's commit pushed to an existing branch" "no good signature"

# Deleting a remote branch sends no commits and needs no checks.
git push -q origin "$base:refs/heads/topic" >"$work/out" 2>&1 || { echo "FAIL: could not push the branch to delete"; cat "$work/out"; exit 1; }
if git push -q origin :topic >"$work/out" 2>&1; then got=accept; else got=refuse; fi
result accept "deleting a remote branch" "$got"

echo "test-hooks: $pass of $n passed"
[ "$fail" -eq 0 ]
