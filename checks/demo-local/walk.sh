#!/usr/bin/env bash
# The local demo (tools/demo-local/demo-local.sh, `just demo-local`), walked as README.md's
# "Development" and docs/guides/agents.md say it: each `just demo-local` command they give, on the
# release binaries.
# - They name the recipe's commands, and the script takes each one's flags.
# - Started, it prints `Open URL` last, and the app's API (no sign-in) lists self-ssh, self-vnc and
#   self-rdp. A second run while it goes says so (exit 3), and leaves it alone.
# - On the fake vendor (tools/harness/agent-run), an agent's task ends `done` on self-ssh (a shell
#   in the demo's home), on self-vnc and on self-rdp (a click in the desktop's terminal and typed
#   keys, which write a file there). An API key in the demo's environment reaches no target's
#   process. An agent's click on the desktop bar's Terminal and Browser buttons opens that window,
#   over VNC and over RDP, as the welcome page and the agents' guide say.
# - SIGINT to its process group (Ctrl-C) stops it (exit 0), with no process of its left (the bar's
#   windows, and programs an agent left running detached in self-ssh and on the desktop, too) and
#   its lock gone. Ctrl-C typed on a terminal while it starts stops it too, exit 0 and no error. A second start, with --confirm, needs no step by hand: there an agent's command, and its
#   click on the desktop, wait for the person's Confirm. Killed with SIGKILL, the next start stops
#   what it left, with no step by hand either.
# shellcheck disable=SC2016  # jq filters, with jq's own $variables, in single quotes
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
SALSA=${SALSA_BIN:-$REPO_ROOT/target/release/salsa}
DEV=${SALSA_DEV_BIN:-$REPO_ROOT/target/release/salsa-dev}
SCRIPT=$REPO_ROOT/tools/demo-local/demo-local.sh
AGENT_RUN=$REPO_ROOT/tools/harness/agent-run
W=$(mktemp -d "${GATE_TMP:-/tmp}/demo-local.XXXXXX")
DIR=$W/demo
# Held for the demo's salsa serve, which takes it over (gate 00's held_port).
PORT=$(held_port)
export SALSA_HELD_PORT=$PORT
URL=https://127.0.0.1:$PORT
# A key in the demo's environment, as a person puts one there (it sets up a provider from it): no
# target may see it. None of the person's own vendor variables, or their providers.env, is read.
CANARY=sk-ant-demo-local-canary-$RANDOM$RANDOM
unset ANTHROPIC_API_KEY ANTHROPIC_BASE_URL ANTHROPIC_MODEL ANTHROPIC_CA_FILE OPENAI_API_KEY OPENAI_BASE_URL OPENAI_MODEL OPENAI_CA_FILE GEMINI_API_KEY GEMINI_BASE_URL GEMINI_MODEL GEMINI_CA_FILE
export XDG_CONFIG_HOME=$W/config
DEMO_PID=""

stop_demo() { # stops the demo's process group, if it runs
  [[ -n $DEMO_PID ]] || return 0
  kill -INT -- "-$DEMO_PID" 2>/dev/null || true
  for ((i = 0; i < 200; i++)); do alive "$DEMO_PID" || break; sleep 0.1; done
  kill -KILL -- "-$DEMO_PID" 2>/dev/null || true
  DEMO_PID=""
}
trap stop_demo EXIT

[[ -x $SALSA && -x $DEV ]] || fail "the release binaries are missing (the build.release check builds them)"

# 1. What the development recipes say: their commands, each a recipe's, with flags the script takes.
for doc in docs/dev-recipes.md docs/guides/agents.md; do
  mapfile -t commands < <(grep -oE '^ *just demo-local( --[a-z-]+)*' "$REPO_ROOT/$doc" | sed 's/^ *//' | sort -u)
  [[ ${commands[*]} == "just demo-local just demo-local --confirm" ]] ||
    fail "$doc's demo-local commands are '${commands[*]}', want 'just demo-local' and 'just demo-local --confirm'"
  for c in self-ssh self-vnc self-rdp Ctrl-C 'ssh -N -L' 'Agents, LLM providers'; do
    tr '\n' ' ' <"$REPO_ROOT/$doc" | tr -s ' ' | grep -qF -- "$c" || fail "$doc says nothing of $c"
  done
done
grep -qE '^demo-local \*flags:' "$REPO_ROOT/justfile" || fail "the justfile has no demo-local recipe"
for c in "${commands[@]}"; do
  read -ra flags <<<"${c#just demo-local}"
  "$SCRIPT" --check --dir "$W/none" "${flags[@]}" || fail "the script refuses '$c''s flags"
