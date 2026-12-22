#!/usr/bin/env bash
# Gate 49 (`measure broker`): V through the broker's software stand-in, in Chromium. Runs gate 25's
# @video-perf Playwright test alone, on one worker, with SALSA_E2E_GPU_TOML adding `[gpu] backend =
# "software"` to the e2e setup's --dev server, and prints its JSON: the first frame, V's
# key-to-present against rects' in the same run (v_added_ms), and the text corpus's luma PSNR,
# through the BT.601 limited-range path. The run's `encoder` must be the broker's, or the numbers
# measured something else.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
out="$GATE_TMP/broker-perf.json"
rm -f "$out"
SALSA_E2E_GPU_TOML=$'[gpu]\nbackend = "software"\n' SALSA_VIDEO_PERF_OUT="$out" \
  npm --prefix web run e2e -- --grep '@video-perf' --workers 1 >&2
[[ -s $out ]] || fail "the @video-perf test wrote nothing to $out"
jq -e '.encoder.kind == "broker" and .encoder.backend == "software"' "$out" >/dev/null ||
  fail "the run wasn't encoded by the broker: $(jq -c .encoder "$out")"
jq -e '(.first_frame_ms | .n >= 10 and (.p50 | type == "number"))
    and (.v_added_ms | type == "number")
    and (.text_luma_psnr_db | (.min | type == "number")
      and (.screens | keys == ["color-ls", "fixed-bw", "mono-wb", "small-gray"]))' "$out" >/dev/null ||
  fail "unexpected JSON: $(cat "$out")"
cat "$out"
