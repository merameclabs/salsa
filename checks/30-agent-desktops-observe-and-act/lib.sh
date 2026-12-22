# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 30's helpers, on top of gate 29's, which bring 26's (rdp testenvs, `xwd_rgb`, `secret`), 25's
# (`display_of`, `dev_stats`), 24's (vnc testenvs, `x11`), 09's (`adapter_of`, the process tree) and
# 05's (`jobs_env`, `serve_env`, `api`, `cli`, `wait_for`):
#
#   C30                          this directory
#   fake_start NAME [--size WxH] starts checks/fake_desktop.py (1920x1080 by default); sets
#                                NAME_PORT, NAME_EVENTS (its input log) and NAME_PID
#   fake_toml NAME PORT [TAG...] a [[target]] table of kind vnc on the fake desktop, with tags
#   desk_env TOML                salsa serve --dev with TOML as its config, then serve_env (no sshd)
#   desk ARGS...                 python3 -I desk.py --state $SALSA_STATE ARGS…
#   dj NAME ARGS...              desk ARGS…: stdout in $W/NAME.json, stderr in $W/NAME.err; fails
#                                unless it exits 0
#   scenario NAME ARGS...        desk scenario NAME ARGS…: prints its ok lines; fails with its FAIL
#   sid_of HANDLE                the session id of an agent session, from the audit's
#                                session.opened, waiting up to 5 s for the entry
#   gone PID...                  true when none of the pids is alive
#   cleanup30                    the EXIT trap: the fake desktops, then gate 29's cleanup
source "$REPO_ROOT/checks/29-keyboard-and-clipboard-basics/lib.sh"

C30="$REPO_ROOT/checks/30-agent-desktops-observe-and-act"
FAKES=()

fake_start() { # NAME [--size WxH]
  local name=$1 i pid
  shift
  : >"$W/$name.events"
  python3 -I "$C30/fake_desktop.py" "$W/$name.port" "$W/$name.events" "$@" 2>"$W/$name.fake.err" &
  pid=$!
  FAKES+=("$pid")
  for ((i = 0; i < 1500; i++)); do # up to 15 s: it draws its picture first
    [[ -s $W/$name.port ]] && break
    alive "$pid" || fail "the fake desktop exited early: $(tail -c 400 "$W/$name.fake.err")"
    sleep 0.01
  done
  [[ -s $W/$name.port ]] || fail "the fake desktop wrote no port within 15 s"
  printf -v "${name}_PORT" '%s' "$(cat "$W/$name.port")"
  printf -v "${name}_EVENTS" '%s' "$W/$name.events"
  printf -v "${name}_PID" '%s' "$pid"
}

fake_toml() { # NAME PORT [TAG...]
  local name=$1 port=$2 tags=""
  shift 2
  printf '[[target]]\nname = "%s"\nkind = "vnc"\nhost = "127.0.0.1"\nport = %s\n' "$name" "$port"
  if [[ $# -gt 0 ]]; then
    tags=$(printf '"%s", ' "$@")
    printf 'tags = [%s]\n' "${tags%, }"
  fi
  printf '\n'
}

desk_env() { # TOML
  printf '%s\n' "$1" >"$W/salsa.toml"
  salsa_start --config "$W/salsa.toml"
  serve_env
}

desk() { python3 -I "$C30/desk.py" --state "${SALSA_STATE:?}" "$@"; }

dj() { # NAME ARGS...
  local name=$1
  shift
  desk "$@" >"$W/$name.json" 2>"$W/$name.err" || fail "desk.py $* exited $?: $(tail -c 600 "$W/$name.err")"
}

scenario() { # NAME ARGS...
  local name=$1
  shift
  desk scenario "$name" "$@" 2>"$W/scenario-$name.err" ||
    fail "the $name scenario: $(tail -c 1500 "$W/scenario-$name.err")"
}

sid_of() { # HANDLE
  local i sid=""
  for ((i = 0; i < 50; i++)); do
    "$SALSA_BIN" audit list --json --limit 0 --state-dir "$SALSA_STATE" >"$W/sid-audit.json" 2>/dev/null || true
    sid=$(jq -r --arg h "$1" '[.entries[]? | select(.action == "session.opened" and .detail.handle == $h)
      | .subject] | first // empty' "$W/sid-audit.json" 2>/dev/null || true)
    [[ -n $sid ]] && break
    sleep 0.1
  done
  [[ -n $sid ]] || fail "no session.opened entry names handle $1"
  echo "$sid"
}

gone() { # PID...
  local p
  for p in "$@"; do
    if alive "$p"; then return 1; fi
  done
}

cleanup30() {
  local p
  for p in "${FAKES[@]}"; do kill -TERM "$p" 2>/dev/null || true; done
  for p in "${FAKES[@]}"; do wait "$p" 2>/dev/null || true; done
  cleanup29
}
