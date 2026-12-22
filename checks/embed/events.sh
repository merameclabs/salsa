#!/usr/bin/env bash
# shellcheck disable=SC2034  # EDGE, TICKET and the like are read by the sourced helpers
# shellcheck disable=SC2154  # NAME_PORT comes from vendor's printf -v
# The embedder's users and the events stream, black-box in login mode with a test IdP. portal (roles
# ops and support) is the service principal [embed] lists; other (ops) isn't. Targets: dev-ssh
# (support), ops-ssh (ops), prod-ssh (ops, tagged prod, so the built-in policy holds a command on
# it).
# - Roles: portal's ticket for its user with role support opens dev-ssh from the listed origin, and
#   reaches no ops-ssh (not_found), which portal may use itself; with ops it reaches ops-ssh; a role
#   portal doesn't have (admin) is forbidden.
# - The stream: portal follows its events (embed_events, through the Python SDK) through its embed
#   session's start (with its user) and end; its run on prod-ssh: the run's session started, the
#   held command's confirmation pending, which portal confirms, the run's states from starting
#   through waiting to done, and its session ended. other's run on ops-ssh is never in it, and
#   other's own stream is not_found.
# - A restart: a follower that starts again gets the sessions open now; after a restart and more
#   events than it had read, its old `after` says `missed`, with every new event and the sessions
#   open now (not the one open before the restart).
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
CA_DIR=$REPO_ROOT/checks/app
CE=$REPO_ROOT/checks/embed
PIDS=()
cleanup_events() {
  local p
  for p in "${PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  login_cleanup
}
trap cleanup_events EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
KEY="sk-ant-gate-$(od -An -N12 -tx1 /dev/urandom | tr -d ' \n')"
KEY_SHA=$(printf '%s' "$KEY" | sha256sum | cut -d' ' -f1)
USER_A=alice@host.example

