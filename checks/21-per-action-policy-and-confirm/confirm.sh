#!/usr/bin/env bash
# Gate 21: confirming through MRTR, black-box.
# - Login mode with `[policy] confirm_ttl_s = 10`; alice's connector token holds calls on prod-ssh:
#   - URL elicitation: the input_required exactly; not remembered (the same call is held again with
#     the same approval); the item as alice sees it; a retry that waits, then runs once alice
#     confirms;
#   - requestState: replayed (used), tampered, another principal's, another call's, malformed,
#     too long, expired; the expired approval's item and a late confirmation (412 stale);
#   - a decline through the client sticks; a cancel is approval_required; a malformed
#     inputResponses is -32602;
#   - form elicitation (declared, and `{}`): the schema exactly; `confirm: true` runs it (via
#     client), `false` declines; with both modes declared, URL comes first.
# - --dev, with a `[[mcp.client]]` cap of 1 s: a retry that reaches the cap answers requestState
#   only; once confirmed, the same retry runs.
set -euo pipefail
source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"
trap cleanup19 EXIT

j() { jq -nc "$@"; }
jobs_with() { grep -lF -- "$1" "$HOME_T"/.salsa/jobs/*/out 2>/dev/null | wc -l; } # MARKER: jobs that printed it
ACCEPT='{"confirm":{"action":"accept"}}'

STATE=$W/login
conn_env "$(printf '[policy]\nconfirm_ttl_s = 10\n')"
HOME_T=$SSHD_DIR/home
tagged prod-ssh ops prod
BH=$(policy_hash)
mint m1 "$ALICE" mrtr shell_run,shell_write,fs_write,wait_event dev-ssh,prod-ssh
T=$CT
TP=$CT_ID/for:$AU
mint m2 "$ALICE" other shell_run prod-ssh
T2=$CT
mj o1 call --token "$T" session_open '{"target":"prod-ssh","open_key":"m1"}'
complete o1
HP=$(jqr o1 .sc.handle)
mj o2 call --token "$T2" session_open '{"target":"prod-ssh","open_key":"m2"}'
complete o2
HP2=$(jqr o2 .sc.handle)

# 1. URL elicitation.
MARK1="URL-$RANDOM$RANDOM"
A1=$(j --arg h "$HP" --arg c "echo $MARK1" '{handle: $h, cmd: $c}')
mj u1 call --token "$T" --elicit url shell_run "$A1"
held u1
AP1=$AP
ST1=$ST
jqe u1 '(.body.result | keys | sort) == ["_meta", "inputRequests", "requestState", "resultType"]
    and (.body.result._meta | has("io.modelcontextprotocol/serverInfo"))
    and (.inputs | keys) == ["confirm"] and .inputs.confirm.method == "elicitation/create"
    and (.inputs.confirm.params | keys | sort) == ["message", "mode", "url"] and .inputs.confirm.params.mode == "url"
    and .inputs.confirm.params.url == ($p + "/app/confirmations/" + $a)
    and (.inputs.confirm.params.message | startswith("Confirm: ") and contains("prod-ssh") and contains($c)
         and length <= 600 and (contains("\n") | not))
    and (.state | length <= 1024 and test("^[A-Za-z0-9_-]+$"))' --arg p "$PUBLIC" --arg a "$AP1" --arg c "echo $MARK1"
decided "$TP" prod-ssh ".action == \"shell.run\" and .decision == \"held\" and .approval == \"$AP1\" and .policy == \"$BH\""
mj u2 call --token "$T" --elicit url shell_run "$A1"
held u2
[[ $AP == "$AP1" ]] || fail "the same call, held again, made another approval ($AP, not $AP1)"
mj i1 approval --cookie="$ALICE" "$AP1"
jqe i1 '.status == 200 and .body.status == "pending" and .body.agent == {id: $tp, kind: "connector", name: "mrtr"}
    and .body.target == "prod-ssh" and .body.tags == ["prod"] and .body.action == "shell.run"
    and .body.command == $c and .body.path == null and .body.signal == null and .body.secret_ref == null
    and .body.justification == null and .body.policies == ["allow", "confirm-prod"] and .body.decided_at == null
    and ((.body.expires_at | fromdateiso8601) - (.body.created_at | fromdateiso8601)) == 10' \
  --arg tp "$TP" --arg c "echo $MARK1"
m21 call --token "$T" --elicit url --state="$ST1" --responses "$ACCEPT" shell_run "$A1" >"$W/u3.json" 2>"$W/u3.err" &
rp=$!
sleep 1
mj d1 decide --cookie="$ALICE" "$AP1" confirm
jqe d1 '.status == 200 and .body.status == "confirmed"'
wait "$rp" || fail "the waiting retry failed: $(tail -c 600 "$W/u3.err")"
complete u3
jqe u3 '(.sc.head | contains($m)) and .ms >= 900 and .ms < 5000' --arg m "$MARK1"
decided "$TP" prod-ssh ".action == \"shell.run\" and .decision == \"confirmed\" and .approval == \"$AP1\""
[[ $(jobs_with "$MARK1") == 1 ]] || fail "$(jobs_with "$MARK1") jobs printed $MARK1; want 1"
echo "ok: URL elicitation, a waiting retry, confirmed once"

# 2. requestState's refusals.
sleep 2.5 # past the execute-once window
mj u4 call --token "$T" --elicit url --state="$ST1" --responses "$ACCEPT" shell_run "$A1"
rpc_err u4 used
[[ $(jobs_with "$MARK1") == 1 ]] || fail "a replayed requestState ran the command again"
A5=$(j --arg h "$HP" '{handle: $h, cmd: "echo TAMPER-5"}')
mj u5 call --token "$T" --elicit url shell_run "$A5"
held u5
AP5=$AP
ST5=$ST
TAMPERED=$(python3 -I -c 'import sys
s = sys.argv[1]; i = len(s) // 2
print(s[:i] + ("A" if s[i] != "A" else "B") + s[i + 1:])' "$ST5")
mj u6 call --token "$T" --state="$TAMPERED" shell_run "$A5"
rpc_err u6 tampered
mj u7 call --token "$T2" --state="$ST5" shell_run "$(j --arg h "$HP2" '{handle: $h, cmd: "echo TAMPER-5"}')"
rpc_err u7 principal
mj u8 call --token "$T" --state="$ST5" shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo OTHER"}')"
rpc_err u8 call
mj u9 call --token "$T" --state-json 5 shell_run "$A5"
rpc_err u9 malformed
mj u10 call --token "$T" --state="$(printf 'A%.0s' {1..1025})" shell_run "$A5"
rpc_err u10 malformed
mj u10b call --token "$T" --state 'not+base64/url=' shell_run "$A5"
rpc_err u10b malformed
sleep 10.5 # past AP5's expires_at
mj u11 call --token "$T" --state="$ST5" shell_run "$A5"
rpc_err u11 expired
mj i5 approval --cookie="$ALICE" "$AP5"
jqe i5 '.status == 200 and .body.status == "expired"'
mj d5 decide --cookie="$ALICE" "$AP5" confirm
jqe d5 '.status == 412 and .body.code == "stale"
  and .body.detail == ("confirmation " + $a + " is expired: only a pending one can be decided")' --arg a "$AP5"
grep -c 'request state refused' "$LOG_FILE" >/dev/null || fail "no 'request state refused' log line"
echo "ok: requestState refused: used, tampered, principal, call, malformed, expired"

# 3. A decline through the client sticks; a cancel; a malformed inputResponses.
A6=$(j --arg h "$HP" '{handle: $h, cmd: "echo DECLINE-6"}')
mj u12 call --token "$T" --elicit url shell_run "$A6"
held u12
AP6=$AP
sleep 0.6 # as long as a person reads at least: one declined at once is nobody's answer
mj u13 call --token "$T" --elicit url --state="$ST" --responses '{"confirm":{"action":"decline"}}' shell_run "$A6"
tool_err u13 policy_denied
jqe u13 '.sc.retryable == false and .sc.message == "alice@example.test declined this action"'
mj u14 call --token "$T" --elicit url shell_run "$A6"
tool_err u14 policy_denied
audit_has approval.decided "^$(regex_quote "$TP")\$" "^$AP6\$" \
  "(. == {decision: \"declined\", via: \"client\", action: \"shell.run\", target: \"prod-ssh\", policy: \"$BH\"})"
decided "$TP" prod-ssh ".decision == \"declined\" and .approval == \"$AP6\""
[[ $(jobs_with DECLINE-6) == 0 ]] || fail "a declined command ran"
A7=$(j --arg h "$HP" '{handle: $h, cmd: "echo CANCEL-7"}')
mj u15 call --token "$T" --elicit url shell_run "$A7"
held u15
AP7=$AP
ST7=$ST
mj u16 call --token "$T" --elicit url --state="$ST7" --responses '{"confirm":{"action":"cancel"}}' shell_run "$A7"
needs_confirm u16
[[ $AP == "$AP7" ]] || fail "a cancel answered another approval"
mj u17 call --token "$T" --elicit url --state="$ST7" --responses '{"confirm":"yes"}' shell_run "$A7"
jqe u17 '.status == 200 and .error.code == -32602 and (.error.message | contains("inputResponses"))'
mj l7 approvals --cookie="$ALICE"
jqe l7 '.status == 200 and (.body.items | map(.id) | index($a)) != null and .body.next_cursor == null' --arg a "$AP7"
echo "ok: decline, cancel, a malformed inputResponses"

# 4. Form elicitation.
SCHEMA='{"type":"object","properties":{"confirm":{"type":"boolean","title":"Confirm","description":"Let the agent do this now","default":false}},"required":["confirm"]}'
A8=$(j --arg h "$HP" --arg p "$HOME_T/p21-form.txt" '{handle: $h, path: $p, if_match: "absent", content: "x"}')
mj f1 call --token "$T" --elicit form fs_write "$A8"
held_form() { # NAME: an input_required with a form; sets ST
  jqe "$1" '.status == 200 and .result_type == "input_required" and (.state | type == "string")
      and .inputs.confirm.method == "elicitation/create" and .inputs.confirm.params.mode == "form"
      and (.inputs.confirm.params | keys | sort) == ["message", "mode", "requestedSchema"]
      and .inputs.confirm.params.requestedSchema == ($s | fromjson)' --arg s "$SCHEMA"
  ST=$(jqr "$1" .state)
}
held_form f1
ap_of() { # NAME PATH: the id of alice's pending approval to write PATH, from approval_list
  mj "$1-list" approvals --cookie="$ALICE"
  jqe "$1-list" '.status == 200 and .body.next_cursor == null'
  jq -r --arg p "$2" '.body.items[] | select(.path == $p) | .id' "$W/$1-list.json"
}
AP8=$(ap_of f1 "$HOME_T/p21-form.txt")
mj f2 call --token "$T" --elicit form --state="$ST" --responses '{"confirm":{"action":"accept","content":{"confirm":true}}}' fs_write "$A8"
complete f2
[[ -f $HOME_T/p21-form.txt ]] || fail "a form's confirmation didn't write the file"
audit_has approval.decided "^$(regex_quote "$TP")\$" "^$AP8\$" \
  "(. == {decision: \"confirmed\", via: \"client\", action: \"file.write\", target: \"prod-ssh\", policy: \"$BH\"})"
A9=$(j --arg h "$HP" --arg p "$HOME_T/p21-form2.txt" '{handle: $h, path: $p, if_match: "absent", content: "x"}')
mj f3 call --token "$T" --elicit empty fs_write "$A9"
held_form f3
mj f4 call --token "$T" --elicit empty --state="$ST" --responses '{"confirm":{"action":"accept","content":{"confirm":false}}}' fs_write "$A9"
tool_err f4 policy_denied
[[ ! -e $HOME_T/p21-form2.txt ]] || fail "a declined form wrote the file"
mj f5 call --token "$T" --elicit both shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo BOTH"}')"
held f5
jqe f5 '.inputs.confirm.params.mode == "url"'
echo "ok: form elicitation"
salsa_stop || fail "salsa serve didn't stop cleanly"

# 5. --dev: a retry that reaches its client's cap answers requestState only.
{
  printf '[[mcp.client]]\nname = "salsa-gate-21-short"\nmax_wait_ms = 1000\n\n'
  printf '[[target]]\nname = "dev-ssh"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\ntags = ["prod"]\n\n' \
    "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY"
} >"$W/dev.toml"
sshd_allow dev-ssh
devserve "$W/dev" "$W/dev.toml"
PUBLIC=$URL
mj c0 call --agent-file "$AF" session_open '{"target":"dev-ssh","open_key":"c0"}'
complete c0
AC=$(j --arg h "$(jqr c0 .sc.handle)" '{handle: $h, cmd: "echo CAP-DEV"}')
mj c1 call --agent-file "$AF" --client salsa-gate-21-short --elicit url shell_run "$AC"
held c1
APC=$AP
STC=$ST
mj c2 call --agent-file "$AF" --client salsa-gate-21-short --elicit url --state="$STC" --responses "$ACCEPT" shell_run "$AC"
jqe c2 '.status == 200 and .result_type == "input_required" and .inputs == null and .state == $s
    and .ms >= 900 and .ms < 3000' --arg s "$STC"
mj c3 decide "$APC" confirm
jqe c3 '.status == 200 and .body.status == "confirmed" and .body.agent == {id: "dev", kind: "dev", name: "dev"}'
mj c4 call --agent-file "$AF" --client salsa-gate-21-short --elicit url --state="$STC" shell_run "$AC"
complete c4
jqe c4 '.sc.head | contains("CAP-DEV")'
echo "ok: the wait cap, then requestState only"
echo ok
