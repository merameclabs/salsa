#!/usr/bin/env bash
# Gate 33: `lean`, black-box, with `salsa-dev testenv rdp` (Planar) and `salsa-dev probe desktop
# --egress passthrough` as the client.
# - Config: a target's `class` refuses a value that isn't full or lean; `[rdp] class`, once the
#   whole server's, is refused with where it went; an unknown key is refused; `[cgroups.lean]` keeps
#   `[cgroups.full]`'s ranges.
# - A lean target (`class = "lean"` in its [[target]]): a passthrough open runs only its adapter (no
#   salsa frame, no salsa encode), logs `adapter started` with class lean, types into the shell, and
#   composes to the X screen; its dev stats say class lean, pacing primary, and frame and encode
#   null.
# - An open there that asks for V runs `full`, with its display processes; and on the same server a
#   full target of the same host runs a passthrough open `full` (classes are per target).
# - --no-present: the acks stop.
# - A dropped connection (the probe killed) leaves the session lingering for a resume; with
#   --session-linger 3000 here, the adapter is still there 1 s later and gone within 8 s, audited as
#   session.closed with reason linger.
# - A lean target whose host resets in-channel (R, the patched shadow server, --gfx-reset, its probe
#   stored): on a server of its own (the default linger), a Lost, a resume without the page's
#   picture (--drop-fresh) and one past the replay bound (detached 34 s, the screen changing
#   meanwhile, so that what it missed ages out) each come back over passthrough at an Epoch of the
#   session's own, still lean (no salsa frame or salsa encode), and the composite is the X screen.
set -euo pipefail
source "$REPO_ROOT/checks/33-gfx-passthrough-wasm-codecs-and/lib.sh"
trap cleanup33 EXIT

# --- Config refusals ------------------------------------------------------------------------------------
refused() { # NAME TOML REGEX: salsa serve stops, naming the problem
  local name=$1 state
  printf '%s' "$2" >"$W/$name.toml"
  state=$(mktemp -d "$W/state-$name.XXXXXX")
  RC=0
  timeout 20 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" \
    --web-root "$REPO_ROOT/web/dist" --config "$W/$name.toml" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  [[ $RC != 0 && $RC != 124 ]] || fail "$name: salsa serve exited $RC, want it to refuse its config"
  grep -Eq -- "$3" "$W/$name.err" || fail "$name: stderr doesn't match /$3/: $(tail -c 500 "$W/$name.err")"
}
refused rdp-class $'[rdp]\nclass = "lean"\n' '\[rdp\] class was removed: a target has a class of its own'
rdp_start A
refused class-medium "$(rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER" | sed '$d'; printf 'class = "medium"\n')" \
  'target "dev-rdp": class must be one of full, lean; got "medium"'
refused rdp-unknown-key $'[rdp]\nh264_decoder = "openh264"\nshape = 1\n' 'shape'
refused cgroups-lean-small $'[cgroups.lean]\nmemory_max_mib = 8\n' '\[cgroups\.lean\] memory_max_mib is 8'

# --- A lean target, beside a full one -------------------------------------------------------------------
{
  printf '[cgroups.lean]\nmemory_max_mib = 160\n\n'
  rdp_lean_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
  rdp_toml dev-rdp-full "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
} >"$W/salsa.toml"
# A short linger, for the dropped connection at the end.
salsa_start --config "$W/salsa.toml" --session-linger 3000
secret_for rdp-pw "$A_PASSWORD" dev-rdp dev-rdp-full

pt_hold L dev-rdp 12000 --type 'echo typed-in-lean > lean.txt' --scancodes
typed() { [[ -f $A_DIR/lean.txt ]] && grep -qx 'typed-in-lean' "$A_DIR/lean.txt"; }
wait_for 5 typed || fail "typing as scancodes didn't reach the shell in lean: $(cat "$A_DIR/lean.txt" 2>/dev/null)"
for _ in 1 2 3 4 5 6 7 8 9 10; do
  no_display "$L_SID" || fail "lean session $L_SID has a salsa frame or salsa encode child"
  sleep 0.2
