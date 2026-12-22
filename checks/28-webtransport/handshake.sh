#!/usr/bin/env bash
# Gate 28: the ticketed handshake over WebTransport, black-box with `salsa-dev ticket connect
# --transport webtransport`, on gate 12's helpers. What gate 12's handshake.sh proves over WSS stays
# proven there; this proves what the transport changes.
# - A ticket opens dev-ssh once: Welcome, the offered certificate, `transport=webtransport` in the
#   log. Presented again it is `replayed`, and with no ticket `missing`: Error{ticket_refused}
#   arrives first, then the session closes with 4003.
# - A wrong pin fails before Hello: the same ticket then works with the right one.
# - The Proof names the transport: one made for the other transport is refused (`proof`), over
#   WebTransport and over WSS.
# - No Proof: the session closes with 4008 at the 5 s deadline.
# - Session requests: another path is 404, a bad dev_latency_ms 400 and a foreign Origin 403, each
#   logged; none of them spends the ticket.
# - SIGTERM closes a held connection with 1001, within salsa serve's 2 s.
# - Login mode: a request with the public Origin is taken, and its ticketless Hello refused; with
#   no Origin it is 403; for another authority it is 421.
# shellcheck disable=SC2034  # TK_ARGS, TICKET, EDGE and SWP are read by gate 12's helpers
set -euo pipefail
source "$REPO_ROOT/checks/12-tickets-and-pop/lib.sh"
source "$REPO_ROOT/checks/28-webtransport/lib.sh"
HELD=""
NOPOP=""
cleanup28() {
  [[ -z $HELD ]] || kill "$HELD" 2>/dev/null || true
  [[ -z $NOPOP ]] || kill "$NOPOP" 2>/dev/null || true
  login_cleanup
}
trap cleanup28 EXIT
T=(--transport webtransport)

# rejected NAME STATUS REASON: the run's session request was refused with STATUS, and logged.
rejected() {
  jqf "$1" ".welcome == false and .rejected == $2 and .error == null and .close == null" "$1 (a refused request)"
  sleep 0.2
  log_has 'webtransport session refused' "status=\"?$2\"?( |\$)" "reason=\"?$3\"?( |\$)" ||
    fail "$1: no 'webtransport session refused' log line with status $2 and reason $3"
}
# offered NAME: the hash that ticket_for NAME's redeem offered.
offered() { jq -r '.body.webtransport.certificate_hashes[0]? // ""' "$W/$1-redeem.json"; }

dev_mode
[[ -n $(wt_url) ]] || fail "the dev server offers no WebTransport: $(head -n 1 "$SALSA_STATE/stdout")"

# No Proof: closed at the first-frame deadline, which runs from the session's acceptance. Its 5 s
# are spent beside the steps below (checked before SIGTERM), not before them.
ticket_for t5 "$K1" --target dev-ssh
H=$(offered t5)
[[ $H =~ ^[0-9a-f]{64}$ ]] || fail "the redeem offered no certificate hash: $(head -c 300 "$W/t5-redeem.json")"
PIN=(--cert-sha256 "$H")
connect nopop "$K1" "${T[@]}" "${PIN[@]}" --proof none &
NOPOP=$!

