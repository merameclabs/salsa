#!/usr/bin/env bash
# The lab's hour under the ack floor (ack-floor-hour-lab.sh and ack-floor-hour.py), for half a
# minute without the lab: so that what the scripts do with a run is known before a Windows host is
# paid for one. The host is FreeRDP's shadow server, and the workload three xterms on its X screen:
# one prints ten lines a second, one is the Pause button (a click on it stops and starts the first)
# and one, in the screen's bottom 40 px where Windows has its taskbar, the clock.
#
# 1. As the lab's README has it, on a state directory made as the lab's matrix makes one (`salsa target
#    add`, `salsa secret set`): the run passes with every observe's picture new, ends
#    `ack-floor-hour-lab: ok`, and keeps its pictures and the server's stderr beside the state
#    directory, which it never wrote to: the server ran on a copy in RAM.
# 2. The same with a salsa-dev that gets no token for one call in the middle (what a store on a
#    stalled disk answers): the run goes on to its end, prints `measured:` with that one observe
#    failed and the later ones made, and fails with the call's error; the state it ran on is kept.
# 3. Two minutes, whose server is killed after three observes: each observe from then on is a
#    problem (no traceback ends the run), and after 20 of them, a minute, the run takes the session
#    for gone, ends there with what it measured, and fails.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
WORKLOAD=()
cleanup_hour() {
  local p
  for p in "${WORKLOAD[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  cleanup43
}
trap cleanup_hour EXIT

rdp_start R
PAUSED=$W/paused
xt() { # GEOMETRY SCRIPT ARGS...: an xterm on the shadow server's screen that runs bash -c SCRIPT
  local geometry=$1
  shift
  env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="$R_DISPLAY" \
    xterm -geometry "$geometry" -e bash --noprofile --norc -c "$@" >/dev/null 2>&1 &
  WORKLOAD+=($!)
}
# wall clock: the time is printed only so that each line differs; nothing reads it.
xt 30x6+520+300 'while :; do [[ -e $0 ]] || date +%s.%N; sleep 0.1; done' "$PAUSED"
# The button: xterm reports a press as six bytes (X10 mouse reporting), and each one toggles.
xt 12x2+600+500 'stty -icanon -echo; printf "\e[?9h\e[?25lPause"
  while IFS= read -rn6 _; do
    if [[ -e $0 ]]; then rm -f "$0"; printf "\rPause "; else : >"$0"; printf "\rResume"; fi
  done' "$PAUSED"
# wall clock: it is the clock, whose changes ack-floor-hour.py compares with the wall clock's minutes.
xt 5x1+900+740 'printf "\e[?25l"; while :; do printf "\r%s" "$(date +%H:%M)"; sleep 0.2; done'
PAUSE=636,513 # a point on the button

# A state directory as the lab's interop matrix leaves one.
LAB=$W/lab
mkdir "$LAB"
"$SALSA_BIN" target add dev-rdp --kind rdp --host 127.0.0.1 --port "$R_PORT" --user "$R_USER" \
  --password-ref dev-rdp-pw --auth ntlm --cert-sha256 "$R_CERT" --state-dir "$LAB/state" --replace >/dev/null ||
  fail "salsa target add on a new state directory"
printf '%s' "$R_PASSWORD" | "$SALSA_BIN" secret set dev-rdp-pw --target dev-rdp --state-dir "$LAB/state" --replace >/dev/null ||
  fail "salsa secret set"
listing() { (cd "$LAB/state" && find . -type f -exec sha256sum {} + | sort -k 2); }
listing >"$W/state.before"

hour() { # NAME MINUTES ENV...: ack-floor-hour-lab.sh; stdout in $W/NAME.out, stderr in $W/NAME.err, status RC
  local name=$1 minutes=$2
  shift 2
  RC=0
  env "$@" bash "$REPO_ROOT/checks/desktop/ack-floor-hour-lab.sh" "$LAB/state" dev-rdp "$minutes" --pause "$PAUSE" \
    >"$W/$name.out" 2>"$W/$name.err" || RC=$?
}
observes() { # N OUT: true once OUT's ticks.jsonl has N lines
  [[ -f $2/ticks.jsonl && $(wc -l <"$2/ticks.jsonl") -ge $1 ]]
}
measured() { sed -n 's/^measured: //p' "$W/$1.out"; }

hour pass 0.5 FLOOR_OUT="$LAB/floor-hour"
[[ $RC == 0 ]] || fail "half a minute under the floor exited $RC: $(tail -c 2500 "$W/pass.err")"
[[ $(tail -n 1 "$W/pass.out") == "ack-floor-hour-lab: ok" ]] || fail "the run's last line: $(tail -n 1 "$W/pass.out")"
measured pass | jq -e '.observes == 11 and .observes_failed == 0 and .same_as_3s_before == 0 and .pacing == {"floor": 1}
  and .small_cache == true and .act_settle.settled == true and .act_settle.changed == true' >/dev/null ||
  fail "the run measured $(measured pass)"
