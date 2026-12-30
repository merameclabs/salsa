#!/usr/bin/env bash
# Gate 36: the Rust tests of Salsa's own H.264, which is a cargo feature (`h264`) that no shipped
# build has, so gate 00's rust.test, on the build that ships, compiles none of them.
#   rust-h264.sh NAME...
# - Builds the tests of the crates that have the feature with it on (salsa-encode's OpenH264
#   encoder, salsa-frame's decoder, salsa-broker's and salsa-edge's use of them,
#   salsa-config's `[rdp] h264_decoder`, and salsa-devkit's replay of the hosts' AVC recordings), into target/h264
#   beside tools/checks/h264-build.sh's binaries.
# - Each NAME is a test that exists there and isn't ignored, as require-rust-tests.sh holds the
#   others to: the tests that left gate 00's list when the feature was made.
# - Runs them all, with no retries.
set -euo pipefail
cd "$REPO_ROOT"
args=(--locked --target-dir target/h264 -p salsa-encode -p salsa-frame -p salsa-broker -p salsa-edge
  -p salsa-config -p salsa-devkit --features salsa-config/h264,salsa-encode/h264,salsa-frame/h264-decoder,salsa-broker/h264,salsa-edge/h264)
list=$(mktemp "${GATE_TMP:-/tmp}/nextest-h264.XXXXXX")
if ! cargo nextest list "${args[@]}" --message-format json >"$list" 2>"$list.err"; then
  tail -n 30 "$list.err" >&2
  echo "FAIL: cargo nextest list failed" >&2
  exit 1
fi
python3 -I - "$list" "$@" <<'PY'
import json
import sys

found = {}
for suite in json.load(open(sys.argv[1])).get("rust-suites", {}).values():
    for name, case in suite.get("testcases", {}).items():
        found.setdefault(name.rsplit("::", 1)[-1], []).append(case)
wanted = sys.argv[2:]
missing = [n for n in wanted if n not in found]
ignored = [n for n in wanted if n in found and any(c.get("ignored") for c in found[n])]
if missing:
    sys.exit("FAIL: no Rust test named " + ", ".join(missing) + " in the build with the h264 feature")
if ignored:
    sys.exit("FAIL: these required tests are #[ignore]d: " + ", ".join(ignored))
print(f"ok: {len(wanted)} required tests exist in the build with the h264 feature")
PY
cargo nextest run "${args[@]}" --no-fail-fast --retries 0
