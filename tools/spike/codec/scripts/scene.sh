#!/usr/bin/env bash
# scene.sh NAME : drive one scene on the desk and grab 300 frames (10 s at 30 fps) to cap/NAME.bgr0
set -euo pipefail
S=${SPIKE_DIR:?}; D=$S/desk; . $D/env
export DBUS_SESSION_BUS_ADDRESS=$(cat $D/dbus.addr)
term=$(cat $D/xfce4-terminal)/bin/xfce4-terminal
SRC=${SALSA:?}/crates/salsa-encode/src/stream.rs
open_term() { # geometry, then command
  local geo=$1; shift
  setsid "$term" --disable-server --hide-menubar --hide-toolbar --geometry "$geo" \
    --font 'DejaVu Sans Mono 11' --title spike -x "$@" >>$D/terminal.log 2>&1 </dev/null &
  echo $! > $D/terminal.pid
  for _ in $(seq 50); do xdotool search --name '^spike$' >/dev/null 2>&1 && break; sleep 0.1; done
  sleep 1
}
close_all() {
  [[ -f $D/terminal.pid ]] && kill "$(cat $D/terminal.pid)" 2>/dev/null || true
  [[ -f $D/ffplay.pid ]] && kill "$(cat $D/ffplay.pid)" 2>/dev/null || true
  rm -f $D/terminal.pid $D/ffplay.pid; sleep 0.7
}
grab() { python3 $S/scripts/grab.py $D/fb/Xvfb_screen0 $S/cap/$1.bgr0 300 30; }
name=$1
close_all
xdotool mousemove 1200 700
case $name in
  typing) # a terminal with text in it: 2 s still, then typing ~8 chars/s
    open_term 100x32+120+90 bash --norc --noprofile -c "head -24 $SRC; PS1='dev@box:~\$ ' exec bash --norc --noprofile -i"
    grab $name & g=$!
    sleep 2
    xdotool type --delay 120 'grep -n "fn encode" crates/salsa-encode/src/*.rs | sort -t: -k2 -n | head'
    wait $g ;;
  scroll) # source text scrolling, a line every 33 ms
    open_term 100x32+120+90 bash --norc --noprofile -c "sleep 1.5; while IFS= read -r l; do printf '%s\n' \"\$l\"; sleep 0.033; done < $SRC"
    grab $name ;;
  drag) # a terminal full of text dragged over the wallpaper
    open_term 80x24+60+60 bash --norc --noprofile -c "head -22 $SRC; sleep 100"
    xdotool mousemove 300 70; sleep 0.3
    grab $name & g=$!
    sleep 0.5; xdotool mousedown 1
    for i in $(seq 1 130); do xdotool mousemove $((300 + i*4)) $((70 + i*2)); sleep 0.03; done
    for i in $(seq 130 -1 10); do xdotool mousemove $((300 + i*4)) $((70 + 260 - (130-i))); sleep 0.03; done
    xdotool mouseup 1
    wait $g ;;
  video) # a 640x360 video playing beside a still terminal
    open_term 70x20+30+400 bash --norc --noprofile -c "head -18 $SRC; sleep 100"
    SDL_VIDEODRIVER=x11 setsid ffplay -v error -an -loop 0 -noborder -left 560 -top 60 -x 640 -y 360 $S/dl/bbb.mp4 >>$D/ffplay.log 2>&1 </dev/null &
    echo $! > $D/ffplay.pid; sleep 2
    grab $name ;;
esac
close_all
