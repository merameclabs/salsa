#!/usr/bin/env python3
"""The elements beyond the viewer are @salsa/elements' public API.

    python3 -I surface.py

Reads web/packages/elements/api/elements.api.d.ts (gate 52's api.sh holds it to the code): each of
<salsa-targets>, <salsa-recordings>, <salsa-confirmations> and <salsa-agent> is an exported class
extending HTMLElement with its host functions and the members the guide names (the agent's among
them what the app's panel needed), its tag is in
HTMLElementTagNameMap, and the entry `@salsa/elements/lists` (src/lists.d.ts) is in the report.
The parts <salsa-agent> gained as a conversation (the state's pill, the tokens'
meter, a held action's card, a message on its way) are named in the report, in the
class's comment, and in the README, with the messages that word them.
What <salsa-agent> gained for the app's panel that is no member of its class (its source's optional
methods, its `salsa-events` event, `agentWatch`) is in the report too, and the package's README
(web/packages/elements/README.md) names each thing it gained where it describes the element.
So is the task form's Skill: the source's `skills`, a
start's `skill` and `inputs`, `AgentSkill`, `refreshSkills()`, its parts and its messages.
So are <salsa-confirmations>' runs that wait for the person's words:
its `open`, an item's `kind` and `task`, and the messages that word them.
Standard library only.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REPORT = ROOT / "web/packages/elements/api/elements.api.d.ts"
README = ROOT / "web/packages/elements/README.md"


def braces(text: str, head: str) -> str | None:
    """What is between the braces that the pattern `head` opens (it ends with the opening one)."""
    m = re.search(head, text)
    if m is None:
        return None
    depth, i = 1, m.end()
    while i < len(text) and depth:
        depth += {"{": 1, "}": -1}.get(text[i], 0)
        i += 1
    return text[m.end() : i - 1]


def body(text: str, name: str) -> str | None:
    """`export declare class NAME extends HTMLElement`'s body, between its braces."""
    return braces(text, rf"\bexport declare class {name} extends HTMLElement\s*\{{")


def prop(name: str, type_rx: str) -> str:
    return rf"\bget\s+{name}\s*\(\s*\)\s*:\s*{type_rx}"


def method(name: str) -> str:
    return rf"\b{name}\s*\(\s*\)\s*:\s*void"


ELEMENTS = {
    "salsa-targets": ("SalsaTargetsElement", {
        "source": prop("source", r"TargetSource\s*\|\s*null"),
        "link": prop("link", r"\(\(target: TargetItem\) => string\)\s*\|\s*null"),
        "q": prop("q", r"string"),
        "messages": prop("messages", r"TargetsMessages"),
        "items": prop("items", r"readonly TargetItem\[\]"),
        "refresh()": method("refresh"),
    }),
    "salsa-recordings": ("SalsaRecordingsElement", {
        "source": prop("source", r"RecordingListSource\s*\|\s*null"),
        "link": prop("link", r"\(\(recording: RecordingItem\) => string\)\s*\|\s*null"),
        "whoLink": prop("whoLink", r"\(\(recording: RecordingItem\) => string\)\s*\|\s*null"),
        "player": prop("player", r"string"),
        "messages": prop("messages", r"RecordingsMessages"),
        "refresh()": method("refresh"),
    }),
    "salsa-confirmations": ("SalsaConfirmationsElement", {
        "source": prop("source", r"ConfirmationSource\s*\|\s*null"),
        "decide": prop("decide", r"ConfirmationDecide\s*\|\s*null"),
        # A run that asks or sleeps, opened by the host.
        "open": prop("open", r"ConfirmationOpen\s*\|\s*null"),
        "interval": prop("interval", r"number"),
        "messages": prop("messages", r"ConfirmationsMessages"),
        "refresh()": method("refresh"),
    }),
    "salsa-agent": ("SalsaAgentElement", {
        "source": prop("source", r"AgentSource\s*\|\s*null"),
        "target": prop("target", r"string"),
        "run": prop("run", r"string"),
        "current": prop("current", r"AgentRun\s*\|\s*null"),
        "messages": prop("messages", r"AgentMessages"),
        # What the app's panel needed of it.
        "link": prop("link", r"\(\(watch: AgentWatch\) => string\)\s*\|\s*null"),
        "takeOver": prop("takeOver", r"\(\(watch: AgentWatch\) => void\)\s*\|\s*null"),
        "watch": prop("watch", r"AgentWatch\s*\|\s*null"),
        "focusRun()": method("focusRun"),
        # The person's words, sent as Send and Start send them.
        "send(text)": r"\bsend\s*\(\s*text:\s*string\s*\)\s*:\s*void",
        "refreshProviders()": method("refreshProviders"),
        # The task form's Skill, read again.
        "refreshSkills()": method("refreshSkills"),
    }),
}

