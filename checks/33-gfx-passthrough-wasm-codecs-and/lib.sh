# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 33's helpers, on top of gate 27's (rdp testenvs, `replay`, `xwd_file`, `psnr`), which sit on
# gate 26's (`rdp_start`, `rdp_toml`, `xwd_rgb`, `picture`, `same_picture`), 25's (`display_of`,
# `display_pids`, `dev_stats`, `keep_awake`), 24's (`desktop`, `hold_desktop`, `secret`, `x11`),
# 23's, 09's, 05's and 00's:
#
#   pt_desktop NAME TARGET [ARGS...]   gate 24's `desktop`, with --egress passthrough
#   pt_hold NAME TARGET MS [ARGS...]   gate 24's `hold_desktop`, with --egress passthrough
#   no_display SESSION                 true when salsa serve has neither a `salsa frame` nor a
#                                      `salsa encode` child for SESSION
#   composite_of NAME                  the probe NAME's composite (salsa frame's model in the
#                                      probe) as `WIDTH HEIGHT SHA256`; fails when it has none
#   rdp_lean_toml NAME PORT CERT REF [USER]   gate 26's `rdp_toml`, with `class = "lean"`: a
#                                      lean target
#   stats_at NAME SESSION              the dev stats of SESSION in $W/NAME.json
#   cleanup33                          the EXIT trap: gate 27's
source "$REPO_ROOT/checks/27-rdp-windows-codecs/lib.sh"
C33="$REPO_ROOT/checks/33-gfx-passthrough-wasm-codecs-and"

pt_desktop() { # NAME TARGET [ARGS...]
  local name=$1 target=$2
  shift 2
  desktop "$name" "$target" --egress passthrough "$@"
}

pt_hold() { # NAME TARGET MS [ARGS...]
  local name=$1 target=$2 ms=$3
  shift 3
  hold_desktop "$name" "$target" "$ms" --egress passthrough "$@"
}

no_display() { # SESSION
  ! display_of frame "$1" >/dev/null 2>&1 && ! display_of encode "$1" >/dev/null 2>&1
}

composite_of() { # NAME
  jq -er '.composite | select(. != null) | "\(.width) \(.height) \(.sha256)"' "$W/$1.json"
}

rdp_lean_toml() { # NAME PORT CERT REF [USER]
  rdp_toml "$@" | sed '$d'
  printf 'class = "lean"\n\n'
}

stats_at() { # NAME SESSION
  dev_stats "$2" "$W/$1.json"
}

cleanup33() { cleanup27; }
