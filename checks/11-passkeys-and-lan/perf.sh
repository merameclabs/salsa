#!/usr/bin/env bash
# Gate 11's measure, in a private network namespace (netns.sh): login mode on 0.0.0.0 with the
# configured certificate, and alice signed in through 10.200.0.1. Then 20 sequential terminal
# sessions through SWP over that address (salsa-dev probe term --open-then-close --json), Open to
# the first diff. Each dial reads the host's interface addresses.
# Prints {"open_ms":{"p50","p95","n"}}.
set -euo pipefail
source "$REPO_ROOT/checks/11-passkeys-and-lan/netns.sh"
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"
trap login_cleanup EXIT

J=$W/alice.jar
{
  sshd_start
  PORT=$(held_port 0.0.0.0)
  PUBLIC=https://$LAN_HOST:$PORT
  lan_resolve "$PORT" "$LAN_ADDR"
  test_cert "$W/cert" "$LAN_HOST"
  idp_start
  login_config "$W/salsa.toml" "$(printf '[tls]\ncert_file = "%s"\nkey_file = "%s"' "$CERT_FILE" "$CERT_KEY")"
  add_target dev-ssh ops
  tcli grant user grant alice@example.test ops
  want_rc grant 0
  serve_at "0.0.0.0:$PORT" "$W/salsa.toml"
  sign_in "$J" alice@example.test
} >&2

: >"$W/open.txt"
for _ in $(seq 20); do
  probe "$J" --resolve "$RESOLVE" --target dev-ssh --open-then-close --json >"$W/open.json" ||
    fail "a session failed to open over $LAN_ADDR"
  jq -er .opened_ms "$W/open.json" >>"$W/open.txt" || fail "no opened_ms: $(cat "$W/open.json")"
done

python3 -I - "$W/open.txt" <<'PY'
import json
import statistics
import sys

xs = sorted(float(l) for l in open(sys.argv[1]) if l.strip())
p95 = xs[min(len(xs) - 1, int(0.95 * len(xs)))]
print(json.dumps({"open_ms": {"p50": round(statistics.median(xs), 3), "p95": round(p95, 3), "n": len(xs)}}))
PY
