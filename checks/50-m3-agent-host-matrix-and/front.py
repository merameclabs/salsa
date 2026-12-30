#!/usr/bin/env python3
"""check s8.front: salsa mcp's 2025-11-25 front, with exact lines
to `salsa mcp --state-dir S` over stdio and no SDK. Run with `python3 -I`, by front.sh, which
exports SALSA_BIN, SALSA_STATE, S8_PROD_EVENTS and SERVE_LOG (salsa serve's stderr, at
salsa_edge=debug).

- initialize with 2025-11-25, 2025-06-18 and 2024-11-05 answers 2025-11-25, 2025-06-18 and
  2025-11-25, with the result's exact shape; a second initialize is -32600;
- ping is {}; resources/list and prompts/list are -32601, with the front's message;
- notifications/initialized (and ping) send nothing upstream: salsa serve logs no `mcp request`
  for them, and does for the tools/list after;
- tools/list equals the edge's 2026-07-28 list, less resultType, ttlMs and cacheScope;
- a 2025-06-18 client declaring elicitation {} is asked, for a held act on s8-prod, a form with
  no mode; accepting it clicks once;
- a client whose first request is server/discover gets today's proxy: 2026-07-28 results as they
  are, and an initialize after it goes to salsa serve, which refuses it (-32601).
"""

import faulthandler
import json
import os
import pathlib
import queue
import subprocess
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from s8 import Fail, presses, say, short, want  # noqa: E402

BIN = os.environ["SALSA_BIN"]
STATE = os.environ["SALSA_STATE"]
PROD = os.environ["S8_PROD_EVENTS"]
SERVE_LOG = os.environ["SERVE_LOG"]
META = {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "salsa/structuredContent": True, "io.modelcontextprotocol/clientCapabilities": {}}
ASK = {"salsa/structuredContent": True}  # a client of the front asks as any other
UNSERVED = ("salsa mcp serves initialize, ping, tools/list and tools/call to MCP 2025-11-25 clients, "
            "and resources/list and resources/read to those that declare MCP Apps")


class Mcp:
    """One `salsa mcp` process: exact lines in, parsed lines out."""

    def __init__(self, name):
        self.err = open(pathlib.Path(os.environ.get("W", "/tmp")) / f"front-{name}.stderr", "w")
        self.p = subprocess.Popen([BIN, "mcp", "--state-dir", STATE], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=self.err, bufsize=0)
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for raw in self.p.stdout:
            try:
                self.q.put(json.loads(raw))
            except ValueError:
                self.q.put({"_raw": raw.decode(errors="replace")})

    def send(self, msg):
        line = msg if isinstance(msg, str) else json.dumps(msg)
        self.p.stdin.write(line.encode() + b"\n")
        self.p.stdin.flush()

    def next(self, timeout=30):
        try:
            return self.q.get(timeout=timeout)
        except queue.Empty:
            raise Fail(f"no line from salsa mcp within {timeout} s") from None

    def answer(self, id_, timeout=30):
        """The response to id_, and the other lines before it."""
        others = []
        deadline = time.monotonic() + timeout
        while True:
            m = self.next(max(0.1, deadline - time.monotonic()))
            if m.get("id") == id_ and ("result" in m or "error" in m) and "method" not in m:
                return m, others
            others.append(m)

    def quiet(self, seconds=0.5):
        time.sleep(seconds)
        if not self.q.empty():
            raise Fail(f"an unexpected line: {short(self.q.get())}")

    def close(self):
        self.p.stdin.close()
        self.p.wait(10)
        self.err.close()


def initialize(px, version, capabilities=None, id_=1):
    px.send({"jsonrpc": "2.0", "id": id_, "method": "initialize",
             "params": {"protocolVersion": version, "capabilities": capabilities or {},
                        "clientInfo": {"name": "s8-front", "version": "0.0.1"}}})
    return px.answer(id_)[0]


def mcp_requests():
    return sum(1 for line in pathlib.Path(SERVE_LOG).read_text(errors="replace").splitlines() if "mcp request" in line)


