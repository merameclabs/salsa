#!/usr/bin/env python3
"""Gate 57: the packages' public surface for playback. Run with `python3 -I`.

    surface.py

It reads the two API reports that gate 52's `api.reports` keeps equal to the packages' emitted
declarations (web/packages/client/api/client.api.d.ts and web/packages/elements/api/
elements.api.d.ts), and finds each new name and member in its declaration:
- @salsa/client's public entry exports RecordingPlayer, RecordingKind, RecordingRequest,
  RecordingSource, PlayerState, PlayerSpeed, PlayerOptions, TimelineEntry, PlayerStateDetail,
  PlayerTimeDetail, PlayerTimelineDetail, PlayerEventMap, TerminalGap, GapDetail and
  TerminalEventMap; RecordingPlayer has its constructor, methods and accessors;
  TerminalSession has gaps and revealGap, and TerminalEventMap the gap event;
- @salsa/elements has SalsaPlayerElement with its properties, methods and events, and
  SalsaTerminalElement's gaps, revealGap and salsa-gap.
It also reads web/packages/elements/src/index.ts, which must define `salsa-player` and observe its
`recording` and `kind` attributes. Parameter names and quote styles are free; the types are
fixed. It prints every member it misses, and exits 1 if there was any. Standard library only.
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
Q = "[\"']"  # a string literal's quote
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


def client_surface(client: str) -> None:
    c = "client.api.d.ts"
    entry = client.split("// src/index.d.ts", 1)[-1].split("\n// src/", 1)[0]
    for name in ("RecordingPlayer", "RecordingKind", "RecordingRequest", "RecordingSource", "PlayerState",
                 "PlayerSpeed", "PlayerOptions", "TimelineEntry", "PlayerStateDetail", "PlayerTimeDetail",
                 "PlayerTimelineDetail", "PlayerEventMap", "TerminalGap", "GapDetail", "TerminalEventMap"):
        want(c + " (the public entry)", entry, rf"\b{name}\b", f"export of {name}")
    want(c, client, rf"^export type RecordingKind = {Q}terminal{Q} \| {Q}agent{Q} \| {Q}desktop{Q};",
         "RecordingKind")
    # tsc prints an object-literal union across lines (as TicketRequest): through its closing `};`.
    request = re.search(r"^export type RecordingRequest = .*?^\};", client, re.M | re.S)
    if request is None:
        problems.append(f"{c}: no RecordingRequest type")
    else:
        for part in (rf"readonly recording: string;", rf"readonly format: {Q}cast{Q};",
                     rf"readonly format: {Q}records{Q};", r"readonly fromMs: number;"):
            want(c + " RecordingRequest", request.group(0), part, f"member {part}")
    # A source may say it answers display checkpoints.
    want(c, client, (rf"^export type RecordingSource = \(\({P}: RecordingRequest, {P}: AbortSignal\) => Promise<Response>\) & \{{"
                     r"\s*readonly checkpoints\?: boolean;\s*\};"), "RecordingSource")
    want(c, client, (rf"^export type PlayerState = {Q}idle{Q} \| {Q}loading{Q} \| {Q}ready{Q} \| {Q}playing{Q} \| "
                     rf"{Q}paused{Q} \| {Q}seeking{Q} \| {Q}ended{Q} \| {Q}error{Q};"), "PlayerState")
    want(c, client, r"^export type PlayerSpeed = 1 \| 2 \| 4 \| 8 \| 16;", "PlayerSpeed")
    timeline = block(client, r"export interface TimelineEntry")
    for member in (r"readonly tMs: number;", rf"readonly kind: {Q}call{Q} \| {Q}mark{Q};",
                   r"readonly call: number \| null;", r"readonly tool: string \| null;",
                   r"readonly status: number \| null;", r"readonly text: string \| null;"):
        want(c + " TimelineEntry", timeline, member, f"member {member}")
    want(c, block(client, r"export interface PlayerStateDetail"), r"readonly state: PlayerState;", "PlayerStateDetail.state")
    want(c, block(client, r"export interface PlayerStateDetail"), r"readonly error: ErrorDetail \| null;",
         "PlayerStateDetail.error")
    time = block(client, r"export interface PlayerTimeDetail")
    want(c, time, r"readonly position: number;", "PlayerTimeDetail.position")
    want(c, time, r"readonly duration: number;", "PlayerTimeDetail.duration")
    tl = block(client, r"export interface PlayerTimelineDetail")
    want(c, tl, r"readonly entries: readonly TimelineEntry\[\];", "PlayerTimelineDetail.entries")
    want(c, tl, r"readonly truncated: boolean;", "PlayerTimelineDetail.truncated")
    events = block(client, r"export interface PlayerEventMap")
    for name, detail in (("state", "PlayerStateDetail"), ("time", "PlayerTimeDetail"), ("timeline", "PlayerTimelineDetail")):
        want(c + " PlayerEventMap", events, rf"^\s*{name}: CustomEvent<{detail}>;", f"the {name} event")
    options = block(client, r"export interface PlayerOptions")
    for member in (r"readonly recording: string;", r"readonly kind: RecordingKind;", r"readonly source: RecordingSource;",
                   r"readonly assets\?: string;"):
        want(c + " PlayerOptions", options, member, f"member {member}")
    player = block(client, r"declare class RecordingPlayer extends EventTarget")
    if not player:
        problems.append(f"{c}: no `declare class RecordingPlayer extends EventTarget`")
    for member in (rf"constructor\({P}: HTMLElement, {P}: PlayerOptions\);", r"load\(\): Promise<void>;",
                   r"play\(\): void;", r"pause\(\): void;", rf"seek\({P}: number\): void;",
                   r"screenText\(\): readonly string\[\] \| null;", r"dispose\(\): void;"):
        want(c + " RecordingPlayer", player, rf"^\s*{member}", f"member {member}")
    accessor(c + " RecordingPlayer", player, "speed", "PlayerSpeed", True)
    for name, type_ in (("state", "PlayerState"), ("error", r"ErrorDetail \| null"), ("position", "number"),
                        ("duration", "number"), ("timeline", r"readonly TimelineEntry\[\]"),
                        ("truncated", "boolean"), ("presented", "number")):
        accessor(c + " RecordingPlayer", player, name, type_, False)
    gap = block(client, r"export interface TerminalGap")
    want(c, gap, r"readonly first: number;", "TerminalGap.first")
    want(c, gap, r"readonly count: number;", "TerminalGap.count")
    detail = block(client, r"export interface GapDetail")
    for member in (r"readonly recording: string;", r"readonly first: number \| null;", r"readonly count: number;"):
        want(c + " GapDetail", detail, member, f"member {member}")
    want(c, block(client, r"export interface TerminalEventMap extends SessionEventMap<TerminalSize>"),
         r"^\s*gap: CustomEvent<GapDetail>;", "TerminalEventMap's gap event")
    terminal = block(client, r"declare class TerminalSession ")
    accessor(c + " TerminalSession", terminal, "gaps", r"readonly TerminalGap\[\]", False)
    want(c + " TerminalSession", terminal,
         rf"^\s*revealGap\({P}: number\): \{{\s*readonly x: number;\s*readonly y: number;\s*\}} \| null;",
         "revealGap(index): {x, y} | null")


def elements_surface(elements: str, src: str) -> None:
    e = "elements.api.d.ts"
    events = block(elements, r"export interface SalsaPlayerElementEventMap")
    for event, detail in (("salsa-player-state", "PlayerStateDetail"), ("salsa-player-time", "PlayerTimeDetail"),
                          ("salsa-player-timeline", "PlayerTimelineDetail")):
        want(e + " SalsaPlayerElementEventMap", events, rf"{Q}{event}{Q}: CustomEvent<{detail}>;", f"the {event} event")
    want(e, block(elements, r"export interface SalsaTerminalElementEventMap extends SalsaElementEventMap<TerminalSize>"),
         rf"{Q}salsa-gap{Q}: CustomEvent<GapDetail>;", "the salsa-gap event")
    player = block(elements, r"declare class SalsaPlayerElement ")
    if not player:
        problems.append(f"{e}: no SalsaPlayerElement")
    for name, type_ in (("recording", "string"), ("kind", r"RecordingKind \| null"), ("assets", "string"),
                        ("source", r"RecordingSource \| null"), ("speed", "PlayerSpeed")):
        accessor(e + " SalsaPlayerElement", player, name, type_, True)
    for name, type_ in (("state", "PlayerState"), ("error", r"ErrorDetail \| null"), ("position", "number"),
                        ("duration", "number"), ("timeline", r"readonly TimelineEntry\[\]"),
                        ("truncated", "boolean"), ("presented", "number"), ("player", r"RecordingPlayer \| null")):
        accessor(e + " SalsaPlayerElement", player, name, type_, False)
    for member in (r"load\(\): Promise<void>;", r"play\(\): void;", r"pause\(\): void;", rf"seek\({P}: number\): void;",
                   r"screenText\(\): readonly string\[\] \| null;", r"close\(\): void;"):
        want(e + " SalsaPlayerElement", player, rf"^\s*{member}", f"member {member}")
    term = block(elements, r"declare class SalsaTerminalElement ")
    accessor(e + " SalsaTerminalElement", term, "gaps", r"readonly TerminalGap\[\]", False)
    want(e + " SalsaTerminalElement", term, rf"^\s*revealGap\({P}: number\):", "revealGap(index)")
    if not re.search(rf"customElements\.define\(\s*{Q}salsa-player{Q}", src):
        problems.append("elements/src/index.ts doesn't define salsa-player")
    for attr in ("recording", "kind"):
        if not re.search(rf"{Q}{attr}{Q}", src):
            problems.append(f"elements/src/index.ts never names the attribute '{attr}'")


def main() -> int:
    for f in (CLIENT, ELEMENTS, ELEMENTS_SRC):
        if not f.is_file():
            print(f"FAIL: {f.relative_to(ROOT)} is missing", file=sys.stderr)
            return 1
    client_surface(CLIENT.read_text())
    elements_surface(ELEMENTS.read_text(), ELEMENTS_SRC.read_text())
    for p in problems:
        print(f"FAIL: {p}", file=sys.stderr)
    if problems:
        return 1
    print("ok: RecordingPlayer, <salsa-player> and the terminal's gaps are in the packages' reports")
    return 0


if __name__ == "__main__":
    sys.exit(main())