# What <salsa-agent> gained for the app's panel that is no member of its class.
# In the report: an interface's members, by the interface's name.
AGENT_INTERFACES = {
    "AgentSource": {
        "message?()": r"\bmessage\?\s*\(\s*run: string,\s*text: string\s*\)",
        "wake?()": r"\bwake\?\s*\(\s*run: string\s*\)",
        "lease?()": r"\blease\?\s*\(\s*session: string,\s*op: 'pause' \| 'hand_back'\s*\)",
        # The skills a run may start from, and a start from one.
        "skills?()": r"\bskills\?\s*\(\s*signal: AbortSignal\s*\)\s*:\s*Promise<\{\s*readonly items: readonly AgentSkill\[\];?\s*\}>",
        "start()'s skill and inputs": r"\bstart\s*\(\s*request: \{[^}]*\breadonly skill\?: string;[^}]*\breadonly inputs\?: Readonly<Record<string, string>>;?[^}]*\}\s*\)",
    },
    "AgentSkill": {
        "name": r"\breadonly name: string\b",
        "inputs": r"\breadonly inputs: readonly string\[\]",
        "targets": r"\breadonly targets: readonly string\[\]",
        "version": r"\breadonly version: number\b",
    },
    "SalsaAgentElementEventMap": {
        "'salsa-run'": r"'salsa-run'\s*:\s*CustomEvent<",
        "'salsa-events'": r"'salsa-events'\s*:\s*CustomEvent<",
    },
    # An inbox item that is a run waiting for the person's words, which the host's `open` shows.
    "ConfirmationItem": {
        "kind?": r"\breadonly kind\?: ConfirmationKind\b",
        "task?": r"\breadonly task\?: string \| null\b",
    },
    "ConfirmationsMessages": {
        "asking": r"\breadonly asking: string\b",
        "sleeping": r"\breadonly sleeping: string\b",
        "reply": r"\breadonly reply: string\b",
        "open": r"\breadonly open: string\b",
    },
    # A target's host, which <salsa-targets> shows in muted text.
    "TargetItem": {
        "name": r"\breadonly name: string\b",
        "kind": r"\breadonly kind: string\b",
        "host?": r"\breadonly host\?: string \| null\b",
    },
}
AGENT_WATCH = r"\bexport declare function agentWatch\(events: readonly AgentEvent\[\], target\?: string\): AgentWatch \| null"
# In the README, where it describes <salsa-agent>: each thing it gained, as the README writes it.
AGENT_README = [
    "`link`", "`takeOver`", "`watch`", "`focusRun()`", "`send(text)`", "`message(run, text)`", "`wake(run)`", "`lease(session, 'pause' \\| 'hand_back')`",
    "`salsa-events`", "`agentWatch(events, target)`", "`details`",
]


