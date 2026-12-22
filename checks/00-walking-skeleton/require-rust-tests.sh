#!/usr/bin/env bash
# Shared by every gate: each named Rust test exists as a real test that isn't ignored,
# according to `cargo nextest list`. A commented-out test or a bare `fn name` doesn't count.
#   require-rust-tests.sh NAME...
#
# In a check run the list is the run's own, $GATE_RUN_DIR/rust-tests.json, which the setup step
# `00.tests.list` wrote from this checkout before the checks started (list-rust-tests.sh says
# why). discover.py gives every line that runs this script that step, so the line takes no cargo
# lock. Run without one (by hand), it lists the tests itself, as it always did.
set -euo pipefail
(($# > 0)) || {
  echo "usage: require-rust-tests.sh NAME..." >&2
  exit 2
}
list=${GATE_RUN_DIR:-}/rust-tests.json
if [[ ! -s $list ]]; then
  [[ -z ${GATE_RUN_DIR:-} ]] || echo "no $list (the line doesn't have the step 00.tests.list): listing the tests here" >&2
  list=$(mktemp "${GATE_TMP:-/tmp}/nextest-list.XXXXXX")
  if ! cargo nextest list --workspace --locked --message-format json >"$list" 2>"$list.err"; then
    tail -n 30 "$list.err" >&2
    echo "FAIL: cargo nextest list failed" >&2
    exit 1
  fi
fi
python3 - "$list" "$@" <<'PY'
import json
import sys

data = json.load(open(sys.argv[1]))
found = {}
for suite in data.get("rust-suites", {}).values():
    for name, case in suite.get("testcases", {}).items():
        found.setdefault(name.rsplit("::", 1)[-1], []).append(case)
wanted = sys.argv[2:]
missing = [n for n in wanted if n not in found]
ignored = [n for n in wanted if n in found and any(c.get("ignored") for c in found[n])]
if missing:
    sys.exit("FAIL: no Rust test named " + ", ".join(missing))
if ignored:
    sys.exit("FAIL: these required tests are #[ignore]d: " + ", ".join(ignored))
print(f"ok: {len(wanted)} required tests exist and run")
PY
