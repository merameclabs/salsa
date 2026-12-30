#!/usr/bin/env python3
"""The scripted model: Anthropic's Messages API, as far as Claude
Code uses it, and OpenAI's Responses API, as far as Codex does, with a script in place of a model, so that
the real programs drive Salsa's MCP tools with no login and no quota.

    python3 -I model.py --port-file F --log L --script NAME [--cues DIR]

It listens on 127.0.0.1 and writes its port to F.
- `POST /v1/messages` (any query string): streaming SSE (message_start, content_block_start,
  input_json_delta or text_delta, content_block_stop, message_delta, message_stop) when the
  request's `stream` is true, else one JSON message.
- `POST /v1/responses`: streaming SSE (response.created, response.output_item.done, response.completed). Codex
  keeps MCP tools behind its tool_search, so its request doesn't name them: one with any tool advances the script.
- `POST /v1/messages/count_tokens`: `{"input_tokens": 1}`. Anything else: 404.

**The script.** A request whose `tools` include `mcp__salsa__session_open` advances it. A script
is a generator: it gets the previous turn's tool results, each parsed (`parse`), and yields the
next turn's calls, `[(tool, input), ...]`, streamed as `tool_use` blocks named `mcp__salsa__TOOL`
with ids `toolu_s8_TURN_I`. When it ends, the turn is the text `done` with `end_turn`. It may also
yield `Cue(NAME)`: the model then writes `DIR/NAME.reached` and waits (up to 300 s) for
`DIR/NAME.go` before it goes on, which is how a check acts between two turns (a kill, a lease
change). A request that repeats the last advancing one (the same tool results) gets the same
answer again, and doesn't advance the script. Other requests get the text `ok`.

**The log** (L): one line per request: `{"t", "path", "stream", "turn", "advanced", "tools",
"calls", "results": [{"tool_use_id", "is_error", "blocks": [{"type": "image", "media_type",
"width", "height", "bytes"} | {"type": "text", "text"}]}]}`. `turn` is the turn the answer holds
(null for other requests), and `calls` its tool calls, `[[id, tool, input], ...]`. An image's
width and height come from its PNG's IHDR.

Scripts: smoke, images, retry, approval, revoke-kill, revoke-lease, timeout, parallel, tokens,
demo. Clicks use `"space": "screen"`, so the fake desktop's log has the script's coordinates.
"""

import argparse
import base64
import json
import os
import re
import secrets
import struct
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PREFIX = "mcp__salsa__"
KV = re.compile(r"([a-z_]+)=(\S+)")


class Cue:
    """Write CUES/NAME.reached (holding `data`), then, if `wait`, wait for CUES/NAME.go."""

    def __init__(self, name, data="", wait=True):
        self.name, self.data, self.wait = name, data, wait


def png_size(data):
    if data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        return None, None
    return struct.unpack(">II", data[16:24])


def blocks_of(content):
    out = []
    if isinstance(content, str):
        return [{"type": "text", "text": content}]
    for b in content or []:
        if b.get("type") == "image":
            src = b.get("source") or {}
            raw = base64.b64decode(src.get("data") or "") if src.get("type") == "base64" else b""
            w, h = png_size(raw)
            out.append({"type": "image", "media_type": src.get("media_type"), "width": w, "height": h,
                        "bytes": len(raw)})
        elif b.get("type") == "text":
            out.append({"type": "text", "text": b.get("text", "")})
        else:
            out.append({"type": b.get("type")})
    return out


def responses_blocks(output):
    """A function call's output as blocks_of has a tool result's: text, or a list of texts and pictures."""
    if isinstance(output, str):
        return [{"type": "text", "text": output}]
    out = []
    for b in output or []:
        head, _, data = str(b.get("image_url") or "").partition(";base64,")
        out.append({"type": "image", "source": {"type": "base64", "media_type": head.removeprefix("data:"), "data": data}}
                   if b.get("type") == "input_image" else {"type": "text", "text": b.get("text", "")})
    return blocks_of(out)


