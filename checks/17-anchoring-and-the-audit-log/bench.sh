#!/usr/bin/env bash
# Gate 17's bench: a release `salsa serve --dev` with the test sshd and a webhook witness
# (witness.py). Four terminal sessions run in parallel, each printing a line every 100 ms for 30 s,
# so each seals a segment about every 250 ms. Meanwhile anchor.py polls each session's dev recording
# endpoint every 50 ms for when its segments became durable. After a 7 s wait, anchor.py reads the
# anchor log and what the webhook received. Prints one JSON object on stdout: anchor_delay_ms and
# witness_delay_ms ({n, p50, p95, max}), unanchored, unwitnessed, and the counts of sessions,
# segments and anchors.
set -euo pipefail
source "$REPO_ROOT/checks/17-anchoring-and-the-audit-log/lib.sh"
trap cleanup17 EXIT
# The JSON goes to stdout, which the gate keeps; everything else to stderr.
exec 3>&1 1>&2

witness_up hook
rec_serve bench "$(whook hook "$HOOK_URL" "$HOOK_CA")"
LOOP="for i in \$(seq 1 300); do echo line-\$i; sleep 0.1; done; printf 'BENCH-%s\n' DONE"
sids=()
for k in 1 2 3 4; do
  term_bg "b$k" '{"wait_prompt": true}' "$(ty "$LOOP")" "$(waitfor BENCH-DONE 60000)" "$(ty exit)" '{"wait_closed": true}'
  sids+=("$SID")
done
anc bench-poll "$URL" "$W/durable.jsonl" 90 "${sids[@]}" || fail "polling the sessions' recordings failed"
for p in "${BGS[@]}"; do
  wait "$p" || fail "a bench session failed: $(tail -c 400 "$W"/b*/probe.err)"
done
sleep 7
anc bench-stats "$W/durable.jsonl" "$(alog)" "$HOOK_DIR/received.jsonl" >"$W/bench.json" ||
  fail "anchor.py bench-stats failed"
cat "$W/bench.json" >&3
