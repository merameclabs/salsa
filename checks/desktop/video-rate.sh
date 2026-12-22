#!/usr/bin/env bash
# A video a person only watches keeps the frame rate the desktop draws, black-box. A vnc testenv and
# an rdp one each show ffplay's testsrc2 (640 × 360, 30 fps: every picture changes), and `salsa-dev
# probe desktop` opens each over V as a person who gives no input (no --attend). `salsa encode`
# paced all such output to 15 pictures a second; it now paces text alone. The dev stats' counters
# are read as they rise, until, within DEADLINE_S:
# - vnc: over some WINDOW_MS (and MIN_PICTURES pictures), `salsa encode` made at least MIN_FPS
#   access units with new content a second (`video.encode.frames` less its `refines`);
# - rdp: over some WINDOW_MS (and MIN_PICTURES pictures), it made at least 14 for every 15
#   pictures `salsa frame` offered it (`video.frame.pictures`): the old pace made 15 of 18 or
#   more a second. FreeRDP's shadow server draws as many a second as its client's
#   acknowledgements let it, from 16 up to 32 and fewer on a busy machine, so the rdp desktop's own
#   rate is the testenv's; that none of its pictures waits is Salsa's.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

MIN_FPS=28
WINDOW_MS=2000
MIN_PICTURES=30
DEADLINE_S=30

# Gate 45's video_on, without its second of waiting: the counters say whether it plays.
play() { # NAME
  local display_var="${1}_DISPLAY"
  env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="${!display_var}" SDL_VIDEODRIVER=x11 \
    ffplay -loglevel quiet -f lavfi -i testsrc2=size=640x360:rate=30 -left 200 -top 150 \
    >/dev/null 2>&1 </dev/null &
  VIDEO_PIDS+=("$!")
}

# Reads the session's counters until `jq FILTER` holds of what rose between two readings at least
# WINDOW_MS and MIN_PICTURES pictures apart ({ms, pictures, content}): at each reading, of it and
# the nearest one that far before it.
watch() { # NAME TARGET FILTER WHAT
  local name=$1 target=$2 filter=$3 what=$4 sid_var="${1}_SID" t0 now last=""
  hold_desktop "$name" "$target" $(((DEADLINE_S + 10) * 1000)) --egress v --video-received \
    --end-file "$W/$name.end"
  : >"$W/$name.readings"
  t0=$(mono_ms)
  while now=$(mono_ms) && ((now - t0 < DEADLINE_S * 1000)); do
    dev_stats "${!sid_var}" "$W/$name-stats.json"
    jq -c --argjson ms "$now" '{$ms, pictures: (.video.frame.pictures // 0),
      content: ((.video.encode.frames // 0) - (.video.encode.refines // 0))}' \
      "$W/$name-stats.json" >>"$W/$name.readings"
    last=$(jq -cs --argjson w "$WINDOW_MS" --argjson p "$MIN_PICTURES" '.[-1] as $b
      | [.[] | select($b.ms - .ms >= $w and $b.pictures - .pictures >= $p)] | .[-1] as $a
      | if $a == null then empty else {
          ms: ($b.ms - $a.ms), pictures: ($b.pictures - $a.pictures), content: ($b.content - $a.content)
        } end' "$W/$name.readings")
    if [[ -n $last ]] && jq -en --argjson d "$last" --argjson fps "$MIN_FPS" "\$d | $filter" >/dev/null; then
      : >"$W/$name.end"
      probe_done "$name" 15 || fail "the $target probe didn't end"
      jq -e '.error == null and .egress == "v"' "$W/$name.json" >/dev/null ||
        fail "the $target probe: $(head -c 600 "$W/$name.json") $(tail -c 400 "$W/$name.err")"
      echo "$target: $last"
      return 0
    fi
    sleep 0.05
  done
  fail "$target, a video nobody is at the keys for: $what; at the end: ${last:-no reading} (encode: $(jq -c '.video.encode | {frames, refines, bitrate}' "$W/$name-stats.json"))"
}

vnc_start V
rdp_start R
play V
{
  vnc_toml dev-vnc "$V_PORT"
  rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"

watch vnc dev-vnc '.content * 1000 >= $fps * .ms' \
  "salsa encode never made $MIN_FPS pictures a second of a 30 fps video"
play R
watch rdp dev-rdp '.content * 15 >= .pictures * 14' \
  "salsa encode never made 14 of every 15 pictures the desktop drew"
echo ok
