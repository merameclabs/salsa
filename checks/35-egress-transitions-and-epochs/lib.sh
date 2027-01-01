# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 35's helpers, on top of gate 34's (`video_on`, `video_off`, `jq_at`, `screen_is`), which sit
# on gates 33's to 00's (`rdp_start`, whose arguments go to `salsa-dev testenv rdp`, `rdp_toml`,
# `salsa_start`, `secret`, `pt_hold`, `hold_desktop`, `probe_done`, `stats_at`, `display_pids`,
# `composite_of`, `rdp_probe`, `replay`, `x11`, `xwd_rgb`, `still`, `keep_awake`, `let_sleep`,
# `wait_for`, `alive`, `adapters_are`, `fail`):
#
#   stats_later NAME SESSION     starts `stats_at NAME SESSION` in the background now. The hub's own
#                                fields are those of the moment the request reaches it, even when
#                                the answer waits a second for a stopped salsa frame
#   stats_wait                   waits for every stats_later, and fails if one did
#   typed NAME FILE TEXT SECONDS is true once FILE in testenv NAME's directory holds TEXT, within
#                                SECONDS: the session's probe typed `echo TEXT > FILE` (--type,
#                                at --type-at-ms), and the testenv's shell wrote it
#   epochs_json FILE             a stats file's .video.epochs and the adapter's epoch counts, for a
#                                failure's message
#   ready TARGET WANT [ARGS...]  `salsa rdp probe TARGET --epoch --seconds 2 ARGS`, which stores the
#                                target's readiness data (forced Epochs follow it); fails unless it
#                                exits 0 and its `stored for TARGET:` line holds WANT (a regex)
#   cleanup35                    the EXIT trap: the background stats, then gate 34's
source "$REPO_ROOT/checks/34-gfx-acks-resume-and-the/lib.sh"
C35="$REPO_ROOT/checks/35-egress-transitions-and-epochs"
STATS_BG=()

stats_later() { # NAME SESSION
  stats_at "$1" "$2" &
  STATS_BG+=("$!")
}

stats_wait() {
  local p
  for p in "${STATS_BG[@]}"; do wait "$p" || fail "a stats request failed"; done
  STATS_BG=()
}

# The keys are the session's own: its probe types `echo TEXT > FILE` (--type, at --type-at-ms),
# and the testenv's shell wrote the file.
typed() { # NAME FILE TEXT SECONDS
  local dir_var="${1}_DIR"
  wait_for "$4" grep -qx -- "$3" "${!dir_var}/$2"
}

epochs_json() { # FILE
  jq -c '{pacing: .video.pacing, epochs: .video.epochs, primary: (.video.primary | if . == null then null else del(.frames) end),
    gfx: (.gfx | {epochs, readvertises, resets, unreset, reconnects})}' "$1" 2>/dev/null | head -c 1500
}

ready() { # TARGET WANT [ARGS...]
  local target=$1 want=$2 rc=0
  shift 2
  (cd "$W" && "$SALSA_BIN" rdp probe "$target" --epoch --seconds 2 --out "$W/ready-$target.d" \
    --state-dir "$SALSA_STATE" "$@") >"$W/ready-$target.out" 2>"$W/ready-$target.err" </dev/null || rc=$?
  [[ $rc == 0 ]] || fail "salsa rdp probe $target exited $rc: $(tail -c 600 "$W/ready-$target.err")"
  grep -Eq "^stored for $target: .*$want" "$W/ready-$target.out" ||
    fail "salsa rdp probe $target didn't store /$want/: $(tail -c 600 "$W/ready-$target.out")"
}

cleanup35() {
  local p
  for p in "${STATS_BG[@]}"; do kill "$p" 2>/dev/null || true; done
  cleanup34
}