done
rc=0
"$SCRIPT" --check --dir "$W/none" --no-such-flag 2>"$W/usage" || rc=$?
[[ $rc == 2 ]] || fail "an unknown flag exits $rc, want 2"
# The person typed `just demo-local --no-such-flag`: the usage they read is the recipe's.
grep -qxF 'demo-local: no such flag: --no-such-flag' "$W/usage" && grep -qxF 'usage: just demo-local [--confirm]' "$W/usage" ||
  fail "an unknown flag says: $(cat "$W/usage")"

# start_demo FLAG...: starts it in a process group of its own, as a terminal's foreground job is
# (job control: a background job of a shell without it ignores SIGINT, which it then can't trap),
# and waits for its last line.
set -m
start_demo() {
  : >"$W/out"
  ANTHROPIC_API_KEY="$CANARY" "$SCRIPT" --bin "$SALSA" --dev-bin "$DEV" --dir "$DIR" --port "$PORT" "$@" \
    >"$W/out" 2>"$W/err" </dev/null &
  DEMO_PID=$!
  local deadline=$(($(mono_ms) + 120000))
  until grep -qxF "Open $URL" "$W/out"; do
    alive "$DEMO_PID" || fail "demo-local exited before its Open line: $(tail -c 1500 "$W/err") $(tail -c 600 "$W/out")"
    (($(mono_ms) < deadline)) || fail "no Open line within 120 s: $(tail -c 1500 "$W/err")"
    sleep 0.2
  done
  [[ $(tail -n 1 "$W/out") == "Open $URL" ]] || fail "the Open line isn't the last: $(tail -c 600 "$W/out")"
  grep -q '^What an agent reaches: these run as you' "$W/out" || fail "it doesn't say what an agent reaches: $(cat "$W/out")"
}
api() { # METHOD PATH [BODY]: the dev server's API, as the page calls it
  local args=(-sS -k -X "$1" -H 'Sec-Fetch-Site: same-origin')
  if [[ -n ${3:-} ]]; then args+=(-H 'Content-Type: application/json' --data-binary "$3"); fi
  curl "${args[@]}" "$URL/api/v1$2"
}
wait_file() { # FILE TEXT: waits up to 30 s for FILE to hold TEXT
  local deadline=$(($(mono_ms) + 30000))
  until grep -qF -- "$2" "$1" 2>/dev/null; do
    (($(mono_ms) < deadline)) || fail "$1 doesn't hold $2 within 30 s"
    sleep 0.2
  done
}
# run_done NAME TARGET TASK STEP...: an agent's task on the fake vendor, followed to `done`.
run_done() {
  local name=$1 target=$2 task=$3
  shift 3
  "$AGENT_RUN" "$target" "$task" --url "$URL" --wait 120 -- "$@" >"$W/$name.json" 2>"$W/$name.err" ||
    fail "agent-run on $target failed: $(tail -c 1500 "$W/$name.err")"
  jq -e '.state == "done"' "$W/$name.json" >/dev/null || fail "the run on $target ended $(jq -c . "$W/$name.json")"
  "$AGENT_RUN" --stop "$W/$name.json" --url "$URL" --rm >/dev/null 2>"$W/$name.stop" || fail "agent-run --stop on $name failed: $(tail -c 800 "$W/$name.stop")"
}
# The desktop's terminal: the testenv's xterm, at the top left under its title bar. The click is a
# turn of its own, before the keys, as a model's is (it looks between): the window manager gives the
# terminal the focus on the click, and a key sent with the click can reach the window that had it.
CLICK=(click 150 200 + screenshot)

# 2. Ctrl-C typed on a terminal while it starts (the desktop up, the browser's window awaited): the
# terminal's SIGINT reaches the script, whatever runs in its foreground, and it stops as it does
# once started: exit 0, no error line, nothing of its left, no lock.
python3 -I "$REPO_ROOT/checks/demo-local/ctrl_c.py" --after "$DIR/logs/browser.out" --out "$W/startup.tty" --deadline 120 -- \
  "$SCRIPT" --bin "$SALSA" --dev-bin "$DEV" --dir "$DIR" --port "$PORT" >"$W/startup.rc" ||
  fail "Ctrl-C while it starts: $(tail -c 1500 "$W/startup.tty")"
