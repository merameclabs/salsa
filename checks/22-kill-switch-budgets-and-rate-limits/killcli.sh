#!/usr/bin/env bash
# Gate 22: `salsa agent`, the kill log and restarts, black-box.
# 1. With no server running: the store's version; the id rules and every refusal, with nothing
#    stored; a kill and a lift, each with its audit entry; `--wait-ms 0`'s line; a second kill
#    stores nothing; `salsa agent killed` as a table and as JSON; lifting what isn't killed.
# 2. With a server (login mode): a service principal's REST job; `salsa agent kill` prints its
#    outcome within 2 s and the job is gone; REST (403), `salsa exec` (125) and MCP say
#    agent_killed; a CLI kill of alice's token is shown to her as not liftable (connector_token_list),
#    and her lift (agent_lift) is 403.
# 3. Restarts: a kill survives one; a kill made while the server is down is enforced when it starts;
#    `salsa agent lift` serves calls again.
# 4. --dev: dev killed with the CLI, refused, shown to the page (admin_kill_list) and not liftable
#    there (agent_lift: 403), lifted. A kill of dev made while the server is down, with dev's job
#    running: the server starts, and enforces it.
set -euo pipefail
source "$REPO_ROOT/checks/22-kill-switch-budgets-and-rate-limits/lib.sh"
trap cleanup22 EXIT
# The store's version as the build knows it: tools/checks/schema_version.py reads it from
# store.rs, so a new version is no edit here.
STORE_VERSION=$(python3 -I "$REPO_ROOT/tools/checks/schema_version.py")

j() { jq -nc "$@"; }
gone() { ! job_alive "$1"; }
enforced() { [[ -n $(kill_rows "$1" | jq -r 'select(.[1] == "kill" and .[4] != null) | .[0]') ]]; }
newest_enforced() { kill_rows "$1" | jq -se 'last | .[1] == "kill" and .[4] != null' >/dev/null; }
out_is() { # NAME TEXT: stdout of tcli NAME is exactly TEXT
  [[ $(cat "$W/$1.out") == "$2" ]] || fail "$1 printed '$(head -c 400 "$W/$1.out")', want '$2'"
}
err_is() { # NAME TEXT: stderr of tcli NAME is exactly TEXT
  [[ $(cat "$W/$1.err") == "$2" ]] || fail "$1's stderr is '$(head -c 400 "$W/$1.err")', want '$2'"
}
killed_entries() { # AGENT: how many agent.killed entries AGENT has
  "$SALSA_BIN" audit list --json --limit 0 --state-dir "$STATE" </dev/null |
    jq --arg a "$1" '[.entries[] | select(.action == "agent.killed" and .subject == $a)] | length'
}

STATE=$W/login
conn_env
principal svc ops
CLI=cli:$(id -u)
mint ka "$ALICE" alice-cli shell_run,wait_event dev-ssh
TAP=$(tp "$CT_ID" "$AU")
mint kw "$ALICE" downkill shell_run,wait_event dev-ssh
TW=$CT
TWP=$(tp "$CT_ID" "$AU")
salsa_stop || fail "salsa serve didn't stop cleanly"

# 1. Without a server.
# The build's version (version 14 adds open_sessions, version 15 preferences…).
[[ $(db 'PRAGMA user_version') == "[$STORE_VERSION]" ]] ||
  fail "the store's version is $(db 'PRAGMA user_version'), want $STORE_VERSION"
[[ $(db "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'kills'") == '["kills"]' ]] ||
  fail "the store has no kills table"
n=0
for id in nope "sp-xyz" "$AU" "mc-000000000000000000000000" "ct-000000000000000000000000/for:nope" "dev/for:$AU"; do
  n=$((n + 1))
  tcli "bad$n" agent kill "$id"
  want_rc "bad$n" 1
  err_is "bad$n" "salsa agent: $id isn't an agent: dev, sp-…, mc-…/for:u-…, ct-…/for:u-… or ru-…/for:u-…"
