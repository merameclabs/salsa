#!/usr/bin/env bash
# The ack floor on a real Windows host, for an hour (in a lab; ack-floor-hour.py says what it
# checks).
#
#   REPO_ROOT=$PWD bash checks/desktop/ack-floor-hour-lab.sh DIR [TARGET [MINUTES [ARGS...]]]
#
# In the dev shell, with the release salsa and salsa-dev. DIR is a state directory the lab's
# interop matrix made, whose target TARGET (server2022) is the host with the workload on its desktop. It starts a
# `salsa serve --dev` with `[recording] agent_rate` at its default (paced), runs ack-floor-hour.py
# for MINUTES (60) with ARGS (its --clock and --pause, for a desktop laid out otherwise), and fails
# too if the host ended the session with an error info (ERRINFO_GRAPHICSSUBSYSTEMFAILED). It prints
# the script's `ok:` and `measured:` lines, then `ack-floor-hour-lab: ok`.
#
# The server runs on a copy of DIR in RAM (gate 26's ram_state: under $TMPDIR, /tmp when unset),
# which DIR never sees and which is removed at the end: where a disk stalls for seconds while a
# build flushes, a store on it runs out of its 5 s wait for the database, and the agent's call
# answers 500 "the store failed". What is kept is on the disk, in $FLOOR_OUT (DIR's sibling
# floor-hour otherwise): the pictures, ticks.jsonl, the server's stderr (serve.stderr), the
# machine's own stops meanwhile (vm-pauses.log: a picture taken as one ended may be stale for no
# fault of Salsa's) and, when the run failed, the state it ran on (state/), its recording included.
set -euo pipefail
: "${REPO_ROOT:?set REPO_ROOT to the repository}"
export SALSA_BIN=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}
export SALSA_DEV_BIN=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"

[[ $# -ge 1 ]] || fail "usage: ack-floor-hour-lab.sh STATE_DIR [TARGET [MINUTES [ARGS...]]]"
[[ -f $1/salsa.db ]] || fail "$1 isn't a state directory (it has no salsa.db)"
TARGET=${2:-server2022}
MINUTES=${3:-60}
OUT=${FLOOR_OUT:-$(dirname "$(realpath "$1")")/floor-hour}
mkdir -p "$OUT"
ram_state
cp -a "$1/." "$SALSA_STATE/"
[[ $(stat -f -c %T "$SALSA_STATE") == tmpfs ]] ||
  echo "ack-floor-hour-lab: $SALSA_STATE isn't in RAM: a call fails when its disk stalls past the store's 5 s wait" >&2

PASSED=""
HOUR=""
finish() { # a run that is stopped (SIGTERM, SIGINT) ends here too: nothing of it goes on
  kill "$PAUSES" ${HOUR:+"$HOUR"} 2>/dev/null || true
  salsa_stop || true
  cp "$SALSA_STATE/stderr" "$OUT/serve.stderr" 2>/dev/null || true
  if [[ -z $PASSED ]]; then
    rm -rf "$OUT/state"
    cp -a "$SALSA_STATE" "$OUT/state"
  fi
  cleanup43
}
python3 -I "$REPO_ROOT/tools/vm-pauses" record "$OUT/vm-pauses.log" &
PAUSES=$!
trap finish EXIT

salsa_start >&2
serve_env
# In the background, and waited for: a signal then ends this script at once, and finish the hour.
SALSA_URL=$SALSA_URL python3 -I "$REPO_ROOT/checks/desktop/ack-floor-hour.py" --state "$SALSA_STATE" \
  --target "$TARGET" --minutes "$MINUTES" --out "$OUT" "${@:4}" &
HOUR=$!
wait "$HOUR" || fail "ack-floor-hour.py failed (what it kept is in $OUT)"
if grep -Ei 'GRAPHICSSUBSYSTEMFAILED|errinfo' "$SALSA_STATE/stderr" >&2; then
  fail "the host ended the session with an error info (salsa serve's stderr, above)"
fi
PASSED=1
echo "ack-floor-hour-lab: ok"
