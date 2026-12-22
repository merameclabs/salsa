#!/usr/bin/env bash
# The login sweep, black-box over SWP in login mode with a test IdP: a browser's sign-out, and its
# sign-in's expiry, detach the connections its launches made (close 4004, the session kept for a
# resume); the same person signed in again resumes them; anyone else can't; another browser of the
# same person goes on.
# - alice holds a terminal on dev-ssh from browser 1 and one from browser 2; bob one of his own.
#   Browser 1's ticket names its sign-in (`login`), browser 2's its own.
# - Browser 1 signs out: its connection closes with 4004 (the time is printed; the sweep passes each
#   second); browser 2's and bob's go on. Its launches are 401; bob's resume of its slot is 404.
# - Browser 1 signs in again: its resume of the slot, with the same key, is Resumed.
# - That sign-in's `expires_at` passes (set to now in the store: the least `session_ttl_s` is 5
#   min): the resumed connection closes with 4004 too; browser 2's goes on.
set -euo pipefail
source "$REPO_ROOT/checks/16-terminal-recording-and-playback/lib.sh"
trap cleanup16 EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')

ticket() { # NAME JAR KEY LAUNCH-ARGS...: a ticket launched with JAR's sign-in, redeemed with KEY:
  # TICKET and EDGE, or LAUNCH_STATUS alone when the launch is refused
  local name=$1 jar=$2 key=$3
  shift 3
  "$DEV" ticket launch --url "$PUBLIC" --insecure \
    --header "Cookie: __Host-salsa_session=$(cookie "$jar" __Host-salsa_session)" "$@" \
    >"$W/$name-launch.json" 2>"$W/$name-launch.err" </dev/null ||
    fail "$name's launch failed: $(tail -c 300 "$W/$name-launch.err")"
  LAUNCH_STATUS=$(jq -r .status "$W/$name-launch.json")
  TICKET="" EDGE=""
  [[ $LAUNCH_STATUS == 200 ]] || return 0
  "$DEV" ticket redeem --url "$PUBLIC" --insecure --code "$(jq -r .body.code "$W/$name-launch.json")" \
    --key "$key" >"$W/$name-redeem.json" 2>"$W/$name-redeem.err" </dev/null ||
    fail "$name's redeem failed: $(tail -c 300 "$W/$name-redeem.err")"
  TICKET=$(jq -r '.body.ticket // ""' "$W/$name-redeem.json")
  EDGE=$(jq -r '.body.edge // ""' "$W/$name-redeem.json")
  [[ -n $TICKET ]] || fail "$name's redeem answered $(head -c 300 "$W/$name-redeem.json")"
}
login_of() { # the last ticket's `login` claim, or null
  python3 -I -c 'import base64, json, sys
body = sys.argv[1].removeprefix("v4.public.")
raw = base64.urlsafe_b64decode(body + "=" * (-len(body) % 4))
print(json.dumps(json.loads(raw[:-64]).get("login")))' "$TICKET"
}
connect() { # NAME KEY ATTACH: the last ticket's connection, holding its attachment, in the
  # background until the server closes it; its result in $W/NAME.json, each attachment's as it
  # comes in $W/NAME.each; CONNS[NAME] its pid
  : >"$W/$1.each"
  "$DEV" ticket connect --url "$SWP" --insecure --header "Origin: $PUBLIC" --ticket "$TICKET" --edge "$EDGE" \
    --key "$2" --attach "$3" --attach hold:120000 --each "$W/$1.each" >"$W/$1.json" 2>"$W/$1.err" </dev/null &
  CONNS[$1]=$!
  BGS+=("${CONNS[$1]}")
  until_ok 15 jq -e 'select(.result == "opened" or .result == "resumed")' "$W/$1.each" >/dev/null 2>&1 ||
    fail "$1 didn't attach within 15 s: $(cat "$W/$1.each") $(tail -c 400 "$W/$1.err")"
}
detached() { # NAME: NAME's connection was closed with 4004
  ! alive "${CONNS[$1]}" && jq -e '.close.code == 4004' "$W/$1.json" >/dev/null 2>&1
}
holds() { # NAME...: each one's connection is still open
  local n
  for n in "$@"; do
    alive "${CONNS[$n]}" || fail "$n's connection ended: $(cat "$W/$n.json" 2>/dev/null) $(tail -c 300 "$W/$n.err")"
  done
}
signed_out_in() { # NAME T0 WHAT: waits for NAME's 4004, and prints how long it took
  until_ok 10 detached "$1" || fail "$1's connection wasn't closed with 4004 within 10 s of $3: $(cat "$W/$1.json" 2>/dev/null)"
  echo "ok: $1's connection closed with 4004 $(mono_since "$2") ms after $3"
}

