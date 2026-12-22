#!/usr/bin/env python3
"""The administrator's guide says the audit log holds only what the server audits.

    audit-words.py [GUIDE [AUDIT_RS]]   checks docs/guides/admin.md against the server's actions

The guide's paragraph on the Audit log lists what it holds (it once listed sign-ins, which the
server never audits). Each kind in that list names, in
brackets, the family or the action the page's **What** finds it by (`session`, `setup.completed`),
and each must be one of the server's: `Event::action` in crates/salsa-control/src/audit.rs. A kind
with no brackets is a claim nothing checks, and fails. The examples of **What** (an action, a
family) must be the server's too.

A sign-in isn't audited: a kind in
the list that names sign-ins fails whatever its brackets say, until the server has such an action.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GUIDE = ROOT / "docs/guides/admin.md"
AUDIT_RS = ROOT / "crates/salsa-control/src/audit.rs"

START = "The **Audit log** has"
NAME = re.compile(r"`([^`]+)`")
SIGN_IN = re.compile(r"\bsign[- ]?ins?\b|\blog[- ]?ins?\b", re.I)


def actions(audit_rs: str) -> set[str]:
    """The actions `Event::action` returns, such as `session.opened`."""
    start = audit_rs.find("pub fn action(&self)")
    if start < 0:
        return set()
    body = audit_rs[start:]
    end = body.find("\n    }\n")
    return set(re.findall(r'=> "([a-z_]+\.[a-z_]+)"', body[:end if end >= 0 else None]))


def known(name: str, acts: set[str]) -> bool:
    """`name` is an action of the server's, or a family of them."""
    return name in acts or any(a.split(".", 1)[0] == name for a in acts)


def paragraph(text: str) -> str | None:
    """The guide's paragraph on the Audit log, on one line."""
    start = text.find(START)
    if start < 0:
        return None
    end = text.find("\n\n", start)
    return " ".join(text[start:end if end >= 0 else None].split())


def kinds(para: str) -> list[str]:
    """The kinds the paragraph's first sentence lists, after its colon."""
    colon = para.find(":")
    stop = para.find(". ", colon)
    listed = para[colon + 1:stop if stop >= 0 else None].strip().rstrip(".")
    # Commas inside brackets separate names, not kinds.
    items, depth, item = [], 0, ""
    for ch in listed:
        depth += ch == "("
        depth -= ch == ")"
        if ch == "," and depth == 0:
            items.append(item)
            item = ""
        else:
            item += ch
    items.append(item)
    out = []
    for item in items:
        item = item.strip()
        item = re.sub(r"^and\s+", "", item)
        if item and item != "more":
            out.append(item)
    return out


def faults_in(text: str, acts: set[str]) -> list[str]:
    """What the guide's paragraph on the Audit log says that the server doesn't audit."""
    if not acts:
        return ["no actions found in Event::action (crates/salsa-control/src/audit.rs)"]
    para = paragraph(text)
    if para is None:
        return [f"no paragraph starting {START!r}: the check reads the audit log's list there"]
    listed = kinds(para)
    if not listed:
        return ["the Audit log's paragraph lists no kinds after its colon"]
    faults = []
    for kind in listed:
        m = re.search(r"\(([^()]*)\)$", kind)
        names = NAME.findall(m.group(1)) if m else []
        if m is None or not names:
            faults.append(f"{kind!r}: names no family or action in brackets, such as (`session`)")
            continue
        for name in names:
            if not known(name, acts):
                faults.append(f"{kind!r}: `{name}` is no action or family the server audits")
        if SIGN_IN.search(kind[:m.start()]) and not any(
                re.search(r"sign|login", a) for a in acts):
            faults.append(f"{kind!r}: a sign-in isn't audited")
    what = re.search(r"\*\*What\*\* \(([^()]*)\)", para)
    if what is None:
        faults.append("the paragraph doesn't say what **What** finds, with examples")
    else:
        for name in NAME.findall(what.group(1)):
            if not known(name, acts):
                faults.append(f"**What**'s example `{name}` is no action or family of the server's")
    return faults


def main(argv: list[str]) -> int:
    guide = Path(argv[0]) if argv else GUIDE
    audit_rs = Path(argv[1]) if len(argv) > 1 else AUDIT_RS
    faults = faults_in(guide.read_text(encoding="utf-8"),
                       actions(audit_rs.read_text(encoding="utf-8")))
    for fault in faults:
        print(f"{guide}: {fault}", file=sys.stderr)
    if faults:
        print(f"audit-words: {len(faults)} claim(s) the audit log doesn't hold", file=sys.stderr)
        return 1
    print(f"audit-words: each kind {guide.name} lists is one the server audits")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
