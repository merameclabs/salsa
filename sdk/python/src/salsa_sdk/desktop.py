"""`Desktop`, the adapters' desktop session, over MCP.

Only MCP's `act` has what an adapter needs: the step and its stale check, `call_id`, the hold for
a person's confirmation that `model_safety` asks for, and `wait_event` for approvals and the
lease. `act` sends the newest step, and returns what happened:

- `ran`: the act ran; its screen, and the safety checks Salsa acknowledged.
- `stale`: the screen changed since the step's screen, so nothing ran; the new screen.
- `lease_returned`: a person paused the session or took it over, so nothing ran; once they
  handed it back, the screen then. The act isn't sent again: the screen changed.
- `stopped`: Salsa ran the act's first actions, then stopped, with why (`stopped`): the window the
  rest would act in changed to one where Salsa's policy holds or forbids it. Sent again, what
  didn't run is decided as an act of its own (held for a person, or refused).

A held act (`approval_required`) waits for the person's decision and is then sent again, the same
call, once: confirmed, it runs; declined, it raises `policy_denied`.
"""

from __future__ import annotations

import base64
import calendar
import sys
import time
from collections.abc import Callable, Sequence
from dataclasses import dataclass, field
from functools import cached_property
from typing import Any

from ._errors import SalsaError
from .mcp import Mcp, ToolResult

# An act's limits.
MAX_ACTIONS = 32
MAX_WAIT_MS = 25_000
MAX_ONE_WAIT_MS = 10_000
MAX_TYPE = 4_096
# model_safety's bounds, and justification's.
MAX_CHECKS, MAX_CHECK_ID, MAX_CHECK_CODE, MAX_CHECK_MESSAGE = 8, 128, 64, 1000
MAX_JUSTIFICATION = 1000
# How long one wait_event waits; the server caps it at 25 s too.
WAIT_EVENT_MS = 25_000

Action = dict[str, Any]


@dataclass
class Screenshot:
    """A screen seen: the image, its size, the frame, the pointer on it (image pixels) and the
    image's media type. `png` holds the image's bytes: a PNG (`mime_type` `image/png`), or a JPEG
    (`image/jpeg`) when the PNG was over the observation's `max_bytes`. Send `mime_type` with the
    bytes wherever a vendor's API names the image's type."""

    png: bytes = field(repr=False)
    width: int
    height: int
    frame: int | None = None
    cursor: tuple[int, int] | None = None
    mime_type: str = "image/png"

    def b64(self) -> str:
        """The image as base64, encoded once: every result that carries this screen shares it."""
        return self._b64

    @cached_property
    def _b64(self) -> str:
        return base64.b64encode(self.png).decode("ascii")


@dataclass
class ActOutcome:
    """What an act did: `ran`, `stale`, `lease_returned` or `stopped`."""

    status: str
    screenshot: Screenshot | None = None
    acknowledged: list[dict[str, Any]] = field(default_factory=list)
    human_activity: dict[str, Any] | None = None
    ran_actions: int = 0
    """How many of the caller's actions ran in full: all of them when `ran`; with `act_all`'s
    consecutive acts, those of the acts before the one that didn't run; when `stopped`, those
    before the action Salsa stopped at."""
    stopped: str | None = None
    """When `stopped`: why Salsa didn't run the rest of the act (the act result's `stopped`)."""


def _cursor(observation: dict[str, Any] | None) -> tuple[int, int] | None:
    c = observation.get("cursor") if observation else None
    if isinstance(c, dict) and isinstance(c.get("x"), int) and isinstance(c.get("y"), int):
        return (c["x"], c["y"])
    return None


def _screenshot(png: bytes | None, observation: Any) -> Screenshot | None:
    if png is None or not isinstance(observation, dict):
        return None
    image = observation.get("image")
    if not isinstance(image, dict):
        return None
    frame = observation.get("frame")
    mime_type = image.get("mime_type")
    return Screenshot(
        png=png,
        width=int(image.get("width", 0)),
        height=int(image.get("height", 0)),
        frame=frame if isinstance(frame, int) else None,
        cursor=_cursor(observation),
        mime_type=mime_type if isinstance(mime_type, str) else "image/png",
    )


