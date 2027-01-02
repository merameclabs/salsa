#!/usr/bin/env bash
# Gate 54: the CLI and the API agree, black-box, on
# `salsa serve --dev` (dev-ssh from its config file) as --dev's browser, an admin:
# - a target of each kind and alternative added by `salsa target add` reads back through
#   admin_target_get as the expected TargetSettings document, normalized, with source cli;
# - targets written through the API read back through `salsa target list --json` with the same values,
#   and source api;
# - the same bad value is refused by both, the CLI naming its flag and the API the member's pointer.
# None of these targets is dialed.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap 'salsa_stop || true; sshd_stop' EXIT
SO=(-H 'Sec-Fetch-Site: same-origin')
JSONH=(-H 'Content-Type: application/json')
NONE=(-H 'If-None-Match: *')
HEX=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
HEX_COLONS=$(sed 's/../&:/g; s/:$//' <<<"$HEX" | tr a-f A-F)

dev_mode
PIN=$SSHD_HOSTKEY
ssh-keygen -q -t ed25519 -N '' -C host-ca -f "$W/host-ca" </dev/null
CA_KEY=$(cut -d' ' -f1,2 "$W/host-ca.pub")

added() { # NAME EXPECTED_SETTINGS ARGS...: salsa target add NAME ARGS…, then admin_target_get NAME
  local name=$1 want=$2
  shift 2
  tcli "add-$name" target add "$name" "$@"
  want_rc "add-$name" 0
  req GET "/api/v1/admin/targets/$name" "${SO[@]}"
  [[ $HTTP_STATUS == 200 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 300 "$RESP")"
  jq -e --argjson w "$want" '.settings == $w and .source == "cli"' "$RESP" >/dev/null ||
    fail "$name, added by the CLI, reads back as $(jq -c . "$RESP" | head -c 700), not $want"
}

added c-ssh "$(jq -cn --arg k "$PIN" '{name: "c-ssh", kind: "ssh", address: {type: "tcp", host: "192.0.2.20", port: 2222},
  user: "u", host_trust: {type: "pin", sha256: $k}, password_ref: "c-pw", max_sessions: 4, sudo_path: "/opt/sudo",
  osc52: "allow-write", osc8_schemes: ["https"], files: "download", roles: ["dev", "ops"], tags: ["prod"]}')" \
  --host 192.0.2.20 --port 2222 --user u --host-key "$PIN" --password-ref c-pw --max-sessions 4 --sudo-path /opt/sudo \
  --osc52 allow-write --osc8-scheme https --files download --role ops --role dev --tag prod
added c-ssh-ca "$(jq -cn --arg c "$CA_KEY" '{name: "c-ssh-ca", kind: "ssh", address: {type: "tcp", host: "192.0.2.20", port: 22},
  user: "u", host_trust: {type: "ca", public_key: $c}, password_ref: null, max_sessions: 10, sudo_path: "/usr/bin/sudo",
  osc52: "deny", osc8_schemes: ["http", "https"], files: "both", roles: [], tags: []}')" \
  --host 192.0.2.20 --port 22 --user u --host-ca "$W/host-ca.pub"
added c-ws "$(jq -cn --arg k "$PIN" --arg h "$HEX" '{name: "c-ws", kind: "ssh", address: {type: "websocket",
  url: "wss://a.example/x", headers: [{name: "x-token", secret_ref: "tok-1"}], cert_sha256: $h}, user: "u",
  host_trust: {type: "pin", sha256: $k}, password_ref: null, max_sessions: 10, sudo_path: "/usr/bin/sudo",
  osc52: "deny", osc8_schemes: ["http", "https"], files: "both", roles: [], tags: []}')" \
  --url wss://a.example/x --header x-token=tok-1 --cert-sha256 "$HEX" --user u --host-key "$PIN"
added c-vnc '{"name": "c-vnc", "kind": "vnc", "address": {"type": "tcp", "host": "192.0.2.21", "port": 5901},
  "user": null, "password_ref": "v-pw", "cert_sha256": null, "cert_ca": null, "clipboard": {"mode": "to-remote", "max_bytes": 100, "formats": "text-html-image", "max_image_bytes": 8388608}, "files": "upload", "files_via": null, "roles": ["lab"], "tags": []}' \
  --kind vnc --host 192.0.2.21 --port 5901 --password-ref v-pw --clipboard to-remote --clipboard-max-bytes 100 --role lab
