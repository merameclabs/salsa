#!/usr/bin/env python3
"""container.seccomp: the container's seccomp profile allows nothing more than Docker's default
and what the sandbox's namespaces need (docs/guides/operator.md, "The full sandbox").

    python3 -I checks/container/seccomp.py SALSA

- tools/container/seccomp-docker-default.json is Docker's default as moby/profiles published it
  at the version tools/container/seccomp.py names: its SHA-256 is pinned here, so the copy can't
  be loosened by hand. A new version (tools/container/seccomp.py --version) changes the pin.
- tools/container/seccomp.json is that file with one rule added at its end, NAMESPACES (this
  check's own copy, not the maker's), and nothing else changed: the same keys, the same values,
  the same rules in the same order.
- NAMESPACES' flags are those crates/salsa-sandbox's namespaces() gives unshare: a change there
  that needs another flag fails here until the profile is made for it.
- `SALSA seccomp-profile` prints tools/container/seccomp.json, byte for byte, and the guide's
  copy of the rule is NAMESPACES.
"""

from __future__ import annotations

import ast
import hashlib
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
DEFAULT = ROOT / "tools/container/seccomp-docker-default.json"
PROFILE = ROOT / "tools/container/seccomp.json"
MAKER = ROOT / "tools/container/seccomp.py"
SANDBOX = ROOT / "crates/salsa-sandbox/src/lib.rs"
GUIDE = ROOT / "docs/guides/operator.md"

# moby/profiles' seccomp/default.json at each version, as fetched.
PINNED = {
    "seccomp/v0.3.0": "6416b47770785a41ac59073cdc77d9fe98517df2799dc83ef207e622de3053f6",
}

FLAGS = {"CLONE_NEWUSER": 0x10000000, "CLONE_NEWNET": 0x40000000}
NAMESPACES = {
    "names": ["unshare"],
    "action": "SCMP_ACT_ALLOW",
    "args": [{"index": 0, "value": sum(FLAGS.values()), "op": "SCMP_CMP_EQ"}],
}


def maker_version() -> str:
    for node in ast.parse(MAKER.read_text()).body:
        if (
            isinstance(node, ast.Assign)
            and isinstance(node.targets[0], ast.Name)
            and node.targets[0].id == "DOCKER_PROFILE"
        ):
            return ast.literal_eval(node.value)
    raise SystemExit(f"container.seccomp: no DOCKER_PROFILE in {MAKER}")


def without_comment(rule: dict) -> dict:
    return {k: v for k, v in rule.items() if k != "comment"}


def main() -> None:
    salsa = sys.argv[1]
    errors: list[str] = []
    version = maker_version()
    raw = DEFAULT.read_bytes()
    digest = hashlib.sha256(raw).hexdigest()
    if PINNED.get(version) != digest:
        errors.append(
            f"{DEFAULT.name} (sha256 {digest}) isn't moby/profiles' default.json at {version} "
            f"as pinned here ({PINNED.get(version)})"
        )
    default = json.loads(raw)
    profile = json.loads(PROFILE.read_text())

    if set(profile) != set(default):
        errors.append(
            f"the profile's keys {sorted(profile)} aren't the default's {sorted(default)}"
        )
    for key in default:
        if key != "syscalls" and profile.get(key) != default[key]:
            errors.append(f"the profile's {key} isn't the default's")
    rules, base = profile.get("syscalls", []), default["syscalls"]
    if rules[: len(base)] != base:
        errors.append("the profile's rules don't start with the default's, unchanged")
    added = rules[len(base) :]
    if [without_comment(r) for r in added] != [NAMESPACES]:
        errors.append(
            f"the profile adds {json.dumps(added)} to the default's rules, not only {json.dumps(NAMESPACES)}"
        )

    # The sandbox's own call: unshare(CLONE_NEWUSER | CLONE_NEWNET), and no other unshare.
    body = re.search(r"\nfn namespaces\(\).*?\n}\n", SANDBOX.read_text(), re.DOTALL)
    calls = re.findall(r"\bunshare\(([^)]*)\)", body.group(0) if body else "")
    flags = [
        sorted(re.findall(r"CloneFlags::(\w+)", c)) for c in calls if "CloneFlags" in c
    ]
    if flags != [sorted(FLAGS)]:
        errors.append(
            f"{SANDBOX.relative_to(ROOT)}'s namespaces() gives unshare {flags}, not "
            f"[{sorted(FLAGS)}]: make the profile for what it needs"
        )

    printed = subprocess.run(
        [salsa, "seccomp-profile"], check=True, capture_output=True
    ).stdout
    if printed != PROFILE.read_bytes():
        errors.append(f"`{salsa} seccomp-profile` doesn't print {PROFILE.name}")

    section = GUIDE.read_text().split("\n### The full sandbox\n", 1)
    block = re.search(r"```json\n(.*?)```", section[-1], re.DOTALL)
    if len(section) != 2 or not block:
        errors.append("the guide has no rule under 'The full sandbox'")
    elif without_comment(json.loads(block.group(1))) != NAMESPACES:
        errors.append(f"the guide's rule isn't {json.dumps(NAMESPACES)}")

    for e in errors:
        print(f"container.seccomp: {e}")
    if errors:
        sys.exit(1)
    print(
        f"container.seccomp: ok (Docker's default from moby/profiles {version}, "
        f"{len(base)} rules, and unshare with {' | '.join(FLAGS)} alone)"
    )


if __name__ == "__main__":
    main()
