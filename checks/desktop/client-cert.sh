#!/usr/bin/env bash
# A Salsa client follows its server from one certificate to the next, black-box
# (docs/design/security.md, "The Salsa client's trust in its server"): `salsa cert`'s files in
# [tls], replaced as an operator replaces them, with a restart of the server or a reload.
# - A client that runs through the change is linked again on its old pin, is told of the new
#   certificate, and pins it, and only it: its enrolment file has the new one, and a desktop opens.
# - A client that was off when the certificate was replaced follows when it comes back; everyone
#   else is shown the new certificate alone.
# - A thief of the old certificate and its key, answering in the server's place (cert_thief.py),
#   can't move a client that still trusts it to another certificate, and a client that has followed
#   sends it nothing.
# - A client that was off through the whole change (the server keeps the old certificate no more)
#   sends nothing, says to enrol again, and a new code brings it back as the same target.
# - `salsa cert`'s certificate near its end gives way to the one made to follow it, with no file
#   replaced: its authority vouches for that one too, and the client follows.
set -euo pipefail
source "$REPO_ROOT/checks/24-vnc-desktop/lib.sh"
CLIENT_BIN=${SALSA_CLIENT_BIN:-$REPO_ROOT/target/release/salsa-client}
CLIENT="" THIEF=""
cleanup_cert() {
  local p
  for p in $CLIENT $THIEF; do kill -TERM "$p" 2>/dev/null || true; done
  cleanup24
}
trap cleanup_cert EXIT
[[ -x $CLIENT_BIN ]] || fail "$CLIENT_BIN is missing (the build.release check builds it)"

# cert NAME: salsa cert's files for one name, in $W/NAME; sha NAME: the certificate's pin.
cert() { "$SALSA_BIN" cert salsa.home.example --out "$W/$1" >/dev/null; }
sha() { openssl x509 -in "$W/$1/cert.pem" -outform DER | sha256sum | cut -d' ' -f1; }
for c in one two three; do cert $c; done
printf '[tls]\ncert_file = "tls/cert.pem"\nkey_file = "tls/key.pem"\n' >"$W/salsa.toml"
use() { rm -rf "$W/tls" && cp -r "$W/$1" "$W/tls"; }
use one
export SALSA_LISTEN=127.0.0.1:$(held_port)
salsa_start --config "$W/salsa.toml"
export SALSA_KEEP_STATE=1
restart() {
  salsa_stop || fail "salsa serve didn't stop"
  salsa_start --config "$W/salsa.toml"
}
kept() { find "$SALSA_STATE/tls/clients" -name "$1*" | wc -l; }
code() { "$SALSA_BIN" target code box --state-dir "$SALSA_STATE" | head -n 1; }
pinned() { [[ $(jq -r .pin "$W/client.json") == "$1" ]]; }
linked() {
  curl -sfk -H 'Sec-Fetch-Site: same-origin' -H "Origin: $SALSA_URL" "$SALSA_URL/api/v1/admin/targets/box" |
    jq -e '.client.connected == true' >/dev/null
}
stop_client() { kill -TERM "$CLIENT" && { wait "$CLIENT" || true; } && CLIENT=""; }
client() { # WORDS…: the client with WORDS, its output in $W/client.out, afresh
  "$CLIENT_BIN" "$@" --config "$W/client.json" >"$W/client.out" 2>&1 </dev/null &
  CLIENT=$!
}
said() { grep -qF -- "$1" "$W/client.out"; }

"$SALSA_BIN" target add box --kind vnc --client --state-dir "$SALSA_STATE" >/dev/null
client enrol "$SALSA_URL" "$(code)" --pin "$(sha one)" --vnc test-pattern --ssh off
wait_for 15 linked || fail "the client didn't link: $(cat "$W/client.out")"
wait_for 10 eval '[[ $(jq -r .updates.key "$W/client.json") != null ]]' ||
  fail "the client kept no build key: $(cat "$W/client.out")"
pinned "$(sha one)" || fail "the pin moved with no new certificate"
[[ $(stat -c %a "$SALSA_STATE/tls/clients/$(sha one).pem") == 600 ]] || fail "the copy isn't 0600"

# Replaced while the client runs: it follows, and forgets the old one.
use two
restart
wait_for 40 pinned "$(sha two)" || fail "the client didn't follow: $(cat "$W/client.out")"
said "this client trusts $(sha two) from now on, and no longer $(sha one)" || fail "it says: $(cat "$W/client.out")"
wait_for 20 linked || fail "the client isn't linked: $(cat "$W/client.out")"
desktop D1 box
[[ $RC == 0 ]] || fail "a desktop after the change: $(tail -c 600 "$W/D1.err")"
[[ $(stat -c %a "$W/client.json") == 600 ]] || fail "the enrolment file isn't 0600"

# Off when it is replaced, here with a reload: it follows when it comes back. Everyone else sees the new one.
stop_client
use three
kill -HUP "$SALSA_PID"
shown() { openssl s_client -connect "${SALSA_URL#https://}" </dev/null 2>/dev/null | openssl x509 -outform DER | sha256sum | cut -d' ' -f1; }
wait_for 20 eval '[[ $(shown) == "$(sha three)" ]]' || fail "after a reload people are shown $(shown), not the new certificate"

