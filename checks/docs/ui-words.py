#!/usr/bin/env python3
"""The living docs name what the app shows, not what the old page did.

    ui-words.py [FILE...]     checks the files (the living docs by default); exits 1 with each fault

The old page is gone, and the app is Salsa's only web page. The old page had a
status bar of lowercase items (`transport: wss`, `egress: v`, `display: WxH`, `keyboard: physical
(de)`, `audio: playing`), a session bar with a line of refusals, Confirmations and Agents boxes on
its main page, a Keyboard list, Paste and Mute buttons and a `?keyboard=` parameter. The app has
none of those: a session's Details (`Transport: WSS`, `Egress: V`…), toasts, the Inbox, Your
agents, Preferences, and the session's menu. A doc that still names one of them describes a page a
reader can't find (docs/homelab.md alone once had 30 such lines).

Each fault names the file, the line, the old words, and what the app has instead. A line that says
"old page" speaks of the old page on purpose (what went, where its links go) and isn't read.

The living docs: README.md, docs/*.md, docs/guides/, docs/design/, the crates' and the web
packages' READMEs and the harness's. Not the records in docs/reports/.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# (the old page's words, what the app has instead). Matched case-insensitively unless the pattern
# says otherwise.
WORDS: list[tuple[re.Pattern, str]] = [
    (re.compile(r"\bstatus bar\b", re.I), "a session's Details (its toolbar's Details)"),
    (re.compile(r"\bsession bar\b", re.I),
     "a session's Details, its watchers' line, or a toast"),
    (re.compile(r"\bconfirmations box\b", re.I), "the Inbox's Confirmations"),
    (re.compile(r"\bagents box\b", re.I), "Your agents, or the Inbox's Your agents' sessions"),
    (re.compile(r"\b(?:the|its) main page\b", re.I), "the app (its Inbox, Your agents, Targets)"),
    (re.compile(r"\bthe dev page\b", re.I), "the app, which has no sign-in in --dev"),
    (re.compile(r"\bkeyboard list\b", re.I), "Preferences' Keyboard layout"),
    (re.compile(r"\bpaste button\b", re.I), "the session menu's Paste from this computer"),
    (re.compile(r"\b(?:mute button|toolbar's mute)\b", re.I), "the session menu's Mute sound"),
    (re.compile(r"\?keyboard="), "Preferences' Keyboard layout (the app has no ?keyboard=)"),
    # The old page's launch route is gone (`/api/launches` is the contract's).
    (re.compile(r"/api/launch\b"), "the API's launch_create (`POST /api/v1/launches`)"),
    # Its approvals and agents routes are gone.
    (re.compile(r"/api/approvals\b"),
     "the API's approval_list, approval_get, approval_decide or approval_screen "
     "(`/api/v1/me/approvals…`)"),
    (re.compile(r"/api/agents/sessions\b"),
     "the API's agent_session_list or agent_session_lease (`/api/v1/me/agent-sessions…`)"),
    (re.compile(r"/api/agents\b(?!/sessions)"),
     "the API's app_list and connector_token_list, agent_kill or agent_lift "
     "(`/api/v1/me/agents/{id}/kill|lift`)"),
    # Its passkey and OAuth routes are gone.
    (re.compile(r"/api/passkeys\b"),
     "the API's passkey_list, passkey_registration_start, passkey_create and passkey_delete "
     "(`/api/v1/me/passkeys…`)"),
    (re.compile(r"/api/oauth/"),
     "the API's app_list and app_revoke (`/api/v1/me/apps…`), connector_token_list, _create and "
     "_revoke (`/api/v1/me/connector-tokens…`), and authorization_request_get and _decide "
     "(`/api/v1/me/authorization-requests/ID`)"),
]

# The old page's recordings routes are gone. Not read in the docs that show an
# embedding host's code (HOST_DOCS): the examples' backends serve routes of their own on that path
# (`GET /api/recordings`, which asks Salsa's recording_list).
RECORDINGS: tuple[re.Pattern, str] = (
    re.compile(r"/api/recordings\b"),
    "the API's recording_list, recording_get, recording_cast, recording_records and "
    "recording_lines (`/api/v1/recordings…`)",
)
HOST_DOCS = ("docs/guides/embedding.md", "web/packages/elements/README.md")

# The status bar's items were lowercase; the Details' are capitalised (`Transport: WSS`). Read only
# in the docs for the people who use the page (USER_DOCS), since the protocol's and the design's
# docs write a message's fields the same way (`egress: rects` in an `Open`).
ITEMS: tuple[re.Pattern, str] = (
    re.compile(r"`(?:transport|egress|display|keyboard|audio): "),
    "the Details' item, capitalised as the app shows it (`Transport: WSS`, `Egress: V`, "
    "`Display: W × H`, `Keyboard: Physical, German`, `Sound: Playing`)",
)
USER_DOCS = ("README.md", "docs/homelab.md", "docs/desktops.md", "docs/agent-reference.md",
             "docs/recordings.md", "docs/server-reference.md", "docs/agent-guide.md")


def for_people(path: Path) -> bool:
    """`path` (from the repository's root) is a doc for the people who use the page."""
    name = path.as_posix()
    return name in USER_DOCS or name.startswith("docs/guides/")

ON_PURPOSE = re.compile(r"\bold page\b", re.I)


def living_docs(root: Path) -> list[Path]:
    """The living docs under `root`, in a stable order."""
    found: set[Path] = set()
    for pattern in ("README.md", "docs/*.md", "docs/guides/**/*.md", "docs/design/**/*.md",
                    "crates/*/README.md", "web/packages/*/README.md", "web/app/README.md",
                    "tools/harness/README.md"):
        found.update(p for p in root.glob(pattern) if p.is_file())
    return sorted(found)


def faults_in(path: Path, text: str) -> list[str]:
    """Each line of `text` that names the old page's words, with what to say instead."""
    words = WORDS + [ITEMS] if for_people(path) else list(WORDS)
    if path.as_posix() not in HOST_DOCS:
        words.append(RECORDINGS)
    faults = []
    for number, line in enumerate(text.splitlines(), start=1):
        if ON_PURPOSE.search(line):
            continue
        for pattern, instead in words:
            m = pattern.search(line)
            if m:
                faults.append(f"{path}:{number}: names the old page's {m.group(0).strip()!r}; "
                              f"the app has {instead}")
    return faults


def main(argv: list[str]) -> int:
    paths = [Path(a) for a in argv] or living_docs(ROOT)
    if not paths:
        print("ui-words: no docs to read", file=sys.stderr)
        return 1
    faults: list[str] = []
    for path in paths:
        shown = path.relative_to(ROOT) if path.is_absolute() and path.is_relative_to(ROOT) else path
        faults.extend(faults_in(shown, path.read_text(encoding="utf-8")))
    for fault in faults:
        print(fault, file=sys.stderr)
    if faults:
        print(f"ui-words: {len(faults)} line(s) describe the old page", file=sys.stderr)
        return 1
    print(f"ui-words: {len(paths)} docs name what the app shows")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
