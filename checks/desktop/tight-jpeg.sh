#!/usr/bin/env bash
# Tight's JPEG passed through to a LAN primary, black-box, against TigerVNC (`salsa-dev testenv vnc
# --server tigervnc`), on gate 33's helpers: `salsa-dev probe desktop --egress passthrough
# --video-received` is a person's page on the loopback, a LAN.
# - It is served V, and comes to passthrough at the hub's forced Epoch (the adapter's refresh) once
#   its V link is a LAN's: its egresses are V, then the single-surface passthrough stream (`rects`
#   in the probe's words), the dev stats count it a passthrough viewer, and the adapter asks
#   TigerVNC for JPEG (`video.jpeg`, `tight.jpeg_asked`).
# - A smooth picture drawn then (smooth_x11.py, which no palette holds) comes as Tight's JPEG
#   (`tight.jpeg`), passed through as SWP's jpeg: the probe's salsa frame model decodes it into a
#   composite equal to the gateway's own picture, which salsa frame decoded from the same JPEGs
#   (`video.frame.jpeg_ms`) for V and the recording, and which isn't xwd's (it is lossy).
# - An agent's session on the same desktop meanwhile asks for no JPEG: its first observation is
#   the X screen's exactly (xwd) where the smooth picture is, and its dev stats count no JPEG asked
#   for or taken.
# - A watcher joins over V and gets its picture from that salsa frame.
set -euo pipefail
source "$REPO_ROOT/checks/33-gfx-passthrough-wasm-codecs-and/lib.sh"
source "$REPO_ROOT/checks/34-gfx-acks-resume-and-the/lib.sh"
# Gate 30's desk.py, for the agent's session (its lib brings 29's and 26's again: before anything
# starts, so no pid is forgotten).
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup33 EXIT

vnc_start T --server tigervnc
vnc_toml tiger "$T_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
serve_env

pt_hold P tiger 30000 --video-received --end-file "$W/P.end"
on_lan() {
  stats_at p0 "$P_SID" && jq_at "$W/p0.json" '.video.viewers.passthrough == 1 and .video.viewers.v == 0
    and .video.jpeg == true and .tight.jpeg_asked == true and .video.epochs.forced >= 1'
}
wait_for 15 on_lan || fail "the opener didn't come to passthrough with JPEG asked for: $(jq -c '{tight,
  video: (.video | {viewers, jpeg, epochs, degraded})}' "$W/p0.json")"

# The smooth picture's region, away from the pointer at the screen's centre.
REGION=(600 400 320 240)
python3 -I "$REPO_ROOT/checks/desktop/smooth_x11.py" "${T_DISPLAY#:}" "${REGION[@]}" ||
  fail "couldn't draw on the testenv"
jpegs() {
  stats_at p1 "$P_SID" && jq_at "$W/p1.json" '.tight.jpeg >= 1 and .video.frame.jpeg_ms.n >= 1'
}
wait_for 15 jpegs || fail "no JPEG reached salsa frame: $(jq -c '{rects, tight, frame: .video.frame.jpeg_ms}' "$W/p1.json")"

# An agent's session on the same desktop: no JPEG, and the screen exactly.
dj agent call session_open '{"target":"tiger","open_key":"jpeg-agent"}' --save "$W/agent"
jq -e '.is_error == false and (.images | length) == 1' "$W/agent.json" >/dev/null ||
  fail "the agent's session_open: $(head -c 600 "$W/agent.json")"
# Compared where the smooth picture is: the observation draws the pointer, which xwd leaves out.
seen=$(python3 -I "$REPO_ROOT/checks/desktop/region_rgb.py" "${REGION[@]}" "$W/agent-1.png") ||
  fail "the agent's observation has no ${REGION[*]} region"
screen=$(env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="$T_DISPLAY" xwd -root -silent |
  python3 -I "$REPO_ROOT/checks/desktop/region_rgb.py" "${REGION[@]}" -) || fail "no xwd of the testenv"
[[ $seen == "$screen" ]] || fail "the agent's observation of the smooth picture ($seen) isn't the X screen's ($screen)"
AH=$(jq -r .sc.handle "$W/agent.json")
stats_at a "$(sid_of "$AH")" || fail "no dev stats for the agent's session"
jq_at "$W/a.json" '.agent == true and .tight.jpeg_asked == false and .tight.jpeg == 0' ||
  fail "the agent's session and JPEG: $(jq -c '{agent, tight}' "$W/a.json")"
dj agent-close call session_close "{\"handle\":\"$AH\"}"
stats_at p1 "$P_SID" && jq_at "$W/p1.json" '.video.jpeg == true' || fail "the opener's JPEG stopped beside the agent"

printf '%s\n' '{"wait_video": 1, "timeout_ms": 8000}' '{"close": true}' >"$W/join.script"
"$DEV" probe watch --url "$SALSA_SWP" --insecure --join "$P_SID" --script "$W/join.script" --out "$W/J" \
  >"$W/J.json" 2>"$W/J.err" </dev/null || fail "the watcher got no V: $(head -c 600 "$W/J.json") $(tail -c 300 "$W/J.err")"

# The screen still (its join's refresh drawn too), the probe's picture is the gateway's, from the
# same JPEGs, and not xwd's.
sleep 1
stats_at p2 "$P_SID" || fail "no dev stats"
gateway=$(jq -er '.video.frame.picture | "\(.width) \(.height) \(.sha256)"' "$W/p2.json") || fail "no picture"
# All the probe was held for is read: it ends now, not at its 30 s hold (which was 25 s of waiting).
: >"$W/P.end"
probe_done P 40 || fail "the probe didn't end"
jq_at "$W/P.json" '.error == null and .egresses == ["v", "rects"] and .received >= 1 and .presented >= 1' ||
  fail "the probe: $(jq -c '{error, egresses, received, presented}' "$W/P.json")"
composite=$(composite_of P) || fail "the probe has no composite"
[[ $composite == "$gateway" ]] || fail "the probe's picture ($composite) isn't the gateway's ($gateway)"
[[ $composite != "$(xwd_rgb T)" ]] || fail "the picture is xwd's byte for byte: no JPEG drew it"
echo "Tight's JPEG: the LAN primary came to passthrough, TigerVNC's JPEG reached it and salsa frame as it came, the probe's picture the gateway's ($composite), an agent's observation xwd's, a watcher on V"
