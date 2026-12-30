#!/usr/bin/env bash
# Gate 21: decisions at the edge, black-box.
# - --dev, with dev-ssh and prod-ssh (tagged prod), as the dev agent over MCP (DPoP) and REST:
#   - the built-in's matrix: each action class on each target, a signal and input, polls and waits
#     undecided; REST's holds policy_denied, making no approval;
#   - the dev agent's approvals through approval_list (the dev user's), one confirmed through
#     approval_decide, then the same call run;
#   - policy.decided for each decision, with the built-in's hash, its ids and the canonical
#     arguments' SHA-256;
#   - `salsa policy set` while it runs: the next decision uses the new hash; a forbid by command
#     runs nothing, a hold by path writes nothing;
#   - a stored version that doesn't parse: every decision denied, `policy unusable`, until it's gone.
# - Login mode: a service principal's hold waits for an approver over MCP (the approver role: it
#   acts for no one), and is no_approver over REST, which can't ask; the principal's
#   attributes as a policy sees them (kind, name, user, assurance); the caps still forbidden, with
#   no decision.
set -euo pipefail
source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"
trap cleanup19 EXIT

j() { jq -nc "$@"; } # builds tool arguments
# --- --dev ----------------------------------------------------------------------------------------
sshd_start
sshd_allow dev-ssh prod-ssh
HOME_T=$SSHD_DIR/home
{
  printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\n\n' \
    "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY"
  printf '[[target]]\nname = "prod-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\ntags = ["prod"]\n\n' \
    "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY"
} >"$W/dev.toml"
devserve "$W/dev" "$W/dev.toml"
PUBLIC=$URL
BH=$(policy_hash)
dv() { mj "$1" call --agent-file "$AF" "${@:2}"; } # NAME TOOL ARGS: an MCP call as the dev agent

dv o1 session_open '{"target":"dev-ssh","open_key":"d1"}'
complete o1
HD=$(jqr o1 .sc.handle)
dv o2 session_open '{"target":"prod-ssh","open_key":"p1"}'
complete o2
HP=$(jqr o2 .sc.handle)
decided dev prod-ssh ".action == \"session.open\" and .decision == \"allow\" and .handle == null and .policy == \"$BH\" and .policies == [\"allow\"] and .approval == null"

