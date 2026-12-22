"""Claude's computer use on a Salsa desktop.

    cc = ClaudeComputer(desk)
    messages = [{"role": "user", "content": [{"type": "text", "text": task},
                                             cc.first_screenshot()]}]
    while True:
        m = client.beta.messages.create(model=..., max_tokens=16000, messages=messages,
                                        **cc.params())
        messages.append({"role": "assistant", "content": m.content})
        results = cc.run(m.content)
        if not results:
            break
        messages.append({"role": "user", "content": results})

- **Both tool shapes:** the computer toolset (`computer_toolset_20260801`: its members are the
  calls' names, each call and result carries `"toolset_name": "computer"`) and the older
  `computer_20251124` tool (one tool named `computer`, the member in `input.action`).
- **One act per turn:** a response's computer calls become one action list, sent with
  `Desktop.act_all` (one act unless it exceeds an act's limits), its `call_id` the first call's id.
- **Results**, one per call, in order: `OK` for an action, the image for `screenshot` and `zoom`,
  the act's screen as an extra image on the last result when the turn didn't end with a
  screenshot, or after the results when the last is an error (the API takes text alone in an
  errored result): `run` returns the next user message's content. Nothing that didn't run says
  `OK`: a call the adapter can't translate fails (the calls before it run), Salsa's refusal of
  the model's mistake fails the turn, and a stale screen or a person's take-over answers every
  call "Not run", with the new screen; so does an act Salsa stopped part-way (the window its rest
  would act in is one its policy holds or forbids), with why, from the first call that didn't run
  in full. A policy denial (or a person's decline) raises: the loop's owner tells the user.
- **The history** is the caller's: the adapter never edits, drops or reorders a message. Old
  screenshots are cleared by the server (`context_management`), which keeps preserved thinking
  valid where client-side pruning wouldn't.
"""

from __future__ import annotations

import math
from dataclasses import dataclass, field
from typing import Any

from .._errors import SalsaError
from ..desktop import Action, Desktop, Screenshot
from ..keys import chord, salsa_key, split_chord
from . import (
    SCROLLS,
    call_id,
    held,
    is_number,
    not_run,
    partly_run,
    plain,
    progress,
    why_not,
)
from . import field as get

TOOLSET = "computer_toolset_20260801"
OLD_TOOL = "computer_20251124"
OLD_TOOL_BETA = "computer-use-2025-11-24"
CLEARING_BETA = "context-management-2025-06-27"
MAX_SIDE = 2000
MAX_VISUAL_TOKENS = 4784
MAX_HOLD_S = 25

HALT = "Not executed: an earlier computer action in this turn failed."
MOUSE_DOWN_NOTE = (
    "OK (Salsa releases the button at the end of this turn: send left_mouse_up in the same turn)"
)
CLICKS = {
    "left_click": ("left", 1),
    "right_click": ("right", 1),
    "middle_click": ("middle", 1),
    "double_click": ("left", 2),
    "triple_click": ("left", 3),
}


class Untranslatable(Exception):
    """A call the adapter can't turn into Salsa's actions; its message says why."""


def image_block(b64: str, media_type: str = "image/png") -> dict[str, Any]:
    """An image block: `media_type` is the image's own (a screenshot's `mime_type`)."""
    return {
        "type": "image",
        "source": {"type": "base64", "media_type": media_type, "data": b64},
    }


def text_block(text: str) -> dict[str, Any]:
    return {"type": "text", "text": text}


def with_screen(results: list[dict[str, Any]], screen: Screenshot) -> None:
    """Adds the act's screen to a turn's `results`: on the last result when it succeeded, else
    after the results, as a block of the user message of its own. The Messages API takes text
    alone in a `tool_result` whose `is_error` is true (a 400: "all content must be type `text`
    if `is_error` is true"), and an image after a message's tool results."""
    block = image_block(screen.b64(), screen.mime_type)
    if results[-1].get("is_error"):
        results.append(block)
    else:
        results[-1]["content"].append(block)


@dataclass
class Call:
    """One computer call: its id, its member, its input, and whether it is the toolset's."""

    id: str
    member: str
    input: dict[str, Any]
    toolset: bool
    actions: list[Action] = field(default_factory=list)
    # After the act: "screenshot", ("zoom", region), "cursor", or None for OK.
    after: Any = None
    note: str | None = None


