#!/usr/bin/env bash
# Gate 19: CIMD clients and the egress, black-box, in a private user, network and mount namespace:
# `lo` holds a public address, 11.0.0.1, where test CIMD hosts serve documents over HTTPS, and
# special-use addresses where listeners count connections; a bind-mounted /etc/hosts (with
# RESOLV_MULTI=on, which the supervisor passes to the dialer) decides what every name resolves to.
# The whole login stack (the IdP, the sshd, salsa serve) runs inside, with [oauth] ca_file trusting
# the test CA.
# - A CIMD client end to end: the consent answer (name, host, assurance), a loopback redirect's
#   warning, tokens whose act.sub is the URL, refresh tokens as grant_types say, MCP with them,
#   remembered consent, and the client in `salsa client list`.
# - The client ID rules at /oauth/authorize: each refused with 400, nothing fetched.
# - The document rules (invalid_document), and the answer's: content_type, status, a 302 never
#   followed, 5,120 bytes accepted and 5,121 refused, a 5 s timeout, an untrusted certificate.
# - The SSRF table: special-use, metadata, mixed answers and Salsa's own listener, by IP literal and
#   by name, each refused with its reason by the dialer and the edge, while the listeners on those
#   addresses see no connection; an unresolvable name and unreachable addresses.
# - The rate limit: 20 dials a minute to one host, the 21st rate_limited, and the host saw 20.
# - [oauth] cimd = false: a CIMD client_id is refused at /oauth/authorize.
set -euo pipefail
if [[ ${PHASE19_NETNS:-} != 1 ]]; then
  if [[ -z ${SALSA_UNSHARE:-} || ! -x $SALSA_UNSHARE ]]; then
    echo "FAIL: SALSA_UNSHARE ('${SALSA_UNSHARE:-}') isn't an executable unshare (the dev shell sets it)" >&2
    exit 1
  fi
  exec env PHASE19_NETNS=1 RESOLV_MULTI=on "$SALSA_UNSHARE" --map-current-user --net --mount --keep-caps bash "$0" "$@"
fi
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

# The namespace's addresses and names.
ip link set lo up
for a in 11.0.0.1 10.9.9.9 172.16.5.5 192.168.7.7 100.64.1.1 169.254.169.254 168.63.129.16 192.0.2.10 198.18.0.10; do
  ip addr add "$a/32" dev lo
done
for a in fd00::5 2001:db8::5; do ip -6 addr add "$a/128" dev lo; done
cat >"$W/hosts" <<'EOF'
127.0.0.1 localhost
::1 localhost
11.0.0.1 doc.test http.test good.test good2.test rate.test bad.test
10.9.9.9 internal.test
11.0.0.1 mixed.test
127.0.0.1 mixed.test
169.254.169.254 meta.test
EOF
printf 'nameserver 127.0.0.1\noptions timeout:1 attempts:1\n' >"$W/resolv.conf"
mount --bind "$W/hosts" /etc/hosts
mount --bind "$W/resolv.conf" /etc/resolv.conf
python3 -I -c 'import socket, sys
got = sorted({a[4][0] for a in socket.getaddrinfo("mixed.test", 443)})
sys.exit(0 if got == ["11.0.0.1", "127.0.0.1"] else f"mixed.test resolves to {got} (RESOLV_MULTI=on)")'

