#!/usr/bin/env bash
# Gate 53: messages come from the catalogue. The lint passes on the app's sources, and on
# messages-fixture/ it reports exactly the lines expected.txt lists: R1 (JSX text), R2 (two words
# in a string or a template literal, not a class, an Error's or console's) and R3 (a user-text
# attribute, property or assignment), and nothing else.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
LINT=$REPO_ROOT/web/scripts/messages-lint.mjs
FIX=$GATE_DIR/messages-fixture
[[ -f $LINT ]] || fail "web/scripts/messages-lint.mjs is missing"
out=$(cd "$REPO_ROOT/web" && npm run --silent lint:messages 2>&1) || fail "the lint fails on the app: $out"
[[ $(tail -n 1 <<<"$out") == "ok: "*" files" ]] || fail "the lint's last line on the app isn't 'ok: N files': $out"
rc=0
fx=$(node "$LINT" "$FIX" 2>&1) || rc=$?
((rc == 1)) || fail "the lint exited $rc on the fixture, want 1: $fx"
got=$(grep -oE '^[^:]*view\.tsx?:[0-9]+' <<<"$fx" | sed -E 's#^.*/##' | sort -u)
want=$(sort -u "$FIX/expected.txt")
[[ $got == "$want" ]] || fail "on the fixture the lint reported
$got
want
$want
(its output: $fx)"
grep -qE 'a string literal in a component: ".*" \(use a message from messages/en\.ts\)' <<<"$fx" ||
  fail "the lint's report isn't FILE:LINE:COL: a string literal in a component: \"TEXT\" (use a message from messages/en.ts): $fx"
echo "ok: the app's strings come from its catalogue, and the lint catches each rule"