def _rfc3339(text: Any) -> float | None:
    if not isinstance(text, str):
        return None
    try:
        return float(
            calendar.timegm(time.strptime(text.replace("Z", "+0000"), "%Y-%m-%dT%H:%M:%S%z"))
        )
    except ValueError:
        return None


def _default_on_approval(approval: dict[str, Any]) -> None:
    url = approval.get("url") or approval.get("id")
    print(f"Salsa holds this action for a person's confirmation: {url}", file=sys.stderr)


def _wait_ms(action: Action) -> int:
    if action.get("type") == "wait":
        return int(action.get("ms") or 0)
    if action.get("type") == "drag":
        dwell = action.get("dwell_ms")
        points = action.get("path") or []
        return int(50 if dwell is None else dwell) * len(points)
    return 0


def _held(action: Action) -> tuple[str, str] | None:
    """What a `key_down` or `down` presses (a `key_up` or `up` releases): ("key", name) or
    ("button", name)."""
    kind = action.get("type")
    if kind in ("key_down", "key_up"):
        return ("key", str(action.get("key", "")).lower())
    if kind in ("down", "up"):
        return ("button", str(action.get("button") or "left"))
    return None


Piece = tuple[Action, int]
"""An action an act sends, with how many of the caller's actions have run in full once it has."""


def _units(actions: Sequence[Action]) -> list[tuple[list[Piece], int, bool]]:
    """`actions` as the runs no act boundary may cut, in order: (the pieces, the index of the
    caller's action that ends the unit plus one, whether the unit must stay whole). What a
    `key_down` or `down` holds stays in one act up to its release (Salsa releases what an act
    holds at its end), and so does a `type` cut at 4,096 characters; a wait over 10 s becomes
    several waits, which acts may divide."""
    units: list[tuple[list[Piece], int, bool]] = []
    holding: set[tuple[str, str]] = set()
    current: list[Piece] = []
    for i, a in enumerate(actions):
        kind = a.get("type")
        if kind == "wait" and int(a.get("ms") or 0) > MAX_ONE_WAIT_MS:
            pieces, left = [], int(a["ms"])
            while left > 0:
                pieces.append({"type": "wait", "ms": min(left, MAX_ONE_WAIT_MS)})
                left -= MAX_ONE_WAIT_MS
        elif kind == "type" and len(str(a.get("text", ""))) > MAX_TYPE:
            text = str(a["text"])
            pieces = [
                {"type": "type", "text": text[j : j + MAX_TYPE]}
                for j in range(0, len(text), MAX_TYPE)
            ]
        else:
            pieces = [dict(a)]
        # A caller's action has run in full once its last piece has.
        counted = [(p, i + 1 if n == len(pieces) - 1 else i) for n, p in enumerate(pieces)]
        what = _held(a)
        if what is not None and kind in ("key_down", "down"):
            holding.add(what)
        elif what is not None:
            holding.discard(what)
        if holding or current:
            current += counted
            if not holding:
                units.append((current, i + 1, True))
                current = []
        elif kind == "type" and len(pieces) > 1:
            units.append((counted, i + 1, True))
        else:
            units += [([c], c[1], False) for c in counted]
    if current:
        # Held to the end: Salsa releases it at the end of the act that holds the rest.
        units.append((current, len(actions), True))
    return units


def _too_big(pieces: Sequence[Piece]) -> bool:
    return len(pieces) > MAX_ACTIONS or sum(_wait_ms(p) for p, _ in pieces) > MAX_WAIT_MS


