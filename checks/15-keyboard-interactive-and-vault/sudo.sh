#!/usr/bin/env bash
# Gate 15: sudo secrets from the vault, black-box, with gate 07's fake sudo.
# - [secrets] is refused in both modes: it is no table of the config.
# - In --dev, `salsa exec --sudo --sudo-secret-ref` answers with the vault's value, and the keys
#   process logs `secrets released` for the target.
# - In one session, a replaced value answers the next job; a secret set after the session opened
#   is used and masked; and the value it replaced stays masked.
# - Unknown refs and refs bound to another target are 404.
# - In login mode, a service principal's sudo job answers from the vault.
set -euo pipefail
source "$REPO_ROOT/checks/15-keyboard-interactive-and-vault/lib.sh"
trap cleanup14 EXIT
FAKE=$REPO_ROOT/checks/07-files-and-sudo/fake-sudo.sh

# [secrets] is refused, in both modes.
printf '[secrets]\ndev_file = "s.toml"\n' >"$W/secrets.toml"
refused_config() { # NAME ARGS...
  local name=$1 rc=0 s
  shift
  s=$(mktemp -d "${GATE_TMP:-/tmp}/phase15-state.XXXXXX")
  timeout 15 "$SALSA_BIN" serve "$@" --state-dir "$s" --web-root "$REPO_ROOT/web/dist" \
    >"$W/$name.out" 2>"$W/$name.err" </dev/null || rc=$?
  [[ $rc != 0 && $rc != 124 ]] || fail "$name: salsa serve exited $rc with [secrets]; want a config error"
  grep -qF 'unknown field `secrets`' "$W/$name.err" || fail "$name: the error doesn't refuse [secrets] as unknown: $(tail -c 400 "$W/$name.err")"
}
refused_config dev-secrets --dev --listen 127.0.0.1:0 --config "$W/secrets.toml"
fake_oidc "$W/login-secrets.toml" "$(printf '[secrets]\ndev_file = "s.toml"')"
refused_config login-secrets --listen 127.0.0.1:0 --public-url https://localhost:1 --config "$W/login-secrets.toml"

# --dev: dev-ssh and other-ssh on one test sshd, each with the fake sudo.
sshd_start
sshd_allow dev-ssh other-ssh
FAKE_DIR=$SSHD_DIR/home/.fake-sudo
mkdir -p "$FAKE_DIR"
printf 'quick\n' >"$FAKE_DIR/mode"
for t in dev-ssh other-ssh; do
  printf '[[target]]\nname = "%s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\nsudo_path = "%s"\n\n' \
    "$t" "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY" "$FAKE"
done >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
new_value "$W/pw1"
cp "$W/pw1" "$FAKE_DIR/password"
vset s1 "$STATE" dev-sudo "$W/pw1" --target dev-ssh
want_rc s1 0
new_value "$W/other"
vset s2 "$STATE" other-sudo "$W/other" --target other-ssh
want_rc s2 0

# salsa exec answers from the vault.
mark
acli e1 "$AF" exec --json --sudo --sudo-secret-ref dev-sudo --no-login dev-ssh -- 'echo ran-1'
want_rc e1 0
jq -e '.exit_code == 0 and (.head | startswith("[salsa sudo ")) and (.head | contains("ran-1"))' "$W/e1.out" >/dev/null ||
  fail "salsa exec --sudo --sudo-secret-ref dev-sudo: $(head -c 400 "$W/e1.out")"
since_has 'secrets released' 'target="?dev-ssh"?( |$)' 'names="?dev-sudo"?( |$)' ||
  fail "no 'secrets released' line for dev-ssh naming dev-sudo"

