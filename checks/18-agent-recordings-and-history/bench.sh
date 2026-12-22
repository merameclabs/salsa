#!/usr/bin/env bash
# Gate 18's bench: a release `salsa serve --dev` with the test sshd. dev-ssh has a vault secret, so
# every job's output is masked.
# - agent_durable_ms: 50 warm shell_run calls (`echo`) on one agent session; for each, the time from
#   its response until the dev recording endpoint shows nothing pending (polled every 5 ms).
# - agent_recorded_mb_s and agent_lost: a job printing exactly 64,000,000 bytes of base64; those
#   bytes over the time from the request until durable_output_bytes has grown by them with nothing
#   pending, and lost_records then.
# - history_ms: a terminal session floods `seq 1 2000000` (about 15 MB) and holds; 10 requests for
#   the first 1,000 lines of the newest gap whose marker its client holds.
# Prints one JSON object on stdout: {"agent_durable_ms": {n, p50, p95, max}, "agent_recorded_mb_s",
# "agent_lost", "history_ms": {n, p50, p95, max}}.
set -euo pipefail
source "$REPO_ROOT/checks/18-agent-recordings-and-history/lib.sh"
trap 'rm -rf "${SPOOL:-/nonexistent}"; cleanup18' EXIT
# The JSON goes to stdout, which the gate keeps; everything else to stderr.
exec 3>&1 1>&2

agent_serve bench
new_value "$W/secret"
vset s1 "$STATE" bench-secret "$W/secret" --target dev-ssh
want_rc s1 0
ar_open o1 phase18-bench
for i in 1 2 3; do
  ar_act warm "POST" "/sessions/$HANDLE/jobs" '{"cmd": "true", "login": false}'
  arj warm '.status == 201' >/dev/null || fail "a warm-up call: $(cat "$W/warm.json")"
done
ar durable "$HANDLE" "$ASID" 50 >"$W/durable.json" || fail "the durable loop failed"
ar flood "$HANDLE" "$ASID" 64000000 >"$W/flood.json" || fail "the 64 MB job failed"
rm -rf "$SPOOL"

saved_sb() { [[ -s $W/$1/sb.json ]]; }
term_bg hb '{"wait_prompt": true}' "$(ty "seq 1 2000000; printf 'X-%s\n' DONE")" "$(waitfor X-DONE 120000)" \
  '{"sleep_ms": 1000}' '{"scrollback": "sb"}' '{"sleep_ms": 120000}'
until_ok 150 saved_sb hb || fail "the flood's probe saved no scrollback: $(tail -c 600 "$W/hb/probe.err")"
read -r F N _ < <(gap_of hb)
ar lines-bench "$URL" "$SID" "$F" "$((N < 1000 ? N : 1000))" 10 >"$W/history.json" || fail "the lines requests failed"
jq -n --slurpfile d "$W/durable.json" --slurpfile f "$W/flood.json" --slurpfile h "$W/history.json" \
  '{agent_durable_ms: $d[0], agent_recorded_mb_s: $f[0].mb_s, agent_lost: $f[0].lost_records, history_ms: $h[0]}' >&3