# Allowed: anything on dev-ssh; on prod-ssh, reads, a signal and a session.
A=$(j --arg h "$HD" '{handle: $h, cmd: "echo D-ONE"}')
dv r1 shell_run "$A"
complete r1
jqe r1 '.sc.head | contains("D-ONE")'
decided dev dev-ssh ".action == \"shell.run\" and .decision == \"allow\" and .handle == \"$HD\" and .policy == \"$BH\"
  and .policies == [\"allow\"] and .args == \"$(canon "$A")\" and .approval == null"
printf 'read me\n' >"$HOME_T/p21-read.txt"
dv w1 fs_write "$(j --arg h "$HD" --arg p "$HOME_T/p21-dev.txt" '{handle: $h, path: $p, if_match: "absent", content: "x"}')"
complete w1
dv fr fs_read "$(j --arg h "$HP" --arg p "$HOME_T/p21-read.txt" '{handle: $h, path: $p}')"
complete fr
decided dev prod-ssh ".action == \"file.read\" and .decision == \"allow\""

# Held: commands, sudo and writes on prod-ssh. No elicitation was declared: approval_required.
dv h1 shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo P-ONE"}')"
needs_confirm h1
AP1=$AP
jqe h1 '.sc.approval.url == ($u + "/app/confirmations/" + $a)' --arg u "$URL" --arg a "$AP1"
decided dev prod-ssh ".action == \"shell.run\" and .decision == \"held\" and .approval == \"$AP1\"
  and .policies == [\"allow\", \"confirm-prod\"] and .policy == \"$BH\""
dv h2 shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "id", sudo: true}')"
needs_confirm h2
decided dev prod-ssh ".action == \"secret.sudo\" and .decision == \"held\" and .approval == \"$AP\""
dv h3 fs_write "$(j --arg h "$HP" --arg p "$HOME_T/p21-prod.txt" '{handle: $h, path: $p, if_match: "absent", content: "x"}')"
needs_confirm h3
[[ ! -e $HOME_T/p21-prod.txt ]] || fail "a held fs_write wrote its file"
decided dev prod-ssh ".action == \"file.write\" and .decision == \"held\""

# REST can't ask: policy_denied, and no approval.
rest rs1 POST /sessions '{"target": "prod-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "REST's session on prod-ssh answered $HTTP_STATUS: $(head -c 300 "$W/rs1.body")"
HR=$(jq -er .handle "$W/rs1.body")
rest rs2 POST "/sessions/$HR/jobs" '{"cmd": "echo R-ONE"}'
[[ $HTTP_STATUS == 403 ]] || fail "a held REST job answered $HTTP_STATUS: $(head -c 300 "$W/rs2.body")"
api_error rs2 policy_denied
grep -qF 'this action needs confirmation, which only the MCP tools can ask for' "$W/rs2.body" ||
  fail "REST's hold: $(cat "$W/rs2.body")"
decided dev prod-ssh ".action == \"shell.run\" and .decision == \"no_approver\" and .handle == \"$HR\" and .approval == null"

# The dev agent's approvals, through approval_list as the dev user: exactly the three MCP holds.
mj l1 approvals
jqe l1 '.status == 200 and (.body.items | length) == 3 and (.body.items | map(.id) | index($a)) != null
    and .body.next_cursor == null' --arg a "$AP1"
# The last two members, screen and safety_checks, are null for a shell approval; window, after
# command, is null for one too, and so is writes, after env, for one that writes no file; and
# grace_until, after policies, is null for a confirmation. hold, user and may_decide are the
# approver role's: the user's own, which they decide.
jqe l1 '.body.items[] | select(.id == $a) | (keys_unsorted == ["id", "status", "agent", "target", "tags", "action",
    "command", "window", "path", "signal", "secret_ref", "shell", "workdir", "env", "writes", "justification", "policies",
    "grace_until", "created_at", "expires_at", "decided_at", "screen", "safety_checks", "hold", "user", "may_decide"])
    and .grace_until == null and .hold == "confirm" and .user == "the dev user" and .may_decide == true
    and .status == "pending" and .agent == {id: "dev", kind: "dev", name: "dev"} and .target == "prod-ssh"
    and .tags == ["prod"] and .action == "shell.run" and .command == "echo P-ONE" and .window == null and .path == null
    and .shell == null and .workdir == null and .env == null and .writes == null
    and .policies == ["allow", "confirm-prod"] and .decided_at == null
    and .screen == null and .safety_checks == null' --arg a "$AP1"
mj d1 decide "$AP1" confirm
jqe d1 '.status == 200 and .body.status == "confirmed" and (.body.decided_at | type == "string")'
audit_has approval.decided '^dev$' "^$AP1\$" "(. == {decision: \"confirmed\", via: \"page\", action: \"shell.run\", target: \"prod-ssh\", policy: \"$BH\"})"
dv r2 shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo P-ONE"}')"
complete r2
jqe r2 '.sc.head | contains("P-ONE")'
decided dev prod-ssh ".action == \"shell.run\" and .decision == \"confirmed\" and .approval == \"$AP1\""
mj g1 approval "$AP1"
jqe g1 '.status == 200 and .body.status == "used"'
sleep 2.5 # past the execute-once window: the same call again is held anew
dv h4 shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo P-ONE"}')"
needs_confirm h4
[[ $AP != "$AP1" ]] || fail "a used approval answered a new call"
echo "ok: the built-in's matrix"

# A running job on prod-ssh, confirmed, for writes, signals, polls and waits.
dv h5 shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "sleep 60", yield_ms: 0}')"
needs_confirm h5
mj d5 decide "$AP" confirm
dv r5 shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "sleep 60", yield_ms: 0}')"
complete r5
JOB=$(jqr r5 .sc.job)
n=$(decisions dev)
dv p1 shell_write "$(j --arg h "$HP" --arg jb "$JOB" '{handle: $h, job: $jb}')"
complete p1
dv p2 wait_event "$(j --arg h "$HP" --arg jb "$JOB" '{handle: $h, job: $jb, timeout_ms: 0}')"
complete p2
sleep 0.5
[[ $(decisions dev) == "$n" ]] || fail "a poll or a wait made a decision"
dv in1 shell_write "$(j --arg h "$HP" --arg jb "$JOB" '{handle: $h, job: $jb, chars: "x"}')"
needs_confirm in1
decided dev prod-ssh ".action == \"shell.write\" and .decision == \"held\" and .policies == [\"allow\", \"confirm-prod-input\"]"
dv sg1 shell_write "$(j --arg h "$HP" --arg jb "$JOB" '{handle: $h, job: $jb, signal: "INT", yield_ms: 5000}')"
complete sg1
jqe sg1 '.sc.status == "exited"'
decided dev prod-ssh ".action == \"shell.write\" and .decision == \"allow\" and .policies == [\"allow\"]"
echo "ok: signals allowed, input held, polls and waits undecided"

