#!/usr/bin/env bash
# The quick start's measure (README.md, "Quick start"): web/tests/e2e/app-quick-start.spec.ts, which
# follows the README's command and steps as written, 5 times on one worker. Each run's times, from
# the command's start (the bundle made, before the clock starts: the build warm): to the first-run
# link printed (link_ms), and to the terminal's first picture (picture_ms), the browser's steps
# typed by Playwright. Prints {"link_ms": {"p50", "max", "n"}, "picture_ms": {…}}; Playwright's own
# output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/quick-start.jsonl"
rm -f "$out"
SALSA_QUICK_START_OUT="$out" npm --prefix web run e2e -- app-quick-start.spec.ts --repeat-each=5 --workers 1 >&2
[[ -s $out ]] || fail "app-quick-start.spec.ts wrote nothing to $out"
python3 -I - "$out" <<'PY'
import json
import statistics
import sys

runs = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]


def summary(key):
    xs = sorted(r[key] for r in runs)
    return {"p50": statistics.median(xs), "max": xs[-1], "n": len(xs)}


print(json.dumps({"link_ms": summary("link_ms"), "picture_ms": summary("picture_ms")}))
PY
