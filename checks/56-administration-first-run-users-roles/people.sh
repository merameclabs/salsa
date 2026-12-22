#!/usr/bin/env bash
# Gate 56: users, roles and turning a user off, black-box, in login mode with Dex and no [admin]
# roles (its default, ["admin"]), with curl as a browser sends its requests. [admin] step_up = false
# (step-up off: the IdP's sign-in isn't a passkey, and step-up is the Rust tests' and
# app-step-up.spec.ts's).
# - carol (granted admin) lists and reads the users alice, carol and dave, each with its strong
#   ETag equal to its etag member, and no-store. A query, an unknown id, and the user operations'
#   preconditions: 400, 404, 428, 412 exists, 412 stale, 413, and 400 at /roles/0.
# - Roles are the email's grants: carol gives dave lab and takes it away; `me` and `salsa user
#   list --json` follow, and each change is audited as carol's id (role.granted, role.revoked).
# - The self rule: carol can't turn herself off or take away her own admin role (403).
# - Turning dave off: his cookie is refused (401), his OIDC sign-in ends at login_error=
#   login_disabled, his connector token is 401 at /mcp, his settings still show his roles, and
#   user.disabled is audited. Turned on: he signs in, and has his roles.
# - The roles' list: admin, lab and ops with their emails and targets.
# shellcheck disable=SC2034  # PUBLIC is read by the sourced helpers (gate 10)
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
trap login_cleanup EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')

problem() { # STATUS CODE [POINTER]
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ $(header content-type) == application/problem+json* ]] ||
    fail "$LAST: Content-Type '$(header content-type)', want application/problem+json"
  jq -e --arg c "$2" --argjson s "$1" --arg p "${3:-}" '.status == $s and .code == $c
    and ($p == "" or any(.errors[]?; .name == $p))' "$RESP" >/dev/null ||
    fail "$LAST: not a $1 $2 problem${3:+ naming $3}: $(head -c 400 "$RESP")"
}
tagged() { # STATUS: a strong ETag equal to the body's etag, and no-store; sets TAG
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  local e
  e=$(header etag)
  [[ $e =~ ^\"[0-9a-f]{32}\"$ ]] || fail "$LAST: ETag '$e' isn't a strong tag of 32 hex digits"
  [[ $e == "$(jq -r .etag "$RESP")" ]] || fail "$LAST: ETag '$e' isn't the body's etag"
  [[ $(header cache-control) == *no-store* ]] || fail "$LAST: Cache-Control '$(header cache-control)'"
  TAG=$e
}
as() { # JAR METHOD PATH [CURL ARGS...]
  local jar=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$jar" "${SO[@]}" "$@"
}
put_user() { # ID BODY IF-HEADER...
  local id=$1 body=$2
  shift 2
  as "$CAROL" PUT "/admin/users/$id" "${JSONH[@]}" --data-binary "$body" "$@"
}
AUD=0
audited() { # ACTION SUBJECT ACTOR [JQ CONDITION ON .detail]
  AUD=$((AUD + 1))
  tcli "audit-$AUD" audit list --json --limit 0
  want_rc "audit-$AUD" 0
  jq -e --arg a "$1" --arg s "$2" --arg who "$3" "[.entries[] | select(.action == \$a and .subject == \$s
      and .actor == \$who) | .detail | ${4:-true}] | any" "$W/audit-$AUD.out" \
    >/dev/null || fail "no $1 of $2 by $3${4:+ with $4} in the audit log"
}
mcp() { # TOKEN: POST /mcp with a bearer token; sets HTTP_STATUS
  req POST /mcp -H "Authorization: Bearer $1" "${JSONH[@]}" -H 'Accept: application/json, text/event-stream' \
    --data-binary '{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}'
}

# 1. Login mode: three people.
sshd_start
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/salsa.toml" "$(printf '[admin]\nstep_up = false')"
add_target dev-ssh ops
add_target lab-ssh lab
for g in "alice@example.test ops" "carol@example.test admin" "dave@example.test ops"; do
  read -r email role <<<"$g"
  tcli "grant-${email%@*}" user grant "$email" "$role"
  want_rc "grant-${email%@*}" 0
