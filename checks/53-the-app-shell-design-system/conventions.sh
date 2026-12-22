#!/usr/bin/env bash
# Gate 53: the API's conventions: conventions.py validates
# api/openapi.json, then pages, filters and errors against salsa serve --dev with dev-ssh and 63
# more targets (bulk-00 to bulk-59 on the test sshd, never dialed, and bulk-vnc-0 to bulk-vnc-2 on a
# closed port), as --dev's browser.
set -euo pipefail
source "$REPO_ROOT/checks/01-ssh-terminal/lib.sh"
trap cleanup EXIT
python3 -I "$GATE_DIR/conventions.py" validate "$REPO_ROOT/api/openapi.json"
sshd_start
closed_port VNC_PORT
CFG=$(mktemp "${GATE_TMP:-/tmp}/phase53-conv.XXXXXX.toml")
write_config "$CFG" "$SSHD_HOSTKEY"
for i in $(seq -w 0 59); do
  printf '\n[[target]]\nname = "bulk-%s"\nkind = "ssh"\nhost = "127.0.0.1"\nport = %s\nuser = "%s"\nhost_key_sha256 = "%s"\n' \
    "$i" "$SSHD_PORT" "$SSHD_USER" "$SSHD_HOSTKEY" >>"$CFG"
done
for i in 0 1 2; do
  printf '\n[[target]]\nname = "bulk-vnc-%s"\nkind = "vnc"\nhost = "127.0.0.1"\nport = %s\n' "$i" "$VNC_PORT" >>"$CFG"
done
salsa_start --config "$CFG"
python3 -I "$GATE_DIR/conventions.py" live "$SALSA_URL" "$SALSA_STATE/tls/cert.pem"