done
for id in sp-000000000000000000000000 "mc-000000000000000000000000/for:$AU" "ct-000000000000000000000000/for:$AU" \
  "$(tp "${TAP%%/*}" u-000000000000000000000000)"; do
  n=$((n + 1))
  tcli "bad$n" agent kill "$id"
  want_rc "bad$n" 1
  err_is "bad$n" "salsa agent: no agent $id"
done
for reason in "$(printf 'x%.0s' $(seq 201))" $'two\nlines' $'tab\there'; do
  n=$((n + 1))
  tcli "bad$n" agent kill "$SP" --reason "$reason"
  want_rc "bad$n" 1
  grep -qF -- "--reason" "$W/bad$n.err" || fail "bad$n: the refusal doesn't name --reason: $(cat "$W/bad$n.err")"
done
[[ $(db 'SELECT count(*) FROM kills') == '[0]' ]] || fail "a refused kill stored a row"
echo "ok: the refusals, with nothing stored"

tcli k1 agent kill "$SP" --reason gate --wait-ms 0
want_rc k1 0
out_is k1 "killed $SP; salsa serve will enforce it when it runs"
kill_rows "$SP" >"$W/k1.rows"
jq -se --arg cli "$CLI" 'length == 1 and .[0][1] == "kill" and .[0][2] == $cli and .[0][3] == "gate"
  and .[0][4] == null and .[0][5] == null' "$W/k1.rows" >/dev/null || fail "the kill's row: $(cat "$W/k1.rows")"
K1=$(jq -s '.[0][0]' "$W/k1.rows")
audit_has agent.killed "^$CLI\$" "^$SP\$" ".kill == $K1 and .reason == \"gate\" and keys == [\"kill\", \"reason\"]"
tcli k1again agent kill "$SP" --wait-ms 0
want_rc k1again 0
grep -qE "^$SP was already killed at [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}Z by $CLI\$" "$W/k1again.out" ||
  fail "a second kill printed '$(cat "$W/k1again.out")'"
[[ $(kill_rows "$SP" | wc -l) == 1 ]] || fail "a second kill stored a row"
[[ $(killed_entries "$SP") == 1 ]] || fail "a second kill was audited"
tcli list1 agent killed
want_rc list1 0
[[ $(head -n 1 "$W/list1.out" | tr -s ' ') == "AGENT KILLED_AT BY SESSIONS JOBS REASON" ]] ||
  fail "salsa agent killed's header: $(head -n 1 "$W/list1.out")"
[[ $(sed -n 2p "$W/list1.out" | tr -s ' ' | cut -d' ' -f1,3-6) == "$SP $CLI - - gate" ]] ||
  fail "salsa agent killed's row: $(sed -n 2p "$W/list1.out")"
[[ $(wc -l <"$W/list1.out") == 2 ]] || fail "salsa agent killed lists more than one kill: $(cat "$W/list1.out")"
tcli list1j agent killed --json
want_rc list1j 0
jq -e --arg sp "$SP" --arg cli "$CLI" --argjson k "$K1" '(keys == ["killed"]) and (.killed | length == 1)
  and (.killed[0] | keys_unsorted == ["agent", "kill", "at", "by", "reason", "done_at", "sessions", "jobs", "unreached"])
  and .killed[0].agent == $sp and .killed[0].kill == $k and (.killed[0].at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}Z$"))
  and .killed[0].by == $cli and .killed[0].reason == "gate" and .killed[0].done_at == null
  and .killed[0].sessions == null and .killed[0].jobs == null and .killed[0].unreached == []' "$W/list1j.out" >/dev/null ||
  fail "salsa agent killed --json: $(head -c 600 "$W/list1j.out")"
tcli l0 agent lift dev
want_rc l0 1
err_is l0 "salsa agent: dev isn't killed"
tcli l1 agent lift "$SP" --wait-ms 0
want_rc l1 0
out_is l1 "lifted $SP"
kill_rows "$SP" >"$W/l1.rows"
jq -se --arg cli "$CLI" 'length == 2 and .[1][1] == "lift" and .[1][2] == $cli and .[1][3] == "" and .[1][5] == null' \
  "$W/l1.rows" >/dev/null || fail "the lift's row: $(cat "$W/l1.rows")"
audit_has agent.lifted "^$CLI\$" "^$SP\$" ".kill == $K1 and keys == [\"kill\"]"
tcli list2j agent killed --json
want_rc list2j 0
jq -e '. == {"killed": []}' "$W/list2j.out" >/dev/null || fail "after the lift: $(head -c 300 "$W/list2j.out")"
echo "ok: the CLI without a server"

# 2. With a server: a service principal's job, killed with the CLI.
oauth_restart
AF=$W/svc.json
rest r1 POST /sessions '{"target": "dev-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "the service principal's session answered $HTTP_STATUS"
HS=$(jq -er .handle "$W/r1.body")
rest r2 POST "/sessions/$HS/jobs" '{"cmd": "sleep 611", "yield_ms": 0}'
[[ $HTTP_STATUS == 201 ]] || fail "the service principal's job answered $HTTP_STATUS"
JS=$(jq -er .job "$W/r2.body")
until_alive 10 "$JS"
t0=$(stamp)
tcli k2 agent kill "$SP" --reason "gate two"
ms=$(ms_since "$t0")
want_rc k2 0
out_is k2 "killed $SP: 1 session closed, 1 job stopped"
((ms < 2000)) || fail "salsa agent kill took $ms ms"
all_gone "$JS"
rest r3 GET /sessions
rest_err r3 403 agent_killed false
jq -e --arg sp "$SP" '.error.message | test("^agent " + $sp + " was killed at [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}Z [(]gate two[)]; its calls are refused until a person lifts the kill$")' \
  "$W/r3.body" >/dev/null || fail "agent_killed's message: $(cat "$W/r3.body")"
acli e1 "$AF" exec dev-ssh -- true
[[ $RC == 125 ]] || fail "salsa exec as a killed agent exited $RC"
grep -qE "^salsa: agent_killed: agent $SP was killed at .* \(gate two\); its calls are refused until a person lifts the kill\$" "$W/e1.err" ||
  fail "salsa exec's line: $(cat "$W/e1.err")"
sp_tool s1 "$AF" session_open '{"target": "dev-ssh"}'
err_tool s1 agent_killed
jqe s1 '.sc.retryable == false'
echo "ok: the CLI's kill enforced in $ms ms; REST, salsa exec and MCP refused"

# A kill made with the CLI can't be lifted from the page.
tcli k3 agent kill "$TAP"
want_rc k3 0
out_is k3 "killed $TAP: 0 sessions closed, 0 jobs stopped"
aj g1 tokens --cookie="$ALICE"
jqe g1 '.status == 200 and any(.body.items[]; .agent == $tp and .killed.by == $cli and .killed.liftable == false)' \
  --arg tp "$TAP" --arg cli "$CLI"
aj p1 lift --cookie="$ALICE" "$TAP"
jqe p1 '.status == 403 and .type == "application/problem+json" and .body.code == "forbidden"
  and .body.detail == "an admin killed this agent: only an admin can lift it"'
tcli l3 agent lift "$TAP"
want_rc l3 0
out_is l3 "lifted $TAP"
echo "ok: a CLI kill isn't liftable from the page"

# 3. Restarts. The kill of SP survives one.
oauth_restart
rest r4 GET /sessions
rest_err r4 403 agent_killed false
# A kill made while the server is down is enforced when it starts.
mj w1 call --token "$TW" session_open '{"target": "dev-ssh", "open_key": "w"}'
complete w1
mj w2 call --token "$TW" shell_run "$(j --arg h "$(jqr w1 .sc.handle)" '{handle: $h, cmd: "sleep 612", yield_ms: 0}')"
complete w2
JW=$(job_of w2)
until_alive 10 "$JW"
salsa_stop || fail "salsa serve didn't stop cleanly"
job_alive "$JW" || fail "the job didn't outlive the server"
tcli k4 agent kill "$TWP" --wait-ms 0
want_rc k4 0
out_is k4 "killed $TWP; salsa serve will enforce it when it runs"
sleep 1
job_alive "$JW" || fail "the job stopped with no server running"
oauth_restart
until_ok 3 gone "$JW" || fail "the kill made while the server was down wasn't enforced within 3 s of its start"
until_ok 3 enforced "$TWP" ||
  fail "the kill's row has no done_at: $(kill_rows "$TWP")"
kill_rows "$TWP" | jq -se 'length == 1 and (.[0][5] | fromjson) == {"sessions": 0, "jobs": 1, "unreached": []}' >/dev/null ||
  fail "the kill's outcome: $(kill_rows "$TWP")"
mj w3 call --token "$TW" session_open '{"target": "dev-ssh", "open_key": "w2"}'
tool_err w3 agent_killed
tcli l4 agent lift "$SP"
want_rc l4 0
out_is l4 "lifted $SP"
rest r5 GET /sessions
[[ $HTTP_STATUS == 200 ]] || fail "after the lift, GET /sessions answered $HTTP_STATUS: $(head -c 300 "$W/r5.body")"
tcli list3j agent killed --json
want_rc list3j 0
jq -e --arg tw "$TWP" '[.killed[].agent] == [$tw] and (.killed[0].done_at | type == "string")
  and .killed[0].sessions == 0 and .killed[0].jobs == 1' "$W/list3j.out" >/dev/null ||
  fail "salsa agent killed --json after the restarts: $(head -c 600 "$W/list3j.out")"
echo "ok: kills survive restarts, and one made while the server was down is enforced at its start"

# 4. --dev's agent.
salsa_stop || fail "salsa serve didn't stop cleanly"
printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\n\n' \
  "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY" >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
PUBLIC=$URL
acli d1 "$AF" exec dev-ssh -- echo dev-ok
[[ $RC == 0 && $(cat "$W/d1.out") == dev-ok ]] || fail "salsa exec as dev: $RC, $(cat "$W/d1.out" "$W/d1.err")"
tcli d2 agent kill dev --reason dev-gate
want_rc d2 0
out_is d2 "killed dev: 1 session closed, 0 jobs stopped"
acli d3 "$AF" exec dev-ssh -- true
[[ $RC == 125 ]] && grep -qE '^salsa: agent_killed: agent dev was killed at .* \(dev-gate\); ' "$W/d3.err" ||
  fail "salsa exec as the killed dev agent: $RC, $(cat "$W/d3.err")"
# --dev's browser has no person's lists: admin_kill_list shows dev's kill, and agent_lift refuses it.
aj d4 kills
jqe d4 '.status == 200 and .body.next_cursor == null and (.body.items | length == 1) and .body.items[0].agent == "dev"
  and .body.items[0].kind == "dev" and .body.items[0].name == "dev" and .body.items[0].by == $cli
  and .body.items[0].reason == "dev-gate"' --arg cli "$CLI"
aj d4l lift dev
jqe d4l '.status == 403 and .type == "application/problem+json" and .body.code == "forbidden"
  and .body.detail == "an admin killed this agent: only an admin can lift it"'
tcli d5 agent lift dev
want_rc d5 0
out_is d5 "lifted dev"
acli d6 "$AF" exec dev-ssh -- echo back
[[ $RC == 0 && $(cat "$W/d6.out") == back ]] || fail "salsa exec after the lift: $RC, $(cat "$W/d6.out" "$W/d6.err")"
echo "ok: --dev's dev agent"

# The kill sessions of a kill made while the server was down ask the supervisor for adapters only
# after the edge is ready: the server starts.
acli d7 "$AF" exec --json --yield-ms 0 dev-ssh -- 'sleep 614'
[[ $RC == 75 ]] || fail "salsa exec --yield-ms 0 as dev: $RC, $(cat "$W/d7.err")"
JD=$(jq -r .job "$W/d7.out")
[[ $JD =~ ^j-[0-9a-f]{24}$ ]] || fail "d7: no job id in $(head -c 400 "$W/d7.out")"
until_alive 10 "$JD"
salsa_stop || fail "salsa serve didn't stop cleanly"
tcli d8 agent kill dev --reason offline --wait-ms 0
want_rc d8 0
out_is d8 "killed dev; salsa serve will enforce it when it runs"
devserve "$W/dev" "$W/dev.toml"
until_ok 3 gone "$JD" || fail "--dev didn't stop dev's job within 3 s of its start"
until_ok 3 newest_enforced dev || fail "the kill's row has no done_at: $(kill_rows dev)"
kill_rows dev | jq -se 'last | (.[5] | fromjson) == {"sessions": 0, "jobs": 1, "unreached": []}' >/dev/null ||
  fail "the kill's outcome: $(kill_rows dev)"
acli d9 "$AF" exec dev-ssh -- true
[[ $RC == 125 ]] && grep -qE '^salsa: agent_killed: agent dev was killed at .* \(offline\); ' "$W/d9.err" ||
  fail "salsa exec as dev after the restart: $RC, $(cat "$W/d9.err")"
tcli d10 agent lift dev
want_rc d10 0
out_is d10 "lifted dev"
acli d11 "$AF" exec dev-ssh -- echo back
[[ $RC == 0 && $(cat "$W/d11.out") == back ]] || fail "salsa exec after the lift: $RC, $(cat "$W/d11.out" "$W/d11.err")"
echo "ok: --dev starts with a kill made while it was down, and enforces it"
