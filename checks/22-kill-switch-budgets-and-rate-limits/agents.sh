#!/usr/bin/env bash
# Gate 22: a person's agents and their kill switch, black-box, through the contract's operations:
# app_list (GET /api/v1/me/apps), connector_token_list (GET /api/v1/me/connector-tokens), agent_kill
# and agent_lift (POST /api/v1/me/agents/{id}/kill|lift, the id percent-encoded). The old page's GET
# /api/agents and POST /api/agents/kill|lift are gone.
# - The old routes are in neither route table; the four operations are in api/openapi.json with
#   the session scheme alone. No session is 401, and a cross-site request 403, as problem details.
# - app_list: the caller's apps (grants), newest first; connector_token_list: their live connector
#   tokens, newest first; each item exactly, with its agent, sessions, jobs and kill; bob sees
#   only his.
# - The bodies refused; 404 for an agent that isn't the caller's; a lift of what isn't killed
#   stores nothing; a kill's answer, and a second kill answering the first with nothing stored; a
#   CLI kill isn't liftable from the page (403); the lift.
# - --dev: the person's lists are 403; dev killed and lifted through agent_kill and agent_lift,
#   and admin_kill_list showing it.
set -euo pipefail
source "$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits/lib.sh"
trap cleanup22 EXIT

j() { jq -nc "$@"; }
RFC='^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$'
APP_KEYS='["id", "client_id", "name", "kind", "assurance", "created_at", "last_used_at", "targets", "agent", "sessions", "jobs", "killed", "etag"]'
TOKEN_KEYS='["id", "name", "tools", "targets", "created_at", "expires_at", "last_used_at", "agent", "sessions", "jobs", "killed", "etag"]'
KILL_KEYS='["agent", "kind", "name", "kill", "at", "by", "by_who", "reason", "done_at", "sessions", "jobs", "unreached"]'

problem() { # NAME STATUS CODE [DETAIL]: $W/NAME.json is the contract's problem details for them
  jqe "$1" '.status == $s and .type == "application/problem+json"
    and (.body | keys_unsorted == ["type", "title", "status", "detail", "code", "retryable", "errors"])
    and .body.status == $s and .body.code == $c and ($d == "" or .body.detail == $d)' \
    --argjson s "$2" --arg c "$3" --arg d "${4:-}"
}

# 1. The routes: the old page's are gone, and the contract's operations are what a browser asks.
"$SALSA_BIN" routes --json >"$W/routes.json" || fail "salsa routes --json failed"
"$SALSA_BIN" routes --dev --json >"$W/dev-routes.json" || fail "salsa routes --dev --json failed"
for f in routes dev-routes; do
  jq -e 'all(.routes[]; .path | IN("/api/agents", "/api/agents/kill", "/api/agents/lift") | not)' "$W/$f.json" >/dev/null ||
    fail "$f.json still has the old page's /api/agents, /api/agents/kill or /api/agents/lift"
done
for r in "get /me/apps app_list" "get /me/connector-tokens connector_token_list" \
  "post /me/agents/{id}/kill agent_kill" "post /me/agents/{id}/lift agent_lift"; do
  read -r m p op <<<"$r"
  jq -e --arg m "$m" --arg p "$p" --arg op "$op" '.paths[$p][$m] | .operationId == $op and .security == [{"session": []}]' \
    "$REPO_ROOT/api/openapi.json" >/dev/null || fail "api/openapi.json has no $op ($m $p) with the session scheme alone"
done
echo "ok: the routes"

STATE=$W/login
conn_env
BU=$(user_id bob@example.test)
mint t1 "$ALICE" first shell_run,wait_event dev-ssh
T1=$CT
P1=$(tp "$CT_ID" "$AU")
# The tokens' created_at (in seconds) differ, so "newest first" is one order: t2 is minted once
# the clock is past t1's second, and what doesn't touch alice's tokens is done meanwhile.
mint tb "$BOB" bobs shell_run lab-ssh
PB=$(tp "$CT_ID" "$BU")
client_add app-k --redirect-uri https://app-k.example/cb --display-name "App K"
flow consent "$ALICE" app-k https://app-k.example/cb
[[ -n $TOKEN ]] || fail "alice's consent to App K gave no token: $(head -c 400 "$W/consent.json")"
GP=$(composite_of "$MC" "$AU")
until_ok 5 newer_than "$(jqr t1 .body.created_at)" || fail "the clock didn't pass t1's created_at"
mint t2 "$ALICE" second shell_run dev-ssh
P2=$(tp "$CT_ID" "$AU")

