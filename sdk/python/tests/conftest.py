"""Shared fixtures: an agent file with a fresh key, and `FakeSalsa`, a scripted `salsa serve` behind
an `httpx.MockTransport` (token endpoint, `/mcp` and `/api/v1`)."""

from __future__ import annotations

import base64
import functools
import json
import os
import re
import struct
import zlib
from collections.abc import Callable
from pathlib import Path
from typing import Any

import httpx
import pytest
from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric import ec

from salsa_sdk import Salsa

URL = "https://127.0.0.1:8443"


@functools.cache
def png(width: int = 4, height: int = 3, shade: int = 0) -> bytes:
    """A tiny valid RGB PNG of `width` × `height`. Made once for each size and shade: a
    desktop's 1365 × 768 took 11 ms to compress, at each act of every test (a third of the SDK
    tests' time)."""
    row = b"\x00" + bytes([shade, shade, shade]) * width
    raw = row * height

    def chunk(kind: bytes, body: bytes) -> bytes:
        return (
            struct.pack(">I", len(body))
            + kind
            + body
            + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
        )

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


def write_key(path: Path, curve: ec.EllipticCurve | None = None, mode: int = 0o600) -> None:
    key = ec.generate_private_key(curve or ec.SECP256R1())
    pem = key.private_bytes(
        serialization.Encoding.PEM,
        serialization.PrivateFormat.PKCS8,
        serialization.NoEncryption(),
    )
    path.write_bytes(pem)
    os.chmod(path, mode)


def write_agent(
    directory: Path,
    name: str = "agent.json",
    *,
    url: str = URL,
    principal: str = "dev",
    key_file: str = "key.pem",
    extra: dict[str, Any] | None = None,
) -> Path:
    directory.mkdir(parents=True, exist_ok=True)
    write_key(directory / key_file)
    doc: dict[str, Any] = {"url": url, "principal": principal, "key_file": key_file}
    doc.update(extra or {})
    path = directory / name
    path.write_text(json.dumps(doc))
    return path


@pytest.fixture
def agent_file(tmp_path: Path) -> Path:
    return write_agent(tmp_path / "agent")


# A JPEG's first bytes, which stand for the image Salsa sends when a screen's PNG is over the
# observation's max_bytes (the fake desktop's PNG counts as PLAYED_PNG_BYTES).
JPEG = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9"
PLAYED_PNG_BYTES = 20_000


def mime_of(image: bytes) -> str:
    """An image's media type, by its first bytes."""
    return "image/jpeg" if image.startswith(b"\xff\xd8\xff") else "image/png"


def observation(
    width: int = 1365,
    height: int = 768,
    frame: int = 1,
    mime_type: str = "image/png",
    **more: Any,
) -> dict[str, Any]:
    obs: dict[str, Any] = {
        "frame": frame,
        "screen": {"width": 1920, "height": 1080},
        "image": {"width": width, "height": height, "mime_type": mime_type},
        "omitted": False,
        "region": None,
        "cursor": None,
        "age_ms": 0,
        "silent_ms": None,
        "settle": None,
        "events": [],
        "active_regions": [],
    }
    obs.update(more)
    return obs


class ToolError(Exception):
    """Raised by a scripted tool: answered as an MCP tool error."""

    def __init__(self, sc: dict[str, Any], image: bytes | None = None) -> None:
        super().__init__(sc.get("code"))
        self.sc = sc
        self.image = image


Tool = Callable[[dict[str, Any]], "dict[str, Any] | tuple[dict[str, Any], bytes]"]


