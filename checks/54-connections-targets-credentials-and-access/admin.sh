#!/usr/bin/env bash
# Gate 54: the admin API, black-box, with curl as a browser sends its requests, and `salsa-dev agent
# headers` for DPoP.
# - Login mode with [admin] roles = ["admin"]: alice (ops) isn't an admin and carol (admin) is, and
#   me says so. Each of the seven operations is 403 to alice, and to a service principal with the
#   role ops, even with a valid body and precondition, and writes nothing; a service principal with
#   the role admin reaches them.
# - As carol: an edit needs Sec-Fetch-Site: same-origin; a target made (201), read and edited by its
#   tag (the ETag header is the body's etag; 428 with no precondition, 412 exists, 412 stale, a weak
#   tag never matches, a write that changes nothing keeps its tag; no-store); a CLI target edited too,
#   which `salsa target list --json` then shows.
# - Secrets: written by the keys process (the file 0600, with its targets and the value), listed by
#   target and never answered with their value; a rebinding without the value is refused; replaced
#   and deleted by tag.
# - The audit log names carol's id for each write. No secret value is in an answer, the server's
#   output, salsa.db or the audit log.
# - --dev: the browser is an admin; a config target is read-only (403); an agent's sandbox target is
#   in no list and is 404; a PUT of a sandbox name is 400; [admin] is refused.
# shellcheck disable=SC2034  # CA, BASE and URL are read by the sourced helpers (gates 10 and 13)
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
trap login_cleanup EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
NONE=(-H 'If-None-Match: *')
VALUES=$W/values
ANSWERS=$W/answers
: >"$VALUES"
: >"$ANSWERS"

problem_at() { # FILE STATUS CODE [POINTER]: FILE is RFC 9457 problem details with STATUS and CODE
  jq -e --arg c "$3" --argjson s "$2" --arg p "${4:-}" '(keys | sort) == ["code", "detail", "errors", "retryable", "status", "title", "type"]
    and .type == "about:blank" and .status == $s and .code == $c and .retryable == false
    and (.detail | type == "string" and length > 0)
    and (if $c == "invalid_request" then (.errors | type == "array" and length > 0) else .errors == null end)
    and ($p == "" or any(.errors[]?; .name == $p))' "$1" >/dev/null 2>&1 ||
    fail "$LAST: not a $2 $3 problem${4:+ naming $4}: $(head -c 400 "$1")"
}
problem() { # STATUS CODE [POINTER]: the last answer
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  [[ $(header content-type) == application/problem+json* ]] ||
    fail "$LAST: Content-Type '$(header content-type)', want application/problem+json"
  problem_at "$RESP" "$@"
}
jqr() { # FILTER WHAT [JQ ARGS...]: fails unless jq -e FILTER holds on the last body
  local filter=$1 what=$2
  shift 2
  jq -e "$@" "$filter" "$RESP" >/dev/null 2>&1 || fail "$what: $(head -c 500 "$RESP")"
}
tagged() { # STATUS: the last answer is STATUS, its ETag a strong tag equal to its etag, and no-store
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 400 "$RESP")"
  local e
  e=$(header etag)
  [[ $e =~ ^\"[0-9a-f]{32}\"$ ]] || fail "$LAST: ETag '$e' isn't a strong tag of 32 hex digits"
  [[ $e == "$(jq -r .etag "$RESP")" ]] || fail "$LAST: ETag '$e' isn't the body's etag $(jq -c .etag "$RESP")"
  [[ $(header cache-control) == *no-store* ]] || fail "$LAST: Cache-Control '$(header cache-control)', want no-store"
  TAG=$e
}
as() { # JAR METHOD PATH [CURL ARGS...]: a same-origin request with JAR's session; keeps the answer
  local jar=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$jar" "${SO[@]}" "$@"
  cat "$RESP" >>"$ANSWERS"
}
dcall() { # NAME AGENT_FILE METHOD PATH [CURL ARGS...]: a DPoP request; the answer in $W/NAME.body
  local name=$1 af=$2 m=$3 p=$4
  shift 4
  hdrs "h-$name" "$af" "$m" "$URL/api/v1$p"
  call "$name" "$m" "$URL/api/v1$p" "$H" "$@"
  cat "$W/$name.body" >>"$ANSWERS"
}
ssh_doc() { # NAME [ROLE...]: an ssh target's settings on the test sshd, compact
  local name=$1
  shift
  jq -cn --arg n "$name" --argjson p "$SSHD_PORT" --arg u "$SSHD_USER" --arg k "$SSHD_HOSTKEY" \
    '{name: $n, kind: "ssh", address: {type: "tcp", host: "127.0.0.1", port: $p}, user: $u,
      host_trust: {type: "pin", sha256: $k}, password_ref: null, max_sessions: 10, sudo_path: "/usr/bin/sudo",
      osc52: "deny", osc8_schemes: ["http", "https"], files: "both", roles: $ARGS.positional, tags: []}' --args "$@"
}
value() { # a fresh secret value of 24 letters and digits, remembered as one to look for
  local v
  v=$(LC_ALL=C tr -dc 'A-Za-z0-9' </dev/urandom | head -c 24)
  printf '%s\n' "$v" >>"$VALUES"
  printf '%s' "$v"
}

