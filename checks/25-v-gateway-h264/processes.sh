#!/usr/bin/env bash
# Gate 25: a desktop session's display processes, black-box.
# - A desktop session has one `salsa frame` and one `salsa encode`, children of salsa serve with
#   --session S --parent P, each leading its own process group, with no children of its own. A
#   terminal session has neither.
# - Each is sandboxed as the adapter: in /proc, Seccomp 2 with at least 2 filters, NoNewPrivs, no
#   capabilities, not dumpable, no core dumps, a network namespace with only lo; `sandbox applied`
#   with its process, landlock=full, seccomp=on and namespaces=user,net; `display process started`
#   for each; and the adapter's `adapter started` with class=full.
# - `salsa-dev sandbox frame|encode`: the profile's digest is the live one; reading a file is
#   EACCES, signalling the edge EPERM, and connect, a TCP socket and exec are killed.
#   (Their fds can't be listed from here: they aren't dumpable. The tripwires show they can't make
#   a socket.)
# - Closing the session reaps all three within 5 s, with `display process exited` for both.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT

sshd_start
vnc_start A
CFG=$W/salsa.toml
{
  target_toml dev-ssh "$SSHD_PORT" "$SSHD_HOSTKEY"
  video_toml dev-vnc "$A_PORT"
} >"$CFG"
salsa_start --config "$CFG"
serve_env

hold_terminal T 60000
# 20 s: the /proc and log checks come first, then the probe closes the session itself (Close).
hold_desktop D dev-vnc 20000 --egress v
display_pids D

# The children: one of each for the desktop, none for the terminal.
for r in frame encode; do
  n=0
  for p in $(tree_role "$r"); do
    [[ $(session_of "$p") == "$D_SID" ]] && n=$((n + 1))
    [[ $(session_of "$p") != "$T_SID" ]] || fail "the terminal session $T_SID has a 'salsa $r' process ($p)"
  done
  ((n == 1)) || fail "the desktop session $D_SID has $n 'salsa $r' processes, want 1"
done
for p in "$D_FRAME" "$D_ENCODE"; do
  what="$(role "$p") $p"
  cmdline=" $(tr '\0' ' ' <"/proc/$p/cmdline") "
  [[ $cmdline == *" --session $D_SID "* && $cmdline == *" --parent $SALSA_PID "* ]] ||
    fail "$what: its arguments are '$cmdline', want --session $D_SID and --parent $SALSA_PID"
  pg=$(stat_field "$p" 3)
  [[ $pg == "$p" ]] || fail "$what is in process group $pg, not its own"
  [[ -z $(children "$p") ]] || fail "$what has children: $(children "$p" | paste -sd' ')"
  sandboxed "$p" "$what"
done

S=$(regex_quote "$D_SID")
for r in frame encode; do
  log_has 'sandbox applied' "$S" "process=\"?$r\"?( |$)" 'namespaces="?user,net' 'landlock="?full' 'seccomp="?on' ||
    fail "no 'sandbox applied' line for $D_SID with process=$r, namespaces=user,net, landlock=full and seccomp=on"
  log_has 'display process started' "$S" "process=\"?$r\"?( |$)" ||
    fail "no 'display process started' line for $D_SID with process=$r"
done
log_has 'adapter started' "$S" 'class="?full"?( |$)' || fail "no 'adapter started' line for $D_SID with class=full"
log_has 'adapter started' "$(regex_quote "$T_SID")" 'class="?terminal"?( |$)' ||
  fail "the terminal session's 'adapter started' line doesn't say class=terminal"

# Closing reaps all three: the probe's hold ends, and it sends Close.
A=$D_PID F=$D_FRAME E=$D_ENCODE
probe_done D 40 || fail "the desktop probe didn't end its 20 s hold"
jq -e '.closed == "client_closed" and .egress == "v"' "$W/D.json" >/dev/null || fail "the desktop probe's outcome: $(cat "$W/D.json")"
gone_within 5000 "$A" "$F" "$E" || fail "after the desktop session closed, its adapter, frame or encode was still running 5 s later"
for r in frame encode; do
  wait_for 3 log_has 'display process exited' "$S" "process=\"?$r\"?( |$)" ||
    fail "no 'display process exited' line for $D_SID with process=$r"
done
alive "$T_PID" || fail "the terminal session's adapter died with the desktop session"

# The sandbox probe, with each profile.
EDGE=$(tree_role edge)
[[ -n $EDGE ]] || fail "no edge child of salsa serve"
for r in frame encode; do
  sb "$r" --describe
  ((SB_RC == 0)) || fail "salsa-dev sandbox $r --describe exited $SB_RC: $(tail -c 300 "$W/sb.err")"
  want=$(jq -r .profile "$W/sb.json")
  live=$(live_profile "$r") || fail "no single profile digest on the live 'sandbox applied process=$r' lines"
  [[ $want == "$live" ]] || fail "salsa-dev sandbox $r describes profile $want, but the live $r applied $live"
  sb_errno "$r" EACCES read /etc/passwd
  sb_errno "$r" EACCES read "$SALSA_STATE/salsa.db"
  sb_errno "$r" EPERM signal "$EDGE"
  sb_killed "$r" connect "127.0.0.1:$A_PORT"
  sb_killed "$r" socket inet
  sb_killed "$r" exec /bin/true
done
echo ok
