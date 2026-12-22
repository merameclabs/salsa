#!/usr/bin/env python3
"""Gate 55: the elements' and the client's public surface have what the workspace needs. Run with
`python3 -I`.

    surface.py

It reads the two API reports that gate 52's `api.reports` keeps equal to the packages' emitted
declarations (web/packages/client/api/client.api.d.ts and web/packages/elements/api/
elements.api.d.ts), and finds each new member in its declaration: the client's types and constants,
SalsaSession's escapeChord, visible and watchers, DesktopSession's keyboardLayout, cmdCtrl, muted and
details, TerminalSession's screenReader, and the notice and watchers events; the elements' four
events, escapeChord, join, answer, paste and watchers on both, and the desktop's and the terminal's
own. It also reads web/packages/elements/src/index.ts, which must declare observedAttributes and name
hidden, escape-chord, keyboard-layout, cmd-ctrl, muted and screen-reader. Parameter names and quote
styles are free; the types are fixed. It prints every member it misses, and exits 1 if there was any.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CLIENT = ROOT / "web/packages/client/api/client.api.d.ts"
ELEMENTS = ROOT / "web/packages/elements/api/elements.api.d.ts"
ELEMENTS_SRC = ROOT / "web/packages/elements/src/index.ts"
P = r"\w+"  # a parameter's name
problems: list[str] = []


def block(text: str, head: str) -> str:
    """The declaration whose first line matches `head` (a regex), through its closing `}` at the
    start of a line; '' when there is none."""
    m = re.search(r"^[^\n]*" + head + r"[^\n]*\{\s*$", text, re.MULTILINE)
    if m is None:
        return ""
    end = re.search(r"^\}", text[m.end():], re.MULTILINE)
    return text[m.start(): m.end() + (end.start() if end else len(text) - m.end())]


def want(where: str, text: str, pattern: str, what: str) -> None:
    if not re.search(pattern, text, re.MULTILINE):
        problems.append(f"{where}: no {what} (/{pattern}/)")


def accessor(where: str, text: str, name: str, type_: str, settable: bool) -> None:
    want(where, text, rf"^\s*get {name}\(\): {type_};", f"get {name}(): {type_}")
    if settable:
        want(where, text, rf"^\s*set {name}\({P}: {type_}\);", f"set {name}({type_})")


def main() -> int:
    for f in (CLIENT, ELEMENTS, ELEMENTS_SRC):
        if not f.is_file():
            print(f"FAIL: {f.relative_to(ROOT)} is missing", file=sys.stderr)
            return 1
    client = CLIENT.read_text()
    elements = ELEMENTS.read_text()
    src = ELEMENTS_SRC.read_text()

    # @salsa/client: the public entry (the report's `// src/index.d.ts` section) exports the new
    # names, wherever they are declared.
    c = "client.api.d.ts"
    entry = client.split("// src/index.d.ts", 1)[-1].split("\n// src/", 1)[0]
    for name in ("DEFAULT_ESCAPE_CHORD", "KeyboardLayoutId", "KeyboardLayoutSetting", "NoticeDetail",
                 "WatchersParticipant", "WatchersDetail", "DesktopDetails"):
        want(c + " (the public entry)", entry, rf"\b{name}\b", f"export of {name}")
    q = "[\"']"  # tsc keeps a type literal's quotes as written, and may print a constant's with either
    want(c, client, rf"^export declare const DEFAULT_ESCAPE_CHORD = {q}Ctrl\+Alt\+Shift\+Enter{q};",
         "DEFAULT_ESCAPE_CHORD's value")
    # KeyboardLayoutSetting may be keyboard.ts's LayoutSetting, re-exported under the public name.
    want(c, client, rf"^export type (?:Keyboard)?LayoutSetting = {q}auto{q} \| {q}translated{q} \| KeyboardLayoutId;",
         "the layout setting's type")
    for name in ("NoticeDetail", "WatchersParticipant", "WatchersDetail", "DesktopDetails"):
        want(c, client, rf"^export interface {name} \{{", f"interface {name}")
    notice = block(client, r"export interface NoticeDetail")
    want(c, notice, rf"readonly action: {q}allowed{q} \| {q}blocked{q};", "NoticeDetail.action")
    want(c, notice, r"readonly detail: string \| null;", "NoticeDetail.detail")
    watchers = block(client, r"export interface WatchersDetail")
    for member in (r"readonly count: number;", r"readonly participants: readonly WatchersParticipant\[\];",
                   r"readonly joined: readonly string\[\];"):
        want(c, watchers, member, f"WatchersDetail member {member}")
    details = block(client, r"export interface DesktopDetails")
    for member in ("egress", "still", "display", "keyboard", "sound"):
        want(c, details, rf"readonly {member}:", f"DesktopDetails.{member}")
    events = block(client, r"export interface SessionEventMap<Size>")
    want(c, events, r"^\s*notice: CustomEvent<NoticeDetail>;", "SessionEventMap.notice")
    want(c, events, r"^\s*watchers: CustomEvent<WatchersDetail>;", "SessionEventMap.watchers")
    session = block(client, r"declare abstract class SalsaSession<Size>")
    accessor(c + " SalsaSession", session, "escapeChord", "string", True)
    accessor(c + " SalsaSession", session, "visible", "boolean", True)
    accessor(c + " SalsaSession", session, "watchers", r"WatchersDetail \| null", False)
    desktop = block(client, r"declare class DesktopSession ")
    accessor(c + " DesktopSession", desktop, "keyboardLayout", "(?:Keyboard)?LayoutSetting", True)
    accessor(c + " DesktopSession", desktop, "cmdCtrl", "boolean", True)
    accessor(c + " DesktopSession", desktop, "muted", "boolean", True)
    accessor(c + " DesktopSession", desktop, "details", "DesktopDetails", False)
    want(c + " DesktopSession", client, r"details: CustomEvent<DesktopDetails>;", "a details event")
    terminal = block(client, r"declare class TerminalSession ")
    accessor(c + " TerminalSession", terminal, "screenReader", "boolean", True)

    # @salsa/elements.
    e = "elements.api.d.ts"
    for event, detail in (("salsa-prompt", "PromptDetail"), ("salsa-notice", "NoticeDetail"),
                          ("salsa-watchers", "WatchersDetail"), ("salsa-details", "DesktopDetails")):
        want(e, elements, rf"{q}{event}{q}: CustomEvent<{detail}>;", f"the {event} event")
    shared = block(elements, r"declare abstract class SalsaElement ")
    accessor(e + " SalsaElement", shared, "escapeChord", "string", True)
    accessor(e + " SalsaElement", shared, "watchers", r"WatchersDetail \| null", False)
    want(e + " SalsaElement", shared, rf"^\s*join\({P}: string\): void;", "join(session)")
    want(e + " SalsaElement", shared, rf"^\s*answer\({P}: number, {P}: readonly string\[\]\): void;",
         "answer(round, answers)")
    want(e + " SalsaElement", shared, rf"^\s*paste\({P}: string\): void;", "paste(text)")
    desk = block(elements, r"declare class SalsaDesktopElement ")
    accessor(e + " SalsaDesktopElement", desk, "keyboardLayout", "(?:Keyboard)?LayoutSetting", True)
    accessor(e + " SalsaDesktopElement", desk, "cmdCtrl", rf"{q}auto{q} \| {q}on{q} \| {q}off{q}", True)
    accessor(e + " SalsaDesktopElement", desk, "muted", "boolean", True)
    accessor(e + " SalsaDesktopElement", desk, "details", r"DesktopDetails \| null", False)
    term = block(elements, r"declare class SalsaTerminalElement ")
    accessor(e + " SalsaTerminalElement", term, "screenReader", "boolean", True)

    # The attributes the elements observe: the source declares observedAttributes and names each.
    if "observedAttributes" not in src:
        problems.append("elements/src/index.ts declares no observedAttributes")
    for attr in ("hidden", "escape-chord", "keyboard-layout", "cmd-ctrl", "muted", "screen-reader"):
        if not re.search(rf"""['"]{attr}['"]""", src):
            problems.append(f"elements/src/index.ts never names the attribute '{attr}'")

    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if problems:
        return 1
    print("ok: the client's and the elements' new members are in their reports, and the attributes observed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
