#!/usr/bin/env python3
"""check m3.report: docs/agent-reference.md's agent hosts against the S8 record. Run with `python3 -I`.

- docs/agent-reference.md's Tested hosts table, under `## Agent hosts`, is `s8.py table`'s output for
  docs/reports/s8.json, verbatim.
"""

import json
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
import s8  # noqa: E402

Fail, want, say = s8.Fail, s8.want, s8.say


def tables(body):
    """Each Markdown table in body, as its lines."""
    out, cur = [], []
    for line in body.splitlines():
        if line.startswith("|"):
            cur.append(line)
        elif cur:
            out.append(cur)
            cur = []
    if cur:
        out.append(cur)
    return out


def main():
    record_path = REPO / "docs/reports/s8.json"
    homelab = (REPO / "docs/agent-reference.md").read_text()

    table = s8.table_lines(json.loads(record_path.read_text()))
    tested = homelab.split("## Agent hosts", 1)
    want(len(tested) == 2, "docs/agent-reference.md has no ## Agent hosts")
    section = re.split(r"^## ", tested[1], maxsplit=1, flags=re.M)[0]
    want(any(t == table for t in tables(section)),
         "docs/agent-reference.md's Agent hosts has no Tested hosts table that is `s8.py table`'s output")
    say("agent-reference.md's Tested hosts is the record's table, verbatim")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)
