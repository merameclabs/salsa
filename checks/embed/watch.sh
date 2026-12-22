#!/usr/bin/env bash
# shellcheck disable=SC2034  # EDGE, TICKET and the like are read by the sourced helpers
# shellcheck disable=SC2154  # NAME_PORT comes from vendor's printf -v
# Watching an embedder's agent, and a kill, black-box in login mode with a test IdP. portal and
# other, two service principals that [embed] lists (role ops), each start a run on the fake desktop
# `desk` (ops) whose model never answers, so each run holds its desktop session open.
# - portal's view ticket for its run's session (`{view}`) joins it from the listed origin as a
#   viewer, and is refused from Salsa's own origin; a view ticket for other's run's session, or for
#   portal's run's session asked by other, is not_found.
# - portal's embed session on dev-ssh waits for a resume. `salsa agent kill` of portal ends it
#   (session.closed, revoked) and portal's run, and its new tickets are agent_killed; other's run
#   goes on.
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
C30=$REPO_ROOT/checks/30-agent-desktops-observe-and-act
CA_DIR=$REPO_ROOT/checks/app
CE=$REPO_ROOT/checks/embed
PIDS=()
cleanup_watch() {
  local p
  touch "$W/release"
  for p in "${PIDS[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  login_cleanup
}
trap cleanup_watch EXIT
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
bot() { # NAME AGENT_FILE OP ARGS...: a principal's runs' call (sp.py); its answer in $W/NAME.json
  local name=$1 af=$2
  shift 2
  python3 -I "$CE/sp.py" "$af" "$@" >"$W/$name.json" 2>"$W/$name.err" ||
    fail "sp.py $* ($name) failed: $(tail -c 600 "$W/$name.err")"
}
session_of() { # NAME AGENT_FILE RUN: waits for the run's session event; its handle on stdout
  local i
  for ((i = 0; i < 30; i++)); do
    bot "$1" "$2" events "$3"
    jq -e '.status == 200' "$W/$1.json" >/dev/null || fail "$1: $(head -c 600 "$W/$1.json")"
    if jq -e 'any(.body.events[]; .kind == "session")' "$W/$1.json" >/dev/null; then
      jq -r '[.body.events[] | select(.kind == "session")][0].detail.handle' "$W/$1.json"
      return 0
    fi
  done
  fail "$1: run $3 opened no session: $(head -c 1500 "$W/$1.json")"
}
vtk() { # NAME AF KEY HANDLE: as gate 52's etk, for a view ticket of HANDLE ({view, user, jwk})
  local name=$1 af=$2 key=$3 jwk url status
  jwk=$(python3 -I "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/jwk.py" "$key") ||
    fail "jwk.py $key failed"
  url="$(jq -r .url "$af")/api/v1/embed/tickets"
  jq -cn --arg v "$4" --arg u "$USER_A" --argjson k "$jwk" '{view: $v, user: $u, jwk: $k}' >"$W/$name.req"
  "$DEV" agent headers --agent-file "$af" --method POST --url "$url" >"$W/$name.h" 2>"$W/$name.err" </dev/null ||
    fail "salsa-dev agent headers ($name) failed: $(tail -c 400 "$W/$name.err")"
  status=$(curl -sS -k -o "$W/$name.body" -w '%{http_code}' -X POST -H @"$W/$name.h" \
    -H 'Content-Type: application/json' --data-binary @"$W/$name.req" "$url") || fail "curl POST $url ($name) failed"
  jq -n --argjson s "$status" --slurpfile b "$W/$name.body" '{status: $s, body: $b[0]}' >"$W/$name.json" 2>/dev/null ||
    fail "$name: the answer ($status) isn't JSON: $(head -c 400 "$W/$name.body")"
  TICKET=$(jq -r 'if .status == 200 then .body.ticket else "" end' "$W/$name.json")
  EDGE=$(jq -r 'if .status == 200 then .body.edge else "" end' "$W/$name.json")
  [[ -z $TICKET ]] || seen "$TICKET"
}
closed_revoked() { # SESSION: the audit has its session.closed with reason revoked
  tcli audit-closed audit list --json --limit 0
  jq -e --arg s "$1" 'any(.entries[]; .action == "session.closed" and .subject == $s
    and .detail.reason == "revoked")' "$W/audit-closed.out" >/dev/null
}