def main():
    # A hang is a failure with its stack, never a stuck gate.
    faulthandler.dump_traceback_later(60, exit=True)
    # The edge's own answers, through a 2026 process, for comparison.
    direct = Mcp("direct")
    direct.send({"jsonrpc": "2.0", "id": "d", "method": "server/discover", "params": {"_meta": META}})
    discover = direct.answer("d")[0]["result"]
    direct.send({"jsonrpc": "2.0", "id": "l", "method": "tools/list", "params": {"_meta": META}})
    listed = direct.answer("l")[0]["result"]
    want(listed.get("resultType") == "complete" and "ttlMs" in discover, f"the edge's 2026 answers: {short(listed)}")
    # A 2026 process stays one: an initialize after server/discover goes upstream, refused.
    direct.send({"jsonrpc": "2.0", "id": "i", "method": "initialize",
                 "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                            "clientInfo": {"name": "x", "version": "1"}, "_meta": META}})
    m = direct.answer("i")[0]
    want(m.get("error", {}).get("code") == -32601 and "salsa mcp" not in m["error"].get("message", ""),
         f"initialize after server/discover: {short(m)}")
    direct.close()
    say("a client whose first request is server/discover gets today's proxy: 2026-07-28 results as they are, and "
        "salsa serve's own -32601 for a later initialize")

    version = discover["_meta"]["io.modelcontextprotocol/serverInfo"]["version"]
    for asked, answered in (("2025-11-25", "2025-11-25"), ("2025-06-18", "2025-06-18"), ("2024-11-05", "2025-11-25")):
        px = Mcp(f"init-{asked}")
        m = initialize(px, asked)
        want(m == {"jsonrpc": "2.0", "id": 1, "result": {
            "protocolVersion": answered, "capabilities": {"tools": {"listChanged": False}},
            "serverInfo": {"name": "salsa", "version": version}, "instructions": discover["instructions"]}},
            f"initialize {asked}: {short(m)}")
        px.close()
    say("initialize with 2025-11-25, 2025-06-18 and 2024-11-05 answers 2025-11-25, 2025-06-18 and 2025-11-25, "
        "from server/discover")

    px = Mcp("front")
    initialize(px, "2025-11-25")
    m = initialize(px, "2025-11-25", id_=2)
    want(m == {"jsonrpc": "2.0", "id": 2, "error": {"code": -32600, "message": "salsa mcp: already initialized"}},
         f"a second initialize: {short(m)}")
    say("a second initialize is -32600")
    before = mcp_requests()
    px.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
    px.send({"jsonrpc": "2.0", "method": "notifications/roots/list_changed"})
    px.send({"jsonrpc": "2.0", "id": "p", "method": "ping"})
    m = px.answer("p")[0]
    want(m == {"jsonrpc": "2.0", "id": "p", "result": {}}, f"ping: {short(m)}")
    for method in ("resources/list", "prompts/list"):
        px.send({"jsonrpc": "2.0", "id": method, "method": method, "params": {}})
        m = px.answer(method)[0]
        want(m == {"jsonrpc": "2.0", "id": method, "error": {"code": -32601, "message": UNSERVED}},
             f"{method}: {short(m)}")
    time.sleep(0.5)
    want(mcp_requests() == before, f"salsa serve logged {mcp_requests() - before} mcp requests for notifications, "
                                   "ping and unserved methods")
    say("ping is {}; resources/list and prompts/list are -32601; notifications/initialized, ping and those sent "
        "nothing upstream")
    px.send({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})
    m = px.answer(3)[0]
    want(mcp_requests() == before + 1, "tools/list made no mcp request")
    strip = {k: v for k, v in listed.items() if k not in ("resultType", "ttlMs", "cacheScope")}
    want(m.get("result") == strip, f"tools/list: {short(m)} differs from the edge's, less the 2026 members")
    want(len(m["result"]["tools"]) == 11, f"{len(m['result']['tools'])} tools")
    px.close()
    say("tools/list is the edge's 2026-07-28 list, less resultType, ttlMs and cacheScope")

    px = Mcp("form-2025-06-18")
    initialize(px, "2025-06-18", {"elicitation": {}})
    px.send({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
             "params": {"_meta": ASK, "name": "session_open", "arguments": {"target": "s8-prod", "open_key": f"front-{os.getpid()}"}}})
    opened = px.answer(4)[0]["result"]
    want(not opened.get("isError") and "resultType" not in opened, f"session_open: {short(opened)}")
    h, step = opened["structuredContent"]["handle"], opened["structuredContent"]["step"]
    start = len(pathlib.Path(PROD).read_text().splitlines()) + 1
    px.send({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
             "params": {"_meta": ASK, "name": "act", "arguments": {"handle": h, "step": step, "space": "screen", "return": "none",
                                                     "actions": [{"type": "click", "x": 320, "y": 200}]}}})
    ask = px.next()
    want(ask.get("method") == "elicitation/create" and ask.get("id") == "salsa-front-1", f"the ask: {short(ask)}")
    p = ask["params"]
    want("mode" not in p and p.get("message", "").startswith("Confirm: ") and
         p.get("requestedSchema", {}).get("properties", {}).get("confirm", {}).get("type") == "boolean",
         f"the 2025-06-18 form: {short(p)}")
    want(presses(PROD, start) == [], "the held click ran before the answer")
    px.send({"jsonrpc": "2.0", "id": "salsa-front-1", "result": {"action": "accept", "content": {"confirm": True}}})
    m, others = px.answer(5)
    want(not others, f"lines before the answer: {short(others)}")
    want(not m["result"].get("isError") and "resultType" not in m["result"], f"the accepted act: {short(m)}")
    time.sleep(0.3)
    got = presses(PROD, start)
    want(got == [(320, 200)], f"clicks {got}, want one at 320,200")
    px.quiet()
    px.close()
    say("a 2025-06-18 client declaring elicitation {} is asked a form with no mode; accepting it clicked once")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)
