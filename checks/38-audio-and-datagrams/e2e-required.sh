#!/usr/bin/env bash
# Gate 38: the named Playwright tests exist in desktop-audio.spec.ts, and the measure's in
# desktop-audio-perf.spec.ts. Gate 00's e2e check runs the first three times; the `audio` measure
# runs the second alone.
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
for t in "an rdp desktop plays the target's sound over WebTransport datagrams" \
  "over WSS the sound comes on the main stream with a deeper buffer" \
  "a lost datagram is rebuilt from the next frame's red copy" \
  "Mute silences the sound and stays on after a reload" \
  "the page's playout delay reaches the adapter's confirms" \
  "a vnc desktop shows no sound controls" \
  "pointer motion goes on datagrams over WebTransport, presses and releases on the stream" \
  "over WSS every Pointer goes on the stream, numbered from 1"; do
  want desktop-audio.spec.ts "$t"
done
want desktop-audio-perf.spec.ts "audio latency, underruns and bitrate @audio-perf"
echo ok
