#!/usr/bin/env bash
# Agents' access: agents' access, an admin's, black-box in login mode with a test IdP and no [admin]
# roles (so admins hold `admin`), and [admin] step_up = false (step-up off: the IdP's sign-in isn't
# a passkey, and step-up is the Rust tests' and app-step-up.spec.ts's).
# - dave (admin) and alice (ops) sign in. `salsa principal keygen` makes a key, as the app's browser
#   does with WebCrypto (the e2e test app-agents.spec.ts covers the browser's): only its public JWK
#   is sent. alice's PUT of the principal is 403; dave's makes it (201), and an agent file naming it
#   works with `salsa exec` at once.
# - dave kills it while `salsa exec` waits on a running job: the kill answers once it is enforced
#   (a session closed, a job stopped), the waiting call ends with agent_killed, the next is refused,
#   and it is in the kills in force; dave's lift lets the next call run.
# - dave sets a policy, by its tag, that holds shell.run for this principal: its next call is
#   refused (policy_denied: a service principal has no one to confirm a hold), and policy.decided
#   says no_approver (held by hold-gate-bot, with no one to ask).
# - dave removes it, by its tag: its next call is refused.
# - Each change is audited as dave: principal.added, agent.killed, agent.lifted, policy.set,
#   principal.removed. alice is refused at every one of them, and changes nothing.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')

as() { # WHO METHOD PATH [CURL ARGS...]: the operation at /api/v1PATH with WHO's sign-in
  local who=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$W/$who.jar" "${SO[@]}" "$@"
}
want() { # STATUS [JQ FILTER WHAT]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 800 "$RESP")"
}
audited() { # ACTION SUBJECT ACTOR: one entry or more
  tcli audit audit list --json --limit 0
  want_rc audit 0
  jq -e --arg a "$1" --arg s "$2" --arg w "$3" \
    'any(.entries[]; .action == $a and .subject == $s and .actor == $w)' "$W/audit.out" >/dev/null
}
refused_with() { # NAME CODE: salsa exec NAME was refused with CODE
  ((RC != 0)) || fail "salsa exec ($1) ran: $(head -c 300 "$W/$1.out")"
  grep -q "$2" "$W/$1.err" || fail "salsa exec ($1) exited $RC without $2: $(head -c 400 "$W/$1.err")"
}
bot_session() { # a live session of the bot's
  as dave GET "/live-sessions?limit=200"
  [[ $HTTP_STATUS == 200 ]] && jq -e --arg p "$SP" 'any(.items[]; .principal == $p)' "$RESP" >/dev/null
}

PORT=$(held_port)
PUBLIC=https://localhost:$PORT
STATE=$W/login
idp_start
login_config "$W/salsa.toml" "$(printf '[admin]\nstep_up = false')"
sshd_start
add_target dev-ssh ops
tcli grant-dave user grant dave@example.test admin
want_rc grant-dave 0
tcli grant-alice user grant alice@example.test ops
want_rc grant-alice 0
login_start "$W/salsa.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
sign_in "$W/dave.jar" dave@example.test
sign_in "$W/alice.jar" alice@example.test
as dave GET /me
DAVE=$(jq -r .id "$RESP")
export DAVE
[[ $DAVE == u-* ]] || fail "me didn't name dave: $(cat "$RESP")"

# --- A principal made by its public key, and an agent file that works at once ------------------------------
tcli keygen principal keygen "$W/gate-bot.pem"
want_rc keygen 0
JWK=$(cat "$W/keygen.out")
jq -e 'keys == ["crv", "kty", "x", "y"]' <<<"$JWK" >/dev/null || fail "keygen printed $JWK"
BODY=$(jq -nc --argjson j "$JWK" '{jwk: $j, roles: ["ops"]}')
P=/admin/principals/gate-bot
as alice PUT "$P" "${JSONH[@]}" -H 'If-None-Match: *' --data-binary "$BODY"
want 403
as dave PUT "$P" "${JSONH[@]}" --data-binary "$BODY"
want 428
as dave PUT "$P" "${JSONH[@]}" -H 'If-None-Match: *' --data-binary "$BODY"
want 201 '.name == "gate-bot" and .settings.roles == ["ops"] and .killed == null' "the principal made"
SP=$(jq -r .id "$RESP")
export SP
[[ $SP == sp-* ]] || fail "the principal's id is $SP"
agent_file "$W/gate-bot.json" "$URL" gate-bot "$W/gate-bot.pem" "$CA"
acli e1 "$W/gate-bot.json" exec dev-ssh -- 'echo gate-bot-ok'
want_rc e1 0
grep -qx gate-bot-ok "$W/e1.out" || fail "salsa exec printed $(head -c 200 "$W/e1.out")"
until_ok 10 audited principal.added "$SP" "$DAVE" || fail "no principal.added for $SP by dave"
echo "ok: an admin made a principal from its public key, and its agent file works with salsa exec at once"

