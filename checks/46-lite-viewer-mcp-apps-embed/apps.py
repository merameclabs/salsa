#!/usr/bin/env python3
"""Gate 46's MCP Apps client, on gate 21's mcp21.py (which brings gate 19's oauth.py), loaded by
path. Run with `python3 -I`. It speaks to the `salsa serve --dev` whose
state directory is --state, as its dev agent (dev-agent.json, signed with DPoP through
`salsa-dev agent headers`, $SALSA_DEV_BIN), trusting its tls/cert.pem.

    apps.py --state DIR rpc METHOD [PARAMS] [--ui]      one JSON-RPC request; prints {status, body}
    apps.py --state DIR call TOOL ARGS [--ui]           one tools/call; prints {status, is_error,
                                                        sc, line, error}
    apps.py --state DIR scenario --vnc T --ssh T --html FILE
                                                        the scenario; prints `ok: …` lines, and
                                                        exits 1 with `FAIL: …` at the first problem

--ui declares the MCP Apps extension (io.modelcontextprotocol/ui, text/html;profile=mcp-app) in
clientCapabilities; without it the request declares none, as gate 08's checks do.

--front (before the command) speaks MCP 2025-11-25 instead, through `salsa mcp --state-dir DIR`'s
front ($SALSA_BIN, else target/release/salsa), as VS Code does: two processes, each opened with
initialize, one declaring the extension in its capabilities and one not. The scenario is the same,
less HTTP statuses and the 2026-only members (resultType, ttlMs, cacheScope), which the front
drops, and with initialize's capabilities where server/discover's were.
"""

import argparse
import base64
import datetime
import importlib.util
import json
import os
import pathlib
import queue
import secrets
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
REPO = pathlib.Path(os.environ.get("REPO_ROOT") or HERE.parents[1])


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


m21 = _load("mcp21", HERE.parent / "21-per-action-policy-and-confirm" / "mcp21.py")

V = "2026-07-28"
UI_EXT = "io.modelcontextprotocol/ui"
MIME = "text/html;profile=mcp-app"
URI = "ui://salsa/live-view"
UI_META = {"ui": {"resourceUri": URI}}
APP_META = {"ui": {"resourceUri": URI, "visibility": ["app"]}}
RESOURCE = {"uri": URI, "name": "live-view", "title": "Salsa live view",
            "description": "A live view of an agent's desktop session, with Pause and Take over.",
            "mimeType": MIME}


def b64url(n):
    return base64.urlsafe_b64encode(n.to_bytes(32, "big")).rstrip(b"=").decode()


# P-256's generator: a valid public point, so the key checks pass. Nobody needs its private key:
# the tickets it binds are never used.
JWK = {"kty": "EC", "crv": "P-256",
       "x": b64url(0x6B17D1F2E12C4247F8BCE6E563A440F277037D812DEB33A0F4A13945D898C296),
       "y": b64url(0x4FE342E2FE1A7F9B8EE7EB4A7C0F9E162BCE33576B315ECECBB6406837BF51F5)}


def want(cond, message):
    if not cond:
        print(f"FAIL: {message}", file=sys.stderr)
        sys.exit(1)


def say(message):
    print(f"ok: {message}", flush=True)


def short(v, n=600):
    s = v if isinstance(v, str) else json.dumps(v, separators=(",", ":"))
    return s if len(s) <= n else s[:n] + "…"


def compact(v):
    return json.dumps(v, separators=(",", ":"), ensure_ascii=False)


