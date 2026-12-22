#!/usr/bin/env bash
# Runs one line of a gate file as a check: gate-line.sh GATE_SH NAME [disk]
# (a measure brings its metric lines). It passes when every result the line records is a pass.
# The line's own output is printed, so it ends up in the check's log. `just gate`
# (tools/checks/run) runs it, with GATE_ROOT (the checkout) and GATE_RUN_DIR (the run's directory).
#
# The directories are laid out this way because checks rely on it: one
# log directory for the whole run (a check may read the output of a measure before it in its
# gate), and one scratch directory per gate, named by the gate alone (a check that looks for
# leftover processes by name must not find its own name in a path).
#
# Where the scratch (GATE_TMP) is:
#
# - A check's is in $TMPDIR/gate-tmp/<gate>, in the TMPDIR that each run is given and that is
#   removed when the run ends: in RAM (tools/checks/run puts it there). A disk can stall for seconds while a build
#   flushes, and a check that syncs a write there fails a wall-clock
#   limit for no fault of the code. When the line passes, its gate's scratch is deleted, so that a
#   full run holds little RAM at a time. When it fails, the scratch is copied to <run>/tmp/<gate>,
#   on the disk: the evidence. GATE_KEEP_TMP=1 copies a passing line's too (to compare a pass with
#   a failure).
# - With `disk` (discover.py says so for what runs alone in a run of every check: a measure, and a
#   check after one in its gate), it is <run>/tmp/<gate> itself. The machine is quiet then, and
#   some measures time the disk.
#
# So a line never relies on what an earlier line left in the scratch: any line may run without the
# others (`just gate --only`).
#
# While it runs, a recorder of the host's whole-VM pauses and slow stretches (tools/vm-pauses)
# writes to the run's <run>/logs/vm-pauses.log: one at a time, so each line starts one and
# whichever holds the log records for all. A line that fails ends its log with the pauses and the
# slow stretches that overlapped it, or none.
set -u
gate=$1 name=$2 where=${3:-ram}
root=${GATE_ROOT:?gate-line.sh is run by just gate (tools/checks/run)}
run=${GATE_RUN_DIR:?}
pauses=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/tools/vm-pauses
pauses_log=${GATE_RUN_LOGS:-$run/logs}/vm-pauses.log
mkdir -p "${pauses_log%/*}"
: >>"$pauses_log" # there from the start, though the recorder takes a moment to start
since=$(date +%s.%N) # wall clock: vm-pauses during takes the epoch's seconds
python3 -I "$pauses" record "$pauses_log" &
recorder=$!
trap 'kill "$recorder" 2>/dev/null; wait "$recorder" 2>/dev/null' EXIT
dir=$(dirname "$gate")
id=$(basename "$dir")
[[ $id =~ ^([0-9][0-9])- ]] && id=${BASH_REMATCH[1]}
results=$run/gate-results/$id.$name.jsonl
kept=$run/tmp/$id

# keep WHY: copies the gate's scratch from RAM to the disk, and says so in the check's log.
# What a check left unreadable is opened for a second try: copied as it is, a directory of mode 0
# would be an empty one that can't be removed.
keep() {
  mkdir -p "$kept"
  cp -a "$scratch/." "$kept/" 2>/dev/null || {
    chmod -R u+rwX "$scratch" "$kept"
    cp -a "$scratch/." "$kept/"
  } || echo "gate-line.sh: not all of $scratch could be copied" >&2
  printf '\n== scratch (%s): %s is now %s\n' "$1" "$scratch" "$kept"
}

# drop DIR: deletes it, whatever modes a check left on what is inside.
drop() {
  rm -rf "$1" 2>/dev/null && return
  chmod -R u+rwX "$1" 2>/dev/null
  rm -rf "$1"
}

if [[ $where == disk ]]; then
  scratch=$kept
else
  live=${TMPDIR:?}/gate-tmp
  scratch=$live/$id
  mkdir -p "$live"
  # <run>/scratch points at the run's scratch in RAM while there is one. The first line of a run
  # makes it, and then deletes what earlier runs left in RAM: a run that was killed leaves its
  # TMPDIR behind. Not a run that is still going: a run keeps an flock on <run>/running for as
  # long as it goes.
  # (-n: on a later line the link is there, and names a directory that ln would else link inside.)
  if ln -sn "$live" "$run/scratch" 2>/dev/null; then
    for link in "${run%/*}"/*/scratch; do
      [[ -L $link && $link != "$run/scratch" ]] || continue
      going=${link%/scratch}/running
      [[ -e $going ]] && ! python3 -I -c 'import fcntl, sys
try:
    fcntl.flock(open(sys.argv[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    sys.exit(1)' "$going" && continue
      old=$(readlink "$link")
      [[ $old == */gate-tmp && -d $old ]] && drop "$old"
      rm -f "$link"
    done
  fi
  # What a try of this gate left when it was killed at its timeout: evidence, like a failure's.
  if [[ -d $scratch ]]; then
    keep "left by a line that was killed"
    drop "$scratch"
  fi
fi
mkdir -p "$run/gate-logs" "$scratch" "$run/gate-results"
: >"$results"
# A deep line that runs before a merge because its scripts pin what the change alters says so
# first (discover.py promotes it by deep_pins.py's rules): what a failure here is likely about.
if [[ ${GATE_SCOPE:-} != main ]] &&
  awk '/^\[deep\]/ { on = 1; next } /^\[/ { on = 0 } on' "$root/tools/checks/gates.toml" | grep -qF "\"$id.$name\""; then
  (cd "$root" && python3 -I tools/checks/deep_pins.py why "$id.$name") 2>&1 || true
fi
REPO_ROOT=$root GATE_ID=$id GATE_DIR=$root/$dir GATE_RESULTS=$results \
  GATE_LOGDIR=$run/gate-logs GATE_TMP=$scratch GATE_RUN_DIR=$run GATE_MODE=only GATE_STAGE=any \
  GATE_NAMES=$name bash "$root/$gate"
for log in "$run/gate-logs/$id.$name".*; do
  [[ -s $log ]] || continue
  printf '\n== %s\n' "${log##*/}"
  cat "$log"
done
jq -es 'length > 0 and all(.status == "pass")' "$results" >/dev/null
status=$?
if ((status != 0)); then
  # Stopped first: a slow stretch still open is written as the recorder ends.
  until=$(date +%s.%N) # wall clock: vm-pauses during takes the epoch's seconds
  kill "$recorder" 2>/dev/null
  wait "$recorder" 2>/dev/null
  printf '\n== '
  python3 -I "$pauses" during "$pauses_log" "$since" "$until"
fi
if [[ $scratch != "$kept" ]]; then
  if ((status != 0)); then
    keep "the line failed"
  elif [[ -n ${GATE_KEEP_TMP:-} ]]; then
    keep "GATE_KEEP_TMP"
  fi
  drop "$scratch"
fi
exit "$status"
