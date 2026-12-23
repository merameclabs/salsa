#!/usr/bin/env bash
# Gate 26: opening rdp desktops, black-box, with `salsa-dev testenv rdp` (FreeRDP's shadow server on
# Xvfb) and `salsa-dev probe desktop`.
# - The default open: egress v, an AV1 codec, surface and picture 1024x768, a first frame within
#   5 s, a key frame, one epoch, closed by Close. `rdp connected` is logged with the server, the
#   confirmed GFX version and the size asked for (1024x768, or Open.size's).
# - --egress rects is refused with egress_unsupported.
# - Typing as scancodes reaches the shell, the pointer lands where it was sent, and a cursor shape
#   comes.
# - salsa frame's picture equals the X server's screenshot, byte for byte, once the screen is still.
# - The dev stats: the adapter's GFX counts show only the codecs this gate covers, Planar among
#   them, the idle repaints dropped, and every frame acknowledged; the display processes' pids.
# - The session's recording verifies complete, lists as desktop on dev-rdp, and its JSONL holds the
#   layout epoch's messages and no input.
# - Agents open the target, and salsa exec on it says a desktop runs no jobs.
set -euo pipefail
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
trap cleanup26 EXIT

rdp_start A
rdp_toml dev-rdp "$A_PORT" "$A_CERT" dev-rdp-pw "$A_USER" >"$W/salsa.toml"
jobs_env_toml=$(cat "$W/salsa.toml")
# The agent API (gate 05's) for the refusal below; its test sshd is dev-ssh.
jobs_env "$jobs_env_toml"
secret dev-rdp-pw dev-rdp "$A_PASSWORD"

# --- The default open --------------------------------------------------------------------------------
desktop o1 dev-rdp --hold-ms 2000
[[ $RC == 0 ]] || fail "o1: the probe exited $RC: $(tail -c 600 "$W/o1.err")"
jq -e '.error == null and .egress == "v" and (.codec | test("^av01\\.0\\.[0-9]{2}M\\.08$"))
    and (.first_frame_ms | type == "number" and . <= 5000) and .surface == [1024, 768] and .picture == [1024, 768]
    and .frames >= 1 and .keyframes >= 1 and .epochs == 1 and .closed == "client_closed"' "$W/o1.json" >/dev/null ||
  fail "o1: $(cat "$W/o1.json") $(tail -c 400 "$W/o1.err")"
log_has 'rdp connected' "port=\"?$A_PORT" 'gfx="?10\.[2-7]' 'requested="?1024x768' ||
  fail "no 'rdp connected' line with the port, a GFX version 10.2-10.7 and requested=1024x768"

# --- Open.size, and rects refused ---------------------------------------------------------------------
desktop sized dev-rdp --size 1280x720
[[ $RC == 0 ]] || fail "sized: the probe exited $RC: $(tail -c 600 "$W/sized.err")"
log_has 'rdp connected' 'requested="?1280x720' || fail "no 'rdp connected' line with requested=1280x720"
desktop rects dev-rdp --egress rects --expect-error egress_unsupported
[[ $RC == 0 ]] || fail "rects: an rdp open with egress rects wasn't refused with egress_unsupported: $(cat "$W/rects.json") $(tail -c 400 "$W/rects.err")"

# --- Typing, the pointer, and the picture --------------------------------------------------------------
hold_desktop T dev-rdp 15000 --type 'echo typed-over-rdp > rdp.txt' --scancodes
display_pids T
typed() { [[ -f $A_DIR/rdp.txt ]] && grep -qx 'typed-over-rdp' "$A_DIR/rdp.txt"; }
wait_for 5 typed || fail "typing as scancodes didn't reach the shell: $(cat "$A_DIR/rdp.txt" 2>/dev/null)"
x11 A xdotool getmouselocation --shell >"$W/mouse" || fail "xdotool getmouselocation failed"
if ! grep -qx 'X=100' "$W/mouse" || ! grep -qx 'Y=100' "$W/mouse"; then
  fail "the pointer isn't at (100, 100): $(cat "$W/mouse")"
