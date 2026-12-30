#!/usr/bin/env bash
# Tight's JPEG holds through a video, black-box, against TigerVNC (`salsa-dev testenv vnc --server
# tigervnc`): a person's page on the loopback (a LAN, `probe desktop --egress passthrough
# --video-received`), its pointer moving as a person's at the controls does (`--attend`), comes
# to passthrough with JPEG asked for while ffplay's testsrc2 plays (desk video's picture: 640 × 360,
# 30 fps), and the session stays up for 70 s of it, taking JPEG all the while.
# TigerVNC (SMsgWriter::writeFramebufferUpdateEnd) ends an update whose header counted 0 rects with
# a LastRect marker whether the session asked for LastRect or not, and with video, JPEG and the
# client's pointer moving it writes such an update; an adapter that reads the marker as two empty
# updates and a message of type 255 fails the session as target_protocol, 0.4 to 35 s after JPEG
# comes on. A person's session asks for LastRect (rfb_last_rect_ends_an_update), so TigerVNC's
# counts are 0xFFFF. Without the pointer (no --attend) no such update comes in 70 s.
set -euo pipefail
source "$REPO_ROOT/checks/33-gfx-passthrough-wasm-codecs-and/lib.sh"
source "$REPO_ROOT/checks/34-gfx-acks-resume-and-the/lib.sh"
trap cleanup33 EXIT

LAN_S=20
PLAY_S=70
# The probe holds until the check has seen PLAY_S of the video ($W/P.end); this long at most, with
# time for LAN_S, PLAY_S and slow looks. A hold that ended by itself first read as a dead adapter.
HOLD_S=$((LAN_S + PLAY_S + 60))

vnc_start T --server tigervnc
env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="$T_DISPLAY" SDL_VIDEODRIVER=x11 \
  ffplay -loglevel quiet -f lavfi -i testsrc2=size=640x360:rate=30 -left 200 -top 150 -noborder \
  >/dev/null 2>&1 </dev/null &
VIDEO_PIDS+=("$!")
VIDEO_ENVS+=(T)
sleep 1
alive "$!" || fail "ffplay didn't start on testenv T"
vnc_toml tiger "$T_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

pt_hold P tiger $((HOLD_S * 1000)) --video-received --attend 900,700,100 --end-file "$W/P.end"
on_lan() {
  stats_at p0 "$P_SID" && jq_at "$W/p0.json" '.video.viewers.passthrough == 1 and .video.jpeg == true
    and .tight.jpeg_asked == true and .tight.jpeg >= 1'
}
wait_for $LAN_S on_lan || fail "the opener didn't come to passthrough taking JPEG of the video: $(jq -c '{tight,
  video: (.video | {viewers, jpeg, epochs, degraded})}' "$W/p0.json")"

# Every 5 s for PLAY_S: the session's adapter alive, JPEG still asked for and still coming.
t0=$(mono_ms)
last=$(jq -r .tight.jpeg "$W/p0.json")
while (($(mono_ms) - t0 < PLAY_S * 1000)); do
  sleep 5
  s=$((($(mono_ms) - t0) / 1000))
  alive "$P_PID" || fail "the session's adapter ended ${s} s into the video with JPEG on: $(grep -ih violation "$SALSA_STATE/stdout" "$SALSA_STATE/stderr" | tail -c 600)"
  stats_at p1 "$P_SID" || fail "no dev stats ${s} s into the video: the session is gone ($(tail -c 400 "$W/P.err"))"
  jq_at "$W/p1.json" ".tight.jpeg_asked == true and .tight.jpeg > $last" ||
    fail "${s} s into the video, no more JPEG: $(jq -c '{tight, video: (.video | {viewers, jpeg})}' "$W/p1.json")"
  last=$(jq -r .tight.jpeg "$W/p1.json")
done

touch "$W/P.end"
probe_done P 30 || fail "the probe didn't end"
jq_at "$W/P.json" '.error == null and .egresses == ["v", "rects"] and .received >= 1' ||
  fail "the probe: $(jq -c '{error, egresses, received, presented}' "$W/P.json")"
echo "Tight's JPEG through ${PLAY_S} s of video on TigerVNC: the passthrough primary's session stayed up, ${last} JPEG rects taken"