# Meanwhile a thief of the second certificate's key answers in the server's place.
cp "$W/client.json" "$W/kept.json"
port=$(free_port)
jq --arg u "https://127.0.0.1:$port" '.url = $u' "$W/kept.json" >"$W/client.json"
chmod 600 "$W/client.json"
python3 -I "$REPO_ROOT/checks/desktop/cert_thief.py" "$port" "$W/two/cert.pem" "$W/two/key.pem" "$(sha one)" >"$W/thief.out" 2>&1 &
THIEF=$!
wait_for 10 grep -q listening "$W/thief.out" || fail "the thief: $(cat "$W/thief.out")"
client run
wait_for 15 said "this client doesn't follow it" || fail "the client and the thief: $(cat "$W/client.out")"
pinned "$(sha two)" || fail "a thief of the old key moved the client's pin"
[[ $(jq -r .updates.key "$W/client.json") == $(jq -r .updates.key "$W/kept.json") ]] || fail "the thief changed the kept key"
stop_client
# A client that has followed (pinned to the third) says nothing to it.
sed -i "s/$(sha two)/$(sha three)/" "$W/client.json"
before=$(grep -c request "$W/thief.out" || true)
client run
wait_for 15 said "so nothing was sent to it" || fail "a followed client and the thief: $(cat "$W/client.out")"
[[ $(grep -c request "$W/thief.out" || true) == "$before" ]] || fail "a followed client sent the thief a request"
stop_client
kill -TERM "$THIEF"
THIEF=""

cp "$W/kept.json" "$W/client.json"
client run
wait_for 20 pinned "$(sha three)" || fail "the client that was off didn't follow: $(cat "$W/client.out")"
stop_client

# Off through it all: past its time the copy of the old certificate is deleted at a start.
use one
restart
[[ $(kept "$(sha three).until-") == 1 && $(kept "$(sha one).pem") == 1 ]] || fail "kept: $(ls "$SALSA_STATE/tls/clients")"
salsa_stop || fail "salsa serve didn't stop"
(cd "$SALSA_STATE/tls/clients" && mv "$(sha three)".until-*.pem "$(sha three).until-1000000000.pem")
salsa_start --config "$W/salsa.toml"
[[ $(kept "$(sha three)") == 0 ]] || fail "a copy past its time is still there"
client run
wait_for 15 said "enrol this computer again with a new code" || fail "a client off through the change says: $(cat "$W/client.out")"
linked && fail "a client off through the change linked"
pinned "$(sha three)" || fail "its pin moved"
stop_client
client enrol "$SALSA_URL" "$(code)" --pin "$(sha one)" --vnc test-pattern --ssh off
wait_for 15 linked || fail "enrolled again, it didn't link: $(cat "$W/client.out")"
[[ $(jq -r .target "$W/client.json") == box ]] || fail "it is another target now"
stop_client

# salsa cert's certificate in its last days, with the one made to follow it (here openssl's, in the
# same files): served from the next start, by the same authority, and the client follows.
mkdir -p "$W/late/next"
openssl ecparam -name prime256v1 -genkey -noout -out "$W/late-ca.key"
openssl req -x509 -new -key "$W/late-ca.key" -days 900 -subj "/CN=Salsa on salsa.home.example" -out "$W/late/ca.pem" \
  -addext basicConstraints=critical,CA:TRUE -addext keyUsage=keyCertSign 2>/dev/null
sign() { # DAYS CERT KEY
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:prime256v1 -out "$3" 2>/dev/null
  openssl req -new -key "$3" -subj /CN=salsa.home.example |
    openssl x509 -req -CA "$W/late/ca.pem" -CAkey "$W/late-ca.key" -days "$1" -out "$2" -extfile <(
      printf 'subjectAltName=DNS:salsa.home.example\nauthorityKeyIdentifier=keyid:always\nextendedKeyUsage=serverAuth\n') 2>/dev/null
  chmod 600 "$3"
}
sign 10 "$W/late/cert.pem" "$W/late/key.pem"
sign 800 "$W/late/next/cert-1.pem" "$W/late/next/key-1.pem"
next=$(openssl x509 -in "$W/late/next/cert-1.pem" -outform DER | sha256sum | cut -d' ' -f1)
use late
mv "$W/tls/next" "$W/away"
restart
[[ $(shown) == "$(sha late)" ]] || fail "with nothing after it, $(shown) is served"
client enrol "$SALSA_URL" "$(code)" --pin "$(sha late)" --vnc test-pattern --ssh off
wait_for 15 linked || fail "with a late certificate, it didn't link: $(cat "$W/client.out")"
mv "$W/away" "$W/tls/next"
restart
wait_for 40 pinned "$next" || fail "the client didn't follow to the next certificate: $(cat "$W/client.out")"
port=${SALSA_URL##*:}
curl -sf --cacert "$W/late/ca.pem" --connect-to "salsa.home.example:$port:127.0.0.1:$port" \
  "https://salsa.home.example:$port/healthz" >/dev/null || fail "the same authority doesn't vouch for the next certificate"
[[ $(sha late) == "$(openssl x509 -in "$W/tls/cert.pem" -outform DER | sha256sum | cut -d' ' -f1)" ]] || fail "cert.pem was written to"
