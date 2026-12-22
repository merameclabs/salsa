# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 37's helpers, on top of gate 29's (which sit on gates 26's, 25's, 24's, 09's and 05's):
#
#   kb_env                       starts the rdp testenv R and the vnc testenv V, and salsa serve with
#                                dev-rdp and dev-vnc on them (dev-rdp's password in the vault)
#   holds FILE LINE              true when FILE exists and has the line LINE
#   stats_ok SESSION JQ          the session's dev stats satisfy JQ (they are in $W/stats-kb.json)
#   shadow_count PATTERN         how many lines of R's shadow server log hold PATTERN
#   shadow_at_least PATTERN N    true once that count is N or more
#   ended_clean NAME             the background probe NAME ended within 15 s, closed by its client
source "$REPO_ROOT/checks/29-keyboard-and-clipboard-basics/lib.sh"

UNICODE_LINE='x11_shadow_input_unicode_keyboard_event'
SYNC_LINE='x11_shadow_input_synchronize_event'

kb_env() {
  rdp_start R
  vnc_start V
  {
    vnc_toml dev-vnc "$V_PORT"
    rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
  } >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  secret dev-rdp-pw dev-rdp "$R_PASSWORD"
}

holds() { [[ -f $1 ]] && grep -qxF -- "$2" "$1"; } # FILE LINE

stats_ok() { # SESSION JQ
  dev_stats "$1" "$W/stats-kb.json" && jq -e "$2" "$W/stats-kb.json" >/dev/null
}

shadow_count() { # PATTERN
  grep -cF -- "$1" "$R_LOG" || true
}

shadow_at_least() { # PATTERN N
  (($(shadow_count "$1") >= $2))
}

ended_clean() { # NAME
  probe_done "$1" 15 || fail "$1: the probe didn't end"
  jq -e '.error == null and .closed == "client_closed"' "$W/$1.json" >/dev/null ||
    fail "$1: $(cat "$W/$1.json") $(tail -c 400 "$W/$1.err")"
}