# 1. Login mode: who is an admin.
sshd_start
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
# 68-operability's step-up off: the IdP's sign-in isn't a passkey (app-step-up.spec.ts has step-up).
login_config "$W/salsa.toml" "$(printf '[admin]\nroles = ["admin"]\nstep_up = false')"
add_target dev-ssh ops
sshd_allow adm-a adm-x
tcli grant-alice user grant alice@example.test ops
want_rc grant-alice 0
tcli grant-carol user grant carol@example.test admin
want_rc grant-carol 0
login_start "$W/salsa.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
sign_in "$W/alice.jar" alice@example.test
sign_in "$W/carol.jar" carol@example.test
ALICE=$W/alice.jar
CAROL=$W/carol.jar
as "$ALICE" GET /me
jqr '.admin == false and .roles == ["ops"]' "me as alice, who isn't an admin"
as "$CAROL" GET /me
jqr '.admin == true and .roles == ["admin"]' "me as carol, an admin"
CAROL_ID=$(jq -r .id "$RESP")

# Each operation is refused to alice before it does anything, a valid body and precondition included.
for op in "GET /admin/targets" "GET /admin/targets/dev-ssh" "PUT /admin/targets/adm-x" "DELETE /admin/targets/dev-ssh" \
  "GET /admin/secrets" "PUT /admin/secrets/adm-x-password" "DELETE /admin/secrets/adm-x-password"; do
  read -r m p <<<"$op"
  extra=()
  case "$m $p" in
    "PUT /admin/targets/adm-x") extra=(--data-binary "$(ssh_doc adm-x ops)" "${JSONH[@]}" "${NONE[@]}") ;;
    "PUT /admin/secrets/adm-x-password")
      extra=(--data-binary "$(jq -cn --arg v "$(value)" '{value: $v, targets: ["adm-x"]}')" "${JSONH[@]}" "${NONE[@]}") ;;
    DELETE*) extra=(-H 'If-Match: *') ;;
  esac
  as "$ALICE" "$m" "$p" "${extra[@]}"
  problem 403 forbidden
done
echo "ok: me says who is an admin, and every admin operation is 403 to alice, who isn't one"

