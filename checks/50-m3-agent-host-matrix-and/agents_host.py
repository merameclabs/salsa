#!/usr/bin/env python3
"""The Agents SDK host: openai-agents 0.20.0's `MCPServerStdio`, with its
defaults (`client_session_timeout_seconds` 5, the Python `mcp` package's client name `mcp`), over
the tap to `salsa mcp`. Run with `python3 -I`.

    agents_host.py SCENARIO --salsa BIN --state DIR --tap LOG [--cues DIR]
    agents_host.py real --salsa BIN --state DIR --tap LOG --model M PROMPT

It prints one JSON line per result, as ts-host.mjs does: {label, tool, args, sent, done, ms,
is_error, line, sc, images: [{mime, bytes, width, height, sha256}], error}; {tools: [names]} after
`list_tools()`; and for `images`, {model_output: [...]}, what `MCPUtil.invoke_mcp_tool` gives the
model (an image's `data:` URL decoded to its bytes, size and sha256). A cue writes
CUES/NAME.reached (with a handle or an approval id in it) and, unless it only marks, waits for
CUES/NAME.go. Scenarios: images, retry, approval, revoke, timeout (`timeout` uses
`client_session_timeout_seconds=30`). It exits 0 when the scenario ran to its end; the judge
(s8.py) decides whether it passed.

`real` (by hand in the lab only, never in the gate) runs an `Agent` with that server
(`client_session_timeout_seconds=60`) and a real OpenAI model (OPENAI_API_KEY), and prints its
final answer.
"""

import argparse
import asyncio
import base64
import hashlib
import json
import os
import pathlib
import secrets
import struct
import sys
import time

from agents.mcp import MCPServerStdio
from agents.mcp.util import MCPUtil
from agents.run_context import RunContextWrapper

HERE = pathlib.Path(__file__).resolve().parent


def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def field(obj, *names):
    for n in names:
        if hasattr(obj, n):
            return getattr(obj, n)
    return None


def png_info(raw):
    ok = raw[:8] == b"\x89PNG\r\n\x1a\n" and raw[12:16] == b"IHDR"
    w, h = struct.unpack(">II", raw[16:24]) if ok else (None, None)
    return {"bytes": len(raw), "width": w, "height": h, "sha256": hashlib.sha256(raw).hexdigest()}


def server(a, timeout_s):
    """`salsa mcp`, through the tap."""
    return MCPServerStdio(
        params={"command": sys.executable,
                "args": ["-I", str(HERE / "tap.py"), a.tap, "--", a.salsa, "mcp", "--state-dir", a.state]},
        client_session_timeout_seconds=timeout_s,
    )


