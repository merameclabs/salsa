#!/usr/bin/env bash
# Gate 14: what the certificates hold, read on the target with `ssh-keygen -L`: the test sshd
# records each session's certificate (ExposeAuthInfo).
# - --dev: a terminal session and an agent session. User certificates from `salsa ca show`'s CA,
#   key IDs user:dev/s:… and agent:dev/s:…, one principal dev-ssh/USER, no critical options,
#   extensions exactly permit-pty and none, valid for 3,660 s, distinct serials and Ed25519 keys.
#   Each matches its `ssh certificate issued` line and sshd's `Accepted publickey` line.
# - Login mode: alice's terminal session is user:<her id>, and a service principal's salsa exec is
#   agent:<its id>.
set -euo pipefail
source "$REPO_ROOT/checks/14-ssh-certificates-and-host-trust/lib.sh"
trap cleanup14 EXIT

# want_cert JSON WHAT KEY_ID_REGEX PRINCIPAL EXTENSIONS CA
want_cert() {
  jq -e --arg id "$3" --arg p "$4" --argjson ext "$5" --arg ca "$6" '
    .type == "user" and .algorithm == "ssh-ed25519-cert-v01@openssh.com" and .key_type == "ED25519-CERT"
    and .ca_type == "ED25519" and .ca == $ca and (.key_id | test($id)) and .principals == [$p]
    and .critical_options == [] and .extensions == $ext and .valid_s == 3660 and .serial > 0' "$1" >/dev/null ||
    fail "the $2 certificate: $(cat "$1"); want key ID $3, principal $4, extensions $5, CA $6, valid 3660 s"
}

# --dev, on an sshd of its own.
sshd_up a
allow a dev-ssh
ttable dev-ssh a pin >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
trust a "$W/dev"
FP=$(ca_fp "$W/dev")
U=$(sj a user)

"$DEV" probe term --url "$SWP" --insecure --target dev-ssh --cmd 'echo certs-term-ok' \
  --dump-diffs "$W/term.diffs" >"$W/term.out" 2>&1 || fail "the terminal session failed: $(tail -c 400 "$W/term.out")"
grep -q certs-term-ok "$W/term.diffs" || fail "the terminal session's output: $(head -c 300 "$W/term.diffs")"
acli exec1 "$AF" exec dev-ssh -- echo certs-agent-ok
want_rc exec1 0
grep -qx certs-agent-ok "$W/exec1.out" || fail "salsa exec printed: $(cat "$W/exec1.out")"

certs_of "$(sj a auth_log)" "$W/a.certs"
[[ $(wc -l <"$W/a.certs") == 2 ]] ||
  fail "sshd a recorded $(wc -l <"$W/a.certs") distinct certificates, want 2 (one per session)"
cert_info "$(sed -n 1p "$W/a.certs")" >"$W/term.json"
cert_info "$(sed -n 2p "$W/a.certs")" >"$W/agent.json"
want_cert "$W/term.json" terminal '^user:dev/s:s-[0-9a-f]{24}$' "dev-ssh/$U" '["permit-pty"]' "$FP"
want_cert "$W/agent.json" agent '^agent:dev/s:s-[0-9a-f]{24}$' "dev-ssh/$U" '[]' "$FP"
[[ $(jq .serial "$W/term.json") != "$(jq .serial "$W/agent.json")" ]] || fail "both sessions' certificates have one serial"
[[ $(jq -r .public_key "$W/term.json") != "$(jq -r .public_key "$W/agent.json")" ]] ||
  fail "both sessions' certificates certify one key: keys must be per session"

loglines 'ssh certificate issued' >"$W/issued.jsonl"
for kc in terminal:term agent:agent; do
  kind=${kc%%:*}
  c=$W/${kc#*:}.json
  jq -e -s --slurpfile c "$c" --arg k "$kind" --arg p "dev-ssh/$U" '
    [.[] | select(.kind == $k and .renewal == false)] | length == 1 and (.[0] | . as $l | $l.key_id == $c[0].key_id
      and $l.serial == $c[0].serial and $l.key == $c[0].public_key and $l.principal == $p
      and $l.target == "dev-ssh" and ($l.session | test("^s-[0-9a-f]{24}$"))
      and ($l.key_id | endswith("/s:" + $l.session)))' \
    "$W/issued.jsonl" >/dev/null ||
    fail "the $kind certificate has no matching 'ssh certificate issued' line: $(cat "$W/issued.jsonl")"
  id=$(jq -r .key_id "$c")
  serial=$(jq -r .serial "$c")
  grep -F "Accepted publickey for $U " "$(sj a log_file)" | grep -F " ED25519-CERT " |
    grep -qF " ID $id (serial $serial) CA ED25519 $FP" ||
    fail "sshd a's log has no 'Accepted publickey … ID $id (serial $serial) CA ED25519 $FP' line"
done
salsa_stop || fail "salsa serve --dev didn't stop cleanly"

# Login mode (gate 10's login_env: the test sshd, the IdP, dev-ssh for ops, alice granted ops).
# Gate 10's req goes to $BASE when it is set, and devserve set it to the --dev server's URL: clear
# it, as gate 13's login_mode does, so sign-in reaches the login-mode server ($PUBLIC).
BASE=""
login_env
LFP=$(ca_fp "$STATE")
sign_in "$W/alice.jar" alice@example.test
probe "$W/alice.jar" --target dev-ssh --cmd 'echo certs-alice-ok' --dump-diffs "$W/alice.diffs" >"$W/alice.out" 2>&1 ||
  fail "alice's terminal session failed: $(tail -c 400 "$W/alice.out")"
tcli users user list --json
want_rc users 0
ALICE=$(jq -r '.users[] | select(.email == "alice@example.test") | .id' "$W/users.out")
[[ $ALICE =~ ^u-[0-9a-f]{24}$ ]] || fail "alice's id: '$ALICE'"
# shellcheck disable=SC2034  # gate 13's principal reads them
URL=$PUBLIC
# shellcheck disable=SC2034
CA=$STATE/tls/cert.pem
principal ci ops
acli exec2 "$W/ci.json" exec dev-ssh -- echo certs-ci-ok
want_rc exec2 0
grep -qx certs-ci-ok "$W/exec2.out" || fail "the service principal's salsa exec printed: $(cat "$W/exec2.out")"
certs_of "$SSHD_AUTH_LOG" "$W/login.certs"
[[ $(wc -l <"$W/login.certs") == 2 ]] ||
  fail "the login-mode sshd recorded $(wc -l <"$W/login.certs") distinct certificates, want 2"
cert_info "$(sed -n 1p "$W/login.certs")" >"$W/alice.json"
cert_info "$(sed -n 2p "$W/login.certs")" >"$W/ci.json.cert"
want_cert "$W/alice.json" "alice's" "^user:$ALICE/s:s-[0-9a-f]{24}\$" "dev-ssh/$SSHD_USER" '["permit-pty"]' "$LFP"
want_cert "$W/ci.json.cert" "the service principal's" "^agent:$SP/s:s-[0-9a-f]{24}\$" "dev-ssh/$SSHD_USER" '[]' "$LFP"
echo ok