def responses_results(items):
    """The results at a Responses request's end: the last turn's."""
    out = []
    for i in reversed(items):
        if i.get("type") == "function_call_output":
            out.insert(0, {"tool_use_id": i.get("call_id"), "is_error": None, "blocks": responses_blocks(i.get("output"))})
        elif out:
            break
    return out


def structured_of(text):
    try:
        v = json.loads(text)
    except ValueError:
        return None
    return v if isinstance(v, dict) else None


def parse(result):
    """One tool result: its summary line's keys (`kv`), its structured content when the host sent
    it as JSON text (Claude Code 2.1.308 does, in place of the line), and handle, step, frame,
    image (WxH), code, replayed, events (types, comma-joined), event and approval at the top."""
    texts = [b["text"] for b in result["blocks"] if b["type"] == "text"]
    kv = {}
    for k, v in KV.findall(" ".join(texts)):
        kv.setdefault(k, v)
    sc = next((v for v in map(structured_of, texts) if v is not None), None)
    out = {"tool_use_id": result["tool_use_id"], "is_error": result["is_error"], "text": " ".join(texts),
           "kv": kv, "sc": sc, "images": [b for b in result["blocks"] if b["type"] == "image"]}
    for k in ("handle", "step", "frame", "image", "code", "replayed", "events", "event", "approval"):
        out[k] = kv.get(k)
    ap = re.search(r"\bap-[0-9a-f]{24}\b", out["text"])
    if out["approval"] is None and ap:
        out["approval"] = ap.group(0)
    if sc is not None:
        obs = sc.get("observation") if isinstance(sc.get("observation"), dict) else sc
        img = obs.get("image") if isinstance(obs.get("image"), dict) else None
        lease = sc.get("lease") if isinstance(sc.get("lease"), dict) else None
        approval = sc.get("approval") if isinstance(sc.get("approval"), dict) else None
        found = {
            "handle": sc.get("handle"), "step": sc.get("step"), "frame": obs.get("frame"),
            "image": f"{img['width']}x{img['height']}" if img else None, "code": sc.get("code"),
            "replayed": sc.get("replayed"), "event": sc.get("event"),
            "events": ",".join(str(e.get("type")) for e in obs.get("events") or [] if isinstance(e, dict)) or None,
            "approval": approval.get("id") if approval else None,
            "lease": lease.get("state") if lease else None,
        }
        for k, v in found.items():
            if v is not None:
                out[k] = v if not isinstance(v, bool) else ("true" if v else "false")
    return out


# ---------------------------------------------------------------------------------------------
# The scripts. Each gets its turn's results as a list of parse() dicts, in call order.

def key(name):
    return f"s8-{name}-{secrets.token_hex(4)}"


def click(x, y):
    return {"type": "click", "x": x, "y": y}


