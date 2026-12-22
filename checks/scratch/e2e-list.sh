#!/usr/bin/env bash
# The e2e suite's list a check run makes once (gate 00's e2e-list.sh), which every gate's
# `e2e.required` line greps for its gate's titles, on a web/ of its own whose `e2e` script is a
# stand-in for Playwright's `--list` (it counts its calls, and takes a moment, as listing does):
# - two lines of one run, side by side, list once, and both read that list;
# - a spec file renamed fails the line that names it, with its message as it was, and not a line
#   that doesn't;
# - a list that fails fails the line ("playwright --list failed") and is not kept: the next line
#   of the run lists again;
# - by hand (no run directory) a line lists for itself and leaves nothing; GATE_E2E_LIST
#   (tools/checks/line --plan's) names the file the lines share instead of the run's;
# - every gate's e2e-required.sh lists through it, none for itself.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
real=${REPO_ROOT:?}
W=$(mktemp -d "${GATE_TMP:?}/e2e-list.XXXXXX")
R=$W/root
mkdir -p "$R/web" "$R/checks/00-walking-skeleton"
cp "$real/checks/00-walking-skeleton/e2e-list.sh" "$R/checks/00-walking-skeleton/"
# Two gates' lines as they are: 01's names titles anywhere, 11's in passkeys.spec.ts.
for p in 01-ssh-terminal 11-passkeys-and-lan; do
  mkdir -p "$R/checks/$p"
  cp "$real/checks/$p/e2e-required.sh" "$R/checks/$p/"
done
cat >"$R/web/package.json" <<'EOF'
{"scripts": {"e2e": "bash ./list.sh"}}
EOF
cat >"$R/web/list.sh" <<EOF
[ "\$*" = "--list" ] || { echo "list.sh: called with '\$*'" >&2; exit 2; }
echo call >>"$W/calls"
sleep 0.2
[ -e "$W/slow" ] && sleep 2
[ -e "$W/broken" ] && { echo "Error: no such file passkeys.spec.ts" >&2; exit 1; }
cat "$W/suite.txt"
EOF
suite() { # the suite's list, with passkeys.spec.ts named $1
  cat >"$W/suite.txt" <<EOF
Listing tests:
  [chromium] › terminal.spec.ts:10:3 › lists the configured targets
  [chromium] › terminal.spec.ts:20:3 › runs a command and shows its output
  [chromium] › terminal.spec.ts:30:3 › resizes the remote pty
  [chromium] › terminal.spec.ts:40:3 › shows the exit status when the shell exits
  [chromium] › terminal.spec.ts:50:3 › reports a host key mismatch
  [chromium] › $1:10:3 › registers a passkey and signs in with it alone
  [chromium] › $1:20:3 › lists passkeys and removes one, which then can't sign in
  [chromium] › $1:30:3 › a passkey sign-in can't be replayed
  [chromium] › $1:40:3 › another user can't remove someone's passkey
  [chromium] › $1:50:3 › dev mode offers no passkeys
Total: 10 tests in 2 files
EOF
}
calls() { wc -l <"$W/calls" 2>/dev/null || echo 0; }
# line GATE RUN [ENV…]: the gate's e2e-required.sh as its line runs it (cwd the root), in the
# run directory RUN ('' for none: by hand). Its output in $W/GATE.log; its exit in $W/GATE.rc.
line() {
  local p=$1 run=$2
  shift 2
  local rc=0
  (cd "$R" && env -u GATE_RUN_DIR -u GATE_E2E_LIST REPO_ROOT="$R" ${run:+GATE_RUN_DIR=$run} "$@" \
    bash "checks/$p/e2e-required.sh") >"$W/$p.log" 2>&1 || rc=$?
  echo "$rc" >"$W/$p.rc"
}
rc() { cat "$W/$1.rc"; }
P1=01-ssh-terminal P11=11-passkeys-and-lan

# --- Two lines of one run, side by side, list once --------------------------------------------------------
suite passkeys.spec.ts
mkdir "$W/run1"
line $P1 "$W/run1" &
a=$!
line $P11 "$W/run1" &
b=$!
wait $a $b
[[ $(rc $P1) == 0 && $(rc $P11) == 0 ]] || fail "two lines of one run: $(cat "$W/$P1.log" "$W/$P11.log")"
[[ $(tail -n 1 "$W/$P1.log") == ok && $(tail -n 1 "$W/$P11.log") == ok ]] || fail "a line's last word isn't ok"
# The stand-in lists for 0.2 s: the line that waited for it says so only past a second.
! grep -q 'waited' "$W/$P1.log" "$W/$P11.log" || fail "a line said it waited, under a second: $(cat "$W/$P1.log" "$W/$P11.log")"
(($(calls) == 1)) || fail "two lines of one run listed the suite $(calls) times, want once"
cmp -s "$W/run1/e2e-list.txt" "$W/suite.txt" || fail "the run's list isn't what the suite printed"
line $P11 "$W/run1"
[[ $(rc $P11) == 0 ]] && (($(calls) == 1)) || fail "a line's second try in the run listed again, or failed"

