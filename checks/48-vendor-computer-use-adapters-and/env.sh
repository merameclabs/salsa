#!/usr/bin/env bash
# Gate 48: the dev shell's Python carries the vendor SDKs the adapters are
# tested with, at the pinned versions, and the SDK's tools; flake.nix builds openai-agents 0.20.0.
set -euo pipefail
source "$REPO_ROOT/checks/00-walking-skeleton/lib.sh"

python3 -I - <<'PY' || fail "the dev shell's Python lacks a package the SDK is pinned to (above)"
import importlib.metadata as md
import sys

want = {
    "anthropic": lambda v: v.startswith("1.8."),
    "openai": lambda v: v.startswith("2.") and int(v.split(".")[1]) >= 45,
    "openai-agents": lambda v: v.startswith("0.20."),
    "google-genai": lambda v: v.startswith("2.28."),
    "httpx": lambda v: True,
    "cryptography": lambda v: True,
    "pytest": lambda v: True,
    "mypy": lambda v: True,
    "hatchling": lambda v: True,
    "pip": lambda v: True,
}
bad = []
for name, good in want.items():
    try:
        v = md.version(name)
    except md.PackageNotFoundError:
        bad.append(f"{name}: missing")
        continue
    if not good(v):
        bad.append(f"{name}: {v}")
    print(f"ok: {name} {v}")
for mod in ("anthropic", "openai", "agents", "google.genai", "httpx", "cryptography"):
    __import__(mod)
if bad:
    print("FAIL: " + "; ".join(bad))
    sys.exit(1)
PY
ruff --version >/dev/null || fail "ruff isn't on the dev shell's PATH"
grep -q 'version = "0.20.0"' "$REPO_ROOT/flake.nix" || fail "flake.nix doesn't build openai-agents 0.20.0"
grep -q 'pythonRelaxDeps = \[ "websockets" \]' "$REPO_ROOT/flake.nix" ||
  fail "flake.nix doesn't relax openai-agents' websockets bound"
echo "ok: the dev shell's Python tools and vendor SDKs"
