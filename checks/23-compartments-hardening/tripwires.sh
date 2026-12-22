#!/usr/bin/env bash
# Gate 23: the seccomp tripwires, through `salsa-dev sandbox`. A killed op ends the probe by SIGSYS
# (status 159). In order (each part prints `ok: PROCESS`):
# - keys (the adapter's filter): socket, connect and exec;
# - the dialer: exec; a TCP bind gets EACCES from Landlock, not SIGSYS, since glibc binds route
#   netlink; it still connects;
# - the edge: exec, and a TCP bind as the dialer's; it still opens TCP sockets and connects;
# - the supervisor's tree-wide filter: ptrace, a raw IP socket, AF_PACKET and audit netlink; UNIX,
#   TCP, UDP and route netlink sockets still open (getifaddrs, in the dialer's LAN mode).
set -euo pipefail
source "$REPO_ROOT/checks/23-compartments-hardening/lib.sh"
trap jobs_cleanup EXIT

env23
OUTSIDE=$$

sb_killed keys socket inet
sb_killed keys connect "127.0.0.1:$SSHD_PORT"
sb_killed keys exec /bin/true
echo "ok: keys"

sb_errno dialer EACCES bind 127.0.0.1:0
sb_killed dialer exec /bin/true
sb_ok dialer connect "127.0.0.1:$SSHD_PORT"
echo "ok: dialer"

sb_errno edge EACCES bind 127.0.0.1:0
sb_killed edge exec /bin/true
sb_ok edge socket inet
sb_ok edge connect "127.0.0.1:$SSHD_PORT"
echo "ok: edge"

sb_killed supervisor ptrace "$OUTSIDE"
sb_killed supervisor socket raw
sb_killed supervisor socket packet
sb_killed supervisor socket netlink-audit
for kind in unix inet udp netlink-route; do
  sb_ok supervisor socket "$kind"
done
echo "ok: supervisor"
echo ok