[[ $(cat "$W/startup.rc") == 0 ]] || fail "Ctrl-C while it starts exited $(cat "$W/startup.rc"), want 0: $(tail -c 1500 "$W/startup.tty")"
! grep -q 'exited\|demo-local: line' "$W/startup.tty" || fail "Ctrl-C while it starts printed an error: $(tail -c 1500 "$W/startup.tty")"
left=$(grep -lzxF "SALSA_DEMO_LOCAL=$DIR" /proc/[0-9]*/environ 2>/dev/null || true)
[[ -z $left ]] || fail "processes of the demo's outlived a Ctrl-C while it started: $left"
[[ ! -e $DIR/demo-local.pid ]] || fail "its lock outlived a Ctrl-C while it started"

# 3. Started: the three targets, with no sign-in.
start_demo
api GET /targets >"$W/targets.json"
jq -e '[.items[].name] | sort == ["self-rdp", "self-ssh", "self-vnc"]' "$W/targets.json" >/dev/null ||
  fail "the app's targets: $(head -c 800 "$W/targets.json")"
jq -e '.confirm == false and .home == "'"$DIR/home"'"' "$DIR/demo.json" >/dev/null || fail "demo.json: $(cat "$DIR/demo.json")"
[[ $(stat -c %a "$DIR") == 700 ]] || fail "the demo's directory is $(stat -c %a "$DIR"), want 700: only the person reads its logs and files"
# The desktop has its window manager, and the browser's window with the demo's page.
for p in jwm browser; do
  alive "$(jq -r ".pids.$p" "$DIR/demo.json")" || fail "the desktop's $p isn't running: $(tail -c 800 "$DIR/logs/$p.err")"
done
DISPLAY=$(jq -r .display "$DIR/demo.json") xdotool search --onlyvisible --name "local demo" >/dev/null ||
  fail "the desktop shows no browser window with the demo's page: $(tail -c 800 "$DIR/logs/browser.err")"

# 4. A second run while it goes: refused, and the first goes on.
rc=0
"$SCRIPT" --bin "$SALSA" --dev-bin "$DEV" --dir "$DIR" --port "$PORT" >"$W/second.out" 2>"$W/second.err" </dev/null || rc=$?
[[ $rc == 3 ]] || fail "a second run exited $rc, want 3: $(cat "$W/second.err")"
grep -q "already running (pid $DEMO_PID) at $URL" "$W/second.err" || fail "the second run says: $(cat "$W/second.err")"
alive "$DEMO_PID" && [[ -f $DIR/demo.json ]] || fail "the second run stopped the first, or emptied its directory"

# 5. An agent's task on each target, on the fake vendor. On self-ssh and in the desktop's terminal
# it leaves a program running detached (a session of its own, which no group of the demo's holds):
# Ctrl-C stops those too.
# detach FILE: the command (the detached shell writes its pid to FILE, then is the sleep).
detach() { printf "setsid sh -c 'echo \$\$ >%s; exec sleep 600' </dev/null >/dev/null 2>&1 &" "$1"; }
run_done ssh self-ssh 'Write X-SSH into ssh.txt' say 'I write it.' shell "printf 'X-%s\\n' SSH >ssh.txt; env >env.txt; id -un >me.txt; $(detach ssh-bg.pid)" say 'Wrote it.' done
wait_file "$DIR/home/ssh.txt" X-SSH
[[ $(cat "$DIR/home/me.txt") == "$(id -un)" ]] || fail "self-ssh's shell isn't the person's user: $(cat "$DIR/home/me.txt")"
grep -qxF "HOME=$DIR/home" "$DIR/home/env.txt" || fail "self-ssh's HOME isn't the demo's: $(grep ^HOME= "$DIR/home/env.txt")"
run_done vnc self-vnc 'Type in the terminal' "${CLICK[@]}" type "$(detach vnc-bg.pid) printf 'X-%s\\n' VNC >vnc.txt" + key Return + screenshot say Typed. done
wait_file "$DIR/home/vnc.txt" X-VNC
run_done rdp self-rdp 'Type in the terminal' "${CLICK[@]}" type 'printf "X-%s\n" RDP >rdp.txt' + key Return + screenshot say Typed. done
wait_file "$DIR/home/rdp.txt" X-RDP
# The programs left running are marked as the demo's, so that its stop finds them.
detached=()
for f in ssh-bg vnc-bg; do
  wait_file "$DIR/home/$f.pid" ""
  p=$(cat "$DIR/home/$f.pid")
  [[ $p =~ ^[0-9]+$ ]] && alive "$p" || fail "the program $f.pid names ($p) isn't running"
  tr '\0' '\n' <"/proc/$p/environ" | grep -qxF "SALSA_DEMO_LOCAL=$DIR" || fail "the program $f.pid names isn't marked as the demo's"
  detached+=("$p")
