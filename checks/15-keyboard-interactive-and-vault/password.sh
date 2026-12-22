#!/usr/bin/env bash
# Gate 15: vaulted passwords, black-box, on `salsa-dev testenv authsshd`.
# - A terminal session (probe) and an agent session (REST and salsa exec) log in with the vault's
#   password and no prompt; the authsshd saw publickey refused, then password accepted; the adapter
#   logged `auth method` for both.
# - A password_ref with no secret, or one bound to another target: auth_failed, `target password
#   unavailable`, and no connection to the authsshd.
# - A vault the keys process can't read (a file made 0644): internal, `target password unavailable`
#   and `secrets refused`, until it is fixed.
# - A wrong value: auth_failed after the authsshd refused it, with a message that lists what was
#   tried. Replacing the value changes the next session.
# - A password, then a prompt (partial success).
# - A target with no password_ref, whose server wants one: auth_failed.
# - Login mode, with `salsa target add --password-ref`; and the refusals of a bad ref.
set -euo pipefail
source "$REPO_ROOT/checks/15-keyboard-interactive-and-vault/lib.sh"
trap cleanup14 EXIT

new_value "$W/pw"
new_value "$W/pwotp"
new_value "$W/code" 12
new_value "$W/wrong"
IFS= read -r CODE <"$W/code"
jq -n --rawfile pw "$W/pw" --rawfile po "$W/pwotp" --rawfile code "$W/code" '
  def v: rtrimstr("\n");
  {accounts: [
    {user: "pw", methods: ["password"], password: ($pw | v)},
    {user: "pwotp", methods: ["password", "keyboard-interactive"], password: ($po | v),
     rounds: [{prompts: [{prompt: "One-time code: ", echo: false, answer: ($code | v)}]}]}
  ]}' >"$W/accounts.json"
auth_up A "$W/accounts.json"
{
  atable pw-ssh A pw 'password_ref = "pw-secret"'
  atable pw-missing A pw 'password_ref = "nope"'
  atable pw-foreign A pw 'password_ref = "foreign-secret"'
  atable pw-wrong A pw 'password_ref = "wrong-secret"'
  atable pwotp-ssh A pwotp 'password_ref = "pwotp-secret"'
  atable plain-pw A pw
} >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
for s in "pw-secret pw pw-ssh" "foreign-secret pw elsewhere" "wrong-secret wrong pw-wrong" "pwotp-secret pwotp pwotp-ssh"; do
  read -r name file target <<<"$s"
  vset "set-$name" "$STATE" "$name" "$W/$file" --target "$target"
  want_rc "set-$name" 0
done

# The methods authsshd A saw on its newest connection, as [["method", "result"], …].
last_auth() {
  local c
  c=$(conns A)
  auth_lines A "select(.event == \"auth\" and .conn == $c) | [.method, .result]" | jq -sc .
}

# A terminal session logs in with the password, and no prompt.
mark
pt term --target pw-ssh --prompts-out "$W/term.trace"
want_pt term 0
jq -e '.exit_status == 0' "$W/term.out" >/dev/null || fail "pw-ssh's terminal session: $(cat "$W/term.out")"
[[ -z $(trace term 'select(.type == "AuthPrompt")') ]] || fail "pw-ssh prompted: $(trace term)"
[[ $(last_auth) == '[["publickey","refused"],["password","accepted"]]' ]] ||
  fail "authsshd saw $(last_auth) for pw-ssh; want publickey refused, then password accepted"
since_has 'auth method' 'method="?publickey"?( |$)' 'result="?failure"?( |$)' ||
  fail "no 'auth method' line for the refused certificate"
since_has 'auth method' 'method="?password"?( |$)' 'result="?success"?( |$)' ||
  fail "no 'auth method' line for the password"

# An agent session too: through the API, and salsa exec.
rest open POST /sessions '{"target":"pw-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "POST /sessions pw-ssh: HTTP $HTTP_STATUS: $(head -c 300 "$W/open.body")"
HANDLE=$(jq -r .handle "$W/open.body")
rest job POST "/sessions/$HANDLE/jobs" '{"cmd":"echo pw-job-ok","login":false,"yield_ms":15000}'
[[ $HTTP_STATUS == 201 ]] && jq -e '.exit_code == 0 and .head == "pw-job-ok\n"' "$W/job.body" >/dev/null ||
  fail "a job on pw-ssh: HTTP $HTTP_STATUS: $(head -c 300 "$W/job.body")"
acli exec "$AF" exec pw-ssh -- echo exec-ok
want_rc exec 0
[[ $(cat "$W/exec.out") == exec-ok ]] || fail "salsa exec pw-ssh printed '$(cat "$W/exec.out")'"

# No secret of that name bound to the target: auth_failed, the log line, and no connection.
for t in "pw-missing nope" "pw-foreign foreign-secret"; do
  read -r target ref <<<"$t"
  before=$(conns A)
  mark
  pt "$target" --target "$target" --expect-error auth_failed
  want_pt "$target" 0
  rest "api-$target" POST /sessions "{\"target\":\"$target\"}"
  [[ $HTTP_STATUS == 502 ]] || fail "POST /sessions $target: HTTP $HTTP_STATUS, want 502"
  api_error "api-$target" auth_failed
  since_has 'target password unavailable' "target=\"?$target\"?( |\$)" "password_ref=\"?$ref\"?( |\$)" ||
    fail "no 'target password unavailable' line for $target"
  [[ $(conns A) == "$before" ]] || fail "$target reached the authsshd, though it had no password to send"
done

