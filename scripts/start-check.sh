#!/usr/bin/env bash
# scripts/start-check.sh <server binary> <version> <configuration>
#
# Starts a built server the two ways a user does: as a language server, which
# must answer `initialize` with the version its file is named for, and as
# `check` on a configuration that has no fault. A build that cannot start on
# the system it was built for is found here, before anybody downloads it.
# tests/release_scripts_test.rs drives it.
set -euo pipefail
binary="${1:?usage: scripts/start-check.sh <server binary> <version> <configuration>}"
version="${2:?}"
config="${3:?}"

ask='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}'
answer="$(printf 'Content-Length: %d\r\n\r\n%s' "${#ask}" "$ask" | "$binary")" || {
  echo "start-check: $binary ended with exit status $?" >&2
  exit 1
}
case "$answer" in
  *"\"version\":\"$version\""*) ;;
  *)
    echo "start-check: $binary did not answer as version $version: ${answer:0:300}" >&2
    exit 1
    ;;
esac
"$binary" check "$config"
echo "start-check: $binary is version $version, and it checks $config"