def plan_acts(actions: Sequence[Action]) -> list[tuple[list[Action], int]]:
    """`actions` as consecutive acts, in order, each with how many of `actions` have run in full
    once it has: each act at most 32 actions and 25 s of waits, a wait over 10 s as several, a type
    over 4,096 characters as several. No act ends while a key or a button is held, since Salsa
    releases what an act holds at its end, nor inside a cut `type`. Raises `SalsaError`
    (`invalid_request`, nothing sent) when what is held, or one cut `type`, can't fit one act."""
    return [([p for p, _ in part], done) for part, done in _plan(actions)]


def _plan(actions: Sequence[Action]) -> list[tuple[list[Piece], int]]:
    """`plan_acts`, each act's actions with how many of `actions` have run in full once each
    has: what an act that Salsa stopped part-way ran of the caller's."""
    acts: list[tuple[list[Piece], int]] = []
    current: list[Piece] = []
    done = 0
    for pieces, ends, whole in _units(actions):
        if whole and len(pieces) > 1 and _too_big(pieces):
            raise SalsaError(
                "invalid_request",
                "keys or buttons are held, or text typed, across more than one act takes "
                f"({MAX_ACTIONS} actions, {MAX_WAIT_MS // 1000} s of waits, "
                f"{MAX_ACTIONS * MAX_TYPE} characters): Salsa releases what an act holds at its "
                "end, so hold them across fewer actions",
            )
        if current and _too_big(current + pieces):
            acts.append((current, done))
            current = []
        current += pieces
        done = ends
    if current:
        acts.append((current, done))
    return acts


def split_actions(actions: Sequence[Action]) -> list[list[Action]]:
    """Actions as consecutive acts' lists, in order (`plan_acts`, without the counts)."""
    return [part for part, _ in plan_acts(actions)]


