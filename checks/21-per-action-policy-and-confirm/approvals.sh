#!/usr/bin/env bash
# Gate 21: approval_required, wait_event and the approvals API, black-box. The approvals API is the
# contract's approval_list, approval_get and approval_decide (GET /api/v1/me/approvals, GET and
# POST /api/v1/me/approvals/{id}), through mcp21.py.
# - How they are reached: the old page's /api/approvals… routes are in neither route table; the
#   operations are in api/openapi.json with the session scheme, served under /api/v1/{*rest}.
# - A client that declares no elicitation: approval_required with its approval; wait_event's
#   timeout, its wake-up on the decision, `used` after the same call ran; its refusals.
# - Another user sees and decides nothing (404 not_found); refused bodies (400 invalid_request,
#   naming /decision); a second decision is 412 stale; approval.decided by the user, via page.
# - The cap: 16 pending per agent, then rate_limited, audited as held with no approval; another
#   agent's count is its own.
set -euo pipefail
source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"
trap cleanup19 EXIT

j() { jq -nc "$@"; }

# 1. How the approvals are reached: the contract's operations, not the old page's routes.
"$SALSA_BIN" routes --json >"$W/routes.json" || fail "salsa routes --json failed"
"$SALSA_BIN" routes --dev --json >"$W/dev-routes.json" || fail "salsa routes --dev --json failed"
for f in routes dev-routes; do
  jq -e 'all(.routes[]; .path | startswith("/api/approvals") | not)' "$W/$f.json" >/dev/null ||
    fail "$f: the old page's /api/approvals routes are still in the table: $(jq -c '[.routes[] | select(.path | startswith("/api/approvals"))]' "$W/$f.json")"
  jq -e 'any(.routes[]; .method == "ANY" and .path == "/api/v1/{*rest}" and .access == "token")' "$W/$f.json" >/dev/null ||
    fail "$f: no token route ANY /api/v1/{*rest}, which serves the contract's operations"
done
for op in "approval_list get /me/approvals" "approval_get get /me/approvals/{id}" \
  "approval_decide post /me/approvals/{id}" "approval_screen get /me/approvals/{id}/screen"; do
  read -r id method path <<<"$op"
  jq -e --arg id "$id" --arg m "$method" --arg p "$path" \
    '.servers == [{url: "/api/v1"}] and .paths[$p][$m].operationId == $id and .paths[$p][$m].security == [{session: []}]' \
    "$REPO_ROOT/api/openapi.json" >/dev/null ||
    fail "api/openapi.json has no operation $id at ${method^^} /api/v1$path with the session scheme alone"
done
echo "ok: the approvals are the contract's operations, not routes of their own"

STATE=$W/login
conn_env
m21_serve
tagged prod-ssh ops prod
tagged bprod lab prod
BH=$(policy_hash)
mint ma "$ALICE" pager shell_run,wait_event dev-ssh,prod-ssh
T=$CT
TP=$CT_ID/for:$AU
mint mb "$BOB" bobpager shell_run,wait_event bprod
TB=$CT
mj o1 call --token "$T" session_open '{"target":"prod-ssh","open_key":"a1"}'
complete o1
HP=$(jqr o1 .sc.handle)
mj o2 call --token "$T" session_open '{"target":"dev-ssh","open_key":"a2"}'
complete o2
HD=$(jqr o2 .sc.handle)
mj o3 call --token "$TB" session_open '{"target":"bprod","open_key":"b1"}'
complete o3
HB=$(jqr o3 .sc.handle)

# 2. approval_required, and wait_event.
A1=$(j --arg h "$HP" '{handle: $h, cmd: "echo PAGE-1", justification: "<b>trust me</b>"}')
mj n1 call --token "$T" shell_run "$A1"
needs_confirm n1
AP1=$AP
jqe n1 '(.text | startswith("error code=approval_required retryable=true: Confirm: "))
    and (.sc.message | contains("wait_event") and contains($a) and contains($u))' --arg a "$AP1" --arg u "$PUBLIC/app/confirmations/$AP1"
