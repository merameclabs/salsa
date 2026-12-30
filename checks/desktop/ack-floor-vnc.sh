#!/usr/bin/env bash
# The ack floor on VNC, black-box (ack-floor-vnc.py says what it shows): on TigerVNC's Xvnc and on
# x11vnc, which polls its screen, an agent's desktop that no one watches takes about two frames a
# second of a 20 Hz animation, a watcher gets every one from its first second, and the agent's calls
# see what the screen shows as they do under agent_rate = "full_rate", and take as long: their median
# at most OVER_MS more, which is one round trip to the server and its picture composed. TigerVNC is
# behind a link of LINK_MS each way (slow-link.py): an answer on its way when a call comes must be
# waited for, and next to the server it is on its way for too short a time to be caught at it. An act
# just after something besides the animation changed takes DRAIN_MS more: it begins once the screen has
# been quiet for that long, and only at full rate is it known to have been already.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
LINK=
trap '[[ -z $LINK ]] || kill "$LINK"; cleanup43' EXIT
LINK_MS=${LINK_MS:-15}
# 32 to 53 ms on 2026-12-29 over four runs, the most on x11vnc, which polls its screen by its own clock.
OVER_MS=${OVER_MS:-100}
DRAIN_MS=100 # settle.rs's DRAIN_QUIET

vnc_start T --server tigervnc
vnc_start X
export SALSA_DEV_BIN=$DEV
python3 -I "$REPO_ROOT/checks/desktop/slow-link.py" "$T_PORT" "$LINK_MS" >"$W/link" 2>"$W/link.err" &
LINK=$!
for _ in $(seq 100); do [[ -s $W/link ]] && break; sleep 0.1; done
[[ -s $W/link ]] || fail "the slow link: $(cat "$W/link.err")"
LINK_PORT=$(<"$W/link")
for rate in paced full_rate; do
  desk_env "$(printf '[recording]\nagent_rate = "%s"\n\n' "$rate"; vnc_toml tiger "$LINK_PORT"; vnc_toml x11vnc "$X_PORT")"
  # Both at once, each desktop with a server of its own.
  declare -A runs=()
  for name in tiger x11vnc; do
    display=$T_DISPLAY
    [[ $name == x11vnc ]] && display=$X_DISPLAY
    SALSA_URL=$SALSA_URL SALSA_SWP=$SALSA_SWP SALSA_BIN=$SALSA_BIN python3 -I "$REPO_ROOT/checks/desktop/ack-floor-vnc.py" \
      --state "$SALSA_STATE" --target "$name" --display "$display" --rate "$rate" --scratch "$W" \
      >"$W/$name-$rate.out" 2>"$W/$name-$rate.err" &
    runs[$name]=$!
  done
  bad=
  for name in tiger x11vnc; do
    wait "${runs[$name]}" || bad+=" $(tail -c 2500 "$W/$name-$rate.err")"
    cat "$W/$name-$rate.out"
    sed -n 's/^measured: //p' "$W/$name-$rate.out" >>"$W/measured.jsonl"
  done
  [[ -z $bad ]] || fail "the floor on VNC:$bad"
  salsa_stop
done
jq -s --argjson over "$OVER_MS" --argjson drain "$DRAIN_MS" 'group_by(.target)[] | (map({(.rate): .}) | add) as $r
  | ({observe_ms: $over, act_alone_ms: $over, act_ms: ($over + $drain)} | to_entries[]) as {key: $call, value: $most}
  | select($r.paced[$call].p50 > $r.full_rate[$call].p50 + $most)
  | "\($r.paced.target): \($call) \($r.paced[$call].p50) paced, \($r.full_rate[$call].p50) at full rate"' \
  "$W/measured.jsonl" >"$W/slower"
[[ ! -s $W/slower ]] || fail "the agent's calls are slower under the floor: $(cat "$W/slower")"
echo "the floor on VNC: an agent's calls see the same screen, at most $OVER_MS ms later at the median," \
  "$DRAIN_MS more for an act just after a change"
