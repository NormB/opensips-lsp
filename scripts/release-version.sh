#!/usr/bin/env bash
# scripts/release-version.sh
#
# Prints the version of this tree, and refuses a tree whose files do not
# agree on it: Cargo.toml, client/package.json and fuzz/Cargo.lock, which
# records the server's version because the fuzz package depends on it by path.
# release-build.yml runs it on the version pull request, so a file left
# behind shows before the merge, and release.yml compares the tag with it.
# tests/release_scripts_test.rs drives it.
set -euo pipefail
cd "$(dirname "$0")/.."

python3 -I - <<'EOF'
import json, sys, tomllib

def toml(path):
    with open(path, "rb") as f:
        return tomllib.load(f)

package = toml("Cargo.toml")["package"]
with open("client/package.json", encoding="utf-8") as f:
    extension = json.load(f)["version"]
locked = [p["version"] for p in toml("fuzz/Cargo.lock")["package"] if p["name"] == package["name"]]
for path, version in [("client/package.json", extension), ("fuzz/Cargo.lock", ", ".join(locked) or "nothing")]:
    if version != package["version"]:
        sys.exit(f"release-version: refused: {path} says {version}, Cargo.toml says {package['version']}")
print(package["version"])
EOF