# The test CIMD hosts: one CA the server trusts, another it doesn't.
test_cert "$W/ca-good" doc.test http.test good.test good2.test rate.test
GOOD_CERT=$CERT_FILE
GOOD_KEY=$CERT_KEY
GOOD_CA=$CERT_CA
test_cert "$W/ca-bad" bad.test
BAD_CERT=$CERT_FILE
BAD_KEY=$CERT_KEY
DOCS=$W/docs
mkdir -p "$DOCS"
: >"$W/cimd.log"
: >"$W/bad.log"
start_bg() { # LOG ARGS...: a python3 -I script in the background, waiting for its "ready"
  local log=$1 i
  shift
  python3 -I "$@" >"$log.out" 2>"$log.err" &
  bg_add $!
  for ((i = 0; i < 500; i++)); do
    grep -q '^ready' "$log.out" 2>/dev/null && return 0
    sleep 0.01
  done
  fail "$* printed no ready: $(cat "$log.err")"
}
start_bg "$W/srv-good" "$C19/cimd_server.py" --addr 11.0.0.1 --port 8446 --cert "$GOOD_CERT" --key "$GOOD_KEY" \
  --dir "$DOCS" --log "$W/cimd.log"
start_bg "$W/srv-bad" "$C19/cimd_server.py" --addr 11.0.0.1 --port 8447 --cert "$BAD_CERT" --key "$BAD_KEY" \
  --dir "$DOCS" --log "$W/bad.log"

oauth_env "$(printf '[oauth]\nca_file = "%s"' "$GOOD_CA")"
SALSA_PORT=$PORT
LP=$(free_port)
closed_port CLOSED
LISTEN=(127.0.0.1 '[::1]' 10.9.9.9 172.16.5.5 192.168.7.7 100.64.1.1 169.254.169.254 168.63.129.16 192.0.2.10
  198.18.0.10 11.0.0.1 '[fd00::5]' '[2001:db8::5]')
start_bg "$W/listen" "$C19/listen.py" --out "$W/listen.json" "${LISTEN[@]/%/:$LP}"
cookie_of alice@example.test
ALICE=$COOKIE

doc() { # NAME JSON: a document in DOCS
  printf '%s' "$2" >"$DOCS/$1"
}
meta() { # NAME JSON: how the server answers for NAME
  printf '%s' "$2" >"$DOCS/$1.meta"
}
valid_doc() { # HOST NAME CLIENT_NAME [EXTRA MEMBERS]: a valid document for https://HOST:8446/NAME
  doc "$2" "{\"client_id\":\"https://$1:8446/$2\",\"client_name\":\"$3\",\"redirect_uris\":[\"https://app.$1/cb\",\"http://127.0.0.1/callback\"]${4:-}}"
}
probe() { # NAME CLIENT_ID [REDIRECT]: the authorization, then the consent API as alice, deciding nothing
  mark
  opj "$1" flow --cookie="$ALICE" --client-id "$2" --redirect-uri "${3:-https://app.example.test/cb}" --decision none --no-exchange
}
client_refused() { # NAME REASON: the consent API's invalid_client naming REASON, and its log line.
  # authorization_request_get answers it as the consent page's state refused (the old page's route
  # was a 400).
  jqe "$1" '.authorize.status == 303 and .request.status == 200 and .request.body.state == "refused"
    and .request.body.code == "invalid_client" and (.request.body.detail | contains("(" + $r + ")"))' --arg r "$2"
  local i
  for ((i = 0; i < 40; i++)); do
    since_has 'client refused' "reason=\"?$2(\"| |\$)" && return 0
    sleep 0.05
  done
  fail "$1: no 'client refused' line with reason $2 after the mark: $(tail -n 3 "$LOG_FILE")"
}
egress_refused() { # NAME REASON: the dialer's line too
  since_has 'egress refused' "reason=\"?$2(\"| |\$)" || fail "$1: no 'egress refused' line with reason $2: $(tail -n 3 "$LOG_FILE")"
}
consented() { # NAME: the consent API answered the consent state
  jqe "$1" '.authorize.status == 303 and .request.status == 200 and .request.body.state == "consent"'
}

# A CIMD client end to end.
G=https://good.test:8446/good.json
valid_doc good.test good.json "Good App" ',"grant_types":["authorization_code","refresh_token"],"response_types":["code"],"token_endpoint_auth_method":"none","logo_uri":"https://good.test:8446/logo.png"'
probe g-consent "$G" https://app.good.test/cb
jqe g-consent '.request.body == {"state": "consent", "client": {"client_id": $g, "kind": "cimd", "name": "Good App",
    "host": "good.test", "redirect_host": "app.good.test", "loopback": false}, "assurance": "cimd",
    "user": {"email": "alice@example.test"}, "targets": ["dev-ssh"], "scope": "mcp"}' --arg g "$G"
