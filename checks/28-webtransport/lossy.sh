#!/usr/bin/env bash
# Gate 28: both transports on an emulated link (`measure lossy`; S3's local part). Inside a user and
# network namespace of its own (the dev shell's unshare, as gate 11's netns.sh uses it), loopback
# gets `netem delay 20ms loss 1%`: a 40 ms round trip that loses one packet in a hundred. salsa
# serve --dev runs in there with gate 00's hello target, and `salsa-dev probe hello` times 200 Ping
# → Pong round trips over each transport. Names don't resolve in the namespace: everything is
# 127.0.0.1. Prints {"netem", "wss": {"p50", "p95", "max"}, "webtransport": {…}} on stdout;
# everything else goes to stderr.
set -euo pipefail
if [[ ${PHASE28_NETNS:-} != 1 ]]; then
  if [[ -z ${SALSA_UNSHARE:-} || ! -x $SALSA_UNSHARE ]]; then
    echo "FAIL: SALSA_UNSHARE ('${SALSA_UNSHARE:-}') isn't an executable unshare (the dev shell sets it)" >&2
    exit 1
  fi
  exec env PHASE28_NETNS=1 "$SALSA_UNSHARE" --map-current-user --net --keep-caps bash "$0" "$@"
fi
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"
[[ -x $DEV ]] || fail "$DEV is missing (gate 00's build.release check builds it)"
trap salsa_stop EXIT
NETEM="delay 20ms loss 1%"

ip link set lo up
# shellcheck disable=SC2086  # netem's options are several words
tc qdisc add dev lo root netem $NETEM >&2 || fail "tc couldn't add netem to lo in the namespace"
tc qdisc show dev lo | grep -q 'netem' || fail "lo has no netem qdisc: $(tc qdisc show dev lo)"

salsa_start --config "$REPO_ROOT/checks/00-walking-skeleton/hello.toml" >&2
# timed TRANSPORT: 200 round trips over it; prints its rtt_ms. A median under 38 ms means the
# link wasn't the emulated one.
timed() {
  local out
  out=$("$DEV" probe hello --url "$SALSA_SWP" --insecure --target hello --count 200 --transport "$1" --json) ||
    fail "salsa-dev probe hello over $1 failed on the emulated link"
  jq -e --arg t "$1" '.transport == $t and .count == 200 and (.rtt_ms.p50 | type == "number")
    and (.rtt_ms.p95 | type == "number")' <<<"$out" >/dev/null || fail "unexpected probe output over $1: $out"
  jq -e '.rtt_ms.p50 >= 38' <<<"$out" >/dev/null ||
    fail "over $1 the median round trip is $(jq -r .rtt_ms.p50 <<<"$out") ms: netem's 40 ms isn't in the path"
  jq -c .rtt_ms <<<"$out"
}
wss=$(timed wss)
wt=$(timed webtransport)
salsa_stop >&2 || fail "salsa serve didn't stop cleanly"
trap - EXIT
jq -n --arg netem "$NETEM" --argjson wss "$wss" --argjson wt "$wt" '{netem: $netem, wss: $wss, webtransport: $wt}'