class Host:
    def __init__(self, a, timeout_s=5.0):
        self.a = a
        self.labels = 0
        self.server = server(a, timeout_s)
        self.tools = {}

    async def __aenter__(self):
        await self.server.connect()
        listed = await self.server.list_tools()
        self.tools = {t.name: t for t in listed}
        emit({"tools": [t.name for t in listed]})
        return self

    async def __aexit__(self, *exc):
        await self.server.cleanup()

    async def cue(self, name, data="", wait=True):
        d = pathlib.Path(self.a.cues or "")
        if not self.a.cues:
            raise SystemExit("a cue needs --cues")
        (d / f"{name}.reached").write_text(data)
        if not wait:
            return
        deadline = time.monotonic() + 300
        while not (d / f"{name}.go").exists():
            if time.monotonic() > deadline:
                raise RuntimeError(f"no {name}.go within 300 s")
            await asyncio.sleep(0.05)

    async def call(self, tool, args, label=None):
        self.labels += 1
        label = label or f"{tool}-{self.labels}"
        out = {"label": label, "tool": tool, "args": args, "sent": time.monotonic() * 1000,
               "wall_sent": time.time()}  # wall clock: hosts.sh's kill_wall is ordered against it
        try:
            r = await self.server.call_tool(tool, args, {"salsa/structuredContent": True})
            self.last = r
            # mcp 2.x names them in snake case; 1.x in camel case.
            out["is_error"] = bool(field(r, "is_error", "isError"))
            texts = [c.text for c in r.content if c.type == "text"]
            out["line"] = "\n".join(texts)
            out["texts"] = len(texts)
            out["content"] = [c.type for c in r.content]
            out["sc"] = field(r, "structured_content", "structuredContent")
            out["images"] = [dict(mime=field(c, "mime_type", "mimeType"), **png_info(base64.b64decode(c.data)))
                             for c in r.content if c.type == "image"]
        except Exception as e:  # noqa: BLE001 - the judge reads what went wrong
            out["error"] = f"{type(e).__name__}: {e}"
        out["done"] = time.monotonic() * 1000
        out["wall_done"] = time.time()  # wall clock: as wall_sent
        out["ms"] = round(out["done"] - out["sent"])
        emit(out)
        return out

    async def model_output(self, tool, args):
        """What the SDK gives its model for the last call's result, images decoded: the SDK's own
        conversion (`invoke_mcp_tool`), fed that same result."""
        got = await MCPUtil.invoke_mcp_tool(Replay(self.server, self.last), self.tools[tool],
                                            RunContextWrapper(context=None), json.dumps(args))
        items = got if isinstance(got, list) else [got]
        shown = []
        for item in items:
            item = dict(item) if isinstance(item, dict) else {"type": "text", "text": str(item)}
            if item.get("type") == "image":
                url = item.get("image_url") or ""
                head, _, data = url.partition(",")
                shown.append({"type": "image", "url_head": head, **png_info(base64.b64decode(data))})
            else:
                shown.append({"type": item.get("type"), "text": str(item.get("text"))[:400]})
        emit({"model_output": shown})


class Replay:
    """The server, but `call_tool` answers with a result already received."""

    def __init__(self, server, result):
        self._server, self._result = server, result

    def __getattr__(self, name):
        return getattr(self._server, name)

    async def call_tool(self, tool_name, arguments, meta=None):
        return self._result


def sc(r):
    return r.get("sc") or {}


def click(x, y):
    return {"type": "click", "x": x, "y": y}


