# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 49's helpers, on top of gate 45's (`opener`, `watcher`, `rung`, `budget_at`, `video_on`,
# `jq_at`, `budget_toml`, `v_env`), which bring 31's (`pw`, `steps`, `ev`, `evs`, `cue`, `call`),
# 30's (`desk_env`, `dj`, `sid_of`), 25's (`display_of`, `dev_stats`, `sandboxed`), 24's (vnc
# testenvs, `hold_desktop`, `desktop`, `probe_done`, `x11`), 23's (`sb`, `sb_errno`, `sb_killed`,
# `live_profile`, `log_count`), 09's (`children`, `tree_role`, `log_has`, `regex_quote`,
# `gone_within`) and 05's (`wait_for`):
#
#   C49                     this directory
#   SOFT                    the [gpu] table of the software stand-in
#   argv_of PID             PID's argv, NUL-separated, one per line
#   brokers                 salsa serve's children running `salsa broker`, one per line
#   broker_pid              the one such child; fails unless there is exactly one
#   encode_of SESSION       true when salsa serve has a `salsa encode --session SESSION` child
#   enc NAME FILTER         true when jq FILTER holds on $W/NAME.json's .video.encode
#   stats_at NAME SID       the session's dev stats into $W/NAME.json (fails unless 200)
#   broker_ready            true once salsa serve's log has `gpu broker ready backend=software`
#   cleanup49               the EXIT trap: gate 45's
source "$REPO_ROOT/checks/45-v-watch-rungs-watchers-stills/lib.sh"

C49="$REPO_ROOT/checks/49-gpu-encode-broker"
SOFT=$'[gpu]\nbackend = "software"\n'

argv_of() { # PID
  tr '\0' '\n' <"/proc/$1/cmdline" 2>/dev/null || true
}

brokers() {
  local p
  for p in $(children "$SALSA_PID"); do
    if [[ $(argv_of "$p" | sed -n 2p) == broker ]]; then echo "$p"; fi
  done
  return 0
}

broker_pid() {
  local all n
  all=$(brokers)
  n=$(grep -c . <<<"$all" || true)
  ((n == 1)) || fail "salsa serve has $n 'salsa broker' children, want 1: ${all//$'\n'/ }"
  echo "$all"
}

encode_of() { # SESSION
  display_of encode "$1" >/dev/null
}

enc() { # NAME FILTER
  jq -e ".video.encode | $2" "$W/$1.json" >/dev/null 2>&1
}

stats_at() { # NAME SID
  dev_stats "$2" "$W/$1.json"
}

broker_ready() {
  log_has 'gpu broker ready' 'backend="?software"?( |$)'
}

cleanup49() {
  cleanup45
}
