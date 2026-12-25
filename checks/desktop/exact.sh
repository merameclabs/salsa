#!/usr/bin/env bash
# A still screen comes exact over the video, black-box, in --dev, on a 1024x768 vnc testenv whose
# xterm holds lines of coloured text (thin strokes of saturated colour: what a video's
# half-resolution colour softens most). `salsa-dev probe desktop` stands for a page that says it
# takes `Exact` (SALSA_DEV_EXACT names where it keeps the parts), opens over V and holds.
# - Within 4 s of the open it has `Exact` parts that cover the whole screen, and each part's PNG
#   is the X screen's pixels at its place, byte for byte.
# - A key typed then changes one cell: the parts that come after it cover what the video coded
#   again (a few tiles), not the screen, and are the X screen's pixels too.
# - The dev stats: the screen settled, parts sent, nothing left stale.
# - A probe that doesn't say it takes them is sent none.
set -euo pipefail
source "$REPO_ROOT/checks/36-h-264-passthrough-and-the/lib.sh"
trap cleanup36 EXIT

vnc_start V
x11 V xterm -geometry 120x40+20+20 -bg black -fa Monospace -fs 9 -e sh -c '
  for i in $(seq 36); do
    printf "\033[3%dm%3d the quick brown fox jumps over the lazy dog 0123456789 fn main() { let x = [1, 2, 3]; }\n" $((i % 8)) $i
  done
  exec sh' >/dev/null 2>&1 </dev/null &
TEXT=$!
sleep 2
alive "$TEXT" || fail "the xterm of text didn't start"
video_toml dev-vnc "$V_PORT" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

# compare DIR FROM: the parts in DIR numbered FROM or later, drawn in their order, show the X
# screen's pixels at every place they cover; prints the pixels they cover together (each place
# once).
compare() {
  xwd_file V "$W/screen.rgb" >/dev/null
  local f
  for f in "$1"/*.png; do
    png_rgb "$f" "$f.rgb" >/dev/null
  done
  python3 -I - "$W/screen.rgb" "$1" "$2" <<'PY'
import os
import sys

screen = open(sys.argv[1], "rb").read()
W, H = 1024, 768
assert len(screen) == W * H * 3, len(screen)
covered = set()
# The parts in the order they came: a later one is drawn over an earlier one, as the page draws
# them (a small change of the still screen comes as it is, and the next change at its place
# after it), so each place is judged by what the last part there left.
shown = bytearray(W * H * 3)
parts = []
for name in sorted(os.listdir(sys.argv[2])):
    if not name.endswith(".png"):
        continue
    n, x, y, w, h = (int(v) for v in name[:-4].split("-"))
    if n < int(sys.argv[3]):
        continue
    part = open(os.path.join(sys.argv[2], name + ".rgb"), "rb").read()
    assert len(part) == w * h * 3, f"{name}: {len(part)} bytes"
    for row in range(h):
        at = ((y + row) * W + x) * 3
        shown[at:at + w * 3] = part[row * w * 3:(row + 1) * w * 3]
    parts.append((name, x, y, w, h))
for name, x, y, w, h in parts:
    for row in range(h):
        at = ((y + row) * W + x) * 3
        if shown[at:at + w * 3] != screen[at:at + w * 3]:
            sys.exit(f"{name}: row {row} isn't the X screen's, with the parts after it drawn")
    covered.update((x + i, y + j) for j in range(0, h, 16) for i in range(0, w, 16))
print(len(covered) * 256)
PY
}

mkdir "$W/exact"
export SALSA_DEV_EXACT="$W/exact"
hold_desktop E dev-vnc 9000 --egress v --video-received
unset SALSA_DEV_EXACT
sleep 4
first=$(find "$W/exact" -name '*.png' | wc -l)
((first >= 1)) || fail "no Exact part within 4 s of the open: $(dev_stats "$E_SID" "$W/s.json"; jq -c .video.exact "$W/s.json")"
area=$(compare "$W/exact" 1) || fail "the first parts: $area"
((area == 1024 * 768)) || fail "the first parts cover $area pixels, not the screen's $((1024 * 768))"
dev_stats "$E_SID" "$W/s1.json"
jq -e '.video.exact | .settled and .stale == 0 and .parts >= 1 and .bytes > 0' "$W/s1.json" >/dev/null ||
  fail "the dev stats after the first parts: $(jq -c .video.exact "$W/s1.json")"
echo "ok: $first Exact parts cover the screen, each the X screen's pixels ($(jq .video.exact.bytes "$W/s1.json") bytes)"

# One key: what the video coded again comes exact again, and nothing else.
x11 V xdotool search --class XTerm windowfocus --sync >/dev/null 2>&1 || fail "the xterm didn't take the focus"
x11 V xdotool type x
sleep 3
all=$(find "$W/exact" -name '*.png' | wc -l)
((all > first)) || fail "no Exact part after a key: $(dev_stats "$E_SID" "$W/s.json"; jq -c .video.exact "$W/s.json")"
area=$(compare "$W/exact" $((first + 1))) || fail "the parts after a key: $area"
((area <= 1024 * 64 * 2)) || fail "the parts after one key cover $area pixels: more than two rows of tiles"
probe_done E 30 || fail "the probe didn't end: $(tail -c 400 "$W/E.err")"
jq -e --argjson n "$all" '.error == null and .egress == "v" and .exact.parts == $n' "$W/E.json" >/dev/null ||
  fail "the probe: $(jq -c '{error, egress, exact}' "$W/E.json")"
echo "ok: after one key, $((all - first)) part(s) of $area pixels, the X screen's"

# A page that doesn't say it takes them gets none (the probe ends a stream that sends one).
desktop P dev-vnc --egress v --hold-ms 3000
[[ $RC == 0 ]] || fail "a probe that takes no Exact exited $RC: $(tail -c 400 "$W/P.err")"
jq -e '.error == null and .exact.parts == 0 and .frames >= 1' "$W/P.json" >/dev/null ||
  fail "a probe that takes no Exact: $(jq -c '{error, exact, frames}' "$W/P.json")"
echo "ok: a client that doesn't say it takes them is sent none"
kill "$TEXT" 2>/dev/null || true
