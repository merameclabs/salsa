#!/bin/sh
# A stand-in for sudo on a machine that has none. salsa runs it as a target's sudo_path. It
# takes only the two command lines the gateway builds:
#   fake-sudo.sh -n -- COMMAND...            (no secret ref)
#   fake-sudo.sh -S -p PROMPT -- COMMAND...  (a secret ref)
# State, in $HOME/.fake-sudo/ (HOME is the target account's):
#   mode       one word; default "password":
#              password    asks with PROMPT on stderr and reads a line from stdin, up to 3 tries.
#                          Before the first prompt it waits 0.3 s and records "early" if anything
#                          arrived on stdin before it asked. After a match it scans every
#                          process's cmdline and environ for the password ("leak FILE").
#              quick       like password, without the wait and the scan (for timing)
#              lecture     like password, after a lecture on stderr
#              echo        like password, then prints the password it read on stdout
#              echo-split  like echo, in two halves 1 s apart
#              nopasswd    runs the command without asking
#   password   the password it expects; default "fake-sudo-password"
#   log        one line per event: "PID argv", "PID needpw", "PID early", "PID prompt",
#              "PID match", "PID mismatch", "PID eof", "PID leak FILE", "PID exec"
#   PID.argv   the arguments of call PID, each followed by a NUL
# With -n it fails as sudo does when a password is needed ("sudo: a password is required", 1).
# On success it resets the environment as sudo's env_reset does (PATH, HOME and TERM survive;
# SUDO_USER and FAKE_SUDO=1 are set) and execs COMMAND, so the command keeps its pid.
dir=$HOME/.fake-sudo
mkdir -p "$dir" || exit 1
log() { echo "$$ $*" >>"$dir/log"; }
printf '%s\0' "$@" >"$dir/$$.argv"
log argv
mode=$(cat "$dir/mode" 2>/dev/null) || mode=password
[ -f "$dir/password" ] || printf '%s\n' fake-sudo-password >"$dir/password"
want=$(cat "$dir/password")
bad() { echo "fake-sudo: unexpected arguments" >&2; exit 1; }
prompt=
case ${1-} in
  -n) [ "${2-}" = -- ] || bad; shift 2 ;;
  -S) [ "${2-}" = -p ] && [ "${4-}" = -- ] || bad; prompt=$3; shift 4 ;;
  *) bad ;;
esac
[ $# -gt 0 ] || bad
if [ "$mode" != nopasswd ]; then
  if [ -z "$prompt" ]; then
    log needpw
    echo "sudo: a password is required" >&2
    exit 1
  fi
  if [ "$mode" = lecture ]; then
    printf '\nWe trust you have received the usual lecture from the local System\nAdministrator.\n\n' >&2
  fi
  if [ "$mode" != quick ]; then
    sleep 0.3
    early=$(timeout 0.2 dd bs=1 count=1 2>/dev/null | od -An -c)
    [ -z "$early" ] || log early
  fi
  tries=0
  while :; do
    log prompt
    printf '%s' "$prompt" >&2
    if ! IFS= read -r got; then
      log eof
      echo "sudo: no password was provided" >&2
      exit 1
    fi
    tries=$((tries + 1))
    if [ "$got" = "$want" ]; then
      log match
      break
    fi
    log mismatch
    if [ "$tries" -ge 3 ]; then
      echo "sudo: 3 incorrect password attempts" >&2
      exit 1
    fi
    echo "Sorry, try again." >&2
  done
  if [ "$mode" != quick ]; then
    # The password itself never goes into an argument: grep reads it from the file. One grep
    # reads every file (one per file took seconds on a busy machine).
    grep -laFf "$dir/password" /proc/[0-9]*/cmdline /proc/[0-9]*/environ 2>/dev/null |
      while read -r f; do log "leak $f"; done
  fi
  case $mode in
    echo) printf '%s\n' "$got" ;;
    echo-split)
      half=$((${#got} / 2))
      printf '%s' "$got" | head -c "$half"
      sleep 1
      printf '%s\n' "$got" | tail -c +"$((half + 1))"
      ;;
  esac
fi
log exec
exec env -i PATH="$PATH" HOME="$HOME" TERM="${TERM:-dumb}" SUDO_USER="$(id -un)" FAKE_SUDO=1 "$@"
