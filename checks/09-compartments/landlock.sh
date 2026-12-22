#!/usr/bin/env bash
# Gate 09: Landlock and the dev probe. Through POST /api/dev/sessions/{id}/probe, a live adapter
# reads no file at all: it has no key file, and logs in with a certificate for a key in its memory.
# The system's files, the config, the user CA's key and its .pub, the dev principal's key
# (dev-agent-key.pem), the edge's TLS key and the test sshd's trust files are EACCES, and so is
# writing a file. Signals to the supervisor, the edge, the dialer and another adapter are EPERM.
# The adapter keeps working, and the probe endpoint refuses what it should.
set -euo pipefail
source "$REPO_ROOT/checks/09-compartments/lib.sh"
trap jobs_cleanup EXIT

sshd_start
# shellcheck disable=SC2034  # gate 05's jobs_cleanup (target_kill) reads it
TARGET_HOME=$SSHD_DIR/home
{
  target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
  target_toml other "$SSHD_PORT" "$SSHD_HOSTKEY"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
serve_env

hold_terminal T 30000
api POST /sessions '{"target":"other"}'
expect 201
H=$(jq -r .handle "$RESP")
A2=""
for p in $(tree_role adapter); do
  if [[ $p != "$T_PID" ]]; then A2=$p; fi
done
[[ -n $A2 ]] || fail "the agent session has no adapter"
E=$(tree_role edge)
D=$(tree_role dialer)

probe() { # WANT KEY=VALUE...: WANT is ok or an errno name
  local want=$1 body
  shift
  body=$(probe_body "$@")
  dev_probe "$T_SID" "$body"
  [[ $HTTP_STATUS == 200 ]] || fail "probe $body: HTTP $HTTP_STATUS, want 200: $(head -c 300 "$RESP")"
  if [[ $want == ok ]]; then
    jq -e '.ok == true' "$RESP" >/dev/null || fail "probe $body: $(cat "$RESP"), want ok"
  else
    jq -e --arg e "$want" '.ok == false and .errno == $e' "$RESP" >/dev/null ||
      fail "probe $body: $(cat "$RESP"), want $want"
  fi
}

probe EACCES op=read path=/etc/passwd
probe EACCES op=read "path=$W/salsa.toml"
probe EACCES op=read "path=$SALSA_STATE/keys/ssh-user-ca"
probe EACCES op=read "path=$SALSA_STATE/keys/ssh-user-ca.pub"
probe EACCES op=read "path=$SALSA_STATE/dev-agent-key.pem"
probe EACCES op=read "path=$SALSA_STATE/tls/key.pem"
probe EACCES op=read "path=$SSHD_CA_KEYS"
probe EACCES op=read "path=$SSHD_DIR/ssh_host_ed25519_key"
probe EACCES op=write "path=$W/landlock-probe"
[[ ! -e $W/landlock-probe ]] || fail "the adapter created $W/landlock-probe"
probe EACCES op=write "path=/tmp/salsa-landlock-probe-$$"
[[ ! -e /tmp/salsa-landlock-probe-$$ ]] || fail "the adapter created a file in /tmp"
for target in "$SALSA_PID" "$E" "$D" "$A2"; do
  probe EPERM op=signal "pid=$target"
done

# The adapter lives on, and so does the other session.
alive "$T_PID" || fail "the terminal session's adapter died during the probes"
api POST "/sessions/$H/jobs" '{"cmd":"echo other-ok"}'
expect 201

# The endpoint's own refusals.
body=$(probe_body op=read path=/etc/passwd)
dev_probe s-000000000000000000000000 "$body"
[[ $HTTP_STATUS == 404 ]] || fail "a probe of an unknown session: HTTP $HTTP_STATUS, want 404"
dev_probe "$T_SID" '{"op":"bogus"}'
[[ $HTTP_STATUS == 400 ]] || fail "an unknown op: HTTP $HTTP_STATUS, want 400"
dev_probe "$T_SID" '[1]'
[[ $HTTP_STATUS == 400 ]] || fail "a body that isn't an object: HTTP $HTTP_STATUS, want 400"
AUTH=none dev_probe "$T_SID" "$body"
[[ $HTTP_STATUS == 401 ]] || fail "a probe without the token: HTTP $HTTP_STATUS, want 401"
ORIGIN=https://evil.example dev_probe "$T_SID" "$body"
[[ $HTTP_STATUS == 403 ]] || fail "a probe from a foreign Origin: HTTP $HTTP_STATUS, want 403"
echo ok
