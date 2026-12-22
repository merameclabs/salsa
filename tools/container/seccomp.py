#!/usr/bin/env python3
"""The container's seccomp profile (docs/guides/operator.md, "The full sandbox"): Docker's default,
and `unshare` for the sandbox's user and network namespaces.

    python3 -I tools/container/seccomp.py [--version TAG]

Fetches Docker's default profile from moby/profiles at TAG (default: DOCKER_PROFILE, the one the
Docker Engine below builds in) into tools/container/seccomp-docker-default.json, and writes
tools/container/seccomp.json, which `salsa seccomp-profile` prints: that profile with ADDED as
its last rule, and nothing else changed. checks/container/seccomp.py holds the two files to it.

To make it again against a newer Docker: find the moby/profiles/seccomp version in that Docker's
vendor/modules.txt (https://github.com/moby/moby/blob/docker-vVERSION/vendor/modules.txt), run
this with --version seccomp/vX.Y.Z, change DOCKER_PROFILE and DOCKER_ENGINE to match, and rebuild.

Docker's default allows `unshare` only to a container given CAP_SYS_ADMIN, which Salsa's isn't.
Salsa's keys process, adapters, `salsa frame` and `salsa encode` each call
`unshare(CLONE_NEWUSER | CLONE_NEWNET)` once, before their own seccomp filter, which then kills
`unshare` (crates/salsa-sandbox). ADDED allows exactly that call: those two flags, no other, so
no mount, PID, IPC, UTS or cgroup namespace, and no `clone` or `setns` either.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent
DEFAULT = HERE / "seccomp-docker-default.json"
PROFILE = HERE / "seccomp.json"

# What tools/container/seccomp-docker-default.json is: moby/profiles' seccomp module at this
# tag, which Docker Engine DOCKER_ENGINE vendors and builds in as its default.
DOCKER_PROFILE = "seccomp/v0.3.0"
DOCKER_ENGINE = "29.10.2"
URL = "https://raw.githubusercontent.com/moby/profiles/{tag}/seccomp/default.json"

CLONE_NEWUSER = 0x10000000
CLONE_NEWNET = 0x40000000

ADDED = {
    "names": ["unshare"],
    "action": "SCMP_ACT_ALLOW",
    "args": [
        {"index": 0, "value": CLONE_NEWUSER | CLONE_NEWNET, "op": "SCMP_CMP_EQ"},
    ],
    "comment": "Salsa: its sandbox's own user and network namespaces, and no other",
}


def profile(default: dict) -> dict:
    """Docker's default with ADDED as its last rule."""
    out = dict(default)
    out["syscalls"] = [*default["syscalls"], ADDED]
    return out


def dump(data: dict) -> str:
    """As moby writes default.json: tabs, and a newline at the end."""
    return json.dumps(data, indent="\t") + "\n"


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument(
        "--version", default=DOCKER_PROFILE, help="the moby/profiles tag to fetch"
    )
    a = p.parse_args()
    url = URL.format(tag=a.version)
    with urllib.request.urlopen(url, timeout=30) as r:
        raw = r.read()
    default = json.loads(raw)
    DEFAULT.write_bytes(raw)
    PROFILE.write_text(dump(profile(default)))
    print(f"seccomp: {DEFAULT.name} from {url}; {PROFILE.name} with unshare added")


if __name__ == "__main__":
    main()