class Client:
    front = False

    def __init__(self, state):
        state = pathlib.Path(state)
        self.agent_file = str(state / "dev-agent.json")
        info = json.loads(pathlib.Path(self.agent_file).read_text())
        self.base = info["url"].rstrip("/")
        self.ca = str(state / "tls" / "cert.pem")
        self.port = m21.oauth.Server(self.base, self.ca).port
        self.next_id = 1

    def srv(self):
        return m21.oauth.Server(self.base, self.ca)

    def meta(self, ui):
        caps = {"extensions": {UI_EXT: {"mimeTypes": [MIME]}}} if ui else {}
        return {"io.modelcontextprotocol/protocolVersion": V,
                "salsa/structuredContent": True, "io.modelcontextprotocol/clientCapabilities": caps,
                "io.modelcontextprotocol/clientInfo": {"name": "salsa-gate-46", "version": "46"}}

    def rpc(self, method, params=None, ui=False):
        params = dict(params or {})
        params["_meta"] = self.meta(ui)
        rid = self.next_id
        self.next_id += 1
        h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
             "MCP-Protocol-Version": V, "Mcp-Method": method}
        if method == "tools/call":
            h["Mcp-Name"] = params["name"]
            handle = (params.get("arguments") or {}).get("handle")
            if isinstance(handle, str):
                h["Mcp-Param-Handle"] = handle
        h.update(m21.dpop_headers(self.agent_file, self.base + "/mcp"))
        r = self.srv().send("POST", "/mcp", h, {"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        body = r["body"]
        if "text/event-stream" in r["headers"].get("content-type", ""):
            msgs = m21.sse_messages(r["raw"].decode("utf-8", "replace"))
            body = next((m for m in msgs if "id" in m), None)
        return {"status": r["status"], "body": body}

    def call(self, tool, args, ui=False):
        r = self.rpc("tools/call", {"name": tool, "arguments": args}, ui=ui)
        # The response's body too: unknown_tool reads its JSON-RPC error (gate 46's first session).
        out = {"status": r["status"], "is_error": None, "sc": None, "line": None, "error": None, "text": None,
               "body": r["body"]}
        msg = r["body"]
        if isinstance(msg, dict) and isinstance(msg.get("error"), dict):
            out["error"] = msg["error"]
        if isinstance(msg, dict) and isinstance(msg.get("result"), dict):
            res = msg["result"]
            out["is_error"] = res.get("isError")
            out["sc"] = res.get("structuredContent")
            texts = [c.get("text", "") for c in res.get("content") or [] if isinstance(c, dict) and c.get("type") == "text"]
            out["text"] = "\n".join(texts)
            out["line"] = texts[-1] if texts else None
        return out

    def page(self, method, path, body=None):
        return m21.page(self.srv(), method, path, "", body)


FRONT_VERSION = "2025-11-25"
UNSERVED = ("salsa mcp serves initialize, ping, tools/list and tools/call to MCP 2025-11-25 clients, "
            "and resources/list and resources/read to those that declare MCP Apps")


class FrontProcess:
    """One `salsa mcp` process opened with initialize (2025-11-25): exact lines in, parsed lines out."""

    def __init__(self, state, ui):
        binary = os.environ.get("SALSA_BIN") or str(REPO / "target" / "release" / "salsa")
        log = pathlib.Path(os.environ.get("W") or state) / f"apps-front-{'ui' if ui else 'plain'}.stderr"
        self.err = open(log, "w")
        self.p = subprocess.Popen([binary, "mcp", "--state-dir", str(state)], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=self.err, bufsize=0)
        self.q = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.next_id = 1
        caps = {"extensions": {UI_EXT: {"mimeTypes": [MIME]}}} if ui else {}
        m = self.request("initialize", {"protocolVersion": FRONT_VERSION, "capabilities": caps,
                                        "clientInfo": {"name": "salsa-gate-46-front", "version": "46"}})
        want(isinstance(m.get("result"), dict) and m["result"].get("protocolVersion") == FRONT_VERSION,
             f"salsa mcp's initialize (ui={ui}): {short(m)}")
        self.init = m["result"]
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _read(self):
        for raw in self.p.stdout:
            try:
                self.q.put(json.loads(raw))
            except ValueError:
                self.q.put({"_raw": raw.decode(errors="replace")})

    def send(self, msg):
        self.p.stdin.write(json.dumps(msg).encode() + b"\n")
        self.p.stdin.flush()

    def request(self, method, params, timeout=60):
        rid = self.next_id
        self.next_id += 1
        self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        deadline = time.monotonic() + timeout
        while True:
            try:
                m = self.q.get(timeout=max(0.1, deadline - time.monotonic()))
            except queue.Empty:
                want(False, f"salsa mcp didn't answer {method} within {timeout} s")
            # A notification (progress) or a request of the front's (none here) isn't the answer.
            if m.get("id") == rid and "method" not in m:
                return m

    def close(self):
        self.p.stdin.close()
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            self.p.kill()
        self.err.close()


class FrontClient(Client):
    """The same requests through salsa mcp's 2025-11-25 front: no HTTP status (None)."""

    front = True

    def __init__(self, state):
        super().__init__(state)
        self.plain = FrontProcess(state, ui=False)
        self.ui = FrontProcess(state, ui=True)

    def rpc(self, method, params=None, ui=False):
        return {"status": None, "body": (self.ui if ui else self.plain).request(method, {**(params or {}), "_meta": {"salsa/structuredContent": True}})}

    def close(self):
        self.plain.close()
        self.ui.close()


# Through the front there is no HTTP status: None stands for any. The front's results never have
# the 2026-only members.
def status_is(r, status):
    return r["status"] in (status, None)


def result_of(r, what):
    want(status_is(r, 200) and isinstance(r["body"], dict) and isinstance(r["body"].get("result"), dict),
         f"{what}: HTTP {r['status']} {short(r['body'])}")
    res = r["body"]["result"]
    if r["status"] is None:
        want(not {"resultType", "ttlMs", "cacheScope"} & set(res), f"{what}: the front left 2026 members: {short(res)}")
    return res


def rpc_error(r, status, code, what):
    b = r["body"]
    want(status_is(r, status) and isinstance(b, dict) and isinstance(b.get("error"), dict) and b["error"].get("code") == code,
         f"{what}: want HTTP {status} with JSON-RPC error {code}, got HTTP {r['status']} {short(b)}")
    return b["error"]


def ok_call(r, what):
    want(status_is(r, 200) and r["error"] is None and r["is_error"] is False and isinstance(r["sc"], dict),
         f"{what}: {short(r)}")
    if r["status"] is None:
        want("resultType" not in r["body"]["result"], f"{what}: the front left resultType")
    return r["sc"]


def refused(r, code, what):
    want(status_is(r, 200) and r["is_error"] is True and isinstance(r["sc"], dict) and r["sc"].get("code") == code,
         f"{what}: want the tool error {code}, got {short(r)}")


def unknown_tool(r, name, what):
    e = rpc_error(r, 200, -32602, what)
    want("Unknown tool" in e.get("message", "") and name in e.get("message", ""), f"{what}: the message {e.get('message')!r}")


def scenario(c, a):
    tools_file = json.loads((REPO / "api" / "mcp-tools.json").read_text())
    apps_file = json.loads((REPO / "api" / "mcp-app-tools.json").read_text())
    names = [t["name"] for t in tools_file]
    # annotate comes after request_human.
    want(names[-2:] == ["request_human", "annotate"] and len(names) == 11, f"api/mcp-tools.json's tools: {names}")
    want([t["name"] for t in apps_file] == ["live_view_ticket", "lease"], f"api/mcp-app-tools.json's tools: {short(apps_file)}")
    for t in apps_file:
        want(t.get("_meta") == APP_META, f"{t['name']}'s _meta in api/mcp-app-tools.json: {short(t.get('_meta'))}")

    # 1. Without the UI capability: gate 08's view, unchanged.
    res = result_of(c.rpc("tools/list"), "tools/list without the UI capability")
    want(res["tools"] == tools_file, "tools/list without the UI capability isn't api/mcp-tools.json exactly")
    want(all("_meta" not in t for t in res["tools"]), "a tool has _meta without the UI capability")
    if c.front:
        want(c.plain.init.get("capabilities") == {"tools": {"listChanged": False}},
             f"initialize's capabilities without the UI capability: {short(c.plain.init.get('capabilities'))}")
    else:
        d = result_of(c.rpc("server/discover"), "server/discover without the UI capability")
        want(d.get("capabilities") == {"tools": {}}, f"server/discover's capabilities without the UI capability: {short(d.get('capabilities'))}")
    for method, params in (("resources/list", {}), ("resources/read", {"uri": URI})):
        e = rpc_error(c.rpc(method, params), 404, -32601, f"{method} without the UI capability")
        want(not c.front or e.get("message") == UNSERVED, f"{method} without the UI capability: the front's message {e.get('message')!r}")
    for name, args in (("live_view_ticket", {"handle": "sh-" + "0" * 24, "jwk": JWK}),
                       ("lease", {"handle": "sh-" + "0" * 24, "op": "pause"})):
        unknown_tool(c.call(name, args), name, f"{name} without the UI capability")
    say("without the UI capability: tools/list is the file, discover has tools only, resources and app tools don't exist")

    # 2. With it.
    res = result_of(c.rpc("tools/list", ui=True), "tools/list with the UI capability")
    got = res["tools"]
    want([t["name"] for t in got] == names + ["live_view_ticket", "lease"],
         f"tools/list with the UI capability: {[t['name'] for t in got]}")
    for mine, theirs in zip(got, tools_file):
        bare = {k: v for k, v in mine.items() if k != "_meta"}
        want(bare == theirs, f"{theirs['name']}: tools/list changed more than _meta: {short(mine)}")
        if theirs["name"] in ("session_open", "request_human"):
            want(mine.get("_meta") == UI_META and list(mine)[-1] == "_meta",
                 f"{theirs['name']}: _meta {short(mine.get('_meta'))}, want {UI_META} after annotations")
        else:
            want("_meta" not in mine, f"{theirs['name']} has _meta: {short(mine.get('_meta'))}")
    want(got[-2:] == apps_file, f"the app tools in tools/list aren't api/mcp-app-tools.json's: {short(got[-2:])}")
    visible = dict(res)
    visible["tools"] = [t for t in got if "model" in t.get("_meta", {}).get("ui", {}).get("visibility", ["model", "app"])]
    size = len(compact(visible).encode())
    want(size <= 32768, f"tools/list's model-visible part is {size} bytes; at most 32,768")
    if c.front:
        want(c.ui.init.get("capabilities") == {"tools": {"listChanged": False}, "resources": {"listChanged": False}},
             f"initialize's capabilities with the UI capability: {short(c.ui.init.get('capabilities'))}")
    else:
        d = result_of(c.rpc("server/discover", ui=True), "server/discover with the UI capability")
        want(d.get("capabilities") == {"tools": {}, "resources": {}}, f"server/discover's capabilities: {short(d.get('capabilities'))}")
    say(f"with the UI capability: _meta.ui on session_open and request_human, the app tools last, {size} bytes model-visible")

    # 3. The resource.
    rl = result_of(c.rpc("resources/list", ui=True), "resources/list")
    cache = {} if c.front else {"ttlMs": 3600000, "cacheScope": "private"}
    want(rl.get("resources") == [RESOURCE] and {k: rl.get(k) for k in cache} == cache, f"resources/list: {short(rl)}")
    rr = result_of(c.rpc("resources/read", {"uri": URI}, ui=True), "resources/read")
    html = pathlib.Path(a.html).read_text(encoding="utf-8")
    contents = rr.get("contents")
    want(isinstance(contents, list) and len(contents) == 1, f"resources/read's contents: {short(contents)}")
    item = contents[0]
    want(item.get("uri") == URI and item.get("mimeType") == MIME, f"resources/read's item: {short({k: v for k, v in item.items() if k != 'text'})}")
    want(item.get("text") == html, f"resources/read's text isn't {a.html} byte for byte ({len(item.get('text') or '')} characters)")
    want(item.get("_meta") == {"ui": {"csp": {"connectDomains": [f"wss://127.0.0.1:{c.port}"]}, "prefersBorder": True}},
         f"resources/read's _meta: {short(item.get('_meta'))}")
    rpc_error(c.rpc("resources/read", {"uri": "ui://salsa/nothing"}, ui=True), 200, -32002, "resources/read of an unknown URI")
    say("resources/list and resources/read: the built file, its CSP's wss origin, prefersBorder")

    # 4. live_view_ticket.
    key = f"apps-{secrets.token_hex(4)}"
    vnc = ok_call(c.call("session_open", {"target": a.vnc, "open_key": key + "-vnc"}, ui=True), "session_open on the desktop")
    h = vnc["handle"]
    r = c.call("live_view_ticket", {"handle": h, "jwk": JWK}, ui=True)
    t = ok_call(r, "live_view_ticket on the desktop")
    want(list(t) == ["handle", "kind", "ticket", "url", "edge", "expires_at", "watch_url"], f"live_view_ticket's members: {list(t)}")
    want(t["handle"] == h and t["kind"] == "vnc" and isinstance(t["ticket"], str) and t["ticket"].startswith("v4.public."),
         f"live_view_ticket: {short({k: v for k, v in t.items() if k != 'ticket'})}")
    want(t["url"] == f"wss://127.0.0.1:{c.port}/swp/live" and isinstance(t["edge"], str) and t["edge"].startswith("e-"),
         f"live_view_ticket's url and edge: {t['url']} {t['edge']}")
    want(t["watch_url"] == f"https://127.0.0.1:{c.port}/app/sessions/{h}?kind=desktop", f"live_view_ticket's watch_url: {t['watch_url']}")
    exp = datetime.datetime.strptime(t["expires_at"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
    left = (exp - datetime.datetime.now(datetime.timezone.utc)).total_seconds()  # wall clock: expires_at is on it
    want(0 < left <= 61, f"live_view_ticket's expires_at is {left:.0f} s away; want at most 61")
    want(t["ticket"] not in (r["text"] or "") and (r["line"] or "").startswith(f"handle={h} kind=vnc url=wss://"),
         f"live_view_ticket's line: {r['line']!r}")
    refused(c.call("live_view_ticket", {"handle": h, "jwk": dict(JWK, d=JWK["x"])}, ui=True), "invalid_request", "a JWK with d")
    refused(c.call("live_view_ticket", {"handle": h, "jwk": JWK, "run_id": "other-run/lane"}, ui=True), "session_expired",
            "another run's live_view_ticket")
    ssh = ok_call(c.call("session_open", {"target": a.ssh, "open_key": key + "-ssh"}, ui=True), "session_open on the ssh target")
    hs = ssh["handle"]
    s = ok_call(c.call("live_view_ticket", {"handle": hs, "jwk": JWK}, ui=True), "live_view_ticket on the ssh session")
    want(s == {"handle": hs, "kind": "ssh", "ticket": None, "url": None, "edge": None, "expires_at": None,
               "watch_url": f"https://127.0.0.1:{c.port}/app/inbox"}, f"live_view_ticket on the ssh session: {short(s)}")
    say("live_view_ticket: a view ticket, its wss URL and watch URL on a desktop, nulls on ssh; no ticket in the line")

    # 5. lease, the embed's.
    p = ok_call(c.call("lease", {"handle": h, "op": "pause"}, ui=True), "lease pause")
    want(p == {"handle": h, "lease": {"state": "paused", "epoch": 1}, "watch_url": t["watch_url"]}, f"lease pause: {short(p)}")
    p = ok_call(c.call("lease", {"handle": h, "op": "take_over"}, ui=True), "lease take_over while paused")
    want(p["lease"] == {"state": "paused", "epoch": 1}, f"lease take_over while paused changed the lease: {short(p)}")
    back = c.page("POST", f"/api/v1/me/agent-sessions/{h}/lease", {"op": "hand_back"})
    want(back["status"] == 200 and back["body"].get("lease") == {"state": "agent", "epoch": 2}, f"the page's hand_back: {short(back)}")
    p = ok_call(c.call("lease", {"handle": h, "op": "take_over"}, ui=True), "lease take_over while the agent holds it")
    want(p["lease"] == {"state": "paused", "epoch": 3}, f"lease take_over didn't pause: {short(p)}")
    refused(c.call("lease", {"handle": h, "op": "hand_back"}, ui=True), "invalid_request", "lease hand_back")
    c.page("POST", f"/api/v1/me/agent-sessions/{h}/lease", {"op": "hand_back"})
    for handle in (h, hs):
        ok_call(c.call("session_close", {"handle": handle}), f"session_close {handle}")
    say("lease: pause and take_over only pause the agent; hand_back isn't an op")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", required=True)
    p.add_argument("--front", action="store_true", help="MCP 2025-11-25 through salsa mcp's front")
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("rpc")
    r.add_argument("method")
    r.add_argument("params", nargs="?", default="{}")
    r.add_argument("--ui", action="store_true")
    k = sub.add_parser("call")
    k.add_argument("tool")
    k.add_argument("args")
    k.add_argument("--ui", action="store_true")
    s = sub.add_parser("scenario")
    s.add_argument("--vnc", required=True)
    s.add_argument("--ssh", required=True)
    s.add_argument("--html", required=True)
    a = p.parse_args()
    c = FrontClient(a.state) if a.front else Client(a.state)
    try:
        if a.cmd == "rpc":
            print(json.dumps(c.rpc(a.method, json.loads(a.params), ui=a.ui)))
        elif a.cmd == "call":
            print(json.dumps(c.call(a.tool, json.loads(a.args), ui=a.ui)))
        else:
            scenario(c, a)
    finally:
        if a.front:
            c.close()


if __name__ == "__main__":
    main()