mj g1 approval --cookie="$ALICE" "$AP1"
jqe g1 '.status == 200 and .body.justification == "<b>trust me</b>" and .body.command == "echo PAGE-1"'
mj w1 call --token "$T" wait_event "$(j --arg h "$HP" --arg a "$AP1" '{handle: $h, approval_id: $a, timeout_ms: 500}')"
complete w1
jqe w1 '.sc.event == "timeout" and .sc.approval.id == $a and .sc.approval.status == "pending"
    and (.sc.approval | keys_unsorted) == ["id", "status", "expires_at"] and .sc.handle == $h and .ms >= 400
    and (.text | startswith("event=timeout approval=" + $a + " status=pending expires_at="))' --arg a "$AP1" --arg h "$HP"
m21 call --token "$T" wait_event "$(j --arg h "$HP" --arg a "$AP1" '{handle: $h, approval_id: $a, timeout_ms: 10000}')" \
  >"$W/w2.json" 2>"$W/w2.err" &
wp=$!
sleep 0.5
mj d1 decide --cookie="$ALICE" "$AP1" confirm
jqe d1 '.status == 200 and .body.status == "confirmed"'
wait "$wp" || fail "the waiting wait_event failed: $(tail -c 600 "$W/w2.err")"
complete w2
jqe w2 '.sc.event == "approval_decided" and .sc.approval.status == "confirmed" and .ms < 5000'
mj n2 call --token "$T" shell_run "$A1"
complete n2
jqe n2 '.sc.head | contains("PAGE-1")'
mj w3 call --token "$T" wait_event "$(j --arg h "$HP" --arg a "$AP1" '{handle: $h, approval_id: $a, timeout_ms: 5000}')"
complete w3
jqe w3 '.sc.approval.status == "used" and .ms < 1000'
# wait_event takes at most one of job and approval_id, and with neither it is the lease's form,
# which answers at once while the agent holds the session.
ONE='wait_event takes at most one of job and approval_id'
mj e1 call --token "$T" wait_event "$(j --arg h "$HP" --arg a "$AP1" '{handle: $h, approval_id: $a, job: "j-000000000000000000000000"}')"
tool_err e1 invalid_request
jqe e1 '.sc.message == $m' --arg m "$ONE"
mj e2 call --token "$T" wait_event "$(j --arg h "$HP" '{handle: $h, timeout_ms: 5000}')"
complete e2
jqe e2 '.sc.event == "lease_returned" and .sc.lease == {"state": "agent", "epoch": 0}
  and .sc.human_activity == null and .sc.observation == null and .ms < 1000'
mj e3 call --token "$T" wait_event "$(j --arg h "$HP" --arg a "$AP1" '{handle: $h, approval_id: $a, offset: 0}')"
tool_err e3 invalid_request
mj e4 call --token "$T" wait_event "$(j --arg h "$HP" '{handle: $h, approval_id: "ap-xyz"}')"
tool_err e4 invalid_request
Z=ap-000000000000000000000000
mj e5 call --token "$T" wait_event "$(j --arg h "$HP" --arg a "$Z" '{handle: $h, approval_id: $a}')"
tool_err e5 not_found
jqe e5 '.sc.message == ("no approval " + $a + " waits on this session")' --arg a "$Z"
mj nb call --token "$TB" shell_run "$(j --arg h "$HB" '{handle: $h, cmd: "echo BOB-1"}')"
needs_confirm nb
APB=$AP
mj e6 call --token "$T" wait_event "$(j --arg h "$HP" --arg a "$APB" '{handle: $h, approval_id: $a}')"
tool_err e6 not_found
jqe e6 '.sc.message == ("no approval " + $a + " waits on this session")' --arg a "$APB"
mj e7 call --token "$T" wait_event "$(j --arg h "$HD" --arg a "$AP1" '{handle: $h, approval_id: $a}')"
tool_err e7 not_found
echo "ok: approval_required and wait_event"