done
login_start "$W/salsa.toml"
for who in alice carol dave; do sign_in "$W/$who.jar" "$who@example.test"; done
ALICE=$W/alice.jar
CAROL=$W/carol.jar
DAVE=$W/dave.jar
as "$CAROL" GET /me
jq -e '.admin == true' "$RESP" >/dev/null || fail "carol, granted admin with no [admin] table, isn't an admin: $(cat "$RESP")"
CAROL_ID=$(jq -r .id "$RESP")
as "$DAVE" GET /me
DAVE_ID=$(jq -r .id "$RESP")

# 2. Lists and reads.
as "$CAROL" GET /admin/users
[[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 300 "$RESP")"
# The three may sign in within one second, so the order (by created_at, then id) is
# checked as that rule, not as the order they signed in.
jq -e '([.items[].email] | sort) == ["alice@example.test", "carol@example.test", "dave@example.test"]
    and ([.items[] | [.created_at, .id]] == ([.items[] | [.created_at, .id]] | sort))
    and all(.items[]; .kind == "oidc" and (.etag | test("^\"[0-9a-f]{32}\"$")) and .disabled_at == null)
    and .next_cursor == null' "$RESP" >/dev/null || fail "the users' list: $(head -c 800 "$RESP")"
as "$CAROL" GET '/admin/users?q=DAVE&limit=1'
jq -e '[.items[].id] == [$d]' --arg d "$DAVE_ID" "$RESP" >/dev/null || fail "the search for DAVE: $(head -c 400 "$RESP")"
as "$CAROL" GET "/admin/users/$DAVE_ID"
tagged 200
jq -e --arg iss "$IDP_ISSUER" '.settings == {"roles": ["ops"], "disabled": false} and .issuer == $iss
    and .email_verified == true and .passkeys == 0' "$RESP" >/dev/null || fail "dave: $(cat "$RESP")"
as "$CAROL" GET "/admin/users/$DAVE_ID?bogus=1"
problem 400 invalid_request
as "$CAROL" GET /admin/users/u-000000000000000000000000
problem 404 not_found
echo "ok: users listed, searched and read with their tags"

# 3. Preconditions and rules.
put_user "$DAVE_ID" '{"roles": ["ops"], "disabled": false}'
problem 428 precondition_required
put_user "$DAVE_ID" '{"roles": ["ops"], "disabled": false}' -H 'If-None-Match: *'
problem 412 exists
put_user u-000000000000000000000000 '{"roles": [], "disabled": false}' -H 'If-Match: *'
problem 404 not_found
put_user "$DAVE_ID" "$(jq -cn --arg p "$(head -c 5000 /dev/zero | tr '\0' a)" '{roles: [], disabled: false, pad: $p}')" -H 'If-Match: *'
problem 413 invalid_request
put_user "$DAVE_ID" '{"roles": ["Bad_Role"], "disabled": false}' -H 'If-Match: *'
problem 400 invalid_request /roles/0
req PUT "/api/v1/admin/users/$DAVE_ID" -b "$CAROL" -H 'Sec-Fetch-Site: cross-site' "${JSONH[@]}" -H 'If-Match: *' \
  --data-binary '{"roles": ["ops"], "disabled": false}'
problem 403 forbidden
echo "ok: 428, 412 exists, 404, 413, 400 at its pointer, and a cross-site edit 403"

# 4. Roles are the email's grants, audited as the admin.
OLD=$TAG
put_user "$DAVE_ID" '{"roles": ["ops", "lab"], "disabled": false}' -H "If-Match: $OLD"
tagged 200
jq -e '.settings.roles == ["lab", "ops"]' "$RESP" >/dev/null || fail "dave's roles after the edit: $(cat "$RESP")"
LAB=$TAG
put_user "$DAVE_ID" '{"roles": ["ops"], "disabled": false}' -H "If-Match: $OLD"
problem 412 stale
as "$DAVE" GET /me
jq -e '.roles == ["lab", "ops"]' "$RESP" >/dev/null || fail "dave's me after the grant: $(cat "$RESP")"
tcli users user list --json
jq -e '[.grants[] | select(.email == "dave@example.test") | .role] | sort == ["lab", "ops"]' "$W/users.out" >/dev/null ||
  fail "salsa user list's grants for dave: $(cat "$W/users.out")"
audited role.granted dave@example.test "$CAROL_ID" '.roles == ["lab"]'
put_user "$DAVE_ID" '{"roles": ["ops"], "disabled": false}' -H "If-Match: $LAB"
tagged 200
audited role.revoked dave@example.test "$CAROL_ID" '.roles == ["lab"]'
OPS=$TAG
echo "ok: roles granted and revoked by email, followed by me and the CLI, and audited as carol"

# 5. The self rule.
as "$CAROL" GET "/admin/users/$CAROL_ID"
tagged 200
put_user "$CAROL_ID" '{"roles": ["admin"], "disabled": true}' -H "If-Match: $TAG"
problem 403 forbidden
put_user "$CAROL_ID" '{"roles": [], "disabled": false}' -H "If-Match: $TAG"
problem 403 forbidden
echo "ok: carol can't turn herself off or take away her own admin role"

# 6. Turning dave off, and on.
req POST /api/v1/me/connector-tokens -b "$DAVE" "${SO[@]}" "${JSONH[@]}" \
  --data-binary '{"name": "people", "tools": ["shell_run"], "targets": ["dev-ssh"], "ttl_s": 3600}'
[[ $HTTP_STATUS == 201 ]] || fail "dave's connector token: $HTTP_STATUS $(head -c 300 "$RESP")"
CT=$(jq -r .token "$RESP")
mcp "$CT"
[[ $HTTP_STATUS != 401 ]] || fail "dave's connector token is refused at /mcp before he is turned off"
put_user "$DAVE_ID" '{"roles": ["ops"], "disabled": true}' -H "If-Match: $OPS"
tagged 200
jq -e '.settings == {"roles": ["ops"], "disabled": true} and (.disabled_at | type == "string")' "$RESP" >/dev/null ||
  fail "dave turned off: $(cat "$RESP")"
OFF=$TAG
audited user.disabled "$DAVE_ID" "$CAROL_ID" '.email == "dave@example.test"'
as "$DAVE" GET /me
problem 401 unauthenticated
mcp "$CT"
[[ $HTTP_STATUS == 401 ]] || fail "dave's connector token answered $HTTP_STATUS at /mcp once he was turned off, want 401"
start_flow "$W/dave2.jar"
idp_login "$W/dave2.jar" "$SIGNIN_AUTHZ" dave@example.test
callback "$W/dave2.jar" "$SIGNIN_CALLBACK"
[[ $HTTP_STATUS == 303 && $SIGNIN_DONE == *login_error=login_disabled* ]] ||
  fail "dave's sign-in while turned off answered $HTTP_STATUS to '$SIGNIN_DONE'"
[[ -z $(cookie "$W/dave2.jar" __Host-salsa_session) ]] || fail "dave's refused sign-in set a session cookie"
put_user "$DAVE_ID" '{"roles": ["ops"], "disabled": false}' -H "If-Match: $OFF"
tagged 200
audited user.enabled "$DAVE_ID" "$CAROL_ID"
sign_in "$W/dave3.jar" dave@example.test
as "$W/dave3.jar" GET /me
jq -e '.roles == ["ops"]' "$RESP" >/dev/null || fail "dave's roles once on again: $(cat "$RESP")"
echo "ok: turned off, dave's session, sign-in and connector token are refused; on again, he signs in with his roles"

# 7. The roles' list.
as "$CAROL" GET /admin/roles
[[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 300 "$RESP")"
jq -e '[.items[].role] == ["admin", "lab", "ops"]
    and (.items[0] | .admin == true and .emails == ["carol@example.test"] and .targets == [])
    and (.items[1] | .admin == false and .emails == [] and .targets == ["lab-ssh"])
    and (.items[2] | .emails == ["alice@example.test", "dave@example.test"] and .targets == ["dev-ssh"])
    and .next_cursor == null' "$RESP" >/dev/null || fail "the roles' list: $(cat "$RESP")"
as "$ALICE" GET /admin/roles
problem 403 forbidden
echo "ok: the roles' list, and alice refused it"
