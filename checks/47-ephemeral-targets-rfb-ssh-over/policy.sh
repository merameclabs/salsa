#!/usr/bin/env bash
# Gate 47: the destination allow-list for sandbox targets, black-box, in a
# private user, network and mount namespace (gate 19's recipe): `lo` holds public-looking addresses
# (11.0.0.5, 11.0.0.6, 11.0.1.5) and a private one (10.200.0.7), and a bind-mounted /etc/hosts (with
# RESOLV_MULTI=on) decides what each name resolves to. Stand-ins (`testenv wsproxy` in front of
# websockify and a vnc testenv) listen on 11.0.0.5, 11.0.1.5 and 10.200.0.7. [sandboxes] lists the
# domain *.sbx.test and the CIDRs 11.0.1.0/24, 169.254.169.254/32 and 127.0.0.0/8.
# - A listed domain's public address opens (rule 2), a listed CIDR literal opens (rule 1).
# - A listed domain's private address is denied `private`; one private address among public ones
#   too; an unlisted name `unlisted`: each target_denied, with the dialer's `dial denied` line.
# - An unlisted literal, a listed metadata address and Salsa's own address are refused at
#   registration (target_denied, naming the rule), with no dial.
# - A CLI target at the private address still opens: the allow-list is sandboxes' alone.
set -euo pipefail
if [[ ${PHASE47_NETNS:-} != 1 ]]; then
  if [[ -z ${SALSA_UNSHARE:-} || ! -x $SALSA_UNSHARE ]]; then
    echo "FAIL: SALSA_UNSHARE ('${SALSA_UNSHARE:-}') isn't an executable unshare (the dev shell sets it)" >&2
    exit 1
  fi
  exec env PHASE47_NETNS=1 RESOLV_MULTI=on "$SALSA_UNSHARE" --map-current-user --net --mount --keep-caps bash "$0" "$@"
fi
source "$REPO_ROOT/checks/47-ephemeral-targets-rfb-ssh-over/lib.sh"
trap cleanup47 EXIT

ip link set lo up
for a in 11.0.0.5 11.0.0.6 11.0.1.5 10.200.0.7; do ip addr add "$a/32" dev lo; done
cat >"$W/hosts" <<'EOF'
127.0.0.1 localhost
11.0.0.5 a.sbx.test
10.200.0.7 p.sbx.test
11.0.0.6 other.test
11.0.0.5 mixed.sbx.test
10.200.0.7 mixed.sbx.test
EOF
printf 'nameserver 127.0.0.1\noptions timeout:1 attempts:1\n' >"$W/resolv.conf"
mount --bind "$W/hosts" /etc/hosts
mount --bind "$W/resolv.conf" /etc/resolv.conf
python3 -I -c 'import socket, sys
got = sorted({a[4][0] for a in socket.getaddrinfo("mixed.sbx.test", 443)})
sys.exit(0 if got == ["10.200.0.7", "11.0.0.5"] else f"mixed.sbx.test resolves to {got} (RESOLV_MULTI=on)")'

vnc_start V
websockify_start WV "$V_PORT"
wsproxy_start PA --listen 11.0.0.5:0 --to "127.0.0.1:$WV_PORT"
wsproxy_start PL --listen 11.0.1.5:0 --to "127.0.0.1:$WV_PORT"
wsproxy_start PP --listen 10.200.0.7:0 --to "127.0.0.1:$WV_PORT"
toml=$(
  printf '[sandboxes]\ndomains = ["*.sbx.test"]\ncidrs = ["11.0.1.0/24", "169.254.169.254/32", "127.0.0.0/8"]\n\n'
  printf '[[target]]\nname = "cli-private"\nkind = "vnc"\nurl = "wss://p.sbx.test:%s/"\ncert_sha256 = "%s"\n\n' "$PP_PORT" "$PP_PIN"
)
ws_env "$toml"
SALSA_PORT=${SALSA_URL##*:}

eph() { # NAME URL PIN [KEY]: an ephemeral vnc session_open
  call "$1" session_open "$(jq -cn --arg u "$2" --arg p "$3" --arg k "${4:-$1}" \
    '{ephemeral: {kind: "vnc", url: $u, cert_sha256: $p}, open_key: $k}')"
}
denied_by() { # NAME RULE ADDR: target_denied, and the dialer's line for ADDR and RULE
  failed_with "$1" target_denied
  wait_for 5 log_has 'dial denied' "$(regex_quote "$3")" "$2" || fail "$1: no 'dial denied' line for $3 with rule $2"
}
agent_rows() { rows "$W/rows.json" && jq '[.targets[] | select(.source == "agent")] | length' "$W/rows.json"; }

# --- 1. Refused at registration: no dial ----------------------------------------------------------
eph r1 "wss://11.0.0.6:443/" "$PA_PIN"
failed_with r1 target_denied
jq -e '.sc.message | contains("11.0.0.6")' "$W/r1.json" >/dev/null || fail "an unlisted literal's message: $(jq -c .sc "$W/r1.json")"
eph r2 "wss://169.254.169.254:443/" "$PA_PIN"
failed_with r2 target_denied
jq -e '.sc.message | contains("metadata")' "$W/r2.json" >/dev/null || fail "a listed metadata address's message: $(jq -c .sc "$W/r2.json")"
eph r3 "wss://127.0.0.1:$SALSA_PORT/" "$PA_PIN"
failed_with r3 target_denied
jq -e '.sc.message | contains("salsa")' "$W/r3.json" >/dev/null || fail "Salsa's own address's message: $(jq -c .sc "$W/r3.json")"
if log_has 'dial denied' '11\.0\.0\.6'; then fail "an unlisted literal reached the dialer"; fi
[[ $(agent_rows) == 0 ]] || fail "a refused registration left a row: $(cat "$W/rows.json")"
echo "ok: an unlisted literal, a listed metadata address and Salsa's own are refused at registration, undialed"

# --- 2. Allowed -------------------------------------------------------------------------------------
eph a1 "wss://a.sbx.test:$PA_PORT/" "$PA_PIN"
ok a1
jq -e '(.images | length) == 1' "$W/a1.json" >/dev/null || fail "a listed domain's public address: no image"
eph a2 "wss://11.0.1.5:$PL_PORT/" "$PL_PIN"
ok a2
echo "ok: a listed domain's public address and a listed CIDR literal open"

# --- 3. Denied by the dialer ---------------------------------------------------------------------------
eph d1 "wss://p.sbx.test:$PP_PORT/" "$PP_PIN"
denied_by d1 private 10.200.0.7
eph d2 "wss://mixed.sbx.test:$PA_PORT/" "$PA_PIN"
denied_by d2 private 10.200.0.7
eph d3 "wss://other.test:$PA_PORT/" "$PA_PIN"
denied_by d3 unlisted 11.0.0.6
if [[ -s $PP_LOG ]]; then fail "the private address's front saw a connection: $(cat "$PP_LOG")"; fi
echo "ok: private (alone and among public addresses) and unlisted are denied by the dialer, which never connected"

# --- 4. A CLI target is the allow-list's no business ----------------------------------------------------
call c1 session_open '{"target": "cli-private", "open_key": "cli-1"}'
ok c1
wslog PP 'any(.[]; .status == 101)' || fail "the CLI target at the private address didn't open through its front"
echo "ok: a CLI target at a private address opens: the allow-list is sandboxes' alone"
