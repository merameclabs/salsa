#!/usr/bin/env bash
# Gate 13: testdata/dpop/rfc9449.json holds RFC 9449's example proofs: its source and the RFC text's
# SHA-256, and exactly three cases, each with its proof (by SHA-256), htm, htu, now, access token
# and thumbprint. testdata/dpop/NOTICE says where they come from.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
F=$REPO_ROOT/testdata/dpop/rfc9449.json
[[ -f $F ]] || fail "$F doesn't exist"
grep -qF 'RFC 9449' "$REPO_ROOT/testdata/dpop/NOTICE" 2>/dev/null || fail "testdata/dpop/NOTICE doesn't name RFC 9449"
python3 -I - "$F" <<'PY'
import hashlib
import json
import sys

d = json.load(open(sys.argv[1]))


def want(ok, what):
    if not ok:
        sys.exit(f"FAIL: {what}")


JKT = "0ZcOCORZNYy-DWpqq30jZyJGHTN0d2HglBV3uiguA4I"
TOKEN = "Kz~8mXK1EalYznwH-LC-1fBAo.4Ljp~zsPE_NeO.gxU"
CASES = [
    ("figure-2", "b9f39cf5a1e45db8633217873cdbf35ef20fc24a625e3c0b7b7f71211c4c1823", "POST",
     "https://server.example.com/token", 1562262616, None),
    ("figure-7", "ab8183a3d23cda45e0bfbb61cbcca605fa3871cd06335b8ac6b53015df7cfc2c", "POST",
     "https://server.example.com/token", 1562265296, None),
    ("figure-13", "544a3f917838153978dcd40faad4a6b8239728b81e40fe7652742d076d73dc65", "GET",
     "https://resource.example.org/protectedresource", 1562262618, TOKEN),
]
want(isinstance(d, dict) and sorted(d) == ["cases", "source", "source_sha256"], f"the top-level keys are {sorted(d)}")
want(d["source"] == "https://www.rfc-editor.org/rfc/rfc9449.txt", f"the source is {d['source']!r}")
want(d["source_sha256"] == "3842c58e1f6043389416023b9bb8d765048266024982fbbd90640e05943f4e13",
     f"the source's SHA-256 is {d['source_sha256']!r}")
cases = d["cases"]
want(isinstance(cases, list) and len(cases) == len(CASES), "there must be exactly three cases")
for c, (name, sha, htm, htu, now, token) in zip(cases, CASES):
    want(sorted(c) == ["access_token", "htm", "htu", "jkt", "name", "now", "proof"], f"{name}: the keys are {sorted(c)}")
    want(c["name"] == name, f"the case {c['name']!r} is where {name!r} should be")
    want(hashlib.sha256(c["proof"].encode()).hexdigest() == sha, f"{name}: the proof isn't the RFC's")
    want((c["htm"], c["htu"], c["now"], c["access_token"], c["jkt"]) == (htm, htu, now, token, JKT),
         f"{name}: htm, htu, now, access_token or jkt differ from the RFC's")
print("ok")
PY
