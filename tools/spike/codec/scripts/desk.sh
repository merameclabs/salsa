#!/usr/bin/env bash
# desk.sh up DIR N : Xvfb :N 1280x800x24 with fbdir, xfwm4 + xfdesktop + panel.
set -euo pipefail
D=$(realpath -m "$2"); N=$3
pkg() { nix build --no-link --print-out-paths "nixpkgs#$1" | tail -1; }
mkdir -p "$D/home" "$D/xdg/config" "$D/xdg/cache" "$D/xdg/data" "$D/xdg/runtime" "$D/fb"; chmod 700 "$D/xdg/runtime"
dbus=$(pkg dbus) fonts=$(pkg dejavu_fonts) wm=$(pkg xfce.xfwm4) desk=$(pkg xfce.xfdesktop) panel=$(pkg xfce.xfce4-panel)
pkg xfce.xfce4-terminal > "$D/xfce4-terminal"
cat >"$D/fonts.conf" <<EOT
<?xml version="1.0"?><!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig><dir>$fonts/share/fonts</dir><cachedir>$D/xdg/cache/fontconfig</cachedir></fontconfig>
EOT
cat > "$D/env" <<EOT
export HOME="$D/home" XDG_CONFIG_HOME="$D/xdg/config" XDG_CACHE_HOME="$D/xdg/cache" XDG_DATA_HOME="$D/xdg/data" XDG_RUNTIME_DIR="$D/xdg/runtime" FONTCONFIG_FILE="$D/fonts.conf" DISPLAY=":$N"
EOT
Xvfb ":$N" -screen 0 1280x800x24 -fbdir "$D/fb" -nolisten tcp >"$D/xvfb.log" 2>&1 &
for _ in $(seq 100); do [[ -S /tmp/.X11-unix/X$N ]] && break; sleep 0.1; done
. "$D/env"
"$dbus/bin/dbus-run-session" --config-file="$dbus/share/dbus-1/session.conf" -- bash -c "
  echo \$DBUS_SESSION_BUS_ADDRESS > '$D/dbus.addr'
  '$wm/bin/xfwm4' >'$D/xfwm4.log' 2>&1 &
  '$desk/bin/xfdesktop' >'$D/xfdesktop.log' 2>&1 &
  '$panel/bin/xfce4-panel' >'$D/xfce4-panel.log' 2>&1 &
  echo ready; wait"
