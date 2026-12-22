#!/usr/bin/env bash
# shellcheck disable=SC2034  # EDGE, TARGET_HOME and the like are read by the sourced helpers
# Gate 52: embed tickets and the origin rule, black-box.
# Each SWP run is `salsa-dev ticket connect` with an Origin header, as a browser on that origin
# sends it; HOST is the one origin [embed] lists, OTHER one it doesn't.
# - --dev: the dev principal's embed ticket for dev-ssh (its claims: sub dev, act open, embed.user,
#   cnf the key's) opens from HOST over WSS and WebTransport, once (replayed: refused), and only with
#   its key (proof). It is refused from Salsa's own origin and with no Origin (embed_origin), and
#   OTHER's upgrades are refused (403). A resume ticket for the same user resumes the slot; for
#   another user it is not_found. A launch ticket, the page's, is refused from HOST (embed_origin),
#   and the page's launch refuses HOST (403). The endpoint refuses a browser's Origin (forbidden), a
#   bad user (invalid_request) and an unknown target (not_found). session.opened names the user.
# - --dev without [embed]: the endpoint is not_found, and HOST's upgrade is refused.
# - Login mode: alice's cookie can't launch from HOST (403), and her own ticket is refused from HOST
#   (embed_origin), with her cookie sent as well. portal, a listed service principal, opens dev-ssh
#   from HOST with Sec-Fetch-Site cross-site, its ticket's sub its id; lab-ssh, which its role
#   doesn't grant, is not_found; other, an unlisted principal, gets not_found. No ticket is in the
#   logs or the state directory's files.
set -euo pipefail
source "$REPO_ROOT/checks/52-embeddable-viewer-the-client-library/lib.sh"
trap 'login_cleanup' EXIT
USER_A=alice@host.example
USER_B=bob@host.example

dev_embed

# The ticket, and what it claims.
etk e1 "$AF" "$K1" --user "$USER_A" --target dev-ssh
ejqf e1 '.status == 200 and (.body | keys == ["edge", "expires_at", "fallback_url", "ticket", "url", "webtransport"])
  and (.body.url | test("^wss://[^/]+/swp$")) and (.body.edge | test("^e-[0-9a-f]{24}$"))
  and (.body.webtransport == null or (.body.webtransport.certificate_hashes | length >= 1))'
eclaims >"$W/e1.claims"
jq -e --arg u "$USER_A" --slurpfile k "$W/e1.json" '(keys | sort) == ["act", "aud", "cnf", "embed", "exp", "iat", "jti", "sub", "target"]
  and .sub == "dev" and .act == "open" and .target == "dev-ssh" and .embed == {user: $u}
  and .cnf.jwk == $k[0].jwk' "$W/e1.claims" >/dev/null || fail "e1's claims: $(cat "$W/e1.claims")"
HASH=$(jq -r '.body.webtransport.certificate_hashes[0] // ""' "$W/e1.json")

# From HOST it opens dev-ssh once; the slot stays (the transport closes, not the session).
econnect open1 "$K1" "$HOST" --attach open:dev-ssh
ejqf open1 '.welcome == true and .attach[0].result == "opened" and .attach[0].role == "controller"'
S=$(jq -r '.attach[0].session_id' "$W/open1.json")
V=$(jq -r '.attach[0].viewer_id' "$W/open1.json")
econnect replay "$K1" "$HOST" --attach open:dev-ssh
erefused replay replayed

# While the slot waits: another user's resume ticket is not_found, and the same user's resumes it.
etk r2 "$AF" "$K1" --user "$USER_B" --resume "$S" --viewer "$V"
ejqf r2 '.status == 404 and .body.error.code == "not_found"'
etk r1 "$AF" "$K1" --user "$USER_A" --resume "$S" --viewer "$V"
ejqf r1 '.status == 200'
econnect resume1 "$K1" "$HOST" --attach "resume:$S:$V" --attach close
ejqf resume1 '.welcome == true and .attach[0].result == "resumed" and .attach[1].result == "closed"'

# Only with its own key.
etk e2 "$AF" "$K1" --user "$USER_A" --target dev-ssh
econnect otherkey "$K2" "$HOST" --attach open:dev-ssh
erefused otherkey proof

