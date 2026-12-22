#!/usr/bin/env bash
# Gate 12: the ticketed handshake, black-box with `salsa-dev ticket connect`. A refusal sends
# Error{ticket_refused} and closes with 4003, and the log says why.
# - A ticket opens dev-ssh once (`ticket accepted`, its jti); presented again, it is `replayed`.
# - No ticket (`missing`), garbage (`malformed`), one changed character (`signature`), and a
#   ticket from another server (`signature`: each edge signs with its own key, so another edge's
#   audience can't verify here).
# - No Proof: 4008 at the 5 s deadline, and the ticket is then `replayed`.
# - A Proof over another input, or by another key (`proof`).
# - A ticket used 61 s after it was issued (`expired`).
# - A ticket in /swp's query is ignored (`missing`), and the same ticket then works in Hello.
# - Login mode: /swp upgrades without a session cookie, and a ticketless Hello is refused.
set -euo pipefail
source "$REPO_ROOT/checks/12-tickets-and-pop/lib.sh"
OTHER_PID=""
stop_other() {
  [[ -n $OTHER_PID ]] || return 0
  kill -TERM "$OTHER_PID" 2>/dev/null || true
  wait "$OTHER_PID" 2>/dev/null || true
  OTHER_PID=""
}
trap 'stop_other; login_cleanup' EXIT

dev_mode

# The expiry case's ticket: issued first, used last, at least 61 s later.
ticket_for old "$K1" --target dev-ssh
OLD_TICKET=$TICKET
OLD_EDGE=$EDGE
OLD_T0=$(mono_ms)

# A ticket opens dev-ssh, once.
ticket_for t1 "$K1" --target dev-ssh
connect ok "$K1" --attach open:dev-ssh --attach close
jqf ok '.welcome == true and .error == null and .close == null and .elapsed_ms < 5000
  and ([.attach[].result] == ["opened", "closed"])'
jti=$(claims | jq -r .jti)
log_has 'ticket accepted' "$jti" || fail "no 'ticket accepted' log line with the jti $jti"
connect replay "$K1" --attach open:dev-ssh
refused replay replayed
jqf replay '.attach == []'

# No ticket, garbage, and one changed character.
TICKET=""
connect missing "$K1"
refused missing missing
for g in nonsense v4.public.AAAA v4.local.AAAA; do
  TICKET=$g
  connect "garbage-${g//./-}" "$K1"
  refused "garbage-${g//./-}" malformed
done
ticket_for t2 "$K1" --target dev-ssh
TICKET=$(python3 -I -c 'import sys
t = sys.argv[1]
i = len(t) // 2
print(t[:i] + ("B" if t[i] != "B" else "C") + t[i + 1:])' "$TICKET")
connect tampered "$K1"
refused tampered signature

# A ticket from another server, with its own state, edge id and key.
mkdir -p "$W/other"
# Created here, so the first poll can't run before the background shell has opened them: jq on a
# missing file exits 2, which set -e and pipefail turn into a silent exit of the whole check.
: >"$W/other/stdout"
: >"$W/other/stderr"
"$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$W/other" --web-root "$REPO_ROOT/web/dist" \
  --config "$W/dev.toml" >"$W/other/stdout" 2>"$W/other/stderr" &
OTHER_PID=$!
other=""
for ((i = 0; i < 1000; i++)); do # up to 10 s
  other=$(jq -rR 'fromjson? | select(.event? == "listening") | .url' "$W/other/stdout" 2>/dev/null | head -n 1)
  [[ -n $other ]] && break
  alive "$OTHER_PID" || fail "the second server exited: $(tail -n 20 "$W/other/stderr")"
  sleep 0.01
done
[[ -n $other ]] || fail "the second server printed no startup line within 10 s"
tk other-launch launch --url "$other" --target dev-ssh
tk other-redeem redeem --url "$other" --code "$(jq -r .body.code "$W/other-launch.json")" --key "$K1"
TICKET=$(jq -r .body.ticket "$W/other-redeem.json")
EDGE=$(jq -r .body.edge "$W/other-redeem.json")
[[ $TICKET == v4.public.* && $EDGE != "$OLD_EDGE" ]] || fail "the second server's ticket: $(cat "$W/other-redeem.json")"
seen "$TICKET"
connect other "$K1"
refused other signature
stop_other

# No Proof: closed at the first-frame deadline, and the ticket is spent.
ticket_for t3 "$K1" --target dev-ssh
connect nopop "$K1" --proof none
jqf nopop '.welcome == false and .close.code == 4008 and .elapsed_ms >= 4500 and .elapsed_ms <= 6500'
connect nopop-again "$K1"
refused nopop-again replayed

# A Proof over another input, and a Proof by another key.
ticket_for t4 "$K1" --target dev-ssh
connect wrong-input "$K1" --proof wrong-input
refused wrong-input proof
ticket_for t5 "$K1" --target dev-ssh
connect other-key "$K2"
refused other-key proof

# A ticket in the URL's query is ignored; in Hello, the same ticket works.
ticket_for t6 "$K1" --target dev-ssh
in_url=$TICKET
TICKET=""
swp=$SWP
SWP="$swp?ticket=$in_url"
connect in-url "$K1"
refused in-url missing
SWP=$swp
TICKET=$in_url
connect after-url "$K1" --attach open:dev-ssh --attach close
jqf after-url '.welcome == true and ([.attach[].result] == ["opened", "closed"])'

# The first ticket, now at least 61 s old, has expired.
left=$((OLD_T0 + 61000 - $(mono_ms)))
((left <= 0)) || sleep "$((left / 1000)).$(printf '%03d' $((left % 1000)))"
TICKET=$OLD_TICKET
EDGE=$OLD_EDGE
connect expired "$K1"
refused expired expired
salsa_stop || fail "the dev server didn't stop cleanly"

# Login mode: /swp upgrades without a cookie (a 101 stays open until --max-time), and a Hello
# without a ticket is refused.
login_mode
got=$(curl -sk --http1.1 -o /dev/null -w '%{http_code}' --max-time 3 -H 'Connection: Upgrade' \
  -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' \
  -H "Origin: $PUBLIC" "$PUBLIC/swp" || true)
[[ $got == 101 ]] || fail "/swp without a session cookie answered $got, want 101"
TK_ARGS=(--header "Origin: $PUBLIC")
TICKET=""
EDGE=e-000000000000000000000000
connect login-missing "$K1"
refused login-missing missing
echo "ok: replayed, missing, malformed, tampered, foreign, proof-less, mis-proved, expired and URL-borne tickets refused"
