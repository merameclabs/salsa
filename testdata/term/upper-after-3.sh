#!/usr/bin/env bash
# For the typeahead e2e tests, run in the test shell: puts the terminal in raw mode
# without echo, prints `ready> `, echoes the first 3 printable characters as typed and every
# later one uppercased, and exits on Enter. A shell-like echo that turns wrong mid-word.
set -u
stty raw -echo
printf 'ready> '
n=0
while IFS= read -r -s -n 1 c; do
  case $c in
    $'\r' | $'\n' | '') break ;;
  esac
  if ((n < 3)); then
    printf '%s' "$c"
  else
    printf '%s' "${c^^}"
  fi
  n=$((n + 1))
done
stty sane
printf '\r\n'
