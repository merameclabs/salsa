#!/usr/bin/env bash
# Gate 12's measurements: the ticket path, from the launch request to Welcome, 50 times one after
# another (`salsa-dev ticket bench`), on salsa serve --dev with gate 00's hello target. Prints one
# JSON object on stdout; everything else goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
[[ -x $DEV ]] || fail "$DEV is missing (gate 00's build.release check builds it)"
trap salsa_stop EXIT
salsa_start --config "$REPO_ROOT/checks/00-walking-skeleton/hello.toml" >&2
out=$("$DEV" ticket bench --url "$SALSA_SWP" --insecure --target hello --count 50) ||
  fail "salsa-dev ticket bench failed"
jq -e '.count == 50 and (.connect_ms | (.p50 | type == "number") and (.p95 | type == "number"))' <<<"$out" >/dev/null ||
  fail "unexpected bench output: $out"
echo "$out"
