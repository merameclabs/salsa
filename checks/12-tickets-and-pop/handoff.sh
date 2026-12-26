#!/usr/bin/env bash
# Gate 12: the hand-off, with curl and `salsa-dev ticket`. The launch is the contract's
# `launch_create` (`POST /api/v1/launches`): its refusals are the contract's problem details.
# - Dev mode:
#   - a launch answers a 43-character code that lives 30 s, and redeeming it with a public key
#     answers a ticket for this edge, bound to that key, with the claims for open, join and resume;
#   - a code is single use, even when its JWK is refused, and dies at 30 s;
#   - bad bodies are 400, a body over 4 KiB 413, a redeem's GET 405 (a GET of the launches is
#     the agent API's 401), unknown targets and sessions 404, and a foreign Origin 403.
# - Login mode: a launch needs a session (401) and Sec-Fetch-Site same-origin (403); redeeming
#   needs no cookie; the ticket's sub is the user, and its login the sign-in that launched it; a
#   user can't launch another's target or session (404).
# - At RUST_LOG=debug, no log line and no file in either state directory holds a code or a ticket.
set -euo pipefail
source "$REPO_ROOT/checks/12-tickets-and-pop/lib.sh"
trap login_cleanup EXIT
export RUST_LOG=debug

json() { # PATH BODY [CURL ARGS...]: a JSON POST
  local p=$1 b=$2
  shift 2
  req POST "$p" -H 'Content-Type: application/json' --data-binary "$b" "$@"
}
want() { # STATUS [CODE]: the last response's status, and its envelope's code
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 300 "$RESP")"
  if [[ -n ${2:-} ]]; then envelope "$2"; fi
}
want_problem() { # STATUS CODE: the last response's status, and its problem's code (a launch)
  [[ $HTTP_STATUS == "$1" ]] || fail "$LAST answered $HTTP_STATUS, want $1: $(head -c 300 "$RESP")"
  problem "$2"
}
answered() { # NAME STATUS [CODE]: a `salsa-dev ticket redeem` run's HTTP answer
  jqf "$1" ".status == $2" "$1 (want HTTP $2)"
  if [[ -n ${3:-} ]]; then jqf "$1" ".body.error.code == \"$3\"" "$1 (want $3)"; fi
}
launched() { # NAME STATUS [CODE]: a `salsa-dev ticket launch` run's HTTP answer, a problem's code
  jqf "$1" ".status == $2" "$1 (want HTTP $2)"
  if [[ -n ${3:-} ]]; then jqf "$1" ".body.code == \"$3\" and .body.status == $2" "$1 (want $3)"; fi
}
has_claims() { # KEYS_JSON JQ_CONDITION: the claims of $TICKET
  claims >"$W/claims.json"
  jq -e --argjson k "$1" "(keys == \$k) and $2" "$W/claims.json" >/dev/null ||
    fail "the ticket's claims are $(cat "$W/claims.json"), want keys $1 and $2"
}

dev_mode

# A code to redeem after it has expired: launched first, redeemed last, at least 31 s later.
launch old --target dev-ssh
[[ -n $CODE ]] || fail "the first launch answered $(head -c 300 "$W/old.json")"
OLD_CODE=$CODE
OLD_T0=$(mono_ms)

