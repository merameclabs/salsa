"""Gemini's computer use on a Salsa desktop, through the Interactions API.

    gc = GeminiComputer(desk)
    i = client.interactions.create(model=..., input=gc.first_input(task), tools=[gc.tool()])
    while results := gc.run(i.steps):
        i = client.interactions.create(model=..., input=results, tools=[gc.tool()],
                                       previous_interaction_id=i.id)

- **The desktop environment** (`{"type": "computer_use", "environment": "desktop"}`): its 17
  functions, none of the browser's. Its 0–999 grid is Salsa's `norm1000` space.
- **One act per interaction:** the step's calls become one action list, sent with
  `Desktop.act_all`, its `call_id` the first call's id and its justification the first call's
  `intent`.
- **Safety:** a call whose `safety_decision` is `require_confirmation` holds the act for a
  person's confirmation (`model_safety`); confirmed and run, its result says
  `"safety_acknowledgement": true`. Any other decision but `allowed` stops the call.
- **Results:** a `function_result` per call, in order, each with a text part (JSON) and the screen
  after the act. Nothing that didn't run is reported as done: a call that can't run fails (the calls
  before it run), Salsa's refusal fails the step, and a stale screen or a person's take-over
  answers every call as not run, with the screen now; so does an act Salsa stopped part-way (the
  window its rest would act in is one its policy holds or forbids), with why, from the first call
  that didn't run in full.
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import Any

from .._errors import SalsaError
from ..desktop import (
    MAX_CHECK_ID,
    MAX_CHECK_MESSAGE,
    MAX_CHECKS,
    MAX_JUSTIFICATION,
    Action,
    Desktop,
    Screenshot,
)
from ..keys import chord, salsa_key, split_chord
from . import (
    SCROLLS,
    is_number,
    not_run,
    notches,
    partly_run,
    plain,
    progress,
    why_not,
)
from . import call_id as clean_call_id
from . import field as get

TOOL = {"type": "computer_use", "environment": "desktop"}
HALT = "not executed: an earlier action in this step failed"
BLOCKED = "blocked by the model's safety system"
TOO_MANY_CHECKS = (
    f"not executed: Salsa shows a person at most {MAX_CHECKS} confirmations in one step, and this "
    "call needs another"
)
CLICKS = {
    "click": ("left", 1),
    "double_click": ("left", 2),
    "triple_click": ("left", 3),
    "middle_click": ("middle", 1),
    "right_click": ("right", 1),
}
FUNCTIONS = frozenset(
    list(CLICKS)
    + [
        "mouse_down",
        "mouse_up",
        "move",
        "type",
        "drag_and_drop",
        "wait",
        "press_key",
        "key_down",
        "key_up",
        "hotkey",
        "take_screenshot",
        "scroll",
    ]
)


class Unrunnable(Exception):
    """A call the adapter won't run; its message says why."""


@dataclass
class Call:
    id: str
    name: str
    args: dict[str, Any]
    actions: list[Action] = field(default_factory=list)
    confirm: str | None = None  # the explanation of a require_confirmation


def _grid(args: dict[str, Any], x: str = "x", y: str = "y") -> dict[str, int]:
    out = {}
    for name, key in ((x, "x"), (y, "y")):
        v = args.get(name)
        if not is_number(v) or not 0 <= v <= 999:
            raise Unrunnable(f"{name} must be 0 to 999")
        out[key] = int(v)
    return out


def _key_names(text: Any) -> list[str]:
    if not isinstance(text, str) or not text:
        raise Unrunnable("key must name a key")
    return split_chord(text)


