#!/usr/bin/env bash
# Gate 35: `salsa rdp probe --epoch` against the patched shadow server and the stock one, black-box,
# and `salsa-dev testenv rdp --gfx-reset`. `salsa serve --dev` runs only to make the state directory
# the probe reads, as gate 27's probe.sh does: the probe opens no session.
# - The testenv: --gfx-reset without SALSA_SHADOW_GFX_RESET is refused, naming it; its JSON says
#   gfx_reset.
# - R (patched, Planar), --epoch: exit 0; the host reset in-channel (epoch.reset true, confirm_ms
#   and repaint_ms within 2 s, caps); gfx.epochs 2, resets 1, readvertises 1; the picture equals the
#   X screen.
# - S (stock, Planar), --epoch: exit 0; no reset (epoch.reset false), the session went on in its
#   epoch (gfx.epochs 1, unreset 1, resets 0); the picture equals the X screen.
# - P (patched, Progressive), --epoch --record: a reset; the recording replays (salsa-dev gfx
#   replay) to the same frames, epochs and picture.
# - R without --epoch: epoch null, and no re-advertise.
# - The summaries (no --json) say what happened.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT

# --- The testenv ------------------------------------------------------------------------------------------
[[ -x ${SALSA_SHADOW_GFX_RESET:-} ]] ||
  fail "SALSA_SHADOW_GFX_RESET ('${SALSA_SHADOW_GFX_RESET:-}') isn't an executable: run the gate inside nix develop"
RC=0
timeout 20 env -u SALSA_SHADOW_GFX_RESET "$DEV" testenv rdp --gfx-reset --json \
  >"$W/norst.json" 2>"$W/norst.err" </dev/null || RC=$?
((RC != 0 && RC != 124)) || fail "testenv rdp --gfx-reset ran without SALSA_SHADOW_GFX_RESET (exit $RC)"
grep -q SALSA_SHADOW_GFX_RESET "$W/norst.err" ||
  fail "testenv rdp --gfx-reset's refusal doesn't name SALSA_SHADOW_GFX_RESET: $(head -c 400 "$W/norst.err")"

rdp_start R --gfx-reset
rdp_start S
rdp_start P --gfx-reset --codec progressive
jq -e '.gfx_reset == true' "$R_OUT" >/dev/null || fail "testenv R's JSON doesn't say gfx_reset true: $(cat "$R_OUT")"
jq -e '.gfx_reset == false' "$S_OUT" >/dev/null || fail "testenv S's JSON doesn't say gfx_reset false: $(cat "$S_OUT")"
{
  rdp_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER"
  rdp_toml dev-rdp-s "$S_PORT" "$S_CERT" s-pw "$S_USER"
  rdp_toml dev-rdp-p "$P_PORT" "$P_CERT" p-pw "$P_USER"
} >"$W/rdp.toml"
salsa_start --config "$W/rdp.toml"
secret r-pw dev-rdp-r "$R_PASSWORD"
secret s-pw dev-rdp-s "$S_PASSWORD"
secret p-pw dev-rdp-p "$P_PASSWORD"

# Something to see, then still screens: the probes' pictures are compared with xwd's.
for env in R S P; do
  x11 "$env" xdotool mousemove 100 100
  x11 "$env" xdotool type --delay 20 "echo epoch-$env"
  x11 "$env" xdotool key Return
done
for env in R S P; do wait_for 10 still "$env" || fail "testenv $env's screen didn't settle"; done
picture_is() { # PROBE ENV
  local got want
  got=$(jq -r '"\(.picture.width) \(.picture.height) \(.picture.sha256)"' "$W/$1.json")
  want=$(xwd_rgb "$2") || fail "xwd failed on testenv $2"
  [[ $got == "$want" ]] || fail "$1: the probe's picture ($got) isn't testenv $2's X screen ($want)"
}

# --- R: a host that resets in-channel ---------------------------------------------------------------------
rdp_probe r dev-rdp-r --seconds 4 --epoch
[[ $RC == 0 ]] || fail "r: salsa rdp probe exited $RC: $(tail -c 600 "$W/r.err") $(head -c 400 "$W/r.json")"
jq -e '.ended == "time" and .detail == null
    and .epoch.reset == true and (.epoch.caps | test("^10\\.[3-7]$"))
    and (.epoch.readvertised_ms | type == "number" and . >= 0)
    and (.epoch.confirm_ms | type == "number" and . >= 0 and . <= 2000)
    and (.epoch.confirm_ms as $confirm | .epoch.repaint_ms | type == "number" and . >= $confirm and . <= 2000)
    and .gfx.epochs == 2 and .gfx.resets == 1 and .gfx.readvertises == 1 and .gfx.unreset == 0' "$W/r.json" >/dev/null ||
  fail "r: the report: $(jq -c '{ended, detail, epoch, gfx: (.gfx | {caps, epochs, resets, readvertises, unreset})}' "$W/r.json" | head -c 1200)"
