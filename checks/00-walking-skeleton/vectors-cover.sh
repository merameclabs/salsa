#!/usr/bin/env bash
# Shared by every gate: the SWP golden vectors include a valid vector for each given
# message, plus minimum totals.
#   vectors-cover.sh [--min-total N] [--min-invalid N] CHANNEL:Type...
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
min_total=0 min_invalid=0
while [[ $# -gt 0 && $1 == --* ]]; do
  case $1 in
    --min-total) min_total=$2; shift 2 ;;
    --min-invalid) min_invalid=$2; shift 2 ;;
    *) fail "unknown option $1" ;;
  esac
done
[[ -f $f ]] || fail "$f is missing"
total=$(jq '.cases | length' "$f")
invalid=$(jq '[.cases[] | select(.error != null)] | length' "$f")
((total >= min_total)) || fail "need at least $min_total cases; have $total"
((invalid >= min_invalid)) || fail "need at least $min_invalid invalid cases; have $invalid"
for want in "$@"; do
  ch=${want%%:*} ty=${want#*:}
  jq -e --argjson ch "$ch" --arg ty "$ty" \
    '[.cases[] | select(.kind == "message" and .channel == $ch and .message.type? == $ty)] | length > 0' \
    "$f" >/dev/null || fail "no valid vector for $ty on channel $ch"
done
echo "ok: $total cases ($invalid invalid); covers $*"