# 2. The lists, and their counts: the apps (kind client), then the connector tokens, each whole
# (one page).
ajq g1a apps --cookie="$ALICE"
ajq g1t tokens --cookie="$ALICE"
ajq gba apps --cookie="$BOB"
ajq gbt tokens --cookie="$BOB"
ajs
jqe g1a '.status == 200 and (.body | keys == ["items", "next_cursor"]) and .body.next_cursor == null
  and [.body.items[].agent] == [$gp]
  and all(.body.items[]; keys_unsorted == $k and .sessions == 0 and .jobs == 0 and .killed == null)
  and [.body.items[].name] == ["App K"]' --arg gp "$GP" --argjson k "$APP_KEYS"
jqe g1t '.status == 200 and (.body | keys == ["items", "next_cursor"]) and .body.next_cursor == null
  and [.body.items[].agent] == [$p2, $p1]
  and all(.body.items[]; keys_unsorted == $k and .sessions == 0 and .jobs == 0 and .killed == null)
  and [.body.items[].name] == ["second", "first"]' --arg p1 "$P1" --arg p2 "$P2" --argjson k "$TOKEN_KEYS"
jqe gba '.status == 200 and .body == {"items": [], "next_cursor": null}'
jqe gbt '.status == 200 and [.body.items[].agent] == [$pb] and .body.next_cursor == null' --arg pb "$PB"
mj o1 call --token "$T1" session_open '{"target": "dev-ssh", "open_key": "k1"}'
complete o1
mj r1 call --token "$T1" shell_run "$(j --arg h "$(jqr o1 .sc.handle)" '{handle: $h, cmd: "sleep 621", yield_ms: 0}')"
complete r1
J1=$(job_of r1)
until_alive 10 "$J1"

# The list again, then 3. access, 4. the bodies and 5. only the caller's agents: calls that
# change nothing, made in turn in one agents22.py, and each answer checked after.
ajq g2 tokens --cookie="$ALICE"
ajq a1 apps
ajq a1t tokens
ajq a2 apps --cookie="$ALICE" --site cross-site
ajq a2t tokens --cookie="$ALICE" --site cross-site
ajq a3 kill --cookie="$ALICE" --site cross-site "$P1"
ajq a4 lift --cookie="$ALICE" --site same-site "$P1"
# KillRequest's refusals, each with its errors (in, name, detail): the old page's {"id": …} body is
# one of them.
NOT_OBJECT='must be an object: {"reason"}'
REASON_RULE='is at most 200 characters, with no control characters'
n=0 bad=()
for x in \
  "$(j '{raw: "{\"reason\": 5}", name: "/reason", detail: "must be a string"}')" \
  "$(j '{raw: "{\"reason\": \"r\", \"x\": 1}", name: "/x", detail: "isn'"'"'t a member of KillRequest"}')" \
  "$(j --arg p "$P1" '{raw: ({id: $p} | tojson), name: "/id", detail: "isn'"'"'t a member of KillRequest"}')" \
  "$(j '{raw: "not json", name: "", detail: "the body must be JSON: expected ident at line 1 column 2"}')" \
  "$(j --arg d "$NOT_OBJECT" '{raw: "[]", name: "", detail: $d}')" \
  "$(j --arg d "$REASON_RULE" '{raw: ({reason: ("r" * 201)} | tojson), name: "/reason", detail: $d}')" \
  "$(j --arg d "$REASON_RULE" '{raw: "{\"reason\": \"a\\tb\"}", name: "/reason", detail: $d}')"; do
  n=$((n + 1))
  ajq "bad$n" kill --cookie="$ALICE" --raw "$(jq -r .raw <<<"$x")" "$P1"
  bad+=("bad$n $x")
