#!/usr/bin/env python3
"""Whether a commit that a record names is one a record may name.

    python3 -I tools/checks/recorded_commit.py [--repo DIR] [--in REV] SHA

A report or a record (docs/reports, a fixtures' manifest) names the commit it was measured at, and
its check holds that the commit is in the history: an ancestor of HEAD. The repository was
published with a new history, which starts at one commit of the tree as it then was. The commits
that the records made before then name aren't in it, and no check can look for them there.
checks/pre-publication-commits.txt lists them, each as its record writes it, with the record
after a `#`. Nothing is added to that list: a record made since names a commit of this history.

So SHA (7 to 40 hex digits) passes in one of two ways, and the answer is printed:

    history   SHA is an ancestor of HEAD (of REV, with --in), in DIR's repository (this one's)
    before    the list has SHA, to the letter: no prefix of a listed commit, and no longer form

Anything else exits 1 and says why on stderr. What a check reads of the tree at the commit (a
file as it was there) it can read only for `history`: for `before` there is no tree to read.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

LIST = "checks/pre-publication-commits.txt"


def listed(repo: Path) -> set[str]:
    """The commits of the list: each line's first word, the lines that are blank or a comment aside."""
    try:
        lines = (repo / LIST).read_text().splitlines()
    except OSError:
        return set()
    return {line.split()[0] for line in lines if line.strip() and not line.startswith("#")}


def where(repo: Path, sha: str, rev: str = "HEAD") -> str | None:
    """`history`, `before`, or None when SHA is neither."""
    if not re.fullmatch(r"[0-9a-f]{7,40}", sha):
        return None
    r = subprocess.run(["git", "-C", str(repo), "merge-base", "--is-ancestor", sha, rev],
                       capture_output=True, stdin=subprocess.DEVNULL)
    if r.returncode == 0:
        return "history"
    return "before" if sha in listed(repo) else None


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[2])
    p.add_argument("--in", dest="rev", default="HEAD")
    p.add_argument("sha")
    a = p.parse_args()
    found = where(a.repo, a.sha, a.rev)
    if found is None:
        print(f"recorded_commit: {a.sha} isn't an ancestor of {a.rev}, and {LIST} doesn't list it", file=sys.stderr)
        return 1
    print(found)
    return 0


if __name__ == "__main__":
    sys.exit(main())
