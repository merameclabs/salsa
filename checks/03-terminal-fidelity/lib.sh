# shellcheck shell=bash
# Gate 03 helpers: a test sshd plus `salsa serve` with an optional terminal policy, and the
# probe's script mode.
#
#   start_env [TERMINAL_TOML [TARGET_TERMINAL_TOML]]
#       starts sshd and salsa serve with one target, dev-ssh. The first argument is the body of a
#       top-level [terminal] table; the second, of the target's [target.terminal] table.
#   run_script SCRIPT OUT_DIR SIZE [PROBE_ARGS...]
#       runs `salsa-dev probe term --script SCRIPT --out OUT_DIR --size SIZE` on dev-ssh
#   cleanup   (from gate 01) stops salsa serve and sshd; use it as the EXIT trap
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"

start_env() {
  local terminal=${1:-} target_terminal=${2:-} cfg
  sshd_start
  cfg=$(mktemp "${GATE_TMP:-/tmp}/salsa-config.XXXXXX")
  write_config "$cfg.target" "$SSHD_HOSTKEY"
  {
    if [[ -n $terminal ]]; then
      printf '[terminal]\n%s\n\n' "$terminal"
    fi
    cat "$cfg.target"
    if [[ -n $target_terminal ]]; then
      printf '\n[target.terminal]\n%s\n' "$target_terminal"
    fi
  } >"$cfg.toml"
  salsa_start --config "$cfg.toml"
}

run_script() {
  local script=$1 out=$2 size=$3
  shift 3
  mkdir -p "$out"
  "$DEV" probe term --url "$SALSA_SWP" --insecure --target dev-ssh --size "$size" \
    --script "$script" --out "$out" "$@" || fail "the probe failed running $script"
}
