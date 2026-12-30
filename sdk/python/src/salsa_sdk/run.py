"""`Run`, a task given to an agent that Salsa runs: started with `Salsa.start_run`, followed,
answered, and its result collected.

The agent works on the server, whatever becomes of this program: `Salsa.run(id)` finds a run again.
A `Run` reads each event once, in order, whichever of `events` and `result` reads it, and reads
again by itself after a failure that may pass (the network, a restarting server, a rate limit).
"""

from __future__ import annotations

import secrets
import time
from collections.abc import Callable, Iterator
from functools import partial
from typing import TYPE_CHECKING, Any, Literal, cast

from ._errors import SalsaError
from .api import Run as RunInfo

if TYPE_CHECKING:
    from .api import Api, RunEvent, RunRequest

ENDED = frozenset({"done", "failed", "stopped", "budget", "killed"})
# How long one read waits for a new event; the server's most.
WAIT_S = 25.0
# Reads that keep failing are tried again for this long, at most RETRY_MAX_S apart.
RETRY_FOR_S = 300.0
RETRY_MAX_S = 10.0
# A start whose answer didn't come is sent again for this long (and once at least), with its key.
START_FOR_S = 30.0


def start(api: Api, body: RunRequest, start_key: str | None) -> RunInfo:
    """`run_create` of `body`, sent again when no answer came, the server failed on the way or it
    couldn't then: always with one key, so that however many arrive, they start one run."""
    keyed: RunRequest = {**body, "start_key": start_key or f"salsa-sdk-{secrets.token_hex(16)}"}
    began = time.monotonic()
    unanswered: SalsaError | None = None
    pause = 1.0
    tries = 0
    while True:
        tries += 1
        try:
            return api.run_create(keyed)
        except SalsaError as e:
            status = e.status or 0
            if status == 400 and _refuses_key(e):
                # A server from before keys, which started nothing now. Without a key nothing says
                # whether an earlier try did, so only a first one is sent again.
                if unanswered is not None:
                    raise unanswered from None
                if start_key is not None:
                    raise
                return api.run_create(body)
            if not (e.code == "unreachable" or status >= 500):
                raise
            if e.code == "unreachable" or status != 503:
                unanswered = e
            if tries > 1 and time.monotonic() - began > START_FOR_S:
                raise
            time.sleep(max(pause, e.retry_after or 0.0))
            pause = min(2 * pause, RETRY_MAX_S)


def _refuses_key(e: SalsaError) -> bool:
    """Whether a 400 is a server's that doesn't know `start_key`."""
    errors = (e.data or {}).get("errors")
    return isinstance(errors, list) and any(
        isinstance(f, dict)
        and f.get("name") == "/start_key"
        and "isn't a member" in str(f.get("detail"))
        for f in errors
    )