# A line that waits a second or more for another's list says so in its log (the stand-in lists for
# 2 s more, from before the second line starts).
mkdir "$W/run1b"
touch "$W/slow"
line $P1 "$W/run1b" &
a=$!
timeout 20 bash -c 'until [[ -e $0 ]]; do sleep 0.02; done' "$W/run1b/e2e-list.txt.new" || fail "the slow list never started"
line $P11 "$W/run1b"
wait $a
rm "$W/slow"
[[ $(rc $P1) == 0 && $(rc $P11) == 0 ]] || fail "a slow list: $(cat "$W/$P1.log" "$W/$P11.log")"
grep -qE "^waited [0-9]+\.[0-9] s for the run's e2e list, which another line was making$" "$W/$P11.log" ||
  fail "the line that waited a second for the list doesn't say so: $(cat "$W/$P11.log")"
! grep -q waited "$W/$P1.log" || fail "the line that made the list says it waited"

# --- A spec file renamed fails the line that names it -----------------------------------------------------
suite passkey-login.spec.ts
mkdir "$W/run2"
line $P11 "$W/run2"
line $P1 "$W/run2"
[[ $(rc $P11) == 1 ]] || fail "a renamed spec file: gate 11's line exited $(rc $P11), want 1"
[[ $(cat "$W/$P11.log") == "FAIL: no Playwright test titled 'registers a passkey and signs in with it alone' in passkeys.spec.ts" ]] ||
  fail "a renamed spec file: gate 11's line said $(cat "$W/$P11.log")"
[[ $(rc $P1) == 0 ]] || fail "a renamed spec file failed gate 01's line, which doesn't name it: $(cat "$W/$P1.log")"
(($(calls) == 3)) || fail "a second run listed $(($(calls) - 2)) times, want once"

# --- A list that fails fails the line, and is not kept ----------------------------------------------------
suite passkeys.spec.ts
mkdir "$W/run3"
touch "$W/broken"
line $P1 "$W/run3"
[[ $(rc $P1) == 1 ]] || fail "a list that failed: the line exited $(rc $P1), want 1"
grep -qxF 'FAIL: playwright --list failed' "$W/$P1.log" || fail "a list that failed: the line said $(cat "$W/$P1.log")"
grep -qF 'Error: no such file passkeys.spec.ts' "$W/$P1.log" || fail "a list that failed: Playwright's error isn't in the log"
[[ ! -e $W/run3/e2e-list.txt && ! -e $W/run3/e2e-list.txt.new ]] || fail "a list that failed left a list in the run"
rm "$W/broken"
before=$(calls)
line $P11 "$W/run3"
[[ $(rc $P11) == 0 ]] && (($(calls) == before + 1)) || fail "after a list that failed, the next line didn't list again and pass"

# --- By hand, and GATE_E2E_LIST ---------------------------------------------------------------------------
before=$(calls)
line $P1 ""
line $P11 ""
[[ $(rc $P1) == 0 && $(rc $P11) == 0 ]] || fail "by hand: $(cat "$W/$P1.log" "$W/$P11.log")"
(($(calls) == before + 2)) || fail "by hand, each line didn't list for itself"
[[ -z $(find "$R" -name 'e2e-list.txt*') ]] || fail "by hand, a line left a list behind"
before=$(calls)
mkdir "$W/plan" "$W/own1" "$W/own11"
line $P1 "$W/own1" GATE_E2E_LIST="$W/plan/e2e-list.txt"
line $P11 "$W/own11" GATE_E2E_LIST="$W/plan/e2e-list.txt"
[[ $(rc $P1) == 0 && $(rc $P11) == 0 ]] && (($(calls) == before + 1)) ||
  fail "two lines with run directories of their own and one GATE_E2E_LIST didn't list once"
[[ -s $W/plan/e2e-list.txt && ! -e $W/own1/e2e-list.txt ]] || fail "GATE_E2E_LIST isn't where the list is"

# --- Every gate's line lists through it -------------------------------------------------------------------
own=$(git -C "$real" grep -lE 'e2e -- --list|playwright test --list' -- 'checks/[0-9][0-9]-*/*.sh' |
  grep -v '^checks/00-walking-skeleton/e2e-list.sh$' || true)
[[ -z $own ]] || fail "these list the e2e suite for themselves, not through gate 00's e2e-list.sh: $own"
n=$(git -C "$real" grep -lF 'checks/00-walking-skeleton/e2e-list.sh' -- 'checks/[0-9][0-9]-*/e2e-required.sh' | wc -l)
((n >= 42)) || fail "only $n gates' e2e-required.sh list through e2e-list.sh"
echo "ok: one list a run, read by every line of it"
