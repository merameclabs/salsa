#!/usr/bin/env bash
# Gate 19: `salsa client`, on a state directory with no server.
# - add: `added client NAME (mc-…)`; list as a table and as JSON, exactly; remove:
#   `removed client NAME (0 grants revoked)`.
# - Refused, exit 1 with `salsa client: …` and nothing written: a bad name, a redirect URI that is
#   neither https nor http on a loopback host, a fragment or userinfo, eleven of them, a bad display
#   name, an existing client, and removing an unknown one. No redirect URI at all is clap's usage
#   error (exit 2).
# - The audit log has client.added and client.removed, as `cli:UID`.
# - `salsa client --help` lists add, remove and list.
set -euo pipefail
source "$REPO_ROOT/checks/19-mcp-authorization-server/lib.sh"
trap cleanup19 EXIT

mkdir -p "$STATE"
CLI="cli:$(id -u)"

client_add app-a --redirect-uri https://app-a.example/cb --redirect-uri http://127.0.0.1/callback \
  --display-name "App A"
grep -qxE "added client app-a \\($MC\\)" "$W/client-add-app-a.out" ||
  fail "salsa client add printed '$(cat "$W/client-add-app-a.out")'"
A_ID=$MC
client_add app-b --redirect-uri https://app-b.example/cb
B_ID=$MC

tcli list client list --json
want_rc list 0
jq -e --arg a "$A_ID" --arg b "$B_ID" '(keys == ["clients"]) and (.clients | length == 2)
    and (.clients[0] | keys_unsorted == ["client_id", "id", "kind", "name", "redirect_uris", "grants", "created_at"])
    and .clients[0].client_id == "app-a" and .clients[0].id == $a and .clients[0].kind == "registered"
    and .clients[0].name == "App A" and .clients[0].redirect_uris == ["https://app-a.example/cb", "http://127.0.0.1/callback"]
    and .clients[0].grants == 0 and (.clients[0].created_at | test("^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}Z$"))
    and .clients[1].client_id == "app-b" and .clients[1].id == $b and .clients[1].name == "app-b"' \
  "$W/list.out" >/dev/null || fail "salsa client list --json: $(head -c 600 "$W/list.out")"
tcli table client list
want_rc table 0
head -n 1 "$W/table.out" | grep -qE '^CLIENT_ID +ID +KIND +NAME +GRANTS *$' ||
  fail "salsa client list's header is '$(head -n 1 "$W/table.out")'"
grep -qE "^app-a +$A_ID +registered +App A +0 *$" "$W/table.out" ||
  fail "salsa client list has no row for app-a: $(cat "$W/table.out")"
echo "ok: add and list"

refuse() { # NAME TEXT ARGS...
  local name=$1 text=$2
  shift 2
  tcli "$name" client "$@"
  want_rc "$name" 1
  grep -q '^salsa client: ' "$W/$name.err" || fail "$name: stderr isn't 'salsa client: …': $(cat "$W/$name.err")"
  grep -qiF -- "$text" "$W/$name.err" || fail "$name: stderr doesn't mention '$text': $(cat "$W/$name.err")"
}
refuse badname name add App_A --redirect-uri https://x.example/cb
# --redirect-uri is a required option: without one, clap's usage error (exit 2).
tcli noredirect client add app-c
want_rc noredirect 2
refuse http redirect add app-c --redirect-uri http://example.com/cb
refuse ftp redirect add app-c --redirect-uri ftp://example.com/cb
refuse fragment redirect add app-c --redirect-uri 'https://example.com/cb#f'
refuse userinfo redirect add app-c --redirect-uri https://u@example.com/cb
eleven=()
for i in $(seq 1 11); do eleven+=(--redirect-uri "https://x.example/cb$i"); done
refuse eleven redirect add app-c "${eleven[@]}"
refuse ctrl display add app-c --redirect-uri https://x.example/cb --display-name "$(printf 'App\tC')"
refuse long display add app-c --redirect-uri https://x.example/cb --display-name "$(head -c 101 /dev/zero | tr '\0' a)"
refuse dup 'a client app-a exists; remove it first' add app-a --redirect-uri https://x.example/cb
tcli after client list --json
want_rc after 0
jq -e '[.clients[].client_id] == ["app-a", "app-b"]' "$W/after.out" >/dev/null ||
  fail "a refused add wrote something: $(head -c 400 "$W/after.out")"
echo "ok: each refusal, with nothing written"

tcli rm client remove app-b
want_rc rm 0
grep -qxF 'removed client app-b (0 grants revoked)' "$W/rm.out" || fail "salsa client remove printed '$(cat "$W/rm.out")'"
refuse rm2 'no client app-b' remove app-b
tcli after2 client list --json
want_rc after2 0
jq -e '[.clients[].client_id] == ["app-a"]' "$W/after2.out" >/dev/null || fail "after remove: $(head -c 400 "$W/after2.out")"
echo "ok: remove"

audit_has client.added "^$CLI\$" "^$A_ID\$" \
  '. == {"client_id": "app-a", "name": "App A", "redirect_uris": ["https://app-a.example/cb", "http://127.0.0.1/callback"]}'
audit_has client.removed "^$CLI\$" "^$B_ID\$" '. == {"client_id": "app-b", "grants": 0}'
echo "ok: the audit log"

"$SALSA_BIN" client --help >"$W/help.out" 2>&1 || fail "salsa client --help failed: $(cat "$W/help.out")"
for c in add remove list; do
  grep -qE "^ +$c( |$)" "$W/help.out" || fail "salsa client --help doesn't list $c: $(cat "$W/help.out")"
done
echo "ok: help"
