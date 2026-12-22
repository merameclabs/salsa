#!/usr/bin/env bash
# Gate 10: dev mode and login mode, black-box.
# - Flag errors exit 2, and config errors exit 1 naming the table.
# - Login mode writes no dev-api.json and serves no dev routes. It writes no dev agent files either,
#   and its agent routes (/api/v1, /mcp) need a service principal's token: 401 without one, and GET
#   /mcp is 405.
# - The Host check (421), with /healthz exempt.
# - The dialer denies loopback targets in login mode unless [dialer] allow_loopback is set.
set -euo pipefail
source "$REPO_ROOT/checks/10-identity/lib.sh"
trap login_cleanup EXIT

# serve_rc NAME ARGS...: runs salsa serve with ARGS for at most 10 s; RC is its status.
serve_rc() {
  local name=$1
  shift
  RC=0
  timeout 10 "$SALSA_BIN" serve --state-dir "$W/st-$name" --web-root "$REPO_ROOT/web/dist" "$@" \
    >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  if grep -q '"event":"listening"' "$W/$name.out"; then fail "$name: salsa serve started: $(cat "$W/$name.out")"; fi
}
want_err() { # NAME RC TEXT
  [[ $RC == "$2" ]] || fail "$1: salsa serve exited $RC, want $2. stderr: $(tail -c 400 "$W/$1.err")"
  grep -qF -- "$3" "$W/$1.err" || fail "$1: stderr doesn't mention '$3': $(tail -c 400 "$W/$1.err")"
}

# Flag errors: exit 2.
serve_rc no-url --listen 127.0.0.1:0
want_err no-url 2 --public-url
serve_rc dev-url --dev --listen 127.0.0.1:0 --public-url https://localhost:1
want_err dev-url 2 --public-url
for url in http://salsa.test:1 http://127.0.0.1:1 https://localhost:1/x 'https://localhost:1/?a=b' 'https://localhost:1/#f' https://u@localhost:1; do
  serve_rc bad-url --listen 127.0.0.1:0 --public-url "$url"
  want_err bad-url 2 --public-url
done
# Plain HTTP is http://localhost on a loopback listener alone (the quick start's): beyond loopback
# it is refused.
for listen in 0.0.0.0:0 '[::]:0'; do
  serve_rc http-wide --listen "$listen" --public-url http://localhost:1
  want_err http-wide 2 'is plain HTTP, which salsa serve allows only on a loopback --listen'
done
# --dev stays loopback-only. Login mode may listen anywhere, and gate 11's serve.listen checks that.
serve_rc wide --dev --listen 0.0.0.0:0
[[ $RC == 2 ]] || fail "--dev on 0.0.0.0: exit $RC, want 2"

