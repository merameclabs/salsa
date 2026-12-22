#!/usr/bin/env bash
# Gate 06: real TUIs in tty jobs. htop draws its meters and function bar, and keys reach it (t
# toggles the tree view, q quits); vim takes typed text and :wq writes the file.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env
open_session

# htop at the default 80x24.
run_job '{"cmd":"htop","tty":true,"login":false,"yield_ms":0}'
screen_until 15 '(.screen.lines[23] | startswith("F1Help")) and (.screen.lines[23] | contains("F5Tree"))
  and any(.screen.lines[]; contains("Load average"))'
write_job '{"chars":"t","yield_ms":0}'
screen_until 10 '.screen.lines[23] | contains("F5List")'
write_job '{"chars":"q","view":"screen","yield_ms":10000}'
jq -e '.status == "exited" and .exit_code == 0 and .screen.alt_screen == false' "$RESP" >/dev/null ||
  fail "htop after q: $(jq -c . "$RESP")"

# vim: insert text, see the mode line, write the file.
run_job "$(jq -nc --arg c "vim -u NONE -N -i NONE $W/vim.txt" '{cmd: $c, tty: true, login: false, yield_ms: 0}')"
screen_until 15 '.screen.lines[1] == "~"'
write_job '{"chars":"ihello from salsa","yield_ms":0}'
screen_until 10 '.screen.lines[0] == "hello from salsa" and (.screen.lines[23] | contains("-- INSERT --"))'
write_job '{"chars":"\u001b:wq\r","yield_ms":10000}'
jq -e '.status == "exited" and .exit_code == 0' "$RESP" >/dev/null || fail "vim after :wq: $(jq -c . "$RESP")"
[[ $(cat "$W/vim.txt") == "hello from salsa" ]] || fail "vim wrote: $(cat -A "$W/vim.txt")"
echo ok
