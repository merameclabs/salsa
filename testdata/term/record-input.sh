#!/usr/bin/env bash
# For the terminal e2e tests, run in the test shell: sets terminal modes, prints a marker, then
# records what the terminal sends, raw, for some seconds, and restores the terminal.
#   record-input.sh ON OFF SECONDS FILE
# ON and OFF are printf escapes (`\e[?1000h`). The marker is `RECORDING-` and the shell's pid,
# so a typed command line never contains it; `DONE-` and the pid follow the recording.
set -u
on=$1 off=$2 seconds=$3 file=$4
printf '%b' "$on"
stty raw -echo
printf 'RECORDING-%s\r\n' "$$"
# --foreground: from a script, timeout would keep cat from reading the terminal.
timeout --foreground "$seconds" cat >"$file"
stty sane
printf '%b' "$off"
printf 'DONE-%s\n' "$$"
