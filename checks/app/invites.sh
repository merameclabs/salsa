#!/usr/bin/env bash
# Inviting people, black-box: the people admin's new operations in login mode with Dex, with curl as
# a browser sends its requests. A passkey ceremony isn't completed here (that needs an
# authenticator: app-invite.spec.ts's Chromium has one, and the edge's router tests a software one).
# - carol (admin) invites pat with lab: 201 with the link `PUBLIC/app/invite#code=CODE`; the list
#   names it, with no link; a non-admin, a cross-site request, 413, a body's members at their
#   pointers, and an email a user or a live invitation has are refused. Audited as carol.
# - /auth/invite/start: with the code (lowercased, without hyphens too), who it invites, who invited
#   them, and a passkey registration's options for the email; an unknown code 404, cross-site 403, a body of
#   another shape 400. A finish that doesn't verify is 401, and sets no cookie.
# - Withdrawn by its tag (428 without one, 412 with another): its link is 404 as withdrawn, a
#   second withdrawal 404; audited as carol.
# - The code is in no line of the log, and not in salsa.db.
# - A grant to an email before its first sign-in: carol grants dave lab (400 for a bad email or no
#   role); dave's first sign-in, after it, holds lab and sees lab-ssh. Audited as carol.
# - Blocked: erin signs in through the IdP after her invitation, and henry loses admin after his:
#   both links refused at start, and listed as blocked, with who made them.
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
refused() { # STATUS CODE MESSAGE: an /auth/ route's envelope
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  jq -e --arg c "$2" --arg m "$3" '.error.code == $c and .error.message == $m' "$RESP" >/dev/null ||
    fail "$LAST: not $1 $2 \"$3\": $(head -c 400 "$RESP")"
}
as() { # JAR METHOD PATH [CURL ARGS...]
  local jar=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$jar" "${SO[@]}" "$@"
}
invite() { # JAR BODY [CURL ARGS...]
  local jar=$1 body=$2
  shift 2
  as "$jar" POST /admin/invitations "${JSONH[@]}" --data-binary "$body" "$@"
}
start() { # BODY [CURL ARGS...]
  local body=$1
  shift
  req POST /auth/invite/start "${JSONH[@]}" --data-binary "$body" "$@"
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

# 1. Login mode: carol (admin) and alice (ops); dave hasn't signed in.
sshd_start
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
# 68-operability's step-up off: the IdP's sign-in isn't a passkey (app-step-up.spec.ts has step-up).
login_config "$W/salsa.toml" "$(printf '[admin]\nstep_up = false')"
add_target dev-ssh ops
add_target lab-ssh lab
for g in "alice@example.test ops" "carol@example.test admin"; do
  read -r email role <<<"$g"
  tcli "grant-${email%@*}" user grant "$email" "$role"
  want_rc "grant-${email%@*}" 0
done
login_start "$W/salsa.toml"
for who in alice carol; do sign_in "$W/$who.jar" "$who@example.test"; done
ALICE=$W/alice.jar
CAROL=$W/carol.jar
as "$CAROL" GET /me
CAROL_ID=$(jq -r .id "$RESP")

# 2. An invitation, and its refusals.
PAT='{"email": "Pat@Example.test", "name": "Pat", "roles": ["lab"]}'
invite "$ALICE" "$PAT"
problem 403 forbidden
req POST /api/v1/admin/invitations -b "$CAROL" -H 'Sec-Fetch-Site: cross-site' "${JSONH[@]}" --data-binary "$PAT"
problem 403 forbidden
invite "$CAROL" "$(jq -cn --arg p "$(head -c 5000 /dev/zero | tr '\0' a)" '{email: "p@example.test", name: "P", roles: [], pad: $p}')"
problem 413 invalid_request
invite "$CAROL" '{"email": "nope", "name": "", "roles": ["Bad_Role"]}'
problem 400 invalid_request /email
for p in /name /roles/0; do
  jq -e --arg p "$p" 'any(.errors[]; .name == $p)' "$RESP" >/dev/null || fail "a bad invitation's errors don't name $p: $(cat "$RESP")"
done
invite "$CAROL" '{"email": "alice@example.test", "name": "Alice", "roles": []}'
problem 400 invalid_request /email
invite "$CAROL" "$PAT"
[[ $HTTP_STATUS == 201 ]] || fail "$LAST answered $HTTP_STATUS, want 201: $(head -c 400 "$RESP")"
LINK=$(jq -r .link "$RESP")
INV=$(jq -r .invitation.id "$RESP")
INV_TAG=$(jq -r .invitation.etag "$RESP")
[[ $LINK =~ ^$PUBLIC/app/invite#code=([0-9A-HJKMNP-TV-Z]{4}(-[0-9A-HJKMNP-TV-Z]{4}){4})$ ]] ||
  fail "the invitation's link: '$LINK'"
CODE=${BASH_REMATCH[1]}
jq -e '.invitation | .email == "pat@example.test" and .name == "Pat" and .roles == ["lab"]
    and .expired == false and (.id | test("^i-[0-9a-f]{24}$"))' "$RESP" >/dev/null ||
  fail "the invitation made: $(cat "$RESP")"
as "$CAROL" GET /admin/invitations
jq -e --arg id "$INV" '[.items[].id] == [$id] and (.items[0] | has("link") | not) and .next_cursor == null' \
  "$RESP" >/dev/null || fail "the invitations' list: $(cat "$RESP")"
invite "$CAROL" "$PAT"
problem 400 invalid_request /email
audited invitation.created "$INV" "$CAROL_ID" '.email == "pat@example.test" and .roles == ["lab"]'
echo "ok: an invitation made with its link, listed, refused to alice, cross-site, too large, malformed and for a taken email"

# 3. Its link: who it invites, and a passkey registration's options.
start "{\"code\": \"$CODE\"}" -H 'Sec-Fetch-Site: cross-site'
[[ $HTTP_STATUS == 403 ]] || fail "a cross-site invite start answered $HTTP_STATUS"
start '{"code": "0000-0000-0000-0000-0000"}' "${SO[@]}"
refused 404 not_found "that link isn't an invitation's: check it was copied whole"
start "{\"code\": \"$CODE\", \"x\": 1}" "${SO[@]}"
[[ $HTTP_STATUS == 400 ]] || fail "an invite start with another member answered $HTTP_STATUS"
LOWER=$(tr -d '-' <<<"$CODE" | tr '[:upper:]' '[:lower:]')
start "{\"code\": \"$LOWER\"}" "${SO[@]}"
[[ $HTTP_STATUS == 200 ]] || fail "the invite start answered $HTTP_STATUS: $(head -c 400 "$RESP")"
jq -e '.email == "pat@example.test" and .name == "Pat" and (.ceremony | length) == 43
    and (.invited_by | type) == "string"
    and .publicKey.user.name == "pat@example.test" and .publicKey.user.displayName == "Pat"
    and .publicKey.authenticatorSelection.residentKey == "required"' "$RESP" >/dev/null ||
  fail "the invite start's answer: $(head -c 800 "$RESP")"
CEREMONY=$(jq -r .ceremony "$RESP")
req POST /auth/invite/finish "${SO[@]}" "${JSONH[@]}" \
  --data-binary "{\"ceremony\": \"$CEREMONY\", \"credential\": {\"id\": \"x\", \"type\": \"public-key\"}}"
[[ $HTTP_STATUS == 401 ]] || fail "a finish that doesn't verify answered $HTTP_STATUS"
[[ -z $(header set-cookie) ]] || fail "a failed invite finish set a cookie"
echo "ok: the link's start reads the invitation with a passkey's options; an unknown code, cross-site and a bad finish refused"

# 4. Withdrawn by its tag.
as "$CAROL" DELETE "/admin/invitations/$INV"
problem 428 precondition_required
as "$CAROL" DELETE "/admin/invitations/$INV" -H 'If-Match: "0123"'
problem 412 stale
as "$ALICE" DELETE "/admin/invitations/$INV" -H "If-Match: $INV_TAG"
problem 403 forbidden
as "$CAROL" DELETE "/admin/invitations/$INV" -H "If-Match: $INV_TAG"
[[ $HTTP_STATUS == 204 ]] || fail "the withdrawal answered $HTTP_STATUS: $(head -c 400 "$RESP")"
as "$CAROL" DELETE "/admin/invitations/$INV" -H "If-Match: $INV_TAG"
problem 404 not_found
start "{\"code\": \"$CODE\"}" "${SO[@]}"
refused 404 not_found "an admin withdrew this invitation: ask them for a new one"
audited invitation.withdrawn "$INV" "$CAROL_ID" '.email == "pat@example.test"'
echo "ok: withdrawn by its tag (428, 412, 403 first), its link refused after"

# 5. The code is in no log line and not in the store.
BARE=$(tr -d '-' <<<"$CODE")
for f in "$SALSA_STATE/stderr" "$SALSA_STATE/stdout"; do
  if grep -qF -e "$CODE" -e "$BARE" "$f"; then fail "the invitation's code is in $f"; fi
done
for f in "$SALSA_STATE"/salsa.db*; do
  if grep -qaF -e "$CODE" -e "$BARE" "$f"; then fail "the invitation's code is in $f"; fi
done
echo "ok: the code is in no log line and not in the store"

# 6. A grant to an email before its first sign-in.
as "$CAROL" POST /admin/grants "${JSONH[@]}" --data-binary '{"email": "dave", "roles": []}'
problem 400 invalid_request /email
jq -e 'any(.errors[]; .name == "/roles")' "$RESP" >/dev/null || fail "a grant with no role: $(cat "$RESP")"
as "$ALICE" POST /admin/grants "${JSONH[@]}" --data-binary '{"email": "dave@example.test", "roles": ["lab"]}'
problem 403 forbidden
as "$CAROL" POST /admin/grants "${JSONH[@]}" --data-binary '{"email": "Dave@Example.test", "roles": ["lab"]}'
[[ $HTTP_STATUS == 200 ]] || fail "the grant answered $HTTP_STATUS: $(head -c 400 "$RESP")"
jq -e '. == {"email": "dave@example.test", "roles": ["lab"]}' "$RESP" >/dev/null || fail "the grant's answer: $(cat "$RESP")"
audited role.granted dave@example.test "$CAROL_ID" '.roles == ["lab"]'
sign_in "$W/dave.jar" dave@example.test
as "$W/dave.jar" GET /me
jq -e '.roles == ["lab"]' "$RESP" >/dev/null || fail "dave's roles at his first sign-in: $(cat "$RESP")"
as "$W/dave.jar" GET /targets
jq -e '[.items[].name] == ["lab-ssh"]' "$RESP" >/dev/null || fail "dave's targets: $(cat "$RESP")"
echo "ok: a role granted to dave's email before he signed in is his at his first sign-in"

# 7. Blocked (app-invite-people's verify): an invitation whose email has signed in through the
# identity provider since, or whose admin is no longer one, is refused at start (before the browser
# makes a passkey), and listed so with who made it. Refusals name the person, not an id.
invite "$CAROL" '{"email": "erin@example.test", "name": "Erin", "roles": ["lab"]}'
[[ $HTTP_STATUS == 201 ]] || fail "erin's invitation answered $HTTP_STATUS: $(head -c 400 "$RESP")"
jq -e '.invitation.blocked == null and .invitation.created_by_name == "carol"' "$RESP" >/dev/null ||
  fail "erin's invitation: $(cat "$RESP")"
[[ $(jq -r .link "$RESP") =~ \#code=(.+)$ ]] || fail "erin's link: $(cat "$RESP")"
ERIN_CODE=${BASH_REMATCH[1]}
start "{\"code\": \"$ERIN_CODE\"}" "${SO[@]}"
[[ $HTTP_STATUS == 200 ]] || fail "erin's invite start answered $HTTP_STATUS: $(head -c 400 "$RESP")"
sign_in "$W/erin.jar" erin@example.test
start "{\"code\": \"$ERIN_CODE\"}" "${SO[@]}"
refused 404 not_found "you have an account with this email already: sign in with it, and ask an admin for the roles this invitation would have given"
invite "$CAROL" '{"email": "erin@example.test", "name": "Erin", "roles": []}'
problem 400 invalid_request /email
jq -e '.errors[0].detail == "erin has an account with this email already: give them roles on their page"' \
  "$RESP" >/dev/null || fail "inviting erin again: $(cat "$RESP")"
invite "$CAROL" '{"email": "zed@example.test", "name": "  ", "roles": []}'
problem 400 invalid_request /name

tcli grant-henry user grant henry@example.test admin
want_rc grant-henry 0
sign_in "$W/henry.jar" henry@example.test
invite "$W/henry.jar" '{"email": "yy@example.test", "name": "Yy", "roles": ["admin"]}'
[[ $HTTP_STATUS == 201 ]] || fail "henry's invitation answered $HTTP_STATUS: $(head -c 400 "$RESP")"
[[ $(jq -r .link "$RESP") =~ \#code=(.+)$ ]] || fail "yy's link: $(cat "$RESP")"
YY_CODE=${BASH_REMATCH[1]}
invite "$CAROL" '{"email": "yy@example.test", "name": "Yy", "roles": []}'
problem 400 invalid_request /email
jq -e '.errors[0].detail == "this email has a pending invitation: withdraw it to invite again"' \
  "$RESP" >/dev/null || fail "inviting yy again: $(cat "$RESP")"
tcli revoke-henry user revoke henry@example.test admin
want_rc revoke-henry 0
start "{\"code\": \"$YY_CODE\"}" "${SO[@]}"
refused 404 not_found "the admin who invited you is no longer an admin: ask an admin for a new invitation"
as "$CAROL" GET /admin/invitations
jq -e '[.items[] | {email, blocked, created_by_name}] | sort_by(.email) == [
    {"email": "erin@example.test", "blocked": "taken", "created_by_name": "carol"},
    {"email": "yy@example.test", "blocked": "inviter", "created_by_name": "henry"}]' "$RESP" >/dev/null ||
  fail "the blocked invitations' list: $(cat "$RESP")"
echo "ok: an invitation is refused at start once its email has an account or its admin is no longer one, and listed so"
