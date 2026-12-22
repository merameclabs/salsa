#!/usr/bin/env bash
# Gate 06 measurements: a screen poll of a running tty job (50 runs of `salsa job --screen
# --yield-ms 0` on the fixture TUI, after a warm-up, each timed around the CLI process), and the
# first screen after a kill -9 of the adapter, rebuilt from a spool of 7,888,896 bytes
# (`seq 1 1000000` through the terminal), timed the same way. Prints one JSON object on stdout;
# everything else goes to stderr.
set -euo pipefail
exec 3>&1 1>&2
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env

pct() { # P VALUES...: the nearest-rank percentile, microseconds in, milliseconds out
  local p=$1
  shift
  printf '%s\n' "$@" | sort -n | awk -v p="$p" '{ a[NR] = $1 }
    END { i = int(p / 100 * NR); if (i < p / 100 * NR) i++; if (i < 1) i = 1; printf "%.3f", a[i] / 1000 }'
}

screen_once() { # REF: sets US to the run's wall time in microseconds; the result is in $W/screen.json
  local t0 rc=0
  t0=$(stamp)
  "$SALSA_BIN" job --json --screen --yield-ms 0 "$1" >"$W/screen.json" 2>"$W/screen.err" </dev/null || rc=$?
  took_us "$t0"
  [[ $rc == 75 ]] || fail "salsa job --screen exited $rc: $(cat "$W/screen.err")"
}

cli a exec --json --tty --no-login --yield-ms 2000 dev-ssh -- sh "$FIXTURE"
want_rc a 75
REF=$(jq -r .ref "$W/a.out")
screen_once "$REF"
jq -e '.screen.lines[0] == "salsa fixture TUI"' "$W/screen.json" >/dev/null || fail "the fixture's screen: $(cat "$W/screen.json")"
poll=()
for _ in $(seq 50); do
  screen_once "$REF"
  poll+=("$US")
done

cli b exec --json --tty --no-login --yield-ms 0 dev-ssh -- 'seq 1 1000000; sleep 600'
want_rc b 75
REF2=$(jq -r .ref "$W/b.out")
J2=$(jq -r .job "$W/b.out")
full() { [[ $(wc -c <"$SPOOL/$J2/out") == 7888896 ]]; }
wait_for 120 full || fail "seq's output reached $(wc -c <"$SPOOL/$J2/out") bytes, not 7888896"
pkill -KILL -P "$SALSA_PID" -f 'salsa adapter'
wait_for 3 adapters_are 0 || fail "the adapter survived kill -9"
screen_once "$REF2"
replay=$US
jq -e '.next_offset == 7888896 and .screen.lines[0] == "999978" and .screen.lines[22] == "1000000"
  and .screen.lines[23] == "" and .screen.cursor.row == 23 and .screen.cursor.col == 0' "$W/screen.json" >/dev/null ||
  fail "the rebuilt screen: $(jq -c '{next_offset, screen}' "$W/screen.json")"
for ref in "$REF" "$REF2"; do
  "$SALSA_BIN" job --signal KILL "$ref" >/dev/null 2>&1 </dev/null || true
done

jq -n --arg p50 "$(pct 50 "${poll[@]}")" --arg p95 "$(pct 95 "${poll[@]}")" --arg pmax "$(pct 100 "${poll[@]}")" \
  --arg replay "$(pct 100 "$replay")" \
  '{screen_ms: {p50: ($p50 | tonumber), p95: ($p95 | tonumber), max: ($pmax | tonumber), n: 50},
    replay_ms: ($replay | tonumber), replay_bytes: 7888896}' >&3