picture_is r R

# --- S: a host that confirms without resetting (S1's fallback) --------------------------------------------
rdp_probe s dev-rdp-s --seconds 4 --epoch
[[ $RC == 0 ]] || fail "s: salsa rdp probe exited $RC: $(tail -c 600 "$W/s.err") $(head -c 400 "$W/s.json")"
jq -e '.ended == "time" and .detail == null and .epoch.reset == false and (.epoch.confirm_ms | type == "number")
    and .epoch.repaint_ms == null and .gfx.epochs == 1 and .gfx.resets == 0 and .gfx.readvertises == 1
    and .gfx.unreset == 1' "$W/s.json" >/dev/null ||
  fail "s: the report: $(jq -c '{ended, detail, epoch, gfx: (.gfx | {caps, epochs, resets, readvertises, unreset})}' "$W/s.json" | head -c 1200)"
picture_is s S

# --- P: Progressive, recorded, and replayed ---------------------------------------------------------------
rdp_probe p dev-rdp-p --seconds 4 --epoch --record
[[ $RC == 0 ]] || fail "p: salsa rdp probe exited $RC: $(tail -c 600 "$W/p.err") $(head -c 400 "$W/p.json")"
jq -e '.epoch.reset == true and .gfx.epochs == 2 and ((.gfx.codecs | keys) == ["progressive"])' "$W/p.json" >/dev/null ||
  fail "p: the report: $(jq -c '{epoch, gfx: (.gfx | {epochs, resets, codecs})}' "$W/p.json" | head -c 1000)"
replay rp "$W/p.d/gfx.sgfx"
[[ $RC == 0 ]] || fail "rp: salsa-dev gfx replay exited $RC: $(tail -c 600 "$W/rp.err") $(head -c 400 "$W/rp.json")"
jq -e --slurpfile p "$W/p.json" '$p[0] as $probe | .ended == "end" and .detail == null
    and .gfx.frames == $probe.gfx.frames and .gfx.epochs == 2 and .gfx.resets == 1
    and .picture == $probe.picture' "$W/rp.json" >/dev/null ||
  fail "rp: the replay doesn't give the probe's frames, epochs and picture: $(jq -c '{ended, detail, gfx: (.gfx | {frames, epochs, resets}), picture}' "$W/rp.json" | head -c 800) probe: $(jq -c '{gfx: (.gfx | {frames, epochs}), picture}' "$W/p.json")"

# --- Without --epoch: nothing changes ---------------------------------------------------------------------
rdp_probe n dev-rdp-r --seconds 2
[[ $RC == 0 ]] || fail "n: salsa rdp probe exited $RC: $(tail -c 600 "$W/n.err")"
jq -e '.epoch == null and .gfx.readvertises == 0 and .gfx.epochs == 1' "$W/n.json" >/dev/null ||
  fail "n: a probe without --epoch: $(jq -c '{epoch, gfx: (.gfx | {epochs, readvertises})}' "$W/n.json")"

# --- The summaries ----------------------------------------------------------------------------------------
summary() { # NAME TARGET
  (cd "$W" && "$SALSA_BIN" rdp probe "$2" --seconds 3 --epoch --out "$W/$1.d" --state-dir "$SALSA_STATE") \
    >"$W/$1.txt" 2>"$W/$1.err" </dev/null || fail "$1: salsa rdp probe exited non-zero: $(tail -c 400 "$W/$1.err")"
}
summary rt dev-rdp-r
grep -Eq '^epoch: reset in-channel \(10\.[3-7]\), repainted in [0-9]+ ms$' "$W/rt.txt" ||
  fail "the summary of a host that resets: $(cat "$W/rt.txt")"
summary st dev-rdp-s
grep -Eq '^epoch: no in-channel reset \(10\.[2-7] confirmed, then drawing went on\)$' "$W/st.txt" ||
  fail "the summary of a host that doesn't reset: $(cat "$W/st.txt")"
echo ok
