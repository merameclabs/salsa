#!/usr/bin/env bash
# Gate 37: the lock states, black-box, with `salsa-dev probe desktop --sync`. FreeRDP's shadow
# server logs each synchronize event it ignores, so the count of those lines is what reached it.
# - A session with no Sync sends none: Salsa's connection sends no input synchronize event.
# - Two Syncs reach the server as exactly two synchronize events, and keys after them still type.
# - A vnc session ignores a Sync, and keeps typing.
set -euo pipefail
source "$REPO_ROOT/checks/37-keyboard-layouts-ime-and-keyboard/lib.sh"
trap cleanup29 EXIT
kb_env

# --- No Sync, no synchronize event ---------------------------------------------------------------------
hold_desktop N dev-rdp 8000 --type 'touch no-sync.txt'
wait_for 5 test -f "$R_DIR/no-sync.txt" || fail "N's keys didn't reach the rdp desktop's shell"
ended_clean N
n=$(shadow_count "$SYNC_LINE")
((n == 0)) || fail "the shadow server logged $n synchronize events for a session that sent no Sync"

# --- Two Syncs, then keys ------------------------------------------------------------------------------
hold_desktop S dev-rdp 8000 --sync 4 --sync 0 --type 'touch synced.txt'
wait_for 5 test -f "$R_DIR/synced.txt" || fail "keys sent after the Syncs didn't reach the shell"
wait_for 5 shadow_at_least "$SYNC_LINE" 2 ||
  fail "the shadow server logged $(shadow_count "$SYNC_LINE") synchronize events, want 2"
wait_for 3 stats_ok "$S_SID" '.keys.syncs == 2' ||
  fail "S's keys: $(jq -c .keys "$W/stats-kb.json" 2>/dev/null), want syncs 2"
ended_clean S
n=$(shadow_count "$SYNC_LINE")
((n == 2)) || fail "the shadow server logged $n synchronize events in all, want exactly 2"

# --- A vnc session ignores a Sync ----------------------------------------------------------------------
hold_desktop V1 dev-vnc 8000 --sync 4 --type 'echo vnc-sync > vs.txt'
wait_for 5 holds "$V_DIR/vs.txt" 'vnc-sync' ||
  fail "typing after a Sync didn't reach the vnc desktop's shell: $(cat "$V_DIR/vs.txt" 2>/dev/null)"
ended_clean V1
echo ok