# A policy set while it runs: the next decision uses it.
mkdir -p "$HOME_T/p21-canary"
policy_file custom '@id("no-rm") forbid (principal, action == Salsa::Action::"shell.run", resource) when { context.command like "*rm -rf*" };' \
  '@id("hold-tmp") @hold("confirm") permit (principal, action == Salsa::Action::"file.write", resource) when { context.path like "*/p21-hold*" };'
policy_set custom
dv x1 shell_run "$(j --arg h "$HD" --arg d "$HOME_T/p21-canary" '{handle: $h, cmd: ("rm -rf " + $d)}')"
tool_err x1 policy_denied
jqe x1 '.sc.retryable == false and (.sc.message | contains("no-rm"))'
[[ -d $HOME_T/p21-canary ]] || fail "a forbidden command ran"
decided dev dev-ssh ".action == \"shell.run\" and .decision == \"denied\" and .policy == \"$PH\" and .policies == [\"no-rm\"]"
dv x2 fs_write "$(j --arg h "$HD" --arg p "$HOME_T/p21-hold.txt" '{handle: $h, path: $p, if_match: "absent", content: "x"}')"
needs_confirm x2
[[ ! -e $HOME_T/p21-hold.txt ]] || fail "a held fs_write wrote its file"
decided dev dev-ssh ".action == \"file.write\" and .decision == \"held\" and .policy == \"$PH\" and .policies == [\"allow\", \"hold-tmp\"]"
grep -q 'policy loaded' "$LOG_FILE" || fail "no 'policy loaded' log line"
echo "ok: a policy set live"

# A stored version that doesn't parse: every decision denied, until it's gone.
mark
db "INSERT INTO policies (version, sha256, text, set_at, set_by) VALUES (3, ?1, 'this is not cedar', 0, 'gate')" \
  "$(printf 'this is not cedar' | sha256sum | cut -d' ' -f1)" >/dev/null
dv u1 shell_run "$(j --arg h "$HD" '{handle: $h, cmd: "echo U-ONE"}')"
tool_err u1 policy_denied
jqe u1 '.sc.message | contains("version 3") and contains("salsa policy set")'
since_has 'policy unusable' 'version=\"?3' || fail "no 'policy unusable' line for version 3"
db 'DELETE FROM policies WHERE version = 3' >/dev/null
dv u2 shell_run "$(j --arg h "$HD" '{handle: $h, cmd: "echo U-TWO"}')"
complete u2
salsa_stop || fail "salsa serve --dev didn't stop cleanly"
echo "ok: an unusable policy fails closed"

# --- login mode -----------------------------------------------------------------------------------
sshd_stop
STATE=$W/login
conn_env
HOME_T=$SSHD_DIR/home
tagged prod-ssh ops prod
printf 'read me\n' >"$HOME_T/p21-read.txt"
principal svc ops
mj s1 call --agent-file "$W/svc.json" session_open '{"target":"prod-ssh","open_key":"s1"}'
complete s1
HS=$(jqr s1 .sc.handle)
mj s2 call --agent-file "$W/svc.json" shell_run "$(j --arg h "$HS" '{handle: $h, cmd: "echo S-ONE"}')"
tool_err s2 approval_required
jqe s2 '.sc.message | startswith("Held for an approver: svc (service) wants to run \"echo S-ONE\" on prod-ssh (held by confirm-prod). An approver confirms it at ")'
decided "$SP" prod-ssh ".action == \"shell.run\" and .decision == \"held\" and (.approval | type == \"string\")"
AF=$W/svc.json
rest ss1 POST /sessions '{"target": "prod-ssh"}'
[[ $HTTP_STATUS == 201 ]] || fail "the service principal's REST session answered $HTTP_STATUS"
rest ss2 POST "/sessions/$(jq -er .handle "$W/ss1.body")/jobs" '{"cmd": "echo S-TWO"}'
[[ $HTTP_STATUS == 403 ]] || fail "the service principal's held REST job answered $HTTP_STATUS"
api_error ss2 policy_denied
grep -qF "this action needs confirmation, which only the MCP tools can ask for" "$W/ss2.body" || fail "REST's no_approver: $(cat "$W/ss2.body")"
decided "$SP" prod-ssh ".action == \"shell.run\" and .decision == \"no_approver\" and .approval == null"
echo "ok: service principals' holds wait for an approver"