class FakeSalsa:
    """A scripted server. `tools[name](arguments)` answers `tools/call` (a structuredContent, or
    (structuredContent, png)); raising `ToolError` answers a tool error. `rest(request)` answers
    `/api/v1`. Every request is in `requests`; token requests are counted in `tokens`."""

    def __init__(self) -> None:
        self.requests: list[httpx.Request] = []
        self.tokens = 0
        self.expires_in = 600
        self.tools: dict[str, Tool] = {}
        self.calls: list[tuple[str, dict[str, Any]]] = []
        self.rest: Callable[[httpx.Request], httpx.Response] = lambda r: httpx.Response(
            200, json={}
        )
        # A queue of (status, www-authenticate) answers to send before the next request runs.
        self.unauthorized: list[str] = []
        self.next_token = 0

    def handler(self, request: httpx.Request) -> httpx.Response:
        self.requests.append(request)
        path = request.url.path
        if path == "/oauth/token":
            self.tokens += 1
            self.next_token += 1
            return httpx.Response(
                200,
                json={
                    "access_token": f"tok-{self.next_token}",
                    "token_type": "DPoP",
                    "expires_in": self.expires_in,
                },
            )
        if self.unauthorized:
            challenge = self.unauthorized.pop(0)
            return httpx.Response(
                401,
                headers={"WWW-Authenticate": challenge},
                json={
                    "error": {
                        "code": "unauthenticated",
                        "message": "the access token is not valid",
                        "retryable": False,
                    }
                },
            )
        if path == "/mcp":
            return self.mcp(request)
        return self.rest(request)

    def mcp(self, request: httpx.Request) -> httpx.Response:
        msg = json.loads(request.content)
        method = msg["method"]
        if method == "tools/list":
            schema = {"type": "object", "properties": {}}
            result: dict[str, Any] = {
                "tools": [{"name": n, "description": n, "inputSchema": schema} for n in self.tools]
            }
        elif method == "server/discover":
            result = {"serverInfo": {"name": "salsa"}}
        elif method == "tools/call":
            name = msg["params"]["name"]
            args = msg["params"]["arguments"]
            self.calls.append((name, args))
            try:
                answer = self.tools[name](args)
            except ToolError as e:
                content: list[dict[str, Any]] = []
                if e.image is not None:
                    content.append(
                        {
                            "type": "image",
                            "data": base64.b64encode(e.image).decode(),
                            "mimeType": mime_of(e.image),
                        }
                    )
                content.append({"type": "text", "text": f"error={e.sc.get('code')}"})
                result = {"content": content, "structuredContent": e.sc, "isError": True}
            else:
                sc, image = answer if isinstance(answer, tuple) else (answer, None)
                content = []
                if image is not None:
                    content.append(
                        {
                            "type": "image",
                            "data": base64.b64encode(image).decode(),
                            "mimeType": mime_of(image),
                        }
                    )
                content.append({"type": "text", "text": "ok"})
                result = {"content": content, "structuredContent": sc}
        else:
            return httpx.Response(
                200,
                json={
                    "jsonrpc": "2.0",
                    "id": msg["id"],
                    "error": {"code": -32601, "message": "no"},
                },
            )
        return httpx.Response(200, json={"jsonrpc": "2.0", "id": msg["id"], "result": result})

    def salsa(self, agent_file: Path, **kw: Any) -> Salsa:
        return Salsa(agent_file, transport=httpx.MockTransport(self.handler), **kw)

    def tool_calls(self, name: str) -> list[dict[str, Any]]:
        return [a for n, a in self.calls if n == name]


@pytest.fixture
def fake() -> FakeSalsa:
    return FakeSalsa()


