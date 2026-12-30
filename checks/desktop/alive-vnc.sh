#!/usr/bin/env bash
# Whether a VNC desktop still answers, black-box (alive-vnc.py says what it shows): on TigerVNC's Xvnc
# behind a link of LINK_MS each way (slow-link.py), and on x11vnc beside the server, whose X server is
# what stops.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
LINK=
trap '[[ -z $LINK ]] || kill "$LINK"; cleanup43' EXIT
LINK_MS=${LINK_MS:-50}
# What a look after a pause may take more, beside the link's round trip. It tells an answer that was
# waited for from none (3 s); a busy machine adds up to 250 ms.
OVER_MS=${OVER_MS:-1000}

vnc_start T --server tigervnc
vnc_start X
python3 -I "$REPO_ROOT/checks/desktop/slow-link.py" "$T_PORT" "$LINK_MS" >"$W/link" 2>"$W/link.err" &
LINK=$!
for _ in $(seq 100); do [[ -s $W/link ]] && break; sleep 0.1; done
[[ -s $W/link ]] || fail "the slow link: $(cat "$W/link.err")"
desk_env "$(vnc_toml tiger "$(<"$W/link")"; vnc_toml x11vnc "$X_PORT")"
look() { # TARGET TESTENV_PID PROGRAM OVER_MS
  local server
  server=$(pgrep -P "$2" "$3") || fail "the testenv of $1 has no $3"
  SALSA_URL=$SALSA_URL SALSA_BIN=$SALSA_BIN python3 -I "$REPO_ROOT/checks/desktop/alive-vnc.py" \
    --state "$SALSA_STATE" --target "$1" --server "$server" --over "$4" >"$W/$1.out" 2>"$W/$1.err"
}
look tiger "$T_PID" Xvnc $((2 * LINK_MS + OVER_MS)) &
first=$!
look x11vnc "$X_PID" Xvfb "$OVER_MS" &
bad=
wait $! || bad+=" $(tail -c 2500 "$W/x11vnc.err")"
wait "$first" || bad+=" $(tail -c 2500 "$W/tiger.err")"
cat "$W/tiger.out" "$W/x11vnc.out"
[[ -z $bad ]] || fail "whether a VNC desktop still answers:$bad"
echo "a VNC desktop that answers costs an agent at work no wait, and one that has stopped is said to have"
