#!/usr/bin/env bash
# Gate 18: the edge doesn't parse target bytes. The history view replays the recorded PTY bytes in
# the session's own adapter, so the edge's normal dependency tree has neither salsa-term nor
# libghostty-vt, while the adapter's has salsa-term.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
tree() { cargo tree --locked -p "$1" -e normal --prefix none --format '{p}' | awk '{ print $1 }' | sort -u; }
edge=$(tree salsa-edge)
for bad in salsa-term libghostty-vt; do
  if grep -qxF "$bad" <<<"$edge"; then fail "salsa-edge's dependency tree contains $bad"; fi
done
adapter=$(tree salsa-adapter)
grep -qxF salsa-term <<<"$adapter" || fail "salsa-adapter doesn't depend on salsa-term"
echo "ok: the edge links no terminal engine; the adapter does"
