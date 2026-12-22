#!/usr/bin/env python3
"""Gate 52: the API reports declare the fixed public surface.

    python3 -I api-surface.py

Reads web/packages/client/api/client.api.d.ts and web/packages/elements/api/elements.api.d.ts,
which `node web/scripts/api-report.mjs write PACKAGE_DIR` writes from tsc's declarations (api.sh
checks they are current). A class's members are looked for in its body, and in the bodies of the
classes it extends that the report declares. More members than these are fine; fewer fail.
Standard library only.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CLIENT = ROOT / "web/packages/client/api/client.api.d.ts"
ELEMENTS = ROOT / "web/packages/elements/api/elements.api.d.ts"

problems: list[str] = []


def body_of(text: str, kind: str, name: str) -> tuple[str, str | None] | None:
    """The body of `kind NAME` (class or interface) between its braces, and what it extends."""
    m = re.search(rf"\b{kind}\s+{re.escape(name)}\b(?P<head>[^{{]*)\{{", text)
    if m is None:
        return None
    depth, i = 1, m.end()
    while i < len(text) and depth:
        depth += {"{": 1, "}": -1}.get(text[i], 0)
        i += 1
    base = re.search(r"\bextends\s+([A-Za-z_$][\w$]*)", m.group("head"))
    return text[m.end() : i - 1], base.group(1) if base else None


def members(text: str, kind: str, name: str) -> str | None:
    found = body_of(text, kind, name)
    if found is None:
        return None
    body, base = found
    seen = {name}
    while base and base not in seen:
        seen.add(base)
        more = body_of(text, "class", base) or body_of(text, "interface", base)
        if more is None:
            break
        body += "\n" + more[0]
        base = more[1]
    return body


def extends(text: str, name: str, base: str) -> bool:
    seen: set[str] = set()
    while name not in seen:
        seen.add(name)
        found = body_of(text, "class", name)
        if found is None or found[1] is None:
            return False
        if found[1] == base:
            return True
        name = found[1]
    return False


def event_map(text: str, members: list[str], name: str = r"\w*EventMap\w*") -> bool:
    """Some interface whose name matches `name` holds every member pattern, in any order."""
    for m in re.finditer(rf"\binterface\s+({name})\b", text):
        found = body_of(text, "interface", m.group(1))
        if found and all(re.search(rx, found[0]) for rx in members):
            return True
    return False


def need(text: str, where: str, kind: str, name: str, patterns: dict[str, str]) -> None:
    body = members(text, kind, name)
    if body is None:
        problems.append(f"{where} declares no {kind} {name}")
        return
    for label, rx in patterns.items():
        if not re.search(rx, body):
            problems.append(f"{where}: {kind} {name} has no {label}")


def anywhere(text: str, where: str, patterns: dict[str, str]) -> None:
    for label, rx in patterns.items():
        if not re.search(rx, text, re.S):
            problems.append(f"{where} has no {label}")


def prop(name: str, type_rx: str = r"[^;]+") -> str:
    return rf"(?:\bget\s+{name}\s*\(\s*\)\s*:|\b{name}\??\s*:)\s*{type_rx}"


def method(name: str, args: str = r"[^)]*") -> str:
    return rf"\b{name}\s*\(\s*{args}\)\s*:"


SESSION = {
    "open(target: string)": method("open", r"target\s*:\s*string\s*"),
    "join(session: string)": method("join", r"session\s*:\s*string\s*"),
    "close()": method("close", r"\s*"),
    "focus()": method("focus"),
    "sendKeys(chord: string)": method("sendKeys", r"chord\s*:\s*string\s*"),
    "paste(text: string)": method("paste", r"text\s*:\s*string\s*"),
    "fullscreen(element?: Element): Promise<void>": rf"\bfullscreen\s*\(\s*element\?\s*:\s*Element\s*\)\s*:\s*Promise<void>",
    "answer(round: number, answers: readonly string[])": method("answer", r"round\s*:\s*number\s*,\s*answers\s*:\s*readonly\s+string\[\]\s*"),
    "dispose()": method("dispose", r"\s*"),
    "status: StatusDetail": prop("status", r"StatusDetail"),
}


def client(text: str) -> None:
    w = "client.api.d.ts"
    need(text, w, "class", "TerminalSession", {**SESSION, "size: TerminalSize | null": prop("size", r"TerminalSize\s*\|\s*null")})
    need(text, w, "class", "DesktopSession", {**SESSION, "size: DesktopSize | null": prop("size", r"DesktopSize\s*\|\s*null")})
    need(text, w, "class", "TicketError", {"readonly code: string": r"\breadonly\s+code\s*:\s*string"})
    need(text, w, "interface", "Ticket", {
        "ticket: string": prop("ticket", r"string"),
        "url: string": prop("url", r"string"),
        "edge: string": prop("edge", r"string"),
        "webtransport: {certificate_hashes} | null": r"\bwebtransport\s*:\s*\{[^}]*certificate_hashes[^}]*\}\s*\|\s*null",
    })
    need(text, w, "interface", "SessionOptions", {
        "tickets: TicketSource": prop("tickets", r"TicketSource"),
        "assets?: string | URL": r"\bassets\?\s*:\s*string\s*\|\s*URL",
        "transport?: Transport": r"\btransport\?\s*:\s*Transport\b",
    })
    need(text, w, "interface", "StatusDetail", {
        f"{n}": prop(n) for n in ("status", "session", "viewer", "role", "transport", "error")
    })
    for n in ("ReadyDetail", "ErrorDetail", "ClipboardDetail", "TerminalSize", "DesktopSize", "PromptDetail", "PublicJwk"):
        if not re.search(rf"\b(?:interface|type)\s+{n}\b", text):
            problems.append(f"{w} declares no {n}")
    anywhere(text, w, {
        "type TicketRequest with kinds open, join and resume":
            r"\btype\s+TicketRequest\b(?:(?!\n(?:export|declare|//)\b).)*'open'(?:(?!\n(?:export|declare|//)\b).)*'join'"
            r"(?:(?!\n(?:export|declare|//)\b).)*'resume'",
        "type TicketSource (request, signal) => Promise<Ticket>":
            r"\btype\s+TicketSource\s*=\s*\(\s*request\s*:\s*TicketRequest\s*,\s*signal\s*:\s*AbortSignal\s*\)\s*=>\s*Promise<Ticket>",
        "type Transport 'auto' | 'webtransport' | 'wss'":
            r"\btype\s+Transport\s*=\s*'auto'\s*\|\s*'webtransport'\s*\|\s*'wss'",
        "type SessionStatus with its seven values":
            r"\btype\s+SessionStatus\s*=[^;]*'idle'[^;]*'connecting'[^;]*'prompt'[^;]*'open'[^;]*'reconnecting'[^;]*'closed'[^;]*'error'",
    })
    if not event_map(text, [rf"\b{n}\s*:" for n in ("status", "ready", "resize", "clipboard", "error", "prompt")]):
        problems.append(f"{w} has no event map (an interface named …EventMap…) with status, ready, resize, clipboard, "
                        "error and prompt")
    if re.search(r"^// src/internal(?:/|\.d\.ts)", text, re.M):
        problems.append(f"{w} reaches the internal entry (src/internal)")


def elements(text: str) -> None:
    w = "elements.api.d.ts"
    common = {
        "tickets: TicketSource | null": prop("tickets", r"TicketSource\s*\|\s*null"),
        "target: string": prop("target", r"string"),
        "assets: string": prop("assets", r"string"),
        "transport: Transport": prop("transport", r"Transport\b"),
        "status: StatusDetail": prop("status", r"StatusDetail"),
        "connect(): void": rf"\bconnect\s*\(\s*\)\s*:\s*void",
        "close(): void": rf"\bclose\s*\(\s*\)\s*:\s*void",
        "sendKeys(chord: string): void": rf"\bsendKeys\s*\(\s*chord\s*:\s*string\s*\)\s*:\s*void",
        "fullscreen(): Promise<void>": rf"\bfullscreen\s*\(\s*\)\s*:\s*Promise<void>",
    }
    need(text, w, "class", "SalsaTerminalElement", {
        **common, "size: TerminalSize | null": prop("size", r"TerminalSize\s*\|\s*null"),
        "session: TerminalSession | null": prop("session", r"TerminalSession\s*\|\s*null"),
    })
    need(text, w, "class", "SalsaDesktopElement", {
        **common, "size: DesktopSize | null": prop("size", r"DesktopSize\s*\|\s*null"),
        "session: DesktopSession | null": prop("session", r"DesktopSession\s*\|\s*null"),
    })
    for name in ("SalsaTerminalElement", "SalsaDesktopElement"):
        if not extends(text, name, "HTMLElement"):
            problems.append(f"{w}: {name} doesn't extend HTMLElement, directly or through a class the report declares")
    anywhere(text, w, {
        "an import of @salsa/client": r"from\s+['\"]@salsa/client['\"]",
    })
    tags = [r"['\"]salsa-terminal['\"]\s*:\s*SalsaTerminalElement\b", r"['\"]salsa-desktop['\"]\s*:\s*SalsaDesktopElement\b"]
    if not event_map(text, tags, r"HTMLElementTagNameMap"):
        problems.append(f"{w} augments no HTMLElementTagNameMap with salsa-terminal and salsa-desktop")
    names = ("salsa-status", "salsa-ready", "salsa-resize", "salsa-clipboard", "salsa-error")
    if not event_map(text, [rf"['\"]{n}['\"]\s*:" for n in names]):
        problems.append(f"{w} has no event map (an interface named …EventMap…) with the five salsa-* events")
    if "@salsa/client/internal" in text:
        problems.append(f"{w} names @salsa/client/internal")


def main() -> int:
    for path, fn in ((CLIENT, client), (ELEMENTS, elements)):
        try:
            fn(path.read_text(encoding="utf-8"))
        except OSError as e:
            problems.append(f"{path.relative_to(ROOT)}: {e.strerror}")
    if problems:
        for p in problems:
            print(f"FAIL: {p}", file=sys.stderr)
        return 1
    print("ok: both reports declare the fixed public surface")
    return 0


if __name__ == "__main__":
    sys.exit(main())