within() { # SECONDS CMD...: CMD until it succeeds, for at most SECONDS
  local deadline=$(($(mono_ms) + $1 * 1000))
  shift
  until "$@"; do
    (($(mono_ms) < deadline)) || return 1
    sleep 0.1
  done
}
bot() { # NAME AGENT_FILE OP ARGS...: a principal's call (sp.py); its answer in $W/NAME.json
  local name=$1 af=$2
  shift 2
  python3 -I "$CE/sp.py" "$af" "$@" >"$W/$name.json" 2>"$W/$name.err" ||
    fail "sp.py $* ($name) failed: $(tail -c 600 "$W/$name.err")"
}
rtk() { # NAME KEY ROLE TARGET: as gate 52's etk, portal's ticket to open TARGET for USER_A with ROLE
  local name=$1 jwk url status
  jwk=$(python3 -I "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/jwk.py" "$2") ||
    fail "jwk.py $2 failed"
  url="$(jq -r .url "$W/portal.json")/api/v1/embed/tickets"
  jq -cn --arg t "$4" --arg r "$3" --arg u "$USER_A" --argjson k "$jwk" \
    '{target: $t, user: $u, role: $r, jwk: $k}' >"$W/$name.req"
  "$DEV" agent headers --agent-file "$W/portal.json" --method POST --url "$url" >"$W/$name.h" 2>"$W/$name.err" </dev/null ||
    fail "salsa-dev agent headers ($name) failed: $(tail -c 400 "$W/$name.err")"
  status=$(curl -sS -k -o "$W/$name.body" -w '%{http_code}' -X POST -H @"$W/$name.h" \
    -H 'Content-Type: application/json' --data-binary @"$W/$name.req" "$url") || fail "curl POST $url ($name) failed"
  jq -n --argjson s "$status" --slurpfile b "$W/$name.body" '{status: $s, body: $b[0]}' >"$W/$name.json" 2>/dev/null ||
    fail "$name: the answer ($status) isn't JSON: $(head -c 400 "$W/$name.body")"
  TICKET=$(jq -r 'if .status == 200 then .body.ticket else "" end' "$W/$name.json")
  EDGE=$(jq -r 'if .status == 200 then .body.edge else "" end' "$W/$name.json")
  [[ -z $TICKET ]] || seen "$TICKET"
}
# portal's stream, followed from $AFTER: each event a line of $W/stream.events, until the jq filter
# UNTIL holds over them all (with JQ ARGS), for at most SECONDS.
AFTER=""
follow() { # SECONDS UNTIL [JQ ARGS...]
  local deadline=$(($(mono_ms) + $1 * 1000)) until=$2
  shift 2
  while (($(mono_ms) <= deadline)); do
    # shellcheck disable=SC2086  # no AFTER is no argument
    bot st "$W/portal.json" stream $AFTER
    jq -e '.status == 200 and (.body.missed | not)' "$W/st.json" >/dev/null ||
      fail "portal's stream answered $(head -c 600 "$W/st.json")"
    jq -c '.body.events[]' "$W/st.json" >>"$W/stream.events"
    AFTER=$(jq -r .body.after "$W/st.json")
    jq -s -e "$@" "$until" "$W/stream.events" >/dev/null && return 0
  done
  fail "portal's stream didn't get to $until: $(tail -c 2000 "$W/stream.events")"
}
# What portal's stream holds now from $AFTER, added to $W/stream.events: a read that expects nothing
# new uses no wait (stream-now), or it would wait out the stream's 2 s for it.
catch_up() {
  # shellcheck disable=SC2086  # no AFTER is no argument
  bot st "$W/portal.json" stream-now $AFTER
  jq -e '.status == 200 and (.body.missed | not)' "$W/st.json" >/dev/null ||
    fail "portal's stream answered $(head -c 600 "$W/st.json")"
  jq -c '.body.events[]' "$W/st.json" >>"$W/stream.events"
  AFTER=$(jq -r .body.after "$W/st.json")
}
vendor() { # NAME: the fake vendor on $W/terminal.json; sets NAME_PORT
  local name=$1
  python3 -I "$CA_DIR/vendor.py" "$W/terminal.json" --port-file "$W/$name.vport" --log "$W/$name.vlog" \
    --key-sha256 "$KEY_SHA" 2>"$W/$name.vendor.err" &
  PIDS+=("$!")
  within 10 test -s "$W/$name.vport" || fail "the fake vendor $name wrote no port: $(tail -c 400 "$W/$name.vendor.err")"
  printf -v "${name}_PORT" '%s' "$(cat "$W/$name.vport")"
}
provider() { # NAME PORT: dave's Anthropic provider on the fake vendor, for ops
  req PUT "/api/v1/admin/providers/$1" -b "$W/dave.jar" "${SO[@]}" "${JSONH[@]}" -H 'If-None-Match: *' \
    --data-binary "$(jq -nc --arg u "http://127.0.0.1:$2" --arg k "$KEY" \
      '{kind: "anthropic", model: "claude-opus-5-5", base_url: $u, roles: ["ops"], run_tokens: 2000000, key: $k}')"
  [[ $HTTP_STATUS == 201 ]] || fail "dave's provider $1 answered $HTTP_STATUS: $(head -c 400 "$RESP")"
}

# A terminal run: one shell call that prints salsa-run, then the end (checks/app/transcript.py's steps).
python3 -I "$CA_DIR/transcript.py" --out "$W/terminal.json" say "I'll run the command." \
  shell "printf 'salsa-%s\\n' run" say "It printed salsa-run." "done"
vendor mine
vendor theirs

_sshd_once
STATE=$W/login
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/login.toml" "$(embed_toml portal)"
add_target dev-ssh support
add_target ops-ssh ops
sshd_allow prod-ssh
tcli add-prod target add prod-ssh --host 127.0.0.1 --port "$SSHD_PORT" --user "$SSHD_USER" \
  --host-key "$SSHD_HOSTKEY" --role ops --tag prod --replace
want_rc add-prod 0
tcli grant-dave user grant dave@example.test admin
want_rc grant-dave 0
login_start "$W/login.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
WSS=wss://localhost:$PORT/swp
principal portal ops support
principal other ops
sign_in "$W/dave.jar" dave@example.test
provider mine "$mine_PORT"
provider theirs "$theirs_PORT"

# Where portal's stream starts: what it holds now (its own events, none yet).
: >"$W/stream.events"
bot s0 "$W/portal.json" stream-now
jq -e '.status == 200 and .body.events == [] and .body.missed == false' "$W/s0.json" >/dev/null ||
  fail "portal's stream, before anything: $(head -c 600 "$W/s0.json")"
AFTER=$(jq -r .body.after "$W/s0.json")
BASE0=$AFTER