# One session, through the API: a replaced value answers the next job.
sudo_job() { # NAME REF CMD
  rest "$1" POST "/sessions/$HANDLE/jobs" "{\"cmd\":\"$3\",\"login\":false,\"sudo\":true,\"sudo_secret_ref\":\"$2\",\"yield_ms\":15000}"
}
rest open POST /sessions '{"target":"dev-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "POST /sessions: HTTP $HTTP_STATUS: $(head -c 300 "$W/open.body")"
HANDLE=$(jq -r .handle "$W/open.body")
sudo_job j1 dev-sudo 'echo job-1'
[[ $HTTP_STATUS == 201 ]] && jq -e '.exit_code == 0' "$W/j1.body" >/dev/null ||
  fail "the first sudo job: HTTP $HTTP_STATUS: $(head -c 400 "$W/j1.body")"
new_value "$W/pw2"
cp "$W/pw2" "$FAKE_DIR/password"
vset s3 "$STATE" dev-sudo "$W/pw2" --target dev-ssh --replace
want_rc s3 0
sudo_job j2 dev-sudo 'echo job-2'
[[ $HTTP_STATUS == 201 ]] && jq -e '.exit_code == 0 and (.head | contains("job-2"))' "$W/j2.body" >/dev/null ||
  fail "a sudo job after the value was replaced, in the same session: HTTP $HTTP_STATUS: $(head -c 400 "$W/j2.body")"

# A secret set after the session opened is used, and masked: the fake prints what it read.
new_value "$W/pw3"
cp "$W/pw3" "$FAKE_DIR/password"
vset s4 "$STATE" late-sudo "$W/pw3" --target dev-ssh
want_rc s4 0
printf 'echo\n' >"$FAKE_DIR/mode"
sudo_job j3 late-sudo 'echo job-3'
[[ $HTTP_STATUS == 201 ]] && jq -e '.exit_code == 0 and (.head | contains("************************"))' "$W/j3.body" >/dev/null ||
  fail "a secret set after the session opened: HTTP $HTTP_STATUS: $(head -c 400 "$W/j3.body")"
printf 'quick\n' >"$FAKE_DIR/mode"
# The value dev-sudo had when the session opened stays masked after it was replaced.
cp "$W/pw1" "$SSHD_DIR/home/old-value"
rest j4 POST "/sessions/$HANDLE/jobs" '{"cmd":"cat old-value","login":false,"yield_ms":15000}'
[[ $HTTP_STATUS == 201 ]] && jq -e '.exit_code == 0 and (.head | startswith("************************"))' "$W/j4.body" >/dev/null ||
  fail "the replaced value isn't masked: HTTP $HTTP_STATUS: $(head -c 400 "$W/j4.body")"
rm -f "$SSHD_DIR/home/old-value"

# Unknown refs, and refs bound to another target, are 404.
for ref in no-such-secret other-sudo; do
  sudo_job "ref-$ref" "$ref" true
  [[ $HTTP_STATUS == 404 ]] || fail "sudo_secret_ref $ref: HTTP $HTTP_STATUS, want 404: $(head -c 300 "$W/ref-$ref.body")"
  api_error "ref-$ref" not_found
done
no_values "$W"/*.out "$W"/*.err "$W"/*.body "$LOG_FILE" "$STATE/stdout"
salsa_stop || fail "salsa serve didn't stop cleanly"

# Login mode: a service principal's sudo job answers from the vault.
login_mode
sshd_allow sudo-ssh
tcli add-sudo target add sudo-ssh --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
  --host-key "$SSHD_HOSTKEY" --sudo-path "$FAKE" --role ops --replace
want_rc add-sudo 0
principal ci ops
new_value "$W/pw4"
cp "$W/pw4" "$FAKE_DIR/password"
vset s5 "$STATE" login-sudo "$W/pw4" --target sudo-ssh
want_rc s5 0
acli l1 "$W/ci.json" exec --json --sudo --sudo-secret-ref login-sudo --no-login sudo-ssh -- 'echo login-ran'
want_rc l1 0
jq -e '.exit_code == 0 and (.head | contains("login-ran"))' "$W/l1.out" >/dev/null ||
  fail "login mode's sudo job: $(head -c 400 "$W/l1.out")"
no_values "$W"/*.out "$W"/*.err "$LOG_FILE" "$STATE/stdout"
echo ok
