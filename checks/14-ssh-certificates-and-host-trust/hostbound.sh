#!/usr/bin/env bash
# Gate 14: host-bound principals, seen in sshd's logs. Hosts A and B each list only their own
# target's principal.
# - host-a and host-b work, with the principals host-a/USER and host-b/USER.
# - With host-a pointed at host B, host-a is auth_failed on the API and on SWP. B logs `Refusing
#   certificate ID "KEY_ID" … Certificate does not contain an authorized principal` for the key ID
#   Salsa issued for host-a/USER, and A sees no connection.
# - A server with another state directory, and so another CA, is auth_failed on A, which logs
#   `Failed publickey … CA ED25519 <that CA>`.
# - Every `Accepted publickey` line on A and B is ED25519-CERT.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT

sshd_up a
sshd_up b
allow a host-a
allow b host-b
U=$(sj a user)
{
  ttable host-a a pin
  ttable host-b b pin
} >"$W/right.toml"
devserve "$W/d" "$W/right.toml"
trust a "$W/d"
trust b "$W/d"
for t in a b; do
  acli "ok-$t" "$AF" exec "host-$t" -- echo "host-$t-ok"
  want_rc "ok-$t" 0
  grep -qx "host-$t-ok" "$W/ok-$t.out" || fail "host-$t: salsa exec printed $(cat "$W/ok-$t.out")"
  certs_of "$(sj "$t" auth_log)" "$W/$t.certs"
  cert_info "$(head -n 1 "$W/$t.certs")" >"$W/$t.json"
  jq -e --arg p "host-$t/$U" '.principals == [$p]' "$W/$t.json" >/dev/null ||
    fail "host-$t's certificate: $(cat "$W/$t.json"), want the one principal host-$t/$U"
done
salsa_stop || fail "salsa serve didn't stop cleanly"

# The inventory now sends host-a's sessions to host B.
{
  ttable host-a b pin
  ttable host-b b pin
} >"$W/wrong.toml"
na=$(sshd_lines a)
nb=$(sshd_lines b)
devserve "$W/d" "$W/wrong.toml"
acli wrong "$AF" exec host-a -- true
want_rc wrong 125
grep -q '^salsa: auth_failed: ' "$W/wrong.err" || fail "host-a on host B: $(cat "$W/wrong.err"), want 'salsa: auth_failed: …'"
"$DEV" probe term --url "$SWP" --insecure --target host-a --expect-error auth_failed >"$W/swp.out" 2>&1 ||
  fail "SWP Open of host-a on host B didn't fail with auth_failed: $(tail -c 300 "$W/swp.out")"
loglines 'ssh certificate issued' | jq -c --arg p "host-a/$U" 'select(.principal == $p)' >"$W/host-a.issued"
[[ $(wc -l <"$W/host-a.issued") -ge 2 ]] ||
  fail "want 'ssh certificate issued' lines for host-a/$U (the API's and SWP's sessions): $(cat "$W/host-a.issued")"
sshd_since b "$nb" >"$W/b.since"
while IFS=$'\t' read -r id serial; do
  grep -F "Refusing certificate ID \"$id\" serial=$serial " "$W/b.since" |
    grep -qF 'Certificate does not contain an authorized principal' ||
    fail "host B didn't refuse certificate $id (serial $serial) for its principal: $(grep -F 'Refusing' "$W/b.since" || true)"
done < <(jq -r '[.key_id, .serial] | @tsv' "$W/host-a.issued")
if grep -qF 'Accepted publickey' "$W/b.since"; then fail "host B accepted a login meant for host A"; fi
if sshd_since a "$na" | grep -q 'Connection from'; then fail "host A saw a connection while host-a pointed at B"; fi
salsa_stop || fail "salsa serve didn't stop cleanly"

# Another server, with a CA that host A doesn't trust.
ttable host-a a pin >"$W/other.toml"
na=$(sshd_lines a)
devserve "$W/other" "$W/other.toml"
FP2=$(ca_fp "$W/other")
acli stranger "$AF" exec host-a -- true
want_rc stranger 125
grep -q '^salsa: auth_failed: ' "$W/stranger.err" || fail "another CA on host A: $(cat "$W/stranger.err")"
sshd_since a "$na" >"$W/a.since"
grep -F "Failed publickey for $U " "$W/a.since" | grep -F ' ED25519-CERT ' | grep -qF " CA ED25519 $FP2" ||
  fail "host A didn't log a failed certificate from CA $FP2: $(grep -F publickey "$W/a.since" || true)"
if grep -qF 'Accepted publickey' "$W/a.since"; then fail "host A accepted a certificate from a CA it doesn't trust"; fi

# Only certificates log in.
for t in a b; do
  if grep -F 'Accepted publickey' "$(sj "$t" log_file)" | grep -vqF ' ED25519-CERT '; then
    fail "host $t accepted a login that wasn't a certificate: $(grep -F 'Accepted publickey' "$(sj "$t" log_file)")"
  fi
done
echo ok