# 3. Only the approver sees and decides.
mj n3 call --token "$T" shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo PAGE-3"}')"
needs_confirm n3
AP3=$AP
mj lb approvals --cookie="$BOB"
jqe lb '.status == 200 and ([.body.items[].id] == [$b]) and .body.next_cursor == null' --arg b "$APB"
mj la approvals --cookie="$ALICE"
jqe la '.status == 200 and ([.body.items[].id] | index($a) != null and index($b) == null) and .body.next_cursor == null' \
  --arg a "$AP3" --arg b "$APB"
mj gb approval --cookie="$BOB" "$AP3"
jqe gb '.status == 404 and .body.code == "not_found" and .body.detail == ("no confirmation " + $a + " of yours")' --arg a "$AP3"
mj db1 decide --cookie="$BOB" "$AP3" confirm
jqe db1 '.status == 404 and .body.code == "not_found" and .body.detail == ("no confirmation " + $a + " of yours")' --arg a "$AP3"
# A body that is JSON but not one decision names /decision; one that isn't JSON names the body.
DECISION='the body must be {"decision": "confirm"} or {"decision": "decline"}'
for raw in '{"decision":"yes"}' '{}' '{"decision":"confirm","x":1}' 'confirm' '[]'; do
  mj bad decide --cookie="$ALICE" --raw "$raw" "$AP3"
  if [[ $raw == confirm ]]; then
    jqe bad '.status == 400 and .body.code == "invalid_request"
      and (.body.errors | length == 1 and .[0].in == "body" and .[0].name == "" and (.[0].detail | startswith("the body must be JSON: ")))'
  else
    jqe bad '.status == 400 and .body.code == "invalid_request"
      and .body.errors == [{in: "body", name: "/decision", detail: $d}]' --arg d "$DECISION"
  fi
done
mj g3 approval --cookie="$ALICE" "$AP3"
jqe g3 '.body.status == "pending"'
mj d3 decide --cookie="$ALICE" "$AP3" decline
jqe d3 '.status == 200 and .body.status == "declined"'
mj d4 decide --cookie="$ALICE" "$AP3" confirm
jqe d4 '.status == 412 and .body.code == "stale"
  and .body.detail == ("confirmation " + $a + " is declined: only a pending one can be decided")' --arg a "$AP3"
audit_has approval.decided "^$AU\$" "^$AP3\$" \
  "(. == {decision: \"declined\", via: \"page\", action: \"shell.run\", target: \"prod-ssh\", policy: \"$BH\"})"
echo "ok: the approvals API"

# 4. The cap of 16 pending per agent.
mj la2 approvals --cookie="$ALICE"
jqe la2 '.status == 200 and .body.next_cursor == null'
pending=$(jq '[.body.items[] | select(.agent.id == $tp)] | length' --arg tp "$TP" "$W/la2.json")
first=""
for ((i = pending + 1; i <= 16; i++)); do
  mj c$i call --token "$T" shell_run "$(j --arg h "$HP" --arg c "echo CAP-$i" '{handle: $h, cmd: $c}')"
  needs_confirm "c$i"
  [[ -n $first ]] || first=$AP
done
mj c17 call --token "$T" shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo CAP-17"}')"
tool_err c17 rate_limited
# It says when to try again, as every rate_limited does: when the first of the 16 expires (they
# live [policy] confirm_ttl_s, 300 s here), if no one decides one sooner.
jqe c17 '(.sc | keys_unsorted == ["code", "message", "retryable", "retry_after", "limit"])
  and .sc.retryable == true and .sc.limit == "approvals"
  and (.sc.retry_after | type == "number" and . == floor and . >= 1 and . <= 300)
  and .sc.message == "16 actions of this agent already wait for confirmation: wait for one to be decided (wait_event with its approval_id), or retry after " + (.sc.retry_after | tostring) + " s"'
decided "$TP" prod-ssh '.decision == "held" and .approval == null'
mj nb2 call --token "$TB" shell_run "$(j --arg h "$HB" '{handle: $h, cmd: "echo BOB-2"}')"
needs_confirm nb2
mj dc decide --cookie="$ALICE" "$first" decline
jqe dc '.status == 200'
mj c18 call --token "$T" shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo CAP-17"}')"
needs_confirm c18
echo "ok: the cap"
echo ok
