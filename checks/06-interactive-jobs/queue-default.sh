#!/usr/bin/env bash
# Gate 06: the default max_sessions, 10, against OpenSSH's default MaxSessions, also 10: a
# session runs nine jobs at once and queues the rest. max_sessions outside 2–256 is a config
# error.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env
open_session

jobs=()
for i in $(seq 11); do
  run_job '{"cmd":"sleep 3","login":false,"yield_ms":0}'
  jobs+=("$J")
  want=running
  if ((i > 9)); then want=queued; fi
  [[ $ST == "$want" ]] || fail "job $i is $ST, want $want"
done
write_job '{"yield_ms":15000}' "${jobs[10]}"
for j in "${jobs[@]}"; do
  write_job '{"yield_ms":0}' "$j"
  jq -e '.status == "exited" and .exit_code == 0' "$RESP" >/dev/null || fail "job $j: $(cat "$RESP")"
done

for v in 1 257 '"10"'; do
  { target_toml x 1 "$SSHD_HOSTKEY"; printf 'max_sessions = %s\n' "$v"; } >"$W/bad.toml"
  rc=0
  timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/bad-state" --config "$W/bad.toml" \
    >/dev/null 2>"$W/bad.err" </dev/null || rc=$?
  [[ $rc != 0 && $rc != 124 ]] || fail "salsa serve took max_sessions = $v (exit $rc)"
  grep -q max_sessions "$W/bad.err" || fail "the error for max_sessions = $v doesn't name it: $(cat "$W/bad.err")"
done
echo ok
