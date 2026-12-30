"""The MCP client: Salsa's `/mcp`, stateless MCP 2026-07-28, one JSON-RPC
message per HTTPS request, with the same DPoP auth as REST.

Every request carries `MCP-Protocol-Version`, `Mcp-Method`, and for `tools/call` `Mcp-Name` and
`Mcp-Param-Handle` (when the arguments name a handle), and `params._meta` with the protocol
version, empty client capabilities (no elicitation, so a held act answers `approval_required`),
and the client's name. No call has a `progressToken`, so every answer is JSON.
"""

from __future__ import annotations

import base64
import itertools
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any

from ._errors import SalsaError
from ._http import one_line

if TYPE_CHECKING:
    from ._http import Transport

PROTOCOL_VERSION = "2026-07-28"
CLIENT_NAME = "salsa-sdk-python"
# The most bytes one `fs_read` gives.
MAX_READ = 1_048_576


@dataclass
class ToolResult:
    """A successful `tools/call`: its `structuredContent`, its text line, its image's bytes (a
    PNG, or a JPEG: the content item's `mimeType` and the observation's `image.mime_type` say
    which) and whether it was the first answer after the session resumed."""

    structured: dict[str, Any]
    text: str
    png: bytes | None = field(default=None, repr=False)
    resumed: bool = False
    content: list[dict[str, Any]] = field(default_factory=list, repr=False)


def _png_of(content: list[Any]) -> bytes | None:
    for block in content:
        if isinstance(block, dict) and block.get("type") == "image":
            data = block.get("data")
            if isinstance(data, str):
                try:
                    return base64.b64decode(data)
                except ValueError:
                    return None
    return None


def _text_of(content: list[Any]) -> str:
    return "\n".join(
        str(b.get("text", "")) for b in content if isinstance(b, dict) and b.get("type") == "text"
    )


class Mcp:
    """Salsa's MCP tools, called as the agent file's principal."""

    def __init__(self, transport: Transport, version: str) -> None:
        self._transport = transport
        self._version = version
        self._ids = itertools.count(1)

    def __repr__(self) -> str:
        return f"Mcp({self._transport!r})"

    def _meta(self) -> dict[str, Any]:
        return {
            "io.modelcontextprotocol/protocolVersion": PROTOCOL_VERSION,
            "salsa/structuredContent": True,
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": {"name": CLIENT_NAME, "version": self._version},
        }

    def request(
        self,
        method: str,
        params: dict[str, Any],
        *,
        headers: dict[str, str] | None = None,
        timeout_s: float | None = None,
    ) -> dict[str, Any]:
        """One JSON-RPC request: its `result`, or a `SalsaError` (`protocol` for a JSON-RPC
        error)."""
        body = {
            "jsonrpc": "2.0",
            "id": next(self._ids),
            "method": method,
            "params": {**params, "_meta": self._meta()},
        }
        send = {
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": PROTOCOL_VERSION,
            "Mcp-Method": method,
            **(headers or {}),
        }
        response = self._transport.request(
            "POST", "/mcp", json=body, headers=send, timeout_s=timeout_s
        )
        try:
            message = response.json()
        except ValueError:
            message = None
        if not isinstance(message, dict):
            raise SalsaError(
                "protocol",
                f"the MCP answer (HTTP {response.status_code}) isn't a JSON-RPC message: "
                f"{one_line(response.text, 200)}",
                status=response.status_code,
            )
        error = message.get("error")
        if isinstance(error, dict):
            raise SalsaError(
                "protocol",
                f"{error.get('code')}: {one_line(str(error.get('message', '')))}",
                status=response.status_code,
                data=error,
            )
        result = message.get("result")
        if not isinstance(result, dict):
            raise SalsaError(
                "protocol",
                f"the MCP answer (HTTP {response.status_code}) has no result",
                status=response.status_code,
            )
        return result

    def discover(self) -> dict[str, Any]:
        """`server/discover`."""
        return self.request("server/discover", {})

    def list_tools(self) -> list[dict[str, Any]]:
        """`tools/list`'s tools."""
        tools = self.request("tools/list", {}).get("tools")
        return [t for t in tools if isinstance(t, dict)] if isinstance(tools, list) else []

    def call_raw(
        self, tool: str, arguments: dict[str, Any], *, timeout_s: float | None = None
    ) -> dict[str, Any]:
        """`tools/call`: its result as Salsa sent it (`content`, `structuredContent`, `isError`),
        a tool error included."""
        headers = {"Mcp-Name": tool}
        handle = arguments.get("handle")
        if isinstance(handle, str):
            headers["Mcp-Param-Handle"] = handle
        return self.request(
            "tools/call",
            {"name": tool, "arguments": arguments},
            headers=headers,
            timeout_s=timeout_s,
        )

    def call(
        self, tool: str, arguments: dict[str, Any], *, timeout_s: float | None = None
    ) -> ToolResult:
        """`tools/call`: the result, or its tool error raised as `SalsaError` (`data` its
        `structuredContent`, `png` its image). An `fs_read` with no `limit` asks for as much as one
        call gives, 1 MiB (/mcp's own default is 20,000 bytes); `truncated` says if it goes on."""
        if tool == "fs_read":
            arguments = {"limit": MAX_READ, **arguments}
        result = self.call_raw(tool, arguments, timeout_s=timeout_s)
        content = result.get("content")
        content = content if isinstance(content, list) else []
        structured = result.get("structuredContent")
        structured = structured if isinstance(structured, dict) else {}
        text = _text_of(content)
        png = _png_of(content)
        if result.get("isError"):
            code = structured.get("code")
            after = structured.get("retry_after")
            raise SalsaError(
                code if isinstance(code, str) else "tool_error",
                str(structured.get("message") or text),
                retryable=bool(structured.get("retryable", False)),
                retry_after=float(after) if isinstance(after, (int, float)) else None,
                data=structured,
                png=png,
            )
        return ToolResult(
            structured=structured,
            text=text,
            png=png,
            resumed=structured.get("resumed") is True,
            content=content,
        )
