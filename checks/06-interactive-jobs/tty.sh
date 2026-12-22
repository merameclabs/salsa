#!/usr/bin/env bash
# Gate 06: tty jobs and the screen view, against the fixture TUI (fixture-tui.sh): the size, the
# lines, the cursor and the alternate screen; keys, Ctrl-C and signals; the raw stream; the
# environment and the process tree; the request rules; and the CLI's --tty and --screen.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env
open_session
# The fixture has finished drawing once its cursor is at row 11, column 2 (it moves there last).
drawn='.screen.cursor.row == 11 and .screen.cursor.col == 2'

# 1. The fixture at 60x12: the size, every line, the cursor, the alternate screen, and the spool's
#    tty file. A screen view has no head or tail, and its offset is its next_offset.
run_job "$(jq -nc --arg c "$FIXTURE_CMD" '{cmd: $c, tty: true, cols: 60, rows: 12, login: false, view: "screen", yield_ms: 0}')"
[[ $ST == running ]] || fail "the fixture's shell_run gave $(cat "$RESP")"
jq -e '.screen.cols == 60 and .screen.rows == 12 and (.screen.lines | length) == 12 and .head == ""
  and .tail == "" and .omitted == null and .offset == .next_offset' "$RESP" >/dev/null ||
  fail "shell_run with view: screen gave $(cat "$RESP")"
[[ $(cat "$SPOOL/$J/tty" 2>&1) == "60 12" ]] || fail "the spool's tty file holds: $(cat "$SPOOL/$J/tty" 2>&1)"
screen_until 10 "$drawn and .screen.lines[7] == \"INT: 0 USR1: 0\""
want=$(jq -nc '{cols: 60, rows: 12, cursor: {row: 11, col: 2, visible: true}, alt_screen: true,
  lines: ["salsa fixture TUI", "", "    size 12 60", "", "日本語 wide", "", "last key: none",
          "INT: 0 USR1: 0", "", "padding test", "", ""]}')
jq -e --argjson w "$want" '.screen == $w and .status == "running" and .exit_code == null and .head == ""
  and .tail == "" and .omitted == null and .offset == .next_offset' "$RESP" >/dev/null ||
  fail "the fixture's result is $(jq -c . "$RESP"); want the screen $want"
size=$(wc -c <"$SPOOL/$J/out")
jq -e --argjson n "$size" '.next_offset == $n' "$RESP" >/dev/null ||
  fail "next_offset is $(jq .next_offset "$RESP"), but the spool's out has $size bytes"

# 2. Keys, Ctrl-C through the terminal, and signals to the process group.
write_job '{"chars":"x","yield_ms":0}'
screen_until 10 "$drawn and .screen.lines[6] == \"last key: 78\""
write_job '{"chars":"\u0003","yield_ms":0}'
screen_until 10 "$drawn and .screen.lines[7] == \"INT: 1 USR1: 0\""
write_job '{"signal":"USR1","yield_ms":0}'
screen_until 10 "$drawn and .screen.lines[7] == \"INT: 1 USR1: 1\""
write_job '{"signal":"INT","yield_ms":0}'
screen_until 10 "$drawn and .screen.lines[7] == \"INT: 2 USR1: 1\""

# 3. The rules: a tty job takes no eof, and a screen view takes no offset.
api POST "/sessions/$H/jobs/$J" '{"eof":true}'
expect 409 precondition_failed false
api POST "/sessions/$H/jobs/$J" '{"view":"screen","offset":0}'
expect 400 invalid_request false

# 4. The stream view of a tty job is the raw terminal output.
write_job '{"yield_ms":0}'
jq -e '.screen == null and (.head | contains("\u001b[?1049h")) and (.head | contains("salsa fixture TUI"))' \
  "$RESP" >/dev/null || fail "the tty job's stream view is $(jq -c . "$RESP")"

# 5. q: the fixture leaves the alternate screen, prints bye and exits 3.
write_job '{"chars":"q","view":"screen","yield_ms":10000}'
want=$(jq -nc '{cols: 60, rows: 12, cursor: {row: 1, col: 0, visible: true}, alt_screen: false,
  lines: (["bye"] + [range(11) | ""])}')
jq -e --argjson w "$want" '.status == "exited" and .exit_code == 3 and .screen == $w' "$RESP" >/dev/null ||
  fail "after q the result is $(jq -c . "$RESP"); want exit 3 and the screen $want"

# 6. The default size and the environment: TERM is xterm-256color, and gate 05's non-interactive
#    prefix isn't set. Output passes through the terminal (\n becomes \r\n).
run_job "$(jq -nc --arg c 'stty size; printf "%s|%s|%s|%s|%s\n" "$TERM" "${NO_COLOR-unset}" "${PAGER-unset}" "${DEBIAN_FRONTEND-unset}" "$SALSA_JOB"' \
  '{cmd: $c, tty: true, login: false}')"
