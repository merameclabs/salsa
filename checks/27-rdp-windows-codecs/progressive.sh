#!/usr/bin/env bash
# Gate 27: an rdp desktop whose server sends Progressive, black-box, with `salsa-dev testenv rdp
# --codec progressive` (FreeRDP's shadow server with Progressive on) and `salsa-dev probe desktop`.
# - The testenv's JSON names its codec, `planar` by default; another codec is a usage error.
# - The open: egress v, an AV1 codec, surface and picture 1024x768, a first frame within 5 s, a key
#   frame, one epoch, closed by Close.
# - Typing as scancodes reaches the shell, and the pointer lands where it was sent.
# - The dev stats: the adapter forwarded Progressive and nothing else, counted its bytes, dropped no
#   frame (a Progressive repaint is never dropped) and acknowledged every frame but those in
#   flight; no fill, copy or cache command came; salsa frame timed its Progressive decodes.
# - The session's recording verifies complete, and its display stream holds Codec messages of codec
#   5 and no message type over 13.
# - Nothing of the session is left after Close.
set -euo pipefail
source "$REPO_ROOT/checks/27-rdp-windows-codecs/lib.sh"
trap cleanup27 EXIT

# --- The testenv's codec -------------------------------------------------------------------------------
rdp_start P --codec progressive
jq -e '.codec == "progressive"' "$P_OUT" >/dev/null ||
  fail "testenv rdp --codec progressive doesn't say codec progressive: $(cat "$P_OUT")"
rdp_start A
jq -e '.codec == "planar"' "$A_OUT" >/dev/null || fail "testenv rdp doesn't say codec planar: $(cat "$A_OUT")"
rdp_stop A || fail "the planar testenv didn't stop within 10 s"
RC=0
"$DEV" testenv rdp --codec h264 --password-file "$P_OUT.pw" --json >"$W/bad-codec.out" 2>"$W/bad-codec.err" </dev/null || RC=$?
[[ $RC == 2 ]] || fail "testenv rdp --codec h264 exited $RC, want a usage error (2): $(head -c 300 "$W/bad-codec.err")"

rdp_toml dev-rdp-progressive "$P_PORT" "$P_CERT" prog-pw "$P_USER" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret prog-pw dev-rdp-progressive "$P_PASSWORD"

# --- The open ------------------------------------------------------------------------------------------
desktop o1 dev-rdp-progressive --hold-ms 2000
[[ $RC == 0 ]] || fail "o1: the probe exited $RC: $(tail -c 600 "$W/o1.err")"
jq -e '.error == null and .egress == "v" and (.codec | test("^av01\\.0\\.[0-9]{2}M\\.08$"))
    and (.first_frame_ms | type == "number" and . <= 5000) and .surface == [1024, 768] and .picture == [1024, 768]
    and .frames >= 1 and .keyframes >= 1 and .epochs == 1 and .closed == "client_closed"' "$W/o1.json" >/dev/null ||
  fail "o1: $(cat "$W/o1.json") $(tail -c 400 "$W/o1.err")"

# --- Typing and the pointer -----------------------------------------------------------------------------
hold_desktop T dev-rdp-progressive 15000 --type 'echo typed-over-progressive > prog.txt' --scancodes
display_pids T
typed() { [[ -f $P_DIR/prog.txt ]] && grep -qx 'typed-over-progressive' "$P_DIR/prog.txt"; }
wait_for 5 typed || fail "typing as scancodes didn't reach the shell: $(cat "$P_DIR/prog.txt" 2>/dev/null)"
x11 P xdotool getmouselocation --shell >"$W/mouse" || fail "xdotool getmouselocation failed"
if ! grep -qx 'X=100' "$W/mouse" || ! grep -qx 'Y=100' "$W/mouse"; then
  fail "the pointer isn't at (100, 100): $(cat "$W/mouse")"
fi

# --- The dev stats --------------------------------------------------------------------------------------
gfx_progressive() { # the repaints keep coming, 32 a second: a few frames are always in flight
  dev_stats "$T_SID" "$W/stats-t.json" &&
    jq -e --argjson f "$T_FRAME" '.video.frame.pid == $f
      and (.gfx.caps | test("^10\\.[2-7]$"))
      and ((.gfx.codecs | keys) == ["progressive"]) and (.gfx.codecs.progressive >= 30)
      and (.gfx.codec_bytes.progressive >= 100000)
      and (.gfx.payload_max | . >= 1000 and . <= 1048512)
      and (.gfx.frames >= 30) and (.gfx.dropped == 0) and (.gfx.acked >= 30) and (.gfx.frames - .gfx.acked <= 6)
      and (.gfx.commands == {}) and (.gfx.cache == {"slots": 0, "bytes": 0})
      and (.gfx.unframed == 0) and (.gfx.replaced == 0)
      and (.video.frame.progressive_ms | .n >= 30 and (.p50 | type == "number") and (.p95 | type == "number"))
      and (.video.frame.clearcodec_ms.n == 0) and (.video.frame.cache == {"slots": 0, "bytes": 0})' \
      "$W/stats-t.json" >/dev/null
}
wait_for 10 gfx_progressive ||
  fail "the Progressive session's dev stats: $(jq -c '{gfx, frame: .video.frame}' "$W/stats-t.json" | head -c 1200)"
probe_done T 30 || fail "the typing probe didn't end"
jq -e '.error == null and .closed == "client_closed"' "$W/T.json" >/dev/null || fail "T: $(cat "$W/T.json")"

# --- The recording --------------------------------------------------------------------------------------
complete() {
  cli verify recording verify "$T_SID" --json --state-dir "$SALSA_STATE"
  [[ $RC == 0 ]] && jq -e '.ok == true and .state == "complete"' "$W/verify.out" >/dev/null
}
wait_for 10 complete || fail "the recording isn't complete: $(cat "$W/verify.out") $(cat "$W/verify.err")"
cli jsonl recording export "$T_SID" --format jsonl --state-dir "$SALSA_STATE"
want_rc jsonl 0
python3 -I - "$W/jsonl.out" <<'PY' || fail "the JSONL export: $(head -c 600 "$W/jsonl.out")"
import base64
import json
import sys

lines = [json.loads(line) for line in open(sys.argv[1])]
header = lines[0]["header"]
assert header["kind"] == "desktop" and header["target"] == "dev-rdp-progressive", header
records = [line for line in lines[1:] if "end" not in line]
display = [base64.b64decode(r["data"]) for r in records if r["kind"] == "display"]
types = [d[0] for d in display]
assert types[:2] == [1, 7], f"the display stream starts {types[:4]}, want Epoch then Layout"
assert all(1 <= t <= 13 for t in types), f"a display record of an unknown type: {sorted(set(types))}"
# A Codec message: type 3, then tag 1 (the surface) and tag 2 (the codec), each one byte long here.
codecs = [d for d in display if d[0] == 3]
assert len(codecs) >= 30, f"{len(codecs)} Codec records, want at least 30"
for d in codecs:
    assert d[1] == 1 and d[2] == 1 and d[4] == 2 and d[5] == 1, f"a Codec record's first fields: {d[:8].hex()}"
    assert d[6] == 5, f"a Codec record of codec {d[6]}, want 5 (progressive)"
print(f"ok: {len(codecs)} Progressive Codec records")
PY

# --- Nothing is left ------------------------------------------------------------------------------------
wait_for 5 adapters_are 0 || fail "an adapter is left after Close"
if display_of frame "$T_SID" >/dev/null 2>&1 || display_of encode "$T_SID" >/dev/null 2>&1; then
  fail "a display process of session $T_SID is left after Close"
fi
echo ok