# --- A host's user, limited to their role --------------------------------------------------------------
rtk r1 "$K1" support dev-ssh
ejqf r1 '.status == 200'
econnect r1c "$K1" "$HOST" --header 'Sec-Fetch-Site: cross-site' --attach open:dev-ssh --attach close
ejqf r1c '.welcome == true and .attach[0].result == "opened"'
S=$(jq -r '.attach[0].session_id' "$W/r1c.json")
rtk r2 "$K1" support ops-ssh
ejqf r2 '.status == 404 and .body.error.code == "not_found"'
rtk r3 "$K1" ops ops-ssh
ejqf r3 '.status == 200'
rtk r4 "$K1" admin dev-ssh
ejqf r4 '.status == 403 and .body.error.code == "forbidden" and (.body.error.message | contains("ops, support"))'
echo "ok: a host's user reaches only their role's targets, and a role the principal may not grant is forbidden"

# --- The events stream ------------------------------------------------------------------------------------
# The embed session's start, with its user, and its end.
follow 20 'any(.[]; .type == "session.ended" and .session == $s)' --arg s "$S"
jq -s -e --arg s "$S" --arg u "$USER_A" '
  (map(select(.session == $s)) | map(.type)) == ["session.started", "session.ended"]
  and any(.[]; .session == $s and .type == "session.started" and .target == "dev-ssh" and .user == $u
    and .kind == "terminal" and .run == null)' "$W/stream.events" >/dev/null ||
  fail "portal's embed session $S in its stream: $(cat "$W/stream.events")"
echo "ok: the events stream follows an embed session's start, with its user, and its end"

# portal's run on prod-ssh, held at its command; other's run on ops-ssh, beside it.
bot c1 "$W/portal.json" create prod-ssh mine "Print salsa-run"
ejqf c1 '.status == 200'
RUN=$(jq -r .body.id "$W/c1.json")
bot c2 "$W/other.json" create ops-ssh theirs "Print salsa-run"
ejqf c2 '.status == 200'
THEIRS=$(jq -r .body.id "$W/c2.json")
follow 60 'any(.[]; .type == "confirmation.pending")'
AP=$(jq -rs --arg r "$RUN" 'map(select(.type == "confirmation.pending" and .run == $r))[0].approval' "$W/stream.events")
[[ $AP == ap-* ]] || fail "the pending confirmation names no approval of $RUN: $(cat "$W/stream.events")"
jq -s -e --arg a "$AP" 'any(.[]; .type == "confirmation.pending" and .approval == $a and .target == "prod-ssh"
  and (.command | contains("salsa-")) and (.expires_at | length) > 0)' "$W/stream.events" >/dev/null ||
  fail "the pending confirmation's members: $(cat "$W/stream.events")"
bot d1 "$W/portal.json" decide "$RUN" "$AP" confirm
ejqf d1 '.status == 200 and .body.decision == "confirmed"'
follow 60 'any(.[]; .type == "run.state" and .run == $r and .state == "done")
  and any(.[]; .type == "session.ended" and .run == $r)' --arg r "$RUN"
# Its states, in order: starting, then running, held (waiting), running again, and done last.
jq -s -e --arg r "$RUN" '
  [.[] | select(.type == "run.state" and .run == $r) | .state] as $s
  | ($s | index("waiting")) as $w
  | $w != null and $s[0] == "starting" and $s[-1] == "done"
  and ($s[0:$w] | index("running")) != null and ($s[($w + 1):] | index("running")) != null
  and all(.[]; .type != "run.state" or .run != $r or .target == "prod-ssh")' "$W/stream.events" >/dev/null ||
  fail "portal's run's states: $(jq -sc --arg r "$RUN" '[.[] | select(.run == $r) | [.type, .state]]' "$W/stream.events")"
# Its session: started (an agent's, with its handle) and ended, around the confirmation.
jq -s -e --arg r "$RUN" '
  [.[] | select(.run == $r and (.type | startswith("session.")))] as $s
  | ($s | map(.type)) == ["session.started", "session.ended"] and $s[0].kind == "agent"
  and ($s[0].handle | startswith("sh-")) and $s[0].target == "prod-ssh" and ($s[1].reason | length) > 0
  and $s[0].seq < (map(select(.type == "confirmation.pending")) | .[0].seq)' "$W/stream.events" >/dev/null ||
  fail "portal's run's session in its stream: $(cat "$W/stream.events")"
echo "ok: the events stream follows a run's session, its pending confirmation and its states to done"