def tile_centre(i, row):
    # The centre of the I-th 64-pixel tile (20 a row on 1280x800), counting from tile row ROW. A
    # loop's clicks each paint inside a tile of their own, so the paint of one click, which may land
    # after the next observe, never changes the tile under a later click (stale_observation).
    return 32 + 64 * (i % 20), 32 + 64 * (row + i // 20)


async def open_(h, target):
    r = await h.call("session_open", {"target": target, "open_key": f"s8ag-{target}-{secrets.token_hex(4)}"},
                     f"open-{target}")
    if r.get("error") or r.get("is_error"):
        raise SystemExit(f"session_open {target}: {r.get('error') or r.get('line')}")
    return r


async def images(h):
    r = await open_(h, "s8")
    o = await h.call("observe", {"handle": sc(r)["handle"]}, "observe")
    await h.model_output("observe", {"handle": sc(r)["handle"]})
    return o


async def retry(h):
    r = await open_(h, "s8")
    hd = sc(r)["handle"]

    def act(actions, **extra):
        return {"handle": hd, "space": "screen", "actions": actions, "return": "none", **extra}

    a1 = act([click(100, 100)], step=sc(r)["step"], call_id="r1")
    await asyncio.gather(h.call("act", a1, "r1-a"), h.call("act", a1, "r1-b"))
    await h.call("act", a1, "r1-after")
    look = await h.call("observe", {"handle": hd}, "look")
    a2 = act([click(300, 100)], step=sc(look).get("step"))
    await asyncio.gather(h.call("act", a2, "n-a"), h.call("act", a2, "n-b"))
    s = await open_(h, "dev-ssh")
    run = {"handle": sc(s)["handle"], "cmd": "echo $$ >>retry.txt", "call_id": "r2", "yield_ms": 3000}
    await asyncio.gather(h.call("shell_run", run, "r2-a"), h.call("shell_run", run, "r2-b"))


async def approval(h):
    r = await open_(h, "s8-prod")
    hd = sc(r)["handle"]
    held = {"handle": hd, "space": "screen", "actions": [click(640, 400)], "step": sc(r)["step"], "return": "none",
            "justification": "S8's approval scenario"}
    first = await h.call("act", held, "held-act")
    approval_id = ((sc(first).get("approval") or {}).get("id")) or ""
    await h.cue("held", approval_id)
    await h.call("act", held, "again-act")


async def revoke(h):
    r = await open_(h, "s8")
    hd = sc(r)["handle"]
    await h.cue("looping", hd, wait=False)
    for i in range(120):
        o = await h.call("observe", {"handle": hd}, f"kill-observe-{i}")
        if sc(o).get("code") == "agent_killed":
            break
        a = await h.call("act", {"handle": hd, "space": "screen", "step": sc(o).get("step"), "return": "none",
                                 "actions": [click(*tile_centre(i, 4))]}, f"kill-act-{i}")
        if sc(a).get("code") == "agent_killed":
            break
    await h.cue("lift", hd)
    r = await open_(h, "s8")
    await h.call("act", {"handle": sc(r)["handle"], "space": "screen", "actions": [click(700, 700)],
                         "step": sc(r)["step"], "return": "none"}, "after-lift")
    r = await open_(h, "s8")
    hd, old = sc(r)["handle"], sc(r)["step"]

    def act(x, step, label):
        return h.call("act", {"handle": hd, "space": "screen", "actions": [click(x, 600)], "step": step,
                              "return": "none"}, label)

    await h.cue("pause", hd)
    await act(100, old, "paused-act")
    await h.cue("take_over", hd)
    await act(150, old, "revoked-act")
    await h.cue("hand_back", hd)
    w = await h.call("wait_event", {"handle": hd, "timeout_ms": 10000}, "lease-wait")
    await act(200, old, "old-step-act")
    await act(250, sc(w).get("step"), "new-step-act")


async def timeout(h):
    s = await open_(h, "dev-ssh")
    hd = sc(s)["handle"]
    j = await h.call("shell_run", {"handle": hd, "cmd": "sleep 300", "yield_ms": 0}, "job")
    await h.call("wait_event", {"handle": hd, "job": sc(j).get("job"), "timeout_ms": 60000}, "wait")


SCENARIOS = {"images": images, "retry": retry, "approval": approval, "revoke": revoke, "timeout": timeout}


async def real(a):
    from agents import Agent, Runner

    async with server(a, 60) as salsa:
        agent = Agent(name="salsa-s8", instructions="Use the salsa tools to do what the user asks.",
                      mcp_servers=[salsa], model=a.model)
        result = await Runner.run(agent, a.prompt, max_turns=30)
        print(result.final_output)


async def main():
    p = argparse.ArgumentParser()
    p.add_argument("scenario", choices=sorted(SCENARIOS) + ["real"])
    p.add_argument("--salsa", required=True)
    p.add_argument("--state", required=True)
    p.add_argument("--tap", required=True)
    p.add_argument("--cues")
    p.add_argument("--model")
    p.add_argument("prompt", nargs="?")
    a = p.parse_args()
    if a.scenario == "real":
        if not (a.model and a.prompt and os.environ.get("OPENAI_API_KEY")):
            raise SystemExit("real needs --model, a prompt and OPENAI_API_KEY")
        return await real(a)
    async with Host(a, timeout_s=30.0 if a.scenario == "timeout" else 5.0) as h:
        await SCENARIOS[a.scenario](h)


if __name__ == "__main__":
    asyncio.run(main())