# A wrong value: the authsshd refuses it, and the message says what was tried.
mark
pt wrong --target pw-wrong --expect-error auth_failed
want_pt wrong 0
[[ $(last_auth) == '[["publickey","refused"],["password","refused"]]' ]] ||
  fail "authsshd saw $(last_auth) for pw-wrong; want publickey and password refused"
until_ok 5 since_has 'tried publickey \(certificate for pw-wrong/pw\), password' ||
  fail "no failure message listing the methods tried for pw-wrong"

# A vault the keys process can't read: internal, for both kinds of session, until it is fixed.
chmod 644 "$STATE/keys/vault/pw-secret.json"
mark
pt unreadable --target pw-ssh --expect-error internal
want_pt unreadable 0
rest api-unreadable POST /sessions '{"target":"pw-ssh"}'
[[ $HTTP_STATUS == 500 ]] || fail "POST /sessions with an unreadable vault: HTTP $HTTP_STATUS, want 500"
api_error api-unreadable internal
since_has 'target password unavailable' 'target="?pw-ssh"?( |$)' 'chmod 600' ||
  fail "no 'target password unavailable' line for pw-ssh naming chmod 600"
since_has 'secrets refused' 'target="?pw-ssh"?( |$)' || fail "the keys process logged no 'secrets refused' for pw-ssh"
chmod 600 "$STATE/keys/vault/pw-secret.json"
pt readable-again --target pw-ssh
want_pt readable-again 0

# Replacing the value changes the next session.
vset swap "$STATE" pw-secret "$W/wrong" --target pw-ssh --replace
want_rc swap 0
pt swapped --target pw-ssh --expect-error auth_failed
want_pt swapped 0
vset back "$STATE" pw-secret "$W/pw" --target pw-ssh --replace
want_rc back 0
pt back-again --target pw-ssh
want_pt back-again 0

# A password, then a prompt.
answers "$W/pwotp.ans" "$CODE"
pt pwotp --target pwotp-ssh --answers "$W/pwotp.ans" --prompts-out "$W/pwotp.trace"
want_pt pwotp 0
[[ $(trace pwotp 'select(.type == "AuthPrompt") | [.prompts, .echo]' | jq -sc .) == '[[["One-time code: "],[false]]]' ]] ||
  fail "pwotp-ssh's prompts: $(trace pwotp)"
[[ $(last_auth) == '[["publickey","refused"],["password","partial"],["keyboard-interactive","prompted"],["keyboard-interactive","accepted"]]' ]] ||
  fail "authsshd saw $(last_auth) for pwotp-ssh"

# No password_ref, and a server that wants a password: auth_failed.
rest plain POST /sessions '{"target":"plain-pw"}'
[[ $HTTP_STATUS == 502 ]] || fail "POST /sessions plain-pw: HTTP $HTTP_STATUS, want 502"
api_error plain auth_failed
jq -e --arg m "127.0.0.1:$(aj A port) refused the certificate for pw (principal plain-pw/pw)" '.error.message == $m' \
  "$W/plain.body" >/dev/null || fail "plain-pw's message: $(jq -r .error.message "$W/plain.body")"

# A bad password_ref in the config.
printf '%s' "$(atable bad-ref A pw 'password_ref = "Bad Ref"')" >"$W/bad.toml"
rc=0
timeout 15 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/bad-state" --web-root "$REPO_ROOT/web/dist" \
  --config "$W/bad.toml" >"$W/bad.out" 2>"$W/bad.err" </dev/null || rc=$?
[[ $rc != 0 && $rc != 124 ]] || fail "a bad password_ref: salsa serve exited $rc"
grep -q password_ref "$W/bad.err" || fail "a bad password_ref: $(tail -c 300 "$W/bad.err")"
no_values "$W"/*.out "$W"/*.err "$W"/*.body "$W"/*.trace "$LOG_FILE" "$STATE/stdout" "$STATE/salsa.db"
salsa_stop || fail "salsa serve didn't stop cleanly"

# Login mode: salsa target add --password-ref, and a service principal's session.
login_mode
tcli bad-add target add pw-login --host 127.0.0.1 --port "$(aj A port)" --user pw \
  --host-key "$(aj A host_key_sha256)" --password-ref 'Bad Ref' --role ops
want_rc bad-add 1
grep -qF -- --password-ref "$W/bad-add.err" || fail "a bad --password-ref: $(cat "$W/bad-add.err")"
tcli add target add pw-login --host 127.0.0.1 --port "$(aj A port)" --user pw \
  --host-key "$(aj A host_key_sha256)" --password-ref login-pw --role ops
want_rc add 0
tcli list target list --json
want_rc list 0
jq -e '.targets[] | select(.name == "pw-login") | .password_ref == "login-pw"' "$W/list.out" >/dev/null ||
  fail "target list --json doesn't show pw-login's password_ref: $(cat "$W/list.out")"
jq -e '.targets[] | select(.name == "dev-ssh") | .password_ref == null' "$W/list.out" >/dev/null ||
  fail "a target with no password_ref isn't null: $(cat "$W/list.out")"
vset login-pw "$STATE" login-pw "$W/pw" --target pw-login
want_rc login-pw 0
principal ci ops
acli login-exec "$W/ci.json" exec pw-login -- echo login-ok
want_rc login-exec 0
[[ $(cat "$W/login-exec.out") == login-ok ]] || fail "salsa exec pw-login printed '$(cat "$W/login-exec.out")'"
no_values "$W"/*.out "$W"/*.err "$LOG_FILE" "$STATE/stdout" "$STATE/salsa.db"
echo ok