jq -e --arg j "$J" '.status == "exited" and .exit_code == 0 and .screen == null
  and .head == "24 80\r\nxterm-256color|unset|unset|unset|\($j)\r\n"' "$RESP" >/dev/null ||
  fail "the tty job's size and environment: $(jq -c . "$RESP")"

# 7. The command leads its own session and process group, on its terminal. Ctrl-C ends it with
#    130, as INT to its process group does; a timeout sends TERM.
run_job '{"cmd":"sleep 600","tty":true,"login":false,"yield_ms":0}'
wait_for 5 tty_leader "$J" >/dev/null || fail "no process of job $J leads a session on a terminal"
leader=$(tty_leader "$J")
[[ $(stat_field "$leader" 3) == "$leader" ]] || fail "job $J's leader $leader doesn't lead its process group"
write_job '{"chars":"\u0003","yield_ms":5000}'
jq -e '.status == "exited" and .exit_code == 130' "$RESP" >/dev/null || fail "Ctrl-C gave $(jq -c . "$RESP")"
run_job '{"cmd":"sleep 600","tty":true,"login":false,"yield_ms":0}'
wait_for 5 tty_leader "$J" >/dev/null || fail "job $J never started"
write_job '{"signal":"INT","yield_ms":5000}'
jq -e '.status == "exited" and .exit_code == 130' "$RESP" >/dev/null || fail "INT gave $(jq -c . "$RESP")"
run_job '{"cmd":"sleep 600","tty":true,"login":false,"timeout_ms":1000,"yield_ms":10000}'
jq -e '.status == "exited" and .exit_code == 143 and .timed_out == true' "$RESP" >/dev/null ||
  fail "a tty job's timeout gave $(jq -c . "$RESP")"

# 8. view: screen and cols/rows need a tty job.
api POST "/sessions/$H/jobs" '{"cmd":"true","view":"screen"}'
expect 400 invalid_request false
api POST "/sessions/$H/jobs" '{"cmd":"true","cols":80}'
expect 400 invalid_request false
run_job '{"cmd":"sleep 30","login":false,"yield_ms":0}'
api POST "/sessions/$H/jobs/$J" '{"view":"screen"}'
expect 409 precondition_failed false
write_job '{"signal":"KILL","yield_ms":5000}'

# 9. The CLI: salsa exec --tty prints the screen and the continue line; salsa job --screen goes on.
cli a exec --tty --cols 60 --rows 12 --no-login --yield-ms 2000 dev-ssh -- sh "$FIXTURE"
want_rc a 75
printf -v want '%s\n' "salsa fixture TUI" "" "    size 12 60" "" "日本語 wide" "" "last key: none" \
  "INT: 0 USR1: 0" "" "padding test"
[[ "$(cat "$W/a.out"; echo .)" == "$want." ]] || fail "salsa exec --tty printed: $(cat -A "$W/a.out")"
re='^salsa: job (dev-ssh:j-[0-9a-f]{24}) is still running; continue with: salsa job dev-ssh:j-[0-9a-f]{24} --screen$'
[[ $(cat "$W/a.err") =~ $re ]] || fail "salsa exec --tty's stderr: $(cat "$W/a.err")"
REF=${BASH_REMATCH[1]}
[[ $(cat "$W/a.err") == "salsa: job $REF is still running; continue with: salsa job $REF --screen" ]] ||
  fail "the continue line names another job: $(cat "$W/a.err")"
cli b job --json --screen --chars x --yield-ms 1000 "$REF"
want_rc b 75
jq -e --arg r "$REF" '(keys == ["exit_code", "head", "job", "next_offset", "offset", "omitted", "ref", "screen", "status", "tail", "timed_out", "withheld"])
  and .ref == $r and .screen.lines[6] == "last key: 78"' "$W/b.out" >/dev/null ||
  fail "salsa job --json --screen gave $(cat "$W/b.out")"
cli c job --screen --chars q --yield-ms 10000 "$REF"
want_rc c 3
[[ "$(cat "$W/c.out"; echo .)" == "bye
." ]] || fail "salsa job --screen printed: $(cat -A "$W/c.out")"
[[ ! -s $W/c.err ]] || fail "an exited job's stderr: $(cat "$W/c.err")"
cli d exec --cols 80 dev-ssh -- true
want_rc d 125
[[ $(cat "$W/d.err") == "salsa: invalid_request: "* ]] || fail "--cols without --tty: $(cat "$W/d.err")"
echo ok
