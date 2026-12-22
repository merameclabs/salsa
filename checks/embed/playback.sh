#!/usr/bin/env bash
# A recording read from a host's page with a playback grant, black-box on `salsa serve --dev` whose
# [embed] lists one origin (HOST) and the dev principal. The principal records two agent sessions on
# dev-ssh, A and B, and asks for a grant for A (embed_playback, as an embedder's backend does).
# Then, as the page's browser would:
# - CORS only for the listed origin: its preflight of A's records and cast is 204 and allows GET with
#   Authorization; its reads with the grant are 200 and name it in Access-Control-Allow-Origin. Another
#   origin's preflight and reads are 403 with no CORS header, grant or not, and the listed origin
#   gets none on another route (recording_get, the list), nor a read without a grant.
# - The grant reads A alone: B's records and cast are 403 forbidden; an unknown grant is 401.
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
trap 'salsa_stop || true' EXIT
CE=$REPO_ROOT/checks/embed

sp() { # NAME OP ARGS...: the dev principal's call (sp.py); its answer in $W/NAME.json
  local name=$1
  shift
  python3 -I "$CE/sp.py" "$AF" "$@" >"$W/$name.json" 2>"$W/$name.err" ||
    fail "sp.py $* failed: $(tail -c 600 "$W/$name.err")"
  jq -e '.status == 200' "$W/$name.json" >/dev/null || fail "sp.py $*: $(head -c 600 "$W/$name.json")"
}
# GET or OPTIONS of PATH from ORIGIN, with Authorization AUTH if not empty: the status in STATUS,
# the headers in $W/h, the body in $W/b.
fetch() { # METHOD PATH ORIGIN AUTH
  local args=(-sS --cacert "$CA" -o "$W/b" -D "$W/h" -w '%{http_code}' -X "$1" -H "Origin: $3" -H 'Sec-Fetch-Site: cross-site')
  [[ $1 != OPTIONS ]] || args+=(-H 'Access-Control-Request-Method: GET' -H 'Access-Control-Request-Headers: authorization')
  [[ -z $4 ]] || args+=(-H "Authorization: $4")
  STATUS=$(curl "${args[@]}" "$URL/api/v1$2") || fail "curl $1 $2 failed"
}
acao() { tr -d '\r' <"$W/h" | sed -n 's/^access-control-allow-origin: //Ip' | head -1; }
want() { # STATUS ACAO WHAT: the last fetch answered STATUS, with Access-Control-Allow-Origin ACAO (or none)
  [[ $STATUS == "$1" ]] || fail "$3: answered $STATUS, want $1: $(head -c 300 "$W/b")"
  [[ $(acao) == "$2" ]] || fail "$3: Access-Control-Allow-Origin is '$(acao)', want '$2'"
}

dev_embed
sp a record dev-ssh
A=$(jq -r .body.recording "$W/a.json")
sp b record dev-ssh
B=$(jq -r .body.recording "$W/b.json")
[[ $A =~ ^s-[0-9a-f]{24}$ && $B =~ ^s-[0-9a-f]{24}$ && $A != "$B" ]] || fail "the recordings are '$A' and '$B'"
sp grant playback "$A"
GRANT="Playback $(jq -r .body.grant "$W/grant.json")"
jq -e --arg u "$URL/api/v1/recordings/$A" '.body.url == $u and .body.recording != null' "$W/grant.json" >/dev/null ||
  fail "the grant's answer: $(head -c 400 "$W/grant.json")"

# The listed origin: a preflight, then the grant's reads of A, with CORS.
for tail in records cast; do
  fetch OPTIONS "/recordings/$A/$tail" "$HOST" ""
  want 204 "$HOST" "the listed origin's preflight of $tail"
  tr -d '\r' <"$W/h" | grep -qi '^access-control-allow-headers: authorization$' ||
    fail "the preflight of $tail doesn't allow Authorization: $(cat "$W/h")"
  fetch GET "/recordings/$A/$tail" "$HOST" "$GRANT"
  want 200 "$HOST" "the listed origin's read of A's $tail with its grant"
done
grep -q 'PLAYED-OK' "$W/b" || fail "A's cast hasn't its job's output: $(head -c 400 "$W/b")"
# Another origin: no CORS, grant or not.
for origin in "$OTHER" https://evil.example null; do
  fetch OPTIONS "/recordings/$A/records" "$origin" ""
  want 403 "" "$origin's preflight"
  fetch GET "/recordings/$A/records" "$origin" "$GRANT"
  want 403 "" "$origin's read with the grant"
done
# The listed origin reaches nothing else: no other route, and no read without a grant.
for path in "/recordings/$A" /recordings /targets; do
  fetch GET "$path" "$HOST" "$GRANT"
  want 403 "" "the listed origin's GET $path"
done
fetch GET "/recordings/$A/records" "$HOST" ""
want 403 "$HOST" "the listed origin's read without a grant"

# A grant for A is refused for B, and an unknown grant for A.
for tail in records cast; do
  fetch GET "/recordings/$B/$tail" "$HOST" "$GRANT"
  want 403 "$HOST" "the grant for A, on B's $tail"
  jq -e '.code == "forbidden" and (.detail | test("another recording"))' "$W/b" >/dev/null ||
    fail "the grant for A on B's $tail: $(head -c 400 "$W/b")"
done
fetch GET "/recordings/$A/records" "$HOST" "Playback $(printf 'A%.0s' {1..43})"
want 401 "$HOST" "an unknown grant"
echo "ok: a playback grant reads its recording alone, with CORS for the listed origin and no other"
