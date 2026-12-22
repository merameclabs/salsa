#!/usr/bin/env bash
# Gate 36: H.264 passthrough through `salsa serve`, black-box, with `salsa-dev probe desktop` as the
# passthrough client (its composite is salsa frame's Model in the probe). Testenvs: A (--codec
# avc420 --gfx-reset, with the colour patches and a typed line) and B (--codec avc444).
# - The config's refusals: [rdp] profile and class, which are no longer keys (each says where it
#   went), and an unknown decoder.
# - A server with salsa frame's decoder ([rdp] h264_decoder = "openh264"):
# - T, before A's probe: a passthrough opener of A gets the Text profile, and Planar.
# - V, once `salsa rdp probe --profile video --epoch` has stored that A and B allow AVC and send
#   H.264 (profiles are per target, from each host's stored readiness data):
#   - a passthrough opener of A gets the Video profile and AVC420; its composite equals salsa
#     frame's picture, bit for bit (one decoder's code, D2); its typing reaches the shell;
#   - an opener that asks for V gets the Text profile;
#   - a passthrough opener of B gets AVC444v2, and salsa frame decodes more views than payloads (LC
#     0 carries two);
#   - away and back: V, then passthrough at a forced Epoch, where the host's new stream starts with
#     an IDR, and the composite still equals salsa frame's picture;
#   - a joiner gets V, from salsa frame's decode of the H.264.
# - A lean target of A, once its probe stored the same: the Video profile and AVC420 with no salsa
#   frame or salsa encode; away and back, then a Lost, each come back at an Epoch of the session's
#   own, where the host's new stream starts with an IDR; the probe draws the H.264 through all of
#   it.
set -euo pipefail
source "$REPO_ROOT/checks/36-h-264-passthrough-and-the/lib.sh"
trap cleanup36 EXIT

# --- The config's refusals --------------------------------------------------------------------------------
refused() { # NAME TOML REGEX: salsa serve stops, naming the problem
  local name=$1 state
  printf '%s' "$2" >"$W/$name.toml"
  state=$(mktemp -d "$W/state-$name.XXXXXX")
  RC=0
  timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" \
    --web-root "$REPO_ROOT/web/dist" --config "$W/$name.toml" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  [[ $RC != 0 && $RC != 124 ]] || fail "$name: salsa serve exited $RC, want it to refuse its config"
  grep -Eq -- "$3" "$W/$name.err" || fail "$name: stderr doesn't match /$3/: $(tail -c 500 "$W/$name.err")"
}
refused video-alone $'[rdp]\nprofile = "video"\nh264_decoder = "openh264"\n' '\[rdp\] profile was removed: a target.s sessions take the Video profile when salsa rdp probe --profile video found'
refused video-lean $'[rdp]\nclass = "lean"\nh264_decoder = "openh264"\n' '\[rdp\] class was removed: a target has a class of its own'
refused decoder-ffmpeg $'[rdp]\nh264_decoder = "ffmpeg"\n' '\[rdp\] h264_decoder is "ffmpeg"; it must be "openh264"'

# --- The testenvs -----------------------------------------------------------------------------------------
rdp_start A --codec avc420 --gfx-reset
rdp_start B --codec avc444
patches_on A
x11 A xdotool mousemove 100 100
x11 A xdotool type --delay 20 "echo h264-serve"
x11 A xdotool key Return
wait_for 10 still A || fail "testenv A's screen didn't settle"
targets() {
  rdp_toml dev-rdp-a "$A_PORT" "$A_CERT" a-pw "$A_USER"
  rdp_lean_toml dev-rdp-a-lean "$A_PORT" "$A_CERT" a-pw "$A_USER"
  rdp_toml dev-rdp-b "$B_PORT" "$B_CERT" b-pw "$B_USER"
}
secrets() {
  secret_for a-pw "$A_PASSWORD" dev-rdp-a dev-rdp-a-lean
  secret b-pw dev-rdp-b "$B_PASSWORD"
}
codecs_of() { jq -c '.gfx.codecs | keys' "$1" 2>/dev/null; }

