"""The justfile's recipes that pass their arguments on (`*args`) pass each one as the word it was:
`just e2e FILE -g 'a name with spaces'` and `-g 'a|b'` reach Playwright as one pattern each
(checks/harness/gate.sh's `justfile.args`).

- Every recipe with a `*args` or `+args` parameter is `[positional-arguments]` and never splices
  `{{ args }}` into a line, where bash would split it at its spaces and read a `|` as a pipe
  (`just --dump`'s recipes). A `*flags` parameter is the recipe's own flags, words with no space.
- `just e2e` and `just bundle-size` run against stand-ins for the machine's lock (GATE_TURN's command),
  npm, cargo and node (first on PATH), which write down the words they were given: those are the
  words typed, through tools/checks/turn, `_e2e`, tools/e2e-run (which adds its run's `--output` and `--reporter` after
  them) and npm. bundle-size builds the app into a directory of its own, not into
  the web/dist a running server serves, and that directory's web/packages is the checkout's (the
  packages' dist, which it builds in place and 52.bundle's script measures there).
- `just dev-ssh`, `dev-embed` and `dev-login` give `salsa serve` SALSA_DEV_SERVE_ARGS's words after
  their own (each serve line ends with them), and refuse a SALSA_DEV_TOML that isn't TOML, naming
  its path, before anything builds (no cargo, npm or node called). tools/harness/test_dev_config.py
  tests the merge itself.
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(os.environ.get("REPO_ROOT") or Path(__file__).resolve().parents[2])
WORDS = ["web/tests/e2e/app-shell-nav.spec.ts", "-g", "a name with spaces", "-g", "a|b", "--repeat-each=3"]

# Each stand-in appends {"argv", "BUNDLE_SIZE_ROOT", what its web/packages is} to $CALLS; the lock's runs
# what follows its `--`.
SHIM = """#!{python} -I
import json, os, sys
root = os.environ.get("BUNDLE_SIZE_ROOT")
with open(os.environ["CALLS"], "a") as f:
    f.write(json.dumps({{"tool": "{name}", "argv": sys.argv[1:], "root": root,
                        "packages": os.path.realpath(os.path.join(root, "web", "packages")) if root else None}}) + "\\n")
if "{name}" == "turn-hook":
    argv = sys.argv[1:]
    os.execvp(argv[argv.index("--") + 1], argv[argv.index("--") + 1:])
