#!/usr/bin/env bash
# Gate 11: Salsa beyond loopback, in a private network namespace whose lo also has 10.200.0.1
# (netns.sh). Login mode listens on 0.0.0.0 with a configured certificate for salsa.test, and
# everything goes through 10.200.0.1:
# - the startup line says https://0.0.0.0:PORT;
# - the server presents the configured certificate, which curl verifies for salsa.test against
#   the test CA, and /healthz answers;
# - a request that names the address instead of the public host gets 421;
# - alice signs in through the test IdP, lists her target and runs a command over SWP.
set -euo pipefail
source "$REPO_ROOT/checks/11-passkeys-and-lan/netns.sh"
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"
trap login_cleanup EXIT

sshd_start
PORT=$(held_port 0.0.0.0)
PUBLIC=https://$LAN_HOST:$PORT
lan_resolve "$PORT" "$LAN_ADDR"
test_cert "$W/cert" "$LAN_HOST"
idp_start
login_config "$W/salsa.toml" "$(printf '[tls]\ncert_file = "%s"\nkey_file = "%s"' "$CERT_FILE" "$CERT_KEY")"
add_target dev-ssh ops
tcli grant user grant alice@example.test ops
want_rc grant 0
serve_at "0.0.0.0:$PORT" "$W/salsa.toml"
[[ $SALSA_URL == "https://0.0.0.0:$PORT" ]] || fail "the startup line's url is $SALSA_URL, want https://0.0.0.0:$PORT"

# The configured certificate, on the "LAN" address.
[[ $(served_sha256 "$LAN_ADDR" "$PORT" "$LAN_HOST") == "$CERT_SHA256" ]] ||
  fail "the server on $LAN_ADDR:$PORT doesn't present the configured certificate"
body=$(curl -sS --cacert "$CERT_CA" "https://$LAN_HOST:$PORT/healthz") ||
  fail "curl didn't verify the configured certificate for $LAN_HOST on $LAN_ADDR"
[[ $body == ok ]] || fail "/healthz answered '$body'"
log_has 'serving the configured certificate' "$CERT_SHA256" || fail "no 'serving the configured certificate' line"
if log_has 'serving beyond loopback'; then fail "warned about the self-signed certificate with [tls] set"; fi

# The Host check: the address isn't where Salsa answers.
code=$(curl -sS -k -o /dev/null -w '%{http_code}' -H 'Sec-Fetch-Site: same-origin' "https://$LAN_ADDR:$PORT/api/v1/me")
[[ $code == 421 ]] || fail "a request to https://$LAN_ADDR:$PORT/api/v1/me answered $code, want 421"

# A sign-in and a terminal session, through the address.
J=$W/alice.jar
sign_in "$J" alice@example.test
[[ $(targets_of "$J") == '["dev-ssh"]' ]] || fail "alice's targets over $LAN_ADDR: $(targets_of "$J")"
probe "$J" --resolve "$RESOLVE" --target dev-ssh --cmd 'echo lan-ok' --dump-diffs "$W/diffs" >"$W/probe.out" 2>&1 ||
  fail "the session over $LAN_ADDR failed: $(tail -c 400 "$W/probe.out")"
grep -q lan-ok "$W/diffs" || fail "the session's output has no lan-ok"
salsa_stop || fail "salsa serve didn't stop cleanly"
echo ok
