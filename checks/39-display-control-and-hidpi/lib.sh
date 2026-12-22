# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 39's helpers, on top of gate 38's (which sit on gates 37's `holds`, `stats_ok`,
# `shadow_count` and `ended_clean`, 29's, 26's rdp testenvs, 25's `dev_stats` and `keep_awake`,
# 24's vnc testenvs, `x11`, `desktop`, `hold_desktop` and `probe_done`, 09's and 05's `wait_for`):
#
#   resize_env              starts the rdp testenv R with --resize (Xvnc and the DISP patch), the
#                           stock rdp testenv S and the vnc testenv V, and salsa serve with dev-rdp
#                           (R), dev-rdp-stock (S) and dev-vnc (V), both rdp passwords in the vault
#   screen NAME             testenv NAME's X screen as `W H` (xdotool getdisplaygeometry)
#   screen_is NAME W H      true when that is W x H
#   log_mark                remembers how many lines R's shadow server log has now
#   marked_count PATTERN    how many of R's log lines since the mark hold PATTERN
source "$REPO_ROOT/checks/38-audio-and-datagrams/lib.sh"

MARK=0

resize_env() {
  rdp_start R --resize
  rdp_start S
  vnc_start V
  {
    vnc_toml dev-vnc "$V_PORT"
    rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
    rdp_toml dev-rdp-stock "$S_PORT" "$S_CERT" dev-rdp-stock-pw "$S_USER"
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  secret dev-rdp-pw dev-rdp "$R_PASSWORD"
  secret dev-rdp-stock-pw dev-rdp-stock "$S_PASSWORD"
  jq -e '.resize == true and .gfx_reset == true' "$R_OUT" >/dev/null ||
    fail "testenv rdp --resize didn't say resize and gfx_reset: $(cat "$R_OUT")"
  jq -e '.resize == false' "$S_OUT" >/dev/null ||
    fail "testenv rdp without --resize didn't say resize false: $(cat "$S_OUT")"
}

screen() { # NAME
  x11 "$1" xdotool getdisplaygeometry 2>/dev/null
}

screen_is() { # NAME W H
  [[ $(screen "$1") == "$2 $3" ]]
}

log_mark() {
  MARK=$(wc -l <"$R_LOG")
}

marked_count() { # PATTERN
  tail -n +"$((MARK + 1))" "$R_LOG" | grep -cF -- "$1" || true
}
