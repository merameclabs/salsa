#!/usr/bin/env python3
"""check m3.report: docs/reports/m3.md against its evidence. Run with `python3 -I`.

- It starts with `# M3 milestone report` and `**Measured at:** \\`SHA\\``, the S8 record's
  `measured_at`.
- Its sections, in order: Summary, M3's scope, S8: the agent host matrix (with `### Evidence` and
  `### Decision`, which has a `**Chosen:**` line), S9: the V encoder, Targets, Known issues, How
  this report was made.
- M3's scope has the plan's eight M3 items in order.
- S8's Evidence table, and docs/homelab.md's Tested hosts table, are `s8.py table`'s output for
  docs/reports/s8.json, verbatim.
- Targets' image tokens per step is the record's `tokens.claude_median_per_turn`, and it has
  a T9 row.
- Known issues names each host whose status in the record is `fail`.
"""

import json
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))
import s8  # noqa: E402

SECTIONS = ["Summary", "M3's scope", "S8: the agent host matrix", "S9: the V encoder", "Targets", "Known issues",
            "How this report was made"]
SCOPE = [
    "`observe`/`act` and the agent profile",
    "V `watch` rungs and the GPU broker, plus stills",
    "Watchers and monitoring",
    "The lite viewer",
    "The input lease and `request_human`",
    "Ephemeral targets and RFB over WebSocket",
    "VNC agent mode",
    "The agent host matrix",
]


Fail, want, say = s8.Fail, s8.want, s8.say


def sections(text):
    """{title: body} of the `## ` sections, in order."""
    parts = re.split(r"^## (.+)$", text, flags=re.M)
    return [(parts[i].strip(), parts[i + 1]) for i in range(1, len(parts), 2)]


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
    report = (REPO / "docs/reports/m3.md").read_text()
    record_path = REPO / "docs/reports/s8.json"
    record = json.loads(record_path.read_text())
    homelab = (REPO / "docs/homelab.md").read_text()

    lines = report.splitlines()
    want(lines[0] == "# M3 milestone report", f"the first line: {lines[0]!r}")
    m = re.search(r"^\*\*Measured at:\*\* `([0-9a-f]{40})`$", report, flags=re.M)
    want(m and m.group(1) == record["measured_at"],
         f"Measured at {m.group(1) if m else None}, the record's measured_at {record['measured_at']}")
    say(f"the title, and Measured at {record['measured_at'][:12]} as the S8 record says")

    secs = sections(report)
    want([t for t, _ in secs] == SECTIONS, f"sections {[t for t, _ in secs]}, want {SECTIONS}")
    body = dict(secs)
    s8_body = body["S8: the agent host matrix"]
    subs = re.findall(r"^### (.+)$", s8_body, flags=re.M)
    want(subs == ["Evidence", "Decision"], f"S8's subsections {subs}")
    decision = s8_body.split("### Decision", 1)[1]
    want(re.search(r"^\*\*Chosen:\*\* \S", decision, flags=re.M), "S8's Decision has no **Chosen:** line")
    say("the sections in order; S8 has Evidence and Decision, with a Chosen line")

    scope = tables(body["M3's scope"])
    want(scope, "M3's scope has no table")
    rows = scope[0]
    want(rows[0] == "| The plan's M3 item | State |", f"the scope table's header: {rows[0]}")
    rows = rows[2:]
    want(len(rows) == len(SCOPE), f"{len(rows)} scope rows, want {len(SCOPE)}")
    for row, item in zip(rows, SCOPE):
        cells = [c.strip() for c in row.strip("|").split("|")]
        want(cells[0] == item, f"scope row {cells[0]!r}, want {item!r}")
    say("M3's scope: the eight items, in order")

    table = s8.table_lines(json.loads(record_path.read_text()))
    ev = s8_body.split("### Evidence", 1)[1].split("### Decision", 1)[0]
    want(tables(ev) and tables(ev)[0] == table, "S8's Evidence table isn't `s8.py table`'s output for the record")
    tested = homelab.split("## Agent hosts", 1)
    want(len(tested) == 2, "docs/homelab.md has no ## Agent hosts")
    section = re.split(r"^## ", tested[1], maxsplit=1, flags=re.M)[0]
    want(any(t == table for t in tables(section)),
         "docs/homelab.md's Agent hosts has no Tested hosts table that is `s8.py table`'s output")
    say("S8's Evidence table and homelab's Tested hosts are the record's table, verbatim")

    tokens = record["tokens"]["claude_median_per_turn"]
    row = next((r for t in tables(body["Targets"]) for r in t if r.startswith("| Image tokens per step")), None)
    want(row, "Targets has no Image tokens per step row")
    measured = row.strip("|").split("|")[2]
    want(re.search(rf"(^|\D){tokens:,}(\D|$)", measured) or re.search(rf"(^|\D){tokens}(\D|$)", measured),
         f"Targets' image tokens per step {measured.strip()!r}, the record's {tokens}")
    want(any(r.startswith("| T9") for t in tables(body["Targets"]) for r in t), "Targets has no T9 row")
    say(f"Targets: image tokens per step is the record's {tokens:,}; T9 has its row")

    for h in record["hosts"]:
        if h["status"] == "fail":
            want(h["name"] in body["Known issues"], f"Known issues doesn't name {h['name']}")
    say("Known issues names every failing host")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)