# --- The kill switch ------------------------------------------------------------------------------------------
SALSA_AGENT_FILE=$W/gate-bot.json "$SALSA_BIN" exec --yield-ms 120000 dev-ssh -- 'sleep 100' \
  >"$W/held.out" 2>"$W/held.err" </dev/null &
HELD=$!
BGS+=("$HELD")
until_ok 15 bot_session || fail "the bot's session isn't live within 15 s: $(head -c 400 "$W/held.err")"
as alice POST "/admin/agents/$SP/kill"
want 403
as dave POST "/admin/agents/$SP/kill" "${JSONH[@]}" --data-binary '{"reason": "gate check"}'
want 200 '.agent == $ENV.SP and .kind == "service" and .name == "gate-bot" and .reason == "gate check"
  and (.done_at | type == "string") and .sessions >= 1 and .jobs >= 1' "the kill, enforced"
wait_gone 15 "$HELD" || fail "the bot's waiting salsa exec didn't end within 15 s of the kill"
RC=0
wait "$HELD" || RC=$?
refused_with held agent_killed
acli e2 "$W/gate-bot.json" exec dev-ssh -- true
refused_with e2 agent_killed
as dave GET /admin/kills
want 200 'any(.items[]; .agent == $ENV.SP)' "the kills in force hold the bot"
as dave GET "$P"
want 200 '.killed.reason == "gate check"' "the principal is killed"
as alice POST "/admin/agents/$SP/lift"
want 403
as dave POST "/admin/agents/$SP/lift"
want 204
acli e3 "$W/gate-bot.json" exec dev-ssh -- 'echo lifted'
want_rc e3 0
until_ok 10 audited agent.killed "$SP" "$DAVE" || fail "no agent.killed for $SP by dave"
audited agent.lifted "$SP" "$DAVE" || fail "no agent.lifted for $SP by dave"
echo "ok: an admin killed the bot mid-call (enforced before the answer), and lifted it"

# --- The policy ---------------------------------------------------------------------------------------------
as dave GET /admin/policy
want 200 '.version == 0 and .built_in' "the built-in in force"
TAG=$(jq -r .etag "$RESP")
TEXT=$(jq -r .text "$RESP")
HELD_TEXT=$(printf '%s\n@id("hold-gate-bot")\n@hold("confirm")\npermit (principal, action == Salsa::Action::"shell.run", resource)\nwhen { principal.name == "gate-bot" };\n' "$TEXT")
NEW=$(jq -nc --arg t "$HELD_TEXT" '{text: $t}')
as alice PUT /admin/policy "${JSONH[@]}" -H "If-Match: $TAG" --data-binary "$NEW"
want 403
as dave POST /admin/policy/check "${JSONH[@]}" --data-binary "$NEW"
want 200 '.valid and .ids[-1] == "hold-gate-bot"' "the check of the new policy"
as dave PUT /admin/policy "${JSONH[@]}" -H "If-Match: $TAG" --data-binary "$NEW"
want 200 '.version == 1 and .set_by == $ENV.DAVE and .ids[-1] == "hold-gate-bot"' "the new version"
as dave PUT /admin/policy "${JSONH[@]}" -H "If-Match: $TAG" --data-binary "$NEW"
want 412
acli e4 "$W/gate-bot.json" exec dev-ssh -- 'echo held'
refused_with e4 policy_denied
[[ ! -s $W/e4.out ]] || fail "the held command printed $(head -c 200 "$W/e4.out")"
tcli decided audit list --json --limit 0
jq -e --arg s "$SP" 'any(.entries[]; .action == "policy.decided" and .actor == $s and .detail.decision == "no_approver"
    and (.detail.policies | index("hold-gate-bot")))' "$W/decided.out" >/dev/null ||
  fail "no policy.decided no_approver by hold-gate-bot for the bot: $(jq -c '[.entries[] | select(.action == "policy.decided")][-2:]' "$W/decided.out")"
audited policy.set policy "$DAVE" || fail "no policy.set by dave"
echo "ok: a policy set by its tag holds the bot's next command"

# --- Removed -------------------------------------------------------------------------------------------------
as dave GET "$P"
want 200
PTAG=$(jq -r .etag "$RESP")
as alice DELETE "$P" -H "If-Match: $PTAG"
want 403
as dave DELETE "$P" -H "If-Match: $PTAG"
want 204
acli e5 "$W/gate-bot.json" exec dev-ssh -- true
((RC != 0)) || fail "a removed principal's salsa exec ran"
audited principal.removed "$SP" "$DAVE" || fail "no principal.removed for $SP by dave"
jq -e --arg d "$DAVE" '[.entries[] | select(.action | test("^(principal|agent|policy)\\.(added|changed|removed|killed|lifted|set)$"))
    | .actor] | all(. == $d)' "$W/audit.out" >/dev/null ||
  fail "an agents' access change was audited as someone else than dave: $(jq -c '[.entries[] | select(.action | test("^(principal|agent|policy)"))]' "$W/audit.out" | head -c 800)"
echo "ok: a removed principal is refused, and every change was audited as dave"
