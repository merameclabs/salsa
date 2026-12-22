#!/usr/bin/env bash
# Gate 16: the SWP golden vectors. At least 182 cases, 93 of them invalid, with a valid Closed whose
# reason is recording_failed, and a valid Notice of kind recording (channel 3).
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
bash "$REPO_ROOT/checks/00-walking-skeleton/vectors-cover.sh" --min-total 182 --min-invalid 93 \
  0:Closed 3:Notice
f=$REPO_ROOT/testdata/swp/vectors.json
jq -e '[.cases[] | select(.kind == "message" and .channel == 0 and .message.type? == "Closed"
    and .message.reason? == "recording_failed" and .error == null)] | length > 0' "$f" >/dev/null ||
  fail "no valid vector for Closed with reason recording_failed"
jq -e '[.cases[] | select(.kind == "message" and .channel == 3 and .message.type? == "Notice"
    and .message.kind? == "recording" and .error == null)] | length > 0' "$f" >/dev/null ||
  fail "no valid vector for a Notice of kind recording"
echo ok
