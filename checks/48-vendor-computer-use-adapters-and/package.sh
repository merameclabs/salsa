#!/usr/bin/env bash
# Gate 48: the SDK's wheel builds offline from the dev shell's packages;
# installed with no dependencies into a fresh venv over them, salsa_sdk and its three adapters
# import; the wheel holds no tests; its metadata has the dependencies and the extras' bounds. It has
# its release's version, so that pip moves to the next release's wheel with no --force-reinstall.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"
W=$(mktemp -d "${GATE_TMP:-/tmp}/phase48-wheel.XXXXXX")
trap 'rm -rf "$W"' EXIT

SALSA_VERSION=0.2.0-dev.24 python3 -I "$REPO_ROOT/sdk/python/wheel.py" "$W/before" >"$W/wheel.log" 2>&1 ||
  fail "the release before's wheel didn't build: $(tail -c 800 "$W/wheel.log")"
SALSA_VERSION=0.2.0-dev.25 python3 -I "$REPO_ROOT/sdk/python/wheel.py" "$W/dist" >"$W/wheel.log" 2>&1 || fail "the wheel didn't build: $(tail -c 800 "$W/wheel.log")"
whl=$(ls "$W"/dist/salsa_sdk-*.whl 2>/dev/null | head -1)
[[ -n $whl ]] || fail "no salsa_sdk-*.whl in $W/dist: $(ls "$W/dist")"
# The README's install line names the file a release has: run as it is, but for the server's answer.
line=$(grep '^wheel=' "$REPO_ROOT/sdk/python/README.md") || fail "sdk/python/README.md has no install line"
named=$(v=0.2.0-dev.25 bash -c "$line"'; echo "$wheel"')
[[ $named == */v0.2.0-dev.25/"${whl##*/}" ]] || fail "sdk/python/README.md's install line names $named, not ${whl##*/}"
python3 -I - "$whl" <<'PY' || fail "the wheel's contents or metadata are wrong (above)"
import sys
import zipfile

z = zipfile.ZipFile(sys.argv[1])
names = z.namelist()
bad = []
for need in ("salsa_sdk/__init__.py", "salsa_sdk/api.py", "salsa_sdk/mcp.py", "salsa_sdk/desktop.py",
             "salsa_sdk/adapters/anthropic.py", "salsa_sdk/adapters/openai.py", "salsa_sdk/adapters/gemini.py"):
    if need not in names:
        bad.append(f"missing {need}")
if any("/tests/" in n or n.startswith("tests/") for n in names):
    bad.append("it holds tests")
meta = z.read(next(n for n in names if n.endswith(".dist-info/METADATA"))).decode()
# PEP 508 markers quote either way (hatchling writes extra == 'x'): compared with double quotes.
reqs = [l.split(":", 1)[1].strip().replace(" ", "").replace("'", '"') for l in meta.splitlines()
        if l.startswith("Requires-Dist:")]
for want in ('httpx<1,>=0.28', 'cryptography>=44', 'anthropic<2,>=1.8;extra=="anthropic"',
             'openai-agents<0.21,>=0.20;extra=="openai"', 'openai<3,>=2.45;extra=="openai"',
             'google-genai<3,>=2.28;extra=="gemini"'):
    if want not in reqs:
        bad.append(f"Requires-Dist lacks {want} (has {reqs})")
for b in bad:
    print(f"FAIL: {b}")
sys.exit(1 if bad else 0)
PY
# The venv has no pip of its own: bootstrapping one (ensurepip) was a third of the check's CPU, and
# the dev shell's pip installs into the venv as well (`--python`).
python3 -m venv --without-pip --system-site-packages "$W/venv" >/dev/null || fail "python3 -m venv failed"
python3 -m pip --python "$W/venv/bin/python" install --no-deps --no-index -q "$W"/before/*.whl >"$W/install.log" 2>&1 ||
  fail "the release before's wheel didn't install: $(tail -c 600 "$W/install.log")"
python3 -m pip --python "$W/venv/bin/python" install --no-deps --no-index -q "$whl" >"$W/install.log" 2>&1 ||
  fail "the wheel didn't install: $(tail -c 600 "$W/install.log")"
(cd "$W" && "$W/venv/bin/python" -I -c '
import salsa_sdk, salsa_sdk.adapters.anthropic, salsa_sdk.adapters.openai, salsa_sdk.adapters.gemini
assert salsa_sdk.__version__ == "0.2.0.dev25", "after the next release is installed: " + salsa_sdk.__version__
assert salsa_sdk.__file__.startswith(__import__("sys").prefix), salsa_sdk.__file__
print("ok: salsa_sdk", salsa_sdk.__version__, "and its adapters import from", salsa_sdk.__file__)
') || fail "the installed wheel doesn't import"
echo "ok: the wheel"
