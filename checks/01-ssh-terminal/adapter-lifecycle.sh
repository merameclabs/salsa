#!/usr/bin/env bash
# Gate 01: an open session runs in its own adapter process, a child of `salsa serve`, and that
# process exits within 3 s after the client closes the session. (A dropped connection lingers
# for resume, so this check uses Close, which ends the session.)
set -euo pipefail
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"
trap cleanup EXIT

sshd_start
write_config "$GATE_TMP/good.toml" "$SSHD_HOSTKEY"
salsa_start --config "$GATE_TMP/good.toml"
adapters() { pgrep -P "$SALSA_PID" -f adapter || true; }

"$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh --open-then-close --hold-ms 2000 &
probe=$!
seen=""
for ((i = 0; i < 150; i++)); do # the session should be open within 1.5 s
  seen=$(adapters)
  [[ -n $seen ]] && break
  sleep 0.01
done
[[ -n $seen ]] || fail "no adapter child process appeared while the session was open"
wait "$probe" || fail "the probe failed to open and close a session"

for ((i = 0; i < 300; i++)); do # gone within 3 s
  [[ -z $(adapters) ]] && break
  sleep 0.01
done
if [[ -n $(adapters) ]]; then
  ps -o pid,stat,args -p "$(adapters | paste -sd, -)" >&2 || true
  fail "adapter processes remained 3 s after the session was closed"
fi
echo ok