since_has 'egress dialed' 'host="?good\.test' 'port="?8446' || fail "no 'egress dialed' line for good.test"
grep -qxF 'GET /good.json' "$W/cimd.log" || fail "the CIMD host saw no GET /good.json: $(cat "$W/cimd.log")"
flow g1 "$ALICE" "$G" https://app.good.test/cb
jqe g1 '.decide.status == 200 and .token.status == 200 and (.token.body.refresh_token | type == "string")'
opj g1c claims "$TOKEN"
jqe g1c '.act == {"sub": $g} and .assurance == "cimd" and (.client | test("^mc-[0-9a-f]{24}$"))' --arg g "$G"
GOOD_TOKEN=$TOKEN
opj g1m mcp --token "$GOOD_TOKEN" server/discover
jqe g1m '.status == 200'
flow g2 "$ALICE" "$G" https://app.good.test/cb
jqe g2 '.request.body.state == "redirect" and (.params.code | length == 1) and .token.status == 200'
probe g-loop "$G" http://127.0.0.1:5555/callback
jqe g-loop '.request.body.state == "consent" and .request.body.assurance == "loopback"
  and .request.body.client.loopback == true and .request.body.client.redirect_host == "127.0.0.1:5555"'
probe g-notlisted "$G" https://evil.good.test/cb
jqe g-notlisted '.request.status == 200 and .request.body.state == "refused" and .request.body.code == "invalid_redirect_uri"'
G2=https://good2.test:8446/good2.json
valid_doc good2.test good2.json "Good Two"
flow g3 "$ALICE" "$G2" https://app.good2.test/cb
jqe g3 '.token.status == 200 and (.token.body | has("refresh_token") | not)'
tcli list client list --json
want_rc list 0
jq -e --arg g "$G" 'any(.clients[]; .client_id == $g and .kind == "cimd" and .name == "Good App"
    and .redirect_uris == [] and .grants == 1)' "$W/list.out" >/dev/null ||
  fail "salsa client list doesn't show the CIMD client: $(head -c 600 "$W/list.out")"
grep -q 'logo.png' "$W/cimd.log" && fail "a logo was fetched"
echo "ok: a CIMD client end to end"

# The client ID rules: 400 at /oauth/authorize, and nothing fetched.
before=$(wc -l <"$W/cimd.log")
long=https://doc.test:8446/$(head -c 500 /dev/zero | tr '\0' a).json
for u in http://doc.test:8446/c.json https://doc.test:8446 https://doc.test:8446/ 'https://doc.test:8446/c.json#f' \
  https://u:p@doc.test:8446/c.json 'https://doc.test:8446/c.json?x=1' https://doc.test:8446/a/../c.json \
  https://doc.test:8446/a/%2e%2e/c.json https://doc.test:8446/a/%2E/c.json https://DOC.test:8446/c.json \
  https://doc.test:443/c.json "$long"; do
  opj idrule authorize --client-id "$u" --redirect-uri https://app.doc.test/cb
  jq -e '.status == 400 and (.body | startswith("invalid authorization request: "))' "$W/idrule.json" >/dev/null ||
    fail "the client_id $u: $(head -c 300 "$W/idrule.json")"
done
[[ $(wc -l <"$W/cimd.log") == "$before" ]] || fail "a refused client_id was fetched: $(tail -n 3 "$W/cimd.log")"
echo "ok: the client ID rules"

