#!/usr/bin/env bash
# Gate 35: how long an Epoch and a return to passthrough take (`measure pt_epoch`). It keeps the
# CPUs awake (gate 25's keep_awake: a mostly idle box slows a vCPU that just woke). A full server, a
# 1920x1080 Progressive testenv on the patched shadow server (--gfx-reset), and 8 sessions one after
# another, since a session forces one Epoch per 10 minutes. Each is a passthrough probe held 6 s
# that goes away at 1 s and is shown at 2 s, and gives no input, so the forced Epoch goes at once:
#   reset_ms   the stats' video.epochs.last_reset_ms: from NewEpoch to the new epoch's first FrameEnd
#              at the hub
#   return_ms  the probe's egress_ms[2] - 2000: from its `visible` to its first passthrough picture
#   cost_bytes the stats' video.epochs.last_cost
# It prints {"reset_ms": {n, p50, p95}, "return_ms": {n, p50, p95}, "cost_bytes": {"p50"}}, with
# nearest-rank percentiles.
set -euo pipefail
source "$REPO_ROOT/checks/35-egress-transitions-and-epochs/lib.sh"
trap cleanup35 EXIT
keep_awake
rdp_start E --gfx-reset --codec progressive --size 1920x1080
# Forced Epochs are off by default: the target's probe, which finds that its host resets in-channel,
# turns them on for its sessions.
rdp_toml dev-rdp-big "$E_PORT" "$E_CERT" e-pw "$E_USER" >"$W/perf.toml"
salsa_start --config "$W/perf.toml"
secret e-pw dev-rdp-big "$E_PASSWORD"
ready dev-rdp-big 'epoch as text: reset in-channel'
x11 E xdotool mousemove 100 100
x11 E xdotool type --delay 10 'echo salsa gate 35 measures an Epoch'
x11 E xdotool key Return
wait_for 10 still E || fail "testenv E's screen didn't settle"

: >"$W/samples.jsonl"
for i in 1 2 3 4 5 6 7 8; do
  pt_hold "M$i" dev-rdp-big 6000 --away-at-ms 1000 --show-at-ms 2000
  sid_var="M${i}_SID"
  back() {
    stats_at "m$i" "${!sid_var}" &&
      jq_at "$W/m$i.json" '.video.epochs.forced == 1 and (.video.epochs.last_reset_ms | type == "number")
        and (.video.epochs.last_cost | type == "number") and .video.primary.attached == true'
  }
  wait_for 6 back || fail "session $i didn't return to passthrough: $(epochs_json "$W/m$i.json")"
  probe_done "M$i" 30 || fail "probe M$i didn't end"
  jq_at "$W/M$i.json" '.error == null and .egresses == ["passthrough", "v", "passthrough"]
      and (.egress_ms | length == 3 and all(type == "number"))' ||
    fail "M$i: $(head -c 1000 "$W/M$i.json")"
  jq -c --slurpfile p "$W/M$i.json" '{reset: .video.epochs.last_reset_ms, cost: .video.epochs.last_cost,
      return: ($p[0].egress_ms[2] - 2000)}' "$W/m$i.json" >>"$W/samples.jsonl"
done
let_sleep
jq -s 'def pct(p): sort | .[((p * length) | ceil) - 1];
  def stat(f): [.[] | f] | {n: length, p50: pct(0.5), p95: pct(0.95)};
  {reset_ms: stat(.reset), return_ms: stat(.return), cost_bytes: {p50: ([.[] | .cost] | pct(0.5))}}' \
  "$W/samples.jsonl" >"$W/epoch-perf.json"
jq -e '(.reset_ms.n == 8) and (.return_ms.n == 8) and ([.reset_ms.p50, .return_ms.p50, .cost_bytes.p50] | all(type == "number"))' \
  "$W/epoch-perf.json" >/dev/null || fail "unexpected JSON: $(cat "$W/epoch-perf.json") from $(cat "$W/samples.jsonl")"
cat "$W/epoch-perf.json"