grep -q '^ok: the workload was seen moving [0-9.]* s after the open settled' "$W/pass.out" ||
  fail "the run doesn't say when its workload was seen moving: $(cat "$W/pass.out")"
[[ $(wc -l <"$LAB/floor-hour/ticks.jsonl") == 11 && -s $LAB/floor-hour/first.png && -s $LAB/floor-hour/serve.stderr ]] ||
  fail "the run kept $(command ls "$LAB/floor-hour") in its out directory"
listing | cmp -s - "$W/state.before" || fail "the run wrote to the state directory it was given: $(listing | diff - "$W/state.before")"
[[ ! -e $LAB/floor-hour/state ]] || fail "a run that passed kept its state"
echo "ok: half a minute as the lab's README runs the hour: $(measured pass | jq -c '{observes, same_as_3s_before, floor_acks_per_s, host_frames_per_s}'); the state directory untouched, the pictures beside it"

# A salsa-dev that gets no token while $W/no-token exists: for one observe, once three are made.
cat >"$W/salsa-dev" <<EOF
#!/usr/bin/env bash
if [[ \$1 == agent && \$2 == headers && -e $W/no-token ]]; then
  echo 'salsa-dev: the token request answered HTTP 500: {"error":"server_error","error_description":"the store failed"}' >&2
  exit 1
fi
exec "$DEV" "\$@"
EOF
chmod +x "$W/salsa-dev"
(
  wait_for 60 observes 3 "$LAB/floor-hour-2"
  : >"$W/no-token"
  wait_for 30 grep -q '"failed": true' "$LAB/floor-hour-2/ticks.jsonl"
  rm -f "$W/no-token"
) &
hour refused 0.5 FLOOR_OUT="$LAB/floor-hour-2" SALSA_DEV_BIN="$W/salsa-dev"
wait $! || fail "the run made no three observes, or none failed while salsa-dev got no token: $(tail -c 1500 "$W/refused.err")"
[[ $RC == 1 ]] || fail "a run with a failed observe exited $RC: $(tail -c 1500 "$W/refused.err")"
measured refused | jq -e '.observes == 11 and .observes_failed == 1 and .same_as_3s_before == 0
  and .act_settle.settled == true' >/dev/null || fail "a run with a failed observe measured '$(measured refused)'"
grep -q '^FAIL: observe [0-9]*: mcp21.py: salsa-dev agent headers exited 1: .*the store failed' "$W/refused.err" ||
  fail "a run with a failed observe doesn't end with the call's error: $(tail -c 1500 "$W/refused.err")"
[[ $(grep -c '^FAIL: observe' "$W/refused.err") == 1 ]] || fail "one failed observe gave: $(grep '^FAIL' "$W/refused.err")"
jq -se '(map(select(.failed)) | length) == 1 and (.[-1].failed | not) and (.[-1].i == 10)' "$LAB/floor-hour-2/ticks.jsonl" >/dev/null ||
  fail "the ticks of a run with a failed observe: $(cat "$LAB/floor-hour-2/ticks.jsonl")"
[[ -s $LAB/floor-hour-2/state/salsa.db ]] || fail "a failed run didn't keep the state it ran on"
listing | cmp -s - "$W/state.before" || fail "the failed run wrote to the state directory it was given"
echo "ok: an observe with no token is one problem of the run, which goes on to its end: $(measured refused | jq -c '{observes, observes_failed}')"

# A salsa that leaves its pid behind when it serves, for the kill.
cat >"$W/salsa" <<EOF
#!/usr/bin/env bash
[[ \$1 != serve ]] || echo \$\$ >"$W/serve.pid"
exec "$SALSA_BIN" "\$@"
EOF
chmod +x "$W/salsa"
(
  wait_for 60 observes 3 "$LAB/floor-hour-3"
  kill -KILL "$(cat "$W/serve.pid")"
) &
hour gone 2 FLOOR_OUT="$LAB/floor-hour-3" SALSA_BIN="$W/salsa"
wait $! || fail "the run made no three observes for its server to be killed after: $(tail -c 1500 "$W/gone.err")"
[[ $RC == 1 ]] || fail "a run whose server was killed exited $RC: $(tail -c 1500 "$W/gone.err")"
! grep -q Traceback "$W/gone.err" || fail "a run whose server was killed ended in a traceback: $(tail -c 2500 "$W/gone.err")"
measured gone | jq -e '.observes_failed == 20 and .observes >= 23 and .observes < 41 and .minutes < 1.9' >/dev/null ||
  fail "a run whose server was killed measured '$(measured gone)'"
grep -q '^FAIL: observe [0-9]*: the last 20 observes failed: the session is taken for gone' "$W/gone.err" ||
  fail "a run whose server was killed doesn't say its session is gone: $(grep '^FAIL' "$W/gone.err" | tail -n 4)"
echo "ok: a run whose server is killed counts each observe after it, and ends a minute later: $(measured gone | jq -c '{minutes, observes, observes_failed}')"
