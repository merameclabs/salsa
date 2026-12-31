#!/usr/bin/env bash
# Gate 40: the time a Kerberos login adds (`measure krb`).
# testenv kdc, testenv rdp --kerberos (planar), and a Kerberos vault target through the KDC proxy,
# every CPU kept awake (tools/keep-awake). 22 opens one after another, each `probe desktop` waiting for its
# first frame and closing; the first two are left out. Prints
# {"first_frame_ms": {n, p50, p95}, "credssp_ms": {n, p50, p95}, "samples": N}.
set -euo pipefail
source "$REPO_ROOT/checks/40-kerberos-first-rdp-credentials/lib.sh"
trap 'let_sleep; cleanup40' EXIT

OPENS=22
SKIP=2
new_pw SALSA
kdc_start K --account "salsa=$W/SALSA.pw"
rdp_start A --kerberos "$K_OUT"
krb_rdp_toml krb "$A_PORT" "$A_CERT" 'user = "salsa"' 'password_ref = "salsa-pw"' 'realm = "SALSA.TEST"' \
  "kdc = \"$K_PROXY\"" "kdc_cert_sha256 = \"$K_PROXY_CERT\"" >"$W/salsa.toml"
salsa_start --config "$W/salsa.toml"
secret salsa-pw krb "$SALSA_PW"
keep_awake

: >"$W/first.txt"
for ((i = 0; i < OPENS; i++)); do
  desktop "open-$i" krb
  [[ $RC == 0 ]] || fail "open $i failed: $(cat "$W/open-$i.json") $(tail -c 400 "$W/open-$i.err")"
  ((i < SKIP)) || jq -e '.first_frame_ms | type == "number"' "$W/open-$i.json" >/dev/null ||
    fail "open $i has no first_frame_ms: $(cat "$W/open-$i.json")"
  ((i < SKIP)) || jq -r .first_frame_ms "$W/open-$i.json" >>"$W/first.txt"
done
let_sleep
# credssp_ms from each `rdp login` line, in order, the first SKIP left out.
python3 -I - "$SALSA_STATE/stderr" "$SKIP" >"$W/credssp.txt" <<'PY'
import re
import sys

skip = int(sys.argv[2])
vals = []
with open(sys.argv[1], errors="replace") as f:
    for line in f:
        if "rdp login" in line:
            m = re.search(r'credssp_ms="?([0-9.]+)', line)
            if m:
                vals.append(m.group(1))
print("\n".join(vals[skip:]))
PY
python3 -I - "$W/first.txt" "$W/credssp.txt" <<'PY'
import json
import statistics
import sys


def summary(path):
    xs = sorted(float(x) for x in open(path).read().split())
    if not xs:
        return {"n": 0, "p50": None, "p95": None}
    p95 = xs[min(len(xs) - 1, int(round(0.95 * (len(xs) - 1))))]
    return {"n": len(xs), "p50": statistics.median(xs), "p95": p95}


first = summary(sys.argv[1])
credssp = summary(sys.argv[2])
print(json.dumps({"first_frame_ms": first, "credssp_ms": credssp, "samples": min(first["n"], credssp["n"])}))
PY
