#!/usr/bin/env bash
# Gate 13: the token endpoint, with `salsa-dev agent token` and curl.
# - Dev mode:
#   - a token request answers exactly {access_token, token_type DPoP, expires_in 600}, with
#     Cache-Control: no-store; the token's claims are exactly aud (the edge), sub dev, jti, iat,
#     exp (iat + 600) and cnf.jkt (the proof key's); the log has `token issued` with its jti;
#   - 405 for GET, 413 over 8 KiB, 400 invalid_request (a parameter twice, no grant_type), 400
#     unsupported_grant_type;
#   - 401 invalid_client, each with its logged reason: no assertion, an unknown principal (dev
#     accepts only dev), another key, another aud, an expired or too-long exp, a client_id that
#     differs, a replayed jti;
#   - 400 invalid_dpop_proof, each with its logged reason: no proof, another htm, another htu, a
#     replayed proof.
# - Login mode: a principal's token has its id as sub; an unknown principal and dev are
#   invalid_client; a token request naming another authority than the public URL is 421.
# Far from the time limits on purpose (exp −120 s and +400 s): the boundaries are unit tests'.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap login_cleanup EXIT

client_refused() { # NAME REASON ARGS...: invalid_client, logged with REASON
  local name=$1 reason=$2
  shift 2
  mark
  tok "$name" "$AF" "$@"
  answered "$name" 401 invalid_client
  refused token client "$reason"
}
proof_refused() { # NAME REASON ARGS...: invalid_dpop_proof, logged with REASON
  local name=$1 reason=$2
  shift 2
  mark
  tok "$name" "$AF" "$@"
  answered "$name" 400 invalid_dpop_proof
  refused token dpop "$reason"
}
raw() { # NAME BODY [CURL ARGS...]: a raw POST to the token endpoint; HTTP_STATUS, $W/NAME.body
  local name=$1 body=$2
  shift 2
  LAST="POST /oauth/token ($name)"
  HTTP_STATUS=$(curl -sS -k -o "$W/$name.body" -D "$W/$name.hdr" -w '%{http_code}' \
    -H 'Content-Type: application/x-www-form-urlencoded' --data-binary "$body" "$@" "$URL/oauth/token") ||
    fail "curl $LAST failed"
}
oauth_error() { # NAME STATUS ERROR
  [[ $HTTP_STATUS == "$2" ]] || fail "$LAST answered $HTTP_STATUS, want $2: $(head -c 300 "$W/$1.body")"
  jq -e --arg e "$3" '(keys == ["error", "error_description"]) and .error == $e' "$W/$1.body" >/dev/null ||
    fail "$LAST: want the OAuth error $3, got $(head -c 300 "$W/$1.body")"
  grep -qi '^cache-control: no-store' "$W/$1.hdr" || fail "$LAST has no Cache-Control: no-store"
}

dev_mode
EDGE=$(edge_id)
[[ -n $EDGE ]] || fail "no 'tickets ready' log line with the edge id"

# A token: its answer, headers and claims.
tok ok "$AF"
answered ok 200
jq -e '(.body | keys == ["access_token", "expires_in", "token_type"]) and .body.token_type == "DPoP"
  and .body.expires_in == 600 and (.body.access_token | startswith("v4.public."))
  and .headers["cache-control"] == "no-store" and (.headers["content-type"] | startswith("application/json"))
  and (.jkt | test("^[A-Za-z0-9_-]{43}$"))' "$W/ok.out" >/dev/null || fail "the token answer: $(head -c 600 "$W/ok.out")"
token_claims "$(jq -r .body.access_token "$W/ok.out")" >"$W/claims.json"
jq -e --arg edge "$EDGE" --arg jkt "$(jq -r .jkt "$W/ok.out")" '(keys == ["aud", "cnf", "exp", "iat", "jti", "sub"])
  and .aud == $edge and .sub == "dev" and .cnf == {jkt: $jkt} and (.jti | test("^[A-Za-z0-9_-]{22}$"))
  and ((.exp | strptime("%Y-%m-%dT%H:%M:%SZ") | mktime) - (.iat | strptime("%Y-%m-%dT%H:%M:%SZ") | mktime) == 600)' \
  "$W/claims.json" >/dev/null || fail "the token's claims are $(cat "$W/claims.json")"
log_has 'token issued' 'principal="?dev"?( |$)' "$(jq -r .jti "$W/claims.json")" ||
  fail "no 'token issued' log line for dev with the token's jti"

# The request: GET, a body over 8 KiB, a parameter twice, no grant_type, another grant.
LAST="GET /oauth/token"
st=$(curl -sS -k -o /dev/null -w '%{http_code}' "$URL/oauth/token") || fail "curl $LAST failed"
[[ $st == 405 ]] || fail "$LAST answered $st, want 405"
raw big "grant_type=client_credentials&pad=$(head -c 8300 /dev/zero | tr '\0' a)"
oauth_error big 413 invalid_request
raw twice 'grant_type=client_credentials&grant_type=client_credentials'
oauth_error twice 400 invalid_request
raw nogrant 'client_assertion_type=urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer'
oauth_error nogrant 400 invalid_request
tok grant "$AF" --grant-type password
answered grant 400 unsupported_grant_type

# Client authentication: 401 invalid_client, each with its reason.
tcli k-other principal keygen "$W/other.pem"
want_rc k-other 0
client_refused c-none missing --assertion none
client_refused c-who client --principal ci
client_refused c-key signature --key "$W/other.pem"
client_refused c-aud audience --aud https://example.test/oauth/token
client_refused c-past expired --exp-in -120
client_refused c-long claims --exp-in 400
client_refused c-cid claims --client-id other
tok c-first "$AF" --assertion-jti gate-assertion-jti-1
answered c-first 200
client_refused c-again replayed --assertion-jti gate-assertion-jti-1

# The proof: 400 invalid_dpop_proof, each with its reason.
proof_refused p-none missing --proof none
proof_refused p-htm htm --htm GET
proof_refused p-htu htu --htu https://example.test/oauth/token
tok p-first "$AF" --proof-jti gate-proof-jti-1
answered p-first 200
proof_refused p-again replayed --proof-jti gate-proof-jti-1
salsa_stop || fail "dev mode didn't stop cleanly"

# Login mode: the principal's id as sub; unknown principals and dev are invalid_client; another
# authority is 421 before anything else.
login_mode
principal ci ops
AF=$W/ci.json
tok l-ok "$AF"
answered l-ok 200
token_claims "$(jq -r .body.access_token "$W/l-ok.out")" >"$W/l-claims.json"
jq -e --arg sp "$SP" --arg edge "$(edge_id)" '.sub == $sp and .aud == $edge' "$W/l-claims.json" >/dev/null ||
  fail "login mode's token claims are $(cat "$W/l-claims.json")"
log_has 'token issued' 'principal="?ci"?( |$)' || fail "no 'token issued' log line for ci"
client_refused l-who client --principal nobody
client_refused l-dev client --principal dev
tok l-host "$AF" --url "$SALSA_URL"
answered l-host 421
echo ok