done
ajq badlift lift --cookie="$ALICE" --raw '{"id": 5}' "$P1"
ajq big kill --cookie="$ALICE" --raw "$(j --arg p "$(printf 'x%.0s' $(seq 5000))" '{reason: $p}')" "$P1"
nf=()
for who in "BOB $P1" "BOB $GP" "ALICE $PB" "ALICE sp-000000000000000000000000" "ALICE ct-000000000000000000000000/for:$AU" "ALICE dev"; do
  read -r c id <<<"$who"
  for op in kill lift; do
    n=$((n + 1))
    ajq "nf$n" "$op" --cookie="${!c}" "$id"
    nf+=("nf$n $id")
  done
done
ajq nk lift --cookie="$ALICE" "$P1"
ajq nkt tokens --cookie="$ALICE"
ajs
jqe g2 'any(.body.items[]; .agent == $p1 and .sessions == 1 and .jobs == 1)' --arg p1 "$P1"
echo "ok: the lists"

SIGN_IN='sign in first: no live sign-in session, and no Authorization header'
SAME_ORIGIN="a browser's request must come from Salsa's own pages (Sec-Fetch-Site: same-origin)"
problem a1 401 unauthenticated "$SIGN_IN"
problem a1t 401 unauthenticated "$SIGN_IN"
for x in a2 a2t a3 a4; do problem "$x" 403 forbidden "$SAME_ORIGIN"; done
echo "ok: access"

for x in "${bad[@]}"; do
  read -r name e <<<"$x"
  problem "$name" 400 invalid_request "$(jq -r 'if .name == "" then "the body: " else .name + ": " end + .detail' <<<"$e")"
  jqe "$name" '.body.errors == [{"in": "body", "name": $e.name, "detail": $e.detail}]' --argjson e "$e"
done
# agent_lift reads no body: one is ignored, as if none were sent (a lift of what isn't killed).
jqe badlift '.status == 204 and .body == ""'
jqe big '.status == 413'
[[ $(db 'SELECT count(*) FROM kills') == '[0]' ]] || fail "a refused body stored a kill"
echo "ok: the bodies refused"

# 5. Only the caller's agents.
for x in "${nf[@]}"; do
  read -r name id <<<"$x"
  problem "$name" 404 not_found "no agent $id acts for you"
done
# A lift of what isn't killed: 204, and nothing stored or audited; the agent stays unkilled.
jqe nk '.status == 204 and .body == ""'
jqe nkt 'any(.body.items[]; .agent == $p1 and .killed == null)' --arg p1 "$P1"
[[ $(db 'SELECT count(*) FROM kills') == '[0]' ]] || fail "a refused kill or lift stored a row"
"$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" </dev/null |
  jq -e --arg p "$P1" 'all(.entries[]; .action != "agent.lifted" or .subject != $p)' >/dev/null ||
  fail "a lift of what isn't killed was audited"
echo "ok: 404 for another's agent; a lift of what isn't killed changes nothing"

# 6. A kill, and a second one.
aj k1 kill --cookie="$ALICE" "$P1"
jqe k1 '.status == 200 and (.body | keys_unsorted == $keys)
  and (.body.at | test($rfc)) and (.body.done_at | test($rfc)) and .body.by == $au
  and .body.by_who == "alice@example.test" and .body.reason == ""
  and .body.sessions == 1 and .body.jobs == 1 and .body.unreached == []
  and .body.agent == $p1 and .body.kind == "connector" and .body.name == "first"' \
  --arg rfc "$RFC" --arg au "$AU" --arg p1 "$P1" --argjson keys "$KILL_KEYS"
K1=$(jqr k1 .body.kill)
all_gone "$J1"
ajq k2 kill --cookie="$ALICE" "$P1"
ajq g3 tokens --cookie="$ALICE"
ajq gb2 tokens --cookie="$BOB"
ajq gb2a apps --cookie="$BOB"
ajs
jqe k2 '.status == 200 and .body == $k[0].body' --slurpfile k "$W/k1.json"
[[ $(kill_rows "$P1" | wc -l) == 1 ]] || fail "a second kill stored a row: $(kill_rows "$P1")"
"$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" </dev/null |
  jq -e --arg p "$P1" '[.entries[] | select(.action == "agent.killed" and .subject == $p)] | length == 1' >/dev/null ||
  fail "a second kill was audited"
