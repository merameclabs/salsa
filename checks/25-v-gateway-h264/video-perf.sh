#!/usr/bin/env bash
# Gate 25: V in Chromium (`measure video`). Runs the @video-perf Playwright test alone, on one
# worker, and prints its JSON. Playwright's own output goes to stderr.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/video-perf.json"
rm -f "$out"
SALSA_VIDEO_PERF_OUT="$out" npm --prefix web run e2e -- --grep '@video-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @video-perf test wrote nothing to $out"
jq -e '(.first_frame_ms | .n >= 10 and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.rects_key_to_present_ms | (.n | type == "number") and (.p50 | type == "number"))
    and (.v_key_to_present_ms | (.n | type == "number") and (.p50 | type == "number") and (.p95 | type == "number"))
    and (.v_added_ms | type == "number")
    and (.text_luma_psnr_db | (.min | type == "number")
      and (.screens | keys == ["color-ls", "fixed-bw", "mono-wb", "small-gray"]))' "$out" >/dev/null ||
  fail "unexpected JSON: $(cat "$out")"
cat "$out"
