#!/usr/bin/env bash
# Gate 57: who reads which recording, black-box, in login mode, with a test IdP, no [recording]
# table (so the auditor role is `auditor`), no [admin] roles (so admins hold `admin`, the default),
# and [admin] step_up = false (step-up off: the IdP's sign-in isn't a passkey, and seeing someone
# else's screen needs one; step-up is the Rust tests' and app-step-up-seen.spec.ts's).
# - alice (ops) records dev-ssh and bob (lab) records lab-ssh; carol holds auditor and dave admin.
# - carol and dave list both recordings and read each (get and cast), and an unknown id is 404 to
#   them; me.auditor is true for both, me.admin only for dave; principal= finds alice's alone.
# - alice and bob list their own alone; another's recording, an unknown id and a malformed one are 403
#   forbidden at each of the five operations; a filter naming another's principal finds nothing;
#   me.auditor is false for them.
# - The old page's /api/recordings routes are gone: dave's sign-in reaches nothing there, 404 at
#   each.
# - carol changes nothing: every /admin/ operation api/openapi.json names is 403 forbidden to her,
#   and the audit log, `salsa user list --json` and `salsa target list --json` are the same after.
# - Without a sign-in, 401.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
ZERO="s-000000000000000000000000"

as() { # WHO PATH [CURL ARGS...]: GET /api/v1PATH with WHO's sign-in
  local who=$1 p=$2
  shift 2
  req GET "/api/v1$p" -b "$W/$who.jar" "${SO[@]}" "$@"
}
problem() { # STATUS CODE
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ $(header content-type) == application/problem+json* ]] ||
    fail "$LAST: Content-Type '$(header content-type)', want application/problem+json"
  jq -e --arg c "$2" --argjson s "$1" '.status == $s and .code == $c' "$RESP" >/dev/null ||
    fail "$LAST: not a $1 $2 problem: $(head -c 400 "$RESP")"
}
okj() { # JQ FILTER WHAT: a 200 whose body holds
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 400 "$RESP")"
  jq -e "$1" "$RESP" >/dev/null || fail "$LAST: $2: $(head -c 600 "$RESP")"
}
both_complete() {
  as carol "/recordings?limit=200"
  [[ $HTTP_STATUS == 200 ]] && jq -e '[.items[] | select(.state == "complete")] | length == 2' "$RESP" >/dev/null
}
snapshot() { # NAME: what an admin operation could change
  tcli "$1-audit" audit list --json --limit 0
  tcli "$1-users" user list --json
  tcli "$1-targets" target list --json
  local f
  for f in audit users targets; do
    want_rc "$1-$f" 0
    cat "$W/$1-$f.out"
  done >"$W/$1.snapshot"
}

# --- Login mode, four people ------------------------------------------------------------------------------
sshd_start
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
BASE=""
STATE=$W/login
idp_start
login_config "$W/login.toml" "$(printf '[admin]\nstep_up = false')"
add_target dev-ssh ops
add_target lab-ssh lab
for g in "alice ops" "bob lab" "carol auditor" "dave admin"; do
  read -r who role <<<"$g"
  tcli "grant-$who" user grant "$who@example.test" "$role"
  want_rc "grant-$who" 0
done
login_start "$W/login.toml"
for who in alice bob carol dave; do sign_in "$W/$who.jar" "$who@example.test"; done
probe "$W/alice.jar" --target dev-ssh --cmd "printf 'ALICE-%s\n' OK" --dump-diffs "$W/alice.diffs" >"$W/alice.probe" ||
  fail "alice's session failed: $(cat "$W/alice.probe")"
probe "$W/bob.jar" --target lab-ssh --cmd "printf 'BOB-%s\n' OK" --dump-diffs "$W/bob.diffs" >"$W/bob.probe" ||
  fail "bob's session failed: $(cat "$W/bob.probe")"
until_ok 15 both_complete || fail "carol, an auditor, doesn't list both recordings complete: $(head -c 600 "$RESP")"
A=$(jq -r '.items[] | select(.who == "alice@example.test") | .id' "$RESP")
B=$(jq -r '.items[] | select(.who == "bob@example.test") | .id' "$RESP")
AP=$(jq -r '.items[] | select(.who == "alice@example.test") | .principal' "$RESP")
BP=$(jq -r '.items[] | select(.who == "bob@example.test") | .principal' "$RESP")
[[ $A == s-* && $B == s-* && $AP == u-* && $BP == u-* ]] ||
  fail "carol's list doesn't name alice's and bob's recordings: $(head -c 600 "$RESP")"

