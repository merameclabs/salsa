#!/usr/bin/env bash
# Gate 04 (black box): the dev latency injector. With `?dev_latency_ms=100` on the SWP URL every
# server message leaves 100 ms late, so Ping → Pong takes at least 100 ms; without it, or at 0,
# nothing changes; a value that isn't an integer 0–1000 gets HTTP 400.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
[[ -x $DEV ]] || fail "$DEV is missing (gate 00's build.release check builds it)"
trap salsa_stop EXIT
# A connection needs a ticket, which names a target: gate 00's hello.toml, never opened.
salsa_start --config "$REPO_ROOT/checks/00-walking-skeleton/hello.toml"

p50() { # URL
  "$DEV" probe hello --url "$1" --insecure --target hello --count 20 --json | jq -er '.rtt_ms.p50'
}
slow=$(p50 "$SALSA_SWP?dev_latency_ms=100") || fail "probe hello with dev_latency_ms=100 failed"
zero=$(p50 "$SALSA_SWP?dev_latency_ms=0") || fail "probe hello with dev_latency_ms=0 failed"
plain=$(p50 "$SALSA_SWP") || fail "probe hello without dev_latency_ms failed"
awk -v s="$slow" 'BEGIN { exit !(s >= 100 && s <= 140) }' ||
  fail "with 100 ms injected, the Ping → Pong p50 was $slow ms; want 100–140"
awk -v z="$zero" -v p="$plain" 'BEGIN { exit !(z < 20 && p < 20) }' ||
  fail "without injected latency, the p50 was $zero ms (0) and $plain ms (absent); want < 20"

# An upgrade request with a bad value: refused with 400 before the upgrade.
upgrade() { # VALUE
  curl -sk --http1.1 --max-time 5 -o /dev/null -w '%{http_code}' \
    -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' \
    -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' "$SALSA_URL/swp?dev_latency_ms=$1" || true
}
for bad in 1001 -1 abc 1.5 ''; do
  code=$(upgrade "$bad")
  [[ $code == 400 ]] || fail "dev_latency_ms='$bad' got HTTP $code, not 400"
done
echo "ok: p50 $slow ms with 100 ms injected; $zero ms at 0 and $plain ms without; bad values refused"
