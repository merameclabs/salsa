"""What the three example loops share: their flags, their output (words, or
one JSON object a line with --json), opening and closing the desktop, and their exit statuses:
0 when the model answers with no computer call, 1 on a failure (`salsa: CODE: MESSAGE` on
stderr), 3 after --max-turns."""

from __future__ import annotations

import argparse
import json
import sys
from collections.abc import Callable
from typing import Any

from salsa_sdk import Desktop, Salsa, SalsaError

EXIT_DONE, EXIT_FAILED, EXIT_TURNS = 0, 1, 3


def parser(description: str, *, model: str | None, tool: bool = False) -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=description)
    p.add_argument("--target", required=True, help="the desktop target's name, such as dev-vnc")
    where = p.add_mutually_exclusive_group()
    where.add_argument("--agent-file", help="the agent file [default: as salsa exec finds it]")
    where.add_argument("--state-dir", help="salsa serve --dev's state directory")
    p.add_argument("--image", default="1366x768", help="the screenshots' size, WxH")
    if model is None:
        p.add_argument("--model", required=True, help="the model")
    else:
        p.add_argument("--model", default=model, help=f"the model [default: {model}]")
    if tool:
        p.add_argument(
            "--tool",
            default="computer_toolset_20260801",
            choices=["computer_toolset_20260801", "computer_20251124"],
        )
    p.add_argument("--vendor-url", help="the vendor API's base URL (a recorder or a replay)")
    p.add_argument("--max-turns", type=int, default=20, help="stop after N turns (exit 3)")
    p.add_argument("--json", action="store_true", help="one JSON object a line on stdout")
    p.add_argument("task", help="what the model should do")
    return p


class Out:
    """The loop's output: a JSON object a line, or the same in words."""

    def __init__(self, as_json: bool) -> None:
        self.json = as_json

    def say(self, obj: dict[str, Any], words: str) -> None:
        print(json.dumps(obj) if self.json else words, flush=True)

    def opened(self, handle: str) -> None:
        self.say({"opened": handle}, f"opened {handle}")

    def approval(self, approval: dict[str, Any]) -> None:
        ident, url = approval.get("id"), approval.get("url")
        self.say(
            {"waiting": "approval", "id": ident, "url": url},
            f"waiting for a person to confirm approval {ident}: {url}",
        )

    def lease(self, data: dict[str, Any]) -> None:
        code = data.get("code")
        self.say(
            {"waiting": "lease", "code": code},
            f"waiting for a person to hand the desktop back ({code})",
        )

    def turn(self, n: int, calls: list[str], outcome: str) -> None:
        self.say(
            {"turn": n, "calls": calls, "outcome": outcome},
            f"turn {n}: {outcome}" + (f" ({', '.join(calls)})" if calls else ""),
        )

    def done(self, text: str) -> None:
        self.say({"done": True, "text": text}, f"done: {text}")

    def error(self, code: str, message: str) -> None:
        if self.json:
            print(json.dumps({"error": {"code": code, "message": message}}), flush=True)
        print(f"salsa: {code}: {message}", file=sys.stderr, flush=True)


def salsa_error(e: BaseException) -> SalsaError | None:
    """The `SalsaError` in an exception's chain (a vendor SDK may wrap one)."""
    seen: set[int] = set()
    stack: list[BaseException | None] = [e]
    while stack:
        x = stack.pop()
        if x is None or id(x) in seen:
            continue
        seen.add(id(x))
        if isinstance(x, SalsaError):
            return x
        stack += [x.__cause__, x.__context__]
    return None


def image_size(text: str) -> tuple[int, int]:
    w, _, h = text.lower().partition("x")
    return int(w), int(h)


def main(
    args: argparse.Namespace, loop: Callable[[argparse.Namespace, Salsa, Desktop, Out], int]
) -> int:
    """Opens the desktop, runs `loop` (which returns the exit status), and closes it."""
    out = Out(args.json)
    try:
        salsa = Salsa(args.agent_file, state_dir=args.state_dir)
    except SalsaError as e:
        out.error(e.code, e.message)
        return EXIT_FAILED
    desk: Desktop | None = None
    try:
        desk = salsa.open_desktop(
            args.target,
            image=image_size(args.image),
            on_approval=out.approval,
            on_lease_wait=out.lease,
        )
        out.opened(desk.handle)
        return loop(args, salsa, desk, out)
    except Exception as e:  # the loop's owner sees every failure as one line and exit 1
        found = salsa_error(e)
        if found is not None:
            out.error(found.code, found.message)
        else:
            out.error(type(e).__name__, " ".join(str(e).split())[:500])
        return EXIT_FAILED
    finally:
        if desk is not None:
            try:
                desk.close()
            except SalsaError:
                pass
        salsa.close()