fi
wait_for 10 same_picture A "$T_SID" ||
  fail "salsa frame's picture isn't the X screen: frame $(picture A "$T_SID" || true), xwd $(xwd_rgb A)"

gfx_idle() { # every frame acknowledged (the repaints keep coming: one may be in flight), and only
  # Planar or Uncompressed forwarded
  dev_stats "$T_SID" "$W/stats-t.json" &&
    jq -e --argjson f "$T_FRAME" --argjson e "$T_ENCODE" '.video.frame.pid == $f and .video.encode.pid == $e
      and (.gfx.frames >= 1) and (.gfx.frames - .gfx.acked <= 1) and (.gfx.dropped >= 1)
      and ((.gfx.codecs | keys) - ["planar", "uncompressed"] == []) and (.gfx.codecs.planar >= 1)
      and (.gfx.caps | test("^10\\.[2-7]$"))' "$W/stats-t.json" >/dev/null
}
wait_for 5 gfx_idle || fail "the rdp session's dev stats once idle: $(head -c 800 "$W/stats-t.json")"
probe_done T 30 || fail "the typing probe didn't end"
# The pointer moved over the xterm: its I-beam, at least, came as a cursor shape.
jq -e '.error == null and .closed == "client_closed" and .cursor_shapes >= 1' "$W/T.json" >/dev/null ||
  fail "T: $(cat "$W/T.json")"

# --- The recording -------------------------------------------------------------------------------------
complete() {
  cli verify recording verify "$T_SID" --json --state-dir "$SALSA_STATE"
  [[ $RC == 0 ]] && jq -e '.ok == true and .state == "complete"' "$W/verify.out" >/dev/null
}
wait_for 10 complete || fail "the recording isn't complete: $(cat "$W/verify.out") $(cat "$W/verify.err")"
cli list recording list --json --state-dir "$SALSA_STATE"
jq -e --arg id "$T_SID" '[.recordings[] | select(.id == $id and .kind == "desktop" and .target == "dev-rdp")] | length == 1' \
  "$W/list.out" >/dev/null || fail "salsa recording list: $(cat "$W/list.out")"
cli jsonl recording export "$T_SID" --format jsonl --state-dir "$SALSA_STATE"
want_rc jsonl 0
python3 -I - "$W/jsonl.out" <<'PY' || fail "the JSONL export: $(head -c 600 "$W/jsonl.out")"
import base64
import json
import sys

lines = [json.loads(line) for line in open(sys.argv[1])]
header = lines[0]["header"]
assert header["kind"] == "desktop" and header["target"] == "dev-rdp" and header["input"] is False, header
records = [line for line in lines[1:] if "end" not in line]
kinds = [r["kind"] for r in records]
assert not any(k in ("input", "redacted") for k in kinds), "a desktop recording holds input"
display = [base64.b64decode(r["data"]) for r in records if r["kind"] == "display"]
types = [d[0] for d in display]
# Epoch, then Layout: a layout epoch.
assert types[:2] == [1, 7], f"the display stream starts {types[:4]}, want Epoch then Layout"
assert 2 in types and 9 in types and 3 in types, f"no CreateSurface, MapSurfaceToOutput or Codec: {sorted(set(types))}"
assert all(1 <= t <= 9 for t in types), f"a display record of an unknown type: {sorted(set(types))}"
assert "end" in lines[-1] and lines[-1]["end"]["state"] == "complete", lines[-1]
print(f"ok: {len(display)} display records")
PY

# --- Agents (they open rdp targets, and a desktop session runs no jobs) -------------------------------
REFUSAL='dev-rdp is an rdp target: jobs and files need an ssh target'
cli exec exec dev-rdp -- true
want_rc exec 125
grep -qxF "salsa: invalid_request: $REFUSAL" "$W/exec.err" ||
  fail "salsa exec dev-rdp: stderr '$(cat "$W/exec.err")', want 'salsa: invalid_request: $REFUSAL'"
echo ok