# other's run ends done too, and none of it is portal's; other isn't an embedder, so no stream.
other_done() {
  bot ol "$W/other.json" list
  jq -e --arg r "$THEIRS" 'any(.body.items[]; .id == $r and .state == "done")' "$W/ol.json" >/dev/null
}
within 60 other_done || fail "other's run didn't end done: $(head -c 800 "$W/ol.json")"
catch_up
jq -s -e --arg r "$THEIRS" 'all(.[]; (.run // "") != $r and (.target // "") != "ops-ssh")' "$W/stream.events" >/dev/null ||
  fail "portal's stream holds other's run: $(cat "$W/stream.events")"
bot o1 "$W/other.json" stream
ejqf o1 '.status == 404 and .body.code == "not_found"'
echo "ok: another principal's events are never in an embedder's stream, and its own is not_found to it"

# --- A restart --------------------------------------------------------------------------------------------
# portal's user opens dev-ssh and leaves it open (no close: the slot waits for a resume); a follower
# that starts again (no after) gets it in sessions.
rtk k1 "$K1" support dev-ssh
ejqf k1 '.status == 200'
econnect k1c "$K1" "$HOST" --header 'Sec-Fetch-Site: cross-site' --attach open:dev-ssh
ejqf k1c '.welcome == true and .attach[0].result == "opened"'
KEPT=$(jq -r '.attach[0].session_id' "$W/k1c.json")
follow 10 'any(.[]; .type == "session.started" and .session == $s)' --arg s "$KEPT"
bot sn "$W/portal.json" stream
jq -e --arg s "$KEPT" '.status == 200 and .body.missed == false
  and (.body.sessions | map(.session) | index($s)) != null and all(.body.sessions[]; .type == "session.started")' \
  "$W/sn.json" >/dev/null || fail "portal's stream started again, without $KEPT open: $(head -c 2000 "$W/sn.json")"
# Every event portal's stream keeps, read later than the catch-up above: none of other's run in it.
jq -e --arg r "$THEIRS" 'all(.body.events[]; (.run // "") != $r and (.target // "") != "ops-ssh")' "$W/sn.json" >/dev/null ||
  fail "portal's stream holds other's run, read from its start: $(head -c 3000 "$W/sn.json")"
bot sf "$W/portal.json" stream-now "$AFTER"
ejqf sf '.status == 200 and .body.sessions == null'
OLD=$AFTER
# Restart, then more events than the old server gave (a restarted server's seq past the follower's
# after): sessions opened and closed, two events each.
GAVE=$((OLD - BASE0))
((GAVE > 0)) || fail "the old server gave no events ($BASE0 to $OLD)"
salsa_stop
login_start "$W/login.toml"
NEW=()
for ((i = 1; i <= GAVE / 2 + 1; i++)); do
  rtk "n$i" "$K1" support dev-ssh
  ejqf "n$i" '.status == 200'
  econnect "n${i}c" "$K1" "$HOST" --header 'Sec-Fetch-Site: cross-site' --attach open:dev-ssh --attach close
  ejqf "n${i}c" '.welcome == true and .attach[0].result == "opened"'
  NEW+=("$(jq -r '.attach[0].session_id' "$W/n${i}c.json")")
done
# Each of the new sessions' starts and ends, the first's too (none of the new server's skipped), and
# missed; the session open before the restart isn't open now.
bot m1 "$W/portal.json" stream "$OLD"
jq -e --argjson n "$(printf '%s\n' "${NEW[@]}" | jq -R . | jq -s .)" --argjson old "$OLD" --arg k "$KEPT" '
  .status == 200 and .body.missed == true
  and ([.body.events[] | select(.type == "session.started") | .session] == $n)
  and ([.body.events[] | select(.type == "session.ended") | .session] == $n)
  and all(.body.events[]; .seq > $old) and .body.after >= (.body.events | map(.seq) | max)
  and (.body.sessions | map(.session) | index($k)) == null' "$W/m1.json" >/dev/null ||
  fail "portal's stream from before the restart (after=$OLD, new ${NEW[*]}): $(head -c 3000 "$W/m1.json")"
bot m2 "$W/portal.json" stream-now "$(jq -r .body.after "$W/m1.json")"
ejqf m2 '.status == 200 and .body.missed == false and .body.sessions == null'
echo "ok: after a restart, an after from before it says missed, skips none of the new events, and the sessions open now"
no_secrets "$W/login"
