#!/usr/bin/env bash
# Gate 43's demo: what a slow program shows. A spinner for about 3 s (a
# frame every 50 ms), then its result on the same line.
# shellcheck disable=SC1003 # the spinner's last frame is a backslash, not an escape
s='|/-\'
for i in $(seq 0 59); do
  printf '\r%s working' "${s:i%4:1}"
  sleep 0.05
done
printf '\rSPIN-DONE  \n'