# --- carol (auditor) and dave (admin): every one -----------------------------------------------------------
for who in carol dave; do
  as "$who" "/recordings?limit=200"
  okj "[.items[].id] | (index(\"$A\") != null and index(\"$B\") != null)" "$who lists both"
  for id in "$A" "$B"; do
    as "$who" "/recordings/$id"
    okj ".id == \"$id\" and .verification.ok == true" "$who reads $id with its verification"
    as "$who" "/recordings/$id/cast"
    [[ $HTTP_STATUS == 200 ]] || fail "$who: the cast of $id answered $HTTP_STATUS"
  done
  as "$who" "/recordings/$ZERO"
  problem 404 not_found
done
as carol /me
okj '.auditor == true and .admin == false' "me for carol, an auditor"
as dave /me
okj '.auditor == true and .admin == true' "me for dave, an admin"
as carol "/recordings?principal=$AP&limit=200"
okj "[.items[].id] == [\"$A\"]" "principal= finds alice's alone"
for p in /api/recordings "/api/recordings/$A/cast" "/api/recordings/$A/records" "/api/recordings/$A/lines?first=0&count=1"; do
  req GET "$p" -b "$W/dave.jar" "${SO[@]}"
  [[ $HTTP_STATUS == 404 ]] || fail "the old $p answered $HTTP_STATUS to dave, want 404: $(head -c 300 "$RESP")"
done
echo "ok: an auditor and an admin read every recording; me.auditor; the old routes are gone"

# --- alice and bob: their own -------------------------------------------------------------------------------
for pair in "alice $A $B $BP" "bob $B $A $AP"; do
  read -r who own other otherp <<<"$pair"
  as "$who" "/recordings?limit=200"
  okj "[.items[].id] == [\"$own\"]" "$who lists hers or his alone"
  as "$who" "/recordings?principal=$otherp"
  okj '.items == []' "$who's filter naming another's principal finds nothing"
  as "$who" /me
  okj '.auditor == false and .admin == false' "me for $who"
  for id in "$other" "$ZERO" abc; do
    for p in "" /cast /records "/lines?first=0&count=1"; do
      as "$who" "/recordings/$id$p"
      problem 403 forbidden
    done
  done
done
as alice "/recordings/$A/cast"
[[ $HTTP_STATUS == 200 ]] || fail "alice's own cast answered $HTTP_STATUS"
grep -qF ALICE-OK "$RESP" || fail "alice's cast lacks her output"
echo "ok: a person reads their own alone, and another's, an unknown and a malformed id are 403 at every operation"

# --- carol changes nothing -----------------------------------------------------------------------------------
jq -r '.paths | to_entries[] | select(.key | startswith("/admin/")) | .key as $p | .value | to_entries[]
    | select(.value | type == "object" and has("operationId")) | "\(.key) \($p) \(.value.operationId)"' \
  "$REPO_ROOT/api/openapi.json" >"$W/ops"
n=$(wc -l <"$W/ops")
((n >= 11)) || fail "api/openapi.json names $n admin operations, want at least eleven"
snapshot before
while read -r method path op; do
  p=$(sed -e 's#{name}#adm-none#g' -e 's#{id}#u-000000000000000000000000#g' -e 's#{path}#adm-none#g' -e 's#{template}#adm-none#g' <<<"$path")
  [[ $p != *"{"* ]] || fail "$op: a path parameter this check doesn't fill: $path"
  m=${method^^}
  extra=(-H 'If-Match: *')
  [[ $m == PUT || $m == POST || $m == PATCH ]] && extra+=("${JSONH[@]}" --data-binary '{}')
  req "$m" "/api/v1$p" -b "$W/carol.jar" "${SO[@]}" "${extra[@]}"
  [[ $HTTP_STATUS == 403 ]] || fail "$op as carol answered $HTTP_STATUS, want 403: $(head -c 300 "$RESP")"
  problem 403 forbidden
done <"$W/ops"
snapshot after
cmp -s "$W/before.snapshot" "$W/after.snapshot" ||
  fail "carol's refused admin calls changed something: $(diff "$W/before.snapshot" "$W/after.snapshot" | head -n 20)"
req GET /api/v1/recordings "${SO[@]}"
[[ $HTTP_STATUS == 401 ]] || fail "GET /api/v1/recordings without a sign-in answered $HTTP_STATUS, want 401"
echo "ok: carol, an auditor, is 403 at each of the $n admin operations and changes nothing; no sign-in is 401"