done
log_has 'adapter started' "$L_SID" 'class="?lean' || fail "no 'adapter started' line with class lean for $L_SID"
lean_stats() {
  stats_at stats-l "$L_SID" &&
    jq -e '.video.class == "lean" and .video.pacing == "primary" and .video.frame == null and .video.encode == null
      and .video.viewers.passthrough == 1 and (.video.presented | type == "number" and . >= 1)
      and (.gfx.acked >= 1) and (.gfx.frames - .gfx.acked <= 6)' "$W/stats-l.json" >/dev/null
}
wait_for 10 lean_stats || fail "the lean session's dev stats: $(jq -c '{video, gfx}' "$W/stats-l.json" | head -c 1200)"
probe_done L 30 || fail "the lean probe didn't end"
jq -e '.error == null and .egress == "passthrough" and .closed == "client_closed"' "$W/L.json" >/dev/null ||
  fail "L: $(cat "$W/L.json")"
want=$(xwd_rgb A) || fail "xwd failed on testenv A"
got=$(composite_of L) || fail "L has no composite"
[[ $got == "$want" ]] || fail "the lean composite ($got) isn't the X screen ($want)"
wait_for 5 adapters_are 0 || fail "the lean session's adapter is left after Close"

# --- An open that asks for V runs full -------------------------------------------------------------------
hold_desktop V1 dev-rdp 4000
display_pids V1
stats_at stats-v "$V1_SID"
jq -e '.video.class == "full" and .video.pacing == "frame"' "$W/stats-v.json" >/dev/null ||
  fail "an open asking for V on a lean server: $(jq -c '[.video.class, .video.pacing]' "$W/stats-v.json")"
probe_done V1 20 || fail "the V probe didn't end"
jq -e '.error == null and .egress == "v" and .closed == "client_closed"' "$W/V1.json" >/dev/null ||
  fail "V1: $(cat "$W/V1.json")"

# --- A full target's passthrough open, on the same server, runs full -------------------------------------
pt_hold F dev-rdp-full 4000
display_pids F
stats_at stats-f "$F_SID"
jq -e '.video.class == "full" and .video.pacing == "primary"' "$W/stats-f.json" >/dev/null ||
  fail "a full target's passthrough open beside a lean one: $(jq -c '[.video.class, .video.pacing]' "$W/stats-f.json")"
probe_done F 20 || fail "the full target's probe didn't end"
jq -e '.error == null and .egress == "passthrough" and .closed == "client_closed"' "$W/F.json" >/dev/null ||
  fail "F: $(cat "$W/F.json")"

# --- No presents, no acks -------------------------------------------------------------------------------
pt_hold N dev-rdp 8000 --no-present
x11 A xdotool mousemove 100 100
x11 A xdotool type --delay 30 'echo waiting-for-acks'
sleep 1
stats_at n0 "$N_SID"
sleep 2
stats_at n1 "$N_SID"
jq -e --slurpfile a "$W/n0.json" '.video.pacing == "primary" and .video.presented == null
    and .gfx.acked == $a[0].gfx.acked and .gfx.frames > .gfx.acked' "$W/n1.json" >/dev/null ||
  fail "lean with no Presented: the acks moved, or no frame waited: $(jq -c '[.video.pacing, .video.presented, .gfx.frames, .gfx.acked]' "$W/n0.json" "$W/n1.json")"
probe_done N 30 || fail "the --no-present probe didn't end"

