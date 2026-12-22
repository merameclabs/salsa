#!/usr/bin/env python3
"""The scale-out's design and the plan that cites it say the same.

    several-nodes.py [ROOT]     checks the two documents against each other; exits 1 with each fault

`docs/design/reliability-and-scale.md`:
- It opens with "Several nodes", and its §1 to §6 keep their numbers: code and the other designs
  cite them by number.
- "Several nodes" has its ten points. Each of the first nine says what builds it, in a bullet
  that opens in italics (`- *Built by:* …`).
- §2 is in the new terms, and §3 and §5 say that they are superseded and where each purpose went.

`docs/PLAN.md`: its deployment shapes, its Scale and the first line of Phase 2 cite "Several
nodes", and the glossary has `node`, `relay` and `store`.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

DESIGN = "docs/design/reliability-and-scale.md"
PLAN = "docs/PLAN.md"
SECTION = "Several nodes"
POINTS = 10


def sections(text: str) -> list[tuple[str, str]]:
    """The document's `## ` sections, each its heading and its body."""
    parts = re.split(r"^## (.+)$", text, flags=re.M)
    return [(parts[i].strip(), parts[i + 1]) for i in range(1, len(parts), 2)]


def points(body: str) -> dict[int, str]:
    """A section's numbered points (`1. **…`), each with the indented lines under it."""
    out: dict[int, list[str]] = {}
    n = None
    for line in body.splitlines():
        m = re.match(r"(\d+)\. \*\*", line)
        if m:
            n = int(m.group(1))
            out[n] = []
        elif n is not None and line.strip() and not line[0].isspace():
            n = None
        if n is not None:
            out[n].append(line)
    return {n: "\n".join(lines) for n, lines in out.items()}


def builders(point: str) -> str:
    """What a point's first bullet that opens in italics (`- *Built by:* …`) says after its lead."""
    m = re.search(r"^\s+- \*[^*\n]+\*(.*)", point, flags=re.M | re.S)
    return m.group(1).strip() if m else ""


def design_faults(text: str) -> list[str]:
    out = []
    secs = sections(text)
    heads = [h for h, _ in secs]
    if not heads or heads[0] != SECTION:
        return [f'{DESIGN}: its first section isn\'t "{SECTION}"']
    numbers = [h.split(".")[0] for h in heads[1:]]
    if numbers != [str(n) for n in range(1, 7)]:
        out.append(f"{DESIGN}: after \"{SECTION}\" its sections aren't §1 to §6 (they are cited by number): {heads[1:]}")
    by_number = {h.split(".")[0]: body for h, body in secs[1:]}

    pts = points(secs[0][1])
    if sorted(pts) != list(range(1, POINTS + 1)):
        out.append(f'{DESIGN}: "{SECTION}" doesn\'t have points 1 to {POINTS}: {sorted(pts)}')
    for n in sorted(pts):
        if n < POINTS and not builders(pts[n]):
            out.append(f"{DESIGN}: point {n} doesn't say what builds it (a bullet `- *Built by:* …`)")

    if "the store and a node's link to it" not in " ".join(by_number.get("2", "").split()):
        out.append(f'{DESIGN}: §2 doesn\'t say that "control" is the store and a node\'s link to it')
    for n in ("3", "5"):
        body = " ".join(by_number.get(n, "").split())
        if f'superseded by "{SECTION.lower()}"' not in body.lower():
            out.append(f'{DESIGN}: §{n} doesn\'t say it is superseded by "{SECTION}"')
        if "| Where its purpose went |" not in body:
            out.append(f"{DESIGN}: §{n} has no table of where each purpose went")
    return out


def plan_faults(text: str) -> list[str]:
    out = []
    for lead in ("**Deployment shapes**", "**Scale**"):
        line = next((ln for ln in text.splitlines() if ln.startswith(lead)), None)
        if line is None or f'"{SECTION}"' not in line:
            out.append(f'{PLAN}: {lead} doesn\'t cite "{SECTION}"')
    m = re.search(r"^### Phase 2.*?\n  - (.*?)\n  - ", text, flags=re.M | re.S)
    if not m or f'"{SECTION}"' not in m.group(1):
        out.append(f'{PLAN}: the first line of Phase 2 doesn\'t cite "{SECTION}"')
    glossary = text.partition("\n## 12. Glossary")[2]
    for term in ("node", "relay", "store"):
        if f"\n| **{term}** |" not in glossary:
            out.append(f"{PLAN}: the glossary has no **{term}**")
    return out


def faults(root: Path) -> list[str]:
    return design_faults((root / DESIGN).read_text()) + plan_faults((root / PLAN).read_text())


def main() -> int:
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[2]
    found = faults(root)
    for f in found:
        print(f)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
