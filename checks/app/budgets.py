#!/usr/bin/env python3
"""The size budgets run before a merge (checks/README.md, "Which checks a change runs").

`53.bundle` (the app's JavaScript and CSS) and `52.bundle` (the packages', and the WebAssembly of
the page, the app's since the old page was removed) were measures, which run on main alone, so the
app's JavaScript passed its limit without any change being told. This holds what fixed that: each
is a check that a change runs before it merges, in an area of every path below (what the bundle is
built from, and how), and what times something is still main's alone.

`53.bundle.room` (web/scripts/bundle-room.mjs) runs with `53.bundle`, for the same paths: it tells
the change that leaves one of the app's budgets under 2% of room, which `53.bundle` passes. In
gate 53 it has to stay before the first measure: a check after one is main's alone.

`53.bundle.once` (gate 53's checks/bundle-once.sh) runs with them too: it fails the change that
puts a module of over 0.5 kB in two of the app's chunks, which is room a budget pays for twice.
"""

import importlib.util
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("discover", ROOT / "tools/checks/discover.py")
discover = importlib.util.module_from_spec(spec)
spec.loader.exec_module(discover)

# What the app's bundles are built from, and how.
APP = [
    "web/app/src/main.tsx", "web/app/index.html", "web/vite.app.config.ts",
    "web/packages/elements/src/index.ts", "web/packages/api/src/api.ts",
    "web/packages/client/src/index.ts", "web/scripts/build-package.mjs", "web/scripts/ghostty-wasm.ts",
    "web/scripts/schema-descriptions.ts", "web/scripts/catalogue-tree.ts", "web/scripts/catalogue-split.ts",
    "web/scripts/api-methods.ts",
    "web/scripts/shadow-css.ts", "web/scripts/preload-helper.ts", "web/scripts/preact-h.ts",
    "web/scripts/export-names.ts", "web/scripts/const-tables.ts", "web/scripts/short-props.ts",
    "web/app/src/short-props.ts",
]
BUDGETS = {
    "53.bundle": APP,
    "53.bundle.room": [*APP, "web/scripts/bundle-room.mjs", "web/scripts/bundle-size.mjs"],
    "53.bundle.once": [*APP, "web/scripts/bundle-size.mjs"],
    "52.bundle": [
        "web/packages/client/src/index.ts", "web/packages/client/src/terminal-session.ts",
        "web/packages/client/src/display/worker.ts", "web/packages/client/src/net/worker.ts",
        "web/packages/elements/src/index.ts", "web/scripts/build-package.mjs", "web/scripts/ghostty-wasm.ts",
        "web/scripts/const-tables.ts",
        # web/vite.config.ts built the old page, which was removed: the page's
        # WebAssembly is now the client's dist, which the app's build copies unchanged.
    ],
}
TIMED = ["52.embed", "53.app"]  # measures of time: alone, on main


def main() -> int:
    checks = {c["name"]: c for c in discover.discover()["checks"]}
    areas = discover.feature_areas()
    problems = []
    for name, paths in BUDGETS.items():
        check = checks.get(name)
        if check is None:
            problems.append(f"{name} isn't a check any more")
            continue
        if check.get("when", "merge") != "merge":
            problems.append(f"{name} runs on main alone (when = {check['when']!r}): a change isn't told before it merges")
        for path in paths:
            if not (ROOT / path).is_file():
                problems.append(f"{path} is gone: name what {name}'s bundle is built from now")
            elif not set(discover.areas_of(path, areas)).intersection(check["areas"]):
                problems.append(f"a change to {path} doesn't run {name}: its areas are {discover.areas_of(path, areas)}, "
                                f"the check's {check['areas']}")
    for name in TIMED:
        if checks.get(name, {}).get("when") != "main":
            problems.append(f"{name} times something, and doesn't run on main alone any more")
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if not problems:
        print(f"ok: {', '.join(BUDGETS)} run before a merge")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
