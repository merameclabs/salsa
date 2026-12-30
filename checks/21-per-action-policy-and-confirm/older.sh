#!/usr/bin/env bash
# Gate 21: a client of an older MCP at /mcp, with a held call walked whole: the MCP TypeScript SDK
# 1.32.2 (2025-11-25) over Streamable HTTP with a connector token (gate 50's hosts/http-host.mjs).
# - The handshake gives no session id, and the token's own tools.
# - It says that it can ask its user, and is answered approval_required all the same: where a person
#   confirms, and wait_event for the result, in the text and in structuredContent.
# - Once confirmed in Salsa, wait_event says so and the same call runs. The decision is audited as
#   any client's is, once for each call. A result has none of the members 2026-07-28 added.
# - A wrong target's name is answered with the names it may open.
set -euo pipefail
source "$REPO_ROOT/checks/21-per-action-policy-and-confirm/lib.sh"
trap cleanup19 EXIT

STATE=$W/login
conn_env
m21_serve
tagged prod-ssh ops prod
mint older "$ALICE" pager shell_run,wait_event prod-ssh
bash "$REPO_ROOT/checks/50-m3-agent-host-matrix-and/hosts/install.sh" "$W/npm-ci.log" ||
  fail "npm ci of the MCP SDK failed (registry.npmjs.org must be reachable)"
coproc OLDER { NODE_EXTRA_CA_CERTS=$CA exec node "$REPO_ROOT/target/s8-hosts/http-host.mjs" "$RES" "$CT" 2>"$W/older.err"; }
bg_add "$OLDER_PID"
exec {OUT}<&"${OLDER[0]}" {IN}>&"${OLDER[1]}"

answer() { # NAME: the host's next line, in $W/NAME.json
  local line
  IFS= read -r -t 60 -u "$OUT" line || fail "$1: the SDK's client gave no answer: $(tail -c 600 "$W/older.err")"
  printf '%s\n' "$line" >"$W/$1.json"
}
sdk() { # NAME TOOL ARGS
  jq -nc --arg t "$2" --argjson a "$3" '{tool: $t, args: $a}' >&"$IN"
  answer "$1"
  jqe "$1" '.error == null and ((.members - ["content", "structuredContent", "isError", "_meta"]) == [])'
}

answer hello
jqe hello '.protocol == "2025-11-25" and .server == "salsa" and .session == null
  and (.tools | sort) == ["session_close", "session_open", "shell_run", "wait_event"]'
sdk typo session_open '{"target": "prodssh", "open_key": "k"}'
jqe typo '.is_error and .sc.code == "not_found" and (.text | contains("prod-ssh"))'
sdk open session_open '{"target": "prod-ssh", "open_key": "k"}'
jqe open '.is_error == false'
H=$(jqr open .sc.handle)
# As a plain client's model has it: structuredContent is for who asks, and the text says the same.
jq -nc --arg h "$H" '{tool: "shell_run", args: {handle: $h, cmd: "echo PLAIN-1"}, plain: true}' >&"$IN"
answer plain
jqe plain '.is_error and .sc == null and (.members | index("structuredContent") == null)
  and (.text | test("^error code=approval_required ") and test("ap-[0-9a-f]{24}") and contains("wait_event"))'
echo "ok: the handshake, the tools and a session"

RUN=$(jq -nc --arg h "$H" '{handle: $h, cmd: "echo OLDER-1"}')
before=$(decisions "$CT_ID/for:$AU")
sdk held shell_run "$RUN"
jqe held '.is_error and .sc.code == "approval_required" and .sc.retryable
  and (.sc.approval.id | test("^ap-[0-9a-f]{24}$"))
  and .sc.approval.url == ($p + "/app/confirmations/" + .sc.approval.id) and .sc.approval.expires_at != null
  and (.sc.approval.url as $u | .text | contains($u) and contains("wait_event"))' --arg p "$PUBLIC"
AP=$(jqr held .sc.approval.id)
WAIT=$(jq -nc --arg h "$H" --arg a "$AP" '{handle: $h, approval_id: $a, timeout_ms: 500}')
sdk pending wait_event "$WAIT"
jqe pending '.sc.event == "timeout" and .sc.approval.status == "pending"'
mj yes decide --cookie="$ALICE" "$AP" confirm
jqe yes '.status == 200 and .body.status == "confirmed"'
sdk decided wait_event "$WAIT"
jqe decided '.sc.event == "approval_decided" and .sc.approval.status == "confirmed"'
sdk ran shell_run "$RUN"
jqe ran '.is_error == false and (.sc.head | contains("OLDER-1"))'
TP=$CT_ID/for:$AU
for d in held confirmed; do
  decided "$TP" prod-ssh ".action == \"shell.run\" and .decision == \"$d\" and .approval == \"$AP\""
done
after=$(decisions "$TP")
echo "decisions: $before, then $after"
[[ $((after - before)) == 2 ]] || fail "the held call and its repeat left $((after - before)) decisions, want 2"
echo "ok: a held call, confirmed in Salsa"
