#!/usr/bin/env bash
# Gate 46: the golden vectors hold Lease's request and reason, valid and in each invalid form, each
# with its error code; gate 31's six Lease cases stay. Rust (swp_golden_vectors) and TypeScript
# (vectors.test.ts) both run them.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
f=testdata/swp/vectors.json
[[ -f $f ]] || fail "$f is missing"
jq -e '[.cases[] | select(.name == "lease-request-login" and .kind == "message" and .channel == 0 and .error == null
    and .message.type == "Lease" and .message.state == "paused" and .message.role == "viewer"
    and .message.request == "login" and .message.reason == "Sign in to the test bank, please")] | length == 1' "$f" >/dev/null ||
  fail "no valid lease-request-login (paused, viewer, login, 'Sign in to the test bank, please') on channel 0"
for n in lease-unknown-request lease-empty-reason lease-reason-over-500 lease-request-without-reason; do
  jq -e --arg n "$n" '[.cases[] | select(.name == $n and .kind == "message" and .channel == 0
      and .error == "invalid_value")] | length == 1' "$f" >/dev/null || fail "no vector $n on channel 0 with error invalid_value"
done
for n in lease-agent-viewer lease-person-controller lease-paused-viewer lease-unknown-state lease-unknown-role lease-missing-role; do
  jq -e --arg n "$n" '[.cases[] | select(.name == $n)] | length == 1' "$f" >/dev/null || fail "gate 31's vector $n is gone"
done
echo "ok: Lease's request and reason vectors, and gate 31's six"
