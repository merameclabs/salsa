#!/usr/bin/env bash
# Gate 25: the named Playwright tests exist in desktop-video.spec.ts and
# desktop-video-perf.spec.ts. They run in gate 00's e2e check, three times.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
list=$(bash "${REPO_ROOT:-.}/checks/00-walking-skeleton/e2e-list.sh") || fail "playwright --list failed"
want() { # FILE TITLE
  local lines
  lines=$(grep -F -- "$2" <<<"$list" || true)
  [[ $lines == *"$1"* ]] || fail "no Playwright test titled '$2' in $1"
}
for t in "a vnc desktop opens over V, shows egress: v, and takes typing" \
  "with ?egress=rects the desktop stays lossless" \
  "a viewer who joins over V starts from a key frame" \
  "a dropped connection resumes over V from a key frame" \
  "the V stream follows the server's resize" \
  "a still screen comes exact over V, and again after it changes" \
  "a browser without the gateway's video codec in WebCodecs falls back to rects" \
  "a desktop larger than H.264 allows is scaled to fit"; do
  want desktop-video.spec.ts "$t"
done
want desktop-video-perf.spec.ts "V first frame, key-to-present against rects, and text legibility @video-perf"
echo ok
