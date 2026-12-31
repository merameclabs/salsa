# shellcheck shell=bash
# shellcheck disable=SC2034  # the variables set here are outputs for the scripts that source this
# Gate 27 helpers, on top of gate 26's (rdp testenvs, `xwd_rgb`, `picture`), which sit on gate
# 25's, 24's, 09's and 05's:
#
#   rdp_probe NAME TARGET [ARGS...] runs `salsa rdp probe TARGET --json --out $W/NAME.d
#                                   --state-dir $SALSA_STATE ARGS` in $W: the report it printed in
#                                   $W/NAME.json, stderr in $W/NAME.err, its status in RC
#   replay NAME FILE [ARGS...]      runs `salsa-dev gfx replay FILE --json ARGS`: its JSON in
#                                   $W/NAME.json, stderr in $W/NAME.err, its status in RC
#   oracle_build                    compiles freerdp_oracle.c against the dev shell's
#                                   FreeRDP (pkg-config freerdp3 winpr3) into $W/freerdp_oracle
#   oracle NAME DIR                 runs it on an --ops directory: its output in $W/NAME.oracle,
#                                   its status in RC
#   xwd_file NAME FILE              the X screen of testenv NAME as RGB bytes (rows top to bottom)
#                                   in FILE; prints `WIDTH HEIGHT`
#   still NAME                      true when two xwd reads 300 ms apart agree
#   psnr FILE_A FILE_B              the PSNR between two files of RGB bytes of one size, in dB with
#                                   two decimals (99.00 when they are equal)
#   busy NAME                       types two commands into the xterm of testenv NAME and scrolls
#                                   it, over about 3 s: the screen changes in many frames
#   cleanup27                       the EXIT trap: gate 26's
source "$REPO_ROOT/checks/26-rdp-desktop/lib.sh"
C27="$REPO_ROOT/checks/27-rdp-windows-codecs"

rdp_probe() { # NAME TARGET [ARGS...]
  local name=$1 target=$2
  shift 2
  RC=0
  (cd "$W" && "$SALSA_BIN" rdp probe "$target" --json --out "$W/$name.d" --state-dir "$SALSA_STATE" "$@") \
    >"$W/$name.json" 2>"$W/$name.err" </dev/null || RC=$?
}

replay() { # NAME FILE [ARGS...]
  local name=$1 file=$2
  shift 2
  RC=0
  "$DEV" gfx replay "$file" --json "$@" >"$W/$name.json" 2>"$W/$name.err" </dev/null || RC=$?
}

oracle_build() {
  local flags
  command -v cc >/dev/null || fail "no cc: run the gate inside nix develop"
  flags=$(pkg-config --cflags --libs freerdp3 winpr3 2>"$W/pkg-config.err") ||
    fail "pkg-config finds no freerdp3 and winpr3 (the dev shell's freerdp has them): $(cat "$W/pkg-config.err")"
  # shellcheck disable=SC2086  # the flags are several words
  cc -O2 -Wall -Wextra -o "$W/freerdp_oracle" "$C27/freerdp_oracle.c" $flags -lm 2>"$W/oracle-build.err" ||
    fail "building checks/27-rdp-windows-codecs/freerdp_oracle.c: $(head -c 800 "$W/oracle-build.err")"
}

oracle() { # NAME DIR
  RC=0
  "$W/freerdp_oracle" "$2" >"$W/$1.oracle" 2>"$W/$1.oracle.err" </dev/null || RC=$?
}

xwd_file() { # NAME FILE
  local display_var="${1}_DISPLAY"
  env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="${!display_var}" xwd -root -silent |
    python3 -I "$C27/xwd_to_rgb.py" "$2"
}

still() { # NAME
  local a b
  a=$(xwd_rgb "$1") || return 1
  sleep 0.3
  b=$(xwd_rgb "$1") || return 1
  [[ $a == "$b" ]]
}

psnr() { # FILE_A FILE_B
  python3 -I "$C27/psnr.py" "$1" "$2"
}

busy() { # NAME
  x11 "$1" xdotool mousemove 100 100
  x11 "$1" xdotool type --delay 25 'echo salsa gate 27 says hello'
  x11 "$1" xdotool key Return
  x11 "$1" xdotool type --delay 10 'seq 1 120'
  x11 "$1" xdotool key Return
  sleep 0.5
  x11 "$1" xdotool click --repeat 5 --delay 60 4
  x11 "$1" xdotool click --repeat 5 --delay 60 5
}

cleanup27() { cleanup26; }