def translate(call: Call) -> None:
    """Fills `call.actions` (norm1000 space), or raises `Unrunnable`."""
    n, a = call.name, call.args
    safety = a.get("safety_decision")
    if isinstance(safety, dict):
        decision = safety.get("decision")
        if decision == "require_confirmation":
            call.confirm = str(safety.get("explanation") or "require_confirmation")
        elif decision not in (None, "allowed"):
            raise Unrunnable(BLOCKED)
    if n in CLICKS:
        button, count = CLICKS[n]
        click: Action = {"type": "click", **_grid(a), "button": button}
        if count > 1:
            click["count"] = count
        call.actions = [click]
    elif n in ("mouse_down", "mouse_up"):
        at = _grid(a)
        kind = "down" if n == "mouse_down" else "up"
        call.actions = [{"type": "move", **at}, {"type": kind, "button": "left"}]
    elif n == "move":
        call.actions = [{"type": "move", **_grid(a)}]
    elif n == "type":
        text = a.get("text")
        if not isinstance(text, str):
            raise Unrunnable("text must be the text to type")
        call.actions = [{"type": "type", "text": text}] if text else []
        if a.get("press_enter"):
            call.actions.append({"type": "key", "keys": "return"})
    elif n == "drag_and_drop":
        start, end = _grid(a, "start_x", "start_y"), _grid(a, "end_x", "end_y")
        call.actions = [{"type": "drag", "path": [start, end]}]
    elif n == "wait":
        seconds = a.get("seconds", 1)
        if not is_number(seconds) or seconds < 0:
            raise Unrunnable("seconds must be a number")
        call.actions = [{"type": "wait", "ms": round(seconds * 1000)}]
    elif n == "press_key":
        call.actions = [{"type": "key", "keys": chord(_key_names(a.get("key")))}]
    elif n in ("key_down", "key_up"):
        call.actions = [{"type": n, "key": salsa_key(k)} for k in _key_names(a.get("key"))]
    elif n == "hotkey":
        names = a.get("keys")
        if not isinstance(names, list) or not names or not all(isinstance(k, str) for k in names):
            raise Unrunnable("keys must list the keys to press together")
        call.actions = [{"type": "key", "keys": chord(names)}]
    elif n == "take_screenshot":
        call.actions = []
    elif n == "scroll":
        direction = a.get("direction")
        if direction not in SCROLLS:
            raise Unrunnable("direction must be up, down, left or right")
        px = a.get("magnitude_in_pixels", 300)
        if not is_number(px):
            raise Unrunnable("magnitude_in_pixels must be a number")
        steps = abs(notches(px)) or 1
        sx, sy = SCROLLS[direction]
        call.actions = [{"type": "scroll", **_grid(a), "dx": sx * steps, "dy": sy * steps}]
    else:
        raise Unrunnable(f"Salsa's desktop has no function {n!r}")