# The fake desktop, for the runs; the fake vendor, whose first answer waits for $W/release.
: >"$W/desk.events"
python3 -I "$C30/fake_desktop.py" "$W/desk.port" "$W/desk.events" 2>"$W/desk.err" &
PIDS+=("$!")
within 15 test -s "$W/desk.port" || fail "the fake desktop wrote no port: $(tail -c 400 "$W/desk.err")"
python3 -I "$CA_DIR/transcript.py" --out "$W/terminal.json" say "I'll run the command." \
  shell "printf 'salsa-%s\\n' run" say "It printed salsa-run." "done"
python3 -I "$CA_DIR/vendor.py" "$W/terminal.json" --port-file "$W/v.port" --log "$W/v.log" \
  --key-sha256 "$KEY_SHA" --hold "0:$W/release" --hold "1:$W/release" 2>"$W/vendor.err" &
PIDS+=("$!")
within 10 test -s "$W/v.port" || fail "the fake vendor wrote no port: $(tail -c 400 "$W/vendor.err")"

_sshd_once
STATE=$W/login
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/login.toml" "$(embed_toml portal other)"
add_target dev-ssh ops
tcli add-desk target add desk --kind vnc --host 127.0.0.1 --port "$(cat "$W/desk.port")" --role ops --replace
want_rc add-desk 0
tcli grant-dave user grant dave@example.test admin
want_rc grant-dave 0
login_start "$W/login.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
WSS=wss://localhost:$PORT/swp
principal portal ops
PORTAL=$SP
principal other ops
sign_in "$W/dave.jar" dave@example.test
req PUT /api/v1/admin/providers/slow -b "$W/dave.jar" "${SO[@]}" "${JSONH[@]}" -H 'If-None-Match: *' \
  --data-binary "$(jq -nc --arg u "http://127.0.0.1:$(cat "$W/v.port")" --arg k "$KEY" \
    '{kind: "anthropic", model: "claude-opus-5-5", base_url: $u, roles: ["ops"], run_tokens: 2000000, key: $k}')"
[[ $HTTP_STATUS == 201 ]] || fail "dave's provider answered $HTTP_STATUS: $(head -c 400 "$RESP")"

# --- Each principal's run holds its desktop open ------------------------------------------------------
bot pc "$W/portal.json" create desk slow "Type salsa in the window"
jq -e '.status == 200' "$W/pc.json" >/dev/null || fail "portal's run: $(head -c 600 "$W/pc.json")"
PRUN=$(jq -r .body.id "$W/pc.json")
bot oc "$W/other.json" create desk slow "Type salsa in the window"
jq -e '.status == 200' "$W/oc.json" >/dev/null || fail "other's run: $(head -c 600 "$W/oc.json")"
ORUN=$(jq -r .body.id "$W/oc.json")
PH=$(session_of pe "$W/portal.json" "$PRUN")
OH=$(session_of oe "$W/other.json" "$ORUN")
[[ $PH == sh-* && $OH == sh-* ]] || fail "the runs' sessions are '$PH' and '$OH'"

# --- portal watches its run's desktop, and no other's -------------------------------------------------
vtk v1 "$W/portal.json" "$K1" "$PH"
ejqf v1 '.status == 200 and (.body.url | test("/swp$"))'
eclaims >"$W/v1.claims"
jq -e --arg sp "$PORTAL" --arg h "$PH" --arg u "$USER_A" '.sub == $sp and .act == "view" and .sid == $h
  and .embed == {user: $u}' "$W/v1.claims" >/dev/null || fail "portal's view ticket's claims: $(cat "$W/v1.claims")"
