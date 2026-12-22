#!/usr/bin/env bash
# Gate 55: preferences kept by the server, black-box, with curl as a browser sends its requests,
# and `salsa-dev agent headers` for DPoP.
# - Login mode: alice and bob each read the defaults (updated_at null, the defaults' tag, ETag equal
#   to etag, no-store). A query is 400. A PUT needs a precondition (428), If-None-Match: * is 412
#   exists, an old tag 412 stale, a body over 4,096 bytes 413, a bad chord 400 naming its pointer, and
#   a PUT through the session needs Sec-Fetch-Site: same-origin. Alice's write is hers alone: bob's and
#   a service principal's are apart. A new sign-in, and the server restarted, read the same. Equal
#   preferences give equal tags.
# - --dev: prefs.py's corpus, judged alike by the document's Preferences and by the server, and
#   @salsa/api's PreferencesSchema is the document's.
# shellcheck disable=SC2034  # CA, BASE and URL are read by the sourced helpers (gates 10 and 13)
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
trap login_cleanup EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
DEFAULTS='{"escape_chord":"Ctrl+Alt+Shift+Enter","keyboard_layout":"auto","cmd_as_ctrl":"auto","muted":false,"screen_reader":false,"recent_targets":true,"notify":["confirm","reply","request","failed","ended"],"palette_key":true,"input_takes_over":true}'
A='{"escape_chord":"Ctrl+Alt+Shift+KeyK","keyboard_layout":"de","cmd_as_ctrl":"off","muted":true,"screen_reader":true,"recent_targets":false,"notify":["confirm","ended"],"palette_key":false,"input_takes_over":false}'
B='{"escape_chord":"Ctrl+Alt+Shift+F2","keyboard_layout":"translated","cmd_as_ctrl":"on","muted":false,"screen_reader":false,"recent_targets":true,"notify":[],"palette_key":true,"input_takes_over":true}'
P=/me/preferences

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
  [[ $(header cache-control) == *no-store* ]] || fail "$LAST: Cache-Control '$(header cache-control)', want no-store"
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
as() { # JAR METHOD PATH [CURL ARGS...]: a same-origin request with JAR's session
  local jar=$1 m=$2 p=$3
  shift 3
  req "$m" "/api/v1$p" -b "$jar" "${SO[@]}" "$@"
}
put() { # JAR BODY [CURL ARGS...]: a PUT of the preferences through JAR's session
  local jar=$1 body=$2
  shift 2
  as "$jar" PUT "$P" --data-binary "$body" "${JSONH[@]}" "$@"
}
is_prefs() { # JSON WHAT: the last body's preferences are JSON
  jqr '.preferences == $want' "$2" --argjson want "$1"
}

# 1. Login mode: alice (ops) and bob (lab).
sshd_start
PORT=$(held_port)
PUBLIC=https://localhost:$PORT
idp_start
login_config "$W/salsa.toml"
add_target dev-ssh ops
tcli grant-alice user grant alice@example.test ops
want_rc grant-alice 0
tcli grant-bob user grant bob@example.test lab
want_rc grant-bob 0
login_start "$W/salsa.toml"
URL=$PUBLIC
CA=$STATE/tls/cert.pem
ALICE=$W/alice.jar
BOB=$W/bob.jar
sign_in "$ALICE" alice@example.test
sign_in "$BOB" bob@example.test

as "$ALICE" GET "$P"
tagged 200
is_prefs "$DEFAULTS" "alice's preferences before any write"
jqr '.updated_at == null and (keys | sort) == ["etag", "preferences", "updated_at"]' "a new principal's representation"
DEFAULT_TAG=$TAG
as "$BOB" GET "$P"
tagged 200
[[ $TAG == "$DEFAULT_TAG" ]] || fail "bob's defaults have the tag $TAG, alice's $DEFAULT_TAG: equal preferences give equal tags"
as "$ALICE" GET "$P?x=1"
problem 400 invalid_request x
echo "ok: the defaults, with their tag, until a write; a query is 400"

# 2. Preconditions, limits and rules.
put "$ALICE" "$A"
problem 428 precondition_required
put "$ALICE" "$A" -H 'If-None-Match: *'
problem 412 exists
# A write needs a same-origin page: none (a typed URL) is for a GET alone, and a missing header is
# cross-site.
for site in "" none same-site cross-site; do
  site_h=()
  [[ -z $site ]] || site_h=(-H "Sec-Fetch-Site: $site")
  req PUT "/api/v1$P" -b "$ALICE" "${site_h[@]}" --data-binary "$A" "${JSONH[@]}" -H "If-Match: $DEFAULT_TAG"
  problem 403 forbidden
