#!/usr/bin/env bash
# Gate 42: forced Epochs off by default, per target, black-box, on gate 35's helpers, with the
# patched shadow server, which resets in-channel on a re-advertise (`--gfx-reset`), and `salsa-dev
# probe desktop` as the passthrough client.
# - The config: `[rdp] epochs`, once the whole server's switch, stops salsa serve, saying where it
#   went.
# - Off (a target no probe found resetting, the default): a passthrough primary that goes away and
#   comes back is on V, and stays there. The hub asked for no Epoch: video.epochs.mode "off", forced
#   0, capable null, asking false, returning true, and the adapter re-advertised nothing
#   (gfx.readvertises 0).
# - In-channel: once `salsa rdp probe --epoch` has found that the target's host resets in-channel,
#   the next session's primary comes back to passthrough at one forced Epoch (gate 35's rules), on
#   the same server, with no restart.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT

# --- The config's refusal ---------------------------------------------------------------------------------
refused() { # NAME TOML REGEX: salsa serve stops, naming the problem
  local name=$1 state
  printf '%s' "$2" >"$W/$name.toml"
  state=$(mktemp -d "$W/state-$name.XXXXXX")
  RC=0
  timeout 10 "$SALSA_BIN" serve --dev --listen 127.0.0.1:0 --state-dir "$state" \
    --web-root "$REPO_ROOT/web/dist" --config "$W/$name.toml" >"$W/$name.out" 2>"$W/$name.err" </dev/null || RC=$?
  [[ $RC != 0 && $RC != 124 ]] || fail "$name: salsa serve exited $RC, want it to refuse its config"
  grep -Eq -- "$3" "$W/$name.err" || fail "$name: stderr doesn't match /$3/: $(tail -c 500 "$W/$name.err")"
}
refused epochs-in-channel $'[rdp]\nepochs = "in-channel"\n' '\[rdp\] epochs was removed: the hub forces an Epoch in a target.s sessions when salsa rdp probe --epoch found'

rdp_start R --gfx-reset
target() { rdp_toml dev-rdp-r "$R_PORT" "$R_CERT" r-pw "$R_USER"; }

# --- Off: the default -------------------------------------------------------------------------------------
target >"$W/off.toml"
salsa_start --config "$W/off.toml"
secret r-pw dev-rdp-r "$R_PASSWORD"
pt_hold A dev-rdp-r 16000 --away-at-ms 1000 --show-at-ms 3000
away() { stats_at a0 "$A_SID" && jq_at "$W/a0.json" '.video.primary.lapsed == true and .video.epochs.forced == 0'; }
wait_for 5 away || fail "off, away: the primary didn't lapse: $(epochs_json "$W/a0.json")"
# Shown again at 3 s. With epochs on, the forced Epoch comes within about 2 s of that (returns.sh
# waits 7); here, 8 s on, the primary must still be on V, and nothing re-advertised.
sleep 8
stayed() {
  stats_at a1 "$A_SID" &&
    jq_at "$W/a1.json" '.video.epochs.mode == "off" and .video.epochs.forced == 0
      and .video.epochs.capable == null and .video.epochs.asking == false
      and .video.epochs.returning == true and .video.primary == null
      and .gfx.readvertises == 0 and .gfx.resets == 0'
}
stayed || fail "off: the returning primary didn't stay on V with no re-advertise: $(epochs_json "$W/a1.json")"
probe_done A 30 || fail "probe A didn't end"
jq_at "$W/A.json" '.error == null and .egresses == ["passthrough", "v"]' ||
  fail "off: probe A's egresses: $(head -c 1000 "$W/A.json")"

# --- In-channel, once the target's probe found it resetting ---------------------------------------------
ready dev-rdp-r 'epoch as text: reset in-channel'
pt_hold B dev-rdp-r 10000 --away-at-ms 1000 --show-at-ms 3000
returned() {
  stats_at b1 "$B_SID" &&
    jq_at "$W/b1.json" '.video.epochs.mode == "in-channel" and .video.epochs.forced == 1
      and .video.epochs.capable == true and .video.primary.attached == true and .gfx.resets == 1'
}
wait_for 10 returned || fail "in-channel: no return to passthrough at a forced Epoch: $(epochs_json "$W/b1.json")"
probe_done B 30 || fail "probe B didn't end"
jq_at "$W/B.json" '.error == null and .egresses == ["passthrough", "v", "passthrough"]' ||
  fail "in-channel: probe B's egresses: $(head -c 1000 "$W/B.json")"
echo ok
