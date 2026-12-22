#!/usr/bin/env bash
# A person's agents' confirmations and live sessions through the contract (/api/v1/me/approvals…,
# /api/v1/me/agent-sessions), black-box.
#
#   confirms.sh login   in login mode with the test IdP and sshd (gate 21's set-up: alice's
#                       connector token on prod-ssh, tagged prod, so the built-in policy holds its
#                       commands). Her agent's session is in her agent_session_list and not bob's. A
#                       held command's link is the app's; the confirmation is listed and read as
#                       alice's alone (bob's read, decision and screen are 404, a token's 401);
#                       confirmed through approval_decide, the agent's call runs once and the
#                       confirmation reads `used`; a second decision is 412 stale. Another, declined,
#                       is refused to the agent. Each decision audited as alice, via page.
#   confirms.sh screen  in --dev on gate 30's fake desktop tagged prod: the dev agent's held click
#                       is the dev user's confirmation, with its screen; approval_screen is the PNG
#                       whose SHA-256 the item gives, until the act ran.
set -euo pipefail

j() { jq -nc "$@"; }

login() {
  STATE=$W/login
  conn_env
  tagged prod-ssh ops prod
  mint ma "$ALICE" inbox shell_run prod-ssh
  local T=$CT
  export AGENT=$CT_ID/for:$AU
  me() { # WHO METHOD PATH [CURL ARGS...]: /api/v1/me/PATH with WHO's sign-in cookie, same-origin
    local cookie=$1 m=$2 p=$3
    shift 3
    req "$m" "/api/v1/me/$p" -H "Cookie: __Host-salsa_session=$cookie" -H 'Sec-Fetch-Site: same-origin' "$@"
  }
  want() { # STATUS [JQ FILTER WHAT]
    [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
    [[ -z ${2:-} ]] || jq -e "$2" "$RESP" >/dev/null || fail "$LAST: $3: $(head -c 800 "$RESP")"
  }
  local JSONH=(-H 'Content-Type: application/json')
  local YES='{"decision": "confirm"}' NO='{"decision": "decline"}'

  # --- Her agent's session: hers, not bob's ---------------------------------------------------------
  mj o1 call --token "$T" session_open '{"target":"prod-ssh","open_key":"inbox-1"}'
  complete o1
  export HP
  HP=$(jqr o1 .sc.handle)
  me "$ALICE" GET agent-sessions
  want 200 'any(.items[]; .handle == $ENV.HP and .agent == $ENV.AGENT and .agent_name == "inbox" and .target == "prod-ssh"
    and .kind == "ssh" and .lease.state == "agent" and .watch == null and .request == null)' "alice's agent's session"
  me "$BOB" GET agent-sessions
  want 200 'all(.items[]; .handle != $ENV.HP)' "bob's list without alice's agent's session"
  echo "ok: alice's agent's session is in her list, and not in bob's"

  # --- A held command: its link is the app's, and it is alice's alone ------------------------------
  mj n1 call --token "$T" shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo INBOX-1", justification: "<b>why</b>"}')"
  needs_confirm n1
  export AP1=$AP
  jqe n1 '.sc.approval.url == ($p + "/app/confirmations/" + $a)' --arg p "$PUBLIC" --arg a "$AP1"
  me "$ALICE" GET approvals
  want 200 'any(.items[]; .id == $ENV.AP1) and .next_cursor == null' "alice's pending list"
  me "$BOB" GET approvals
  want 200 'all(.items[]; .id != $ENV.AP1)' "bob's pending list"
  me "$ALICE" GET "approvals/$AP1"
  want 200 '.status == "pending" and .command == "echo INBOX-1" and .justification == "<b>why</b>"
    and .agent == {id: $ENV.AGENT, kind: "connector", name: "inbox"} and .target == "prod-ssh" and .tags == ["prod"]
    and .action == "shell.run" and .screen == null and .safety_checks == null and .decided_at == null' "alice's read"
  me "$BOB" GET "approvals/$AP1"
  want 404 '.code == "not_found"' "bob's read"
  me "$BOB" POST "approvals/$AP1" "${JSONH[@]}" --data-binary "$YES"
  want 404 '.code == "not_found"' "bob's decision"
  me "$BOB" GET "approvals/$AP1/screen"
  want 404
  me "$ALICE" GET "approvals/$AP1/screen"
  want 404 '.code == "not_found"' "a command's screen"
  req GET "/api/v1/me/approvals/$AP1" -H "Authorization: Bearer $T"
  want 401
  req GET "/api/v1/me/approvals/$AP1" -H "Cookie: __Host-salsa_session=$ALICE" -H 'Sec-Fetch-Site: cross-site'
  want 403
  echo "ok: a held command's link is the app's, and its confirmation is alice's alone"

  # --- Confirmed through the contract: the call runs once ------------------------------------------
  me "$ALICE" POST "approvals/$AP1" "${JSONH[@]}" --data-binary '{"decision": "maybe"}'
  want 400 '[.errors[].name] == ["/decision"]' "a bad decision named"
  me "$ALICE" POST "approvals/$AP1" "${JSONH[@]}" --data-binary "$YES"
  want 200 '.id == $ENV.AP1 and .status == "confirmed" and (.decided_at | type == "string")' "the confirmation"
  me "$ALICE" POST "approvals/$AP1" "${JSONH[@]}" --data-binary "$NO"
  want 412 '.code == "stale"' "a second decision"
  mj r1 call --token "$T" shell_run "$(j --arg h "$HP" '{handle: $h, cmd: "echo INBOX-1", justification: "<b>why</b>"}')"
  complete r1
  jqe r1 '.sc.head | contains("INBOX-1")'
  me "$ALICE" GET "approvals/$AP1"
  want 200 '.status == "used"' "the confirmation, used"
  me "$ALICE" GET approvals
  want 200 'all(.items[]; .id != $ENV.AP1)' "alice's pending list without it"
  echo "ok: confirmed through approval_decide, the call ran once; a second decision is stale"

  # --- Declined: refused to the agent -------------------------------------------------------------
  local A2
  A2=$(j --arg h "$HP" '{handle: $h, cmd: "echo INBOX-2"}')
  mj n2 call --token "$T" shell_run "$A2"
  needs_confirm n2
  export AP2=$AP
  me "$ALICE" POST "approvals/$AP2" "${JSONH[@]}" --data-binary "$NO"
  want 200 '.status == "declined"' "the decline"
  mj r2 call --token "$T" shell_run "$A2"
  tool_err r2 policy_denied
  echo "ok: declined through approval_decide, the call is refused"

  audit_has approval.decided "^$AU\$" "^$AP1\$" '.decision == "confirmed" and .via == "page"'
  audit_has approval.decided "^$AU\$" "^$AP2\$" '.decision == "declined" and .via == "page"'
  echo "ok: each decision audited as alice, via page"
}

