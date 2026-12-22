#!/usr/bin/env bash
# shellcheck disable=SC2154  # NAME_PORT comes from vendor's printf -v
# An embedder's backend directs agents (the embed kit), black-box in login mode with a test IdP:
# a service principal, gate-bot (ops), calls the runs' operations by DPoP through the Python SDK
# (sp.py), and alice (ops) by her browser's sign-in, beside it.
# - gate-bot's providers are its roles': claude and two slow ones (ops), not theirs (hr).
# - Its run on dev-ssh (tagged prod) is held at its command; alice reads, decides and stops none of
#   it (404), nor lists it; gate-bot confirms it in place, and the run ends done, the command run.
# - alice's run is 404 to gate-bot (its events, its stop, its confirmation), and not in its list.
# - gate-bot stops a run of its own while the model thinks: the run is stopped.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
CA_DIR=$REPO_ROOT/checks/app
CE=$REPO_ROOT/checks/embed
VENDORS=()
cleanup_embed() {
  local p
  touch "$W/release"
  for p in "${VENDORS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${VENDORS[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup16
}
trap cleanup_embed EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
KEY="sk-ant-gate-$(od -An -N12 -tx1 /dev/urandom | tr -d ' \n')"
KEY_SHA=$(printf '%s' "$KEY" | sha256sum | cut -d' ' -f1)
# A terminal run: one shell call that prints salsa-run, then the end (checks/app/transcript.py's steps).
TX=$W/terminal.json
python3 -I "$CA_DIR/transcript.py" --out "$TX" say "I'll run the command." shell "printf 'salsa-%s\\n' run" \
  say "It printed salsa-run." "done"

as() { # WHO METHOD PATH [CURL ARGS...]: the operation at /api/v1PATH with WHO's sign-in
  local who=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$W/$who.jar" "${SO[@]}" "$@"
}
want() { # STATUS [JQ FILTER WHAT]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 800 "$RESP")"
}
bot() { # OP ARGS...: gate-bot's call (sp.py); its status in HTTP_STATUS, its body in $RESP
  LAST="gate-bot's $*"
  python3 -I "$CE/sp.py" "$W/gate-bot.json" "$@" >"$W/bot.out" 2>"$W/bot.err" ||
    fail "$LAST failed: $(tail -c 600 "$W/bot.err")"
  HTTP_STATUS=$(jq -r .status "$W/bot.out")
  jq .body "$W/bot.out" >"$RESP"
}
vendor() { # NAME [VENDOR ARGS...]: the fake vendor on $TX; sets NAME_PORT
  local name=$1 i
  shift
  python3 -I "$CA_DIR/vendor.py" "$TX" --port-file "$W/$name.vport" --log "$W/$name.vlog" \
    --key-sha256 "$KEY_SHA" "$@" 2>"$W/$name.vendor.err" &
  VENDORS+=("$!")
  for ((i = 0; i < 1000; i++)); do
    [[ -s $W/$name.vport ]] && break
    sleep 0.01
  done
  [[ -s $W/$name.vport ]] || fail "the fake vendor $name wrote no port within 10 s: $(tail -c 400 "$W/$name.vendor.err")"
  printf -v "${name}_PORT" '%s' "$(cat "$W/$name.vport")"
}
provider() { # NAME PORT ROLE: dave's Anthropic provider on the fake vendor, for ROLE
  as dave PUT "/admin/providers/$1" "${JSONH[@]}" -H 'If-None-Match: *' --data-binary "$(jq -nc \
    --arg u "http://127.0.0.1:$2" --arg k "$KEY" --arg r "$3" \
    '{kind: "anthropic", model: "claude-opus-5-5", base_url: $u, roles: [$r], run_tokens: 2000000, key: $k}')"
  want 201
}
# Follows gate-bot's RUN until the jq filter UNTIL holds over its events (one a line in
# $W/RUN.events), for at most SECONDS.
follow() { # RUN SECONDS UNTIL
  local deadline=$(($(mono_ms) + $2 * 1000)) after=""
  : >"$W/$1.events"
  while (($(mono_ms) <= deadline)); do
    # shellcheck disable=SC2086  # no AFTER is no argument
    bot events "$1" $after
    want 200
    jq -c '.events[]' "$RESP" >>"$W/$1.events"
    after=$(jq -r .after "$RESP")
    jq -s -e "$3" "$W/$1.events" >/dev/null && return 0
  done
  fail "gate-bot's run $1 didn't get there within $2 s: $(tail -c 1500 "$W/$1.events")"
}

PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/salsa.toml"
sshd_start
# The built-in policy holds a command on a target tagged prod.
sshd_allow dev-ssh
tcli add-dev-ssh target add dev-ssh --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
  --host-key "$SSHD_HOSTKEY" --role ops --tag prod --replace
