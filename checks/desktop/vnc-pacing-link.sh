#!/usr/bin/env bash
# VNC pacing on a slow link, black-box, with a server that has ContinuousUpdates and Fence
# (TigerVNC's Xvnc) and one that has neither (x11vnc). Each testenv shows ffplay's testsrc2 (every
# picture changes), and a person's session is opened over V by `salsa-dev probe desktop`, which
# stands for the page on a link of LINK_KBPS kbit/s (--link-kbps: it reads no faster, and the
# connection's buffers fill behind it; --video-received: each access unit's arrival, which the
# rate control measures the link by).
# - Slow: the link fills (more bytes in flight than it carries over its round trip), the adapter
#   hears so and holds its requests at least once, and the picture goes on after the hold. With
#   TigerVNC the hold ends its continuous updates, which start again once the link has room.
# - Fast (no --link-kbps): the same video, and no request is ever held for the link.
set -euo pipefail
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"
trap cleanup45 EXIT

LINK_KBPS=300
DEADLINE_S=30

vnc_start T --server tigervnc
vnc_start X
video_on T
video_on X
{
  vnc_toml tiger "$T_PORT"
  vnc_toml x11vnc "$X_PORT"
} >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"

stats_are() { # SESSION JQ: the session's dev stats match
  dev_stats "$1" "$W/stats-link.json" && jq -e "$2" "$W/stats-link.json" >/dev/null
}
stats_now() {
  jq -c '{frames, pacing, rate: (.video.rungs.native.rate | {target_bps, incoming_bps, decreases, in_flight})}' \
    "$W/stats-link.json" 2>/dev/null
}
ended() { # NAME: the hold ends at its end file
  : >"$W/$1.end"
  probe_done "$1" 20 || fail "$1: the probe didn't end: $(tail -c 400 "$W/$1.err")"
  jq -e '.error == null and .egress == "v" and .video_received > 0' "$W/$1.json" >/dev/null ||
    fail "$1: $(head -c 600 "$W/$1.json") $(tail -c 400 "$W/$1.err")"
}

slow() { # NAME TARGET MORE_JQ WHAT
  local name=$1 target=$2 more=$3 what=$4 sid_var="${1}_SID" frames
  hold_desktop "$name" "$target" $(((DEADLINE_S + 20) * 1000)) --egress v --video-received \
    --link-kbps "$LINK_KBPS" --attend 900,700,100 --transport wss --end-file "$W/$name.end"
  wait_for "$DEADLINE_S" stats_are "${!sid_var}" \
    ".pacing.link_holds >= 1 and .video.rungs.native.rate.decreases >= 1 and ($more)" ||
    fail "$what on a $LINK_KBPS kbit/s link held no request for it: $(stats_now)"
  # The picture goes on: frames after the hold.
  frames=$(jq .frames "$W/stats-link.json")
  wait_for 10 stats_are "${!sid_var}" ".frames >= $frames + 5" ||
    fail "$what drew nothing more after its link filled: $frames frames, then $(stats_now)"
  echo "$what, slow: $(stats_now)"
  ended "$name"
}

fast() { # NAME TARGET WHAT
  local name=$1 target=$2 what=$3 sid_var="${1}_SID"
  hold_desktop "$name" "$target" 30000 --egress v --video-received --attend 900,700,100 \
    --transport wss --end-file "$W/$name.end"
  # Three seconds of video's worth of frames (it plays 30 a second), and nothing held.
  wait_for 15 stats_are "${!sid_var}" '.frames >= 90' || fail "$what drew no video on a fast link: $(stats_now)"
  stats_are "${!sid_var}" '.pacing.link_holds == 0 and .video.rungs.native.rate.decreases == 0' ||
    fail "$what on a fast link was held for it: $(stats_now)"
  echo "$what, fast: $(stats_now)"
  ended "$name"
}

# TigerVNC: the hold ended its continuous updates, and they started again (twice at least).
slow A tiger '.pacing.continuous_starts >= 2 and .pacing.fences >= 1' TigerVNC
slow B x11vnc '.pacing.continuous_starts == 0' x11vnc
fast C tiger TigerVNC
fast D x11vnc x11vnc
if log_has 'rfb protocol violation'; then fail "the server's log has an rfb protocol violation"; fi
echo ok