# --- T: before the probes, the Text profile -----------------------------------------------------------------
{
  video_rdp_toml
  targets
} >"$W/video.toml"
salsa_start --config "$W/video.toml"
secrets
pt_hold T dev-rdp-a 5000
text_open() { stats_at t "$T_SID" && jq_at "$W/t.json" '.video.profile == "text" and .gfx.profile == "text"
  and .gfx.avc == false and (.gfx.codecs | keys) == ["planar"]'; }
wait_for 5 text_open || fail "T: not the Text profile with Planar: $(jq -c '{profile: .video.profile, gfx: (.gfx | {profile, avc, codecs})}' "$W/t.json")"
probe_done T 20 || fail "probe T didn't end"

# --- V: the Video profile, once probed ---------------------------------------------------------------------
# A resets in-channel when asked as Video, for R's away and back; B (the stock server) doesn't.
ready dev-rdp-a 'video allowed, H.264 sent; .*epoch as video: reset in-channel' --profile video
ready dev-rdp-b 'video allowed, H.264 sent' --profile video
wait_for 10 still A || fail "testenv A's screen didn't settle after its probe"

# A passthrough opener of A: AVC420, and the composite is salsa frame's picture. It types through
# the gateway, as scancodes.
pt_hold P dev-rdp-a 9000 --type 'echo typed-over-h264 > p.txt' --scancodes
video_open() { stats_at p "$P_SID" && jq_at "$W/p.json" '.video.profile == "video" and .gfx.profile == "video"
  and .gfx.avc == true and (.gfx.codecs | keys) == ["avc420"] and .gfx.codecs.avc420 >= 1
  and .gfx.h264.idr >= 1 and .video.frame.h264.views >= 1'; }
wait_for 5 video_open || fail "P: not the Video profile with AVC420: $(jq -c '{profile: .video.profile, gfx: (.gfx | {profile, avc, codecs, h264}), frame: .video.frame.h264}' "$W/p.json")"
wait_for 5 grep -qx typed-over-h264 "$A_DIR/p.txt" || fail "P: typing didn't reach the shell"
wait_for 10 still A || fail "testenv A's screen didn't settle after typing"
want=$(stable_picture A "$P_SID") || fail "P: salsa frame's picture didn't settle"
probe_done P 30 || fail "probe P didn't end"
jq_at "$W/P.json" '.error == null and .egress == "passthrough" and .egresses == ["passthrough"]' ||
  fail "P: $(head -c 800 "$W/P.json")"
got=$(composite_of P) || fail "P has no composite"
[[ $got == "$want" ]] || fail "P's composite ($got) isn't salsa frame's picture ($want)"

# An opener that asks for V: the Text profile.
hold_desktop O dev-rdp-a 4000 --egress v
v_open() { stats_at o "$O_SID" && jq_at "$W/o.json" '.video.profile == "text" and .gfx.avc == false
  and ((.gfx.codecs | keys) - ["planar"]) == []'; }
wait_for 5 v_open || fail "O (a V opener): $(jq -c '{profile: .video.profile, gfx: (.gfx | {avc, codecs})}' "$W/o.json")"
probe_done O 20 || fail "probe O didn't end"

# A passthrough opener of B: AVC444v2, two views a payload at LC 0.
pt_hold Q dev-rdp-b 5000
avc444_open() { stats_at q "$Q_SID" && jq_at "$W/q.json" '.gfx.avc == true and (.gfx.codecs | keys) == ["avc444v2"]
  and .gfx.codecs.avc444v2 >= 1 and .video.frame.h264.views > .gfx.codecs.avc444v2'; }
wait_for 5 avc444_open || fail "Q (AVC444v2): $(jq -c '{gfx: (.gfx | {avc, codecs, h264}), frame: .video.frame.h264}' "$W/q.json")"
probe_done Q 20 || fail "probe Q didn't end"

# Away and back: passthrough again at a forced Epoch, the host's new stream from an IDR.
pt_hold R dev-rdp-a 9000 --away-at-ms 1000 --show-at-ms 2500
returned() { stats_at r "$R_SID" && jq_at "$W/r.json" '.video.epochs.forced == 1 and .video.primary.attached == true
  and .video.primary.lapsed == false and .gfx.resets == 1 and .gfx.h264.idr >= 2'; }
wait_for 8 returned || fail "R: no return over a new IDR: $(epochs_json "$W/r.json") $(jq -c '.gfx.h264' "$W/r.json")"
want=$(stable_picture A "$R_SID") || fail "R: salsa frame's picture didn't settle"
probe_done R 30 || fail "probe R didn't end"
jq_at "$W/R.json" '.error == null and .egresses == ["passthrough", "v", "passthrough"]' ||
  fail "R: $(head -c 1000 "$W/R.json")"
got=$(composite_of R) || fail "R has no composite"
[[ $got == "$want" ]] || fail "R's composite after the return ($got) isn't salsa frame's picture ($want)"

# A joiner: V, from salsa frame's decode.
pt_hold J dev-rdp-a 12000
printf '%s\n' '{"wait_video": 1, "timeout_ms": 8000}' '{"close": true}' >"$W/join.script"
RC=0
"$DEV" probe watch --url "$SALSA_SWP" --insecure --join "$J_SID" --script "$W/join.script" --out "$W/join" \
  >"$W/join.out" 2>"$W/join.err" </dev/null || RC=$?
[[ $RC == 0 ]] || fail "the joiner got no VideoFrame within 8 s (exit $RC): $(tail -c 600 "$W/join.err")"
probe_done J 30 || fail "probe J didn't end"

# A lean target of A: Video too, and its own Epochs.
ready dev-rdp-a-lean 'video allowed, H.264 sent; .*epoch as video: reset in-channel' --profile video
wait_for 10 still A || fail "testenv A's screen didn't settle after the lean target's probe"
pt_hold LV dev-rdp-a-lean 9000 --away-at-ms 1000 --show-at-ms 2500 --lost-at-ms 5000
lean_video() { no_display "$LV_SID" && stats_at lv "$LV_SID" && jq_at "$W/lv.json" '.video.class == "lean"
  and .video.profile == "video" and .gfx.avc == true and (.gfx.codecs | keys) == ["avc420"] and .video.frame == null'; }
wait_for 5 lean_video || fail "LV: not a lean Video session with AVC420: $(jq -c '{class: .video.class, profile: .video.profile, gfx: (.gfx | {avc, codecs})}' "$W/lv.json")"
lean_back() { stats_at lv1 "$LV_SID" && jq_at "$W/lv1.json" '.video.epochs.forced == 2 and .video.primary.attached == true
  and .gfx.resets == 2 and .gfx.h264.idr >= 3'; }
wait_for 9 lean_back || fail "LV: away and back, then a Lost, didn't each come back at an Epoch with an IDR: $(epochs_json "$W/lv1.json") $(jq -c '.gfx.h264' "$W/lv1.json")"
no_display "$LV_SID" || fail "LV: the lean session has a display process"
probe_done LV 30 || fail "probe LV didn't end"
jq_at "$W/LV.json" '.error == null and .egresses == ["passthrough"] and .closed == "client_closed" and .composite != null' ||
  fail "LV: $(head -c 1000 "$W/LV.json")"
echo "ok: the Text and Video profiles through salsa serve, AVC420 and AVC444v2, a return, a joiner and a lean Video session"
