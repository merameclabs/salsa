#!/usr/bin/env bash
# Makes shadow-progressive.sgfx, shadow-progressive.rgb and shadow-progressive-first.bin:
# about a second of FreeRDP's shadow server sending Progressive at 320x200, recorded
# with `salsa rdp probe --record`; the X screen it showed, from xwd; and its first payload.
# Run it in the dev shell, from the repository's root, after `cargo build --release`:
#   nix develop -c bash testdata/rdp/gfx/make-shadow-progressive.sh
set -euo pipefail
here=testdata/rdp/gfx
salsa=target/release/salsa
dev=target/release/salsa-dev
w=$(mktemp -d "${HOME}/scratch/salsa-fixture.XXXXXX")
env_pid=""
trap 'if [[ -n $env_pid ]]; then kill -TERM "$env_pid" 2>/dev/null || true; wait "$env_pid" 2>/dev/null || true; fi; rm -rf "$w"' EXIT

(umask 077; head -c 64 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 24 >"$w/password"; echo >>"$w/password")
"$dev" testenv rdp --size 320x200 --codec progressive --password-file "$w/password" --json >"$w/env.json" &
env_pid=$!
for _ in $(seq 200); do
  if jq -e .port "$w/env.json" >/dev/null 2>&1; then break; fi
  sleep 0.05
done
port=$(jq -r .port "$w/env.json")
display=$(jq -r .display "$w/env.json")
x() { env -u WAYLAND_DISPLAY -u XDG_SESSION_TYPE -u XAUTHORITY DISPLAY="$display" "$@"; }

# The probe reads the state directory itself: a target and its secret are all it needs.
"$salsa" target add shadow --kind rdp --host 127.0.0.1 --port "$port" --user "$(jq -r .user "$w/env.json")" \
  --password-ref shadow-pw --cert-sha256 "$(jq -r .cert_sha256 "$w/env.json")" --state-dir "$w/state" >/dev/null
"$salsa" secret set shadow-pw --target shadow --state-dir "$w/state" <"$w/password" >/dev/null

# Something to see, then a still screen.
x xdotool mousemove 20 20
x xdotool type --delay 20 'echo salsa'
x xdotool key Return
sleep 1
"$salsa" rdp probe shadow --seconds 1 --size 320x200 --record --out "$w/probe" --state-dir "$w/state" --json >"$w/report.json"
x xwd -root -silent | python3 -I checks/27-rdp-windows-codecs/xwd_to_rgb.py "$here/shadow-progressive.rgb"
"$dev" gfx replay "$w/probe/gfx.sgfx" --json --ops "$w/ops" >"$w/replay.json"
cp "$w/probe/gfx.sgfx" "$here/shadow-progressive.sgfx"
cp "$w/ops/000001.bin" "$here/shadow-progressive-first.bin"
jq -c '{ended, desktop, codecs: .gfx.codecs, frames: .gfx.frames, picture}' "$w/report.json"
ls -l "$here"/shadow-progressive*
