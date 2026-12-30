#!/usr/bin/env bash
# Notifications by e-mail, black-box in login mode with the test IdP and sshd: a run whose command
# is held (dev-ssh, tagged prod) e-mails its person when they have no browser subscribed to
# notifications, and not when they have one.
# - [smtp] names the harness's mail server stand-in (tools/harness/smtp-service, plain SMTP on
#   loopback), and [notify] the harness's push service (tools/harness/push-service).
# - alice has no push subscription: her held run's mail comes to alice@example.test, from [smtp]'s
#   address, titled as the push is, with the run's name, its target and the link to the
#   confirmation at the public URL; never the held command. Confirmed, the run ends, and its end
#   is mailed too.
# - bob's browser is subscribed (the push service's own subscription): his held run's note is
#   pushed, and nothing is mailed to him, at its hold or its end.
#
# `mail.sh app`: the config names no [smtp]. dave, the admin, sets the mail server through the app's
# API: a test mail with none set says so; STARTTLS to the stand-in (which offers none) is saved, and
# its test mail says why it failed; a user's password is answered, logged and stored nowhere but the
# vault; plain SMTP's test mail reaches dave@example.test. Then alice's held run is mailed through
# it, with no restart.
set -euo pipefail
MODE=${1:-config}
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
CA_DIR=$REPO_ROOT/checks/app
H=$REPO_ROOT/tools/harness
HELPERS=()
cleanup_mail() {
  local p
  for p in "${HELPERS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${HELPERS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup16
}
trap cleanup_mail EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
KEY="sk-ant-gate-$(od -An -N12 -tx1 /dev/urandom | tr -d ' \n')"
KEY_SHA=$(printf '%s' "$KEY" | sha256sum | cut -d' ' -f1)
HELD_CMD="touch $W/held-ran-SECRET-WORDS"
TX=$W/held.json
python3 -I "$CA_DIR/transcript.py" --out "$TX" shell "$HELD_CMD" say "It ran." "done" 2>"$W/tx.err" ||
  fail "transcript.py: $(cat "$W/tx.err")"

as() { # WHO METHOD PATH [CURL ARGS...]: the operation at /api/v1PATH with WHO's sign-in
  local who=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$W/$who.jar" "${SO[@]}" "$@"
}
want() { # STATUS [JQ FILTER WHAT]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 800 "$RESP")"
}
until_true() { # SECONDS CMD...: true once CMD is, checked every 0.1 s
  local deadline=$(($(mono_ms) + $1 * 1000))
  shift
  while (($(mono_ms) <= deadline)); do
    "$@" && return 0
    sleep 0.1
  done
  return 1
}
helper() { # NAME PORT_FILE CMD...: a stand-in in the background, once it wrote its port file
  local name=$1 file=$2
  shift 2
  "$@" --port-file "$file" --log "$W/$name.log" --parent $$ 2>"$W/$name.err" &
  HELPERS+=("$!")
  until_true 10 test -s "$file" || fail "$name didn't listen: $(tail -c 600 "$W/$name.err")"
}
# Follows WHO's RUN until the jq filter UNTIL holds over its events (one a line in $W/RUN.events).
follow() { # WHO RUN SECONDS UNTIL
  local deadline=$(($(mono_ms) + $3 * 1000)) after="" q
  : >"$W/$2.events"
  while (($(mono_ms) <= deadline)); do
    q="?wait_ms=2000"
    [[ -z $after ]] || q="$q&after=$after"
    as "$1" GET "/runs/$2/events$q"
    want 200
    jq -c '.events[]' "$RESP" >>"$W/$2.events"
    after=$(jq -r .after "$RESP")
    jq -s -e "$4" "$W/$2.events" >/dev/null && return 0
  done
  fail "$1's run $2 didn't get there within $3 s: $(tail -c 1500 "$W/$2.events")"
}
held_run() { # WHO TASK: WHO's run on dev-ssh, held at its command; sets RUN and AP
  as "$1" POST /runs "${JSONH[@]}" --data-binary "$(jq -nc --arg k "$2" --arg p "for-$1" '{task: $k, target: "dev-ssh", provider: $p}')"
  want 201 '.state == "starting" or .state == "running"' "$1's run started"
  RUN=$(jq -r .id "$RESP")
  [[ $RUN == ru-* ]] || fail "the run's id is $RUN"
  follow "$1" "$RUN" 60 'any(.[]; .kind == "confirmation")'
  AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
  [[ $AP == ap-* ]] || fail "the confirmation names no approval: $(tail -c 800 "$W/$RUN.events")"
}
confirm_to_end() { # WHO: confirms RUN's held command, and follows it to its end, done
  as "$1" POST "/runs/$RUN/confirmations/$AP" "${JSONH[@]}" --data-binary '{"decision": "confirm"}'
  want 200 '.decision == "confirmed"' "$1's confirmation"
  follow "$1" "$RUN" 60 'any(.[]; .kind == "ended")'
  jq -s -e '.[-1] | .kind == "ended" and .detail.state == "done"' "$W/$RUN.events" >/dev/null ||
    fail "$1's run didn't end done: $(tail -c 800 "$W/$RUN.events")"
}
mails() { # [JQ]: the mails the stand-in took, through JQ (default: all)
  curl -sS -f "$MAIL/messages" | jq -c "${1:-.}"
}
mailed() { # TO SUBJECT: a mail to TO with SUBJECT came
  mails | jq -e --arg t "$1" --arg s "$2" 'any(.[]; .to == [$t] and .subject == $s)' >/dev/null
}