# The document's rules.
D=https://doc.test:8446
doc mismatch.json "{\"client_id\":\"$D/other.json\",\"client_name\":\"X\",\"redirect_uris\":[\"https://app.doc.test/cb\"]}"
doc noname.json "{\"client_id\":\"$D/noname.json\",\"redirect_uris\":[\"https://app.doc.test/cb\"]}"
doc ctrlname.json "{\"client_id\":\"$D/ctrlname.json\",\"client_name\":\"Bad\\u0007Name\",\"redirect_uris\":[\"https://app.doc.test/cb\"]}"
doc noredirects.json "{\"client_id\":\"$D/noredirects.json\",\"client_name\":\"X\",\"redirect_uris\":[]}"
doc badredirect.json "{\"client_id\":\"$D/badredirect.json\",\"client_name\":\"X\",\"redirect_uris\":[\"http://example.com/cb\"]}"
doc secret.json "{\"client_id\":\"$D/secret.json\",\"client_name\":\"X\",\"redirect_uris\":[\"https://app.doc.test/cb\"],\"client_secret\":\"s\"}"
doc pkjwt.json "{\"client_id\":\"$D/pkjwt.json\",\"client_name\":\"X\",\"redirect_uris\":[\"https://app.doc.test/cb\"],\"token_endpoint_auth_method\":\"private_key_jwt\",\"jwks_uri\":\"https://doc.test:8446/jwks.json\"}"
doc nocode.json "{\"client_id\":\"$D/nocode.json\",\"client_name\":\"X\",\"redirect_uris\":[\"https://app.doc.test/cb\"],\"grant_types\":[\"client_credentials\"]}"
doc token.json "{\"client_id\":\"$D/token.json\",\"client_name\":\"X\",\"redirect_uris\":[\"https://app.doc.test/cb\"],\"response_types\":[\"token\"]}"
doc array.json '[]'
doc notjson.json 'this is not json'
for n in mismatch noname ctrlname noredirects badredirect secret pkjwt nocode token array notjson; do
  probe "d-$n" "$D/$n.json" https://app.doc.test/cb
  client_refused "d-$n" invalid_document
done
grep -q 'jwks.json' "$W/cimd.log" && fail "a jwks_uri was fetched"
echo "ok: the document rules"

# The answer's rules (another host, so neither reaches the rate limit).
H=https://http.test:8446
valid_doc http.test html.json X
meta html.json '{"headers": {"Content-Type": "text/html"}}'
valid_doc http.test gzip.json X
meta gzip.json '{"headers": {"Content-Encoding": "gzip"}}'
valid_doc http.test moved.json X
meta moved.json '{"status": 302, "headers": {"Location": "/landing.json"}}'
valid_doc http.test landing.json X
valid_doc http.test slow.json X
meta slow.json '{"delay_s": 8}'
padded() { # NAME BYTES: a valid document of exactly BYTES bytes
  python3 -I - "$DOCS/$1" "$H/$1" "$2" <<'PY'
import json, sys
path, url, size = sys.argv[1], sys.argv[2], int(sys.argv[3])
d = {"client_id": url, "client_name": "Padded", "redirect_uris": ["https://app.http.test/cb"], "pad": ""}
d["pad"] = "x" * (size - len(json.dumps(d, separators=(",", ":")).encode()))
data = json.dumps(d, separators=(",", ":")).encode()
assert len(data) == size, len(data)
open(path, "wb").write(data)
PY
}
padded exact.json 5120
padded big.json 5121
probe h-html "$H/html.json" https://app.http.test/cb
client_refused h-html content_type
probe h-gzip "$H/gzip.json" https://app.http.test/cb
client_refused h-gzip content_type
probe h-missing "$H/missing.json" https://app.http.test/cb
client_refused h-missing status
probe h-moved "$H/moved.json" https://app.http.test/cb
client_refused h-moved redirect
sleep 0.5
grep -qxF 'GET /moved.json' "$W/cimd.log" || fail "the CIMD host saw no GET /moved.json"
grep -q 'landing.json' "$W/cimd.log" && fail "the 302's Location was followed: $(grep landing "$W/cimd.log")"
probe h-exact "$H/exact.json" https://app.http.test/cb
consented h-exact
probe h-big "$H/big.json" https://app.http.test/cb
client_refused h-big too_large
t0=$(stamp)
probe h-slow "$H/slow.json" https://app.http.test/cb
ms=$(ms_since "$t0")
client_refused h-slow timeout
((ms >= 4500 && ms <= 7500)) || fail "the stalled document was refused after $ms ms, want about 5,000"
probe h-tls https://bad.test:8447/c.json https://app.bad.test/cb
client_refused h-tls tls
echo "ok: the answer's rules: content type, status, no redirect, 5,120 bytes, 5 s, the certificate"

