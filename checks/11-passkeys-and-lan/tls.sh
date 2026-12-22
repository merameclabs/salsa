#!/usr/bin/env bash
# Gate 11: [tls], black-box, on loopback.
# - Config errors exit 1 through the edge, naming the key or the file: a missing key, a missing
#   file, a key file others may read, a key that isn't the certificate's, a file with no
#   certificate, one with no key, a certificate that doesn't cover --public-url's host, and an
#   unknown key.
# - Login mode serves the configured certificate: curl verifies it for salsa.test against the
#   test CA, the served leaf's SHA-256 is the file's, the edge logs it, and no self-signed
#   certificate is made.
# - --dev serves it too.
set -euo pipefail
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"
trap login_cleanup EXIT

test_cert "$W/a" "$LAN_HOST"
A_CA=$CERT_CA A_CERT=$CERT_FILE A_KEY=$CERT_KEY A_SHA=$CERT_SHA256
test_cert "$W/b" other.test
B_CERT=$CERT_FILE B_KEY=$CERT_KEY
[[ $(stat -c %a "$A_KEY") == 600 ]] || fail "salsa-dev testenv cert's key file is mode $(stat -c %a "$A_KEY"), want 600"

PORT=$(held_port)
PUBLIC=https://$LAN_HOST:$PORT
# Refused before they serve: on a port of their own, not the one held for the good start's.
login=(--listen 127.0.0.1:0 --public-url "$PUBLIC")

bad() { # NAME TEXT TLS-TABLE: login mode with this [tls] exits 1, and its stderr has TEXT
  fake_oidc "$W/$1.toml" "$3"
  serve_rc "$1" "${login[@]}" --config "$W/$1.toml"
  want_err "$1" 1 "$2"
}
tls() { # CERT KEY [EXTRA LINE]
  printf '[tls]\ncert_file = "%s"\nkey_file = "%s"\n%s' "$1" "$2" "${3:-}"
}

bad cert-only key_file "$(printf '[tls]\ncert_file = "%s"\n' "$A_CERT")"
bad key-only cert_file "$(printf '[tls]\nkey_file = "%s"\n' "$A_KEY")"
bad missing "$W/none.pem" "$(tls "$W/none.pem" "$A_KEY")"
cp "$A_KEY" "$W/open-key.pem"
chmod 644 "$W/open-key.pem"
bad key-mode "chmod 600" "$(tls "$A_CERT" "$W/open-key.pem")"
bad mismatch "doesn't match" "$(tls "$A_CERT" "$B_KEY")"
bad no-cert "holds no certificate" "$(tls "$A_KEY" "$A_KEY")"
cp "$A_CERT" "$W/cert-as-key.pem"
chmod 600 "$W/cert-as-key.pem"
bad no-key "holds no private key" "$(tls "$A_CERT" "$W/cert-as-key.pem")"
bad other-host "isn't valid for $LAN_HOST" "$(tls "$B_CERT" "$B_KEY")"
bad unknown ca_file "$(tls "$A_CERT" "$A_KEY" "ca_file = \"$A_CA\"")"

# Login mode serves the configured certificate.
fake_oidc "$W/good.toml" "$(tls "$A_CERT" "$A_KEY")"
lan_resolve "$PORT" 127.0.0.1
serve_at "127.0.0.1:$PORT" "$W/good.toml"
body=$(curl -sS --cacert "$A_CA" "https://$LAN_HOST:$PORT/healthz") ||
  fail "curl didn't verify the configured certificate for $LAN_HOST against its CA"
[[ $body == ok ]] || fail "/healthz answered '$body'"
[[ $(served_sha256 127.0.0.1 "$PORT" "$LAN_HOST") == "$A_SHA" ]] || fail "the served leaf isn't $A_CERT's"
log_has 'serving the configured certificate' "$A_SHA" ||
  fail "no 'serving the configured certificate' line with sha256 $A_SHA: $(tail -n 20 "$LOG_FILE")"
[[ ! -e $STATE/tls/cert.pem ]] || fail "the edge made a self-signed certificate with [tls] set"
if log_has 'serving beyond loopback'; then fail "a loopback listener logged the beyond-loopback warning"; fi
req GET /api/v1/me -H 'Sec-Fetch-Site: same-origin'
[[ $HTTP_STATUS == 401 ]] || fail "GET /api/v1/me answered $HTTP_STATUS without a session, want 401"
salsa_stop || fail "salsa serve didn't stop cleanly"

# So does --dev.
tls "$A_CERT" "$A_KEY" >"$W/dev.toml"
dev_start "$W/dev.toml"
port=${SALSA_URL##*:}
[[ $(served_sha256 127.0.0.1 "$port" localhost) == "$A_SHA" ]] || fail "--dev doesn't serve the configured certificate"
salsa_stop || fail "salsa serve --dev didn't stop cleanly"
echo ok
