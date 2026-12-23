#!/usr/bin/env bash
# The audit track recorded at the source (`docs/design/display-and-media.md` §7.5), black-box: a
# vnc desktop under `[recording] audit_track = true`, held for 2.5 s while the probe types.
# - Its recording verifies complete, and its JSONL holds `audit` records: the track's size and
#   codec first (the testenv's 1024 x 768, AV1), then a key frame, and any other access unit
#   after it.
# - `salsa recording export --format mp4` says its video is muxed from its audit track (no
#   replay), and ffprobe reads one AV1 stream of that size from it.
# - The edge's `recording_video` serves the same bytes, made from the audit track too (its log).
# - The dev stats of a session that runs count the track's pictures, keys and bytes.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT

rcli() { # NAME ARGS...: salsa recording ARGS on this server's state directory
  local name=$1
  shift
  cli "$name" recording "$@" --state-dir "$SALSA_STATE"
}

vnc_start A
{
  video_toml dev-vnc "$A_PORT"
  printf '[recording]\naudit_track = true\n'
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

hold_desktop rec dev-vnc 2500 --type 'echo audit-track'
counted() {
  dev_stats "$rec_SID" "$W/stats.json"
  jq -e '.video.frame.audit.pictures >= 1 and .video.frame.audit.keys >= 1
    and .video.frame.audit.bytes > 0 and .video.frame.audit.size == [1024, 768]' "$W/stats.json" >/dev/null
}
wait_for 5 counted || fail "salsa frame's stats count no audit track: $(jq -c .video.frame.audit "$W/stats.json")"
probe_done rec 15 || fail "the probe didn't end: $(tail -c 600 "$W/rec.err")"
SID=$rec_SID

complete() {
  rcli verify verify "$SID" --json
  [[ $RC == 0 ]] && jq -e '.ok == true and .state == "complete"' "$W/verify.out" >/dev/null
}
wait_for 10 complete || fail "the recording isn't complete: $(cat "$W/verify.out") $(cat "$W/verify.err")"

rcli jsonl export "$SID" --format jsonl
want_rc jsonl 0
python3 -I - "$W/jsonl.out" <<'PY' || fail "the audit records: $(head -c 600 "$W/jsonl.out")"
import base64
import json
import sys

audit = [base64.b64decode(r["data"]) for r in map(json.loads, open(sys.argv[1]))
         if r.get("kind") == "audit"]
assert len(audit) >= 2, f"{len(audit)} audit records"
assert audit[0] == bytes([1, 4, 0, 3, 0, 1]), f"the first isn't the size 1024 x 768 and AV1: {audit[0][:6]}"
assert audit[1][:2] == bytes([2, 1]), f"the second isn't a key frame: {audit[1][:2]}"
assert all(a[0] == 2 and a[1] in (0, 1) for a in audit[1:]), "an audit record after the size isn't an access unit"
print(f"ok: {len(audit)} audit records")
PY

rcli mp4 export "$SID" --format mp4
want_rc mp4 0
grep -qF "$SID: its video is muxed from its audit track" "$W/mp4.err" ||
  fail "the export didn't use the audit track: $(cat "$W/mp4.err")"
ffprobe -v error -show_entries stream=codec_name,width,height -of json "$W/mp4.out" >"$W/probe.json" 2>"$W/probe.err" ||
  fail "ffprobe can't read the export: $(cat "$W/probe.err")"
jq -e '.streams == [{"codec_name": "av1", "width": 1024, "height": 768}]' "$W/probe.json" >/dev/null ||
  fail "the export's streams: $(cat "$W/probe.json")"

code=$(curl -sSk -o "$W/video.mp4" -w '%{http_code}' "$SALSA_URL/api/v1/recordings/$SID/video") ||
  fail "GET …/video failed"
[[ $code == 200 ]] || fail "recording_video of $SID: HTTP $code: $(head -c 300 "$W/video.mp4")"
cmp -s "$W/video.mp4" "$W/mp4.out" || fail "the edge's video isn't the export's"
grep -q "recording video made from its audit track" "$SALSA_STATE/stderr" ||
  fail "the edge didn't make the video from the audit track: $(grep -i video "$SALSA_STATE/stderr" | tail -n 5)"
echo "audit-track: ok"