def computer_calls(content: Any) -> list[Call]:
    """The computer calls in an assistant message's content, in order."""
    calls = []
    for block in content or []:
        if get(block, "type") != "tool_use":
            continue
        raw = plain(get(block, "input")) or {}
        raw = raw if isinstance(raw, dict) else {}
        if get(block, "toolset_name") == "computer":
            calls.append(Call(str(get(block, "id")), str(get(block, "name")), raw, True))
        elif get(block, "name") == "computer":
            rest = {k: v for k, v in raw.items() if k != "action"}
            calls.append(Call(str(get(block, "id")), str(raw.get("action")), rest, False))
    return calls


def _point(value: Any, what: str) -> tuple[int, int]:
    if isinstance(value, (list, tuple)) and len(value) == 2 and all(is_number(v) for v in value):
        return int(value[0]), int(value[1])
    raise Untranslatable(f"{what} must be [x, y] in the screenshot's pixels")


def _modifiers(text: Any) -> list[str]:
    if text is None or text == "":
        return []
    if not isinstance(text, str):
        raise Untranslatable("text must name the modifier keys, such as shift or ctrl+shift")
    return [salsa_key(k) for k in split_chord(text)]


def _seconds(value: Any, what: str, limit: float) -> float:
    if not is_number(value) or value < 0:
        raise Untranslatable(f"{what} must be a number of seconds")
    if value > limit:
        raise Untranslatable(f"{what} is over {limit:g} s")
    return float(value)


def translate(call: Call, image: tuple[int, int]) -> None:
    """Fills `call.actions` and `call.after` from its member and input, or raises
    `Untranslatable`."""
    m, i = call.member, call.input
    if m in CLICKS:
        button, count = CLICKS[m]
        click: Action = {"type": "click", "button": button}
        if count > 1:
            click["count"] = count
        if i.get("coordinate") is not None:
            x, y = _point(i["coordinate"], "coordinate")
            click.update(x=x, y=y)
        call.actions = held(_modifiers(i.get("text")), [click])
    elif m == "left_click_drag":
        start = _point(i.get("start_coordinate"), "start_coordinate")
        end = _point(i.get("coordinate"), "coordinate")
        drag: Action = {
            "type": "drag",
            "path": [{"x": start[0], "y": start[1]}, {"x": end[0], "y": end[1]}],
        }
        call.actions = held(_modifiers(i.get("text")), [drag])
    elif m == "mouse_move":
        x, y = _point(i.get("coordinate"), "coordinate")
        call.actions = [{"type": "move", "x": x, "y": y}]
    elif m in ("left_mouse_down", "left_mouse_up"):
        call.actions = [{"type": "down" if m == "left_mouse_down" else "up", "button": "left"}]
    elif m == "scroll":
        direction = i.get("scroll_direction")
        if direction not in SCROLLS:
            raise Untranslatable("scroll_direction must be up, down, left or right")
        amount = i.get("scroll_amount", 3)
        if not is_number(amount):
            raise Untranslatable("scroll_amount must be a number of wheel clicks")
        n = max(1, min(20, int(amount)))
        sx, sy = SCROLLS[direction]
        scroll: Action = {"type": "scroll", "dx": sx * n, "dy": sy * n}
        if i.get("coordinate") is not None:
            x, y = _point(i["coordinate"], "coordinate")
            scroll.update(x=x, y=y)
        call.actions = held(_modifiers(i.get("text")), [scroll])
    elif m == "type":
        text = i.get("text")
        if not isinstance(text, str):
            raise Untranslatable("text must be the text to type")
        call.actions = [{"type": "type", "text": text}] if text else []
    elif m == "key":
        text = i.get("text")
        if not isinstance(text, str) or not text:
            raise Untranslatable("text must name a key or a chord, such as Return or ctrl+s")
        repeat = i.get("repeat", 1)
        if not isinstance(repeat, int) or isinstance(repeat, bool) or not 1 <= repeat <= 100:
            raise Untranslatable("repeat must be 1 to 100")
        keys = chord(split_chord(text))
        call.actions = [{"type": "key", "keys": keys} for _ in range(repeat)]
    elif m == "hold_key":
        text = i.get("text")
        if not isinstance(text, str) or not text:
            raise Untranslatable("text must name the keys to hold")
        seconds = _seconds(i.get("duration"), "duration", 300)
        if seconds > MAX_HOLD_S:
            raise Untranslatable(
                f"Salsa holds keys for at most {MAX_HOLD_S} s: an act releases what it holds"
            )
        down = [salsa_key(k) for k in split_chord(text)]
        call.actions = held(down, [{"type": "wait", "ms": round(seconds * 1000)}])
    elif m == "wait":
        seconds = _seconds(i.get("duration", 1), "duration", 300)
        call.actions = [{"type": "wait", "ms": round(seconds * 1000)}]
    elif m == "screenshot":
        call.after = "screenshot"
    elif m == "zoom":
        region = i.get("region")
        if not (
            isinstance(region, (list, tuple))
            and len(region) == 4
            and all(is_number(v) for v in region)
        ):
            raise Untranslatable("region must be [x0, y0, x1, y1] in the screenshot's pixels")
        x0, y0, x1, y1 = (int(v) for v in region)
        w, h = image
        if not (0 <= x0 < x1 <= w and 0 <= y0 < y1 <= h):
            raise Untranslatable(
                f"region must lie within the screenshot's {w}x{h} pixels, with x0 < x1 and y0 < y1"
            )
        call.after = ("zoom", (x0, y0, x1 - x0, y1 - y0))
    elif m == "cursor_position":
        call.after = "cursor"
    else:
        raise Untranslatable(f"Salsa's desktop has no computer action {m!r}")


