# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 44's helpers, on top of gate 43's (`scene_start`, `a43`, `cleanup43`), which bring gate 30's
# (`fake_toml`, `desk_env`, `desk`), 26's (`rdp_start`, `rdp_toml`), 25's (`keep_awake`), 24's
# (`secret`) and 05's (`serve_env`, `wait_for`):
#
#   C44                            this directory
#   a44 ARGS...                    python3 -I agent44.py --state $SALSA_STATE ARGS…
#   scenario44 NAME ARGS...        a44 scenario NAME ARGS…: prints its ok lines; fails with its FAIL
#   scenes_env                     the scene desktop (S_PORT, S_LOG, S_FIFO) and salsa serve --dev
#                                  with two targets on it: `scenes` (untagged, so its holds come
#                                  from model_safety) and `scenes-prod` (tagged prod, so the
#                                  built-in policy holds its pointer and keyboard)
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"

C44="$REPO_ROOT/checks/44-desktop-safety-screen-bound-approvals"

a44() { python3 -I "$C44/agent44.py" --state "${SALSA_STATE:?}" "$@"; }

scenario44() { # NAME ARGS...
  local name=$1
  shift
  a44 scenario "$name" "$@" 2>"$W/scenario44-$name.err" ||
    fail "the $name scenario: $(tail -c 2500 "$W/scenario44-$name.err")"
}

scenes_env() {
  scene_start S
  desk_env "$(fake_toml scenes "$S_PORT")
$(fake_toml scenes-prod "$S_PORT" prod)"
}
