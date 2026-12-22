#!/usr/bin/env bash
# Gate 43: staleness and events on the scene desktop, through
# agent43.py's `stale` scenario: a click on a tile that changed since the observation is
# stale_observation (nothing reaches the desktop; the fresh screen, its unsolicited_change, its step
# and line) and the same call again runs; a second act isn't checked; keys alone aren't stale;
# `settle.ignore` and an active region leave tiles out; a drag's later point is a target; events are
# reported once; REST acts aren't checked; a new screen size makes the next act stale, with
# display_changed.
set -euo pipefail
source "$REPO_ROOT/checks/43-settling-steps-and-staleness-on/lib.sh"
trap cleanup43 EXIT

scene_start S
desk_env "$(fake_toml scenes "$S_PORT")"
scenario43 stale --target scenes --log "$S_LOG" --control "$S_FIFO"