econnect v1c "$K1" "$HOST" --header 'Sec-Fetch-Site: cross-site' --attach "join:$PH" --attach close
ejqf v1c '.welcome == true and .attach[0].result == "joined" and .attach[0].role == "viewer"'
# Not from Salsa's own origin.
vtk v2 "$W/portal.json" "$K1" "$PH"
econnect v2c "$K1" "$URL" --attach "join:$PH"
erefused v2c embed_origin
# other's run's desktop, to portal; portal's, to other: not_found (an ssh session's handle is the
# Rust test's, an_embed_view_is_minted_only_for_a_desktop_the_principals_agent_drives).
vtk v3 "$W/portal.json" "$K1" "$OH"
ejqf v3 '.status == 404 and .body.error.code == "not_found"'
vtk v4 "$W/other.json" "$K1" "$PH"
ejqf v4 '.status == 404 and .body.error.code == "not_found"'
vtk v5 "$W/other.json" "$K1" "$OH"
ejqf v5 '.status == 200'
echo "ok: an embedder's view ticket watches its own run's desktop, as a viewer from the listed origin; another principal's is not_found"

# --- A kill of portal ends its open embed sessions -----------------------------------------------------
etk o1 "$W/portal.json" "$K1" --user "$USER_A" --target dev-ssh
ejqf o1 '.status == 200'
econnect o1c "$K1" "$HOST" --header 'Sec-Fetch-Site: cross-site' --attach open:dev-ssh
ejqf o1c '.welcome == true and .attach[0].result == "opened"'
S=$(jq -r '.attach[0].session_id' "$W/o1c.json")
V=$(jq -r '.attach[0].viewer_id' "$W/o1c.json")
# Its slot waits for a resume: the session is open.
etk r1 "$W/portal.json" "$K1" --user "$USER_A" --resume "$S" --viewer "$V"
ejqf r1 '.status == 200'
tcli kill agent kill "$PORTAL"
want_rc kill 0
within 20 closed_revoked "$S" || fail "portal's embed session $S didn't end with revoked: $(head -c 1500 "$W/audit-closed.out")"
etk r2 "$W/portal.json" "$K1" --user "$USER_A" --resume "$S" --viewer "$V"
ejqf r2 '.status == 403 and .body.error.code == "agent_killed"'
vtk v6 "$W/portal.json" "$K1" "$PH"
ejqf v6 '.status == 403 and .body.error.code == "agent_killed"'
# other's run goes on, its desktop still other's to watch.
run_state() { # NAME AF RUN STATE_REGEX
  bot "$1" "$2" list
  jq -e --arg r "$3" --arg s "^($4)$" 'any(.body.items[]; .id == $r and (.state | test($s)))' "$W/$1.json" >/dev/null
}
within 20 run_state pl "$W/other.json" "$ORUN" running || fail "other's run isn't running: $(head -c 800 "$W/pl.json")"
vtk v7 "$W/other.json" "$K1" "$OH"
ejqf v7 '.status == 200'
# portal's run's desktop session closed (its views with it): the audit's session.closed for the
# session whose session.opened names its handle.
run_closed() { # HANDLE
  tcli audit-run audit list --json --limit 0
  jq -e --arg h "$1" '[.entries[] | select(.action == "session.opened" and .detail.handle == $h) | .subject] as $s
    | ($s | length) == 1 and any(.entries[]; .action == "session.closed" and .subject == $s[0])' \
    "$W/audit-run.out" >/dev/null
}
within 30 run_closed "$PH" || fail "portal's run's session $PH didn't close: $(head -c 1500 "$W/audit-run.out")"
echo "ok: a kill of the embedder ends its open embed sessions (revoked) and refuses its tickets; another's run goes on"
no_secrets "$W/login"
