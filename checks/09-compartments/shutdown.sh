#!/usr/bin/env bash
# Gate 09: shutdown with sessions open. SIGTERM stops salsa serve within 2 s with exit 0, and
# no process of its tree is left. Started in a session of its own, SIGINT to its process
# group, as a terminal's Ctrl-C sends, does the same: it reaches only the supervisor.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
trap jobs_cleanup EXIT

with_sessions() { # sets TREE: salsa serve and its children
  hold_terminal T 30000
  api POST /sessions '{"target":"dev-ssh"}'
  expect 201
  local h
  h=$(jq -r .handle "$RESP")
  api POST "/sessions/$h/jobs" '{"cmd":"echo up"}'
  expect 201
  mapfile -t TREE < <(
    echo "$SALSA_PID"
    children "$SALSA_PID"
  )
  ((${#TREE[@]} >= 5)) || fail "want salsa serve, an edge, a dialer and two adapters; found ${TREE[*]}"
}

jobs_env
with_sessions
salsa_stop || fail "salsa serve didn't exit 0 within 2 s of SIGTERM with sessions open"
gone_within 500 "${TREE[@]}" || fail "processes of its tree outlived salsa serve: ${TREE[*]}"

# Ctrl-C at a terminal: SIGINT to the foreground process group.
real=$SALSA_BIN
printf '#!/bin/sh\nexec setsid "%s" "$@"\n' "$real" >"$W/setsid-salsa"
chmod +x "$W/setsid-salsa"
SALSA_BIN=$W/setsid-salsa salsa_start --config "$W/salsa.toml"
serve_env
[[ $(stat_field "$SALSA_PID" 3) == "$SALSA_PID" ]] || fail "setsid didn't make salsa serve lead its own group"
with_sessions
pid=$SALSA_PID
t0=$(mono_ms)
kill -INT -- "-$pid"
while alive "$pid" && (($(mono_since "$t0") < 2000)); do sleep 0.01; done
if alive "$pid"; then fail "salsa serve was still running 2 s after SIGINT to its process group"; fi
rc=0
wait "$pid" || rc=$?
SALSA_PID=""
((rc == 0)) || fail "salsa serve exited $rc after SIGINT; want 0"
gone_within 500 "${TREE[@]}" || fail "processes of its tree outlived salsa serve: ${TREE[*]}"
echo ok
