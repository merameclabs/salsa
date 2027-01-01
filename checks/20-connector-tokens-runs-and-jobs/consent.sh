#!/usr/bin/env bash
# Gate 20: consent may narrow targets, through gate 19's oauth.py and conn.py, in login mode with
# alice granted ops and lab (dev-ssh and lab-ssh), bob lab, and a registered client app-n with an
# https redirect.
# - The consent answer lists both of alice's targets. Each decision body that must be refused is 400
#   invalid_request, and the request still waits for a decision.
# - An allow narrowed to dev-ssh: its client token opens dev-ssh, and lab-ssh is not_found; the
#   grants API's item (the contract's app_list) has targets ["dev-ssh"] after its last use.
# - A remembered consent (no prompt) keeps the targets.
# - prompt=consent with a plain allow widens them (targets null), and the older token's next
#   session_open on lab-ssh works: check 8 reads the grant. Narrowed again to lab-ssh, the older
#   tokens lose dev-ssh.
# - The user's roles still bound it: with alice's lab role revoked, the grant's lab-ssh is
#   not_found.
# - bob's consent to the same app lists only his target, refuses one he may not use, and his grant
#   doesn't touch alice's.
set -euo pipefail
source "$REPO_ROOT/checks/20-connector-tokens-runs-and-jobs/lib.sh"
trap cleanup19 EXIT

conn_env
client_add app-n --redirect-uri https://app-n.example/cb --display-name "App N"
HN=https://app-n.example/cb

# 1. The decision bodies that must be refused; the request keeps waiting.
opj a1 authorize --client-id app-n --redirect-uri "$HN"
RID=$(jqr a1 .request)
[[ ${#RID} == 43 ]] || fail "authorize gave no request: $(head -c 300 "$W/a1.json")"
opj q1 request --cookie="$ALICE" -- "$RID"
jqe q1 '.status == 200 and .body.state == "consent" and .body.targets == ["dev-ssh", "lab-ssh"]'
n=0
for raw in '{"decision": "allow", "targets": []}' '{"decision": "allow", "targets": ["nope-ssh"]}' \
  '{"decision": "allow", "targets": ["dev-ssh", "dev-ssh"]}' '{"decision": "allow", "targets": "dev-ssh"}' \
  '{"decision": "deny", "targets": ["dev-ssh"]}' '{"decision": "allow", "targets": ["dev-ssh"], "x": 1}'; do
  n=$((n + 1))
  opj "bad$n" decide --cookie="$ALICE" --raw "$raw" -- "$RID"
  jqe "bad$n" '.status == 400 and .body.code == "invalid_request" and (.body.errors | length > 0)'
done
opj q1again request --cookie="$ALICE" -- "$RID"
jqe q1again '.status == 200 and .body.state == "consent"'
echo "ok: the decision bodies refused, the request still waiting"

# 2. An allow narrowed to dev-ssh.
cnj f1 narrow-flow --cookie="$ALICE" --client-id app-n --redirect-uri "$HN" --target dev-ssh
jqe f1 '.request.body.state == "consent" and .decide.status == 200 and .token.status == 200'
TA1=$(jqr f1 .token.body.access_token)
opj s1 tool --token "$TA1" session_open '{"target": "dev-ssh", "open_key": "c1"}'
ok_tool s1
opj s2 tool --token "$TA1" session_open '{"target": "lab-ssh", "open_key": "c2"}'
err_tool s2 not_found
opj g1 grants --cookie="$ALICE"
jqe g1 '.status == 200 and (.body.items | length == 1) and .body.next_cursor == null
  and (.body.items[0] | keys_unsorted == ["id", "client_id", "name", "kind", "assurance", "created_at", "last_used_at",
    "targets", "agent", "sessions", "jobs", "killed", "etag"])
  and .body.items[0].client_id == "app-n" and .body.items[0].targets == ["dev-ssh"]'
echo "ok: a narrowed allow"

# 3. A remembered consent keeps the targets.
cnj f2 narrow-flow --cookie="$ALICE" --client-id app-n --redirect-uri "$HN"
jqe f2 '.request.body.state == "redirect" and .decide == null and .token.status == 200'
TA2=$(jqr f2 .token.body.access_token)
opj s3 tool --token "$TA2" session_open '{"target": "lab-ssh", "open_key": "c3"}'
err_tool s3 not_found
echo "ok: a remembered consent keeps them"

# 4. A plain allow widens them, and an older token follows at its next request; narrowing again
#    takes dev-ssh away.
cnj f3 narrow-flow --cookie="$ALICE" --client-id app-n --redirect-uri "$HN" --prompt consent
jqe f3 '.request.body.state == "consent" and .decide.status == 200 and .token.status == 200'
opj g2 grants --cookie="$ALICE"
jqe g2 '.status == 200 and (.body.items | length) >= 1 and (.body.items[0] | has("targets") and .targets == null)'
opj s4 tool --token "$TA1" session_open '{"target": "lab-ssh", "open_key": "c4"}'
ok_tool s4
cnj f4 narrow-flow --cookie="$ALICE" --client-id app-n --redirect-uri "$HN" --prompt consent --target lab-ssh
jqe f4 '.decide.status == 200 and .token.status == 200'
opj g3 grants --cookie="$ALICE"
jqe g3 '.body.items[0].targets == ["lab-ssh"]'
opj s5 tool --token "$TA1" session_open '{"target": "dev-ssh", "open_key": "c5"}'
err_tool s5 not_found
opj s6 tool --token "$TA2" session_open '{"target": "lab-ssh", "open_key": "c6"}'
ok_tool s6
echo "ok: widening and narrowing again reach older tokens at their next session_open"

# 5. The user's roles still bound it.
tcli rv-lab user revoke alice@example.test lab
want_rc rv-lab 0
opj s7 tool --token "$TA2" session_open '{"target": "lab-ssh", "open_key": "c7"}'
err_tool s7 not_found
echo "ok: the user's roles bound the grant"

# 6. bob: only his target, and his grant apart from alice's.
opj a5 authorize --client-id app-n --redirect-uri "$HN"
RID5=$(jqr a5 .request)
opj q5 request --cookie="$BOB" -- "$RID5"
jqe q5 '.status == 200 and .body.targets == ["lab-ssh"]'
opj bad-bob decide --cookie="$BOB" --raw '{"decision": "allow", "targets": ["dev-ssh"]}' -- "$RID5"
jqe bad-bob '.status == 400 and .body.code == "invalid_request" and .body.errors[0].name == "/targets"'
cnj f5 narrow-flow --cookie="$BOB" --client-id app-n --redirect-uri "$HN"
jqe f5 '.decide.status == 200 and .token.status == 200'
opj g-bob grants --cookie="$BOB"
jqe g-bob '(.body.items | length == 1) and .body.items[0].targets == null'
opj g-alice grants --cookie="$ALICE"
jqe g-alice '.body.items[0].targets == ["lab-ssh"]'
echo "ok: another user's consent"
