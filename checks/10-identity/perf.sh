#!/usr/bin/env bash
# Gate 10's measure: on a login-mode server with alice signed in,
# - open_ms: 20 sequential terminal sessions through SWP with her cookie (salsa-dev probe term
#   --open-then-close --json), Open to the first diff;
# - targets_ms: 200 GET /api/v1/targets (the contract's target_list) with her cookie on one curl
#   connection, each transfer's time_total.
# Prints {"open_ms":{"p50","p95","n"},"targets_ms":{"p50","p95","n"}}.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT
login_env >&2
J=$W/alice.jar
sign_in "$J" alice@example.test >&2

: >"$W/open.txt"
for _ in $(seq 20); do
  probe "$J" --target dev-ssh --open-then-close --json >"$W/open.json" || fail "a session failed to open"
  jq -er .opened_ms "$W/open.json" >>"$W/open.txt" || fail "no opened_ms: $(cat "$W/open.json")"
done

cfg=$W/curl.cfg
{
  printf 'silent\ninsecure\ncookie = "%s"\nheader = "Sec-Fetch-Site: same-origin"\nwrite-out = "%%{http_code} %%{time_total}\\n"\n' "$J"
  for _ in $(seq 200); do printf 'url = "%s/api/v1/targets"\noutput = "/dev/null"\n' "$PUBLIC"; done
} >"$cfg"
curl -K "$cfg" >"$W/targets.txt" || fail "the /api/v1/targets requests failed"
awk '$1 != 200 { bad = 1 } END { exit bad }' "$W/targets.txt" || fail "a GET /api/v1/targets didn't answer 200"
awk '{ print $2 * 1000 }' "$W/targets.txt" >"$W/targets_ms.txt"

python3 -I - "$W/open.txt" "$W/targets_ms.txt" <<'PY'
import json
import statistics
import sys


def summary(path):
    xs = sorted(float(l) for l in open(path) if l.strip())
    return {"p50": round(statistics.median(xs), 3), "p95": round(xs[min(len(xs) - 1, int(0.95 * len(xs)))], 3), "n": len(xs)}


print(json.dumps({"open_ms": summary(sys.argv[1]), "targets_ms": summary(sys.argv[2])}))
PY
