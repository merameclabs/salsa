"""`SalsaError`: every failure the SDK reports."""

from __future__ import annotations

from typing import Any


class SalsaError(Exception):
    """A failure: the server's error (REST's envelope, an MCP tool error, a JSON-RPC error), the
    agent file's, or the transport's.

    - `code`: the server's code (`policy_denied`, `stale_observation`, …), `protocol` for a
      JSON-RPC error, `unreachable` for a transport failure, `agent_file` for a bad agent file,
      `not_run` when the OpenAI adapter ends a run because a flagged call didn't run in full.
    - `status`: the HTTP status, when there was one.
    - `retryable`, `retry_after` (seconds, from `Retry-After` or the tool error's `retry_after`).
    - `data`: an MCP tool error's `structuredContent`, or REST's error object.
    - `png`: an MCP tool error's image, when it carries one (a stale act's new screen).
    - `ran_actions`: from `Desktop.act_all`, how many of the caller's actions the acts before the
      failing one ran in full (0 when nothing ran).

    `str()` is `CODE: MESSAGE`. It never holds a credential: the SDK builds messages from the
    server's answers and its own words, never from a request's headers.
    """

    def __init__(
        self,
        code: str,
        message: str,
        *,
        status: int | None = None,
        retryable: bool = False,
        retry_after: float | None = None,
        data: dict[str, Any] | None = None,
        png: bytes | None = None,
    ) -> None:
        super().__init__(code, message)
        self.code = code
        self.message = message
        self.status = status
        self.retryable = retryable
        self.retry_after = retry_after
        self.data = data
        self.png = png
        self.ran_actions = 0

    def __str__(self) -> str:
        return f"{self.code}: {self.message}"

    def __repr__(self) -> str:
        return f"SalsaError({self.code!r}, {self.message!r}, status={self.status!r})"