added c-rdp "$(jq -cn --arg h "$HEX" '{name: "c-rdp", kind: "rdp", address: {type: "tcp", host: "win1.corp.example", port: 3389},
  cert_sha256: $h, login: {auth: {type: "kerberos", realm: "CORP.EXAMPLE", kdc: "tcp://kdc.corp.example",
  kdc_cert_sha256: null, spn_host: null}, credentials: {type: "vault", user: "svc", password_ref: "r-pw"},
  logon: "restricted-admin"}, clipboard: {mode: "both", max_bytes: 1048576, formats: "text-html-image", max_image_bytes: 8388608}, audio: "on", class: "full", session_hosts: [], files: "download", files_via: "c-ssh", roles: ["ops"], tags: []}')" \
  --kind rdp --host win1.corp.example --port 3389 --user svc --password-ref r-pw --cert-sha256 "$HEX_COLONS" \
  --realm corp.example --kdc tcp://kdc.corp.example --files download --files-via c-ssh --role ops
added c-rdp-prompt "$(jq -cn --arg h "$HEX" '{name: "c-rdp-prompt", kind: "rdp", address: {type: "tcp", host: "192.0.2.22",
  port: 3390}, cert_sha256: $h, login: {auth: {type: "ntlm"}, credentials: {type: "prompt"}, logon: "delegate"},
  clipboard: {mode: "both", max_bytes: 1048576, formats: "text-html-image", max_image_bytes: 8388608}, audio: "off", class: "lean", session_hosts: [], files: "both", files_via: null, roles: [], tags: []}')" \
  --kind rdp --host 192.0.2.22 --port 3390 --cert-sha256 "$HEX" --auth ntlm --credentials prompt --class lean --audio off
echo "ok: a target of each kind added by the CLI reads back through the API as its document"

# Written through the API, read back through the CLI.
put() { # NAME SETTINGS
  req PUT "/api/v1/admin/targets/$1" "${SO[@]}" --data-binary "$2" "${JSONH[@]}" "${NONE[@]}"
  [[ $HTTP_STATUS == 201 ]] || fail "$LAST answered $HTTP_STATUS: $(head -c 400 "$RESP")"
}
put a-vnc '{"name": "a-vnc", "kind": "vnc", "address": {"type": "tcp", "host": "192.0.2.30", "port": 5902},
  "user": null, "password_ref": "a-vnc-pw", "cert_sha256": null, "cert_ca": null, "clipboard": {"mode": "from-remote", "max_bytes": 2048, "formats": "text-html-image", "max_image_bytes": 8388608}, "roles": ["staff"], "tags": ["lab"]}'
put a-ssh "$(jq -cn --arg c "$CA_KEY host-ca" '{name: "a-ssh", kind: "ssh", address: {type: "tcp", host: "192.0.2.31", port: 2200},
  user: "deploy", host_trust: {type: "ca", public_key: $c}, password_ref: null, max_sessions: 3, sudo_path: "/usr/bin/sudo",
  osc52: "deny", osc8_schemes: ["https"], files: "off", roles: ["staff"], tags: []}')"
put a-rdp "$(jq -cn --arg h "$HEX" '{name: "a-rdp", kind: "rdp", address: {type: "tcp", host: "192.0.2.32", port: 3389},
  cert_sha256: $h, login: {auth: {type: "ntlm"}, credentials: {type: "vault", user: "CORP\\svc", password_ref: "a-rdp-pw"},
  logon: "delegate"}, clipboard: {mode: "off", max_bytes: 1, formats: "text-html-image", max_image_bytes: 8388608}, audio: "off", class: "lean", session_hosts: [], files: "upload", files_via: "a-ssh", roles: [], tags: []}')"