class Run:
    """An agent's run on a task. `info` is the run as last read (the API's `Run`)."""

    def __init__(self, api: Api, info: RunInfo, *, wait_s: float = WAIT_S) -> None:
        self.info = info
        self._api = api
        self._wait_s = min(wait_s, WAIT_S)
        self._after: int | None = None
        # The newest `asking` event, and the newest one answered here.
        self._asked = self._answered = -1
        # The words of each confirmation seen, and those decided here.
        self._held: dict[str, str] = {}
        # Those whose event doesn't say all that the action does.
        self._more: set[str] = set()
        self._decided: set[str] = set()

    def __repr__(self) -> str:
        return f"Run({self.id!r}, state={self.state!r})"

    @property
    def id(self) -> str:
        """Its id, `ru-…`: `Salsa.run` finds it again by it."""
        return self.info["id"]

    @property
    def state(self) -> str:
        """Its state as last read: `starting`, `running`, `waiting` (for a confirmation), `asking`
        (for your reply), `sleeping`, `retrying`, or how it ended: `done`, `failed`, `stopped`,
        `budget` or `killed`."""
        return self.info["state"]

    @property
    def ended(self) -> bool:
        return self.state in ENDED

    @property
    def question(self) -> str | None:
        """While it is `asking`: what the agent said, which waits for your reply."""
        return self.info["answer"]

    # -- following ------------------------------------------------------------------------------

    def _read(self, deadline: float | None) -> list[RunEvent]:
        """The events since the last read, waiting for one; `info` as it is now."""
        failing_since: float | None = None
        pause = 1.0
        while True:
            now = time.monotonic()
            left = self._wait_s if deadline is None else min(self._wait_s, deadline - now)
            if left <= 0:
                raise SalsaError(
                    "timeout", f"run {self.id} is still {self.state}: it goes on", retryable=True
                )
            try:
                read = self._api.run_events(self.id, after=self._after, wait_ms=int(left * 1000))
            except SalsaError as e:
                if not (e.retryable or (e.status or 0) >= 500):
                    raise
                now = time.monotonic()
                failing_since = failing_since or now
                if now - failing_since > RETRY_FOR_S:
                    raise
                nap = max(pause, e.retry_after or 0.0)
                time.sleep(nap if deadline is None else max(0.0, min(nap, deadline - now)))
                pause = min(2 * pause, RETRY_MAX_S)
                continue
            self.info = read["run"]
            for event in read["events"]:
                self._after = event["seq"]
                if event["kind"] == "asking":
                    self._asked = event["seq"]
                elif event["kind"] == "confirmation":
                    approval = str(event["detail"].get("approval"))
                    self._held[approval] = event["text"]
                    if event["detail"].get("cut") or event["detail"].get("more"):
                        self._more.add(approval)
            return read["events"]

    def events(self, *, timeout_s: float | None = None) -> Iterator[RunEvent]:
        """What happens in the run, as it happens, until it ends: each event's `kind`, `text` and
        `detail`. An `asking` waits for `reply`, a `confirmation` for `confirm` or `decline`."""
        deadline = None if timeout_s is None else time.monotonic() + timeout_s
        while True:
            events = self._read(deadline)
            yield from events
            if self.ended and not events:
                return

    def result(
        self,
        *,
        on_question: Callable[[str], str | None] | None = None,
        on_confirmation: Callable[[str], bool] | None = None,
        on_event: Callable[[RunEvent], object] | None = None,
        timeout_s: float | None = None,
    ) -> str:
        """Waits for the run to end, and returns what the agent says it did.

        - `on_question(text)` answers the agent when it speaks to you and waits: return your
          reply, or None to take what it said as the result.
        - `on_confirmation(text)` decides an action the policy holds: True lets it run, once.
          `text` is all that it does (what a file gets, a command's environment), which may hold
          a secret.
        - `on_event(event)` hears each event.

        A run that ends any other way than done raises `SalsaError` `run_failed`, `run_stopped`,
        `run_budget` or `run_killed`, with why. One that waits for what no handler answers raises
        `needs_reply` or `needs_decision` with the words, and after `timeout_s`, `timeout`: the run
        goes on, and `result` may be called again."""
        deadline = None if timeout_s is None else time.monotonic() + timeout_s
        while True:
            events = self._read(deadline)
            for event in events:
                if on_event is not None:
                    on_event(event)
            if self.ended and not events:
                break
            waiting = self.info["waiting"]
            if self.state == "asking" and self._asked > self._answered:
                question = self.question or ""
                if on_question is None:
                    raise SalsaError(
                        "needs_reply",
                        f"the agent waits for your reply (reply(), or on_question): {question}",
                        data=cast("dict[str, Any]", self.info),
                    )
                asked, reply = self._asked, on_question(question)
                self._unless_stale(self.done if reply is None else partial(self.reply, reply))
                self._answered = asked
            elif self.state == "waiting" and waiting and waiting not in self._decided:
                held = self._whole(waiting)
                if held is None:  # decided elsewhere since
                    self._decided.add(waiting)
                    continue
                if on_confirmation is None:
                    raise SalsaError(
                        "needs_decision",
                        f"an action waits for your decision (confirm({waiting}) or "
                        f"decline({waiting}), or on_confirmation): {held}",
                        data=cast("dict[str, Any]", self.info),
                    )
                decide = self.confirm if on_confirmation(held) else self.decline
                self._unless_stale(partial(decide, waiting))
                self._decided.add(waiting)
        summary = self.info["summary"] or ""
        if self.state != "done":
            raise SalsaError(f"run_{self.state}", summary, data=cast("dict[str, Any]", self.info))
        return summary

    def _whole(self, approval: str) -> str | None:
        """All that the held action does, in words; None for one that is gone. Its event leaves out
        what may be a secret or is long, so that is asked for: no one decides on part of it."""
        if approval in self._more:
            try:
                self._held[approval] = self._api.run_confirmation(self.id, approval)["text"]
            except SalsaError as e:
                if e.code != "not_found":
                    raise
                return None
            self._more.discard(approval)
        return self._held.get(approval, "")

    def _unless_stale(self, act: Callable[[], object]) -> None:
        """`act`, or nothing when it came too late: someone else answered, or the run ended (whose
        confirmations are gone: `not_found`)."""
        try:
            act()
        except SalsaError as e:
            if e.code not in ("stale", "not_found"):
                raise

    # -- directing ------------------------------------------------------------------------------

    def reply(self, text: str) -> None:
        """Says something to the agent: the answer it asked for or, at any time, a new direction."""
        asked = self._asked
        self._api.run_message(self.id, {"text": text})
        self._answered = asked

    def confirm(self, shown: RunEvent | str) -> None:
        """Lets a held action run, once: the one of the `confirmation` event that was shown, or of
        its id (`ap-…`: `info["waiting"]`, read when it was shown). Another action that waits by
        now stays held; one decided or gone since raises `stale` or `not_found`."""
        self._decide(shown, "confirm")

    def decline(self, shown: RunEvent | str) -> None:
        """Refuses a held action, named as `confirm` names it; the agent hears that you declined,
        and goes on."""
        self._decide(shown, "decline")

    def _decide(self, shown: RunEvent | str, decision: Literal["confirm", "decline"]) -> None:
        approval = shown if isinstance(shown, str) else str(shown["detail"].get("approval"))
        self._api.run_decide(self.id, approval, {"decision": decision})
        self._decided.add(approval)

    def done(self) -> None:
        """Ends a run that is `asking`: what it said is its result."""
        self.info = self._api.run_done(self.id)

    def wake(self) -> None:
        """Ends the wait of a run that is `sleeping`: it looks now."""
        self.info = self._api.run_wake(self.id)

    def stop(self) -> None:
        """Stops the run, wherever it is."""
        self.info = self._api.run_stop(self.id)