# Not from Salsa's own origin, nor with no Origin; OTHER can't upgrade; HOST can.
etk e3 "$AF" "$K1" --user "$USER_A" --target dev-ssh
econnect own "$K1" "$URL" --attach open:dev-ssh
erefused own embed_origin
etk e4 "$AF" "$K1" --user "$USER_A" --target dev-ssh
econnect noorigin "$K1" "" --attach open:dev-ssh
erefused noorigin embed_origin
got=$(upgrade "$OTHER")
[[ $got == 403 ]] || fail "a WebSocket upgrade from $OTHER answered $got, want 403"
got=$(upgrade "$HOST")
[[ $got == 101 ]] || fail "a WebSocket upgrade from $HOST answered $got, want 101"

# Over WebTransport too: HOST opens, OTHER's session request is rejected.
if [[ -n $HASH ]]; then
  etk w1 "$AF" "$K1" --user "$USER_A" --target dev-ssh
  econnect wt1 "$K1" "$HOST" --transport webtransport --cert-sha256 "$HASH" --attach open:dev-ssh --attach close
  ejqf wt1 '.transport == "webtransport" and .welcome == true and .attach[0].result == "opened"'
  etk w2 "$AF" "$K1" --user "$USER_A" --target dev-ssh
  econnect wt2 "$K1" "$OTHER" --transport webtransport --cert-sha256 "$HASH" --attach open:dev-ssh
  ejqf wt2 '.transport == "webtransport" and .welcome == false and .rejected == 403'
else
  fail "the embed ticket offered no WebTransport certificate: --dev serves QUIC"
fi

# The page's path is closed to HOST: its launch (the contract's launch_create) refuses HOST, and its
# ticket is refused from HOST.
req POST /api/v1/launches -H "Origin: $HOST" -H 'Content-Type: application/json' --data '{"target":"dev-ssh"}'
[[ $HTTP_STATUS == 403 ]] || fail "POST /api/v1/launches from $HOST answered $HTTP_STATUS, want 403"
jq -e '.code == "forbidden"' "$RESP" >/dev/null || fail "POST /api/v1/launches from $HOST: $(head -c 300 "$RESP")"
"$DEV" ticket launch --url "$URL" --insecure --target dev-ssh >"$W/launch.json" 2>"$W/launch.err" </dev/null ||
  fail "salsa-dev ticket launch failed: $(tail -c 300 "$W/launch.err")"
CODE=$(jq -r '.body.code // ""' "$W/launch.json")
[[ -n $CODE ]] || fail "the page's launch answered $(head -c 300 "$W/launch.json")"
"$DEV" ticket redeem --url "$URL" --insecure --code "$CODE" --key "$K1" >"$W/redeem.json" 2>"$W/redeem.err" </dev/null ||
  fail "salsa-dev ticket redeem failed: $(tail -c 300 "$W/redeem.err")"
TICKET=$(jq -r '.body.ticket // ""' "$W/redeem.json")
EDGE=$(jq -r '.body.edge // ""' "$W/redeem.json")
[[ -n $TICKET ]] || fail "redeeming the page's code answered $(head -c 300 "$W/redeem.json")"
seen "$TICKET"
econnect pageticket "$K1" "$HOST" --attach open:dev-ssh
erefused pageticket embed_origin

# The endpoint is for backends: a browser's Origin is forbidden; a bad user and an unknown target.
etk browser "$AF" "$K1" --user "$USER_A" --target dev-ssh --header "Origin: $HOST"
ejqf browser '.status == 403 and .body.error.code == "forbidden"'
etk nouser "$AF" "$K1" --user "" --target dev-ssh
ejqf nouser '.status == 400 and .body.error.code == "invalid_request"'
etk longuser "$AF" "$K1" --user "$(printf 'u%.0s' {1..129})" --target dev-ssh
ejqf longuser '.status == 400 and .body.error.code == "invalid_request"'
etk ctluser "$AF" "$K1" --user "$(printf 'a\tb')" --target dev-ssh
ejqf ctluser '.status == 400 and .body.error.code == "invalid_request"'
etk nosuch "$AF" "$K1" --user "$USER_A" --target no-such-target
ejqf nosuch '.status == 404 and .body.error.code == "not_found"'