# The launch's answer: a code that lives 30 s, and no ticket, since no key came with it.
launch l1 --target dev-ssh
jqf l1 '.status == 200 and (.body | keys == ["code", "expires_at", "ticket"]) and .body.ticket == null and (.body.code | test("^[A-Za-z0-9_-]{43}$"))'
L1_CODE=$CODE
python3 -I -c '
import datetime, sys
e = datetime.datetime.strptime(sys.argv[1], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
d = (e - datetime.datetime.now(datetime.timezone.utc)).total_seconds()  # wall clock: expires_at is on it
sys.exit(0 if 25 <= d <= 31 else f"FAIL: the code expires {d:.0f} s from now, want 30")' \
  "$(jq -r .body.expires_at "$W/l1.json")"

# Redeeming it: a ticket for this edge, bound to the key sent. Kept for c1 below: the redeems
# that fail in between clear TICKET and EDGE.
redeem r1 "$K1"
R1_TICKET=$TICKET
R1_EDGE=$EDGE
# The body also offers WebTransport: the hash of the certificate QUIC serves.
jqf r1 '.status == 200 and (.body | keys == ["edge", "expires_at", "ticket", "webtransport"])
  and (.body.webtransport | keys == ["certificate_hashes"])
  and (.body.ticket | startswith("v4.public.")) and (.body.edge | test("^e-[0-9a-f]{24}$"))
  and (.jwk | keys == ["crv", "kty", "x", "y"]) and .jwk.kty == "EC" and .jwk.crv == "P-256"'
log_has 'tickets ready' "$EDGE" || fail "no 'tickets ready' log line with the edge id $EDGE"
has_claims '["act", "aud", "cnf", "exp", "iat", "jti", "sub", "target"]' "
  .aud == \"$EDGE\" and .sub == \"dev\" and .act == \"open\" and .target == \"dev-ssh\"
  and (.jti | test(\"^[A-Za-z0-9_-]{22}\$\"))
  and .cnf == {\"jwk\": $(jq -c .jwk "$W/r1.json")}
  and .exp == $(jq -c .body.expires_at "$W/r1.json")
  and ((.exp | strptime(\"%Y-%m-%dT%H:%M:%SZ\") | mktime) - (.iat | strptime(\"%Y-%m-%dT%H:%M:%SZ\") | mktime) == 60)"
jti=$(jq -r .jti "$W/claims.json")
log_has '\blaunch\b' 'act="?open"?( |$)' 'target="?dev-ssh"?( |$)' || fail "no 'launch' log line for dev-ssh"
log_has 'ticket issued' "$jti" || fail "no 'ticket issued' log line with the jti $jti"

# The code is single use, and an unknown one is no code.
redeem r1-again "$K1" "$L1_CODE"
answered r1-again 401 unauthenticated
redeem unknown "$K1" AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
answered unknown 401 unauthenticated

# Join and resume tickets name their session, and the resume's viewer. r1's ticket's connection
# opens a session and leaves; its slot lingers.
TICKET=$R1_TICKET
EDGE=$R1_EDGE
connect c1 "$K1" --attach open:dev-ssh
jqf c1 '.welcome == true and .attach[0].result == "opened"'
sid=$(jq -r '.attach[0].session_id' "$W/c1.json")
vid=$(jq -r '.attach[0].viewer_id' "$W/c1.json")
ticket_for j1 "$K2" --join "$sid"
has_claims '["act", "aud", "cnf", "exp", "iat", "jti", "sid", "sub"]' ".act == \"join\" and .sid == \"$sid\""
ticket_for v1 "$K1" --resume "$sid" --viewer "$vid"
has_claims '["act", "aud", "cnf", "exp", "iat", "jti", "sid", "sub", "vid"]' \
  ".act == \"resume\" and .sid == \"$sid\" and .vid == \"$vid\""

# Launch bodies.
long=$(printf 'a%.0s' {1..129})
for b in '{}' '[]' 'not json' '{"target":1}' '{"target":""}' "{\"target\":\"$long\"}" \
  '{"target":"dev-ssh","join":"s-1"}' '{"resume":"s-1"}' '{"viewer":"v-1"}' '{"target":"dev-ssh","x":1}'; do
  json /api/v1/launches "$b"
  want_problem 400 invalid_request
done
json /api/v1/launches "{\"target\":\"$(printf 'a%.0s' {1..5000})\"}"
want_problem 413 invalid_request
json /api/v1/launches '{"target":"nope"}'
want_problem 404 not_found
json /api/v1/launches '{"join":"s-000000000000000000000000"}'
want_problem 404 not_found
json /api/v1/launches '{"resume":"s-000000000000000000000000","viewer":"v-00000000000000000000000000000000"}'
want_problem 404 not_found

# Redeem bodies: refused before the code is looked at.
for b in '{}' '[]' 'not json' '{"code":"x"}' '{"jwk":{}}' '{"code":1,"jwk":{}}' '{"code":"x","jwk":"k"}' \
  '{"code":"x","jwk":{},"x":1}'; do
  json /api/ticket "$b"
  want 400 invalid_request
done
json /api/ticket "{\"code\":\"$(printf 'A%.0s' {1..5000})\",\"jwk\":{}}"
want 413 invalid_request

# A JWK that isn't a P-256 public key is 400, and its code is gone all the same.
good=$(jq -c .jwk "$W/r1.json")
for bad in "$(jq -c '. + {d: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}' <<<"$good")" \
  "$(jq -c '.kty = "RSA"' <<<"$good")" "$(jq -c '.crv = "P-384"' <<<"$good")" \
  "$(jq -c '.x = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"' <<<"$good")" "$(jq -c 'del(.y)' <<<"$good")"; do
  launch bad-jwk --target dev-ssh
  json /api/ticket "$(jq -cn --arg c "$CODE" --argjson j "$bad" '{code: $c, jwk: $j}')"
  want 400 invalid_request
  redeem bad-jwk-again "$K1"
  answered bad-jwk-again 401 unauthenticated
done

# Methods, and a foreign Origin in --dev.
req GET /api/ticket
[[ $HTTP_STATUS == 405 ]] || fail "GET /api/ticket answered $HTTP_STATUS, want 405"
req GET /api/v1/launches
want 401 unauthenticated
json /api/v1/launches '{"target":"dev-ssh"}' -H 'Origin: https://evil.example'
want_problem 403 forbidden
launch foreign --target dev-ssh
json /api/ticket "$(jq -cn --arg c "$CODE" --argjson j "$good" '{code: $c, jwk: $j}')" -H 'Origin: https://evil.example'
[[ $HTTP_STATUS == 403 ]] || fail "a redeem from a foreign Origin answered $HTTP_STATUS, want 403"

# The first code, now at least 31 s old, is dead.
left=$((OLD_T0 + 31000 - $(mono_ms)))
((left <= 0)) || sleep "$((left / 1000)).$(printf '%03d' $((left % 1000)))"
redeem old-late "$K1" "$OLD_CODE"
answered old-late 401 unauthenticated

grep -q 'DEBUG' "$LOG_FILE" || fail "the dev server's log has no DEBUG lines: RUST_LOG=debug didn't reach it"
salsa_stop || fail "the dev server didn't stop cleanly"

# Login mode.
login_mode
sign_in "$W/alice.jar" alice@example.test
sign_in "$W/bob.jar" bob@example.test
req GET /api/v1/me -b "$W/alice.jar" -H 'Sec-Fetch-Site: same-origin'
alice_id=$(jq -r .id "$RESP")
ALICE=(--header "Cookie: __Host-salsa_session=$(cookie "$W/alice.jar" __Host-salsa_session)")
BOB=(--header "Cookie: __Host-salsa_session=$(cookie "$W/bob.jar" __Host-salsa_session)")
ORIGIN=(--header "Origin: $PUBLIC")

# A launch needs a session, and Sec-Fetch-Site same-origin.
json /api/v1/launches '{"target":"dev-ssh"}' -H 'Sec-Fetch-Site: same-origin'
want_problem 401 unauthenticated
for v in cross-site same-site none; do
  json /api/v1/launches '{"target":"dev-ssh"}' -b "$W/alice.jar" -H "Sec-Fetch-Site: $v"
  want_problem 403 forbidden
done
json /api/v1/launches '{"target":"dev-ssh"}' -b "$W/alice.jar"
want_problem 403 forbidden

# Alice launches dev-ssh; redeeming needs no cookie; the ticket is hers.
TK_ARGS=("${ALICE[@]}")
launch la --target dev-ssh
launched la 200
TK_ARGS=()
redeem ra "$K1"
answered ra 200
# A person's ticket from the app also names the sign-in that launched it (`login`, `ls-` and 16 hex
# digits): its connection lasts as long as that.
has_claims '["act", "aud", "cnf", "exp", "iat", "jti", "login", "sub", "target"]' \
  ".sub == \"$alice_id\" and .aud == \"$EDGE\" and .act == \"open\" and (.login | test(\"^ls-[0-9a-f]{16}\$\"))"
TK_ARGS=("${ALICE[@]}")
launch lb --target dev-ssh
json /api/ticket "$(jq -cn --arg c "$CODE" --argjson j "$good" '{code: $c, jwk: $j}')" -H 'Sec-Fetch-Site: cross-site'
want 403 forbidden

# Alice can't launch lab-ssh, which isn't hers.
launch lab --target lab-ssh
launched lab 404 not_found

# Alice opens a session; bob can't launch a join or a resume of it, and alice can.
launch lc --target dev-ssh
TK_ARGS=()
redeem rc "$K1"
TK_ARGS=("${ORIGIN[@]}")
connect alice-open "$K1" --attach open:dev-ssh
jqf alice-open '.welcome == true and .attach[0].result == "opened"'
sid=$(jq -r '.attach[0].session_id' "$W/alice-open.json")
vid=$(jq -r '.attach[0].viewer_id' "$W/alice-open.json")
TK_ARGS=("${BOB[@]}")
launch bob-join --join "$sid"
launched bob-join 404 not_found
launch bob-resume --resume "$sid" --viewer "$vid"
launched bob-resume 404 not_found
TK_ARGS=("${ALICE[@]}")
launch alice-join --join "$sid"
launched alice-join 200
TK_ARGS=()

grep -q 'DEBUG' "$LOG_FILE" || fail "the login server's log has no DEBUG lines: RUST_LOG=debug didn't reach it"

# No code or ticket in either server's log or state directory.
no_secrets "$W/dev" "$W/login"
echo "ok: the hand-off in both modes; $(wc -l <"$SECRETS") codes and tickets kept out of the logs and the store"
