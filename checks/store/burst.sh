#!/usr/bin/env bash
# The SQLite store on a slow disk, black-box: one `salsa serve --dev` on SQLite, a copy of the
# binary made to load slow_sync.c so that every sync of its disk takes $BURST_SYNC_MS longer, with
# fake desktops for the agents' sessions. burst.py says what each scenario does and holds:
#
#   burst.sh stall     one agent, an observe every 3 s, and one sync that stalls for 6 s (longer
#                      than the store waits for its lock): every call made meanwhile is answered,
#                      or told to retry and then answered, never `internal` or `server_error`.
#   burst.sh agents    $BURST_OPENS agents' session_opens in the same second, then $BURST_RATE
#                      observes a second for $BURST_SECONDS, each with a new token: all answered
#                      (or told to retry, then answered), and the audit holds an entry for each,
#                      after the stop that follows too, which loses none.
#
# The full-size numbers are the defaults (a 4 ms sync, 200 opens, 67 calls a second for 60 s: a
# few minutes on the reference machine). The gate's line runs the same thing smaller, on a disk
# five times slower, so that the store's part is as large and the machine's a fraction: what fails
# is commits queued behind one another's syncs for longer than the store waits (5 s), and 60 opens
# at 20 ms queue as long as 200 at 4.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT
HERE=$REPO_ROOT/checks/store
MODE=${1:?burst.sh stall|agents}
SYNC_MS=${BURST_SYNC_MS:-4}
OPENS=${BURST_OPENS:-200}
RATE=${BURST_RATE:-67}
SECONDS_=${BURST_SECONDS:-60}
STALL_MS=6000

# A fake desktop serves a session in a thread: 50 sessions each at most.
targets=() toml=$'[limits]\nsessions = 1000\ncalls_per_minute = 100000\n\n[budget]\ndesktops = 1000\n\n'
for ((i = 1; i <= (OPENS + 49) / 50; i++)); do
  fake_start "F$i" --size 320x240
  port="F${i}_PORT"
  toml+=$(fake_toml "burst-$i" "${!port}")$'\n\n'
  targets+=("burst-$i")
done
# The slow disk: a copy of the binary that needs slow_sync.c's library (stripped: the copy is in
# RAM). LD_PRELOAD would slow the supervisor alone, which gives the edge an environment of its own.
for tool in cc strip patchelf; do
  command -v "$tool" >/dev/null || fail "no $tool: run the gate inside nix develop"
done
cc -O1 -Wall -Wextra -Werror -shared -fPIC -DSLOW_SYNC_MS="$SYNC_MS" -DSLOW_SYNC_STALL_MS="$STALL_MS" \
  -o "$W/slow_sync.so" "$HERE/slow_sync.c" 2>"$W/slow-sync-build.err" ||
  fail "slow_sync.c didn't build: $(tail -c 600 "$W/slow-sync-build.err")"
strip -o "$W/salsa" "$SALSA_BIN"
patchelf --add-needed "$W/slow_sync.so" "$W/salsa"
CLI=$SALSA_BIN
export SALSA_BIN=$W/salsa
desk_env "$toml"
all=$(IFS=,; echo "${targets[*]}")

burst() { # ARGS...: burst.py's scenario; its JSON in $W/burst.json
  python3 -I "$HERE/burst.py" --state "$SALSA_STATE" "$@" >"$W/burst.json" 2>"$W/burst.err" ||
    fail "burst.py $*: $(tail -c 1500 "$W/burst.err"); the server's log: $(grep -E 'ERROR|WARN' "$SALSA_STATE/stderr" | tail -n 5 | cut -c1-400)"
}
# No line of the server's log says the store ran out of its wait, or failed a call.
no_store_failure() {
  ! grep -E 'database is locked|a store call failed|audit entries lost|audit append failed' "$SALSA_STATE/stderr" >"$W/store-lines" ||
    fail "the server's log, $(wc -l <"$W/store-lines") lines like: $(head -n 3 "$W/store-lines" | cut -c1-400)"
}

case $MODE in
  stall)
    # The edge is the process that holds the store: the stall is its sync's.
    EDGE=$(pgrep -P "$SALSA_PID" -f '^salsa edge ' | head -n 1)
    [[ -n $EDGE ]] || fail "salsa serve ($SALSA_PID) has no edge process"
    burst stall --targets "$all" --edge "$EDGE" --ms "$STALL_MS"
    no_store_failure
    echo "ok: a sync that stalls for 6 s holds the calls made meanwhile, and refuses none: $(jq -c . "$W/burst.json")"
    ;;
  agents)
    burst agents --targets "$all" --opens "$OPENS" --rate "$RATE" --seconds "$SECONDS_"
    want=$(jq -r .calls "$W/burst.json")
    # A stop right after: its grace writes what the audit's queue still holds, and loses none.
    salsa_stop || fail "salsa serve didn't stop cleanly after the burst"
    no_store_failure
    "$CLI" audit list --json --limit 0 --state-dir "$SALSA_STATE" >"$W/audit.json"
    jq -e --argjson opens "$OPENS" --argjson calls "$want" '
      ([.entries[] | select(.action == "session.opened")] | length) as $o
      | ([.entries[] | select(.action == "session.closed" and .detail.reason == "shutdown")] | length) as $c
      | ([.entries[] | select(.action == "policy.decided" and .detail.handle != null)] | length) as $d
      | $o == $opens and $c == $opens and $d == $calls' "$W/audit.json" >/dev/null ||
      fail "the audit after the stop: $(jq -c '[.entries[].action] | group_by(.) | map({(.[0]): length}) | add' "$W/audit.json"), want $OPENS opened and closed and $want observes decided"
    "$CLI" audit verify --state-dir "$SALSA_STATE" >"$W/verify.out" 2>&1 || fail "the audit log doesn't verify: $(tail -c 400 "$W/verify.out")"
    echo "ok: $OPENS opens at once and $RATE calls a second on a ${SYNC_MS} ms sync, each with a new token: all answered, all in the audit after a stop: $(jq -c . "$W/burst.json")"
    ;;
  *) fail "burst.sh stall|agents, not $MODE" ;;
esac
