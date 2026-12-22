#!/usr/bin/env bash
# Gate 54: the server's checks agree with the published schema:
# schema.py's corpus against `salsa serve --dev` (dev-ssh on the test sshd, from the config file), as
# --dev's browser, an admin. No target of the corpus is dialed: their addresses are documentation
# ranges and example names.
set -euo pipefail
source "$REPO_ROOT/checks/13-service-principals-and-dpop/lib.sh"
trap 'salsa_stop || true; sshd_stop' EXIT
dev_mode
python3 -I "$GATE_DIR/schema.py" "$URL" "$CA"
