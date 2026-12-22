#!/usr/bin/env bash
# Gate 38: an RDP desktop's sound, black-box, with `salsa-dev testenv rdp --audio` (the patched
# shadow server), `salsa-dev tone` and `salsa-dev probe desktop`. Every probe opens a session of
# its own; the shadow server plays the FIFO to each.
# - Over WSS: the frames come on the main stream without red, none missing, and decode to the tone
#   (its peak rules out a sign error). The dev stats name the format, the server's offer (`--audio`
#   offers no AAC: `--aac` does), the Training the adapter assumed, a confirm for each wave, and
#   the frames on the stream.
# - Over WebTransport: every frame is a datagram of at most 1,000 bytes, with the frame before as
#   red; with every fifth datagram dropped, red rebuilds them all.
# - A slot that didn't ask gets no frame, though the session makes them.
# - The page's delay reaches the adapter.
# - A vnc session with --audio gets none, and types as before.
set -euo pipefail
source "$REPO_ROOT/checks/38-audio-and-datagrams/lib.sh"
trap cleanup38 EXIT
audio_env
# One steady 1 kHz tone at a quarter of full scale, for the whole script.
tone --hz 1000 --ms 180000 --amplitude 0.25

TONE='.freq_hz >= 990 and .freq_hz <= 1010 and .peak >= 0.15 and .peak <= 0.35'

# --- Over WSS ------------------------------------------------------------------------------------------
hold_desktop A dev-rdp 4000 --audio
wait_for 10 stats_ok "$A_SID" '.audio.frames >= 50' ||
  fail "A: the adapter made no audio frames: $(jq -c .audio "$W/stats-kb.json" 2>/dev/null)"
stats_ok "$A_SID" '.audio.format == {"tag": 1, "channels": 2, "rate": 44100, "bits": 16}
    and any(.audio.offered[]; . == {"tag": 1, "channels": 2, "rate": 44100, "bits": 16})
    and all(.audio.offered[]; .tag != 41222)
    and .audio.assumed_training == true
    and .audio.waves >= 10 and (.audio.waves - .audio.confirms) <= 1
    and .audio.bytes > 0
    and .audio_out.viewers == 1 and .audio_out.stream >= 1 and .audio_out.datagrams == 0' ||
  fail "A's dev stats: $(jq -c '{audio, audio_out}' "$W/stats-kb.json")"
ended_clean A
jq -e ".audio | .asked == true and .frames >= 100 and .datagrams == 0 and .stream == .frames
    and .red == 0 and .gaps == 0 and $TONE" "$W/A.json" >/dev/null ||
  fail "A over WSS: $(jq -c .audio "$W/A.json")"

# --- Over WebTransport ---------------------------------------------------------------------------------
hold_desktop B dev-rdp 4000 --audio --transport webtransport
wait_for 10 stats_ok "$B_SID" '.audio_out.datagrams >= 50 and .audio_out.stream == 0' ||
  fail "B's frames didn't go as datagrams: $(jq -c .audio_out "$W/stats-kb.json" 2>/dev/null)"
ended_clean B
jq -e ".audio | .frames >= 100 and .datagrams == .frames and .stream == 0 and .max_datagram <= 1000
    and .gaps == 0 and .red >= .frames - 1 and .red_matches >= .frames - 2 and $TONE" \
  "$W/B.json" >/dev/null || fail "B over WebTransport: $(jq -c .audio "$W/B.json")"

# --- Every fifth datagram lost: red rebuilds them ------------------------------------------------------
hold_desktop D dev-rdp 4000 --audio --transport webtransport --drop-audio-every 5
ended_clean D
jq -e ".audio | .frames >= 80 and .gaps == 0 and .recovered >= 15 and $TONE" "$W/D.json" >/dev/null ||
  fail "D with every fifth datagram dropped: $(jq -c .audio "$W/D.json")"

# --- A slot that didn't ask gets nothing ---------------------------------------------------------------
hold_desktop N dev-rdp 4000
wait_for 10 stats_ok "$N_SID" '.audio.frames >= 50 and .audio_out.viewers == 0' ||
  fail "N's session: $(jq -c '{audio, audio_out}' "$W/stats-kb.json" 2>/dev/null)"
ended_clean N
jq -e '.audio.asked == false and .audio.frames == 0' "$W/N.json" >/dev/null ||
  fail "N didn't ask for audio, and got: $(jq -c .audio "$W/N.json")"

# --- The page's delay reaches the adapter --------------------------------------------------------------
hold_desktop E dev-rdp 5000 --audio --audio-delay 123
wait_for 10 stats_ok "$E_SID" '.audio.delay_ms == 123' ||
  fail "E's AudioDelay didn't reach the adapter: $(jq -c .audio "$W/stats-kb.json" 2>/dev/null)"
ended_clean E

# --- A vnc session has no sound ------------------------------------------------------------------------
hold_desktop F dev-vnc 5000 --audio --type 'echo vnc-audio > va.txt'
wait_for 10 holds "$V_DIR/va.txt" 'vnc-audio' ||
  fail "typing didn't reach the vnc desktop's shell: $(cat "$V_DIR/va.txt" 2>/dev/null)"
ended_clean F
jq -e '.audio.frames == 0' "$W/F.json" >/dev/null || fail "a vnc session got audio: $(jq -c .audio "$W/F.json")"
echo ok
