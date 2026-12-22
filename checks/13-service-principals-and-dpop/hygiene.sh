#!/usr/bin/env bash
# Gate 13: hygiene. At RUST_LOG=debug, in both modes, after tokens (issued and refused), requests
# (accepted and refused: a replay, a stolen token), salsa exec and salsa mcp:
# no access token, client assertion or DPoP proof that the run sent or got, and no line of a
# private key, is in the server's log, stdout, salsa.db or anything else in its state directory,
# dev-agent-key.pem excepted.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap login_cleanup EXIT
export RUST_LOG=debug W REPO_ROOT SALSA_BIN

key_lines() { # FILE: remembers a PEM key's base64 lines
  local l
  while IFS= read -r l; do
    [[ $l == -----* || -z $l ]] || seen "$l"
  done <"$1"
}

work() { # AF
  local af=$1 s=$URL/api/v1/sessions
  tok t-ok "$af"
  answered t-ok 200
  tok t-aud "$af" --aud https://example.test/oauth/token
  answered t-aud 401 invalid_client
  tok t-noproof "$af" --proof none
  answered t-noproof 400 invalid_dpop_proof
  hdrs h-ok "$af" GET "$s"
  call h-ok GET "$s" "$H"
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS"
  call h-again GET "$s" "$H"
  [[ $HTTP_STATUS == 401 ]] || fail "a replay answered $HTTP_STATUS"
  hdrs h-stolen "$af" GET "$s" --token "$TOKEN" --proof-key "$W/thief.pem"
  call h-stolen GET "$s" "$H"
  [[ $HTTP_STATUS == 401 ]] || fail "a stolen token answered $HTTP_STATUS"
  acli e "$af" exec dev-ssh -- true
  want_rc e 0
  log_has 'token issued' || fail "no 'token issued' log line"
  log_has 'request refused' || fail "no 'request refused' log line"
}

login_mode
principal ci ops
principal ci2 ops
principal labbot lab
tcli k-stranger principal keygen "$W/stranger.pem"
want_rc k-stranger 0
agent_file "$W/stranger.json" "$URL" ci "$W/stranger.pem" "$CA"
work "$W/ci.json"
python3 -I "$GATE_DIR/mcp_agents.py" login "$W/ci.json" "$W/ci2.json" "$W/labbot.json" \
  "$W/stranger.json" >/dev/null || fail "the salsa mcp probes failed"
for k in ci ci2 labbot stranger thief; do key_lines "$W/$k.pem"; done
salsa_stop || fail "login mode didn't stop cleanly"
no_secrets "$STATE"

dev_mode
work "$AF"
python3 -I "$GATE_DIR/mcp_agents.py" dev "$STATE" >/dev/null || fail "salsa mcp --state-dir failed"
key_lines "$STATE/dev-agent-key.pem"
salsa_stop || fail "dev mode didn't stop cleanly"
no_secrets "$STATE" --exclude dev-agent-key.pem
echo ok
