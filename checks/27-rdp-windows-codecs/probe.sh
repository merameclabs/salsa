#!/usr/bin/env bash
# Gate 27: `salsa rdp probe` and its recordings, black-box, against `salsa-dev testenv rdp` in both
# settings. `salsa serve --dev` runs only to make the state directory the probe reads (the config's
# targets, the vault): the probe opens no session.
# - Planar: exit 0; the report's fields; report.json equals what --json printed; the files' modes;
#   the picture's SHA-256 equals the X screen's (Planar is lossless), and desktop.png decodes to it.
# - Progressive with --record: the report names progressive alone; the recording starts with its
#   magic line and replays (`salsa-dev gfx replay`) to the same frames, codecs and picture, which is
#   within 44 dB of the X screen (50.7 measured).
# - Refusals: an ssh target and an unknown one, before anything is written; --seconds 0 is a usage
#   error; a wrong pin exits 1 with certificate_mismatch and the certificate the server presented,
#   and the report says so.
# - The audit log holds one target.probed entry for each probe that connected, in order.
# - The server opened no session, and no recording is in the spool.
#
# The two probes that watch for 3 s run side by side, each on its own testenv, and so do the two
# screens' preparations: one after the other they were 6 s of the check's 9 to 11, over the 10 s a
# merge waits for a check. The second probe starts when the audit log holds the first one's
# entry (a probe writes it before it connects), so the entries' order is still the probes'.
#
# How many frames come in 3 s is the shadow server's to say, not the probe's: it slows to the
# frames in flight (16 to 32 a second, down to 1), and after it was held up it captures back to back
# to catch up on its schedule (FreeRDP's shadow_encoder.c and x11_shadow.c). On a loaded machine one
# watch got 51 frames in a second and another 26 in all, 25 of them in its first 1.2 s. So the
# reports' counts are checked by what holds however the server paces them: every frame acked;
# fps_max at most every frame, and at least the busiest whole second's share; a decode for each
# payload; and the replay equal to the probe. What fps_max counts is the unit test
# fps_max_is_the_most_frames_ending_within_one_second's.
set -euo pipefail
source "$REPO_ROOT/checks/27-rdp-windows-codecs/lib.sh"
PROBES=()
# shellcheck disable=SC2317  # the EXIT trap: a probe still watching goes before its testenv does
cleanup_probe() {
  local p
  for p in "${PROBES[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${PROBES[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup27
}
trap cleanup_probe EXIT
command -v ffmpeg >/dev/null || fail "no ffmpeg: run the gate inside nix develop"

rdp_start A
rdp_start P --codec progressive
{
  rdp_toml dev-rdp "$A_PORT" "$A_CERT" rdp-pw "$A_USER"
  rdp_toml dev-rdp-progressive "$P_PORT" "$P_CERT" prog-pw "$P_USER"
  rdp_toml dev-rdp-badpin "$A_PORT" "$(printf '%064d' 0)" rdp-pw "$A_USER"
} >"$W/rdp.toml"
# gate 05's environment: its test sshd is dev-ssh, for the refusal of another kind.
jobs_env "$(cat "$W/rdp.toml")"
secret_for rdp-pw "$A_PASSWORD" dev-rdp dev-rdp-badpin
secret prog-pw dev-rdp-progressive "$P_PASSWORD"

# Something to see, then still screens: the probe's picture is compared with xwd's.
show() { # NAME
  x11 "$1" xdotool mousemove 100 100
  x11 "$1" xdotool type --delay 20 "echo probe-$1"
  x11 "$1" xdotool key Return
  wait_for 10 still "$1"
}
show A &
show_a=$!
show P &
show_p=$!
wait "$show_a" || fail "the planar testenv's screen didn't settle"
wait "$show_p" || fail "the progressive testenv's screen didn't settle"

png_sha() { # FILE: the SHA-256 of a PNG's RGB bytes, rows top to bottom
  ffmpeg -nostdin -loglevel error -y -i "$1" -f rawvideo -pix_fmt rgb24 "$1.rgb" || return 1
  sha256sum "$1.rgb" | cut -d' ' -f1
}

# probe_start NAME TARGET [ARGS...]: lib.sh's rdp_probe, begun. probe_end NAME waits for it to end,
# and leaves what rdp_probe does: $W/NAME.json, $W/NAME.err, and its status in RC.
probe_start() {
  local name=$1 target=$2
  shift 2
  (cd "$W" && exec "$SALSA_BIN" rdp probe "$target" --json --out "$W/$name.d" --state-dir "$SALSA_STATE" "$@") \
    >"$W/$name.json" 2>"$W/$name.err" </dev/null &
  PROBES+=("$!")
  printf -v "${name}_PROBE" '%s' "$!"
}
probe_end() { # NAME
  local pid_var="${1}_PROBE"
  RC=0
  wait "${!pid_var}" || RC=$?
}
probed() { # TARGET: true when the audit log holds a target.probed entry for it
  cli probed audit list --json --limit 0 --state-dir "$SALSA_STATE"
  [[ $RC == 0 ]] && jq -e --arg t "$1" 'any(.entries[]; .action == "target.probed" and .subject == $t)' \
    "$W/probed.out" >/dev/null
}

