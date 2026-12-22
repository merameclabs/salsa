"""Thin translations between vendors' computer-use tools and Salsa's `act` and `observe`,
each on a `salsa_sdk.Desktop`:

- `salsa_sdk.adapters.anthropic.ClaudeComputer`: Claude's computer toolset
  (`computer_toolset_20260801`) and the older `computer_20251124` tool.
- `salsa_sdk.adapters.openai.SalsaComputer`, `computer_tool` and `SalsaMCPServer`: the OpenAI
  Agents SDK's `Computer`, and Salsa's shell and file tools as its MCP server.
- `salsa_sdk.adapters.gemini.GeminiComputer`: the Gemini Interactions API's `computer_use` tool in
  its desktop environment.

Each module imports its vendor's SDK only when it needs to: `pip install "./sdk/python[anthropic]"`
(or `[openai]`, `[gemini]`).
"""

from __future__ import annotations

import re
from typing import Any, TypeGuard

from ..desktop import Action

WHY_STALE = "the screen changed since your last screenshot"
WHY_LEASE = "a person took control of the desktop or paused it, and has handed it back"
NOT_RUN_STALE = f"Not run: {WHY_STALE}. This is the screen now."
NOT_RUN_LEASE = f"Not run: {WHY_LEASE}. This is the screen now."
SCROLLS = {"up": (0, -1), "down": (0, 1), "left": (-1, 0), "right": (1, 0)}

_CALL_ID = re.compile(r"[^A-Za-z0-9._:-]")
MAX_CALL_ID = 120


def call_id(raw: Any) -> str | None:
    """A vendor's call id as Salsa's `call_id`: characters outside `[A-Za-z0-9._:-]` as `-`, at
    most 120."""
    if not isinstance(raw, str) or not raw:
        return None
    return _CALL_ID.sub("-", raw)[:MAX_CALL_ID]


def why_not(status: str, stopped: str | None = None) -> str:
    """Why an act didn't run in full, for an outcome's `stale`, `lease_returned` or `stopped`
    (with its `stopped`: the window the rest would act in changed to one Salsa's policy holds or
    forbids it in)."""
    if status == "stale":
        return WHY_STALE
    if status == "stopped":
        return (stopped or "Salsa stopped the act part-way").rstrip(". ")
    return WHY_LEASE


def not_run(status: str, stopped: str | None = None) -> str:
    """What a call that didn't run is told, for an outcome's `stale`, `lease_returned` or
    `stopped` (`why_not`)."""
    return f"Not run: {why_not(status, stopped)}. This is the screen now."


def partly_run(done: int, of: int, why: str) -> str:
    """What a call is told when Salsa ran only its first `done` of `of` actions: a turn split
    over several acts stopped inside it."""
    return (
        f"Partly run: Salsa ran the first {done} of this call's {of} actions, then stopped, "
        f"because {why}. This is the screen now."
    )


def progress(sizes: list[int], ran: int) -> list[int | None]:
    """For calls of `sizes` actions each, in order, of which the first `ran` ran in full: each
    call's count of actions that ran when only part of it ran, `None` when all of it ran (a call
    of no actions counts when every action before it ran), and 0 when none of it ran."""
    out: list[int | None] = []
    start = 0
    for n in sizes:
        if start + n <= ran:
            out.append(None)
        else:
            out.append(max(0, ran - start))
        start += n
    return out


def field(obj: Any, key: str, default: Any = None) -> Any:
    """`obj[key]` for a dict, `obj.key` for an SDK object."""
    if isinstance(obj, dict):
        return obj.get(key, default)
    return getattr(obj, key, default)


def plain(obj: Any) -> Any:
    """An SDK object (a pydantic model) as plain JSON values; dicts and lists through."""
    dump = getattr(obj, "model_dump", None)
    if callable(dump):
        return dump(mode="json", exclude_none=True)
    if isinstance(obj, dict):
        return {k: plain(v) for k, v in obj.items()}
    if isinstance(obj, list):
        return [plain(v) for v in obj]
    return obj


def is_number(value: Any) -> TypeGuard[int | float]:
    """An int or a float, not a bool."""
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def notches(px: int | float) -> int:
    """Pixels of scroll as wheel notches: at least one, at most 20, 0 for 0."""
    if not px:
        return 0
    n = min(20, max(1, round(abs(px) / 100)))
    return n if px > 0 else -n


def held(keys: list[str], actions: list[Action]) -> list[Action]:
    """`actions` with `keys` held: each pressed before, released after in reverse."""
    return (
        [{"type": "key_down", "key": k} for k in keys]
        + actions
        + [{"type": "key_up", "key": k} for k in reversed(keys)]
    )