def desktop_server(
    fake: FakeSalsa, width: int = 1365, height: int = 768, *, jpeg: bool = False
) -> None:
    """Scripts `session_open`, `observe`, `act` and `session_close` for a desktop whose step
    advances at each act. With `jpeg`, every screen comes as a JPEG, as a busy screen's whose PNG
    is over max_bytes does; else an `observe` whose `max_bytes` is under PLAYED_PNG_BYTES does."""
    state = {"n": 0}

    def shot(w: int, h: int, shade: int = 0, small: bool = False) -> bytes:
        return JPEG if jpeg or small else png(w, h, shade)

    def opened(args: dict[str, Any]) -> tuple[dict[str, Any], bytes]:
        image = shot(width, height)
        return (
            {
                "handle": "sh-" + "a" * 24,
                "target": args["target"],
                "open_key": args["open_key"],
                "step": "0.1.0",
                "observation": observation(width, height, mime_type=mime_of(image)),
            },
            image,
        )

    def observe(args: dict[str, Any]) -> tuple[dict[str, Any], bytes]:
        # observe's structuredContent is the observation, with the session's members.
        region = args.get("region")
        small = args.get("max_bytes", PLAYED_PNG_BYTES) < PLAYED_PNG_BYTES
        step = {"handle": args["handle"], "step": f"0.{state['n'] + 1}.0"}
        if region:
            image = shot(4, 4, small=small)
            obs = observation(
                region["width"],
                region["height"],
                mime_type=mime_of(image),
                region={"x": 0, "y": 0},
            )
            return ({**obs, **step}, image)
        image = shot(width, height, small=small)
        return ({**observation(width, height, mime_type=mime_of(image)), **step}, image)

    def act(args: dict[str, Any]) -> dict[str, Any] | tuple[dict[str, Any], bytes]:
        state["n"] += 1
        sc: dict[str, Any] = {
            "actions": len(args["actions"]),
            "method_used": None,
            "acknowledged": [{"id": c["id"]} for c in args.get("model_safety") or []],
            "step": f"0.{state['n'] + 1}.{state['n']}",
        }
        if args.get("return") == "none":
            sc["observation"] = None
            return sc
        image = shot(width, height, shade=state["n"] % 255)
        sc["observation"] = observation(
            width, height, frame=state["n"] + 1, mime_type=mime_of(image)
        )
        return (sc, image)

    fake.tools.update(
        {
            "session_open": opened,
            "observe": observe,
            "act": act,
            "session_close": lambda a: {"handle": a["handle"], "closed": True},
        }
    )


WHY_STOPPED = (
    'the window changed to "Submit CHG0001 for approval - Chromium", where Salsa\'s policy holds '
    "the rest of the act for a person's confirmation (held by confirm-submit): send the actions "
    "that didn't run again to ask for it"
)


def stop_acts(fake: FakeSalsa, at: int, *, nth: int = 1, why: str = WHY_STOPPED) -> None:
    """Makes the `nth` act sent from now on one Salsa stopped part-way, as a policy on the
    window does: its first `at` actions ran, and its result says `stopped`.
    The other acts run whole."""
    ran = fake.tools["act"]
    sent = {"n": 0}

    def act(args: dict[str, Any]) -> Any:
        out = ran(args)
        sent["n"] += 1
        if sent["n"] == nth:
            sc = out[0] if isinstance(out, tuple) else out
            sc["actions"] = at
            sc["stopped"] = why
        return out

    fake.tools["act"] = act


HANDLE = re.compile(r"sh-[0-9a-f]{24}")


class Vendor:
    """A transcript's exchanges, served in order as the vendor check's vendor.py (under checks/)
    serves them: `{{handle}}` in
    a response is the newest `sh-` handle any request carried. `sent` has each request's path and
    JSON body."""

    def __init__(self, path: Path) -> None:
        self.doc = json.loads(path.read_text())
        self.exchanges = self.doc["exchanges"]
        self.sent: list[dict[str, Any]] = []
        self.handle: str | None = None

    def answer(self, path: str, content: bytes) -> tuple[int, Any]:
        found = HANDLE.findall(content.decode("utf-8", "replace"))
        if found:
            self.handle = found[-1]
        self.sent.append({"path": path, "body": json.loads(content)})
        ex = self.exchanges[len(self.sent) - 1]
        text = json.dumps(ex["response"])
        if self.handle:
            text = text.replace("{{handle}}", self.handle)
        return ex["status"], json.loads(text)

    def handler(self, request: httpx.Request) -> httpx.Response:
        status, body = self.answer(request.url.raw_path.decode(), request.content)
        return httpx.Response(status, json=body)
