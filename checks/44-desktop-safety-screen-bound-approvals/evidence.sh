#!/usr/bin/env bash
# Gate 44, through agent44.py's `evidence` scenario: a scripted session
# on the scene desktop tagged prod (an observe, a held click confirmed and run, a second one voided
# by a change, a third declined), then its recording through `salsa recording export`: the JSONL's
# evidence event (one, for the act that ran: its call, step, base and approval), its approval events
# in order with their calls and via, its image records (each approval screen once, in order, before
# its pending event); the trajectory export's lines, outcomes, evidence, approvals, images written
# once by their SHA-256, and end counts; --images with --format jsonl exits 2; the export is audited.
set -euo pipefail
source "$REPO_ROOT/checks/44-desktop-safety-screen-bound-approvals/lib.sh"
trap cleanup43 EXIT

scenes_env
mkdir -p "$W/evidence"
scenario44 evidence --prod scenes-prod --log "$S_LOG" --control "$S_FIFO" --dir "$W/evidence"
