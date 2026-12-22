#!/usr/bin/env python3
"""One build of each crate, whatever packages a cargo command names.

Cargo picks a dependency's features by the packages a command names. Without this crate that gave
one checkout five builds of nearly every crate: `cargo test -p salsa-edge` built tokio with 18
features, `-p salsa-adapter` with 17, `-p salsa-control` with 16, a dev recipe's build with 18
others, and the checks' `--workspace` with 19, each with everything above tokio built again (a
checkout's target/ reached 69 GB in five hours, and one crate's tests followed by `just gate`
compiled the workspace twice). crates/salsa-workspace-hack names each such
dependency with the union of its features, and every crate depends on it (.config/hakari.toml
says which don't, and why). This holds it:

1. The crate is what `cargo hakari generate` writes now, and each crate's dependency on it is as
   `cargo hakari manage-deps` writes it. A change to a manifest or to Cargo.lock that moves
   either is told here: run both, and commit what they change.
2. Everything outside the workspace that `cargo test -p MEMBER` builds, for each member, and that
   the dev recipes' `cargo build` builds, the checks' `cargo test --workspace` builds the same way:
   the same features, and the same profile. (Features alone weren't enough: a crate that only
   procedural macros use got another profile in a build where nothing used it at run time, and
   every macro was built twice. Cargo.toml's `[profile.dev.build-override]` says how that ended.)
   Salsa's own crates aren't held to it: salsa-control's `test-support` is for tests, and stays
   out of what ships.
3. The crate holds no code.

What the union costs a release: tokio's `test-util`, and nothing else (the functions that pause
its clock, which nothing calls outside tests, and one atomic load where it reads the time).
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(os.environ.get("REPO_ROOT") or Path(__file__).resolve().parents[2])
RECIPES = ["salsa", "salsa-dev"]  # the dev recipes' packages (justfile), less the Windows client


def cargo(*args: str, **env: str) -> subprocess.CompletedProcess:
    return subprocess.run(["cargo", *args], cwd=ROOT, capture_output=True, text=True, env={**os.environ, **env})


def units(command: str, packages: list[str], members: set[str]) -> dict[tuple, set[str]]:
    """What `cargo COMMAND` builds for `packages` (none: every member) of the crates outside the
    workspace: each unit (the crate, which of its targets, how, and for which machine), with the
    features and the profile it is built with there. It is cargo's own answer (`--unit-graph`, which
    a stable cargo gives only with RUSTC_BOOTSTRAP), so it has what `cargo tree` can't say: a
    crate built once for a procedural macro and once for the program, and each one's profile."""
    select = [a for p in packages for a in ("-p", p)] or ["--workspace"]
    proc = cargo(*command.split(), "--locked", "--offline", *select, "--unit-graph", "-Z", "unstable-options",
                 RUSTC_BOOTSTRAP="1")
    if proc.returncode:
        sys.exit(f"FAIL: cargo {command} {' '.join(select)} --unit-graph failed: {proc.stderr.strip()[-400:]}")
    out: dict[tuple, set[str]] = {}
    for unit in json.loads(proc.stdout)["units"]:
        crate = unit["pkg_id"].rsplit("/", 1)[-1]  # `crates.io-index#tokio@1.54.1`, `salsa-edge#0.2.0`
        name = crate.split("#")[-1].split("@")[0] if "@" in crate else crate.split("#")[0]
        if name in members:
            continue
        key = (crate, unit["target"]["kind"][0], unit["mode"], unit.get("platform") or "")
        # Not the profile's name: `cargo test` calls `test` what `cargo build` calls `dev`, and with
        # the same settings they are one build.
        profile = {k: v for k, v in unit["profile"].items() if k != "name"}
        out.setdefault(key, set()).add(json.dumps({"features": sorted(unit["features"]), "profile": profile}, sort_keys=True))
    return out


def main() -> int:
    problems = []
    for what, args in (("crates/salsa-workspace-hack isn't what `cargo hakari generate` writes", ["generate", "--diff"]),
                       ("a crate's dependency on salsa-workspace-hack isn't as `cargo hakari manage-deps` writes it",
                        ["manage-deps", "--dry-run"])):
        proc = cargo("hakari", *args)
        if proc.returncode:
            problems.append(f"{what}: run `cargo hakari generate` and `cargo hakari manage-deps`, and commit what they "
                            f"change.\n{(proc.stdout + proc.stderr).strip()[-1500:]}")
    # It holds no code: what depends on it gets its dependencies built one way, and can use none of
    # them through it. The rules on what a crate may depend on (11.deps.webauthn's on rsa) lean on that.
    code = [line for line in (ROOT / "crates/salsa-workspace-hack/src/lib.rs").read_text().splitlines()
            if line.strip() and not line.strip().startswith("//")]
    if code:
        problems.append(f"crates/salsa-workspace-hack/src/lib.rs has code ({code[0].strip()!r}): it is a list of "
                        "dependencies and nothing else")
    meta = json.loads(cargo("metadata", "--format-version", "1", "--no-deps", "--locked", "--offline").stdout)
    hakari = tomllib.loads((ROOT / ".config/hakari.toml").read_text())
    # Not held to it: what must not depend on the workspace-hack crate (.config/hakari.toml says why for each).
    apart = {hakari["hakari-package"], *hakari.get("final-excludes", {}).get("workspace-members", [])}
    if hakari.get("traversal-excludes", {}).get("workspace-members"):
        problems.append(".config/hakari.toml leaves a member out of the count (`traversal-excludes`): it still takes part in "
                        "every `--workspace` build, so that build would differ from each `-p` build. Use `final-excludes`")
    everyone = {p["name"] for p in meta["packages"]}
    members = sorted(everyone - apart)
    tests, build = "test --no-run", "build"
    shapes = [(tests, [m]) for m in members] + [(build, RECIPES)]
    with ThreadPoolExecutor(max_workers=4) as pool:
        whole, *rest = pool.map(lambda shape: units(*shape, everyone), [(tests, []), *shapes])
    for (command, packages), mine in zip(shapes, rest):
        other = sorted({key[0] for key, built in mine.items() if not built <= whole.get(key, set())})
        if other:
            problems.append(f"`cargo {command} -p {' -p '.join(packages)}` builds {len(other)} crate(s) another way than the "
                            f"checks' `cargo {tests} --workspace` does (other features, or another profile), so each "
                            f"is built twice, and everything above it: {', '.join(other[:10])}{' …' if len(other) > 10 else ''}. "
                            "For features, `cargo hakari generate` unifies them. For a profile, see Cargo.toml's "
                            "`[profile.dev.build-override]`.")
    for line in problems:
        print(f"FAIL: {line}", file=sys.stderr)
    if not problems:
        print(f"ok: {len(whole)} units of crates outside the workspace, built one way in {len(shapes)} commands")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
