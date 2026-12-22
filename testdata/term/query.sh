#!/usr/bin/env bash
# For the terminal e2e tests, run in the test shell: asks the terminal for its background colour
# (OSC 11) and its cell size in pixels (CSI 16 t), and prints the replies as
# `REPLIES bg=rgb:rrrr/gggg/bbbb cell=H;W`.
set -u
stty raw -echo
printf '\e]11;?\a\e[16t'
IFS= read -r -d $'\a' -t 5 bg
IFS= read -r -d t -t 5 cell
stty sane
bg=${bg#*$'\e]11;'}
cell=${cell#*$'\e[6;'}
printf 'REPLIES bg=%s cell=%s\n' "$bg" "$cell"