class Desktop:
    """A desktop session over MCP: `handle`, `step`, `image_size`, `screenshot()`, `act()`,
    `act_all()`, `cursor()` and `close()`."""

    def __init__(
        self,
        mcp: Mcp,
        opened: ToolResult,
        *,
        run_id: str | None = None,
        on_approval: Callable[[dict[str, Any]], None] | None = None,
        on_lease_wait: Callable[[dict[str, Any]], None] | None = None,
        lease_wait_s: float = 3600.0,
    ) -> None:
        sc = opened.structured
        self._mcp = mcp
        self.handle: str = str(sc.get("handle"))
        self.run_id = run_id
        self.on_approval = on_approval or _default_on_approval
        self.on_lease_wait = on_lease_wait
        self.lease_wait_s = lease_wait_s
        self.step: str | None = None
        self._observation: dict[str, Any] | None = None
        self.image_size: tuple[int, int] = (0, 0)
        self.last: Screenshot | None = None
        observation = sc.get("observation")
        if not isinstance(observation, dict) or opened.png is None:
            try:
                self.close()
            except SalsaError:
                pass
            raise SalsaError(
                "invalid_request",
                f"the target {sc.get('target')!r} isn't a desktop: its session has no screen",
            )
        self._saw(sc, opened.png)

    def __repr__(self) -> str:
        return f"Desktop(handle={self.handle!r}, step={self.step!r}, image_size={self.image_size})"

    # -- state ----------------------------------------------------------------------------------

    def _saw(self, sc: dict[str, Any], png: bytes | None) -> Screenshot | None:
        """Takes a result's step, and its observation when it has one."""
        step = sc.get("step")
        if isinstance(step, str):
            self.step = step
        observation = sc.get("observation")
        if not isinstance(observation, dict):
            return None
        self._observation = observation
        image = observation.get("image")
        region = observation.get("region")
        shot = _screenshot(png, observation)
        if isinstance(image, dict) and region is None:
            self.image_size = (int(image.get("width", 0)), int(image.get("height", 0)))
            if shot is not None:
                self.last = shot
        return shot

    def _args(self, **more: Any) -> dict[str, Any]:
        args: dict[str, Any] = {"handle": self.handle}
        if self.run_id is not None:
            args["run_id"] = self.run_id
        args.update({k: v for k, v in more.items() if v is not None})
        return args

    def cursor(self) -> tuple[int, int] | None:
        """The pointer on the newest whole-screen image, as Salsa last sent it."""
        return _cursor(self._observation)

    # -- observe --------------------------------------------------------------------------------

    def screenshot(
        self, region: tuple[int, int, int, int] | None = None, *, max_bytes: int | None = None
    ) -> Screenshot:
        """The screen now, in image pixels; `region` is `(x, y, width, height)` of the image.
        `max_bytes` (16,384 to 3,145,728; Salsa's default the most) caps the image: a PNG over it
        comes as a JPEG (`mime_type` `image/jpeg`), and an image over it as a JPEG too raises
        `protocol` (Salsa left it out)."""
        args = self._args(space="image", max_bytes=max_bytes)
        if region is not None:
            x, y, w, h = region
            args["region"] = {"x": x, "y": y, "width": w, "height": h}
        result = self._mcp.call("observe", args)
        # observe's structuredContent is the observation itself, with the step.
        sc = result.structured
        shot = self._saw({"step": sc.get("step"), "observation": sc}, result.png)
        if shot is None:
            raise SalsaError("protocol", "observe returned no image")
        return shot

    # -- act ------------------------------------------------------------------------------------

    def act(
        self,
        actions: Sequence[Action],
        *,
        space: str = "image",
        call_id: str | None = None,
        model_safety: list[dict[str, Any]] | None = None,
        justification: str | None = None,
        screenshot: bool = True,
    ) -> ActOutcome:
        """One act, at the newest step."""
        args = self._args(
            actions=list(actions),
            space=space,
            step=self.step,
            call_id=call_id,
            model_safety=model_safety or None,
            justification=justification,
        )
        args["return"] = "screenshot" if screenshot else "none"
        try:
            return self._ran(self._mcp.call("act", args), len(args["actions"]))
        except SalsaError as e:
            if e.code != "approval_required":
                return self._refused(e)
            error = e
        # Held for a person: wait for the decision, then the same call once.
        approval = (error.data or {}).get("approval")
        approval = approval if isinstance(approval, dict) else {}
        self.on_approval(approval)
        self._wait_approval(approval)
        try:
            return self._ran(self._mcp.call("act", args), len(args["actions"]))
        except SalsaError as e:
            if e.code == "approval_required":
                raise
            return self._refused(e)

    def _ran(self, result: ToolResult, actions: int) -> ActOutcome:
        sc = result.structured
        shot = self._saw(sc, result.png)
        acknowledged = sc.get("acknowledged")
        outcome = ActOutcome(
            "ran",
            shot,
            [a for a in acknowledged if isinstance(a, dict)]
            if isinstance(acknowledged, list)
            else [],
            ran_actions=actions,
        )
        stopped = sc.get("stopped")
        if isinstance(stopped, str):
            # Salsa ran the act's first `actions` of them, and decided the rest not to run.
            ran = sc.get("actions")
            outcome.status = "stopped"
            outcome.stopped = stopped
            outcome.ran_actions = min(max(ran, 0), actions) if isinstance(ran, int) else 0
        return outcome

    def _refused(self, e: SalsaError) -> ActOutcome:
        data = e.data or {}
        if e.code == "stale_observation":
            shot = self._saw(data, e.png)
            if not isinstance(data.get("step"), str) or shot is None:
                shot = self.screenshot()
            return ActOutcome("stale", shot)
        if e.code in ("paused", "control_revoked"):
            return self._wait_lease(e)
        raise e

    def _wait_approval(self, approval: dict[str, Any]) -> None:
        ident = approval.get("id")
        if not isinstance(ident, str):
            raise SalsaError("protocol", "approval_required named no approval")
        until = _rfc3339(approval.get("expires_at"))
        while True:
            result = self._mcp.call(
                "wait_event", self._args(approval_id=ident, timeout_ms=WAIT_EVENT_MS)
            )
            if result.structured.get("event") == "approval_decided":
                return
            if until is not None and time.time() >= until:
                return

    def _wait_lease(self, error: SalsaError) -> ActOutcome:
        if self.on_lease_wait is not None:
            self.on_lease_wait(error.data or {"code": error.code})
        deadline = time.monotonic() + self.lease_wait_s
        while True:
            left_ms = int((deadline - time.monotonic()) * 1000)
            if left_ms <= 0:
                raise error
            result = self._mcp.call(
                "wait_event", self._args(timeout_ms=min(WAIT_EVENT_MS, left_ms))
            )
            sc = result.structured
            if sc.get("event") == "lease_returned":
                shot = self._saw(sc, result.png)
                if shot is None:
                    shot = self.screenshot()
                activity = sc.get("human_activity")
                return ActOutcome(
                    "lease_returned",
                    shot,
                    human_activity=activity if isinstance(activity, dict) else None,
                )

    def act_all(
        self,
        actions: Sequence[Action],
        *,
        space: str = "image",
        call_id: str | None = None,
        model_safety: list[dict[str, Any]] | None = None,
        justification: str | None = None,
        screenshot: bool = True,
    ) -> ActOutcome:
        """`actions` as one act, or as consecutive acts when they exceed an act's limits
        (`plan_acts`: no act ends while a key or a button is held): each act's `call_id` is
        `call_id` with `.0`, `.1`, … appended, only the last returns the screen, and the first that
        doesn't run, or that Salsa `stopped` part-way, ends the run (its outcome is the result,
        with `ran_actions` the caller's actions that ran in full: the acts' before it, and when
        stopped, its own before the stop, with the screen now). Each act carries `model_safety`
        and `justification`, so a person confirms every part. With no actions but
        `model_safety`, one act of a 0 ms wait holds the checks for a person's confirmation.

        A `SalsaError` from an act after the first carries `ran_actions` too: what the acts before
        it ran. One from the first, or from `plan_acts`, carries 0: nothing ran."""
        acts = _plan(actions)
        if not acts and model_safety:
            acts = [([({"type": "wait", "ms": 0}, 0)], 0)]
        if len(acts) == 1:
            outcome = self.act(
                [p for p, _ in acts[0][0]],
                space=space,
                call_id=call_id,
                model_safety=model_safety,
                justification=justification,
                screenshot=screenshot,
            )
            if outcome.status == "stopped":
                return self._stopped(outcome, acts[0][0], 0, screenshot)
            outcome.ran_actions = len(actions) if outcome.status == "ran" else 0
            return outcome
        outcome = ActOutcome("ran")
        acknowledged: list[dict[str, Any]] = []
        done = 0
        for i, (part, ends) in enumerate(acts):
            last = i == len(acts) - 1
            try:
                outcome = self.act(
                    [p for p, _ in part],
                    space=space,
                    call_id=None if call_id is None else f"{call_id}.{i}",
                    model_safety=model_safety,
                    justification=justification,
                    screenshot=screenshot and last,
                )
            except SalsaError as e:
                e.ran_actions = done
                raise
            acknowledged += [a for a in outcome.acknowledged if a not in acknowledged]
            if outcome.status == "stopped":
                outcome.acknowledged = acknowledged
                return self._stopped(outcome, part, done, screenshot)
            if outcome.status != "ran":
                outcome.ran_actions = done
                return outcome
            done = ends
        outcome.acknowledged = acknowledged
        outcome.ran_actions = done
        return outcome

    def _stopped(
        self, outcome: ActOutcome, part: list[Piece], before: int, screenshot: bool
    ) -> ActOutcome:
        """An act of `act_all`'s that Salsa stopped once its first `outcome.ran_actions` had run:
        the caller's actions that ran in full (`before` of them before this act), and the screen
        now when the act returned none."""
        k = outcome.ran_actions
        outcome.ran_actions = part[k - 1][1] if k > 0 else before
        if screenshot and outcome.screenshot is None:
            outcome.screenshot = self.screenshot()
        return outcome

    def close(self) -> None:
        """Closes the session."""
        self._mcp.call("session_close", {"handle": self.handle})
