"""Salsa's Python SDK, as an agent file's principal: `Run`, a task for an agent Salsa runs;
`Desktop`, the desktop session the vendor adapters (`salsa_sdk.adapters`) drive; and beneath them
the whole API, over REST (`Salsa.api`, generated from `api/openapi.json`) and MCP (`Salsa.mcp`).

    from salsa_sdk import Salsa

    with Salsa() as salsa:          # $SALSA_AGENT_FILE, or salsa serve --dev's dev-agent.json
        print(salsa.start_run("Which kernel does this machine run?", target="dev-ssh").result())
"""

from __future__ import annotations

import os
import secrets
from collections.abc import Callable, Collection, Mapping, Sequence
from types import TracebackType
from typing import Any

import httpx

from ._auth import load, locate
from ._errors import SalsaError
from ._http import Transport
from .api import Api, EmbedTicket, RunRequest
from .desktop import ActOutcome, Desktop, Screenshot
from .mcp import Mcp, ToolResult
from .run import WAIT_S, Run, start
from .ticket import ticket_body
from .webhook import read_webhook

__version__ = "0.1.0"

__all__ = [
    "ActOutcome",
    "Api",
    "Desktop",
    "Mcp",
    "Run",
    "Salsa",
    "SalsaError",
    "Screenshot",
    "ToolResult",
    "__version__",
    "read_webhook",
]


class Salsa:
    """A connection to `salsa serve` as an agent file's principal.

    The agent file is found as `salsa exec` finds it: `agent_file`, else `$SALSA_AGENT_FILE`,
    else `dev-agent.json` in `state_dir`, in `$SALSA_STATE_DIR`, in `$XDG_STATE_HOME/salsa`, in
    `~/.local/state/salsa`. A missing or bad one raises `SalsaError("agent_file", …)`. `url`
    overrides the file's. `timeout_s` is each request's read timeout.
    """

    def __init__(
        self,
        agent_file: str | os.PathLike[str] | None = None,
        *,
        state_dir: str | os.PathLike[str] | None = None,
        url: str | None = None,
        timeout_s: float = 60.0,
        transport: httpx.BaseTransport | None = None,
    ) -> None:
        path, dev = locate(agent_file, state_dir)
        agent = load(path, dev, url)
        self._transport = Transport(
            agent, dev=dev, url=url, timeout_s=timeout_s, transport=transport
        )
        self.api = Api(self._transport)
        self.mcp = Mcp(self._transport, __version__)
        # A read that waits for an event ends well within a request's timeout.
        self._wait_s = min(WAIT_S, timeout_s / 2)

    def __repr__(self) -> str:
        return f"Salsa({self._transport!r})"

    @property
    def url(self) -> str:
        """The server's URL."""
        return self._transport.server.url

    @property
    def http_seconds(self) -> float:
        """The wall time spent inside HTTP requests to the server, token requests included."""
        return self._transport.http_seconds

    def start_run(
        self,
        task: str = "",
        *,
        target: str | Sequence[str],
        provider: str | None = None,
        skill: str | None = None,
        inputs: Mapping[str, str] | None = None,
        start_key: str | None = None,
    ) -> Run:
        """Gives an agent `task` on `target` (or on several), and returns its `Run`, started.
        `provider` may be left out when you may use exactly one; `skill` and its `inputs` start
        it from a skill, with or without a task.

        A start whose answer doesn't come is sent again for half a minute, and never starts a
        second run: each has a key. Give a `start_key` of your own (1 to 128 letters, digits,
        `.`, `_`, `:` and `-`) for a program that may be stopped and run again: the same key with
        the same arguments returns the run it started, whatever became of it."""
        body: RunRequest = {}
        if isinstance(target, str):
            body["target"] = target
        else:
            body["targets"] = list(target)
        if task or skill is None:
            body["task"] = task
        if provider is not None:
            body["provider"] = provider
        if skill is not None:
            body["skill"] = skill
        if inputs is not None:
            body["inputs"] = dict(inputs)
        return Run(self.api, start(self.api, body, start_key), wait_s=self._wait_s)

    def run(self, id: str) -> Run:
        """The run `id` of yours, going or ended, from its first event."""
        newest = self.api.run_events(id, after=2**53 - 1)
        return Run(self.api, newest["run"], wait_s=self._wait_s)

    def open_desktop(
        self,
        target: str,
        *,
        image: tuple[int, int] = (1366, 768),
        open_key: str | None = None,
        run_id: str | None = None,
        idle_ttl_ms: int | None = None,
        on_approval: Callable[[dict[str, Any]], None] | None = None,
        on_lease_wait: Callable[[dict[str, Any]], None] | None = None,
        lease_wait_s: float = 3600.0,
    ) -> Desktop:
        """Opens (or reuses, by `open_key`) a desktop session on `target` over MCP. A target
        that isn't a desktop raises `SalsaError("invalid_request", …)`."""
        args: dict[str, Any] = {
            "target": target,
            "open_key": open_key or f"salsa-sdk-{secrets.token_hex(8)}",
            "image": {"width": image[0], "height": image[1]},
        }
        if run_id is not None:
            args["run_id"] = run_id
        if idle_ttl_ms is not None:
            args["idle_ttl_ms"] = idle_ttl_ms
        result = self.mcp.call("session_open", args)
        return Desktop(
            self.mcp,
            result,
            run_id=run_id,
            on_approval=on_approval,
            on_lease_wait=on_lease_wait,
            lease_wait_s=lease_wait_s,
        )

    def ticket(
        self,
        request: object,
        *,
        user: str,
        targets: Collection[str],
        watch: Collection[str] = (),
        role: str | None = None,
        take_over: Collection[str] = (),
    ) -> EmbedTicket:
        """The ticket a page of yours asked for, to show a session (the embedder's guide).

        `request` is what `@salsa/client` or `@salsa/elements` gave the page's `tickets` function,
        and the answer is what that function resolves to. `user` is your user, whom the audit log
        and the recording name; `targets` are those they may open, `watch` the sessions of your
        agents' runs they may watch, and `role`, one of the principal's, limits the ticket to what
        it reaches. `take_over` are sessions they may watch and take over too: the page has the
        keyboard and pointer once you call `api.agent_session_lease(session, {"op":
        "take_over", "viewer": …})` for it. A target or a session not named raises
        `SalsaError` `forbidden`, without asking Salsa."""
        return self.api.embed_ticket(ticket_body(request, user, targets, watch, role, take_over))

    def close(self) -> None:
        self._transport.close()

    def __enter__(self) -> Salsa:
        return self

    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        tb: TracebackType | None,
    ) -> None:
        self.close()
