#!/usr/bin/env bash
# Gate 30: an agent types into a real xterm, through desk.py's `typing` scenario. On x11vnc, `echo
# agent-vnc-OK é😀 > typed-vnc.txt` typed after a click on the xterm writes that text, in UTF-8, in
# the testenv's directory (method_used keysym), and xev says that ctrl+shift+s and shift+Tab came with their
# Shift.
# On FreeRDP's shadow server, `echo Agent-RDP_ok:42 +X > typed-rdp.txt` does the same with
# method_used scancode (the shifted characters go with Shift_L around them); `é` is method_used
# unicode, which the shadow server ignores, and the session stays open.
set -euo pipefail
source "$REPO_ROOT/checks/30-agent-desktops-observe-and-act/lib.sh"
trap cleanup30 EXIT

vnc_start V
rdp_start R
desk_env "$(
  vnc_toml dev-vnc "$V_PORT"
  rdp_toml dev-rdp "$R_PORT" "$R_CERT" dev-rdp-pw "$R_USER"
)"
secret dev-rdp-pw dev-rdp "$R_PASSWORD"
scenario typing --target dev-vnc --kind vnc --dir "$V_DIR"
scenario typing --target dev-rdp --kind rdp --dir "$R_DIR"
