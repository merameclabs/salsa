#!/usr/bin/env bash
# container.licences: the release binaries carry the licence and the notices they are passed on
# with, and print them. `salsa licences` prints the repository's LICENSE, NOTICE and
# THIRD-PARTY-NOTICES, in that order, each whole; `salsa licences NAME` one of them, byte for
# byte; `licenses` is the same command; another name is refused. `salsa-client licences` prints
# the same three. (The server serves them at /licences/NAME: salsa-edge's
# licences_are_served_to_anyone, and 10.auth.routes for who may ask.)
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
SALSA="$REPO_ROOT/target/release/salsa" CLIENT="$REPO_ROOT/target/release/salsa-client"
W=$(mktemp -d "$GATE_TMP/licences.XXXXXX")
for name in LICENSE NOTICE THIRD-PARTY-NOTICES; do
  "$SALSA" licences "$name" >"$W/$name" || fail "salsa licences $name failed"
  cmp -s "$REPO_ROOT/$name" "$W/$name" || fail "salsa licences $name isn't the repository's $name"
done
"$SALSA" licenses NOTICE | cmp -s "$REPO_ROOT/NOTICE" - || fail "salsa licenses NOTICE isn't salsa licences NOTICE"
if "$SALSA" licences COPYING >"$W/out" 2>"$W/err"; then fail "salsa licences COPYING passed"; fi
grep -qF 'LICENSE, NOTICE, THIRD-PARTY-NOTICES' "$W/err" || fail "salsa licences COPYING doesn't say what it prints: $(cat "$W/err")"
[[ ! -s $W/out ]] || fail "salsa licences COPYING printed something"
# All of them, in order, each whole: the files with a line that names each before it.
whole() { # PROGRAM FILE: FILE is the three files, in order, under their names
  python3 -I - "$REPO_ROOT" "$2" "$1" <<'PY'
import sys
root, printed, program = sys.argv[1:]
text = open(printed, encoding="utf-8").read()
at = 0
for name in ("LICENSE", "NOTICE", "THIRD-PARTY-NOTICES"):
    want = f"{name}\n{'#' * 96}\n\n" + open(f"{root}/{name}", encoding="utf-8").read()
    found = text.find(want, at)
    if found < 0:
        sys.exit(f"FAIL: {program} licences doesn't print the repository's {name}, whole, after the one before it")
    at = found + len(want)
if text[at:].strip():
    sys.exit(f"FAIL: {program} licences prints something after THIRD-PARTY-NOTICES")
PY
}
"$SALSA" licences >"$W/all" || fail "salsa licences failed"
whole salsa "$W/all"
"$CLIENT" licences >"$W/client" || fail "salsa-client licences failed"
whole salsa-client "$W/client"
"$CLIENT" licenses | cmp -s "$W/client" - || fail "salsa-client licenses isn't salsa-client licences"
"$CLIENT" --help | grep -q '^  salsa-client licences$' || fail "salsa-client --help doesn't name licences"
# A reader that leaves early ends it quietly.
out=$("$SALSA" licences 2>&1 | head -n 1) || fail "salsa licences into a closed pipe failed"
[[ $out == "################"* ]] || fail "salsa licences starts with: $out"
rm -rf "$W"
echo "ok: salsa and salsa-client print LICENSE, NOTICE and THIRD-PARTY-NOTICES, each the repository's"