# The stand-ins, and the server's config naming them.
helper push "$W/push.port" python3 -I "$H/push-service"
PUSH=http://127.0.0.1:$(cat "$W/push.port")
helper smtp "$W/smtp.json" python3 -I "$H/smtp-service"
MAIL=$(jq -r .url "$W/smtp.json")
SMTP_PORT=$(jq -r .port "$W/smtp.json")
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
SMTP_TOML=$(printf '[smtp]\nhost = "127.0.0.1"\nport = %s\nsecurity = "none"\nfrom = "salsa@localhost"\n' "$SMTP_PORT")
[[ $MODE == config ]] || SMTP_TOML=""
login_config "$W/salsa.toml" "$(printf '[notify]\npush_services = ["%s"]\n\n%s' "$PUSH" "$SMTP_TOML")"
sshd_start
# The built-in policy holds a command on a target tagged prod.
sshd_allow dev-ssh
tcli add-dev-ssh target add dev-ssh --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
  --host-key "$SSHD_HOSTKEY" --role ops --tag prod --replace
want_rc add-dev-ssh 0
tcli grant-dave user grant dave@example.test admin
want_rc grant-dave 0
for who in alice bob; do
  tcli "grant-$who" user grant "$who@example.test" ops
  want_rc "grant-$who" 0
done
login_start "$W/salsa.toml"
for who in dave alice bob; do sign_in "$W/$who.jar" "$who@example.test"; done

if [[ $MODE == app ]]; then
  # --- dave sets the mail server in the app ------------------------------------------------------
  M=/admin/mail
  as dave GET $M
  want 200 '.in_use == "none" and .app == null and .config == null' "no mail server, at first"
  as dave POST $M/test
  want 200 '.sent == false and (.message | startswith("No mail server is set up"))' "a test mail with no mail server"
  mail_body() { # SECURITY [USER PASSWORD]
    jq -nc --arg s "$1" --argjson p "$SMTP_PORT" --arg u "${2:-}" --arg pw "${3:-}" \
      '{host: "127.0.0.1", port: $p, security: $s, from: "salsa@localhost"}
       + (if $u == "" then {} else {user: $u, password: $pw} end)'
  }
  as dave PUT $M "${JSONH[@]}" -H 'If-None-Match: *' --data-binary "$(mail_body starttls)"
  want 201 '.in_use == "app" and .app.settings.security == "starttls"' "the mail server set"
  # The stand-in offers no STARTTLS: the test mail says so, and nothing is mailed.
  as dave POST $M/test
  want 200 ".sent == false and .to == \"dave@example.test\" and .message == \"Not sent: 127.0.0.1:$SMTP_PORT doesn't offer STARTTLS.\"" \
    "a test mail to a server that offers no STARTTLS"
  # A user's password goes to the vault, and nowhere else: not the answer, the store or the log.
  PW="mail-pw-$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')"
  as dave GET $M
  TAG=$(jq -r .etag "$RESP")
  as dave PUT $M "${JSONH[@]}" -H "If-Match: $TAG" --data-binary "$(mail_body starttls salsa "$PW")"
  want 200 '.app.password.set == true and .app.settings.user == "salsa"' "a user and their password"
  ! grep -qF "$PW" "$RESP" || fail "the answer holds the password"
  [[ $(cat "$STATE/keys/vault/mail/password.key") == "$PW" ]] || fail "the vault doesn't hold the password"
  ! grep -qaF "$PW" "$STATE"/salsa.db* "$LOG_FILE" || fail "the store or the log holds the password"
  # Plain SMTP, no user: the password is forgotten, and the test mail reaches dave.
  TAG=$(jq -r .etag "$RESP")
  as dave PUT $M "${JSONH[@]}" -H "If-Match: $TAG" --data-binary "$(mail_body none)"
  want 200 '.app.password.set == false and .app.settings.user == null' "plain SMTP"
  [[ ! -e $STATE/keys/vault/mail/password.key ]] || fail "the password outlived its user"
  as dave POST $M/test
  want 200 ".sent == true and .message == \"Sent to dave@example.test through 127.0.0.1:$SMTP_PORT: the mail server took it.\"" \
    "the test mail sent"
  until_true 10 mailed dave@example.test "A test mail from Salsa" || fail "dave's test mail didn't reach the stand-in: $(mails)"
  echo "ok: an admin sets the mail server in the app, its password in the vault alone, and a test mail reaches them or says why not"