done
# The desktop's bar (the window manager's, at its bottom left): Terminal at (30, 755), Browser at
# (107, 755). An agent's click on each (its press and its release with no pause between) opens that
# window, every time. A click a run of its own, after the last one's window shows: an act whose
# screen changed since the agent's look (a window mapping late, its entry on the bar) is refused
# stale, as it should be, and a model would look and click again.
DESK=$(jq -r .display "$DIR/demo.json")
windows() { DISPLAY=$DESK xdotool search --onlyvisible --class "$1" 2>/dev/null | wc -l; }
# bar TARGET X CLASS: a click at (X, 755) on TARGET acts, and opens a window of CLASS within 30 s.
bar() {
  local target=$1 x=$2 class=$3 name=bar-$1-$2 before deadline
  before=$(windows "$class")
  "$AGENT_RUN" "$target" 'Open from the bar' --url "$URL" --wait 120 -- click "$x" 755 + screenshot say Opened. done \
    >"$W/$name.json" 2>"$W/$name.err" || fail "agent-run on $target failed: $(tail -c 1500 "$W/$name.err")"
  jq -e '.state == "done"' "$W/$name.json" >/dev/null || fail "the run on $target ended $(jq -c . "$W/$name.json")"
  jq -se '[.[] | select(.kind == "result" and .detail.tool == "act")] | length == 1 and .[0].detail.ok' \
    "$(jq -r .events "$W/$name.json")" >/dev/null ||
    fail "the click at $x,755 on $target didn't act: $(jq -sc '[.[] | select(.kind == "result") | .text]' "$(jq -r .events "$W/$name.json")")"
  "$AGENT_RUN" --stop "$W/$name.json" --url "$URL" --rm >/dev/null 2>"$W/$name.stop" || fail "agent-run --stop on $name failed: $(tail -c 800 "$W/$name.stop")"
  deadline=$(($(mono_ms) + 30000))
  until (($(windows "$class") > before)); do
    (($(mono_ms) < deadline)) || fail "a click on the bar at $x,755 over $target opened no $class window"
    sleep 0.2
  done
}
for target in self-vnc self-rdp; do
  bar "$target" 30 xterm
  bar "$target" 30 xterm
  bar "$target" 107 chromium-browser
done
# The key in the demo's environment is in no target's: not in self-ssh's shell, and in no process
# the demo started for the desktop.
! grep -qF "$CANARY" "$DIR/home/env.txt" || fail "self-ssh's shell has the demo's ANTHROPIC_API_KEY"
for p in $(jq -r '.pids | .sshd, .desktop, .jwm, .browser' "$DIR/demo.json"); do
  tr '\0' '\n' <"/proc/$p/environ" >"$W/environ" || fail "process $p is gone, or its environment unreadable"
  ! grep -qF "$CANARY" "$W/environ" || fail "process $p has the demo's ANTHROPIC_API_KEY"
done

# 6. Ctrl-C: exit 0, nothing of its left (what it started, the bar's windows, what an agent left
# running), its lock gone.
mapfile -t started < <(jq -r '.pids[]' "$DIR/demo.json")
kill -INT -- "-$DEMO_PID"
deadline=$(($(mono_ms) + 30000))
while alive "$DEMO_PID"; do
  (($(mono_ms) < deadline)) || fail "demo-local didn't stop within 30 s of SIGINT"
  sleep 0.1
done
rc=0
wait "$DEMO_PID" || rc=$?
[[ $rc == 0 ]] || fail "demo-local exited $rc on SIGINT, want 0: $(tail -c 800 "$W/err")"
DEMO_PID=""
for p in "${started[@]}" "${detached[@]}"; do ! alive "$p" || fail "process $p ($(tr '\0' ' ' <"/proc/$p/cmdline")) outlived Ctrl-C"; done
left=$(grep -lzxF "SALSA_DEMO_LOCAL=$DIR" /proc/[0-9]*/environ 2>/dev/null || true)
[[ -z $left ]] || fail "processes of the demo's outlived Ctrl-C: $left"
[[ ! -e $DIR/demo-local.pid ]] || fail "its lock outlived it"

