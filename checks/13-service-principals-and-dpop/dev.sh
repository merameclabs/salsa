#!/usr/bin/env bash
# Gate 13: --dev's principal and its files, and the end of the dev token.
# - At start, a dev-api.json left from an earlier build is deleted; dev-agent.json and
#   dev-agent-key.pem have exactly their fields and form, each 0600; the log has `dev principal
#   ready` with the key's thumbprint.
# - salsa exec works with no setup, by --state-dir and by $SALSA_STATE_DIR, and through a copy of
#   the files elsewhere; --agent-file beats SALSA_AGENT_FILE, which beats the dev file, and an empty
#   SALSA_AGENT_FILE counts as unset; salsa mcp --state-dir works (mcp_agents.py).
# - A restart makes a new key: the files change, and the old key is invalid_client.
# - Login mode writes neither file.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap login_cleanup EXIT
export W REPO_ROOT SALSA_BIN

dcli() { # NAME ARGS...: salsa ARGS…, with no agent file in the environment
  local name=$1
  shift
  RC=0
  env -u SALSA_AGENT_FILE -u SALSA_STATE_DIR "$SALSA_BIN" "$@" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
}

# A stale dev-api.json is deleted at start.
mkdir -p "$W/dev"
printf '{"url":"https://127.0.0.1:1","token":"%s"}\n' "$(printf '0%.0s' $(seq 64))" >"$W/dev/dev-api.json"
dev_mode
[[ ! -e $STATE/dev-api.json ]] || fail "salsa serve --dev left a stale dev-api.json"

# The files.
K=$STATE/dev-agent-key.pem
for f in "$AF" "$K"; do
  [[ $(stat -c %a "$f") == 600 ]] || fail "$f has mode $(stat -c %a "$f"), want 600"
done
jq -e --arg url "$URL" '(keys == ["ca_file", "key_file", "principal", "url"]) and .url == $url
  and .principal == "dev" and .key_file == "dev-agent-key.pem" and .ca_file == "tls/cert.pem"' "$AF" >/dev/null ||
  fail "dev-agent.json is $(cat "$AF")"
[[ $(head -n 1 "$K") == '-----BEGIN PRIVATE KEY-----' ]] || fail "dev-agent-key.pem isn't PKCS#8 PEM"
tcli jwk principal keygen "$K"
want_rc jwk 0
JKT=$(python3 -I -c '
import base64, hashlib, json, sys
j = json.load(open(sys.argv[1]))
c = json.dumps({"crv": j["crv"], "kty": j["kty"], "x": j["x"], "y": j["y"]}, separators=(",", ":"))
print(base64.urlsafe_b64encode(hashlib.sha256(c.encode()).digest()).decode().rstrip("="))' "$W/jwk.out")
log_has 'dev principal ready' "$JKT" || fail "no 'dev principal ready' log line with the key's thumbprint $JKT"

# No setup: --state-dir, $SALSA_STATE_DIR, and a copy of the files elsewhere.
dcli a1 exec --state-dir "$STATE" dev-ssh -- echo ok
want_rc a1 0
[[ $(cat "$W/a1.out") == ok ]] || fail "salsa exec --state-dir printed $(cat "$W/a1.out")"
RC=0
env -u SALSA_AGENT_FILE SALSA_STATE_DIR="$STATE" "$SALSA_BIN" exec dev-ssh -- echo ok >"$W/a2.out" 2>"$W/a2.err" \
  </dev/null || RC=$?
want_rc a2 0
mkdir -p "$W/copy/tls"
cp -p "$AF" "$K" "$W/copy/"
cp -p "$STATE/tls/cert.pem" "$W/copy/tls/"
dcli a3 exec --agent-file "$W/copy/dev-agent.json" dev-ssh -- true
want_rc a3 0

# Precedence: --agent-file, then SALSA_AGENT_FILE (unless empty), then the dev file.
RC=0
SALSA_AGENT_FILE=$W/none.json "$SALSA_BIN" exec --agent-file "$AF" dev-ssh -- true >"$W/p1.out" 2>"$W/p1.err" \
  </dev/null || RC=$?
want_rc p1 0
RC=0
SALSA_AGENT_FILE=$W/none.json "$SALSA_BIN" exec --state-dir "$STATE" dev-ssh -- true >"$W/p2.out" 2>"$W/p2.err" \
  </dev/null || RC=$?
want_rc p2 125
grep -q "^salsa: reading $W/none.json" "$W/p2.err" || fail "a missing SALSA_AGENT_FILE printed $(cat "$W/p2.err")"
RC=0
SALSA_AGENT_FILE='' "$SALSA_BIN" exec --state-dir "$STATE" dev-ssh -- true >"$W/p3.out" 2>"$W/p3.err" </dev/null || RC=$?
want_rc p3 0
dcli p4 exec --state-dir "$W/nothing" dev-ssh -- true
want_rc p4 125
grep -q 'salsa serve --dev' "$W/p4.err" || fail "a state directory without dev-agent.json printed $(cat "$W/p4.err")"

# salsa mcp finds the dev file.
env -u SALSA_AGENT_FILE python3 -I "$GATE_DIR/mcp_agents.py" dev "$STATE" || fail "salsa mcp --state-dir failed"

# A restart makes a new key, and the old one is refused.
mkdir -p "$W/old"
cp -p "$K" "$W/old/key.pem"
salsa_stop || fail "dev mode didn't stop cleanly"
dev_mode
cmp -s "$K" "$W/old/key.pem" && fail "a restart kept the dev key"
agent_file "$W/old.json" "$URL" dev "$W/old/key.pem" "$CA"
mark
tok old "$W/old.json"
answered old 401 invalid_client
refused token client signature
dcli a4 exec --state-dir "$STATE" dev-ssh -- echo again
want_rc a4 0
salsa_stop || fail "dev mode didn't stop cleanly"

# Login mode writes neither file.
login_mode
for f in dev-agent.json dev-agent-key.pem dev-api.json; do
  [[ ! -e $STATE/$f ]] || fail "login mode wrote $f"
done
echo ok