def tile_centre(i, row):
    # The centre of the I-th 64-pixel tile (20 a row on 1280x800), counting from tile row ROW. A
    # loop's clicks each paint inside a tile of their own, so the paint of one click, which may land
    # after the next observe, never changes the tile under a later click (stale_observation).
    return 32 + 64 * (i % 20), 32 + 64 * (row + i // 20)


def act(handle, actions, **extra):
    a = {"handle": handle, "space": "screen", "actions": actions}
    a.update(extra)
    return ("act", a)


def smoke():
    r = yield [("session_open", {"target": "s8", "open_key": key("smoke")})]
    h = r[0]["handle"]
    yield [("observe", {"handle": h})]
    yield [("session_close", {"handle": h})]


def images():
    r = yield [("session_open", {"target": "s8", "open_key": key("images")})]
    yield [("observe", {"handle": r[0]["handle"]})]


def retry():
    # Claude Code with MCP_TOOL_TIMEOUT=1500: the act times out in its wait; then the same act.
    r = yield [("session_open", {"target": "s8", "open_key": key("retry")})]
    h, step = r[0]["handle"], r[0]["step"]
    same = act(h, [click(200, 200), {"type": "wait", "ms": 3000}, click(400, 200)], step=step,
               call_id="cc-retry-1", **{"return": "none"})
    yield [same]
    yield [same]


def approval():
    # Claude Code -p answers the URL elicitation itself (it cancels: no one is there to ask), and
    # gets approval_required. The script then does what its message says: waits for the
    # approval, which the check confirms in the page, and makes the same call again.
    r = yield [("session_open", {"target": "s8-prod", "open_key": key("approval")})]
    h, step = r[0]["handle"], r[0]["step"]
    held = act(h, [click(640, 400)], step=step, justification="S8's approval scenario")
    r = yield [held]
    if r[0]["code"] == "approval_required" and r[0]["approval"]:
        yield [("wait_event", {"handle": h, "approval_id": r[0]["approval"], "timeout_ms": 25000})]
        yield [held]


def demo():
    r = yield [("session_open", {"target": "s8-prod", "open_key": key("demo")})]
    h, step = r[0]["handle"], r[0]["step"]
    yield [act(h, [click(640, 400)], step=step, justification="The S8 demo's click")]


def revoke_kill():
    # A loop of observes and clicks, until a call ends with agent_killed (the check kills dev
    # while it runs); then, after the lift, a new session's click.
    r = yield [("session_open", {"target": "s8", "open_key": key("kill")})]
    h = r[0]["handle"]
    yield Cue("looping", h, wait=False)
    for i in range(60):
        r = yield [("observe", {"handle": h})]
        if r[0]["code"] == "agent_killed":
            break
        r = yield [act(h, [click(*tile_centre(i, 4))], step=r[0]["step"], **{"return": "none"})]
        if r[0]["code"] == "agent_killed":
            break
    yield Cue("lift", h)
    r = yield [("session_open", {"target": "s8", "open_key": key("kill-after")})]
    yield [act(r[0]["handle"], [click(700, 700)], step=r[0]["step"], **{"return": "none"})]


def revoke_lease():
    r = yield [("session_open", {"target": "s8", "open_key": key("lease")})]
    h, step = r[0]["handle"], r[0]["step"]
    none = {"return": "none"}
    yield Cue("pause", h)
    yield [act(h, [click(100, 600)], step=step, **none)]
    yield Cue("take_over", h)
    yield [act(h, [click(150, 600)], step=step, **none)]
    yield Cue("hand_back", h)
    r = yield [("wait_event", {"handle": h, "timeout_ms": 10000})]
    new_step = r[0]["step"]
    yield [act(h, [click(200, 600)], step=step, **none)]
    yield [act(h, [click(250, 600)], step=new_step, **none)]


def timeout():
    # A quiet session: a job that runs past the wait, which asks for 60 s and gets the cap.
    r = yield [("session_open", {"target": "dev-ssh", "open_key": key("timeout")})]
    h = r[0]["handle"]
    r = yield [("shell_run", {"handle": h, "cmd": "sleep 300", "yield_ms": 0})]
    job = (r[0]["sc"] or {}).get("job") or r[0]["kv"].get("job")
    yield [("wait_event", {"handle": h, "job": job, "timeout_ms": 60000})]


def parallel():
    r = yield [("session_open", {"target": "s8", "open_key": key("parallel")})]
    h = r[0]["handle"]
    r = yield [("observe", {"handle": h}) for _ in range(3)]
    r = yield [act(h, [click(640, 600)], step=r[-1]["step"])]
    yield [("observe", {"handle": h}) for _ in range(3)]


def tokens():
    r = yield [("session_open", {"target": "s8", "open_key": key("tokens")})]
    h, step = r[0]["handle"], r[0]["step"]
    for i in range(20):
        r = yield [act(h, [click(*tile_centre(i, 10))], step=step, **{"return": "screenshot"})]
        step = r[0]["step"] or step
    frame = int(r[0]["frame"])
    for _ in range(5):
        yield [("observe", {"handle": h, "if_changed_since": frame}) for _ in range(2)]


SCRIPTS = {"smoke": smoke, "images": images, "retry": retry, "approval": approval, "demo": demo,
           "revoke-kill": revoke_kill, "revoke-lease": revoke_lease, "timeout": timeout,
           "parallel": parallel, "tokens": tokens}


# ---------------------------------------------------------------------------------------------

class Model:
    def __init__(self, script, log_path, cues):
        self.gen = SCRIPTS[script]()
        self.started = False
        self.ended = False
        self.turn = 0
        self.last_key = None
        self.last_answer = None
        self.lock = threading.Lock()
        self.log = open(log_path, "a", buffering=1, encoding="utf-8")
        self.cues = cues

    def cue(self, name, data="", wait=True):
        if not self.cues:
            raise SystemExit("a Cue needs --cues")
        with open(os.path.join(self.cues, f"{name}.reached"), "w") as f:
            f.write(data)
        if not wait:
            return
        go = os.path.join(self.cues, f"{name}.go")
        deadline = time.monotonic() + 300
        while not os.path.exists(go):
            if time.monotonic() > deadline:
                raise RuntimeError(f"no {go} within 300 s")
            time.sleep(0.05)

    def step(self, results):
        """The next turn's calls, or None at the script's end."""
        if self.ended:
            return None
        try:
            item = next(self.gen) if not self.started else self.gen.send(results)
            self.started = True
            while isinstance(item, Cue):
                self.cue(item.name, item.data, item.wait)
                item = self.gen.send(None)
            return item
        except StopIteration:
            self.ended = True
            return None

    def answer(self, body):
        """(turn, calls, results) for one request: calls None means the text `done` or `ok`."""
        tools = [t.get("name") for t in body.get("tools") or []]
        results = []
        messages = body.get("messages") or []
        # Claude Code may end the messages with a system one (its token budget): the turn's tool
        # results are in the last user message.
        users = [m for m in messages if m.get("role") == "user"]
        last = users[-1] if users else {}
        if last.get("role") == "user" and isinstance(last.get("content"), list):
            for b in last["content"]:
                if b.get("type") == "tool_result":
                    results.append({"tool_use_id": b.get("tool_use_id"), "is_error": bool(b.get("is_error")),
                                    "blocks": blocks_of(b.get("content"))})
        if "input" in body:  # the Responses API, whose requests don't name the MCP tools
            results = responses_results(body["input"] if isinstance(body["input"], list) else [])
        if not tools if "input" in body else PREFIX + "session_open" not in tools:
            return None, None, results, False, "ok"
        with self.lock:
            k = tuple(r["tool_use_id"] for r in results)
            if self.last_key is not None and k == self.last_key:
                turn, calls = self.last_answer
                return turn, calls, results, False, "done"
            ours = [r for r in results if (r["tool_use_id"] or "").startswith("toolu_s8_")]
            calls = self.step([parse(r) for r in ours])
            self.turn += 1
            turn = self.turn
            if calls is not None:
                calls = [[f"toolu_s8_{turn}_{i}", PREFIX + tool, inp] for i, (tool, inp) in enumerate(calls)]
            self.last_key, self.last_answer = k, (turn, calls)
            return turn, calls, results, True, "done"


def sse(event, data):
    return f"event: {event}\ndata: {json.dumps(data)}\n\n".encode()


def message(model_name, calls, text):
    content = ([{"type": "tool_use", "id": i, "name": n, "input": inp} for i, n, inp in calls]
               if calls else [{"type": "text", "text": text}])
    return {"id": "msg_s8_" + secrets.token_hex(6), "type": "message", "role": "assistant",
            "model": model_name, "content": content,
            "stop_reason": "tool_use" if calls else "end_turn", "stop_sequence": None,
            "usage": {"input_tokens": 1, "output_tokens": 1}}


def stream(model_name, calls, text):
    msg = message(model_name, calls, text)
    start = dict(msg, content=[], stop_reason=None)
    out = [sse("message_start", {"type": "message_start", "message": start})]
    for i, block in enumerate(msg["content"]):
        if block["type"] == "tool_use":
            out.append(sse("content_block_start", {"type": "content_block_start", "index": i, "content_block":
                           {"type": "tool_use", "id": block["id"], "name": block["name"], "input": {}}}))
            out.append(sse("content_block_delta", {"type": "content_block_delta", "index": i, "delta":
                           {"type": "input_json_delta", "partial_json": json.dumps(block["input"])}}))
        else:
            out.append(sse("content_block_start", {"type": "content_block_start", "index": i,
                                                   "content_block": {"type": "text", "text": ""}}))
            out.append(sse("content_block_delta", {"type": "content_block_delta", "index": i,
                                                   "delta": {"type": "text_delta", "text": block["text"]}}))
        out.append(sse("content_block_stop", {"type": "content_block_stop", "index": i}))
    out.append(sse("message_delta", {"type": "message_delta", "delta": {"stop_reason": msg["stop_reason"],
                                                                         "stop_sequence": None},
                                     "usage": {"output_tokens": 1}}))
    out.append(sse("message_stop", {"type": "message_stop"}))
    return b"".join(out)


def responses(calls, text):
    """The Responses API's stream of one turn."""
    server, _, _ = PREFIX.rpartition("__")
    items = ([{"type": "function_call", "id": f"fc_{i}", "call_id": i, "namespace": server, "name": n.removeprefix(PREFIX),
               "arguments": json.dumps(inp)} for i, n, inp in calls]
             if calls else [{"type": "message", "role": "assistant", "id": "msg_s8", "content": [{"type": "output_text", "text": text}]}])
    usage = {"input_tokens": 1, "input_tokens_details": None, "output_tokens": 1, "output_tokens_details": None, "total_tokens": 2}
    events = [{"type": "response.created", "response": {"id": "resp_s8"}},
              *({"type": "response.output_item.done", "output_index": n, "item": item} for n, item in enumerate(items)),
              {"type": "response.completed", "response": {"id": "resp_s8", "usage": usage}}]
    return b"".join(sse(e["type"], e) for e in events)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--port-file", required=True)
    p.add_argument("--log", required=True)
    p.add_argument("--script", required=True, choices=sorted(SCRIPTS))
    p.add_argument("--cues")
    a = p.parse_args()
    model = Model(a.script, a.log, a.cues)

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def reply(self, status, ctype, data):
            self.send_response(status)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            self.reply(404, "application/json", b'{"type":"error","error":{"type":"not_found_error"}}')

        def do_POST(self):
            n = int(self.headers.get("Content-Length") or 0)
            raw = self.rfile.read(n)
            path = self.path.split("?", 1)[0]
            if path == "/v1/messages/count_tokens":
                return self.reply(200, "application/json", b'{"input_tokens": 1}')
            if path not in ("/v1/messages", "/v1/responses"):
                return self.do_GET()
            try:
                body = json.loads(raw or b"{}")
            except ValueError:
                return self.reply(400, "application/json", b'{"type":"error","error":{"type":"invalid_request_error"}}')
            if os.environ.get("S8_MODEL_DUMP"):
                with open(os.environ["S8_MODEL_DUMP"], "ab") as f:
                    f.write(raw + b"\n")
            turn, calls, results, advanced, text = model.answer(body)
            entry = {"t": time.monotonic(), "path": path, "stream": bool(body.get("stream")), "turn": turn,
                     "advanced": advanced, "tools": [t.get("name") for t in body.get("tools") or []],
                     "calls": calls, "results": results}
            with model.lock:
                model.log.write(json.dumps(entry) + "\n")
            name = body.get("model") or "s8-scripted"
            if path == "/v1/responses":
                self.reply(200, "text/event-stream", responses(calls, text))
            elif body.get("stream"):
                self.reply(200, "text/event-stream", stream(name, calls, text))
            else:
                self.reply(200, "application/json", json.dumps(message(name, calls, text)).encode())

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    tmp = a.port_file + ".tmp"
    with open(tmp, "w") as f:
        f.write(str(server.server_address[1]))
    os.replace(tmp, a.port_file)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
