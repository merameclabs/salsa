#!/bin/sh
# Gate 06's fixture TUI: a deterministic full-screen program for the tty checks. It switches to
# the alternate screen and draws a fixed layout (the size, a wide-character line, the last key, and
# how many INT and USR1 signals it caught), redrawing after each key or signal. `q` leaves the
# alternate screen, prints "bye" and exits 3. Plain POSIX sh, so it runs under any /bin/sh.
n_int=0
n_usr1=0
last=none
draw() {
  printf '\033[H\033[2J'
  printf 'salsa fixture TUI'
  printf '\033[3;5Hsize %s' "$(stty size)"
  printf '\033[5;1H\346\227\245\346\234\254\350\252\236 wide'
  printf '\033[7;1Hlast key: %s' "$last"
  printf '\033[8;1HINT: %d USR1: %d' "$n_int" "$n_usr1"
  printf '\033[10;1Hpadding test   '
  printf '\033[12;3H'
}
trap 'n_int=$((n_int + 1)); draw' INT
trap 'n_usr1=$((n_usr1 + 1)); draw' USR1
stty -icanon -echo min 1 time 0
printf '\033[?1049h'
draw
while :; do
  # A signal kills dd too (it is in the job's process group), so an empty read means "redrawn
  # by the trap; read again". GNU dd catches USR1 (it prints its statistics and reads on) unless
  # POSIXLY_CORRECT is set.
  c=$(POSIXLY_CORRECT=1 dd bs=1 count=1 2>/dev/null)
  [ -n "$c" ] || continue
  [ "$c" = q ] && break
  last=$(printf '%s' "$c" | od -An -tx1 | tr -d ' \n')
  draw
done
printf '\033[?1049l'
stty icanon echo
echo bye
exit 3