screen() {
  fake_start F --size 1024x768
  desk_env "$(fake_toml fprod "$F_PORT" prod)"
  local as_dev=(-sS -k -H 'Sec-Fetch-Site: same-origin')
  dj o1 call session_open '{"target":"fprod","open_key":"inbox"}'
  local H
  H=$(jq -r .sc.handle "$W/o1.json")
  [[ $H == sh-* ]] || fail "session_open gave no handle: $(head -c 400 "$W/o1.json")"
  local ACT
  ACT=$(j --arg h "$H" '{handle: $h, return: "none", actions: [{type: "click", x: 200, y: 100}]}')
  dj a1 call act "$ACT"
  jq -e '.is_error == true and .sc.code == "approval_required"' "$W/a1.json" >/dev/null ||
    fail "the click on fprod wasn't held: $(head -c 600 "$W/a1.json")"
  local AP
  AP=$(jq -r .sc.approval.id "$W/a1.json")
  curl "${as_dev[@]}" -o "$W/list.json" -w '%{http_code}' "$SALSA_URL/api/v1/me/approvals" >"$W/list.code"
  [[ $(cat "$W/list.code") == 200 ]] && jq -e --arg a "$AP" 'any(.items[]; .id == $a)' "$W/list.json" >/dev/null ||
    fail "the dev user's pending list hasn't $AP: $(head -c 600 "$W/list.json")"
  curl "${as_dev[@]}" -o "$W/item.json" -w '%{http_code}' "$SALSA_URL/api/v1/me/approvals/$AP" >"$W/item.code"
  [[ $(cat "$W/item.code") == 200 ]] || fail "approval_get answered $(cat "$W/item.code")"
  jq -e '.status == "pending" and .action == "pointer" and .agent.kind == "dev" and .screen.binds == "targets"
    and .screen.targets == [{x: 200, y: 100}] and (.screen.image.sha256 | test("^[0-9a-f]{64}$"))' "$W/item.json" >/dev/null ||
    fail "the act's confirmation: $(head -c 800 "$W/item.json")"
  local SUM
  SUM=$(jq -r .screen.image.sha256 "$W/item.json")
  curl "${as_dev[@]}" -D "$W/png.h" -o "$W/screen.png" -w '%{http_code}' "$SALSA_URL/api/v1/me/approvals/$AP/screen" >"$W/png.code"
  [[ $(cat "$W/png.code") == 200 ]] || fail "approval_screen answered $(cat "$W/png.code")"
  grep -qi '^content-type: image/png' "$W/png.h" || fail "approval_screen's type: $(cat "$W/png.h")"
  grep -qi '^cache-control: no-store' "$W/png.h" || fail "approval_screen isn't no-store: $(cat "$W/png.h")"
  [[ $(sha256sum "$W/screen.png" | cut -d' ' -f1) == "$SUM" ]] || fail "approval_screen isn't the PNG the item names"
  [[ $(jq -r .screen.image.bytes "$W/item.json") == $(stat -c %s "$W/screen.png") ]] || fail "approval_screen's length isn't the item's"
  echo "ok: a held act's confirmation has its screen, and approval_screen is its PNG"
  curl "${as_dev[@]}" -o "$W/yes.json" -w '%{http_code}' -H 'Content-Type: application/json' \
    --data-binary '{"decision": "confirm"}' "$SALSA_URL/api/v1/me/approvals/$AP" >"$W/yes.code"
  [[ $(cat "$W/yes.code") == 200 ]] || fail "approval_decide answered $(cat "$W/yes.code"): $(head -c 400 "$W/yes.json")"
  dj a2 call act "$ACT"
  jq -e '.is_error == false' "$W/a2.json" >/dev/null || fail "the confirmed click didn't run: $(head -c 600 "$W/a2.json")"
  curl "${as_dev[@]}" -o /dev/null -w '%{http_code}' "$SALSA_URL/api/v1/me/approvals/$AP/screen" >"$W/gone.code"
  [[ $(cat "$W/gone.code") == 404 ]] || fail "approval_screen after the act answered $(cat "$W/gone.code"), want 404"
  echo "ok: confirmed, the act ran, and its screen is gone"
}

case ${1:-} in
login)
  source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"
  trap cleanup19 EXIT
  login
  ;;
screen)
  source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
  trap cleanup30 EXIT
  screen
  ;;
*)
  echo "usage: confirms.sh login|screen" >&2
  exit 2
  ;;
esac