# Config errors: exit 1 through the edge, naming the table. [oidc] is optional in login mode.
umask 077
printf 'test-secret\n' >"$W/secret"
umask 022
oidc="[oidc]
issuer = \"https://127.0.0.1:9/dex\"
client_id = \"salsa\"
client_secret_file = \"$W/secret\""
target='[[target]]
name = "t"
kind = "ssh"
host = "127.0.0.1"
port = 22
user = "u"
host_key_sha256 = "SHA256:R5rP/6FhSz8C0UPf7ZfNM2/KxLPVSQBgzSlJvvO4kIg"'
login=(--listen 127.0.0.1:0 --public-url https://localhost:1)
conf() { printf '%s\n' "$@" >"$W/c.toml"; }

# Login mode starts with no --config, and with a config without [oidc]; people sign in with passkeys
# alone (gate 56's firstrun.sh checks the rest).
starts() { # NAME ARGS...: salsa serve with ARGS prints its listening line; then it is stopped
  local name=$1 pid i
  shift
  "$SALSA_BIN" serve --state-dir "$W/st-$name" --web-root "$REPO_ROOT/web/dist" "$@" \
    >"$W/$name.out" 2>"$W/$name.err" </dev/null &
  pid=$!
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    grep -q '"event":"listening"' "$W/$name.out" && break
    alive "$pid" || fail "$name: salsa serve exited: $(tail -c 400 "$W/$name.err")"
    sleep 0.01
  done
  grep -q '"event":"listening"' "$W/$name.out" || fail "$name: salsa serve didn't start within 10 s"
  kill -TERM "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}
starts no-config "${login[@]}"
conf ''
starts no-oidc "${login[@]}" --config "$W/c.toml"
conf "$oidc" '' "$target"
serve_rc target "${login[@]}" --config "$W/c.toml"
want_err target 1 'salsa target add'
for table in '[terminal]
osc52 = "deny"' '[secrets]
dev_file = "s.toml"' '[jobs]
ttl_s = 60'; do
  conf "$oidc" '' "$table"
  name=$(head -n 1 <<<"$table" | tr -d '[]')
  serve_rc "dev-table-$name" "${login[@]}" --config "$W/c.toml"
  want_err "dev-table-$name" 1 "$name"
done
# [[mcp.client]] was --dev's too, until login mode took it (an operator's wait cap per MCP client).
conf "$oidc" '' '[[mcp.client]]
name = "x"
max_wait_ms = 4000'
starts login-mcp-client "${login[@]}" --config "$W/c.toml"
conf "$oidc"
serve_rc dev-oidc --dev --listen 127.0.0.1:0 --config "$W/c.toml"
want_err dev-oidc 1 '[oidc]'
chmod 644 "$W/secret"
conf "$oidc"
serve_rc open-secret "${login[@]}" --config "$W/c.toml"
want_err open-secret 1 "$W/secret"
chmod 600 "$W/secret"
conf "${oidc/https:/http:}"
serve_rc http-issuer "${login[@]}" --config "$W/c.toml"
want_err http-issuer 1 issuer
conf "$oidc" 'scopes = ["email"]'
serve_rc no-openid "${login[@]}" --config "$W/c.toml"
want_err no-openid 1 scopes
conf "$oidc" '' '[login]' 'session_ttl_s = 10'
serve_rc short-ttl "${login[@]}" --config "$W/c.toml"
want_err short-ttl 1 session_ttl_s
# The edge starts while the IdP is down (127.0.0.1:9): it contacts it only at the first sign-in.
conf "$oidc"
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
login_start "$W/c.toml"
salsa_stop || fail "login mode didn't stop cleanly"

# Login mode: no dev-api.json or dev agent files, and no dev routes. The agent routes need a token.
rm -rf "$STATE"
login_env
for f in dev-api.json dev-agent.json dev-agent-key.pem; do
  [[ ! -e $STATE/$f ]] || fail "login mode wrote $f"
done
log_has 'dialer policy' 'loopback=allowed' || fail "no 'dialer policy … loopback=allowed' log line"
req GET /api/dev/sessions/s-000000000000000000000000/snapshot -H 'Sec-Fetch-Site: same-origin'
[[ $HTTP_STATUS == 404 ]] || fail "login mode answered $HTTP_STATUS on a dev snapshot, want 404"
req POST /api/dev/sessions/s-000000000000000000000000/probe -H 'Sec-Fetch-Site: same-origin' -d '{"op":"unshare"}'
[[ $HTTP_STATUS == 404 ]] || fail "login mode answered $HTTP_STATUS on the dev probe, want 404"
req GET /api/v1/sessions -H 'Sec-Fetch-Site: same-origin'
[[ $HTTP_STATUS == 401 ]] || fail "login mode answered $HTTP_STATUS on GET /api/v1/sessions without a token, want 401"
envelope unauthenticated
req GET /mcp -H 'Sec-Fetch-Site: same-origin'
[[ $HTTP_STATUS == 405 ]] || fail "login mode answered $HTTP_STATUS on GET /mcp, want 405"

# The Host check: a request for another authority is 421 naming the public URL; /healthz answers.
BASE=$SALSA_URL req GET /api/v1/me -H 'Sec-Fetch-Site: same-origin'
[[ $HTTP_STATUS == 421 ]] || fail "GET /api/v1/me at $SALSA_URL answered $HTTP_STATUS, want 421"
grep -qF "$PUBLIC" "$RESP" || fail "the 421 doesn't name $PUBLIC: $(head -c 300 "$RESP")"
BASE=$SALSA_URL req GET /
[[ $HTTP_STATUS == 421 ]] || fail "GET / at $SALSA_URL answered $HTTP_STATUS, want 421"
BASE=$SALSA_URL req GET /healthz
[[ $HTTP_STATUS == 200 && $(cat "$RESP") == ok ]] || fail "/healthz at $SALSA_URL answered $HTTP_STATUS"

# Without [dialer] allow_loopback, a target on 127.0.0.1 is denied by the loopback rule.
sign_in "$W/alice.jar" alice@example.test
probe "$W/alice.jar" --target dev-ssh --open-then-close >/dev/null ||
  fail "dev-ssh didn't open with allow_loopback"
salsa_stop || fail "login mode didn't stop cleanly"
printf '[oidc]\nissuer = "%s"\nclient_id = "%s"\nclient_secret_file = "%s"\nca_file = "%s"\n' \
  "$IDP_ISSUER" "$IDP_CLIENT" "$IDP_SECRET_FILE" "$IDP_CA" >"$W/strict.toml"
login_start "$W/strict.toml"
log_has 'dialer policy' 'loopback=denied' || fail "no 'dialer policy … loopback=denied' log line"
probe "$W/alice.jar" --target dev-ssh --expect-error target_denied ||
  fail "without allow_loopback, dev-ssh (127.0.0.1) wasn't target_denied"
log_has 'dial denied' 'rule="?loopback"?( |$)' || fail "no 'dial denied' log line with rule loopback"
echo ok