class GeminiComputer:
    """Gemini's `computer_use` tool, desktop environment, on a Salsa `Desktop`."""

    def __init__(self, desktop: Desktop) -> None:
        self.desktop = desktop
        self.last_outcome = "none"
        """The last `run`'s step: `ran`, `stale`, `lease_returned`, `stopped` (Salsa ran only
        its first actions: the window changed to one its policy holds or forbids them in),
        `refused` or `none`."""

    @staticmethod
    def tool() -> dict[str, Any]:
        return dict(TOOL)

    def first_input(self, task: str) -> list[dict[str, Any]]:
        """The first interaction's input: the task, and the screen now."""
        return [{"type": "text", "text": task}, self._image(self.desktop.screenshot())]

    @staticmethod
    def _image(shot: Screenshot) -> dict[str, Any]:
        return {"type": "image", "data": shot.b64(), "mime_type": shot.mime_type}

    def run(self, steps: Any) -> list[dict[str, Any]]:
        """The `function_result`s answering an interaction's `function_call` steps for the
        desktop's functions, in order; `[]` when there are none. Other functions are the
        caller's."""
        calls = []
        for step in steps or []:
            if get(step, "type") != "function_call" or get(step, "name") not in FUNCTIONS:
                continue
            args = plain(get(step, "arguments")) or {}
            calls.append(
                Call(
                    str(get(step, "id")),
                    str(get(step, "name")),
                    args if isinstance(args, dict) else {},
                )
            )
        self.last_outcome = "none"
        if not calls:
            return []
        failed: tuple[int, str] | None = None
        flagged = 0
        for n, call in enumerate(calls):
            try:
                translate(call)
            except Unrunnable as e:
                failed = (n, str(e))
                break
            flagged += call.confirm is not None
            if flagged > MAX_CHECKS:
                # A check no person saw is never acknowledged: this call and the rest wait.
                failed = (n, TOO_MANY_CHECKS)
                break
        ran = calls if failed is None else calls[: failed[0]]
        actions = [x for c in ran for x in c.actions]
        checks = [
            {
                "id": c.id[:MAX_CHECK_ID],
                "code": "require_confirmation",
                "message": c.confirm[:MAX_CHECK_MESSAGE],
            }
            for c in ran
            if c.confirm is not None
        ]
        intent = calls[0].args.get("intent")
        justification = intent[:MAX_JUSTIFICATION] if isinstance(intent, str) and intent else None
        screen: Screenshot | None = None
        if actions or checks:
            try:
                outcome = self.desktop.act_all(
                    actions,
                    space="norm1000",
                    call_id=clean_call_id(calls[0].id),
                    model_safety=checks or None,
                    justification=justification,
                )
            except SalsaError as e:
                if e.code in ("invalid_request", "out_of_bounds"):
                    self.last_outcome = "refused"
                    done = e.ran_actions
                    first = "Salsa refused " + ("the rest of " if done else "")
                    return self._stopped(
                        calls,
                        ran,
                        done,
                        f"Salsa refused the rest of this step's actions ({e})",
                        f"{first}this step's actions: {e}",
                        HALT,
                        failed,
                        None,
                    )
                raise
            if outcome.status != "ran":
                self.last_outcome = outcome.status
                words = not_run(outcome.status, outcome.stopped)
                why = why_not(outcome.status, outcome.stopped)
                return self._stopped(
                    calls, ran, outcome.ran_actions, why, words, words, failed, outcome.screenshot
                )
            screen = outcome.screenshot
        elif ran:
            screen = self.desktop.screenshot()
        self.last_outcome = "ran" if failed is None else "refused"
        results = []
        for call in ran:
            text = {"safety_acknowledgement": True} if call.confirm is not None else {}
            results.append(self._result(call, text, screen, False))
        if failed is not None:
            n, why = failed
            results.append(self._error(calls[n], why, screen))
            results += [self._error(c, HALT, screen) for c in calls[n + 1 :]]
        return results

    def _stopped(
        self,
        calls: list[Call],
        sent: list[Call],
        done: int,
        why: str,
        first: str,
        rest: str,
        failed: tuple[int, str] | None,
        screen: Screenshot | None,
    ) -> list[dict[str, Any]]:
        """The results of a step Salsa stopped, once the first `done` of the actions of the `sent`
        calls ran in full: a call whose actions all ran is answered as it ran (with its
        acknowledgement: its act was confirmed), one it stopped inside is told so (`why`), the
        first that didn't run gets `first` and the rest `rest`; a call the adapter couldn't run
        (`failed`, never sent) keeps its own error, and the calls after it the halt text."""
        sizes = [len(c.actions) for c in sent]
        states = progress(sizes, done) if done else [0] * len(sizes)
        results = []
        told = False
        for n, call in enumerate(calls):
            if failed is not None and n >= failed[0]:
                results.append(self._error(call, failed[1] if n == failed[0] else HALT, screen))
                continue
            k = states[n] if n < len(states) else 0
            if k is None:
                text = {"safety_acknowledgement": True} if call.confirm is not None else {}
                results.append(self._result(call, text, screen or self.desktop.last, False))
                continue
            words = partly_run(k, sizes[n], why) if k else (rest if told else first)
            told = True
            results.append(self._error(call, words, screen))
        return results

    def _error(self, call: Call, why: str, screen: Screenshot | None = None) -> dict[str, Any]:
        return self._result(call, {"error": why}, screen or self.desktop.last, True)

    def _result(
        self, call: Call, text: dict[str, Any], screen: Screenshot | None, error: bool
    ) -> dict[str, Any]:
        parts: list[dict[str, Any]] = [{"type": "text", "text": json.dumps(text)}]
        if screen is not None:
            parts.append(self._image(screen))
        result: dict[str, Any] = {
            "type": "function_result",
            "name": call.name,
            "call_id": call.id,
            "result": parts,
        }
        if error:
            result["is_error"] = True
        return result
