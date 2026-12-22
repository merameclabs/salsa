"""Salsa's Python SDK: the agent API as an agent file's principal, over REST
(`Salsa.api`, generated from `api/openapi.json`) and MCP (`Salsa.mcp`), and `Desktop`, the
desktop session the vendor adapters (`salsa_sdk.adapters`) drive.

    from salsa_sdk import Salsa

    with Salsa() as salsa:          # $SALSA_AGENT_FILE, or salsa serve --dev's dev-agent.json
        desk = salsa.open_desktop("dev-vnc")
"""

from __future__ import annotations

import os
import secrets
from collections.abc import Callable
from types import TracebackType
from typing import Any

import httpx

from ._auth import load, locate
from ._errors import SalsaError
from ._http import Transport
from .api import Api
from .desktop import ActOutcome, Desktop, Screenshot
from .mcp import Mcp, ToolResult

__version__ = "0.1.0"

__all__ = [
    "ActOutcome",
    "Api",
    "Desktop",
    "Mcp",
    "Salsa",
    "SalsaError",
    "Screenshot",
    "ToolResult",
    "__version__",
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