want_rc add-dev-ssh 0
tcli grant-dave user grant dave@example.test admin
want_rc grant-dave 0
tcli grant-alice user grant alice@example.test ops
want_rc grant-alice 0
login_start "$W/salsa.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
principal gate-bot ops
sign_in "$W/dave.jar" dave@example.test
sign_in "$W/alice.jar" alice@example.test

vendor v
vendor slow --hold "0:$W/release"
vendor hers --hold "0:$W/release"
provider claude "$v_PORT" ops
provider slow "$slow_PORT" ops
provider hers "$hers_PORT" ops
provider theirs "$v_PORT" hr

# --- Its providers are its roles' ------------------------------------------------------------------
bot providers
want 200 '.items | map(.name) | sort == ["claude", "hers", "slow"]' "gate-bot's providers"
bot create dev-ssh theirs "Print salsa-run"
want 400 '.code == "invalid_request"' "a provider of another role, refused"
echo "ok: a service principal's providers are its roles'"

# --- Its run, held, decided by it alone -------------------------------------------------------------
bot create dev-ssh claude "Print salsa-run"
want 200 '.state == "starting" or .state == "running"' "gate-bot's run started"
RUN=$(jq -r .id "$RESP")
[[ $RUN == ru-* ]] || fail "the run's id is $RUN"
follow "$RUN" 60 'any(.[]; .kind == "confirmation")'
AP=$(jq -rs 'map(select(.kind == "confirmation"))[0].detail.approval' "$W/$RUN.events")
[[ $AP == ap-* ]] || fail "the confirmation names no approval: $(tail -c 800 "$W/$RUN.events")"
as alice GET "/runs/$RUN/events"
want 404
as alice POST "/runs/$RUN/confirmations/$AP" "${JSONH[@]}" --data-binary '{"decision": "confirm"}'
want 404
as alice POST "/runs/$RUN/stop"
want 404
as alice GET /runs
want 200
jq -e --arg r "$RUN" '.items | all(.id != $r)' "$RESP" >/dev/null || fail "alice's list holds gate-bot's run: $(head -c 600 "$RESP")"
bot list
want 200
jq -e --arg r "$RUN" --arg a "$AP" 'any(.items[]; .id == $r and .state == "waiting" and .waiting == $a)' "$RESP" >/dev/null ||
  fail "gate-bot's list doesn't say its run waits for $AP: $(head -c 600 "$RESP")"
bot decide "$RUN" "$AP" confirm
want 200 '.decision == "confirmed"' "gate-bot's confirmation"
follow "$RUN" 60 'any(.[]; .kind == "ended")'
jq -s -e '.[-1] | .kind == "ended" and .detail.state == "done"' "$W/$RUN.events" >/dev/null ||
  fail "gate-bot's run didn't end done: $(tail -c 1500 "$W/$RUN.events")"
jq -s -e 'any(.[]; .kind == "result" and .detail.tool == "shell_run" and .detail.ok and (.text | contains("salsa-run")))' \
  "$W/$RUN.events" >/dev/null || fail "gate-bot's run didn't run its command: $(tail -c 1500 "$W/$RUN.events")"
echo "ok: a service principal's run, held on prod, is 404 to a person and decided by the principal in place"

# --- A person's run is 404 to it ---------------------------------------------------------------------
as alice POST /runs "${JSONH[@]}" --data-binary '{"task": "Print salsa-run", "target": "dev-ssh", "provider": "hers"}'
want 201
HERS=$(jq -r .id "$RESP")
bot events "$HERS"
want 404 '.code == "not_found"' "alice's run's events, to gate-bot"
bot stop "$HERS"
want 404 '.code == "not_found"' "alice's run's stop, by gate-bot"
bot decide "$HERS" ap-000000000000000000000000 confirm
want 404 '.code == "not_found"' "alice's run's confirmation, by gate-bot"
bot list
want 200
jq -e --arg r "$HERS" '.items | all(.id != $r)' "$RESP" >/dev/null || fail "gate-bot's list holds alice's run: $(head -c 600 "$RESP")"
as alice GET "/runs/$HERS/events"
want 200 '.run.state != "stopped"' "alice's run, going on"
as alice POST "/runs/$HERS/stop"
want 200 '.state == "stopped"' "alice's stop"
echo "ok: a person's run is 404 to a service principal"

# --- It stops its own ---------------------------------------------------------------------------------
bot create dev-ssh slow "Print salsa-run"
want 200
RUN=$(jq -r .id "$RESP")
until_ok 30 grep -q . "$W/slow.vlog" || fail "gate-bot's slow run never asked its model"
bot stop "$RUN"
want 200 '.state == "stopped"' "gate-bot's stop"
follow "$RUN" 10 'any(.[]; .kind == "ended" and .detail.state == "stopped")'
echo "ok: a service principal stops its run while the model thinks"
