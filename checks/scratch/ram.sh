#!/usr/bin/env bash
# A check's scratch is in RAM, where no build's writes can stall it, and not in the run's directory
# on the disk. This check's own scratch stands for every check's: gate-line.sh gave it.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
: "${GATE_TMP:?}" "${GATE_RUN_DIR:?}"
type=$(stat -f -c %T "$GATE_TMP")
[[ $type == tmpfs || $type == ramfs ]] || fail "the checks' scratch, $GATE_TMP, is on $type, not in RAM: \
a build's flush stalls a synced write there for seconds. It is under the TMPDIR \
that just gate made for the run (tools/checks/run: the system's when that is in RAM, else /dev/shm)"
[[ $GATE_TMP != "$GATE_RUN_DIR"/* ]] || fail "the checks' scratch, $GATE_TMP, is in the run's directory"
echo "ok: $GATE_TMP is on $type"