PORT=$(held_port)
PUBLIC=https://localhost:$PORT
STATE=$W/login
idp_start
login_config "$W/salsa.toml" "$(printf '[admin]\nstep_up = false')"
sshd_start
add_target dev-ssh ops
for who in alice bob; do
  tcli "grant-$who" user grant "$who@example.test" ops
  want_rc "grant-$who" 0
done
login_start "$W/salsa.toml"
sign_in "$W/a1.jar" alice@example.test
sign_in "$W/a2.jar" alice@example.test
sign_in "$W/bob.jar" bob@example.test
declare -A CONNS
K1=$W/k1.pem K2=$W/k2.pem K3=$W/k3.pem

# Each browser's terminal; each ticket names its own sign-in.
ticket a1 "$W/a1.jar" "$K1" --target dev-ssh
L1=$(login_of)
[[ $L1 =~ ^\"ls-[0-9a-f]{16}\"$ ]] || fail "browser 1's ticket names no sign-in: $L1"
connect t1 "$K1" open:dev-ssh
ticket a2 "$W/a2.jar" "$K2" --target dev-ssh
L2=$(login_of)
[[ $L2 =~ ^\"ls- && $L2 != "$L1" ]] || fail "browser 2's ticket names $L2, browser 1's $L1"
connect t2 "$K2" open:dev-ssh
ticket bob "$W/bob.jar" "$K3" --target dev-ssh
connect t3 "$K3" open:dev-ssh
SID=$(jq -r 'select(.result == "opened") | .session_id' "$W/t1.each")
VID=$(jq -r 'select(.result == "opened") | .viewer_id' "$W/t1.each")

# --- Browser 1 signs out ---------------------------------------------------------------------------------------
T0=$(mono_ms)
req POST /auth/logout -b "$W/a1.jar" -c "$W/a1.jar" "${SO[@]}" -H "Origin: $PUBLIC" -d ''
[[ $HTTP_STATUS == 204 ]] || fail "browser 1's sign-out answered $HTTP_STATUS"
signed_out_in t1 "$T0" "browser 1's sign-out"
holds t2 t3
ticket again "$W/a1.jar" "$K1" --resume "$SID" --viewer "$VID"
[[ $LAUNCH_STATUS == 401 ]] || fail "browser 1's resume, signed out, answered $LAUNCH_STATUS"
# bob can't take the slot.
ticket bob-resume "$W/bob.jar" "$K3" --resume "$SID" --viewer "$VID"
[[ $LAUNCH_STATUS == 404 ]] || fail "bob's resume of alice's session answered $LAUNCH_STATUS, want 404"

# --- Signed in again, browser 1 resumes its session ------------------------------------------------------------
sign_in "$W/a1.jar" alice@example.test
ticket resume "$W/a1.jar" "$K1" --resume "$SID" --viewer "$VID"
[[ $LAUNCH_STATUS == 200 ]] || fail "browser 1's resume, signed in again, answered $LAUNCH_STATUS: $(head -c 300 "$W/resume-launch.json")"
L3=$(login_of)
[[ $L3 =~ ^\"ls- && $L3 != "$L1" ]] || fail "the new sign-in's ticket names $L3"
connect t1b "$K1" "resume:$SID:$VID"
jq -e --arg s "$SID" 'select(.result == "resumed") | .session_id == $s' "$W/t1b.each" >/dev/null ||
  fail "browser 1's resume: $(cat "$W/t1b.each")"
echo "ok: signed in again, browser 1 resumed $SID"

# --- Its sign-in expires ---------------------------------------------------------------------------------------
T0=$(mono_ms)
python3 -I - "$STATE/salsa.db" "$(cookie "$W/a1.jar" __Host-salsa_session)" <<'PY'
import hashlib, sqlite3, sys, time
db = sqlite3.connect(sys.argv[1], timeout=10)
key = hashlib.sha256(sys.argv[2].encode()).digest()
# wall clock: expires_at is on it, as the server reads it
n = db.execute("UPDATE login_sessions SET expires_at = ? WHERE token_sha256 = ?", (int(time.time()) - 1, key)).rowcount
db.commit()
sys.exit(0 if n == 1 else 1)
PY
signed_out_in t1b "$T0" "browser 1's sign-in expired"
holds t2 t3
log_has 'login sweep: connections detached' || fail "the server's log doesn't say the login sweep detached connections"
echo "ok: a sign-out and an expiry detached browser 1's connection, which its person resumed; browser 2's and bob's went on"