# Service principals: one with ops, refused; one with admin, an admin.
principal ops-bot ops
OPS_AF=$W/ops-bot.json
principal admin-bot admin
ADMIN_AF=$W/admin-bot.json
dcall ops-list "$OPS_AF" GET /admin/targets
[[ $HTTP_STATUS == 403 ]] || fail "$LAST answered $HTTP_STATUS, want 403"
problem_at "$W/ops-list.body" 403 forbidden
dcall ops-put "$OPS_AF" PUT /admin/targets/adm-x --data-binary "$(ssh_doc adm-x ops)" "${JSONH[@]}" "${NONE[@]}"
[[ $HTTP_STATUS == 403 ]] || fail "$LAST answered $HTTP_STATUS, want 403"
problem_at "$W/ops-put.body" 403 forbidden
dcall admin-me "$ADMIN_AF" GET /me
jq -e '.admin == true and .kind == "service" and .method == "dpop"' "$W/admin-me.body" >/dev/null ||
  fail "me as admin-bot: $(head -c 300 "$W/admin-me.body")"
dcall admin-list "$ADMIN_AF" GET /admin/targets
[[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS, want 200: $(head -c 300 "$W/admin-list.body")"
jq -e '[.items[].settings.name] == ["dev-ssh"] and .next_cursor == null' "$W/admin-list.body" >/dev/null ||
  fail "admin-bot's list, after the refused writes: $(head -c 400 "$W/admin-list.body")"
[[ ! -e $STATE/keys/vault/adm-x-password.json ]] || fail "a refused secret write left keys/vault/adm-x-password.json"
echo "ok: a service principal is an admin by its role alone, and the refused writes wrote nothing"

# 2. An admin's edits. A write needs a same-origin page: none (a typed URL) is for a GET alone.
DOC=$(ssh_doc adm-a ops)
for site in "" none cross-site; do
  site_h=()
  [[ -z $site ]] || site_h=(-H "Sec-Fetch-Site: $site")
  req PUT /api/v1/admin/targets/adm-a -b "$CAROL" "${site_h[@]}" --data-binary "$DOC" "${JSONH[@]}" "${NONE[@]}"
  problem 403 forbidden
done
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$DOC" "${JSONH[@]}"
problem 428 precondition_required
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$DOC" "${JSONH[@]}" "${NONE[@]}"
tagged 201
T1=$TAG
jq -e --argjson d "$DOC" --arg pr "adm-a/$SSHD_USER" '(keys | sort) == ["client", "etag", "group", "principal", "settings", "source", "updated_at"]
  and .settings == $d and .source == "api" and .principal == $pr and .client == null' "$RESP" >/dev/null ||
  fail "the made target: $(head -c 500 "$RESP")"
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$DOC" "${JSONH[@]}" "${NONE[@]}"
problem 412 exists
as "$CAROL" GET /admin/targets/adm-a
tagged 200
[[ $TAG == "$T1" ]] || fail "GET's tag $TAG isn't the create's $T1"
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$DOC" "${JSONH[@]}" -H "If-Match: $T1"
tagged 200
[[ $TAG == "$T1" ]] || fail "a write that changed nothing moved the tag from $T1 to $TAG"
DOC2=$(jq -c '.tags = ["edited"]' <<<"$DOC")
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$DOC2" "${JSONH[@]}" -H "If-Match: $T1"
tagged 200
T2=$TAG
[[ $T2 != "$T1" ]] || fail "an edit kept the tag $T1"
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$DOC" "${JSONH[@]}" -H "If-Match: $T1"
problem 412 stale
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$DOC" "${JSONH[@]}" -H "If-Match: W/$T2"
problem 412 stale
as "$CAROL" PUT /admin/targets/adm-a --data-binary "$(jq -c '.name = "adm-b"' <<<"$DOC")" "${JSONH[@]}" -H "If-Match: $T2"
problem 400 invalid_request /name
as "$CAROL" GET '/admin/targets?q=ADM'
[[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS"
jqr '[.items[].settings.name] == ["adm-a"] and .items[0].etag == $t' "the list's item and its tag" --arg t "$T2"
# A target the CLI made is the admin's to edit too, and the CLI sees the edit.
as "$CAROL" GET /admin/targets/dev-ssh
tagged 200
jqr '.source == "cli"' "dev-ssh from the CLI"
as "$CAROL" PUT /admin/targets/dev-ssh --data-binary "$(jq -c '.settings | .tags = ["edited"]' "$RESP")" "${JSONH[@]}" \
  -H "If-Match: $TAG"
tagged 200
jqr '.source == "api"' "dev-ssh written by the API"
tcli list target list --json
want_rc list 0
jq -e '.targets[] | select(.name == "dev-ssh") | .tags == ["edited"] and .source == "api"' "$W/list.out" >/dev/null ||
  fail "salsa target list doesn't show the API's edit of dev-ssh: $(head -c 600 "$W/list.out")"
echo "ok: an admin's edits by tag: 201, 200, 428, 412 exists and stale, a weak tag, a rename refused, a CLI target"

# 3. Secrets, through the keys process.
V1=$(value)
V2=$(value)
SEC=/admin/secrets/adm-a-password
as "$CAROL" PUT "$SEC" --data-binary "$(jq -cn --arg v "$V1" '{value: $v, targets: ["adm-a"]}')" "${JSONH[@]}" "${NONE[@]}"
tagged 201
S1=$TAG
jqr '(keys | sort) == ["etag", "name", "targets", "updated_at"] and .name == "adm-a-password" and .targets == ["adm-a"]
  and (.updated_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\\.[0-9]{3}Z$"))' "the secret written"
F=$STATE/keys/vault/adm-a-password.json
[[ -f $F && $(stat -c %a "$F") == 600 ]] || fail "$F is missing or not mode 0600: $(stat -c %a "$F" 2>&1)"
jq -e --arg v "$V1" '.targets == ["adm-a"] and .value == $v' "$F" >/dev/null || fail "$F doesn't hold the value and target written"
as "$CAROL" GET '/admin/secrets?target=adm-a'
jqr '[.items[].name] == ["adm-a-password"] and .items[0].etag == $t' "the secrets bound to adm-a" --arg t "$S1"
as "$CAROL" GET '/admin/secrets?target=dev-ssh'
jqr '.items == []' "the secrets bound to dev-ssh"
as "$CAROL" PUT "$SEC" --data-binary '{"targets": ["adm-a", "dev-ssh"]}' "${JSONH[@]}" -H "If-Match: $S1"
problem 400 invalid_request /value
jq -e '.targets == ["adm-a"]' "$F" >/dev/null || fail "a rebinding without the value changed $F"
as "$CAROL" PUT "$SEC" --data-binary "$(jq -cn --arg v "$V2" '{value: $v, targets: ["dev-ssh", "adm-a"]}')" "${JSONH[@]}" \
  -H "If-Match: $S1"
tagged 200
S2=$TAG
jqr '.targets == ["adm-a", "dev-ssh"]' "the secret replaced, its targets sorted"
jq -e --arg v "$V2" '.value == $v and (.targets | sort) == ["adm-a", "dev-ssh"]' "$F" >/dev/null ||
  fail "$F doesn't hold the replacement"
as "$CAROL" DELETE "$SEC" -H "If-Match: $S1"
problem 412 stale
as "$CAROL" DELETE "$SEC" -H "If-Match: $S2"
[[ $HTTP_STATUS == 204 ]] || fail "$LAST answered $HTTP_STATUS, want 204"
[[ ! -e $F ]] || fail "$F is still there after its delete"
as "$CAROL" DELETE /admin/targets/adm-a
problem 428 precondition_required
as "$CAROL" DELETE /admin/targets/adm-a -H "If-Match: $T2"
[[ $HTTP_STATUS == 204 ]] || fail "$LAST answered $HTTP_STATUS, want 204"
as "$CAROL" GET /admin/targets/adm-a
problem 404 not_found
echo "ok: secrets written, listed, rebound only with their value, replaced and deleted by tag"

# The audit log, as carol; and no value anywhere but the vault's file while it was there.
tcli audit audit list --json --limit 0
want_rc audit 0
jq -e --arg a "$CAROL_ID" '[.entries[] | select(.actor == $a) | "\(.action) \(.subject)"] as $e
  | any($e[]; . == "target.added adm-a") and any($e[]; . == "target.added dev-ssh")
  and any($e[]; . == "target.removed adm-a") and any($e[]; . == "secret.removed adm-a-password")
  and ([$e[] | select(. == "secret.set adm-a-password")] | length) == 2' "$W/audit.out" >/dev/null ||
  fail "the audit log doesn't name carol ($CAROL_ID) for each write: $(jq -c --arg a "$CAROL_ID" '[.entries[] | select(.actor == $a)]' "$W/audit.out" | head -c 800)"
if grep -rlF -f "$VALUES" "$ANSWERS" "$W/audit.out" "$STATE/stdout" "$STATE/stderr" "$STATE"/salsa.db* 2>/dev/null; then
  fail "a secret's value is in the files above"
fi
echo "ok: every write is audited as carol, and no value is in an answer, a log, the audit log or salsa.db"

# 4. --dev: the browser is an admin; a config target is read-only; a sandbox target is the agent's.
salsa_stop
STATE=$W/dev
write_config "$W/dev.toml" "$SSHD_HOSTKEY"
printf '\n[sandboxes]\ndomains = ["*.sbx.invalid"]\n' >>"$W/dev.toml"
dev_start "$W/dev.toml"
BASE=$SALSA_URL
URL=$SALSA_URL
req GET /api/v1/me
jqr '.admin == true and .kind == "dev"' "me as --dev's browser"
req GET /api/v1/admin/targets/dev-ssh "${SO[@]}"
tagged 200
jqr '.source == "config"' "dev-ssh from the config file"
DEVDOC=$(jq -c '.settings | .tags = ["edited"]' "$RESP")
req PUT /api/v1/admin/targets/dev-ssh "${SO[@]}" --data-binary "$DEVDOC" "${JSONH[@]}" -H "If-Match: $TAG"
problem 403 forbidden
req DELETE /api/v1/admin/targets/dev-ssh "${SO[@]}" -H "If-Match: $TAG"
problem 403 forbidden
dcall sbx "$SALSA_STATE/dev-agent.json" POST /targets --data-binary \
  '{"name": "sbx-adm", "kind": "vnc", "url": "wss://a.sbx.invalid/websockify"}' "${JSONH[@]}"
[[ $HTTP_STATUS == 201 ]] || fail "registering sbx-adm answered $HTTP_STATUS: $(head -c 300 "$W/sbx.body")"
req GET /api/v1/admin/targets "${SO[@]}"
jqr '[.items[].settings.name] == ["dev-ssh"]' "the admin's list, with an agent's sandbox target registered"
req GET /api/v1/admin/targets/sbx-adm "${SO[@]}"
problem 404 not_found
req PUT /api/v1/admin/targets/sbx-adm "${SO[@]}" --data-binary "$(ssh_doc sbx-adm)" "${JSONH[@]}" "${NONE[@]}"
problem 400 invalid_request
salsa_stop

# [admin] is login mode's.
printf '[admin]\nroles = ["admin"]\n' >"$W/dev-admin.toml"
rc=0
timeout 30 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/dev-admin" --config "$W/dev-admin.toml" \
  >"$W/dev-admin.out" 2>"$W/dev-admin.err" </dev/null || rc=$?
((rc != 0 && rc != 124)) || fail "salsa serve --dev with [admin] exited $rc, want a refusal"
grep -q '\[admin\] is for login mode' "$W/dev-admin.err" ||
  fail "salsa serve --dev's refusal of [admin] doesn't say it is login mode's: $(tail -c 400 "$W/dev-admin.err")"
echo "ok: --dev's browser is an admin; config targets are read-only, sandbox targets absent; [admin] refused"
