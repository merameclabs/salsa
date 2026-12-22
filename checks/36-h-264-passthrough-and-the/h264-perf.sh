#!/usr/bin/env bash
# Gate 36: H.264 passthrough in Chromium (`measure pt_h264`). Keeps the CPUs awake (the browser's
# processes and salsa frame sleep and wake many times a second, and the reference machine slows a
# vCPU that just woke), runs the @h264-perf Playwright test alone on one worker with
# SALSA_H264_PERF_OUT set, and prints the JSON object it wrote there:
#   "client_cpu_pct"      the renderer processes, SwiftShader's GPU process apart, over 15 s of a
#                         1920x1080 AVC420 desktop playing testsrc2 (640x360, 30 fps)
#   "decode_ms"           {n, p50, p95}: passthrough.h264.decode_ms, a view's chunk to its picture
#   "fps"                 presents a second
#   "frame_cpu_pct"       salsa frame's CPU over the window (OpenH264)
#   "avc_kbps", "progressive_kbps", "bytes_ratio"
#                         gfx.codec_bytes' growth over the window for AVC420, and for a 1920x1080
#                         Progressive desktop playing the same video; their ratio
# Playwright's own output goes to stderr.
set -euo pipefail
source "$REPO_ROOT/checks/25-v-gateway-h264/lib.sh"
trap cleanup25 EXIT
out="$GATE_TMP/h264-perf.json"
rm -f "$out"
keep_awake
SALSA_H264_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@h264-perf' --workers 1 >&2
let_sleep
[[ -s $out ]] || fail "the @h264-perf test wrote nothing to $out"
jq -e 'def stat: (.n | type == "number") and (.p50 | type == "number") and (.p95 | type == "number");
    (.decode_ms | stat and .n >= 1)
    and ([.client_cpu_pct, .fps, .frame_cpu_pct, .avc_kbps, .progressive_kbps, .bytes_ratio] | all(type == "number"))
    and .progressive_kbps > 0' "$out" >/dev/null || fail "unexpected JSON: $(cat "$out")"
cat "$out"
