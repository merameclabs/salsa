#!/usr/bin/env python3
"""Builds the SDK's wheel into OUT, as a release does (`just packages`).

    python3 -I sdk/python/wheel.py OUT

The wheel has the release's version (`$SALSA_VERSION`, as `salsa version` has it), so that pip sees
another release's wheel as another version, and installs it. 0.2.0-dev.25 is 0.2.0.dev25 in a wheel
(PEP 440). Without `$SALSA_VERSION` it has the tree's, which no release changes. The tree isn't
written: the version is put in a copy.
"""

import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
# Each file that says the version, and how.
SAYS = {
    "pyproject.toml": r'(?m)^version = "([^"]+)"$',
    "src/salsa_sdk/__init__.py": r'(?m)^__version__ = "([^"]+)"$',
}


def wheel_version(release: str) -> str:
    found = re.fullmatch(r"(\d+\.\d+\.\d+)(?:-dev\.(\d+))?", release)
    if not found:
        sys.exit(f"wheel.py: SALSA_VERSION {release!r} isn't a release's (0.2.0 or 0.2.0-dev.25)")
    base, dev = found.groups()
    return base if dev is None else f"{base}.dev{dev}"


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit("usage: python3 -I sdk/python/wheel.py OUT")
    out = Path(sys.argv[1]).resolve()
    release = os.environ.get("SALSA_VERSION", "")
    with tempfile.TemporaryDirectory() as tmp:
        copy = Path(tmp) / "python"
        shutil.copytree(HERE, copy, ignore=shutil.ignore_patterns("__pycache__", ".*", "tests"))
        for name, pattern in SAYS.items() if release else ():
            file = copy / name
            text = file.read_text()
            said = re.search(pattern, text)
            if said is None:
                sys.exit(f"wheel.py: {name} doesn't say its version")
            start, end = said.span(1)
            file.write_text(text[:start] + wheel_version(release) + text[end:])
        pip = [sys.executable, "-m", "pip", "wheel", "--no-deps", "--no-build-isolation"]
        built = subprocess.run([*pip, "--no-index", "-q", "-w", str(out), str(copy)])
        sys.exit(built.returncode)


if __name__ == "__main__":
    main()