# --- A dropped connection lingers, then ends ----------------------------------------------------
pt_hold D dev-rdp 60000
kill -KILL "$D_PROBE"
sleep 1
alive "$D_PID" || fail "lean session $D_SID's adapter ended at once at a drop; it lingers for a resume"
gone_within 8000 "$D_PID" || fail "lean session $D_SID's adapter outlived its 3 s linger by 5 s"
lingered() {
  "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" </dev/null >"$W/audit.json" 2>"$W/audit.err" &&
    jq -e --arg s "$D_SID" '[.entries[] | select(.action == "session.closed" and .subject == $s
      and .detail.reason == "linger")] | length == 1' "$W/audit.json" >/dev/null
}
wait_for 5 lingered || fail "no session.closed with reason linger for $D_SID: $(jq -c --arg s "$D_SID" '[.entries[] | select(.subject == $s)]' "$W/audit.json" 2>/dev/null | head -c 600)"

# --- A lean primary's own Epochs ---------------------------------------------------------------------------
salsa_stop
rdp_start R --gfx-reset
rdp_lean_toml dev-rdp-reset "$R_PORT" "$R_CERT" r-pw "$R_USER" >"$W/reset.toml"
salsa_start --config "$W/reset.toml"
secret_for r-pw "$R_PASSWORD" dev-rdp-reset
RC=0
(cd "$W" && "$SALSA_BIN" rdp probe dev-rdp-reset --epoch --seconds 2 --out "$W/ready.d" --state-dir "$SALSA_STATE") \
  >"$W/ready.out" 2>"$W/ready.err" </dev/null || RC=$?
[[ $RC == 0 ]] || fail "salsa rdp probe dev-rdp-reset exited $RC: $(tail -c 600 "$W/ready.err")"
grep -Eq '^stored for dev-rdp-reset: .*epoch as text: reset in-channel' "$W/ready.out" ||
  fail "R's probe didn't store an in-channel reset: $(tail -c 600 "$W/ready.out")"
# NAME: the lean session came back at one Epoch of its own, over passthrough, with no display
# process.
came_back() {
  local sid_var="${1}_SID"
  no_display "${!sid_var}" && stats_at "stats-$1" "${!sid_var}" &&
    jq -e '.video.class == "lean" and .video.frame == null and .video.epochs.forced == 1
      and .video.primary.attached == true and .video.pacing == "primary" and .gfx.resets == 1' \
      "$W/stats-$1.json" >/dev/null
}
lean_epoch() { # NAME MS [ARGS...]: a hold on dev-rdp-reset that comes back at an Epoch
  local name=$1 ms=$2
  shift 2
  pt_hold "$name" dev-rdp-reset "$ms" "$@"
  # While LP is detached the screen changes: its buffer holds what it missed, which ages out.
  if [[ $name == LP ]]; then
    sleep 2
    x11 R xdotool mousemove 100 100
    x11 R xdotool type --delay 30 'echo missed'
  fi
  wait_for $((ms / 1000)) came_back "$name" ||
    fail "$name: no Epoch of the lean session's own: $(jq -c '{class: .video.class, epochs: .video.epochs, primary: (.video.primary | {attached, lapsed}), resets: .gfx.resets}' "$W/stats-$name.json" 2>/dev/null)"
  probe_done "$name" 60 || fail "probe $name didn't end"
  jq -e '.error == null and .egresses == ["passthrough"] and .closed == "client_closed"' "$W/$name.json" >/dev/null ||
    fail "$name: $(head -c 1200 "$W/$name.json")"
  want=$(xwd_rgb R) || fail "xwd failed on testenv R"
  got=$(composite_of "$name") || fail "$name has no composite"
  [[ $got == "$want" ]] || fail "$name: the composite after the Epoch ($got) isn't the X screen ($want)"
}
lean_epoch LE 6000 --lost-at-ms 1000
lean_epoch LF 6000 --drop-at-ms 1000 --drop-fresh
jq -e '.resumed.error == null and .resumed.display_seq == null' "$W/LF.json" >/dev/null || fail "LF: $(jq -c .resumed "$W/LF.json")"
lean_epoch LP 44000 --drop-at-ms 1000 --drop-for-ms 34000
jq -e '.resumed.error == null and .resumed.display_seq == null' "$W/LP.json" >/dev/null || fail "LP: $(jq -c .resumed "$W/LP.json")"
echo ok
