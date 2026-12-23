#!/usr/bin/env bash
# Gate 28: sessions over WebTransport, black-box, with `salsa-dev probe` on gate 25's helpers: a
# test sshd, `salsa-dev testenv vnc`, and salsa serve --dev with dev-ssh and dev-vnc.
# - A terminal over WebTransport: a command's output arrives, and `exit` closes the session with
#   the shell's status.
# - Joins across transports: a viewer over WSS joins a session opened over WebTransport, and one
#   over WebTransport joins a session opened over WSS.
# - A desktop over V on WebTransport: a first frame within 5 s, a key frame, typing reaches the
#   X server, and the video came on a unidirectional stream (bulk_streams [17]). Over rects it is
#   [16], and over WSS [].
# - Nothing of a session is left once it closed.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
source "$REPO_ROOT/checks/28-webtransport/lib.sh"
trap cleanup25 EXIT
T=(--transport webtransport)

# term NAME ARGS...: `salsa-dev probe term --json ARGS` on $SALSA_SWP, in the foreground: its JSON
# in $W/NAME.json, stderr in $W/NAME.err; fails unless it exits 0.
term() {
  local name=$1 rc=0
  shift
  "$DEV" probe term --url "$SALSA_SWP" --insecure --json "$@" >"$W/$name.json" 2>"$W/$name.err" </dev/null || rc=$?
  ((rc == 0)) || fail "$name: salsa-dev probe term exited $rc: $(tail -c 600 "$W/$name.err")"
}
# hold_term NAME MS ARGS...: a terminal session on dev-ssh, held open in the background for MS ms
# after its prompt and then closed, as gate 09's hold_terminal does, with ARGS for the probe. Sets
# NAME_SID and NAME_PROBE.
hold_term() {
  local name=$1 ms=$2 dir i sid=""
  shift 2
  dir=$(mktemp -d "$W/term-$name.XXXXXX")
  printf '{"wait_prompt": true}\n{"sleep_ms": %s}\n' "$ms" >"$dir/script.jsonl"
  "$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh --script "$dir/script.jsonl" --out "$dir" "$@" \
    >"$dir/probe.out" 2>"$dir/probe.err" </dev/null &
  printf -v "${name}_PROBE" '%s' "$!"
  PROBES+=("$!")
  for ((i = 0; i < 1000; i++)); do # up to 10 s
    sid=$(jq -er .session_id "$dir/session.json" 2>/dev/null) && break
    sid=""
    sleep 0.01
  done
  [[ -n $sid ]] || fail "terminal session $name didn't open: $(tail -c 600 "$dir/probe.err")"
  printf -v "${name}_SID" '%s' "$sid"
}
is() { # NAME FILTER
  jq -e "$2" "$W/$1.json" >/dev/null 2>&1 || fail "$1: want $2, got $(head -c 600 "$W/$1.json")"
}
ran() { # NAME: the foreground desktop probe exited 0
  [[ $RC == 0 ]] || fail "$1: salsa-dev probe desktop exited $RC: $(tail -c 600 "$W/$1.err")"
}

vnc_start V
jobs_env "$(vnc_toml dev-vnc "$V_PORT")"
[[ -n $(wt_url) ]] || fail "the dev server offers no WebTransport: $(head -n 1 "$SALSA_STATE/stdout")"

# A terminal over WebTransport.
# shellcheck disable=SC2016  # the target's shell does the arithmetic
term cmd "${T[@]}" --target dev-ssh --cmd 'echo wt-$((6 * 7))' --dump-diffs "$W/cmd.diffs"
is cmd '.transport == "webtransport" and .diffs >= 1 and .bytes > 0'
grep -aq 'wt-42' "$W/cmd.diffs" || fail "the command's output isn't in the diffs that came over WebTransport"
log_has 'SWP connection open' 'transport="?webtransport"?( |$)' ||
  fail "no 'SWP connection open' log line with transport=webtransport"
term exit "${T[@]}" --target dev-ssh
is exit '.transport == "webtransport" and .exit_status == 0'
term wss --target dev-ssh --cmd 'echo still-wss' --dump-diffs "$W/wss.diffs"
is wss '.transport == "wss"'
grep -aq 'still-wss' "$W/wss.diffs" || fail "the command's output isn't in the diffs that came over WSS"

# Joins across transports.
hold_term S1 4000 "${T[@]}"
term join-wss --join "$S1_SID"
is join-wss '.transport == "wss" and .role == "viewer" and (.joined_ms | type == "number")'
probe_done S1 20 || fail "the session held over WebTransport didn't end"
hold_term S2 4000
term join-wt "${T[@]}" --join "$S2_SID"
is join-wt '.transport == "webtransport" and .role == "viewer" and (.joined_ms | type == "number")'
probe_done S2 20 || fail "the session held over WSS didn't end"

# A desktop over V: its video comes on a unidirectional stream.
hold_desktop D dev-vnc 6000 "${T[@]}" --egress v --type 'echo typed-over-wt > wt.txt'
typed() { [[ -f $V_DIR/wt.txt ]] && grep -qx 'typed-over-wt' "$V_DIR/wt.txt"; }
wait_for 5 typed || fail "typing over WebTransport didn't reach the shell: $(cat "$V_DIR/wt.txt" 2>/dev/null)"
probe_done D 30 || fail "the desktop probe over WebTransport didn't end"
is D '.error == null and .transport == "webtransport" and .egress == "v" and (.codec | test("^av01\\.0\\.[0-9]{2}M\\.08$"))
  and (.first_frame_ms | type == "number" and . <= 5000) and .surface == [1024, 768] and .picture == [1024, 768]
  and .frames >= 1 and .keyframes >= 1 and .cursor_shapes >= 1 and .bulk_streams == [17]
  and .closed == "client_closed"'

# Rects, and the same two over WSS.
desktop rects dev-vnc "${T[@]}" --egress rects --hold-ms 1000
ran rects
is rects '.error == null and .transport == "webtransport" and .egress == "rects" and .codec == null
  and .frames >= 1 and .surface == [1024, 768] and .bulk_streams == [16] and .closed == "client_closed"'
desktop v-wss dev-vnc --egress v --hold-ms 1000
ran v-wss
is v-wss '.error == null and .transport == "wss" and .egress == "v" and .keyframes >= 1 and .bulk_streams == []
  and .closed == "client_closed"'

# Nothing is left of any of them.
gone() { adapters_are 0 && [[ -z $(tree_role frame) && -z $(tree_role encode) ]]; }
wait_for 5 gone || fail "adapters or display processes are left: $(adapters) adapter(s)"
if log_has 'panicked'; then fail "salsa serve's log has a panic"; fi
echo "ok: terminals, joins across transports and desktops over WebTransport"