# A ticket opens dev-ssh over WebTransport, once.
ticket_for t1 "$K1" --target dev-ssh
[[ $(offered t1) == "$H" ]] || fail "two redeems offered different certificate hashes: $H, then $(offered t1)"
connect ok "$K1" "${T[@]}" "${PIN[@]}" --attach open:dev-ssh --attach close
jqf ok ".welcome == true and .error == null and .close == null and .rejected == null
  and .transport == \"webtransport\" and .certificate_sha256 == \"$H\"
  and ([.attach[].result] == [\"opened\", \"closed\"])"
jti=$(claims | jq -r .jti)
log_has 'ticket accepted' "$jti" || fail "no 'ticket accepted' log line with the jti $jti"
log_has 'SWP connection open' 'transport="?webtransport"?( |$)' ||
  fail "no 'SWP connection open' log line with transport=webtransport"
connect replay "$K1" "${T[@]}" "${PIN[@]}" --attach open:dev-ssh
refused replay replayed
jqf replay '.attach == [] and .transport == "webtransport"'
TICKET=""
connect missing "$K1" "${T[@]}" "${PIN[@]}"
refused missing missing

# A wrong pin: the QUIC handshake fails, Hello is never sent, and the ticket is still good.
ticket_for t2 "$K1" --target dev-ssh
rc=0
"$DEV" ticket connect --url "$SWP" --ticket "$TICKET" --edge "$EDGE" --key "$K1" "${T[@]}" \
  --cert-sha256 "$(printf '%064d' 0)" >"$W/wrong-pin.json" 2>"$W/wrong-pin.err" </dev/null || rc=$?
((rc != 0)) || fail "a connection with a wrong pin succeeded: $(head -c 300 "$W/wrong-pin.json")"
grep -qi 'certificate' "$W/wrong-pin.err" || fail "a wrong pin's error doesn't name the certificate: $(tail -c 300 "$W/wrong-pin.err")"
connect after-pin "$K1" "${T[@]}" "${PIN[@]}" --attach open:dev-ssh --attach close
jqf after-pin '.welcome == true and ([.attach[].result] == ["opened", "closed"])'

# The Proof names the transport, both ways.
ticket_for t3 "$K1" --target dev-ssh
connect cross-wt "$K1" "${T[@]}" "${PIN[@]}" --proof other-transport
refused cross-wt proof
ticket_for t4 "$K1" --target dev-ssh
connect cross-wss "$K1" --proof other-transport
refused cross-wss proof
jqf cross-wss '.transport == "wss" and .certificate_sha256 == null'

# Session requests the edge refuses. None reaches Hello, so the ticket isn't spent.
ticket_for t6 "$K1" --target dev-ssh
swp=$SWP
SWP="${swp%/swp}/nope"
connect path "$K1" "${T[@]}" "${PIN[@]}"
rejected path 404 path
SWP="$swp?dev_latency_ms=abc"
connect latency "$K1" "${T[@]}" "${PIN[@]}"
rejected latency 400 dev_latency_ms
SWP=$swp
TK_ARGS=(--header "Origin: https://evil.example")
connect origin "$K1" "${T[@]}" "${PIN[@]}"
rejected origin 403 origin
TK_ARGS=()
connect after-refusals "$K1" "${T[@]}" "${PIN[@]}" --attach open:dev-ssh --attach close
jqf after-refusals '.welcome == true and ([.attach[].result] == ["opened", "closed"])'

# The connection with no Proof, started first.
wait "$NOPOP" || fail "the connection with no Proof failed: $(tail -c 300 "$W/nopop.err")"
NOPOP=""
jqf nopop '.welcome == false and .close.code == 4008 and .elapsed_ms >= 4500 and .elapsed_ms <= 6500'

# SIGTERM: a held connection is closed with 1001, and salsa serve exits within its 2 s.
ticket_for t7 "$K1" --target dev-ssh
jti=$(claims | jq -r .jti)
"$DEV" ticket connect --insecure --url "$SWP" --ticket "$TICKET" --edge "$EDGE" --key "$K1" "${T[@]}" "${PIN[@]}" \
  --attach hold:20000 >"$W/held.json" 2>"$W/held.err" </dev/null &
HELD=$!
for ((i = 0; i < 1000; i++)); do # up to 10 s
  log_has 'ticket accepted' "$jti" && break
  alive "$HELD" || fail "the held connection ended early: $(tail -c 300 "$W/held.err")"
  sleep 0.01
done
log_has 'ticket accepted' "$jti" || fail "the held connection's ticket wasn't accepted within 10 s"
salsa_stop || fail "salsa serve didn't stop cleanly within 2 s with a WebTransport session open"
wait "$HELD" || fail "the held connection's client failed: $(tail -c 300 "$W/held.err")"
HELD=""
jq -e '.welcome == true and .close.code == 1001 and .transport == "webtransport"' "$W/held.json" >/dev/null ||
  fail "at SIGTERM the held connection saw $(head -c 400 "$W/held.json"), want close code 1001"

# Login mode: the authority and the Origin are checked as for /swp over TCP.
login_mode
[[ -n $(wt_url "$STATE/stdout") ]] || fail "the login-mode server offers no WebTransport: $(head -n 1 "$STATE/stdout")"
RES=(--resolve "localhost:$PORT:127.0.0.1")
TICKET=""
EDGE=e-000000000000000000000000
TK_ARGS=(--header "Origin: $PUBLIC" "${RES[@]}")
connect login-missing "$K1" "${T[@]}"
refused login-missing missing
jqf login-missing '.transport == "webtransport" and .rejected == null'
TK_ARGS=("${RES[@]}")
connect login-no-origin "$K1" "${T[@]}"
rejected login-no-origin 403 origin
TK_ARGS=(--header "Origin: $PUBLIC")
SWP="wss://127.0.0.1:$PORT/swp"
connect login-authority "$K1" "${T[@]}"
rejected login-authority 421 authority
echo "ok: tickets, pins, proofs, the deadline, refused requests, shutdown and login mode over WebTransport"