# ux-agent-panel: the panel as a conversation. Its new parts, which a host styles with `::part()`:
# the report names each in SalsaAgentElement's own comment, and the README where it describes the
# element (`part="NAME"`), with the messages that word them.
AGENT_PARTS = ["state", "tokens", "held", "pending"]
AGENT_MESSAGES = ["pill", "meta", "heldWhat", "details", "stepsHelp", "sending"]
AGENT_README += ["`messages.pill`", "`messages.meta`", "`messages.heldWhat`", "`salsa-agent-held`", "`salsa-agent-pending`"]
# The task form's Skill and its inputs.
AGENT_PARTS += ["skill", "input"]
AGENT_MESSAGES += ["skill", "skillNone", "skillChoice", "skillHelp", "taskMore", "inputRequired", "skillGone", "skillNotOn", "skillChanged"]
AGENT_README += [
    "`skills(signal)`", "`start({task, target, provider?, skill?, inputs?})`", "`refreshSkills()`", "`field: 'skill'`",
    "`messages.inputRequired`", "`messages.taskMore`", "`messages.skillGone`", "`messages.skillNotOn`", "`messages.skillChanged`",
    "`-skill-error`", "`salsa-agent-input-NAME`", "`step-skill`",
]
# A result's error in words, its code on `data-code`.
AGENT_MESSAGES += ["failure"]
AGENT_README += ["`messages.failure`", "`data-code`", "`messages.step('refused')`"]


def class_comment(text: str, name: str) -> str | None:
    """The comment just before `export declare class NAME` in the report."""
    m = re.search(rf"/\*\*((?:(?!\*/).)*)\*/\s*export declare class {name}\b", text, re.S)
    return None if m is None else m.group(1)


def agent_section(readme: str) -> str | None:
    """The README's words on <salsa-agent>: from the paragraph that begins with its name to the
    next heading."""
    m = re.search(r"^\*\*`<salsa-agent>`\*\*.*?(?=^## |\Z)", readme, re.M | re.S)
    return None if m is None else m.group(0)


def main() -> int:
    problems: list[str] = []
    try:
        text = REPORT.read_text(encoding="utf-8")
    except OSError as e:
        print(f"FAIL: {REPORT.relative_to(ROOT)}: {e.strerror}", file=sys.stderr)
        return 1
    if not re.search(r"^// src/lists\.d\.ts$", text, re.M):
        problems.append("the report has no src/lists.d.ts (the entry @salsa/elements/lists)")
    for tag, (name, members) in ELEMENTS.items():
        found = body(text, name)
        if found is None:
            problems.append(f"the report declares no exported class {name} extending HTMLElement")
            continue
        for label, rx in members.items():
            if not re.search(rx, found):
                problems.append(f"{name} has no {label} of its type")
        if not re.search(rf"['\"]{tag}['\"]\s*:\s*{name}\b", text):
            problems.append(f"HTMLElementTagNameMap has no '{tag}': {name}")
    for name, members in AGENT_INTERFACES.items():
        found = braces(text, rf"\bexport interface {name}\s*\{{")
        if found is None:
            problems.append(f"the report declares no exported interface {name}")
            continue
        for label, rx in members.items():
            if not re.search(rx, found):
                problems.append(f"{name} has no {label} of its type")
    comment = class_comment(text, "SalsaAgentElement")
    for part in AGENT_PARTS:
        if comment is None or f"`{part}`" not in comment:
            problems.append(f"SalsaAgentElement's comment in the report doesn't name its part `{part}`")
    messages = braces(text, r"\bexport interface AgentMessages\s*\{") or ""
    for member in AGENT_MESSAGES:
        if not re.search(rf"\breadonly {member}\s*:", messages):
            problems.append(f"AgentMessages has no {member}")
    if not re.search(AGENT_WATCH, text):
        problems.append("the report declares no exported function agentWatch(events, target?)")
    try:
        section = agent_section(README.read_text(encoding="utf-8"))
    except OSError as e:
        print(f"FAIL: {README.relative_to(ROOT)}: {e.strerror}", file=sys.stderr)
        return 1
    if section is None:
        problems.append(f"{README.relative_to(ROOT)} has no paragraph on <salsa-agent>")
    else:
        for name in AGENT_README:
            if name not in section:
                problems.append(f"{README.relative_to(ROOT)} doesn't name {name} where it describes <salsa-agent>")
        for part in AGENT_PARTS:
            if not re.search(rf'part="(?:[a-z-]+ )?{part}"', section):
                problems.append(f'{README.relative_to(ROOT)} doesn\'t name part="{part}" where it describes <salsa-agent>')
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if problems:
        return 1
    print(f"ok: the four elements and @salsa/elements/lists are in {REPORT.relative_to(ROOT)}, and what <salsa-agent> gained in {README.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
