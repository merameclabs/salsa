# shellcheck shell=bash
# Sourced first by gate 11's checks that run in a private network namespace.
# - Outside one, it re-executes the script in a new user and network namespace: the dev shell's
#   util-linux unshare (SALSA_UNSHARE), with --map-current-user --net --keep-caps.
# - Inside, it brings lo up and adds the checks' "LAN" addresses to it: 10.200.0.1/32,
#   10.200.0.2/32 and fd00:5a15::1/128 (lib.sh's LAN_ADDR, LAN_ADDR2 and LAN_ADDR6).
# Names don't resolve in there, so the checks give curl and `salsa-dev probe term` the address with
# --resolve (lib.sh's lan_resolve), and the IdP and targets are IP addresses.
if [[ ${PHASE11_NETNS:-} != 1 ]]; then
  if [[ -z ${SALSA_UNSHARE:-} || ! -x $SALSA_UNSHARE ]]; then
    echo "FAIL: SALSA_UNSHARE ('${SALSA_UNSHARE:-}') isn't an executable unshare (the dev shell sets it)" >&2
    exit 1
  fi
  exec env PHASE11_NETNS=1 "$SALSA_UNSHARE" --map-current-user --net --keep-caps bash "$0" "$@"
fi
ip link set lo up
ip addr add 10.200.0.1/32 dev lo
ip addr add 10.200.0.2/32 dev lo
ip -6 addr add fd00:5a15::1/128 dev lo
