#!/usr/bin/env bash
# Gate 28's measurements over WebTransport (`measure wt`), with the dev client, as gates 00, 12 and
# 02 measure over WSS:
# - `probe hello`: 200 Ping → Pong round trips on salsa serve --dev with gate 00's hello target;
# - `ticket bench`: 50 runs from the launch request to Welcome, on the same server;
# - `bench term`: echo and Ctrl-C latency, on a server and a test sshd of its own.
# Prints one JSON object on stdout; everything else goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"
[[ -x $DEV ]] || fail "$DEV is missing (gate 00's build.release check builds it)"
trap salsa_stop EXIT
T=(--transport webtransport)

salsa_start --config "$REPO_ROOT/checks/00-walking-skeleton/hello.toml" >&2
hello=$("$DEV" probe hello --url "$SALSA_SWP" --insecure --target hello --count 200 "${T[@]}" --json) ||
  fail "salsa-dev probe hello over WebTransport failed"
jq -e '.transport == "webtransport" and .count == 200
  and (.rtt_ms | (.p50 | type == "number") and (.p95 | type == "number"))' <<<"$hello" >/dev/null ||
  fail "unexpected probe output: $hello"
conn=$("$DEV" ticket bench --url "$SALSA_SWP" --insecure --target hello --count 50 "${T[@]}") ||
  fail "salsa-dev ticket bench over WebTransport failed"
jq -e '.transport == "webtransport" and .count == 50
  and (.connect_ms | (.p50 | type == "number") and (.p95 | type == "number"))' <<<"$conn" >/dev/null ||
  fail "unexpected bench output: $conn"
salsa_stop >&2 || fail "salsa serve didn't stop cleanly"
trap - EXIT

term=$("$DEV" bench term "${T[@]}" --json) || fail "salsa-dev bench term over WebTransport failed"
jq -e '.transport == "webtransport" and (.echo_ms | (.p50 | type == "number") and (.p95 | type == "number"))
  and (.ctrl_c_ms.p95 | type == "number")' <<<"$term" >/dev/null || fail "unexpected bench term output: $term"

jq -n --argjson hello "$hello" --argjson conn "$conn" --argjson term "$term" \
  '{ping_ms: $hello.rtt_ms, connect_ms: $conn.connect_ms, echo_ms: $term.echo_ms, ctrl_c_ms: $term.ctrl_c_ms}'