# 7. Again, with --confirm: no step by hand; an agent's command and its click wait for Confirm.
start_demo --confirm
grep -q '^--confirm: the three targets are tagged prod' "$W/out" || fail "--confirm isn't said: $(cat "$W/out")"
[[ ! -e $DIR/home/ssh.txt ]] || fail "the second start kept the first one's home"
# held NAME TARGET STEP...: each of the run's calls waits for a confirmation, and nothing of it runs
# before the first; confirmed one by one, the run ends done.
held() {
  local name=$1 target=$2 run deadline aps ap n=0 state=""
  local -A done_aps=()
  shift 2
  "$AGENT_RUN" "$target" 'Held' --url "$URL" -- "$@" >"$W/$name.json" 2>"$W/$name.err" ||
    fail "agent-run on $target failed: $(tail -c 1500 "$W/$name.err")"
  run=$(jq -r .run "$W/$name.json")
  deadline=$(($(mono_ms) + 90000))
  while [[ $state != done ]]; do
    (($(mono_ms) < deadline)) || fail "the run on $target didn't end done within 90 s: $(api GET "/runs/$run/events")"
    api GET "/runs/$run/events?wait_ms=1000" >"$W/$name.events"
    state=$(jq -r '.run.state' "$W/$name.events")
    [[ $state != failed && $state != stopped ]] || fail "the run on $target ended $state: $(cat "$W/$name.events")"
    aps=$(jq -r '.events[] | select(.kind == "confirmation") | .detail.approval' "$W/$name.events")
    for ap in $aps; do
      [[ -z ${done_aps[$ap]:-} ]] || continue
      if ((n == 0)); then [[ ! -e $DIR/home/$name.txt ]] || fail "$target's call ran before its confirmation"; fi
      api POST "/runs/$run/confirmations/$ap" '{"decision": "confirm"}' | jq -e '.decision == "confirmed"' >/dev/null ||
        fail "confirming $ap on $target failed"
      done_aps[$ap]=1
      n=$((n + 1))
    done
  done
  ((n >= 1)) || fail "nothing on $target waited for a confirmation"
  wait_file "$DIR/home/$name.txt" "X-${name^^}"
  "$AGENT_RUN" --stop "$W/$name.json" --url "$URL" --rm >/dev/null 2>"$W/$name.stop" || fail "agent-run --stop on $name failed: $(tail -c 800 "$W/$name.stop")"
}
held ssh self-ssh shell 'printf "X-%s\n" SSH >ssh.txt' say Wrote. done
held vnc self-vnc "${CLICK[@]}" type 'printf "X-%s\n" VNC >vnc.txt' + key Return say Typed. done
held rdp self-rdp "${CLICK[@]}" type 'printf "X-%s\n" RDP >rdp.txt' + key Return say Typed. done

# 8. Killed (SIGKILL: it stops nothing), then started again: no step by hand. The new run stops what
# the killed one left, takes its port and its directory, and a SIGHUP (its terminal closed) then
# stops it as Ctrl-C does, leaving nothing.
kill -KILL "$DEMO_PID"
wait "$DEMO_PID" 2>/dev/null || true
DEMO_PID=""
alive "$(jq -r .pids.salsa "$DIR/demo.json")" || fail "the killed run's salsa serve was gone before the next run"
start_demo
grep -q 'an earlier run from .* was killed; stopping the [0-9]* processes it left' "$W/err" ||
  fail "the run after a SIGKILL doesn't say it stopped what was left: $(cat "$W/err")"
api GET /targets | jq -e '[.items[].name] | sort == ["self-rdp", "self-ssh", "self-vnc"]' >/dev/null ||
  fail "the run after a SIGKILL serves no targets"
kill -HUP -- "-$DEMO_PID"
deadline=$(($(mono_ms) + 30000))
while alive "$DEMO_PID"; do
  (($(mono_ms) < deadline)) || fail "demo-local didn't stop within 30 s of SIGHUP"
  sleep 0.1
done
rc=0
wait "$DEMO_PID" || rc=$?
[[ $rc == 0 ]] || fail "demo-local exited $rc on SIGHUP, want 0: $(tail -c 800 "$W/err")"
DEMO_PID=""
left=$(grep -lzxF "SALSA_DEMO_LOCAL=$DIR" /proc/[0-9]*/environ 2>/dev/null || true)
[[ -z $left ]] || fail "processes of the demo's outlived SIGHUP after a SIGKILL'd run: $left"
echo "ok: just demo-local as docs/dev-recipes.md says: three targets on this machine with no sign-in, an agent's task done on self-ssh, self-vnc and self-rdp, its clicks on the desktop's bar open a terminal and a browser, no key of the person's in a target, Ctrl-C leaves nothing (typed while it starts too, and what an agent left running), --confirm holds an agent's command and clicks for Confirm on each target, and a start after a SIGKILL stops what was left, SIGHUP too"
