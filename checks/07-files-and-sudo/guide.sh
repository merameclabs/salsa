#!/usr/bin/env bash
# Gate 07: `salsa agent-guide` prints docs/agent-guide.md byte for byte, which is at
# most 4096 bytes and says what an agent needs.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
GUIDE=$REPO_ROOT/docs/agent-guide.md
out=$(mktemp "${GATE_TMP:-/tmp}/guide.XXXXXX")
[[ -f $GUIDE ]] || fail "$GUIDE doesn't exist"
rc=0
"$SALSA_BIN" agent-guide >"$out" </dev/null || rc=$?
[[ $rc == 0 ]] || fail "salsa agent-guide exited $rc"
cmp -s "$out" "$GUIDE" || fail "salsa agent-guide doesn't print $GUIDE byte for byte"
size=$(wc -c <"$GUIDE")
((size <= 4096)) || fail "the guide is $size bytes; at most 4096 are allowed"
for s in 'salsa exec' 'salsa job' '--signal INT' '--tty' '--screen' 'salsa fs read' 'salsa fs edit' \
  'salsa fs write' '--if-match' 'absent' '--replace-all' '--sudo' '--sudo-secret-ref' 'precondition_failed' \
  '75' '124' '125'; do
  grep -qF -- "$s" "$GUIDE" || fail "the guide doesn't mention $s"
done
echo ok