# The SSRF table: refused by the dialer before any connection.
ssrf=(
  "https://127.0.0.1:$LP/c.json special_use"
  "https://localhost:$LP/c.json special_use"
  "https://[::1]:$LP/c.json special_use"
  "https://internal.test:$LP/c.json special_use"
  "https://mixed.test:$LP/c.json special_use"
  "https://10.9.9.9:$LP/c.json special_use"
  "https://172.16.5.5:$LP/c.json special_use"
  "https://192.168.7.7:$LP/c.json special_use"
  "https://100.64.1.1:$LP/c.json special_use"
  "https://192.0.2.10:$LP/c.json special_use"
  "https://198.18.0.10:$LP/c.json special_use"
  "https://0.0.0.0:$LP/c.json special_use"
  "https://224.0.0.1:$LP/c.json special_use"
  "https://[::ffff:7f00:1]:$LP/c.json special_use"
  "https://[64:ff9b::a09:909]:$LP/c.json special_use"
  "https://[fd00::5]:$LP/c.json special_use"
  "https://[2001:db8::5]:$LP/c.json special_use"
  "https://[fe80::1]:$LP/c.json special_use"
  "https://169.254.169.254:$LP/c.json metadata"
  "https://meta.test:$LP/c.json metadata"
  "https://168.63.129.16:$LP/c.json metadata"
  "https://127.0.0.1:$SALSA_PORT/c.json salsa"
)
n=0
for row in "${ssrf[@]}"; do
  read -r u reason <<<"$row"
  n=$((n + 1))
  probe "s-$n" "$u"
  client_refused "s-$n" "$reason"
  egress_refused "s-$n" "$reason"
done
probe s-nx https://nowhere.test/c.json
client_refused s-nx unresolvable
probe s-unreach "https://11.0.0.9:$LP/c.json"
client_refused s-unreach unreachable
probe s-closed "https://good.test:$CLOSED/c.json"
client_refused s-closed unreachable
sleep 0.5
jq -e 'all(.[]; . == 0)' "$W/listen.json" >/dev/null ||
  fail "a refused address got a connection: $(cat "$W/listen.json")"
echo "ok: the SSRF table ($n refusals), and no listener saw a connection"

# The rate limit: 20 dials a minute to one host.
valid_doc rate.test rate.json "Rate"
for i in $(seq 1 20); do
  probe "rl-$i" https://rate.test:8446/rate.json https://app.rate.test/cb
  consented "rl-$i"
done
probe rl-21 https://rate.test:8446/rate.json https://app.rate.test/cb
client_refused rl-21 rate_limited
egress_refused rl-21 rate_limited
[[ $(grep -cxF 'GET /rate.json' "$W/cimd.log") == 20 ]] ||
  fail "rate.test saw $(grep -cxF 'GET /rate.json' "$W/cimd.log") fetches, want 20"
echo "ok: the rate limit"

# [oauth] cimd = false.
oauth_restart "$(printf '[oauth]\ncimd = false\nca_file = "%s"' "$GOOD_CA")"
opj off authorize --client-id "$G" --redirect-uri https://app.good.test/cb
jqe off '.status == 400 and (.body | startswith("invalid authorization request: "))'
echo "ok: [oauth] cimd = false"
