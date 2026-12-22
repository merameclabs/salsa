#!/usr/bin/env python3
"""The M1 report check (51.m1.report).

    python3 -I report.py check [--repo DIR]

`check` reads docs/reports/m1.md and m1.json, and what it compares with the tree (the fuzz corpus
counts and the regression files) at the commit that last changed m1.md (the working tree when
m1.md has uncommitted changes), so later changes don't break it.

The repository was published with a new history, which starts at one commit of the tree as it then
was: the commit that last changed the report's numbers before that isn't in it. m1-tree.json,
beside this file, has what the check reads of that commit's tree, taken from it then: the names of
the fuzz corpus and regression files. It stands for the commit for as long as m1.md is the file it
was written for (`report_sha256`). An m1.md that is edited is compared with the tree again, as
above. The reports themselves (m1.md, m1.json, m2-density.json) are read where they are. A commit
the report names is in the history, or is one of those from before it
(tools/checks/recorded_commit.py).
"""

import argparse
import hashlib
import json
import pathlib
import re
import subprocess
import sys
from typing import NoReturn

# The Targets table's rows, by their first cell, and the metrics each one's Measured cell cites.
ROWS = {
    "T3 model": ["02/echo_p50", "02/echo_p95", "01/echo_p50", "28/wt_echo_p50"],
    "T3 on screen": ["04/echo_onscreen_p95"],
    "T3 predicted": ["04/predicted_echo_p95", "04/predicted_echo_frames"],
    "T4 SSH": ["01/open_p50", "12/ticket_connect_p50", "51/ssh_first_paint_p50", "51/ssh_first_paint_p95"],
    "T4 RDP, Kerberos NLA": ["40/krb_first_frame_p50", "51/krb_first_present_p50", "51/krb_first_present_p95"],
    "T4 agent": ["30/desk_open_vnc_p50", "30/desk_open_vnc_p95", "30/desk_open_rdp_p50"],
    "T5 sessions": ["23/terminal_pss_p50", "23/terminal_pss_p99", "23/agent_pss_p50", "23/vcpu_per_gbps",
                    "23/density_sessions"],
    "T10 kill": ["22/kill_p50", "22/kill_p99"],
    "T10 edge restart": [],
    "T10 outage": [],
    "Recording RPO": ["16/durable_p95", "17/anchor_delay_p95"],
}

# Every metric the report cites, in the order of its rows: (gate, name).
METRICS = [tuple(key.split("/")) for keys in ROWS.values() for key in keys]

HEADINGS = [
    "# M1 milestone report", "## Summary", "## Targets", "## Fuzzing", "### Findings", "## Kill -9",
    "## Under systemd", "## Known issues",
]
TARGETS = ["swp", "vt", "rfb", "gfx"]
MIN_CORPUS = {"swp": 50, "vt": 5, "rfb": 5, "gfx": 5}
KILLS = ["the supervisor", "the keys process", "the edge", "the dialer", "an adapter", "salsa frame",
         "salsa encode", "the GPU broker"]


def fail(msg) -> NoReturn:
    sys.exit(f"FAIL: {msg}")


def git(repo, *args, check=True):
    r = subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True)
    if check and r.returncode != 0:
        fail(f"git {' '.join(args)}: {r.stderr.strip()}")
    return r


# --- check -----------------------------------------------------------------------------------------


SNAPSHOT = pathlib.Path(__file__).with_name("m1-tree.json")


def recorded_commit(repo, sha, rev="HEAD"):
    """Whether SHA is an ancestor of REV, or a commit of the history before the repository was
    published, which checks/pre-publication-commits.txt lists."""
    helper = pathlib.Path(__file__).resolve().parents[2] / "tools/checks/recorded_commit.py"
    return subprocess.run([sys.executable, "-I", str(helper), "--repo", str(repo), "--in", rev, sha],
                          capture_output=True).returncode == 0