probe_start p1 dev-rdp --seconds 3
wait_for 10 probed dev-rdp || fail "p1: no target.probed entry for dev-rdp within 10 s: $(tail -c 400 "$W/p1.err")"
probe_start p2 dev-rdp-progressive --seconds 3 --record

# --- The Planar target -----------------------------------------------------------------------------------
probe_end p1
[[ $RC == 0 ]] || fail "p1: salsa rdp probe exited $RC: $(tail -c 600 "$W/p1.err") $(head -c 400 "$W/p1.json")"
jq -e --argjson port "$A_PORT" '.target == "dev-rdp" and .host == "127.0.0.1" and .port == $port
    and .ended == "time" and .detail == null and (.seconds >= 2.5 and .seconds <= 8)
    and (.connect_ms | type == "number" and . >= 0 and . <= 15000)
    and (.first_frame_ms | type == "number") and (.first_frame_ms >= .connect_ms)
    and .requested == [1024, 768] and .desktop == {"width": 1024, "height": 768}
    and (.gfx.caps | test("^10\\.[2-7]$")) and (.gfx.frames >= 1) and (.gfx.acked == .gfx.frames)
    and (.fps_max >= 1 and .fps_max <= .gfx.frames and .fps_max * ((.seconds | floor) + 1) >= .gfx.frames)
    and ((.gfx.codecs | keys) - ["planar", "uncompressed"] == []) and (.gfx.codecs.planar >= 1)
    and (.gfx.codec_bytes.planar >= 1000) and (.gfx.payload_max >= 1000) and (.gfx.commands == {})
    and (.decode_ms.planar.n >= 1) and (.decode_ms | has("progressive") | not)
    and .picture.width == 1024 and .picture.height == 768 and (.picture.sha256 | test("^[0-9a-f]{64}$"))
    and .sandbox == {"landlock": "full", "seccomp": true, "namespaces": "user,net"}
    and .files == {"report": "report.json", "png": "desktop.png", "record": null}' "$W/p1.json" >/dev/null ||
  fail "p1: the report: $(head -c 1500 "$W/p1.json")"
cmp -s <(jq -S . "$W/p1.json") <(jq -S . "$W/p1.d/report.json") ||
  fail "p1: report.json isn't what --json printed: $(head -c 400 "$W/p1.d/report.json")"
[[ $(stat -c %a "$W/p1.d") == 700 && $(stat -c %a "$W/p1.d/report.json") == 600 && $(stat -c %a "$W/p1.d/desktop.png") == 600 ]] ||
  fail "p1: the directory isn't 0700 or its files 0600: $(stat -c '%a %n' "$W/p1.d" "$W/p1.d"/*)"
[[ ! -e $W/p1.d/gfx.sgfx ]] || fail "p1: a recording was written without --record"
p1_picture=$(jq -r '"\(.picture.width) \(.picture.height) \(.picture.sha256)"' "$W/p1.json")
screen=$(xwd_rgb A)
[[ $p1_picture == "$screen" ]] || fail "p1: the probe's picture ($p1_picture) isn't the X screen ($screen)"
[[ $(png_sha "$W/p1.d/desktop.png") == "$(jq -r .picture.sha256 "$W/p1.json")" ]] ||
  fail "p1: desktop.png doesn't decode to the report's picture"

# --- The Progressive target, recorded -------------------------------------------------------------------
probe_end p2
[[ $RC == 0 ]] || fail "p2: salsa rdp probe exited $RC: $(tail -c 600 "$W/p2.err") $(head -c 400 "$W/p2.json")"
jq -e '.ended == "time" and .desktop == {"width": 1024, "height": 768}
    and ((.gfx.codecs | keys) == ["progressive"]) and (.gfx.codecs.progressive >= 1) and (.gfx.dropped == 0)
    and (.gfx.acked == .gfx.frames) and (.decode_ms.progressive.n == .gfx.codecs.progressive)
    and (.decode_ms | has("planar") | not)
    and .picture.width == 1024 and .picture.height == 768
    and .files == {"report": "report.json", "png": "desktop.png", "record": "gfx.sgfx"}' "$W/p2.json" >/dev/null ||
  fail "p2: the report: $(head -c 1500 "$W/p2.json")"
[[ $(stat -c %a "$W/p2.d/gfx.sgfx") == 600 ]] || fail "p2: gfx.sgfx isn't 0600"
cmp -s <(head -c 12 "$W/p2.d/gfx.sgfx") <(printf 'salsa-gfx 1\n') ||
  fail "p2: gfx.sgfx doesn't start with its magic line"
[[ $(png_sha "$W/p2.d/desktop.png") == "$(jq -r .picture.sha256 "$W/p2.json")" ]] ||
  fail "p2: desktop.png doesn't decode to the report's picture"

