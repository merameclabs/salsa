#!/usr/bin/env bash
# Gate 45's measure: release builds, salsa serve --dev, a 1920x1080 vnc
# testenv playing ffplay's testsrc2.
# - Baseline: an opener (session X) alone, its native rung's access units over 10 s, every CPU awake.
# - Watched: a new opener (session Y) with watchers A and B reading and S stalled (64 KiB receive
#   buffer): Y's native rung's access units over 10 s, every CPU awake, and its native gateway_ms.
# - Joins: 30 watchers of Y, one after another, each 0-1.5 s after the last one's key frame:
#   Join -> first Still, Join -> first key frame.
# - Stills: a stills watcher of Y over 10 s: the stills' sizes; salsa frame's stills.us.
# Each opener is a person at the controls (`--attend`, a Pointer that doesn't move every 100 ms):
# without input the edge paces the native rung as output nobody is typing at, 15 of the video's 30
# pictures a second, and its gateway samples would count that pace's wait, which the person at the
# keys, whose latency T2v is, never has.
# Prints {"join_still_ms", "join_key_ms", "native_fps_ratio", "native_gateway_ms", "still_ms",
# "still_kb"} on stdout; everything else goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

pct() { # JSON-ARRAY-ON-STDIN -> {n, p50, p95, max}
  jq -c 'sort as $s | ($s | length) as $n
    | {n: $n, p50: (if $n > 0 then $s[(($n - 1) * 50 / 100 | floor)] else null end),
       p95: (if $n > 0 then $s[(($n - 1) * 95 / 100 | floor)] else null end),
       max: (if $n > 0 then $s[-1] else null end)}'
}
native_frames() { # SID
  dev_stats "$1" "$W/nf.json"
  jq -r '.video.encode.rungs.native.frames' "$W/nf.json"
}

vnc_start D --size 1920x1080 >&2
v_env "$(video_toml dev-vnc "$D_PORT")" >&2
video_on D >&2

# --- Baseline -------------------------------------------------------------------------------------
opener X dev-vnc 20000 --attend 100,100,100 >&2
sleep 3
keep_awake >&2
f0=$(native_frames "$X_SID")
sleep 10
f1=$(native_frames "$X_SID")
let_sleep >&2
probe_done X 30 || fail "the baseline opener didn't end"
RATE0=$(jq -n --argjson a "$f0" --argjson b "$f1" '($b - $a) / 10')

# --- Watched ----------------------------------------------------------------------------------------
opener Y dev-vnc 400000 --attend 100,100,100 >&2
steps "$W/ab.script" '{"wait_key": 1, "timeout_ms": 10000}' "{\"wait_file\": \"$W/ab.cue\", \"timeout_ms\": 300000}" '{"close": true}'
steps "$W/s.script" '{"wait_key": 1, "timeout_ms": 10000}' '{"stall_ms": 14000}' '{"close": true}'
watcher A "$Y_SID" "$W/ab.script" >&2
watcher B "$Y_SID" "$W/ab.script" >&2
watcher S "$Y_SID" "$W/s.script" --rcvbuf 65536 >&2
sleep 2
keep_awake >&2
f0=$(native_frames "$Y_SID")
sleep 10
f1=$(native_frames "$Y_SID")
let_sleep >&2
dev_stats "$Y_SID" "$W/watched.json"
RATE1=$(jq -n --argjson a "$f0" --argjson b "$f1" '($b - $a) / 10')
GATEWAY=$(jq -c '.video.rungs.native.gateway_ms | {p50, p95}' "$W/watched.json")
pw_done S 30 || true
cue ab
pw_done A 20 || fail "watcher A ended with $RC"
pw_done B 20 || fail "watcher B ended with $RC"

# --- Joins ----------------------------------------------------------------------------------------
steps "$W/j.script" '{"wait_key": 1, "timeout_ms": 10000}' '{"close": true}'
: >"$W/still.ms"
: >"$W/key.ms"
for ((i = 0; i < 30; i++)); do
  pw "J$i" "$Y_SID" "$W/j.script"
  [[ $RC == 0 ]] || fail "join $i ended with $RC: $(tail -c 600 "$W/J$i.err")"
  jq -s '[.[] | select(.type == "Still")][0].t_ms' "$W/J$i/events.jsonl" >>"$W/still.ms"
  jq -s '[.[] | select(.type == "VideoFrame" and .key)][0].t_ms' "$W/J$i/events.jsonl" >>"$W/key.ms"
  sleep "$(awk -v r="$RANDOM" 'BEGIN { printf "%.2f", r / 32767 * 1.5 }')"
done
JOIN_STILL=$(jq -s 'map(select(. != null))' "$W/still.ms" | pct)
JOIN_KEY=$(jq -s 'map(select(. != null))' "$W/key.ms" | pct)

# --- Stills -----------------------------------------------------------------------------------------
steps "$W/t.script" '{"wait_still": 1, "timeout_ms": 5000}' '{"sleep_ms": 10000}' '{"close": true}'
pw T "$Y_SID" "$W/t.script" --egress stills
[[ $RC == 0 ]] || fail "the stills watcher ended with $RC: $(tail -c 600 "$W/T.err")"
STILL_KB=$(jq -s '[.[] | select(.type == "Still") | .bytes / 1024]' "$W/T/events.jsonl" | pct)
dev_stats "$Y_SID" "$W/stills.json"
STILL_MS=$(jq -c '.video.frame.stills.us | {n, p50: (.p50 / 1000), p95: (.p95 / 1000)}' "$W/stills.json")

jq -nc --argjson still "$JOIN_STILL" --argjson key "$JOIN_KEY" --argjson r0 "$RATE0" --argjson r1 "$RATE1" \
  --argjson gw "$GATEWAY" --argjson sms "$STILL_MS" --argjson skb "$STILL_KB" \
  '{join_still_ms: $still, join_key_ms: $key, native_fps: {alone: $r0, watched: $r1},
    native_fps_ratio: (if $r0 > 0 then $r1 / $r0 else 0 end), native_gateway_ms: $gw, still_ms: $sms,
    still_kb: $skb}'
