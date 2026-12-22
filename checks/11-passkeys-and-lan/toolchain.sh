#!/usr/bin/env bash
# Gate 11: the dev shell provides iproute2's `ip` and util-linux's unshare (SALSA_UNSHARE), and
# together they make a private network namespace with extra addresses on lo.
set -euo pipefail
fail() {
  echo "FAIL: $*" >&2
  exit 1
}
command -v ip >/dev/null || fail "ip isn't on PATH (the dev shell adds pkgs.iproute2)"
v=$(ip -V 2>&1)
[[ $v == *iproute2-* ]] || fail "ip -V says '$v'; want iproute2"
[[ -n ${SALSA_UNSHARE:-} && -x $SALSA_UNSHARE ]] ||
  fail "SALSA_UNSHARE ('${SALSA_UNSHARE:-}') isn't an executable unshare (the dev shell sets it)"
out=$("$SALSA_UNSHARE" --map-current-user --net --keep-caps bash -c \
  'ip link set lo up && ip addr add 10.200.0.1/32 dev lo && ip -6 addr add fd00:5a15::1/128 dev lo && ip -br addr show dev lo' 2>&1) ||
  fail "a private network namespace with extra addresses on lo failed: $out"
[[ $out == *10.200.0.1/32* && $out == *fd00:5a15::1/128* ]] || fail "lo in the namespace: $out"
echo "ok: $v; $out"