replay r2 "$W/p2.d/gfx.sgfx" --rgb "$W/r2.rgb" --png "$W/r2.png"
[[ $RC == 0 ]] || fail "r2: salsa-dev gfx replay exited $RC: $(tail -c 600 "$W/r2.err") $(head -c 400 "$W/r2.json")"
jq -e --slurpfile p "$W/p2.json" '$p[0] as $probe | .ended == "end" and .detail == null and (.messages >= 1)
    and .gfx.frames == $probe.gfx.frames and .gfx.codecs == $probe.gfx.codecs
    and .gfx.codec_bytes == $probe.gfx.codec_bytes and .desktop == $probe.desktop
    and .picture == $probe.picture and .decode_ms.progressive.n == $probe.decode_ms.progressive.n' "$W/r2.json" >/dev/null ||
  fail "r2: the replay doesn't give the probe's frames, codecs and picture: $(head -c 800 "$W/r2.json") probe: $(jq -c '{gfx, picture}' "$W/p2.json" | head -c 600)"
[[ $(sha256sum "$W/r2.rgb" | cut -d' ' -f1) == "$(jq -r .picture.sha256 "$W/r2.json")" ]] ||
  fail "r2: --rgb doesn't hold the picture's bytes"
[[ $(png_sha "$W/r2.png") == "$(jq -r .picture.sha256 "$W/r2.json")" ]] || fail "r2: --png doesn't decode to the picture"
xwd_file P "$W/xp.rgb" >/dev/null || fail "xwd of the progressive testenv failed"
db=$(psnr "$W/r2.rgb" "$W/xp.rgb") || fail "r2: the picture and the X screen differ in size"
awk -v d="$db" 'BEGIN { exit !(d >= 44) }' || fail "r2: the Progressive picture is $db dB from the X screen, want at least 44"

# --- Refusals --------------------------------------------------------------------------------------------
rdp_probe ssh dev-ssh
[[ $RC == 1 ]] || fail "probing an ssh target exited $RC, want 1"
grep -qxF 'salsa rdp probe: dev-ssh is an ssh target: the probe opens rdp targets' "$W/ssh.err" ||
  fail "probing an ssh target: stderr '$(cat "$W/ssh.err")'"
rdp_probe none no-such-target
[[ $RC == 1 ]] || fail "probing an unknown target exited $RC, want 1"
grep -qxF 'salsa rdp probe: no target named no-such-target' "$W/none.err" ||
  fail "probing an unknown target: stderr '$(cat "$W/none.err")'"
[[ ! -e $W/ssh.d && ! -e $W/none.d && ! -s $W/ssh.json && ! -s $W/none.json ]] ||
  fail "a refused probe wrote something"
rdp_probe zero dev-rdp --seconds 0
[[ $RC == 2 ]] || fail "--seconds 0 exited $RC, want a usage error (2)"

rdp_probe bad dev-rdp-badpin --seconds 1
[[ $RC == 1 ]] || fail "probing with a wrong pin exited $RC, want 1: $(tail -c 400 "$W/bad.err")"
grep -Eq "^salsa rdp probe: certificate_mismatch: .*$A_CERT" "$W/bad.err" ||
  fail "a wrong pin: stderr doesn't name certificate_mismatch and the certificate presented ($A_CERT): $(cat "$W/bad.err")"
jq -e --arg c "$A_CERT" '.target == "dev-rdp-badpin" and .ended == "certificate_mismatch" and (.detail | contains($c))
    and .connect_ms == null and .first_frame_ms == null and .desktop == null and .picture == null' "$W/bad.json" >/dev/null ||
  fail "a wrong pin: the report: $(head -c 800 "$W/bad.json")"
cmp -s <(jq -S . "$W/bad.json") <(jq -S . "$W/bad.d/report.json") || fail "a wrong pin: report.json isn't what --json printed"
[[ -e $W/bad.d/desktop.png && ! -s $W/bad.d/desktop.png ]] || fail "a wrong pin: desktop.png isn't an empty file"

# --- The audit log, and no session -------------------------------------------------------------------------
cli audit audit list --json --limit 0 --state-dir "$SALSA_STATE"
want_rc audit 0
jq -e --argjson a "$A_PORT" --argjson p "$P_PORT" '[.entries[] | select(.action == "target.probed")] as $e
    | ($e | map(.subject)) == ["dev-rdp", "dev-rdp-progressive", "dev-rdp-badpin"]
    and $e[0].detail == {"host": "127.0.0.1", "port": $a, "record": false}
    and $e[1].detail == {"host": "127.0.0.1", "port": $p, "record": true}
    and all($e[]; .actor | test("^cli:[0-9]+$"))' "$W/audit.out" >/dev/null ||
  fail "the audit log's target.probed entries: $(jq -c '[.entries[] | select(.action == "target.probed")]' "$W/audit.out" | head -c 800)"
adapters_are 0 || fail "salsa serve has an adapter: the probe must not open a session"
if log_has 'rdp connected'; then fail "salsa serve logged 'rdp connected': the probe went through the server"; fi
cli list recording list --json --state-dir "$SALSA_STATE"
want_rc list 0
jq -e '.recordings == []' "$W/list.out" >/dev/null || fail "a probe left a recording in the spool: $(cat "$W/list.out")"
echo ok