class Tree:
    """The tree at the commit that last changed m1.md, or the working tree. For the m1.md that
    m1-tree.json was written for, the commit is one from before the repository was published, and
    m1-tree.json has what is read of its tree (`snapshot`)."""

    def __init__(self, repo):
        self.repo = repo
        snapshot = json.loads(SNAPSHOT.read_text())
        report = hashlib.sha256((repo / "docs/reports/m1.md").read_bytes()).hexdigest()
        self.snapshot = snapshot if report == snapshot["report_sha256"] else None
        dirty = git(repo, "status", "--porcelain", "--", "docs/reports/m1.md").stdout.strip()
        last = git(repo, "log", "-1", "--format=%H", "--", "docs/reports/m1.md").stdout.strip()
        self.commit = None if self.snapshot or dirty or not last else last

    def read(self, path):
        if self.commit is None:
            return (self.repo / path).read_text()
        return git(self.repo, "show", f"{self.commit}:{path}").stdout

    def files(self, path):
        if self.snapshot:
            return sorted(self.snapshot["lists"].get(path, []))
        if self.commit is None:
            d = self.repo / path
            return sorted(p.name for p in d.iterdir() if p.is_file()) if d.is_dir() else []
        out = git(self.repo, "ls-tree", "--name-only", f"{self.commit}:{path}", check=False).stdout
        return sorted(n for n in out.splitlines() if n)


def section(text, heading):
    start = text.index(heading + "\n")
    m = re.compile(r"^#{1,3} ", re.M).search(text, start + len(heading) + 1)
    return text[start + len(heading) + 1 : m.start() if m else len(text)]


def table(text, header):
    """The rows of the first table in `text` whose header row starts with `header`, as lists of cells."""
    lines = text.splitlines()
    for i, line in enumerate(lines):
        if line.startswith(header):
            rows = []
            for row in lines[i + 2 :]:
                if not row.startswith("|"):
                    break
                rows.append([c.strip() for c in row.strip().strip("|").split(" | ")])
            return rows
    fail(f"no table with the header {header!r}")


def within(m):
    v, t = m["value"], m["threshold"]
    return {"le": v <= t, "ge": v >= t, "lt": v < t, "gt": v > t}.get(m["op"], False)