"""


def fail(message: str) -> None:
    print(f"FAIL: {message}", file=sys.stderr)
    sys.exit(1)


def lint() -> int:
    dump = json.loads(subprocess.run(["just", "--justfile", str(ROOT / "justfile"), "--dump", "--dump-format", "json"],
                                     check=True, capture_output=True, text=True).stdout)
    n = 0
    for name, recipe in sorted(dump["recipes"].items()):
        for param in recipe["parameters"]:
            if param["kind"] not in ("star", "plus") or param["name"] != "args":
                continue
            n += 1
            if "positional-arguments" not in recipe["attributes"]:
                fail(f"the recipe {name} takes *args but isn't [positional-arguments]: pass them on as \"$@\"")
            spliced = [line for line in recipe["body"] for part in line
                       if isinstance(part, list) and ["variable", "args"] in part]
            if spliced:
                fail(f"the recipe {name} splices {{{{ args }}}} into a line, which splits a pattern at its spaces: \"$@\" instead")
    if n == 0:
        fail("no recipe takes *args: this check reads the wrong justfile")
    return n


def serve_lines() -> None:
    dump = json.loads(subprocess.run(["just", "--justfile", str(ROOT / "justfile"), "--dump", "--dump-format", "json"],
                                     check=True, capture_output=True, text=True).stdout)
    for name in ("_dev-ssh", "dev-login"):
        lines = ["".join(part for part in line if isinstance(part, str)) for line in dump["recipes"][name]["body"]]
        # A command continued over lines (`\` at the end) is one line.
        commands = "\n".join(lines).replace("\\\n", " ").splitlines()
        serves = [line.strip() for line in commands if " serve --" in line and "--config" in line]
        if not serves or any('"${serve_args[@]}"' not in line for line in serves):
            fail(f"the recipe {name}'s salsa serve doesn't take SALSA_DEV_SERVE_ARGS's words: {serves}")


def refused(recipe: str, tmp: Path) -> None:
    bad = tmp / "not toml.toml"
    bad.write_text("[policy\nconfirm_ttl_s = 10\n")
    calls = tmp / f"calls-{recipe}"
    calls.unlink(missing_ok=True)
    env = {**os.environ, "PATH": f"{tmp / 'bin'}:{os.environ['PATH']}", "CALLS": str(calls),
           "SALSA_DEV_TOML": str(bad), "SALSA_DEV_SERVE_ARGS": ""}
    p = subprocess.run(["just", "--justfile", str(ROOT / "justfile"), "--working-directory", str(ROOT), recipe],
                       env=env, capture_output=True, text=True, timeout=60)
    if p.returncode == 0 or f"{bad} isn't TOML" not in p.stderr:
        fail(f"just {recipe} with SALSA_DEV_TOML={bad} (not TOML) exited {p.returncode} without naming it: {p.stderr[-1500:]}")
    if calls.exists():
        fail(f"just {recipe} built before it refused SALSA_DEV_TOML: {calls.read_text()}")


def run(recipe: list[str], tmp: Path) -> list[dict]:
    calls = tmp / f"calls-{recipe[0]}"
    bins = tmp / "bin"
    bins.mkdir(exist_ok=True)
    for name in ("turn-hook", "npm", "cargo", "node"):
        shim = bins / name
        shim.write_text(SHIM.format(python=sys.executable, name=name))
        shim.chmod(0o755)
    # SALSA_E2E_RUNS: tools/e2e-run's runs go in the scratch, not in the checkout's web/e2e-runs.
    # GATE_TURN names the stand-in, and no turn is held yet (this check may run under one).
    env = {**{k: v for k, v in os.environ.items() if k != "GATE_TURN_HELD"}, "PATH": f"{bins}:{os.environ['PATH']}",
           "CALLS": str(calls), "SALSA_E2E_RUNS": str(tmp / "e2e-runs"), "GATE_TURN": "turn-hook"}
    p = subprocess.run(["just", "--justfile", str(ROOT / "justfile"), "--working-directory", str(ROOT), *recipe],
                       env=env, capture_output=True, text=True, timeout=60)
    if p.returncode != 0:
        fail(f"just {' '.join(recipe)} exited {p.returncode}: {p.stderr[-1500:]}")
    return [json.loads(line) for line in calls.read_text().splitlines()]


def main() -> int:
    n = lint()
    with tempfile.TemporaryDirectory(dir=os.environ.get("GATE_TMP")) as t:
        tmp = Path(t)
        calls = run(["e2e", *WORDS], tmp)
        turn = [c for c in calls if c["tool"] == "turn-hook"]
        if len(turn) != 1 or turn[0]["argv"][-len(WORDS) - 1:] != ["_e2e", *WORDS]:
            fail(f"GATE_TURN's command wasn't given `_e2e` and the words as typed: {turn}")
        e2e = [c["argv"] for c in calls if c["tool"] == "npm" and "e2e" in c["argv"]]
        # The words as typed, then only tools/e2e-run's own two: the run's outputDir and its reporters.
        head = ["--prefix", "web", "run", "e2e", "--", *WORDS]
        if len(e2e) != 1 or e2e[0][:len(head)] != head:
            fail(f"npm run e2e wasn't given the words as typed: {e2e}")
        own = e2e[0][len(head):]
        if [a.split("=", 1)[0] for a in own] != ["--output", "--reporter"] or not own[0].startswith(f"--output={tmp}/e2e-runs/"):
            fail(f"npm run e2e was given more than the words typed and tools/e2e-run's run directory and reporter: {own}")

        calls = run(["bundle-size", "--json", "a b"], tmp)
        size = [c for c in calls if c["tool"] == "node" and c["argv"][:1] == ["web/scripts/bundle-size.mjs"]]
        if len(size) != 1 or size[0]["argv"] != ["web/scripts/bundle-size.mjs", "--json", "a b"]:
            fail(f"bundle-size.mjs wasn't given the words as typed: {size}")
        own = size[0]["root"]
        if not own or Path(own).resolve() == ROOT.resolve():
            fail(f"bundle-size measured the checkout's own web/dist (BUNDLE_SIZE_ROOT={own!r}), which a running server serves")
        vite = [c["argv"] for c in calls if c["tool"] == "node" and c["argv"][:1] and os.path.basename(c["argv"][0]) in ("vite", "vite.js")]
        if len(vite) != 1 or vite[0][vite[0].index("--outDir") + 1] != f"{own}/web/dist/app":
            fail(f"bundle-size didn't build the app into its own directory ({own}/web/dist/app): {vite}")
        if size[0]["packages"] != str((ROOT / "web" / "packages").resolve()):
            fail(f"bundle-size's directory has no web/packages that is the checkout's, where 52.bundle's sizes are read: {size[0]['packages']}")
        # web/package.json's `build` (npm run build, with no -w: the packages' own are theirs) rewrites web/dist.
        if any(any(s in " ".join(c["argv"]) for s in ("build-dist", "sync-dir")) or (c["tool"] == "npm" and c["argv"][-2:] == ["run", "build"] and "-w" not in c["argv"])
               for c in calls):
            fail(f"bundle-size ran a step that rewrites web/dist: {calls}")
        serve_lines()
        for recipe in ("dev-ssh", "dev-embed", "dev-login"):
            refused(recipe, tmp)
    print(f"justfile.args: {n} recipes pass *args on as words; e2e's and bundle-size's reach their tools as typed, "
          f"and bundle-size builds into a directory of its own; dev-ssh, dev-embed and dev-login pass "
          f"SALSA_DEV_SERVE_ARGS on and refuse a SALSA_DEV_TOML that isn't TOML before they build")
    return 0


if __name__ == "__main__":
    sys.exit(main())
