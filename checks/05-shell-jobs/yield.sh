#!/usr/bin/env bash
# Gate 05: long jobs. A yield returns on time with the continue line; polls by offset rebuild a
# streaming job's output exactly; reads from any offset; out_of_bounds; and the truncation
# examples, as JSON and as text.
set -euo pipefail
source "$GATE_DIR/lib.sh"
trap jobs_cleanup EXIT
jobs_env
continue_re='^salsa: job (dev-ssh:j-[0-9a-f]{24}) is still running; continue with: salsa job (dev-ssh:j-[0-9a-f]{24}) --offset ([0-9]+)$'

# A yield: the output so far, exit 75 after about yield_ms, and one line saying how to continue.
t0=$(stamp)
cli a exec --yield-ms 500 dev-ssh -- 'echo start; sleep 3; echo end'
ms=$(ms_since "$t0")
want_rc a 75
[[ $(cat "$W/a.out") == start ]] || fail "the yield printed: $(cat "$W/a.out")"
((ms >= 450 && ms < 2000)) || fail "a 500 ms yield returned after $ms ms"
[[ $(wc -l <"$W/a.err") == 1 && $(cat "$W/a.err") =~ $continue_re ]] || fail "the continue line is: $(cat "$W/a.err")"
REF=${BASH_REMATCH[1]}
[[ ${BASH_REMATCH[2]} == "$REF" && ${BASH_REMATCH[3]} == 6 ]] || fail "the continue line is: $(cat "$W/a.err")"

# Polling from there waits for the end and prints only the rest.
cli b job --offset 6 --yield-ms 10000 "$REF"
want_rc b 0
[[ $(cat "$W/b.out") == end && ! -s $W/b.err ]] || fail "the poll printed: $(cat "$W/b.out") / $(cat "$W/b.err")"

# Reads of an ended job, from any offset, return at once.
cli c job --json "$REF"
jq -e '.status == "exited" and .exit_code == 0 and .offset == 0 and .next_offset == 10 and .head == "start\nend\n"' \
  "$W/c.out" >/dev/null || fail "reading from 0 gave $(cat "$W/c.out")"
cli d job --json --offset 3 "$REF"
jq -e '.offset == 3 and .head == "rt\nend\n"' "$W/d.out" >/dev/null || fail "reading from 3 gave $(cat "$W/d.out")"
cli e job --json --offset 10 "$REF"
jq -e '.offset == 10 and .next_offset == 10 and .head == "" and .tail == ""' "$W/e.out" >/dev/null ||
  fail "reading from the end gave $(cat "$W/e.out")"
cli f job --offset 11 "$REF"
want_rc f 125
grep -q '^salsa: out_of_bounds: ' "$W/f.err" || fail "an offset past the end printed $(cat "$W/f.err")"

# A poll's own yield, and a zero yield, on a running job.
cli g exec --json --yield-ms 0 dev-ssh -- 'sleep 3201'
REF2=$(jq -r .ref "$W/g.out")
t0=$(stamp)
cli h job --yield-ms 700 "$REF2"
ms=$(ms_since "$t0")
want_rc h 75
((ms >= 650 && ms < 2500)) || fail "a 700 ms poll returned after $ms ms"
t0=$(stamp)
cli i job --yield-ms 0 "$REF2"
ms=$(ms_since "$t0")
want_rc i 75
((ms < 1000)) || fail "a poll with yield 0 took $ms ms"
"$SALSA_BIN" job --signal KILL --yield-ms 3000 "$REF2" >/dev/null 2>&1 || true

# Polls by offset while the job streams rebuild its output exactly, with nothing twice.
cli j exec --json --yield-ms 200 dev-ssh -- 'for i in $(seq 1 10); do echo "line $i"; sleep 0.3; done'
want_rc j 75
REF3=$(jq -r .ref "$W/j.out")
jq -j .head "$W/j.out" >"$W/acc"
off=$(jq -r .next_offset "$W/j.out")
polls=0
while :; do
  cli p job --json --offset "$off" --yield-ms 400 "$REF3"
  [[ $RC == 0 || $RC == 75 ]] || fail "a poll exited $RC: $(cat "$W/p.err")"
  [[ $(jq -r .offset "$W/p.out") == "$off" ]] || fail "a poll from $off answered $(cat "$W/p.out")"
  jq -j .head "$W/p.out" >>"$W/acc"
  off=$(jq -r .next_offset "$W/p.out")
  polls=$((polls + 1))
  if [[ $(jq -r .status "$W/p.out") == exited ]]; then break; fi
  ((polls < 40)) || fail "the streaming job never ended"
done
seq 1 10 | sed 's/^/line /' >"$W/want"
cmp -s "$W/want" "$W/acc" || fail "polls by offset gave: $(cat "$W/acc")"
((polls >= 3)) || fail "the streaming job ended after $polls polls; want at least 3"

# Truncation: seq 1 100000 with 100 tokens.
cli k exec --json --max-output-tokens 100 dev-ssh -- 'seq 1 100000'
want_rc k 0
jq -e '.next_offset == 588895 and .omitted == {"from": 200, "to": 588695}' "$W/k.out" >/dev/null ||
  fail "seq 1 100000 with 100 tokens gave $(jq -c '{next_offset, omitted}' "$W/k.out")"
seq 1 100000 >"$W/seq.all"
head -c 200 "$W/seq.all" >"$W/head.want"
seq 1 100000 | tail -c 200 >"$W/tail.want"
jq -j .head "$W/k.out" >"$W/head.got"
jq -j .tail "$W/k.out" >"$W/tail.got"
cmp -s "$W/head.want" "$W/head.got" || fail "head isn't the first 200 bytes"
cmp -s "$W/tail.want" "$W/tail.got" || fail "tail isn't the last 200 bytes"

# …as text: head, the omission line on its own line, then tail.
cli l exec --max-output-tokens 100 dev-ssh -- 'seq 1 100000'
want_rc l 0
REF4=$(grep -o 'salsa job dev-ssh:j-[0-9a-f]\{24\}' "$W/l.out" | head -n 1 | cut -d' ' -f3)
[[ -n $REF4 ]] || fail "no omission line in the text output"
{
  cat "$W/head.want"
  if [[ $(tail -c 1 "$W/head.want" | od -An -tx1 | tr -d ' ') != 0a ]]; then echo; fi
  echo "[salsa: 588495 bytes omitted, offsets 200 to 588695; read them with: salsa job $REF4 --offset 200]"
  cat "$W/tail.want"
} >"$W/text.want"
cmp -s "$W/text.want" "$W/l.out" || fail "the text output isn't head, the omission line, then tail: $(diff "$W/text.want" "$W/l.out" | head -n 20)"
[[ ! -s $W/l.err ]] || fail "a finished, truncated job wrote to stderr: $(cat "$W/l.err")"

# Character boundaries: 1,000 euro signs with 25 tokens, and an invalid byte.
cli m exec --json --max-output-tokens 25 dev-ssh -- 'i=0; while [ $i -lt 1000 ]; do printf "\342\202\254"; i=$((i + 1)); done'
jq -e '([range(16)] | map("€") | join("")) as $e | .next_offset == 3000 and .omitted == {"from": 48, "to": 2952}
  and .head == $e and .tail == $e' "$W/m.out" >/dev/null || fail "the euro signs gave $(cat "$W/m.out")"
cli n exec --json dev-ssh -- 'printf "\377ok"'
jq -e '.next_offset == 3 and .head == "�ok"' "$W/n.out" >/dev/null || fail "an invalid byte gave $(cat "$W/n.out")"
echo ok