fi

# A fake vendor for each person's run (a transcript serves one run), and dave's provider on it.
for who in alice bob; do
  python3 -I "$CA_DIR/vendor.py" "$TX" --port-file "$W/$who.vport" --log "$W/$who.vlog" --key-sha256 "$KEY_SHA" 2>"$W/$who.v.err" &
  HELPERS+=("$!")
  until_true 10 test -s "$W/$who.vport" || fail "the fake vendor wrote no port: $(tail -c 400 "$W/$who.v.err")"
  as dave PUT "/admin/providers/for-$who" "${JSONH[@]}" -H 'If-None-Match: *' --data-binary "$(jq -nc \
    --arg u "http://127.0.0.1:$(cat "$W/$who.vport")" --arg k "$KEY" \
    '{kind: "anthropic", model: "claude-opus-5-5", base_url: $u, roles: ["ops"], run_tokens: 2000000, key: $k}')"
  want 201
done

# bob's browser: the push service's own subscription, made with the server's key.
as bob GET /me/push-subscriptions
want 200 '(.application_server_key | type) == "string" and .items == []' "the server's push key"
curl -sS -f -o "$W/sub.json" -X POST -H 'Content-Type: application/json' \
  --data-binary "$(jq -c '{key: .application_server_key}' "$RESP")" "$PUSH/subscribe" ||
  fail "the push service made no subscription: $(tail -c 600 "$W/push.err")"
as bob POST /me/push-subscriptions "${JSONH[@]}" --data-binary "@$W/sub.json"
want 201
as alice GET /me/push-subscriptions
want 200 '.items == []' "alice has no browser subscribed"

# --- alice, with no browser subscribed: mailed -------------------------------------------------------
held_run alice "Touch the file"
ALICE_RUN=$RUN
until_true 30 mailed alice@example.test "A confirmation waits for you" ||
  fail "no mail of the held command reached alice: $(mails). The server's log: $(grep -i mail "$LOG_FILE" | tail -n 5)"
mails 'map(select(.subject == "A confirmation waits for you"))' >"$W/held-mail.json"
jq -e --arg link "$PUBLIC/app/confirmations/$AP" 'length == 1 and (.[0] | .from == "salsa@localhost"
  and .content_type == "text/plain" and (.text | startswith("Touch the file, on dev-ssh: confirm or deny the agent'\''s action.\n\n"))
  and (.text | contains("Open it in Salsa: " + $link + "\n")))' "$W/held-mail.json" >/dev/null ||
  fail "alice's mail of the held command: $(cat "$W/held-mail.json")"
! grep -qF "SECRET-WORDS" "$W/held-mail.json" || fail "the mail says the held command: $(cat "$W/held-mail.json")"
confirm_to_end alice
until_true 30 mailed alice@example.test "A run ended" || fail "no mail of the run's end reached alice: $(mails)"
# Its link is what came of the run, beside its recording: it opens no session on the target.
mails 'map(select(.subject == "A run ended"))' >"$W/end-mail.json"
jq -e --arg public "$PUBLIC" --arg run "$ALICE_RUN" 'length == 1 and (.[0].text | contains("Open it in Salsa: " + $public + "/app/recordings/") and contains("?run=" + $run + "\n"))' "$W/end-mail.json" >/dev/null ||
  fail "alice's mail of the run's end: $(cat "$W/end-mail.json")"
echo "ok: a held run e-mails its person with no browser subscribed, with the link to the confirmation; and its end"
if [[ $MODE == app ]]; then
  # dave's test mail and alice's two: through the app's mail server, set with no restart.
  [[ $(mails length) == 3 ]] || fail "the stand-in took $(mails 'map([.to, .subject])'), want dave's test and alice's two"
  exit 0
fi

# --- bob, with a browser subscribed: pushed, not mailed ---------------------------------------------
held_run bob "Touch the file"
BOB_RUN=$RUN
notes() { curl -sS -f "$PUSH/messages" | jq -c --arg r "$BOB_RUN" '[.[] | select(.topic == $r) | .note.kind]'; }
pushed() { [[ $(notes) == "$1" ]]; }
until_true 30 pushed '["confirm"]' || fail "bob's held run pushed $(notes), want [\"confirm\"]"
confirm_to_end bob
until_true 30 pushed '["confirm","ended"]' || fail "bob's run pushed $(notes), want its hold and its end"
mails 'map(select(.to != ["alice@example.test"]))' >"$W/others.json"
[[ $(cat "$W/others.json") == "[]" ]] || fail "a mail went to someone but alice: $(cat "$W/others.json")"
[[ $(mails length) == 2 ]] || fail "alice's run was mailed more than twice: $(mails 'map(.subject)')"
[[ $ALICE_RUN != "$BOB_RUN" ]]
echo "ok: a held run of a person with a browser subscribed is pushed, and e-mails no one"