# The principal's attributes, as a policy sees them.
policy_file attrs \
  '@id("no-blocked") forbid (principal, action == Salsa::Action::"file.read", resource) when { principal.kind == "connector" && principal.name == "blocked" };' \
  '@id("no-bob") forbid (principal, action == Salsa::Action::"file.read", resource) when { principal.user == "bob@example.test" };' \
  '@id("no-loopback") forbid (principal, action == Salsa::Action::"file.read", resource) when { principal.assurance == "loopback" };' \
  '@id("no-svc") forbid (principal, action == Salsa::Action::"file.read", resource) when { principal.kind == "service" && principal.name == "svc" && resource.kind == "ssh" };'
policy_set attrs
readc() { # NAME TOKEN TARGET: session_open, then fs_read of p21-read.txt, as TOKEN; $W/NAME.json
  mj "$1-o" call --token "$2" session_open "$(j --arg t "$3" --arg k "$1" '{target: $t, open_key: $k}')"
  complete "$1-o"
  mj "$1" call --token "$2" fs_read "$(j --arg h "$(jqr "$1-o" .sc.handle)" --arg p "$HOME_T/p21-read.txt" '{handle: $h, path: $p}')"
}
mint mb "$ALICE" blocked fs_read dev-ssh
readc b1 "$CT" dev-ssh
tool_err b1 policy_denied
jqe b1 '.sc.message | contains("no-blocked")'
decided "$CT_ID/for:$AU" dev-ssh '.action == "file.read" and .decision == "denied" and .policies == ["no-blocked"]'
mint mo "$ALICE" fine fs_read dev-ssh
readc b2 "$CT" dev-ssh
complete b2
mint mbob "$BOB" bobs fs_read lab-ssh
readc b3 "$CT" lab-ssh
tool_err b3 policy_denied
jqe b3 '.sc.message | contains("no-bob")'
client_add loop-app --redirect-uri http://127.0.0.1:9/cb
flow fl "$ALICE" loop-app http://127.0.0.1:9/cb
[[ -n $TOKEN ]] || fail "the loopback client got no token: $(head -c 400 "$W/fl.json")"
readc b4 "$TOKEN" dev-ssh
tool_err b4 policy_denied
jqe b4 '.sc.message | contains("no-loopback")'
client_add reg-app --redirect-uri https://app.example/cb
flow fr "$ALICE" reg-app https://app.example/cb
[[ -n $TOKEN ]] || fail "the registered client got no token: $(head -c 400 "$W/fr.json")"
readc b5 "$TOKEN" dev-ssh
complete b5
mj b6-o call --agent-file "$W/svc.json" session_open '{"target":"dev-ssh","open_key":"b6"}'
mj b6 call --agent-file "$W/svc.json" fs_read "$(j --arg h "$(jqr b6-o .sc.handle)" --arg p "$HOME_T/p21-read.txt" '{handle: $h, path: $p}')"
tool_err b6 policy_denied
jqe b6 '.sc.message | contains("no-svc")'
echo "ok: the principal's attributes"

# The caps stay fixed checks before the policy: forbidden, and no decision.
mint mc "$ALICE" capped shell_run,fs_read dev-ssh,prod-ssh
mj c0 call --token "$CT" session_open '{"target":"dev-ssh","open_key":"c0"}'
HC=$(jqr c0 .sc.handle)
n=$(decisions "$CT_ID/for:$AU")
mj c1 call --token "$CT" fs_write "$(j --arg h "$HC" --arg p "$HOME_T/p21-cap.txt" '{handle: $h, path: $p, if_match: "absent", content: "x"}')"
tool_err c1 forbidden
jqe c1 '.sc.message == "this connector token may not call fs_write"'
mj c2 call --token "$CT" shell_run "$(j --arg h "$HC" '{handle: $h, cmd: "id", sudo: true, sudo_secret_ref: "x"}')"
tool_err c2 forbidden
jqe c2 '.sc.message == "sudo_secret_ref isn'"'"'t available to hosted MCP clients"'
sleep 0.5
[[ $(decisions "$CT_ID/for:$AU") == "$n" ]] || fail "a capped call made a decision"
echo "ok: the caps"
echo ok