def check(repo):
    tree = Tree(repo)
    md = tree.read("docs/reports/m1.md")
    report = json.loads(tree.read("docs/reports/m1.json"))
    problems = []

    # The headings, in order.
    at = -1
    for h in HEADINGS:
        m = re.search(rf"^{re.escape(h)}$", md, re.M)
        if m is None or m.start() < at:
            fail(f"m1.md has no heading {h!r} in its place")
        at = m.start()

    # Measured at.
    sha = report.get("measured_at", "")
    m = re.search(r"^\*\*Measured at:\*\* `([0-9a-f]{40})`$", md, re.M)
    if m is None or m.group(1) != sha:
        problems.append(f"**Measured at:** isn't m1.json's measured_at {sha}")
    elif not recorded_commit(repo, sha):
        problems.append(f"measured_at {sha} isn't an ancestor of HEAD")

    # The metrics: the list, each within its limit.
    metrics = report.get("metrics", [])
    if [(x["phase"], x["name"]) for x in metrics] != METRICS:
        problems.append("m1.json's metrics aren't this check's list, in its order")
    for x in metrics:
        if not within(x):
            problems.append(f"{x['phase']}/{x['name']} {x['value']} isn't within {x['op']} {x['threshold']}")

    # Targets.
    targets = section(md, "## Targets")
    rows = {r[0]: r for r in table(targets, "| Target |")}
    by_key = {f"{x['phase']}/{x['name']}": x for x in metrics}
    for row, keys in ROWS.items():
        r = rows.get(row)
        if r is None or len(r) != 5:
            problems.append(f"Targets has no row {row!r} of five cells")
            continue
        for k in keys:
            if k in by_key and f"`{k}` {by_key[k]['value']}" not in r[2]:
                problems.append(f"Targets' {row} row doesn't cite `{k}` {by_key[k]['value']} in its Measured cell")
        if not re.match(r"(met on one machine|met|open\b.+)$", r[4]):
            problems.append(f"Targets' {row} row's State is {r[4]!r}: met, met on one machine, or open with a reason")
    density = json.loads(tree.read("docs/reports/m2-density.json"))["results"]["density"]
    lab = [density["terminal_session_pss_mb"]["p50"], density["terminal_session_pss_mb"]["p99"],
           density["relay"]["vcpu_per_gbps"]]
    t5 = rows.get("T5 sessions", ["", "", "", "", ""])
    for v in lab:
        if str(v) not in t5[3]:
            problems.append(f"the T5 sessions row's Lab cell doesn't cite m2-density.json's {v}")
    if "warm target" not in " ".join(rows.get("T4 agent", [])):
        problems.append("the T4 agent row doesn't define a warm target")
    # Fuzzing.
    fuzz = {r[0]: r for r in table(section(md, "## Fuzzing"), "| Target |")}
    findings = section(md, "### Findings")
    for t in TARGETS:
        r = fuzz.get(t)
        if r is None or len(r) != 5:
            problems.append(f"Fuzzing has no row {t} of five cells")
            continue
        try:
            if float(r[1]) < 1:
                problems.append(f"Fuzzing's {t}: {r[1]} hours, under 1")
            int(r[2].replace(",", ""))
        except ValueError:
            problems.append(f"Fuzzing's {t}: hours {r[1]!r} and executions {r[2]!r} must be numbers")
        corpus = [n for n in tree.files(f"crates/salsa-fuzz/corpus/{t}") if not n.startswith(".")]
        if r[3].replace(",", "") != str(len(corpus)) or len(corpus) < MIN_CORPUS[t]:
            problems.append(f"Fuzzing's {t}: {r[3]} corpus files; {len(corpus)} are committed (at least {MIN_CORPUS[t]})")
        regs = [n for n in tree.files(f"crates/salsa-fuzz/regressions/{t}") if not n.startswith(".")]
        want = ", ".join(f"`{n}`" for n in regs) if regs else "none"
        if r[4] != want:
            problems.append(f"Fuzzing's {t}: findings {r[4]!r}, want {want!r}")
        for n in regs:
            if not re.search(rf"^- `regressions/{t}/{re.escape(n)}`: .+", findings, re.M):
                problems.append(f"Findings has no bullet for `regressions/{t}/{n}`")

    # Kill -9.
    kills = {r[0]: r for r in table(section(md, "## Kill -9"), "| Process |")}
    for k in KILLS:
        r = kills.get(k)
        if r is None or len(r) != 4 or not re.search(r"`?51/kill9\.(tree|session)`?", r[3]):
            problems.append(f"Kill -9 has no row {k!r} whose Check names 51/kill9.tree or 51/kill9.session")

    # Under systemd.
    systemd = section(md, "## Under systemd")
    m = re.search(r"^\*\*Run:\*\* (?:.+ at commit `([0-9a-f]{7,40})`\.?|not run: .+)$", systemd, re.M)
    if m is None:
        problems.append("Under systemd has no **Run:** line")
    elif m.group(1) and not recorded_commit(repo, m.group(1), tree.commit or "HEAD"):
        problems.append(f"Under systemd's run, at commit {m.group(1)}, isn't an ancestor of the report's commit")

    if problems:
        print("FAIL: the M1 report:", file=sys.stderr)
        for p in problems:
            print(f"  {p}", file=sys.stderr)
        sys.exit(1)
    print(f"ok: the M1 report at {sha[:8]}: {len(metrics)} metrics within their limits; "
          "fuzzing, kill -9 and the run under systemd recorded")


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check")
    c.add_argument("--repo", default=".")
    args = ap.parse_args()
    repo = pathlib.Path(args.repo).resolve()
    if not (repo / "docs/reports/m1.md").exists():
        fail("docs/reports/m1.md doesn't exist")
    check(repo)


if __name__ == "__main__":
    main()
