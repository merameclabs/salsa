#!/usr/bin/env bash
# Gate 06: api/openapi.json against the live API (openapi.py live). The test sshd allows 3 sessions
# per connection; dev-ssh has max_sessions 3 (two job slots), and dev-ssh-misconf claims 5, more
# than the sshd allows, so its third job slot is refused (503).
# Every operation's 429 comes from a second server, whose dev agent may make one call a minute:
# openapi.py's last step makes that call there, and the next one could be answered only a minute
# after it, so the step doesn't depend on how fast the machine makes its calls. The flows' server
# gives its dev agent the most calls [limits] takes, so the corpus and the flows (over 1,600 calls)
# never meet the budget. One server with one budget would have to hold the flows without what it
# refilled while they ran, and be spent by the last step faster than it refilled: 30 calls a second
# at 1800 a minute. On an idle machine little refills, and at a load of 9 to 11, where a call's
# headers (a `salsa-dev` process each) take longer than a thirtieth of a second, 2000 calls never
# emptied it.
# An x11vnc testenv (`salsa-dev testenv vnc`, 1024 x 768, no password) is the target dev-vnc, for
# a desktop session's observe and act.
# [sandboxes] lists the domain *.sbx.invalid, so the dev agent's registrations under it are
# accepted (201, 200, then 409 at the cap) and others refused (403); none is dialed.
# [embed] names the dev principal, so embed_ticket mints a ticket for dev-ssh (200); its one
# origin is a port nothing serves, and no SWP connection uses the tickets.
# The dev principal is an admin in --dev, so openapi.py's admin flows write a target and a secret
# (bound to that target alone, never dialed) and delete both. Its people flows write one user into
# salsa.db (--dev has no sign-in) and give it a role, then none. Its recordings flows open an
# agent session of their own, and flip a bit of its recording's file and back.
set -euo pipefail
source "$GATE_DIR/lib.sh"
VNC_OUT=$W/vnc.json
VNC_PID=""
LIMITED_PID=""
stop() { # PID...
  local pid
  for pid; do
    [[ -n $pid ]] || continue
    kill -TERM "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
}
trap 'stop "$VNC_PID" "$LIMITED_PID"; jobs_cleanup' EXIT
# The limit's server, before the test sshd is there to be told of its user CA: it dials nothing.
printf '[limits]\ncalls_per_minute = 1\n' >"$W/limited.toml"
salsa_start --config "$W/limited.toml"
LIMITED_PID=$SALSA_PID
LIMITED_STATE=$SALSA_STATE
"$DEV" testenv vnc --json >"$VNC_OUT" 2>"$VNC_OUT.err" &
VNC_PID=$!
for ((i = 0; i < 1500; i++)); do # up to 15 s: Xvfb, the xterm and x11vnc start one by one
  jq -e .port "$VNC_OUT" >/dev/null 2>&1 && break
  alive "$VNC_PID" || fail "salsa-dev testenv vnc exited early: $(tail -c 400 "$VNC_OUT.err")"
  sleep 0.01
done
jq -e .port "$VNC_OUT" >/dev/null 2>&1 || fail "salsa-dev testenv vnc printed no JSON within 15 s"
ENV06_TOML=$'[limits]\ncalls_per_minute = 100000\n\n[sandboxes]\ndomains = ["*.sbx.invalid"]\n\n[embed]\norigins = ["http://localhost:9"]\nprincipals = ["dev"]\n\n'$(printf '[[target]]\nname = "dev-vnc"\nkind = "vnc"\nhost = "127.0.0.1"\nport = %s\n' "$(jq -r .port "$VNC_OUT")")
env06 3 3 5
python3 -I "$GATE_DIR/openapi.py" live "$REPO_ROOT/api/openapi.json" "$SALSA_STATE" "$LIMITED_STATE"