tcli list target list --json
want_rc list 0
jq -e --arg c "$CA_KEY" --arg h "$HEX" '[.targets[] | {key: .name, value: .}] | from_entries as $t
  | ($t["a-vnc"] | .kind == "vnc" and .host == "192.0.2.30" and .port == 5902 and .password_ref == "a-vnc-pw"
      and .clipboard == "from-remote" and .clipboard_max_bytes == 2048 and .roles == ["staff"] and .tags == ["lab"]
      and .source == "api")
  and ($t["a-ssh"] | .kind == "ssh" and .host == "192.0.2.31" and .port == 2200 and .user == "deploy"
      and .principal == "a-ssh/deploy" and .host_ca == $c and .host_key_sha256 == null and .max_sessions == 3
      and .osc8_schemes == ["https"] and .roles == ["staff"] and .source == "api")
  and ($t["a-rdp"] | .kind == "rdp" and .host == "192.0.2.32" and .user == "CORP\\svc" and .password_ref == "a-rdp-pw"
      and .cert_sha256 == $h and .auth == "ntlm" and .credentials == "vault" and .logon == "delegate"
      and .clipboard == "off" and .clipboard_max_bytes == 1 and .audio == "off" and .source == "api")' "$W/list.out" >/dev/null ||
  fail "salsa target list --json doesn't show the API's targets as written: $(jq -c '[.targets[] | select(.name | startswith("a-"))]' "$W/list.out" | head -c 1200)"
echo "ok: targets written through the API read back through salsa target list --json"

# The same bad value, refused by both: the CLI names its flag, the API the member's pointer.
tcli bad-port target add b-ssh --host 192.0.2.40 --port 70000 --user u --host-key "$PIN"
want_rc bad-port 1
grep -q -- '--port' "$W/bad-port.err" || fail "the CLI's refusal of port 70000 doesn't name --port: $(cat "$W/bad-port.err")"
put_bad() { # NAME SETTINGS POINTER
  req PUT "/api/v1/admin/targets/$1" "${SO[@]}" --data-binary "$2" "${JSONH[@]}" "${NONE[@]}"
  [[ $HTTP_STATUS == 400 ]] || fail "$LAST answered $HTTP_STATUS, want 400: $(head -c 300 "$RESP")"
  jq -e --arg p "$3" '.code == "invalid_request" and any(.errors[]; .in == "body" and .name == $p)' "$RESP" >/dev/null ||
    fail "$LAST: the refusal doesn't name $3: $(head -c 400 "$RESP")"
}
put_bad b-ssh "$(jq -cn --arg k "$PIN" '{name: "b-ssh", kind: "ssh", address: {type: "tcp", host: "192.0.2.40", port: 70000},
  user: "u", host_trust: {type: "pin", sha256: $k}, password_ref: null, max_sessions: 10, sudo_path: "/usr/bin/sudo",
  osc52: "deny", osc8_schemes: [], files: "both", roles: [], tags: []}')" /address/port
tcli bad-kdc target add b-rdp --kind rdp --host win2.corp.example --port 3389 --user svc --password-ref r-pw \
  --cert-sha256 "$HEX" --realm CORP.EXAMPLE --kdc https://kdcproxy.corp.example/KdcProxy
want_rc bad-kdc 2
grep -q -- '--kdc-cert-sha256' "$W/bad-kdc.err" || fail "the CLI's refusal doesn't name --kdc-cert-sha256: $(cat "$W/bad-kdc.err")"
put_bad b-rdp "$(jq -cn --arg h "$HEX" '{name: "b-rdp", kind: "rdp", address: {type: "tcp", host: "win2.corp.example", port: 3389},
  cert_sha256: $h, login: {auth: {type: "kerberos", realm: "CORP.EXAMPLE", kdc: "https://kdcproxy.corp.example/KdcProxy",
  kdc_cert_sha256: null, spn_host: null}, credentials: {type: "vault", user: "svc", password_ref: "r-pw"},
  logon: "restricted-admin"}, clipboard: {mode: "both", max_bytes: 1048576, formats: "text-html-image", max_image_bytes: 8388608}, audio: "on", class: "full", session_hosts: [], roles: [], tags: []}')" /login/auth/kdc_cert_sha256
echo "ok: a bad port and a KDC proxy with no pin are refused by both, by flag and by pointer"
