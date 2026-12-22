#!/usr/bin/env bash
# Gate 24: the golden vectors hold the named cases: a valid case for each new message (and for Open
# with only its target), and the invalid cases for the channels' rules, each with its error code.
# Rust (swp_golden_vectors) and TypeScript (vectors.test.ts) both run them.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
valid() { # NAME CHANNEL TYPE
  jq -e --arg n "$1" --argjson ch "$2" --arg ty "$3" '[.cases[] | select(.name == $n and .kind == "message"
    and .channel == $ch and .error == null and .message.type == $ty)] | length == 1' "$f" >/dev/null ||
    fail "no valid vector named $1 on channel $2 decoding to $3"
}
invalid() { # NAME CHANNEL CODE
  jq -e --arg n "$1" --argjson ch "$2" --arg e "$3" '[.cases[] | select(.name == $n and .kind == "message"
    and .channel == $ch and .error == $e)] | length == 1' "$f" >/dev/null ||
    fail "no vector named $1 on channel $2 with error $3"
}

valid epoch-start 16 Epoch
valid create-surface 16 CreateSurface
valid codec-zstd-raw 16 Codec
valid surface-to-surface-copyrect 16 SurfaceToSurface
valid frame-begin 16 FrameBegin
valid frame-end 16 FrameEnd
valid cursor-shape 4 CursorShape
valid cursor-shape-hidden 4 CursorShape
valid pointer-move 1 Pointer
valid pointer-wheel-down 1 Pointer
valid keysym-press 1 KeySym
valid input-notice-recording 1 Notice
valid open-target-only 0 Open
jq -e '[.cases[] | select(.name == "cursor-shape-hidden") | .message | .width == 0 and .height == 0
    and .pixels == ""] | all' "$f" >/dev/null || fail "cursor-shape-hidden isn't a 0x0 shape with empty pixels"
jq -e '[.cases[] | select(.name == "pointer-wheel-down") | .message.wheel == 2] | all' "$f" >/dev/null ||
  fail "pointer-wheel-down doesn't carry wheel 2"
jq -e '[.cases[] | select(.name == "open-target-only") | .message | has("cols") or has("rows") | not] | all' "$f" >/dev/null ||
  fail "open-target-only carries cols or rows"

for c in epoch-zero:invalid_value epoch-unknown-reason:invalid_value create-surface-zero-width:invalid_value \
  create-surface-over-8192:invalid_value create-surface-missing-height:missing_field codec-unknown-codec:invalid_value \
  codec-zero-height:invalid_value codec-empty-payload:invalid_value surface-to-surface-rect-three-values:invalid_value \
  surface-to-surface-points-odd:invalid_value surface-to-surface-zero-width:invalid_value frame-begin-zero:invalid_value \
  display-unknown-type:unknown_message_type; do
  invalid "${c%%:*}" 16 "${c#*:}"
done
for c in cursor-shape-pixels-short:invalid_value cursor-shape-over-256:invalid_value \
  cursor-shape-hotspot-outside:invalid_value; do
  invalid "${c%%:*}" 4 "${c#*:}"
done
for c in pointer-buttons-over-7:invalid_value pointer-wheel-five:invalid_value keysym-zero:invalid_value \
  keysym-over-29-bits:invalid_value keysym-missing-down:missing_field input-notice-bad-action:invalid_value; do
  invalid "${c%%:*}" 1 "${c#*:}"
done
echo "ok: the display, cursor and input channels' named vectors"