jqe g3 'any(.body.items[]; .agent == $p1 and .sessions == 0 and .jobs == 0
  and (.killed | keys_unsorted == ["kill", "at", "by", "by_who", "reason", "liftable"])
  and .killed.kill == $k[0].body.kill and .killed.at == $k[0].body.at and .killed.by == $au
  and .killed.by_who == $k[0].body.by_who and .killed.liftable == true)' \
  --arg p1 "$P1" --arg au "$AU" --slurpfile k "$W/k1.json"
jqe gb2 '[.body.items[].agent] == [$pb] and .body.items[0].killed == null and .body.next_cursor == null' --arg pb "$PB"
jqe gb2a '.status == 200 and .body == {"items": [], "next_cursor": null}'
echo "ok: the kill, and a second one that answers the first"

# 7. A kill made with the CLI: not liftable from the page.
tcli kc agent kill "$GP"
want_rc kc 0
ajq g4 apps --cookie="$ALICE"
ajq lc lift --cookie="$ALICE" "$GP"
ajs
jqe g4 'any(.body.items[]; .agent == $gp and .killed.by == $cli and .killed.liftable == false)' \
  --arg gp "$GP" --arg cli "cli:$(id -u)"
problem lc 403 forbidden "an admin killed this agent: only an admin can lift it"
tcli lcc agent lift "$GP"
want_rc lcc 0

# 8. The lift.
ajq l1 lift --cookie="$ALICE" "$P1"
ajq g5 tokens --cookie="$ALICE"
ajq l2 lift --cookie="$ALICE" "$P1"
ajs
jqe l1 '.status == 204 and .body == ""'
jqe g5 'any(.body.items[]; .agent == $p1 and keys_unsorted == $k and .killed == null)' --arg p1 "$P1" --argjson k "$TOKEN_KEYS"
# The second lift finds nothing killed: 204, and nothing more stored or audited.
jqe l2 '.status == 204 and .body == ""'
kill_rows "$P1" | jq -se 'length == 2 and .[0][1] == "kill" and .[1][1] == "lift"' >/dev/null ||
  fail "P1's kill rows after two lifts: $(kill_rows "$P1")"
audit_has agent.lifted "^$AU\$" "^$(regex_quote "$P1")\$" ".kill == $K1"
"$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" </dev/null |
  jq -e --arg p "$P1" '[.entries[] | select(.action == "agent.lifted" and .subject == $p)] | length == 1' >/dev/null ||
  fail "the second lift was audited"
echo "ok: the CLI's kill refused to the page; the lift"

# 9. --dev.
salsa_stop || fail "salsa serve didn't stop cleanly"
printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\n\n' \
  "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY" >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
PUBLIC=$URL
# --dev's browser has no apps or tokens: the person's lists are 403. Dev's kill shows in
# admin_kill_list (--dev's browser is an admin): none before, dev's after, none after the lift.
ajq d1a apps
ajq d1t tokens
ajq d1k kills
ajq d2 kill dev
ajq d2k kills
ajq d3 kill --raw '[]' dev
ajq d4 kill sp-000000000000000000000000
ajq d5 lift dev
ajq d5k kills
ajs
NO_APPS='connected apps and connector tokens belong to people who sign in'
problem d1a 403 forbidden "$NO_APPS"
problem d1t 403 forbidden "$NO_APPS"
jqe d1k '.status == 200 and .body == {"items": [], "next_cursor": null}'
jqe d2 '.status == 200 and (.body | keys_unsorted == $keys) and .body.agent == "dev" and .body.kind == "dev"
  and .body.name == "dev" and .body.by == "dev" and .body.by_who == "dev" and .body.reason == ""
  and .body.sessions == 0 and .body.jobs == 0 and .body.unreached == []' --argjson keys "$KILL_KEYS"
jqe d2k '.status == 200 and .body.items == [$k[0].body] and .body.next_cursor == null' --slurpfile k "$W/d2.json"
problem d3 400 invalid_request "the body: $NOT_OBJECT"
problem d4 404 not_found
jqe d5 '.status == 204 and .body == ""'
jqe d5k '.status == 200 and .body == {"items": [], "next_cursor": null}'
audit_has agent.killed '^dev$' '^dev$' '.reason == ""'
audit_has agent.lifted '^dev$' '^dev$' 'has("kill")'
echo "ok: --dev's dev agent, through agent_kill and agent_lift"
