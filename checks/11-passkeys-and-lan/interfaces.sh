#!/usr/bin/env bash
# Gate 11: the dialer's salsa rule over the host's interface addresses, in a private network
# namespace whose lo also has 10.200.0.1, 10.200.0.2 and fd00:5a15::1 (netns.sh). Alice, signed in,
# opens targets over SWP:
# - Login mode on 0.0.0.0:PORT:
#   - PORT on each interface address (both extra IPv4 addresses, the IPv6 one) and on 127.0.0.1
#     is target_denied, each with a `dial denied` line naming the target, the address and
#     rule="salsa";
#   - another, closed port on 10.200.0.1 is dialed: target_unreachable;
#   - dev-ssh opens.
# - On [::]:PORT, PORT on an IPv4 and on the IPv6 interface address is denied.
# - On 10.200.0.1:PORT, a specific address, PORT on 10.200.0.1 and 127.0.0.1 is denied, and PORT
#   on 10.200.0.2 is dialed (target_unreachable): only the listener's own address and loopback
#   are Salsa there.
set -euo pipefail
source "$REPO_ROOT/checks/11-passkeys-and-lan/netns.sh"
source "$REPO_ROOT/checks/11-passkeys-and-lan/lib.sh"
trap login_cleanup EXIT

sshd_start
PORT=$(held_port 0.0.0.0)
closed_port CLOSED
PUBLIC=https://$LAN_HOST:$PORT
lan_resolve "$PORT" "$LAN_ADDR"
idp_start
login_config "$W/salsa.toml"
add_target dev-ssh ops
lan_target() { # NAME HOST PORT
  sshd_allow "$1"
  tcli "add-$1" target add "$1" --host "$2" --port "$3" --user "$SSHD_USER" \
    --host-key "$SSHD_HOSTKEY" --role ops --replace
  want_rc "add-$1" 0
}
lan_target self-lan "$LAN_ADDR" "$PORT"
lan_target self-lan2 "$LAN_ADDR2" "$PORT"
lan_target self-lan6 "$LAN_ADDR6" "$PORT"
lan_target self-loop 127.0.0.1 "$PORT"
lan_target lan-closed "$LAN_ADDR" "$CLOSED"
tcli grant user grant alice@example.test ops
want_rc grant 0

J=$W/alice.jar
denied() { # NAME ADDR
  probe "$J" --resolve "$RESOLVE" --target "$1" --expect-error target_denied >"$W/$1.out" 2>&1 ||
    fail "$1 ($2, port $PORT) wasn't target_denied: $(tail -c 400 "$W/$1.out")"
  log_has 'dial denied' "target=\"?$1\"?( |\$)" "addr=\"?$2\"?( |\$)" 'rule="?salsa"?( |$)' ||
    fail "no 'dial denied' line for $1 with addr $2 and rule salsa: $(grep 'dial' "$LOG_FILE" | tail -n 5)"
}
dialed() { # NAME
  probe "$J" --resolve "$RESOLVE" --target "$1" --expect-error target_unreachable >"$W/$1.out" 2>&1 ||
    fail "$1 wasn't dialed (want target_unreachable): $(tail -c 400 "$W/$1.out")"
}

# 0.0.0.0: every interface address is Salsa's on its port.
serve_at "0.0.0.0:$PORT" "$W/salsa.toml"
sign_in "$J" alice@example.test
probe "$J" --resolve "$RESOLVE" --target dev-ssh --cmd 'echo iface-ok' --dump-diffs "$W/diffs" >"$W/dev.out" 2>&1 ||
  fail "dev-ssh failed to open: $(tail -c 400 "$W/dev.out")"
grep -q iface-ok "$W/diffs" || fail "dev-ssh's output has no iface-ok"
denied self-lan "$LAN_ADDR"
denied self-lan2 "$LAN_ADDR2"
denied self-lan6 "$LAN_ADDR6"
denied self-loop 127.0.0.1
dialed lan-closed
salsa_stop || fail "salsa serve on 0.0.0.0 didn't stop cleanly"

# [::]: either family, for the IPv6 unspecified address too. The login session outlives restarts.
serve_at "[::]:$PORT" "$W/salsa.toml"
denied self-lan "$LAN_ADDR"
denied self-lan6 "$LAN_ADDR6"
salsa_stop || fail "salsa serve on [::] didn't stop cleanly"

# A specific address.
serve_at "$LAN_ADDR:$PORT" "$W/salsa.toml"
denied self-lan "$LAN_ADDR"
denied self-loop 127.0.0.1
dialed self-lan2
salsa_stop || fail "salsa serve on $LAN_ADDR didn't stop cleanly"
echo ok
