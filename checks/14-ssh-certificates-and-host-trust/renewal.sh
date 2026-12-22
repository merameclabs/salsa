#!/usr/bin/env bash
# Gate 14: renewal before expiry, time-compressed. With [ssh] cert_ttl_s = 9, certificates renew
# every 3 s:
# - an agent session idle for 16 s gets at least 4 renewals after its first certificate, each
#   1.9–4.5 s after the last and before its valid_before, each valid for 8–10.5 s, with new serials
#   and the same key; then it still runs a job, long after its first certificate expired;
# - a terminal session held 8 s gets at least 2 renewals;
# - once a session is closed, no certificate is issued for it;
# - cert_ttl_s 5, 3601 and "9", and an unknown [ssh] key, are refused at start; 6 and 3600 start.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT

session_of_handle() { # HANDLE: the session id of `agent session open`
  loglines 'agent session open' | jq -r --arg h "$1" 'select(.handle == $h) | .session' | tail -n 1
}

sshd_up a
allow a dev-ssh
{
  printf '[ssh]\ncert_ttl_s = 9\n\n'
  ttable dev-ssh a pin
} >"$W/fast.toml"
devserve "$W/r" "$W/fast.toml"
trust a "$W/r"

# An agent session, idle for 16 s.
rest open POST /sessions '{"target":"dev-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "POST /sessions: HTTP $HTTP_STATUS: $(head -c 300 "$W/open.body")"
HANDLE=$(jq -r .handle "$W/open.body")
has_session() { [[ -n $(session_of_handle "$HANDLE") ]]; }
until_ok 5 has_session || fail "no 'agent session open' line for $HANDLE"
SID=$(session_of_handle "$HANDLE")
sleep 16
rest job POST "/sessions/$HANDLE/jobs" '{"cmd":"echo still-ok"}'
[[ $HTTP_STATUS == 201 ]] || fail "a job 16 s in: HTTP $HTTP_STATUS: $(head -c 300 "$W/job.body")"
jq -e '.status == "exited" and (.head | contains("still-ok"))' "$W/job.body" >/dev/null ||
  fail "the job 16 s in: $(head -c 300 "$W/job.body")"
loglines 'ssh certificate issued' | python3 -I "$C14/renewals.py" "$SID" agent 9 4

# A terminal session, held 8 s.
"$DEV" probe term --url "$SWP" --insecure --target dev-ssh --open-then-close --hold-ms 8000 >"$W/term.out" 2>&1 ||
  fail "the terminal session failed: $(tail -c 300 "$W/term.out")"
TSID=$(loglines 'ssh certificate issued' | jq -r 'select(.kind == "terminal") | .session' | head -n 1)
[[ -n $TSID ]] || fail "no 'ssh certificate issued' line for a terminal session"
loglines 'ssh certificate issued' | python3 -I "$C14/renewals.py" "$TSID" terminal 9 2

# Closing ends the renewals: nothing is issued for the session from a second after its DELETE.
rest close DELETE "/sessions/$HANDLE"
[[ $HTTP_STATUS == 204 || $HTTP_STATUS == 200 ]] || fail "DELETE /sessions/$HANDLE: HTTP $HTTP_STATUS"
closed=$(date +%s.%N) # wall clock: held against the log lines' t, which are on it
sleep 6
late=$(loglines 'ssh certificate issued' |
  jq -c --arg s "$SID" --argjson c "$closed" 'select(.session == $s and .t > $c + 1)')
[[ -z $late ]] || fail "certificates were issued for $SID after it was closed: $late"
salsa_stop || fail "salsa serve didn't stop cleanly"

# The bounds of cert_ttl_s, and [ssh]'s keys.
n=0
for v in 5 3601 '"9"'; do
  n=$((n + 1))
  printf '[ssh]\ncert_ttl_s = %s\n' "$v" >"$W/ttl$n.toml"
  serve_rc "ttl$n" --dev --listen 127.0.0.1:0 --config "$W/ttl$n.toml"
  want_err "ttl$n" 1 cert_ttl_s
done
printf '[ssh]\ncert_ttl = 9\n' >"$W/unknown.toml"
serve_rc unknown --dev --listen 127.0.0.1:0 --config "$W/unknown.toml"
want_err unknown 1 cert_ttl
for v in 6 3600; do
  printf '[ssh]\ncert_ttl_s = %s\n' "$v" >"$W/ok$v.toml"
  devserve "$W/ok$v" "$W/ok$v.toml"
  salsa_stop || fail "salsa serve with cert_ttl_s = $v didn't stop cleanly"
done
echo ok