done
put "$ALICE" "$(jq -cn --arg c "$(printf 'a%.0s' {1..5000})" '{escape_chord: $c}')" -H "If-Match: $DEFAULT_TAG"
problem 413 invalid_request
put "$ALICE" "$(jq -c '.escape_chord = "Ctrl+KeyK"' <<<"$DEFAULTS")" -H "If-Match: $DEFAULT_TAG"
problem 400 invalid_request /escape_chord
put "$ALICE" "$(jq -c 'del(.muted)' <<<"$DEFAULTS")" -H "If-Match: $DEFAULT_TAG"
problem 400 invalid_request /muted
put "$ALICE" "$(jq -c '.keyboard_layout = "xx"' <<<"$DEFAULTS")" -H "If-Match: $DEFAULT_TAG"
problem 400 invalid_request /keyboard_layout
put "$ALICE" "$A" -H "If-Match: W/$DEFAULT_TAG"
problem 412 stale
as "$ALICE" GET "$P"
is_prefs "$DEFAULTS" "alice's preferences after refused writes"
echo "ok: 428, 412 exists, a write from no same-origin page 403, 413, 400 at its pointer, a weak tag 412"

# 3. Alice's write, by her tag; an old tag after it; If-Match: *.
put "$ALICE" "$A" -H "If-Match: $DEFAULT_TAG"
tagged 200
is_prefs "$A" "alice's write"
jqr '.updated_at | type == "string" and test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}(\\.[0-9]+)?Z$")' "updated_at after a write"
A_TAG=$TAG
[[ $A_TAG != "$DEFAULT_TAG" ]] || fail "alice's preferences kept the defaults' tag after a change"
put "$ALICE" "$B" -H "If-Match: $DEFAULT_TAG"
problem 412 stale
as "$ALICE" GET "$P"
tagged 200
is_prefs "$A" "alice's preferences after a stale write"
[[ $TAG == "$A_TAG" ]] || fail "the GET's tag $TAG isn't the write's $A_TAG"
put "$ALICE" "$A" -H 'If-Match: *'
tagged 200
[[ $TAG == "$A_TAG" ]] || fail "writing the same preferences changed the tag: $TAG, was $A_TAG"
as "$BOB" GET "$P"
tagged 200
is_prefs "$DEFAULTS" "bob's preferences after alice's write"
jqr '.updated_at == null' "bob's updated_at after alice's write"
echo "ok: a write by its tag, an old tag 412 stale, If-Match: *, equal preferences equal tags, bob apart"

# 4. A service principal's own.
principal prefs-bot ops
dcall() { # NAME METHOD [CURL ARGS...]: a DPoP request on the preferences; the answer in $W/NAME.body
  local name=$1 m=$2
  shift 2
  hdrs "h-$name" "$W/prefs-bot.json" "$m" "$URL/api/v1$P"
  call "$name" "$m" "$URL/api/v1$P" "$H" "$@"
}
dcall bot-get GET
[[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 300 "$W/bot-get.body")"
jq -e --argjson d "$DEFAULTS" '.preferences == $d' "$W/bot-get.body" >/dev/null ||
  fail "the service principal's defaults: $(head -c 300 "$W/bot-get.body")"
BOT_TAG=$(jq -r .etag "$W/bot-get.body")
dcall bot-put PUT --data-binary "$B" "${JSONH[@]}" -H "If-Match: $BOT_TAG"
[[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 300 "$W/bot-put.body")"
jq -e --argjson b "$B" '.preferences == $b' "$W/bot-put.body" >/dev/null ||
  fail "the service principal's write: $(head -c 300 "$W/bot-put.body")"
as "$ALICE" GET "$P"
is_prefs "$A" "alice's preferences after the service principal's write"
echo "ok: a service principal's preferences are its own"

# 5. A new sign-in, then the server restarted, read the same.
sign_in "$W/alice2.jar" alice@example.test
as "$W/alice2.jar" GET "$P"
tagged 200
is_prefs "$A" "alice's preferences after a new sign-in"
salsa_stop || fail "salsa serve didn't stop cleanly"
login_start "$W/salsa.toml"
sign_in "$W/alice3.jar" alice@example.test
as "$W/alice3.jar" GET "$P"
tagged 200
is_prefs "$A" "alice's preferences after a restart"
[[ $TAG == "$A_TAG" ]] || fail "alice's tag after a restart is $TAG, was $A_TAG"
echo "ok: a new sign-in and a restarted server read the same preferences"
salsa_stop || fail "salsa serve didn't stop cleanly"

# 6. --dev: the corpus, and the published constant.
dev_mode
python3 -I "$GATE_DIR/prefs.py" "$URL" "$CA"
