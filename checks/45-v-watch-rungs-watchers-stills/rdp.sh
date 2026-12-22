#!/usr/bin/env bash
# Gate 45: watchers of an rdp session on FreeRDP's shadow server, in
# --dev. The opener is on passthrough, so no native rung runs: two V watchers share the watch rung,
# each with a still before its key frame, and the opener gets no new Epoch and no video. A stills
# watcher of the same session gets stills.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

rdp_start R
v_env "$(rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER")"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"
hold_desktop P dev-rdp 30000 --egress passthrough
# A joiner's still needs a picture in salsa frame (with none, nothing waits).
composed() { dev_stats "$P_SID" "$W/f.json" && jq_at "$W/f.json" '.video.frame_done != null'; }
wait_for 15 composed || fail "salsa frame composed nothing of the rdp session: $(jq -c .video "$W/f.json" | head -c 600)"

steps "$W/v.script" '{"wait_key": 1, "timeout_ms": 15000}' "{\"wait_file\": \"$W/end.cue\", \"timeout_ms\": 60000}" '{"close": true}'
watcher V1 "$P_SID" "$W/v.script" --decode
watcher V2 "$P_SID" "$W/v.script" --decode
for n in V1 V2; do
  wait_for 15 ev "$n" 'any(.[]; .type == "VideoFrame" and .key)' || fail "rdp watcher $n got no key frame: $(evs "$n")"
  ev "$n" '(map(.type) | index("Still")) as $s | (map(.type) | index("VideoConfig")) as $c
    | $s != null and $c != null and $s < $c and ([.[] | select(.type == "Still")][0] | .reason == "join" and .jpeg == true)' ||
    fail "rdp watcher $n: a join still before the VideoConfig: $(evs "$n")"
done
dev_stats "$P_SID" "$W/r.json"
jq_at "$W/r.json" '.video.rungs.native.wanted == false and .video.encode.rungs.native == null
    and .video.rungs.watch.wanted == true and .video.rungs.watch.slots == 2
    and .video.viewers == {"v": 2, "rects": 0, "passthrough": 1}' ||
  fail "the rdp session's rungs: $(jq -c '{rungs: .video.rungs, viewers: .video.viewers, encode: .video.encode.rungs}' "$W/r.json" | head -c 1000)"
echo "ok: an rdp opener on passthrough runs no native rung; its two watchers share the watch rung"

steps "$W/s.script" '{"wait_still": 1, "timeout_ms": 10000}' '{"close": true}'
pw S "$P_SID" "$W/s.script" --egress stills
[[ $RC == 0 ]] || fail "a stills watcher of the rdp session: $(tail -c 600 "$W/S.err")"
ev S '[.[] | select(.type == "Still")][0] | .reason == "stills" and .jpeg == true' || fail "the rdp stills watcher: $(evs S)"
echo "ok: an rdp session takes a stills watcher"

cue end
for n in V1 V2; do
  pw_done "$n" 20 || fail "rdp watcher $n ended with $RC: $(tail -c 600 "$W/$n.err")"
  jq_at "$W/$n/video.json" '.decode_errors == 0 and .decoded == .frames' || fail "rdp watcher $n's decode: $(cat "$W/$n/video.json")"
done
probe_done P 60 || fail "the passthrough opener didn't end"
jq_at "$W/P.json" '.error == null and .egresses == ["passthrough"] and .epochs == 1 and .keyframes == 0' ||
  fail "the passthrough opener while watchers joined: $(head -c 1000 "$W/P.json")"
echo "ok: the passthrough opener got no new Epoch and no video while two watchers joined"
