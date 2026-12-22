#!/usr/bin/env bash
# Gate 00: unsafe code is forbidden workspace-wide, and every crate inherits the workspace lints.
set -euo pipefail
[[ -f Cargo.toml ]] || {
  echo "FAIL: Cargo.toml is missing" >&2
  exit 1
}
python3 - <<'PY'
import pathlib
import sys
import tomllib

root = tomllib.loads(pathlib.Path("Cargo.toml").read_text())
level = root.get("workspace", {}).get("lints", {}).get("rust", {}).get("unsafe_code")
if isinstance(level, dict):
    level = level.get("level")
if level != "forbid":
    sys.exit('FAIL: Cargo.toml must set [workspace.lints.rust] unsafe_code = "forbid"')
crates = sorted(pathlib.Path("crates").glob("*/Cargo.toml"))
if not crates:
    sys.exit("FAIL: there are no crates under crates/")
bad = [str(p) for p in crates
       if tomllib.loads(p.read_text()).get("lints", {}).get("workspace") is not True]
if bad:
    sys.exit("FAIL: these crates don't set [lints] workspace = true: " + ", ".join(bad))
print(f"ok: {len(crates)} crates forbid unsafe code")
PY
