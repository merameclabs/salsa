#!/usr/bin/env bash
# Gate 34: passthrough over an emulated client link (`measure pt_wan`; D6 and S3's local part).
# Inside a user and network namespace of its own (the dev shell's unshare, as gate 28's lossy.sh
# uses it), `lo` gets a 4-band prio qdisc (its priomap still on 1:2) with a netem on each of 1:3 and
# 1:4, and u32 filters: packets from the edge's port (edge -> client) go to 1:3, and packets to it
# (client -> edge) to 1:4. The client's link is shaped, over both transports (WebTransport is UDP on
# the same port number), and the target leg stays plain loopback. Each direction has its own netem,
# so the Receiveds and TCP ACKs coming back don't queue behind the next frame's data. A lean `salsa
# serve --dev`, a 1024x768 `testenv rdp --codec progressive` playing ffplay's testsrc2, and
# `salsa-dev probe desktop --egress passthrough` holding the session 25 s over each transport, with
# the dev stats at 5 s and 20 s:
# - rtt100: `delay 50ms` each way (100 ms round trip): fps, the GFX frames a second in the window;
# - shaped: `delay 20ms rate 8mbit` to the client and `delay 20ms` back: fps, kbps (the graphics
#   channel's bytes), and the queueing:
#   for each frame read in the window, q = received_ms - read_ms - 40 - bytes * 8 / 8000 (ms), its
#   time from the hub's read to the browser's Received less the netem delay both ways and its own
#   time on the link; queue_p95 = p95(q) / the median gap between the window's read_ms.
# Prints {"netem": {…}, "rtt100": {"wss": {…}, "webtransport": {…}}, "shaped": {…}} on stdout;
# everything else goes to stderr.
set -euo pipefail
if [[ ${PHASE34_NETNS:-} != 1 ]]; then
  if [[ -z ${SALSA_UNSHARE:-} || ! -x $SALSA_UNSHARE ]]; then
    echo "FAIL: SALSA_UNSHARE ('${SALSA_UNSHARE:-}') isn't an executable unshare (the dev shell sets it)" >&2
    exit 1
  fi
  exec env PHASE34_NETNS=1 "$SALSA_UNSHARE" --map-current-user --net --keep-caps bash "$0" "$@"
fi
source "$REPO_ROOT/checks/34-gfx-acks-resume-and-the/lib.sh"
trap cleanup34 EXIT
RTT100="delay 50ms"
SHAPED="delay 20ms rate 8mbit"
SHAPED_UP="delay 20ms"

ip link set lo up
rdp_start A --size 1024x768 --codec progressive >&2
{
  rdp_lean_toml dev-rdp-progressive "$A_PORT" "$A_CERT" prog-pw "$A_USER"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml" >&2
secret prog-pw dev-rdp-progressive "$A_PASSWORD"
EPORT=${SALSA_SWP##*:}
EPORT=${EPORT%%/*}
[[ $EPORT =~ ^[0-9]+$ ]] || fail "no port in $SALSA_SWP"
video_on A

shape() { # DOWN UP: netem's options edge -> client and client -> edge, replacing any shaping before
  local down=$1 up=$2
  tc qdisc del dev lo root 2>/dev/null || true
  tc qdisc add dev lo root handle 1: prio bands 4 priomap 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 ||
    fail "tc couldn't add a prio qdisc to lo in the namespace"
  # shellcheck disable=SC2086  # netem's options are several words
  tc qdisc add dev lo parent 1:3 handle 30: netem $down || fail "tc couldn't add netem $down"
  # shellcheck disable=SC2086
  tc qdisc add dev lo parent 1:4 handle 40: netem $up || fail "tc couldn't add netem $up"
  tc filter add dev lo protocol ip parent 1:0 prio 1 u32 match ip sport "$EPORT" 0xffff flowid 1:3 ||
    fail "tc couldn't add the sport filter"
  tc filter add dev lo protocol ip parent 1:0 prio 2 u32 match ip dport "$EPORT" 0xffff flowid 1:4 ||
    fail "tc couldn't add the dport filter"
}

# run NAME TRANSPORT: one 25 s session; prints its numbers as JSON. It runs in a command
# substitution's subshell: its probe's variables stay there.
run() {
  local name=$1 transport=$2 sid_var="${1}_SID" a="$W/$1-a.json" b="$W/$1-b.json"
  pt_hold "$name" dev-rdp-progressive 25000 --transport "$transport" >&2
  sleep 5
  stats_at "$name-a" "${!sid_var}"
  sleep 15
  stats_at "$name-b" "${!sid_var}"
  probe_done "$name" 40 || fail "probe $name didn't end"
  jq -e '.error == null and .egresses == ["passthrough"]' "$W/$name.json" >/dev/null ||
    fail "probe $name over $transport: $(head -c 800 "$W/$name.json")"
  jq -n --slurpfile a "$a" --slurpfile b "$b" --arg t "$transport" '
    def pct(p): sort | if length == 0 then null else .[((length - 1) * p | floor)] end;
    ($a[0]) as $x | ($b[0]) as $y |
    ([$x.video.primary.frames[].read_ms] | max) as $t0 |
    [$y.video.primary.frames[] | select(.read_ms > $t0)] as $w |
    ([$w[] | select(.received_ms != null)
       | .received_ms - .read_ms - 40 - (.bytes * 8 / 8000)]) as $q |
    ([range(1; $w | length) as $i | $w[$i].read_ms - $w[$i - 1].read_ms]) as $gaps |
    ($gaps | pct(0.5)) as $gap |
    {transport: $t,
     fps: (($y.gfx.frames - $x.gfx.frames) / 15),
     kbps: ((($y.display_bytes - $x.display_bytes) * 8) / 15 / 1000),
     unacked_max: $y.gfx.unacked_max,
     min_rtt_ms: $y.video.primary.min_rtt_ms,
     n: ($q | length),
     queue_ms_p95: ($q | pct(0.95)),
     gap_ms: $gap,
     queue_p95: (if $gap == null or $gap == 0 or ($q | length) == 0 then null else ($q | pct(0.95)) / $gap end)}'
}
shape "$RTT100" "$RTT100"
r_wss=$(run RW wss)
r_wt=$(run RT webtransport)
for r in "$r_wss" "$r_wt"; do
  jq -e '.min_rtt_ms >= 90' <<<"$r" >/dev/null ||
    fail "rtt100: min_rtt_ms is $(jq -r .min_rtt_ms <<<"$r"): netem's 100 ms isn't in the client's path"
done

shape "$SHAPED" "$SHAPED_UP"
s_wss=$(run SW wss)
s_wt=$(run ST webtransport)
for s in "$s_wss" "$s_wt"; do
  jq -e '.kbps <= 8400 and (.queue_p95 | type == "number") and .n >= 50' <<<"$s" >/dev/null ||
    fail "shaped: the 8 Mbit/s link isn't in the path, or too few frames were measured: $s"
done

tc qdisc del dev lo root 2>/dev/null || true
video_off >&2
jq -n --arg rtt100 "$RTT100" --arg shaped "$SHAPED" --arg shaped_up "$SHAPED_UP" \
  --argjson rw "$r_wss" --argjson rt "$r_wt" --argjson sw "$s_wss" --argjson st "$s_wt" \
  '{netem: {rtt100: $rtt100, shaped: $shaped, shaped_up: $shaped_up},
    rtt100: {wss: $rw, webtransport: $rt}, shaped: {wss: $sw, webtransport: $st}}'