# The audit names the embedder's user on the session it opened.
tcli audit audit list --json --limit 0
want_rc audit 0
jq -e --arg s "$S" --arg u "$USER_A" 'any(.entries[]; .action == "session.opened" and .subject == $s
  and .actor == "dev" and .detail.user == $u and .detail.kind == "terminal" and .detail.target == "dev-ssh")' \
  "$W/audit.out" >/dev/null || fail "no session.opened for $S by dev naming $USER_A: $(head -c 600 "$W/audit.out")"
salsa_stop || fail "the dev server didn't stop cleanly"

# Without [embed], nothing embeds.
dev_embed no-embed
etk none "$AF" "$K1" --user "$USER_A" --target dev-ssh
ejqf none '.status == 404 and .body.error.code == "not_found"'
got=$(upgrade "$HOST")
[[ $got == 403 ]] || fail "without [embed], a WebSocket upgrade from $HOST answered $got, want 403"
salsa_stop || fail "the dev server without [embed] didn't stop cleanly"

# Login mode.
login_embed
sign_in "$W/alice.jar" alice@example.test
ALICE="Cookie: __Host-salsa_session=$(cookie "$W/alice.jar" __Host-salsa_session)"
req POST /api/v1/launches -b "$W/alice.jar" -H "Origin: $HOST" -H 'Sec-Fetch-Site: cross-site' \
  -H 'Content-Type: application/json' --data '{"target":"dev-ssh"}'
[[ $HTTP_STATUS == 403 ]] || fail "alice's launch from $HOST answered $HTTP_STATUS, want 403"
jq -e '.code == "forbidden"' "$RESP" >/dev/null || fail "alice's launch from $HOST: $(head -c 300 "$RESP")"
"$DEV" ticket launch --url "$PUBLIC" --insecure --header "$ALICE" --target dev-ssh >"$W/alice-launch.json" \
  2>"$W/alice-launch.err" </dev/null || fail "alice's launch failed: $(tail -c 300 "$W/alice-launch.err")"
CODE=$(jq -r '.body.code // ""' "$W/alice-launch.json")
[[ -n $CODE ]] || fail "alice's launch answered $(head -c 300 "$W/alice-launch.json")"
"$DEV" ticket redeem --url "$PUBLIC" --insecure --code "$CODE" --key "$K1" >"$W/alice-redeem.json" \
  2>"$W/alice-redeem.err" </dev/null || fail "alice's redeem failed: $(tail -c 300 "$W/alice-redeem.err")"
TICKET=$(jq -r '.body.ticket // ""' "$W/alice-redeem.json")
EDGE=$(jq -r '.body.edge // ""' "$W/alice-redeem.json")
[[ -n $TICKET ]] || fail "alice's redeem answered $(head -c 300 "$W/alice-redeem.json")"
seen "$TICKET"
econnect alice-host "$K1" "$HOST" --header "$ALICE" --header 'Sec-Fetch-Site: cross-site' --attach open:dev-ssh
erefused alice-host embed_origin

principal portal ops
PORTAL=$SP
etk p1 "$W/portal.json" "$K1" --user "$USER_A" --target dev-ssh
ejqf p1 '.status == 200'
eclaims >"$W/p1.claims"
jq -e --arg sp "$PORTAL" --arg u "$USER_A" '.sub == $sp and .act == "open" and .embed == {user: $u}' "$W/p1.claims" \
  >/dev/null || fail "portal's ticket claims: $(cat "$W/p1.claims")"
econnect p1c "$K1" "$HOST" --header 'Sec-Fetch-Site: cross-site' --attach open:dev-ssh --attach close
ejqf p1c '.welcome == true and .attach[0].result == "opened"'
etk p2 "$W/portal.json" "$K1" --user "$USER_A" --target lab-ssh
ejqf p2 '.status == 404 and .body.error.code == "not_found"'
principal other ops
etk o1 "$W/other.json" "$K1" --user "$USER_A" --target dev-ssh
ejqf o1 '.status == 404 and .body.error.code == "not_found"'
tcli audit-login audit list --json --limit 0
want_rc audit-login 0
jq -e --arg sp "$PORTAL" --arg u "$USER_A" 'any(.entries[]; .action == "session.opened" and .actor == $sp
  and .detail.user == $u)' "$W/audit-login.out" >/dev/null || fail "no session.opened by portal naming $USER_A"
salsa_stop || fail "the login server didn't stop cleanly"
no_secrets "$W/dev" "$W/dev-no-embed" "$W/login"
echo "ok: embed tickets open only from the listed origin, with their key, once; the page's path and other origins are refused"