class ClaudeComputer:
    """Claude's computer tool on a Salsa `Desktop`."""

    def __init__(
        self,
        desktop: Desktop,
        *,
        tool: str = TOOLSET,
        clear_tool_results: bool = True,
        keep_tool_uses: int = 3,
        trigger_input_tokens: int = 100_000,
        clear_at_least_tokens: int = 20_000,
    ) -> None:
        if tool not in (TOOLSET, OLD_TOOL):
            raise ValueError(f"tool must be {TOOLSET} or {OLD_TOOL}")
        w, h = desktop.image_size
        if max(w, h) > MAX_SIDE:
            raise ValueError(
                f"the session's {w}x{h} image has a side over {MAX_SIDE} px: open the desktop "
                "with a smaller image"
            )
        tokens = math.ceil(w / 28) * math.ceil(h / 28)
        if tokens > MAX_VISUAL_TOKENS:
            raise ValueError(
                f"the session's {w}x{h} image is {tokens} visual tokens, over {MAX_VISUAL_TOKENS}"
            )
        self.desktop = desktop
        self.tool = tool
        self.clear_tool_results = clear_tool_results
        self.keep_tool_uses = keep_tool_uses
        self.trigger_input_tokens = trigger_input_tokens
        self.clear_at_least_tokens = clear_at_least_tokens
        self.last_outcome = "none"
        """The last `run`'s turn: `ran`, `stale`, `lease_returned`, `stopped` (Salsa ran only
        its first actions: the window changed to one its policy holds or forbids them in),
        `refused` (Salsa refused it, or a call couldn't be translated) or `none` (no computer
        call)."""

    def params(self) -> dict[str, Any]:
        """`tools`, `betas` and (when clearing) `context_management`, for
        `client.beta.messages.create(**params, …)`."""
        betas: list[str] = []
        if self.tool == TOOLSET:
            tools: list[dict[str, Any]] = [{"type": TOOLSET}]
        else:
            w, h = self.desktop.image_size
            tools = [
                {
                    "type": OLD_TOOL,
                    "name": "computer",
                    "display_width_px": w,
                    "display_height_px": h,
                    "enable_zoom": True,
                }
            ]
            betas.append(OLD_TOOL_BETA)
        out: dict[str, Any] = {"tools": tools}
        if self.clear_tool_results:
            betas.append(CLEARING_BETA)
            out["context_management"] = {
                "edits": [
                    {
                        "type": "clear_tool_uses_20250919",
                        "trigger": {"type": "input_tokens", "value": self.trigger_input_tokens},
                        "keep": {"type": "tool_uses", "value": self.keep_tool_uses},
                        "clear_at_least": {
                            "type": "input_tokens",
                            "value": self.clear_at_least_tokens,
                        },
                    }
                ]
            }
        if betas:
            out["betas"] = betas
        return out

    def first_screenshot(self) -> dict[str, Any]:
        """An `image` block of the screen now, for the first user message."""
        shot = self.desktop.screenshot()
        return image_block(shot.b64(), shot.mime_type)

    def run(self, content: Any) -> list[dict[str, Any]]:
        """The next user message's `content`: the `tool_result` blocks answering the computer
        calls in an assistant message's `content`, in order, and, when the last of them is an
        error, the act's screen after them as an `image` block (an errored result holds text
        alone); `[]` when there are no computer calls. Other tools' calls are the caller's: put
        their results before the image, with the others."""
        calls = computer_calls(content)
        self.last_outcome = "none"
        if not calls:
            return []
        failed: tuple[int, str] | None = None
        for n, call in enumerate(calls):
            try:
                translate(call, self.desktop.image_size)
            except Untranslatable as e:
                failed = (n, str(e))
                break
        ran = calls if failed is None else calls[: failed[0]]
        actions = [a for c in ran for a in c.actions]
        for n, call in enumerate(ran):
            if call.member == "left_mouse_down" and not any(
                c.member == "left_mouse_up" for c in ran[n + 1 :]
            ):
                call.note = MOUSE_DOWN_NOTE
        screen: Screenshot | None = None
        if actions:
            sizes = [len(c.actions) for c in ran]
            try:
                outcome = self.desktop.act_all(actions, call_id=call_id(calls[0].id))
            except SalsaError as e:
                if e.code in ("invalid_request", "out_of_bounds"):
                    self.last_outcome = "refused"
                    done = e.ran_actions
                    first = "Salsa refused " + ("the rest of " if done else "")
                    return self._stopped(
                        calls,
                        sizes,
                        done,
                        f"Salsa refused the rest of this turn's actions ({e})",
                        f"{first}this turn's actions: {e}",
                        HALT,
                        failed,
                    )
                raise
            if outcome.status != "ran":
                self.last_outcome = outcome.status
                words = not_run(outcome.status, outcome.stopped)
                why = why_not(outcome.status, outcome.stopped)
                results = self._stopped(
                    calls, sizes, outcome.ran_actions, why, words, words, failed, outcome.screenshot
                )
                if outcome.screenshot is not None:
                    with_screen(results, outcome.screenshot)
                return results
            screen = outcome.screenshot
        self.last_outcome = "ran" if failed is None else "refused"
        results = []
        for call in ran:
            results.append(self._result(call, self._answer(call, screen), False))
        if failed is not None:
            n, why = failed
            results.append(self._result(calls[n], [text_block(why)], True))
            results += [self._result(c, [text_block(HALT)], True) for c in calls[n + 1 :]]
        last_is_screenshot = failed is None and calls[-1].after == "screenshot"
        if screen is not None and not last_is_screenshot:
            with_screen(results, screen)
        return results

    def _answer(self, call: Call, screen: Screenshot | None) -> list[dict[str, Any]]:
        if call.after == "screenshot":
            shot = screen or self.desktop.screenshot()
            return [image_block(shot.b64(), shot.mime_type)]
        if isinstance(call.after, tuple):
            zoom = self.desktop.screenshot(region=call.after[1])
            return [image_block(zoom.b64(), zoom.mime_type)]
        if call.after == "cursor":
            cursor = self.desktop.cursor()
            if cursor is None:
                return [text_block("The pointer's position is unknown: nothing has moved it yet")]
            return [text_block(f"X={cursor[0]}, Y={cursor[1]}")]
        return [text_block(call.note or "OK")]

    def _stopped(
        self,
        calls: list[Call],
        sizes: list[int],
        done: int,
        why: str,
        first: str,
        rest: str,
        failed: tuple[int, str] | None,
        screen: Screenshot | None = None,
    ) -> list[dict[str, Any]]:
        """The results of a turn Salsa stopped, once the first `done` of the actions it was sent
        (`sizes`: each sent call's count, in order) ran in full: a call whose actions all ran is
        answered as it ran, one it stopped inside is told so (`why`), the first that didn't run
        gets `first` and the rest `rest`; a call the adapter couldn't translate (`failed`, never
        sent) keeps its own error, and the calls after it the halt text. Nothing that ran is
        reported as not run, nor the reverse."""
        states = progress(sizes, done) if done else [0] * len(sizes)
        results = []
        told = False
        for n, call in enumerate(calls):
            if failed is not None and n >= failed[0]:
                text = failed[1] if n == failed[0] else HALT
                results.append(self._result(call, [text_block(text)], True))
                continue
            k = states[n] if n < len(states) else 0
            if k is None:
                results.append(self._result(call, self._answer(call, screen), False))
                continue
            text = partly_run(k, sizes[n], why) if k else (rest if told else first)
            told = True
            results.append(self._result(call, [text_block(text)], True))
        return results

    @staticmethod
    def _result(call: Call, content: list[dict[str, Any]], error: bool) -> dict[str, Any]:
        result: dict[str, Any] = {"type": "tool_result", "tool_use_id": call.id, "content": content}
        if error:
            result["is_error"] = True
        if call.toolset:
            result["toolset_name"] = "computer"
        return result
