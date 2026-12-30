#!/usr/bin/env python3
"""Gate 08's black-box probes of MCP. Run with `python3 -I`, from the gate's shell scripts, which
start a test sshd and `salsa serve --dev` (lib.sh, mcp_env) and export:

    SALSA_STATE  salsa serve's state directory (dev-agent.json, tls/cert.pem, stdout, stderr)
    SALSA_DEV_BIN  salsa-dev, whose `agent headers` gives each request its DPoP-bound token and
                 fresh proof, from dev-agent.json
    SALSA_PID    its pid             SALSA_BIN  the salsa binary     CONFIG  its --config file
    SPOOL        the test target's job spool ($HOME/.salsa/jobs)    W  a scratch directory
    REPO_ROOT    the repository

    mcp.py protocol   the endpoint, JSON-RPC, request metadata and headers, server/discover,
                      tools/list and api/mcp-tools.json, and argument failures
    mcp.py tools      every tool end to end, results and errors, and the logs
    mcp.py retry      execute-once and steps
    mcp.py lanes      lanes
    mcp.py waits      wait caps and progress; needs the client
                      "salsa-gate-short" with max_wait_ms 2000 in the config
    mcp.py cancel     dropped streams and shutdown; stops salsa serve
    mcp.py stdio      salsa mcp; restarts salsa serve
    mcp.py perf       prints {"run_ms": {"p50", "p95"}, ...}: warm shell_run calls through salsa mcp

Each prints what it checks, and the first failure ends it with exit status 1. Jobs are counted
by a unique marker that each job prints, in the spool's `out` files: the target side, which no
reply can fake.
"""

import base64
import hashlib
import http.client
import itertools
import json
import os
import queue
import re
import secrets
import signal
import socket
import ssl
import subprocess
import sys
import threading
import time
from pathlib import Path

V = "2026-07-28"
ENV = os.environ
REPO = Path(ENV.get("REPO_ROOT", "."))
SPOOL = Path(ENV.get("SPOOL", "/nonexistent"))
W = Path(ENV.get("W", "/tmp"))
H0 = "sh-" + "0" * 24
J0 = "j-" + "0" * 24
STEP_RE = r"^(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})$"
CALL_ID_RE = "^[A-Za-z0-9._:-]{1,128}$"
# LANE or RUN/LANE.
RUN_ID_RE = "^([A-Za-z0-9._:-]{1,64}/)?[A-Za-z0-9._:-]{1,64}$"
NO_ID = object()


class Fail(Exception):
    pass


def want(cond, msg):
    if not cond:
        raise Fail(msg)


def say(msg):
    print(f"ok: {msg}", flush=True)


def compact(obj):
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False)


def short(obj, n=300):
    s = obj if isinstance(obj, str) else compact(obj) if not isinstance(obj, bytes) else repr(obj)
    return s if len(s) <= n else s[:n] + "…"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def mark():
    return "M" + secrets.token_hex(6)


def now():
    return time.monotonic()


def alive(pid):
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except OSError:
        return False
    return stat.rsplit(")", 1)[1].split()[0] != "Z"


def wait_until(seconds, fn, what):
    deadline = now() + seconds
    while True:
        value = fn()
        if value:
            return value
        if now() > deadline:
            raise Fail(f"after {seconds} s, still not: {what}")
        time.sleep(0.05)


def render(v):
    if v is None:
        return "null"
    if v is True:
        return "true"
    if v is False:
        return "false"
    return str(v)


def hval(v):
    """A header value by the spec's rule: plain, or the base64 sentinel."""
    s = v if isinstance(v, str) else render(v)
    plain = (
        all(0x20 <= ord(c) <= 0x7E for c in s)
        and s == s.strip(" \t")
        and not (s.startswith("=?base64?") and s.endswith("?="))
    )
    return s if plain else "=?base64?" + base64.b64encode(s.encode()).decode() + "?="


# ---------------------------------------------------------------------------------------------
# HTTP


class Resp:
    def __init__(self, status, headers, ctype, raw, msgs, times):
        self.status, self.headers, self.ctype = status, headers, ctype
        self.raw, self.msgs, self.times = raw, msgs, times

    def answer(self):
        """The JSON-RPC response: the last message with a result or an error."""
        for m in reversed(self.msgs):
            if isinstance(m, dict) and ("result" in m or "error" in m):
                return m
        return None

    def notes(self):
        return [m for m in self.msgs if isinstance(m, dict) and "method" in m]


def read(conn, t0, on_msg=None):
    r = conn.getresponse()
    ctype = r.getheader("Content-Type") or ""
    headers = {k.lower(): v for k, v in r.getheaders()}
    msgs, times, raw = [], [], b""
    if ctype.startswith("text/event-stream"):
        data = []

        def event():
            if data:
                msgs.append(json.loads(b"\n".join(data)))
                times.append(now() - t0)
                data.clear()
                if on_msg:
                    on_msg(msgs[-1])

        while True:
            line = r.readline()
            if not line:
                break
            raw += line
            line = line.rstrip(b"\r\n")
            if line == b"":
                event()
            elif not line.startswith(b":"):
                field, _, value = line.partition(b":")
                if value.startswith(b" "):
                    value = value[1:]
                if field == b"data":
                    data.append(value)
        event()
    else:
        raw = r.read()
        if raw and ctype.startswith("application/json"):
            msgs.append(json.loads(raw))
            times.append(now() - t0)
            if on_msg:
                on_msg(msgs[-1])
    conn.close()
    return Resp(r.status, headers, ctype, raw, msgs, times)


DEV = ENV.get("SALSA_DEV_BIN") or str(REPO / "target" / "release" / "salsa-dev")
# Every access token a request carried, for the log checks.
TOKENS = []


def auth_headers(agent_file, method, url):
    """One request's DPoP headers: a new token and a fresh proof, from salsa-dev."""
    out = subprocess.run([DEV, "agent", "headers", "--agent-file", str(agent_file), "--method", method, "--url", url],
                         capture_output=True, text=True, timeout=60)
    want(out.returncode == 0, f"salsa-dev agent headers for {method} {url} exited {out.returncode}: {out.stderr.strip()[:300]}")
    h = {}
    for line in out.stdout.splitlines():
        name, _, value = line.partition(": ")
        h[name] = value
    TOKENS.append(h.get("Authorization", "").removeprefix("DPoP "))
    return h


class Server:
    def __init__(self, state=None):
        state = state or ENV["SALSA_STATE"]
        self.agent_file = Path(state, "dev-agent.json")
        api = json.loads(self.agent_file.read_text())
        self.url = api["url"]
        self.host, port = self.url[len("https://") :].rsplit(":", 1)
        self.port = int(port)
        self.ctx = ssl.create_default_context(cafile=str(Path(state, "tls", "cert.pem")))

    def auth(self, method="POST", path="/mcp", auth=True, **_):
        """A request's auth headers, made before its clock starts."""
        return auth_headers(self.agent_file, method, self.url + path) if auth else {}

    def start(self, body, headers=None, method="POST", path="/mcp", auth=True, timeout=90, ready=None):
        if body is None:
            data = None
        elif isinstance(body, (dict, list)):
            data = compact(body).encode()
        elif isinstance(body, str):
            data = body.encode()
        else:
            data = body
        h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
        h.update(ready if ready is not None else self.auth(method, path, auth))
        h.update(headers or {})
        conn = http.client.HTTPSConnection(self.host, self.port, context=self.ctx, timeout=timeout)
        conn.putrequest(method, path, skip_accept_encoding=True)
        for k, v in h.items():
            if v is not None:
                conn.putheader(k, v)
        conn.putheader("Content-Length", str(len(data or b"")))
        conn.endheaders(data)
        return conn

    def post(self, body, headers=None, **kw):
        ready = self.auth(**kw)
        t0 = now()
        return read(self.start(body, headers, ready=ready, **kw), t0)


class Pending(threading.Thread):
    """A request on a connection of its own, read by a thread. drop() closes the connection."""

    def __init__(self, srv, req):
        super().__init__(daemon=True)
        body, headers = req
        ready = srv.auth()
        self.t0 = now()
        self.conn = srv.start(body, headers, ready=ready)
        self.resp, self.error, self.first = None, None, threading.Event()
        self.start()

    def run(self):
        try:
            self.resp = read(self.conn, self.t0, on_msg=lambda m: self.first.set())
        except Exception as e:  # a dropped connection, on purpose or not
            self.error = e

    def drop(self):
        try:
            self.conn.sock.shutdown(socket.SHUT_RDWR)
        except (OSError, AttributeError):
            pass
        self.conn.close()

    def result(self, seconds):
        self.join(seconds)
        want(not self.is_alive(), f"a request got no answer within {seconds} s")
        want(self.resp is not None, f"a request failed: {self.error!r}")
        return self.resp


# ---------------------------------------------------------------------------------------------
# JSON-RPC and MCP

_ids = itertools.count(1000)


def meta(client="salsa-gate", progress=None, info=True):
    m = {"io.modelcontextprotocol/protocolVersion": V, "salsa/structuredContent": True, "io.modelcontextprotocol/clientCapabilities": {}}
    if info:
        m["io.modelcontextprotocol/clientInfo"] = {"name": client, "version": "8"}
    if progress is not None:
        m["progressToken"] = progress
    return m


def rpc_headers(method, params):
    h = {"MCP-Protocol-Version": V, "Mcp-Method": method}
    if method == "tools/call" and isinstance(params, dict):
        if isinstance(params.get("name"), str):
            h["Mcp-Name"] = hval(params["name"])
        args = params.get("arguments")
        if isinstance(args, dict) and isinstance(args.get("handle"), (str, int, bool)):
            h["Mcp-Param-Handle"] = hval(args["handle"])
    return h


def msg(method, params, id):
    return {"jsonrpc": "2.0", "id": id, "method": method, "params": params}


def req(method, params, id=None, headers=None, client="salsa-gate", progress=None, info=True, add_meta=True):
    """(body, headers) of a request, with proper metadata and headers unless overridden."""
    params = dict(params) if isinstance(params, dict) else params
    if add_meta:
        params["_meta"] = meta(client, progress, info)
    h = rpc_headers(method, params)
    h.update(headers or {})
    return msg(method, params, next(_ids) if id is None else id), h


def tool_req(name, args, **kw):
    return req("tools/call", {"name": name, "arguments": args}, **kw)


def call(srv, method, params=None, **kw):
    body, h = req(method, params or {}, **kw)
    return srv.post(body, h)


def rpc_error(resp, status, code, id=NO_ID, what=""):
    want(resp.status == status, f"{what}: HTTP {resp.status}, want {status}: {short(resp.raw)}")
    want(resp.ctype.startswith("application/json"), f"{what}: Content-Type {resp.ctype!r}")
    a = resp.answer()
    want(a is not None and a.get("jsonrpc") == "2.0", f"{what}: no JSON-RPC error body: {short(resp.raw)}")
    e = a.get("error")
    want(isinstance(e, dict) and e.get("code") == code, f"{what}: want error {code}, got {short(a)}")
    want(isinstance(e.get("message"), str) and e["message"], f"{what}: an error without a message")
    if id is NO_ID:
        want("id" not in a, f"{what}: an error before the id is known has no id member: {short(a)}")
    else:
        want(a.get("id") == id and type(a.get("id")) is type(id), f"{what}: id {a.get('id')!r}, want {id!r}")
    return e


def server_info(result, what):
    want(result.get("resultType") == "complete", f"{what}: resultType {result.get('resultType')!r}")
    info = (result.get("_meta") or {}).get("io.modelcontextprotocol/serverInfo") or {}
    want(info.get("name") == "salsa" and isinstance(info.get("version"), str), f"{what}: serverInfo {info!r}")


JOB = ["job", "status", "exit_code", "timed_out", "offset", "next_offset", "head", "tail", "omitted", "screen", "withheld"]
LINE_KEYS = {
    "session_open": ["handle", "target", "created", "run_id", "step"],
    "session_close": ["handle", "closed"],
    "shell_run": ["job", "status", "exit_code", "timed_out", "offset", "next_offset", "replayed", "step"],
    "shell_write": ["job", "status", "exit_code", "timed_out", "offset", "next_offset", "replayed", "step"],
    "wait_event": ["event", "job", "status", "exit_code", "timed_out", "offset", "next_offset", "step"],
    "fs_read": ["size", "sha256", "offset", "next_offset", "truncated", "encoding", "step"],
    "fs_write": ["size", "sha256", "created", "replacements", "replayed", "step"],
}
SC_KEYS = {
    "session_open": {"handle", "target", "open_key", "idle_ttl_ms", "created", "run_id", "step"},
    "session_close": {"handle", "closed"},
    "shell_run": set(JOB) | {"handle", "run_id", "step", "replayed"},
    "shell_write": set(JOB) | {"handle", "run_id", "step", "replayed"},
    "wait_event": set(JOB) | {"event", "handle", "run_id", "step"},
    "fs_read": {"path", "size", "sha256", "offset", "next_offset", "truncated", "encoding", "content", "handle", "run_id", "step"},
    "fs_write": {"path", "size", "sha256", "created", "replacements", "handle", "run_id", "step", "replayed"},
}
ERROR_LINE = re.compile(r"^error code=([a-z_]+) retryable=(true|false): (.+)$", re.S)


def expected_body(name, sc):
    if name in ("shell_run", "shell_write", "wait_event"):
        if sc["screen"] is not None:
            lines = sc["screen"]["lines"]
            used = max((i + 1 for i, l in enumerate(lines) if l), default=0)
            out = "".join(l + "\n" for l in lines[:used])
            # What a person typed is left out, and said.
            for w in sc["withheld"]:
                out += (f"[salsa: this screen leaves out the output bytes {w['from']} to {w['to']}, which came "
                        "while a person held this job for your login or 2fa request]\n")
            return out
        out = sc["head"]
        if sc["omitted"] is not None:
            f, t = sc["omitted"]["from"], sc["omitted"]["to"]
            if out and not out.endswith("\n"):
                out += "\n"
            out += f"[salsa: {t - f} bytes omitted, offsets {f} to {t}; read them with offset {f}]\n"
        out += sc["tail"]
        for w in sc["withheld"]:
            if out and not out.endswith("\n"):
                out += "\n"
            out += (f"[salsa: the output bytes {w['from']} to {w['to']} came while a person held this job "
                    "for your login or 2fa request: each shows as *]\n")
        return out
    if name == "fs_read":
        out, left = sc["content"], sc["size"] - sc["next_offset"]
        want(sc["truncated"] is (left > 0), f"fs_read: truncated {sc['truncated']} with {left} bytes left")
        if out and left:
            out += "" if out.endswith("\n") else "\n"
            out += f"[salsa: the file goes on for {left} bytes; read them with offset {sc['next_offset']}]\n"
        return out
    return ""


class T:
    """A tools/call answer."""

    def __init__(self, resp, name, id, what=""):
        self.resp, self.name = resp, name
        self.what = what or name
        want(resp.status == 200, f"{self.what}: HTTP {resp.status}: {short(resp.raw)}")
        a = resp.answer()
        want(a is not None, f"{self.what}: no JSON-RPC answer: {short(resp.raw)}")
        want(a.get("id") == id, f"{self.what}: answer id {a.get('id')!r}, want {id!r}")
        want("result" in a, f"{self.what}: a JSON-RPC error instead of a tool result: {short(a)}")
        self.r = a["result"]
        server_info(self.r, self.what)
        self.sc = self.r.get("structuredContent")
        self.content = self.r.get("content")
        self.line = self.body = None

    def ok(self):
        w, r, sc = self.what, self.r, self.sc
        want(r.get("isError") is False, f"{w}: isError {r.get('isError')!r}: {short(self.content)}")
        c = self.content
        want(
            isinstance(c, list)
            and 1 <= len(c) <= 2
            and all(isinstance(i, dict) and set(i) == {"type", "text"} and i["type"] == "text" and isinstance(i["text"], str) for i in c),
            f"{w}: content must be one or two text items: {short(c)}",
        )
        line = c[-1]["text"]
        want("\n" not in line and "\r" not in line, f"{w}: the summary line holds a newline: {line!r}")
        want(isinstance(sc, dict), f"{w}: no structuredContent")
        want(set(sc) == SC_KEYS[self.name], f"{w}: structuredContent keys {sorted(sc)}, want {sorted(SC_KEYS[self.name])}")
        pairs = [p.split("=", 1) for p in line.split(" ")]
        want(all(len(p) == 2 for p in pairs), f"{w}: the summary line isn't key=value pairs: {line!r}")
        want([k for k, _ in pairs] == LINE_KEYS[self.name], f"{w}: summary keys {[k for k, _ in pairs]}, want {LINE_KEYS[self.name]}")
        for k, v in pairs:
            want(render(sc[k]) == v, f"{w}: the line says {k}={v}, structuredContent has {sc[k]!r}")
        if "step" in sc:
            want(isinstance(sc["step"], str) and re.match(STEP_RE, sc["step"]), f"{w}: step {sc['step']!r}")
        body = expected_body(self.name, sc)
        if body:
            want(len(c) == 2 and c[0]["text"] == body, f"{w}: the body item {short(c[0]['text'] if len(c) == 2 else None)}, want {short(body)}")
        else:
            want(len(c) == 1, f"{w}: a body item although the body is empty: {short(c)}")
        self.line, self.body = line, body
        return self

    def error(self, code):
        w, r, sc = self.what, self.r, self.sc
        want(r.get("isError") is True, f"{w}: want the tool error {code}, got isError {r.get('isError')!r}: {short(self.content)}")
        c = self.content
        want(isinstance(c, list) and len(c) == 1 and set(c[0]) == {"type", "text"} and c[0]["type"] == "text", f"{w}: an error's content is one text item: {short(c)}")
        line = c[0]["text"]
        want("\n" not in line and "\r" not in line, f"{w}: the error line holds a newline: {line!r}")
        m = ERROR_LINE.match(line)
        want(m is not None, f"{w}: the error line isn't 'error code=… retryable=…: …': {line!r}")
        want(isinstance(sc, dict) and set(sc) == {"code", "message", "retryable"}, f"{w}: error structuredContent {short(sc)}")
        want(sc["code"] == code, f"{w}: code {sc['code']} ({sc['message']}), want {code}")
        want(m.group(1) == sc["code"] and m.group(2) == render(sc["retryable"]) and m.group(3) == sc["message"], f"{w}: the line {line!r} doesn't mirror {short(sc)}")
        # recording_behind is retryable too.
        want(sc["retryable"] is (code in ("target_unavailable", "recording_behind")), f"{w}: retryable {sc['retryable']} for {code}")
        return self


def tool(srv, name, args, what="", **kw):
    body, h = tool_req(name, args, **kw)
    return T(srv.post(body, h), name, body["id"], what or f"{name} {short(args, 160)}")


def as_tool(pending, req_body, name):
    return T(pending.result(60), name, req_body[0]["id"])


def session(srv, key, run_id=None):
    args = {"target": "dev-ssh", "open_key": key}
    if run_id:
        args["run_id"] = run_id
    return tool(srv, "session_open", args).ok().sc["handle"]


def run(srv, handle, cmd, client="salsa-gate", info=True, progress=None, **kw):
    """shell_run of CMD with login false; KW are further arguments."""
    args = {"handle": handle, "cmd": cmd, "login": False}
    args.update(kw)
    return tool(srv, "shell_run", args, client=client, info=info, progress=progress)


def next_step(step):
    e, f, s = step.split(".")
    return f"{e}.{f}.{int(s) + 1}"


def jobs_with(marker):
    if not SPOOL.is_dir():
        return []
    found = []
    for d in SPOOL.iterdir():
        try:
            if marker.encode() in (d / "out").read_bytes():
                found.append(d.name)
        except OSError:
            pass
    return sorted(found)


def exit_of(job):
    try:
        return int((SPOOL / job / "exit").read_text().strip())
    except (OSError, ValueError):
        return None


def out_of(job):
    try:
        return (SPOOL / job / "out").read_bytes()
    except OSError:
        return b""


def finished_normally(job, seconds, what):
    wait_until(seconds, lambda: exit_of(job) is not None, f"{what}: job {job} ended")
    want(exit_of(job) == 0, f"{what}: job {job} exited {exit_of(job)}: something stopped it")
    want(b"end" in out_of(job), f"{what}: job {job} didn't reach its end: {out_of(job)!r}")


# ---------------------------------------------------------------------------------------------
# protocol

# The desktop tools (observe, act), request_human and annotate come after the first.
ORDER = ["session_open", "session_close", "shell_run", "shell_write", "fs_read", "fs_write", "wait_event",
         "observe", "act", "request_human", "annotate"]
TITLES = {
    "session_open": "Open a session",
    "session_close": "Close a session",
    "shell_run": "Run a command",
    "shell_write": "Write to a job",
    "fs_read": "Read a file",
    "fs_write": "Write or edit a file",
    "wait_event": "Wait for a job",
    "observe": "See the screen",
    "act": "Use the pointer and keyboard",
    "request_human": "Ask for a person",
    "annotate": "Draw on the person's view",
}
ACT = {"readOnlyHint": False, "destructiveHint": True, "idempotentHint": True, "openWorldHint": False}
ANNOTATIONS = {
    "session_open": {"readOnlyHint": False, "destructiveHint": False, "idempotentHint": True, "openWorldHint": False},
    "session_close": {"readOnlyHint": False, "destructiveHint": True, "idempotentHint": False, "openWorldHint": False},
    "shell_run": ACT,
    "shell_write": {"readOnlyHint": False, "destructiveHint": True, "idempotentHint": False, "openWorldHint": False},
    "fs_read": {"readOnlyHint": True, "openWorldHint": False},
    "fs_write": ACT,
    "wait_event": {"readOnlyHint": True, "openWorldHint": False},
    "observe": {"readOnlyHint": True, "openWorldHint": False},
    "act": ACT,
    "request_human": {"readOnlyHint": False, "destructiveHint": False, "idempotentHint": True, "openWorldHint": False},
    "annotate": {"readOnlyHint": False, "destructiveHint": False, "idempotentHint": False, "openWorldHint": False},
}
# tool -> (required, optional)
PROPS = {
    # image, the image profile of a desktop session; target or ephemeral (a sandbox for the
    # session alone), exactly one, which the server checks.
    "session_open": (["open_key"], ["target", "ephemeral", "idle_ttl_ms", "run_id", "image"]),
    "session_close": (["handle"], ["run_id"]),
    "shell_run": (
        ["handle", "cmd"],
        ["workdir", "env", "login", "shell", "stdin", "tty", "cols", "rows", "view", "yield_ms", "timeout_ms",
         "max_output_tokens", "justification", "sudo", "sudo_secret_ref", "step", "call_id", "run_id"],
    ),
    "shell_write": (
        ["handle", "job"],
        ["chars", "eof", "signal", "offset", "yield_ms", "max_output_tokens", "view", "step", "call_id", "run_id"],
    ),
    "fs_read": (["handle", "path"], ["offset", "limit", "run_id"]),
    "fs_write": (["handle", "path", "if_match"], ["content", "encoding", "edit", "step", "call_id", "run_id"]),
    # A job or an approval (approval_id); exactly one, which the server checks.
    "wait_event": (["handle"], ["job", "approval_id", "offset", "timeout_ms", "max_output_tokens", "view", "run_id"]),
    # settle, on both.
    "observe": (["handle"], ["region", "space", "if_changed_since", "max_bytes", "draw_cursor", "settle", "run_id"]),
    # model_safety, a model's safety checks, which hold the act for confirmation.
    "act": (["handle", "actions"], ["space", "return", "settle", "justification", "model_safety", "step", "call_id",
                                    "run_id"]),
    # A person asked in; MCP only (REST's is gate 68's).
    "request_human": (["handle", "kind", "reason"], ["timeout_ms", "run_id"]),
    # The agent's marks, REST's annotate.
    "annotate": (["handle"], ["marks", "space", "clear", "ttl_ms", "run_id"]),
}
# Tools with no REST operation, whose fields have no OpenAPI twin to compare.
NO_REST = {"request_human"}
REST_SCHEMA = {
    "session_open": "SessionOpenRequest",
    "shell_run": "ShellRunRequest",
    "shell_write": "ShellWriteRequest",
    "fs_read": "FsReadRequest",
    "fs_write": "FsWriteRequest",
    "wait_event": "ShellWriteRequest",
    "observe": "ObserveRequest",
    "act": "ActRequest",
    "annotate": "AnnotateRequest",
}
# session_open's ephemeral is MCP's; REST registers sandboxes with POST /targets.
MCP_ONLY = {"handle", "job", "approval_id", "step", "call_id", "run_id", "ephemeral"}
# items, minItems and maxItems are for act's actions.
KEYWORDS = {"type", "description", "enum", "minimum", "maximum", "minLength", "maxLength", "pattern", "default",
            "properties", "required", "additionalProperties", "x-mcp-header", "items", "minItems", "maxItems"}
MUST_SAY = {
    "shell_run": ["wait_event", "25"],
    "shell_write": ["signal"],
    "fs_write": ["if_match", "absent"],
    "wait_event": ["read-only"],
    "session_open": ["rdp", "image"],
    # settle on both, and act's stale_observation.
    "observe": ["if_changed_since", "region", "settle"],
    # model_safety and the result's acknowledged.
    "act": ["step", "return", "wait", "confirmation", "approval_required", "settle", "stale_observation", "model_safety",
            "acknowledged"],
    # How the agent waits for the person.
    "request_human": ["wait_event", "lease_returned", "timeout_ms"],
    "annotate": ["request_human", "clear", "ttl_ms", "observe"],
}
INSTRUCTIONS_SAY = ["session_open", "wait_event", "next_offset", "if_match", "call_id", "run_id", "observe",
                    "settle", "stale_observation"]


def walk(schema, where, headers):
    want(isinstance(schema, dict), f"{where}: a schema must be an object")
    extra = set(schema) - KEYWORDS
    want(not extra, f"{where}: keywords {sorted(extra)} aren't allowed")
    if "type" in schema:
        want(isinstance(schema["type"], str), f"{where}: type must be one string, not {schema['type']!r}")
    if "x-mcp-header" in schema:
        headers.append((where, schema["x-mcp-header"]))
    for name, sub in (schema.get("properties") or {}).items():
        walk(sub, f"{where}.{name}", headers)
    if isinstance(schema.get("additionalProperties"), dict):
        walk(schema["additionalProperties"], f"{where}[*]", headers)
    if isinstance(schema.get("items"), dict):
        walk(schema["items"], f"{where}[]", headers)


def same_rules(where, mine, theirs):
    t = theirs.get("type")
    if t is not None:
        ts = [x for x in (t if isinstance(t, list) else [t]) if x != "null"]
        want(len(ts) == 1 and mine.get("type") == ts[0], f"{where}: type {mine.get('type')!r}, REST's is {t!r}")
    else:
        want(mine.get("type") == "string", f"{where}: type {mine.get('type')!r}; REST gives only an enum of strings")
    for k in ("minimum", "maximum", "minLength", "maxLength", "pattern"):
        want(mine.get(k) == theirs.get(k), f"{where}: {k} is {mine.get(k)!r}, the OpenAPI document's is {theirs.get(k)!r}")
    enum = [e for e in theirs["enum"] if e is not None] if "enum" in theirs else None
    want(mine.get("enum") == enum, f"{where}: enum {mine.get('enum')!r}, want {enum!r}")


def same_deep(where, mine, theirs):
    """same_rules, and for an object (region, image, an action) its properties and required,
    closed on both sides, or for an array (actions, a drag's path) its bounds and items, all the way
    down."""
    t = theirs.get("type")
    ts = [x for x in (t if isinstance(t, list) else [t]) if x != "null"] if t is not None else []
    if ts == ["object"]:
        want(mine.get("type") == "object" and mine.get("additionalProperties") is False
             and theirs.get("additionalProperties") is False, f"{where}: a closed object on both sides")
        want(set(mine.get("properties", {})) == set(theirs.get("properties", {})),
             f"{where}: properties {sorted(mine.get('properties', {}))}, REST's {sorted(theirs.get('properties', {}))}")
        want(sorted(mine.get("required", [])) == sorted(theirs.get("required", [])),
             f"{where}: required {mine.get('required')}, REST's {theirs.get('required')}")
        for q, sub in theirs.get("properties", {}).items():
            same_deep(f"{where}.{q}", mine["properties"][q], sub)
    elif ts == ["array"]:
        want(mine.get("type") == "array", f"{where}: type {mine.get('type')!r}, REST's is an array")
        for k in ("minItems", "maxItems"):
            want(mine.get(k) == theirs.get(k), f"{where}: {k} is {mine.get(k)!r}, the OpenAPI document's is {theirs.get(k)!r}")
        same_deep(f"{where}[]", mine.get("items", {}), theirs.get("items", {}))
    else:
        same_rules(where, mine, theirs)


def check_definitions(defs):
    from jsonschema import Draft202012Validator

    want(isinstance(defs, list) and [d.get("name") for d in defs] == ORDER, f"api/mcp-tools.json: tools {[d.get('name') for d in defs]}, want {ORDER}")
    openapi = json.loads((REPO / "api" / "openapi.json").read_text())["components"]["schemas"]
    for d in defs:
        name = d["name"]
        want(set(d) == {"name", "title", "description", "inputSchema", "annotations"}, f"{name}: keys {sorted(d)}")
        want(d["title"] == TITLES[name], f"{name}: title {d['title']!r}")
        want(d["annotations"] == ANNOTATIONS[name], f"{name}: annotations {d['annotations']!r}, want {ANNOTATIONS[name]!r}")
        desc = d["description"]
        want(isinstance(desc, str) and 1 <= len(desc.encode()) <= 2000, f"{name}: the description is {len(desc.encode())} bytes; 1 to 2,000")
        for s in MUST_SAY.get(name, []):
            want(s in desc, f"{name}: the description doesn't mention {s!r}")
        s = d["inputSchema"]
        want(set(s) == {"type", "properties", "required", "additionalProperties"} and s["type"] == "object" and s["additionalProperties"] is False,
             f"{name}: inputSchema must be a closed object with properties and required: {sorted(s)}")
        Draft202012Validator.check_schema(s)
        headers = []
        walk(s, name, headers)
        req, opt = PROPS[name]
        props = s["properties"]
        want(set(props) == set(req) | set(opt), f"{name}: properties {sorted(props)}, want {sorted(set(req) | set(opt))}")
        want(sorted(s["required"]) == sorted(req), f"{name}: required {s['required']}, want {req}")
        if "handle" in props:
            want(headers == [(f"{name}.handle", "Handle")], f"{name}: x-mcp-header must be exactly on handle: {headers}")
            h = {k: v for k, v in props["handle"].items() if k != "description"}
            want(h == {"type": "string", "pattern": "^sh-[0-9a-f]{24}$", "x-mcp-header": "Handle"}, f"{name}.handle: {props['handle']!r}")
            want(isinstance(props["handle"].get("description"), str), f"{name}.handle: no description")
        else:
            want(headers == [], f"{name}: no property may have x-mcp-header: {headers}")
        for field, pattern in (("step", STEP_RE), ("call_id", CALL_ID_RE), ("run_id", RUN_ID_RE)):
            if field in props:
                want(props[field].get("type") == "string" and props[field].get("pattern") == pattern, f"{name}.{field}: {props[field]!r}")
        if name == "wait_event":
            t = props["timeout_ms"]
            want(t.get("type") == "integer" and t.get("minimum") == 0 and t.get("maximum") == 300000, f"wait_event.timeout_ms: {t!r}")
        if name in NO_REST:
            continue
        theirs = openapi[REST_SCHEMA[name]]["properties"] if name in REST_SCHEMA else {}
        rest = [p for p in props if p not in MCP_ONLY and not (name == "wait_event" and p == "timeout_ms")]
        want_rest = {"offset", "max_output_tokens", "view"} if name == "wait_event" else set(theirs)
        want(set(rest) == want_rest, f"{name}: REST fields {sorted(rest)}, want {sorted(want_rest)} (api/openapi.json)")
        for p in rest:
            where = f"{name}.{p}"
            if p == "env":
                want(props[p].get("type") == "object" and props[p].get("additionalProperties") == {"type": "string"}, f"{where}: {short(props[p])}")
            elif p == "edit":
                e = props[p]
                want(e.get("type") == "object" and e.get("additionalProperties") is False, f"{where}: a closed object")
                want(set(e.get("properties", {})) == set(theirs[p]["properties"]), f"{where}: properties {sorted(e.get('properties', {}))}")
                want(sorted(e.get("required", [])) == sorted(theirs[p]["required"]), f"{where}: required {e.get('required')}")
                for q, sub in theirs[p]["properties"].items():
                    same_rules(f"{where}.{q}", e["properties"][q], sub)
            else:
                same_deep(where, props[p], theirs[p])


def cmd_protocol():
    srv = Server()
    defs = json.loads((REPO / "api" / "mcp-tools.json").read_text())
    check_definitions(defs)
    say("api/mcp-tools.json follows the schema rules")

    r = call(srv, "tools/list", {})
    want(r.status == 200 and r.ctype.startswith("application/json"), f"tools/list: HTTP {r.status} {r.ctype}")
    res = r.answer()["result"]
    want(set(res) == {"resultType", "tools", "ttlMs", "cacheScope", "_meta"}, f"tools/list: keys {sorted(res)}")
    server_info(res, "tools/list")
    want(res["tools"] == defs, "tools/list doesn't serve api/mcp-tools.json exactly")
    want(res["ttlMs"] == 3600000 and res["cacheScope"] == "private", f"tools/list: ttlMs {res['ttlMs']} cacheScope {res['cacheScope']}")
    size = len(compact(res).encode())
    want(size <= 32768, f"tools/list's result is {size} bytes; at most 32,768")
    again = call(srv, "tools/list", {}).answer()["result"]
    want(compact(again["tools"]) == compact(res["tools"]), "tools/list changed between two calls")
    say(f"tools/list serves the file, {size} bytes, the same every time")

    d = call(srv, "server/discover", {}).answer()["result"]
    want(set(d) == {"resultType", "supportedVersions", "capabilities", "instructions", "ttlMs", "cacheScope", "_meta"}, f"server/discover: keys {sorted(d)}")
    server_info(d, "server/discover")
    want(d["supportedVersions"] == [V] and d["capabilities"] == {"tools": {}}, f"server/discover: {short(d)}")
    want(d["ttlMs"] == 3600000 and d["cacheScope"] == "private", f"server/discover: ttlMs {d['ttlMs']} cacheScope {d['cacheScope']}")
    ins = d["instructions"]
    want(isinstance(ins, str) and 1 <= len(ins.encode()) <= 2000, f"instructions: {len(ins.encode())} bytes; 1 to 2,000")
    for s in INSTRUCTIONS_SAY:
        want(s in ins, f"instructions don't mention {s!r}")
    say("server/discover")

    # Transport.
    for method in ("GET", "DELETE", "PUT"):
        r = srv.post(None, method=method)
        want(r.status == 405 and r.headers.get("allow") == "POST" and r.raw == b"", f"{method} /mcp: HTTP {r.status}, Allow {r.headers.get('allow')!r}, body {short(r.raw)}")
    body, h = req("server/discover", {})
    rpc_error(srv.post(body, {**h, "Origin": "https://evil.example"}), 403, -32600, what="a foreign Origin")
    r = srv.post(body, {**h, "Origin": f"https://{srv.host}:{srv.port}"})
    want(r.status == 200 and "result" in r.answer(), f"the server's own Origin: HTTP {r.status} {short(r.raw)}")
    r = srv.post(body, h, auth=False)
    rpc_error(r, 401, -32600, what="no token")
    want(r.headers.get("www-authenticate") == 'DPoP algs="ES256"', f"401 without WWW-Authenticate: DPoP algs=\"ES256\": {r.headers.get('www-authenticate')!r}")
    rpc_error(srv.post(body, {**h, "Authorization": "Bearer " + "0" * 64}), 401, -32600, what="a Bearer token")
    data = compact(body).encode()
    rpc_error(srv.post(data + b" " * (5 * 1024 * 1024 + 1 - len(data)), h), 413, -32600, what="a body of 5 MiB + 1")
    r = srv.post(data + b" " * (5 * 1024 * 1024 - len(data)), h)
    want(r.status == 200 and "result" in r.answer(), f"a body of exactly 5 MiB: HTTP {r.status}")
    say("405, 403 and the own origin, 401, 413")

    rpc_error(srv.post(b"{not json", h), 400, -32700, what="not JSON")
    rpc_error(srv.post([body], h), 400, -32600, what="a batch")
    for bad in ({"jsonrpc": "2.0", "id": 1}, {"jsonrpc": "1.0", "id": 1, "method": "server/discover", "params": body["params"]},
                {"jsonrpc": "2.0", "id": None, "method": "server/discover", "params": body["params"]},
                {"jsonrpc": "2.0", "id": 1.5, "method": "server/discover", "params": body["params"]},
                {"jsonrpc": "2.0", "id": 1, "result": {}}):
        r = srv.post(bad, h)
        want(r.status == 400 and r.answer() and r.answer().get("error", {}).get("code") == -32600, f"{short(bad)}: HTTP {r.status} {short(r.raw)}")
    for note in ({"jsonrpc": "2.0", "method": "notifications/initialized"},
                 {"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}):
        r = srv.post(note, {})
        want(r.status == 202 and r.raw == b"", f"a notification: HTTP {r.status} {short(r.raw)}, want 202 with no body")
    say("-32700, -32600 and notifications")

    # Request metadata and headers.
    def bad(what, status, code, params=None, headers=None, method="server/discover", add_meta=True, id=7):
        b, hh = req(method, params if params is not None else {}, id=id, add_meta=add_meta)
        hh.update(headers or {})
        return rpc_error(srv.post(b, {k: v for k, v in hh.items()}), status, code, id=id, what=what)

    bad("no MCP-Protocol-Version", 400, -32020, headers={"MCP-Protocol-Version": None})
    bad("no _meta", 400, -32602, add_meta=False)
    bad("no clientCapabilities", 400, -32602, add_meta=False,
        params={"_meta": {"io.modelcontextprotocol/protocolVersion": V}})
    bad("a protocolVersion that isn't a string", 400, -32602, add_meta=False,
        params={"_meta": {"io.modelcontextprotocol/protocolVersion": 2026, "io.modelcontextprotocol/clientCapabilities": {}}})
    bad("params that aren't an object", 400, -32602, add_meta=False, params=[])
    bad("the header differs from _meta", 400, -32020, headers={"MCP-Protocol-Version": "2025-11-25"})
    e = bad("an unsupported version", 400, -32022, add_meta=False, headers={"MCP-Protocol-Version": "2025-11-25"},
            params={"_meta": {"io.modelcontextprotocol/protocolVersion": "2025-11-25", "io.modelcontextprotocol/clientCapabilities": {}}})
    want(e.get("data") == {"supported": [V], "requested": "2025-11-25"}, f"-32022's data: {e.get('data')!r}")
    bad("no Mcp-Method", 400, -32020, headers={"Mcp-Method": None})
    bad("another Mcp-Method", 400, -32020, headers={"Mcp-Method": "tools/list"})
    bad("Mcp-Method in capitals", 400, -32020, headers={"Mcp-Method": "SERVER/DISCOVER"})
    b, hh = req("server/discover", {}, id="s-1")
    r = srv.post(b, {**hh, "Mcp-Method": " \tserver/discover  ", "MCP-Protocol-Version": f"  {V} "})
    want(r.status == 200 and r.answer().get("id") == "s-1", f"padded header values must be accepted: HTTP {r.status} {short(r.raw)}")
    say("protocol version, _meta and Mcp-Method rules; padded values; a string id")

    close = {"name": "session_close", "arguments": {"handle": H0}}
    bad("a tool name that isn't a string", 400, -32602, method="tools/call", params={"name": 5, "arguments": {}}, headers={"Mcp-Name": "5"})
    bad("no Mcp-Name", 400, -32020, method="tools/call", params=close, headers={"Mcp-Name": None})
    bad("another Mcp-Name", 400, -32020, method="tools/call", params=close, headers={"Mcp-Name": "session_open"})
    for v in ("=?base64?c2Vzc2lvbl9jbG9zZQ?=", "=?base64?c2Vzc2lv!!!bl9jbG9zZQ==?=", "=?base64?/w==?="):
        bad(f"Mcp-Name {v}", 400, -32020, method="tools/call", params=close, headers={"Mcp-Name": v})
    tool(srv, "session_close", {"handle": H0}, headers={"Mcp-Name": "=?base64?" + base64.b64encode(b"session_close").decode() + "?="}).error("session_expired")
    bad("no Mcp-Param-Handle", 400, -32020, method="tools/call", params=close, headers={"Mcp-Param-Handle": None})
    bad("another Mcp-Param-Handle", 400, -32020, method="tools/call", params=close, headers={"Mcp-Param-Handle": "sh-" + "1" * 24})
    bad("an invalid base64 Mcp-Param-Handle", 400, -32020, method="tools/call", params=close, headers={"Mcp-Param-Handle": "=?base64?c2g?="})
    tool(srv, "session_close", {"handle": H0}, headers={"Mcp-Param-Handle": "=?base64?" + base64.b64encode(H0.encode()).decode() + "?="}).error("session_expired")
    tool(srv, "session_close", {"handle": H0}, headers={"Mcp-Param-Handle": f"  {H0}\t"}).error("session_expired")
    tool(srv, "session_close", {}, headers={"Mcp-Param-Handle": "anything"}).error("invalid_request")
    tool(srv, "session_close", {"handle": 5}).error("invalid_request")
    bad("an integer handle and another header", 400, -32020, method="tools/call", params={"name": "session_close", "arguments": {"handle": 5}}, headers={"Mcp-Param-Handle": "6"})
    bad("an object handle", 400, -32020, method="tools/call", params={"name": "session_close", "arguments": {"handle": {"a": 1}}}, headers={"Mcp-Param-Handle": None})
    b, hh = req("tools/call", {"name": "=?base64?abc", "arguments": {}}, id=8)
    want(hh["Mcp-Name"] == "=?base64?abc", "the probe's own encoder")
    rpc_error(srv.post(b, hh), 200, -32602, id=8, what="a literal name with only the sentinel's prefix")
    say("Mcp-Name and Mcp-Param-Handle rules, the base64 sentinel")

    for m in ("initialize", "ping", "subscriptions/listen", "resources/list", "prompts/list", "completion/complete",
              "logging/setLevel", "no/such"):
        e = bad(m, 404, -32601, method=m)
        want(V in e["message"], f"{m}: the -32601 message doesn't name {V}: {e['message']!r}")
    bad("a cursor", 200, -32602, method="tools/list", params={"cursor": "x"})
    e = bad("an unknown tool", 200, -32602, method="tools/call", params={"name": "no_such_tool", "arguments": {}})
    want("no_such_tool" in e["message"], f"the unknown tool's message: {e['message']!r}")
    bad("arguments that aren't an object", 200, -32602, method="tools/call", params={"name": "session_close", "arguments": []})
    b, hh = req("server/discover", {}, id=0)
    want(srv.post(b, hh).answer().get("id") == 0, "the id 0")
    say("-32601 for other methods, a cursor, an unknown tool, non-object arguments")

    # Arguments: invalid_request, before the handle is looked up.
    for name, args in (
        ("session_open", {}),
        ("session_open", {"target": "dev-ssh"}),
        ("session_open", {"target": "dev-ssh", "open_key": "has space"}),
        ("shell_run", {"handle": H0, "cmd": "true", "bogus": 1}),
        ("shell_run", {"handle": H0}),
        ("shell_run", {"handle": H0, "cmd": 5}),
        ("shell_run", {"handle": H0, "cmd": ""}),
        ("shell_run", {"handle": H0, "cmd": "true", "cols": 80}),
        ("shell_run", {"handle": H0, "cmd": "true", "yield_ms": 300001}),
        ("shell_run", {"handle": H0, "cmd": "true", "step": "1.2"}),
        ("shell_run", {"handle": H0, "cmd": "true", "step": "01.0.0"}),
        ("shell_run", {"handle": H0, "cmd": "true", "step": "a.b.c"}),
        ("shell_run", {"handle": H0, "cmd": "true", "call_id": "has space"}),
        ("shell_run", {"handle": H0, "cmd": "true", "run_id": "r" * 65}),
        ("shell_write", {"handle": H0, "job": J0, "signal": "BOGUS"}),
        ("shell_write", {"handle": H0}),
        ("fs_read", {"handle": H0, "path": "relative"}),
        ("fs_write", {"handle": H0, "path": "/tmp/x", "if_match": "absent"}),
        ("fs_write", {"handle": H0, "path": "/tmp/x", "if_match": "absent", "edit": {"old_string": "a", "new_string": "b"}}),
        ("wait_event", {"handle": H0, "job": J0, "timeout_ms": 300001}),
        ("wait_event", {"handle": H0, "job": J0, "chars": "x"}),
    ):
        tool(srv, name, args).error("invalid_request")
    tool(srv, "shell_run", {"handle": H0, "cmd": "true", "step": None, "call_id": None, "run_id": None}).error("session_expired")
    tool(srv, "shell_run", {"handle": H0, "cmd": "true", "step": "4294967295.0.17", "call_id": "a.b:c-d_e", "run_id": "r" * 64}).error("session_expired")
    tool(srv, "fs_read", {"handle": H0, "path": "/etc/hosts"}).error("session_expired")
    tool(srv, "shell_write", {"handle": H0, "job": "j-x"}).error("not_found")
    tool(srv, "wait_event", {"handle": H0, "job": "j-x"}).error("not_found")
    tool(srv, "wait_event", {"handle": H0, "job": J0}).error("session_expired")
    tool(srv, "session_close", {"handle": H0}).error("session_expired")
    say("argument failures are invalid_request tool errors, before the handle; null is absent")


# ---------------------------------------------------------------------------------------------
# tools


def cmd_tools():
    srv = Server()
    t = tool(srv, "session_open", {"target": "dev-ssh", "open_key": "gate-tools"}).ok()
    sc = t.sc
    want(sc["created"] is True and sc["target"] == "dev-ssh" and sc["open_key"] == "gate-tools" and sc["idle_ttl_ms"] == 600000
         and sc["run_id"] is None and sc["step"] == "0.0.0" and re.fullmatch(r"sh-[0-9a-f]{24}", sc["handle"]), f"session_open: {short(sc)}")
    H = sc["handle"]
    want(t.line == f"handle={H} target=dev-ssh created=true run_id=null step=0.0.0", f"session_open's line: {t.line!r}")
    t = tool(srv, "session_open", {"target": "dev-ssh", "open_key": "gate-tools"}).ok()
    want(t.sc["created"] is False and t.sc["handle"] == H, f"session_open again: {short(t.sc)}")
    t = tool(srv, "session_open", {"target": "dev-ssh", "open_key": "gate-tools", "run_id": "r1", "idle_ttl_ms": 900000}).ok()
    want(t.sc["handle"] == H and t.sc["run_id"] == "r1" and t.sc["step"] == "0.0.0", f"session_open with run_id: {short(t.sc)}")
    tool(srv, "session_open", {"target": "dev-ssh-badpin", "open_key": "gate-tools"}).error("precondition_failed")
    tool(srv, "session_open", {"target": "no-such-target", "open_key": "gate-x"}).error("not_found")
    tool(srv, "session_open", {"target": "dev-ssh-badpin", "open_key": "gate-badpin"}).error("host_key_mismatch")
    tool(srv, "session_open", {"target": "closed-port", "open_key": "gate-closed"}).error("target_unavailable")
    say("session_open: new, again by open_key, a lane, and its errors")

    t = run(srv, H, "echo hello; echo err >&2; exit 3").ok()
    sc = t.sc
    want(sc["status"] == "exited" and sc["exit_code"] == 3 and sc["timed_out"] is False and sc["head"] == "hello\nerr\n" and sc["tail"] == ""
         and sc["omitted"] is None and sc["screen"] is None and sc["offset"] == 0 and sc["next_offset"] == 10, f"shell_run: {short(sc)}")
    want(sc["handle"] == H and sc["run_id"] is None and sc["replayed"] is False and sc["step"] == "0.0.1", f"shell_run: {short(sc)}")
    want(t.body == "hello\nerr\n" and t.line == f"job={sc['job']} status=exited exit_code=3 timed_out=false offset=0 next_offset=10 replayed=false step=0.0.1",
         f"shell_run's content: {short(t.content)}")
    t = run(srv, H, "true").ok()
    want(len(t.content) == 1 and t.sc["step"] == "0.0.2", f"no output, no body: {short(t.content)}")
    t = run(srv, H, "seq 1 100000", max_output_tokens=100).ok()
    want(t.sc["omitted"] == {"from": 200, "to": 588695} and t.sc["step"] == "0.0.3", f"truncation: {short(t.sc)}")
    want("\n[salsa: 588495 bytes omitted, offsets 200 to 588695; read them with offset 200]\n" in t.body, f"the omission line: {short(t.body, 600)}")
    t = run(srv, H, "printf abc; seq 1 2000", max_output_tokens=25).ok()
    want(t.body.startswith("abc1\n2\n") and t.sc["omitted"] is not None, "a head that doesn't end in a newline")
    say("shell_run: results, lines, bodies and the omission line")

    t = run(srv, H, "echo start; sleep 3; echo done", yield_ms=500).ok()
    want(t.sc["status"] == "running", f"a long job after 500 ms: {short(t.sc)}")
    job, step = t.sc["job"], t.sc["step"]
    w = tool(srv, "wait_event", {"handle": H, "job": job, "offset": t.sc["next_offset"], "timeout_ms": 10000}).ok()
    want(w.sc["event"] == "job_ended" and w.sc["status"] == "exited" and w.sc["exit_code"] == 0 and w.sc["offset"] == t.sc["next_offset"]
         and "done" in w.body and w.sc["step"] == step, f"wait_event: {short(w.sc)}")
    want(w.line.startswith(f"event=job_ended job={job} status=exited exit_code=0 "), f"wait_event's line: {w.line!r}")
    t = run(srv, H, "sleep 5", yield_ms=0).ok()
    t0 = now()
    w = tool(srv, "wait_event", {"handle": H, "job": t.sc["job"], "timeout_ms": 500}).ok()
    want(w.sc["event"] == "timeout" and w.sc["status"] == "running" and now() - t0 < 3, f"wait_event's timeout: {short(w.sc)}")
    say("wait_event: job_ended and timeout, read-only")

    t = run(srv, H, "cat", stdin=True, yield_ms=0).ok()
    job, s0 = t.sc["job"], t.sc["step"]
    w = tool(srv, "shell_write", {"handle": H, "job": job, "chars": "abc\n", "yield_ms": 300}).ok()
    want(w.sc["step"] == next_step(s0) and w.sc["replayed"] is False, f"shell_write chars: {short(w.sc)}")
    p = tool(srv, "shell_write", {"handle": H, "job": job, "yield_ms": 0}).ok()
    want(p.sc["step"] == w.sc["step"] and p.sc["status"] == "running", f"a poll changes no step: {short(p.sc)}")
    e = tool(srv, "shell_write", {"handle": H, "job": job, "eof": True, "yield_ms": 5000}).ok()
    want(e.sc["status"] == "exited" and e.sc["exit_code"] == 0 and e.sc["head"] == "abc\n" and e.sc["step"] == next_step(w.sc["step"]), f"eof: {short(e.sc)}")
    t = run(srv, H, "sleep 30", yield_ms=0).ok()
    s = tool(srv, "shell_write", {"handle": H, "job": t.sc["job"], "signal": "INT", "yield_ms": 5000}).ok()
    want(s.sc["status"] == "exited" and s.sc["exit_code"] == 130, f"signal INT: {short(s.sc)}")
    t = run(srv, H, "printf 'hi there\\n'; sleep 1", tty=True, view="screen", cols=40, rows=5, yield_ms=5000).ok()
    want(t.sc["screen"] is not None and t.sc["screen"]["lines"][0] == "hi there" and t.body.startswith("hi there\n"), f"a tty screen: {short(t.sc)}")
    say("shell_write: chars, a poll, eof, a signal; a tty job's screen as the body")

    d = W / "tools-fs"
    d.mkdir(exist_ok=True)
    f = d / "a.txt"
    t = tool(srv, "fs_write", {"handle": H, "path": str(f), "if_match": "absent", "content": "one\ntwo\n"}).ok()
    want(t.sc["created"] is True and t.sc["size"] == 8 and t.sc["sha256"] == sha(b"one\ntwo\n") and t.sc["replacements"] is None
         and t.sc["path"] == str(f) and t.sc["replayed"] is False and len(t.content) == 1 and f.read_bytes() == b"one\ntwo\n", f"fs_write: {short(t.sc)}")
    r = tool(srv, "fs_read", {"handle": H, "path": str(f)}).ok()
    want(r.sc["content"] == "one\ntwo\n" and r.sc["encoding"] == "utf-8" and r.body == "one\ntwo\n" and r.sc["sha256"] == t.sc["sha256"]
         and r.sc["step"] == t.sc["step"], f"fs_read: {short(r.sc)}")
    e = tool(srv, "fs_write", {"handle": H, "path": str(f), "if_match": r.sc["sha256"], "edit": {"old_string": "two", "new_string": "2"}}).ok()
    want(e.sc["replacements"] == 1 and e.sc["created"] is False and f.read_bytes() == b"one\n2\n", f"an edit: {short(e.sc)}")
    tool(srv, "fs_write", {"handle": H, "path": str(f), "if_match": r.sc["sha256"], "edit": {"old_string": "one", "new_string": "1"}}).error("precondition_failed")
    g = d / "bin"
    raw = bytes(range(256))
    tool(srv, "fs_write", {"handle": H, "path": str(g), "if_match": "absent", "content": base64.b64encode(raw).decode(), "encoding": "base64"}).ok()
    r = tool(srv, "fs_read", {"handle": H, "path": str(g)}).ok()
    want(r.sc["encoding"] == "base64" and base64.b64decode(r.body) == raw, f"a binary file: {short(r.sc)}")
    tool(srv, "fs_read", {"handle": H, "path": str(d / "missing")}).error("not_found")
    # A model gets a long file in parts, and is told.
    long = d / "long.txt"
    long.write_bytes(b"0123456789abcde\n" * 1500)
    r = tool(srv, "fs_read", {"handle": H, "path": str(long)}).ok()
    want(r.sc["next_offset"] == 20000 and r.sc["truncated"] is True and "read them with offset 20000]" in r.body,
         f"a long file: {short(r.sc)}")
    r = tool(srv, "fs_read", {"handle": H, "path": str(long), "offset": 20000}).ok()
    want(r.sc["next_offset"] == 24000 and r.sc["truncated"] is False, f"the rest of it: {short(r.sc)}")
    say("fs_write and fs_read: create, read, edit, a stale if_match, binary, not_found, a long file in parts")

    t = run(srv, H, "cat", stdin=True, env={"GATE_ENV": "zzenv-4b1c9e"}, yield_ms=0).ok()
    tool(srv, "shell_write", {"handle": H, "job": t.sc["job"], "chars": "zzchars-7d2e01\n", "eof": True, "yield_ms": 3000}).ok()
    h = d / "secret.txt"
    t = tool(srv, "fs_write", {"handle": H, "path": str(h), "if_match": "absent", "content": "zzfile-1c2d33 old"}).ok()
    tool(srv, "fs_write", {"handle": H, "path": str(h), "if_match": t.sc["sha256"], "edit": {"old_string": "old", "new_string": "zzedit-9f3a44"}}).ok()

    tool(srv, "shell_write", {"handle": H, "job": J0}).error("not_found")
    c = tool(srv, "session_close", {"handle": H}).ok()
    want(c.sc == {"handle": H, "closed": True} and c.line == f"handle={H} closed=true", f"session_close: {short(c.sc)}")
    tool(srv, "session_close", {"handle": H}).error("session_expired")
    tool(srv, "shell_run", {"handle": H, "cmd": "true"}).error("session_expired")
    say("not_found, session_close, then session_expired")

    log = (Path(ENV["SALSA_STATE"]) / "stderr").read_text(errors="replace")
    want(log.count("job started") >= 10, "the log has fewer `job started` lines than MCP started jobs")
    want("file written" in log, "the log has no `file written` line")
    want(TOKENS, "no access tokens were collected to look for")
    for secret in ("zzenv-4b1c9e", "zzchars-7d2e01", "zzfile-1c2d33", "zzedit-9f3a44", *TOKENS):
        want(secret not in log, f"the log (RUST_LOG=debug) holds {secret!r}")
    say("the log: REST's lines, and no env value, chars, file content, edit string or access token")


# ---------------------------------------------------------------------------------------------
# retry: execute-once and steps


def count(marker, n, what):
    found = jobs_with(marker)
    want(len(found) == n, f"{what}: {len(found)} jobs ran ({found}), want {n}")


def cmd_retry():
    srv = Server()
    H = session(srv, "gate-retry")

    m = mark()
    args = {"handle": H, "cmd": f"echo {m}; sleep 1", "login": False}
    a = tool(srv, "shell_run", args).ok()
    b = tool(srv, "shell_run", args).ok()
    want(a.sc["replayed"] is False and b.sc["replayed"] is True and b.sc["job"] == a.sc["job"] and "replayed=true" in b.line,
         f"a repeat within 2 s must replay: {short(a.sc)} then {short(b.sc)}")
    want(b.sc["step"] == a.sc["step"] and b.sc["status"] == "exited", f"a replay keeps the lane's step: {a.sc['step']} then {b.sc['step']}")
    count(m, 1, "a repeat within 2 s")
    time.sleep(2.5)
    c = tool(srv, "shell_run", args).ok()
    want(c.sc["replayed"] is False and c.sc["job"] != a.sc["job"], f"a repeat after 2.5 s must run: {short(c.sc)}")
    count(m, 2, "a repeat after 2.5 s")
    say("without call_id: a replay within 2 s, a new run after 2.5 s")

    m = mark()
    args = {"handle": H, "cmd": f"echo {m}", "login": False, "call_id": "gate-c1"}
    a = tool(srv, "shell_run", args).ok()
    time.sleep(3)
    b = tool(srv, "shell_run", args).ok()
    want(b.sc["replayed"] is True and b.sc["job"] == a.sc["job"], f"the same call_id after 3 s must replay: {short(b.sc)}")
    c = tool(srv, "shell_run", {**args, "call_id": "gate-c2"}).ok()
    want(c.sc["replayed"] is False, f"a new call_id must run: {short(c.sc)}")
    count(m, 2, "two call_ids")
    for i in range(65):
        tool(srv, "shell_run", {"handle": H, "cmd": "true", "login": False, "call_id": f"gate-n{i}"}).ok()
    t = tool(srv, "shell_run", {"handle": H, "cmd": "true", "login": False, "call_id": "gate-n0"}).ok()
    want(t.sc["replayed"] is False, "a call_id with 64 newer ones must be forgotten, and run")
    t = tool(srv, "shell_run", {"handle": H, "cmd": "true", "login": False, "call_id": "gate-n64"}).ok()
    want(t.sc["replayed"] is True, "a recent call_id must replay")
    say("with call_id: a replay after 3 s, a new call_id runs, 64 remembered")

    m = mark()
    base = {"handle": H, "cmd": f"echo {m}", "login": False, "run_id": "steps"}
    r0 = tool(srv, "shell_run", base).ok()
    s1 = r0.sc["step"]
    want(s1 == "0.0.1" and r0.sc["run_id"] == "steps", f"a new lane's first action: step {s1}")
    r1 = tool(srv, "shell_run", {**base, "step": s1}).ok()
    want(r1.sc["replayed"] is False and r1.sc["step"] == "0.0.2", f"a call with the latest step runs: {short(r1.sc)}")
    r2 = tool(srv, "shell_run", {**base, "step": s1}).ok()
    want(r2.sc["replayed"] is True and r2.sc["job"] == r1.sc["job"] and r2.sc["step"] == "0.0.2", f"its repeat replays: {short(r2.sc)}")
    r3 = tool(srv, "shell_run", {**base, "step": "0.0.2"}).ok()
    want(r3.sc["replayed"] is False and r3.sc["step"] == "0.0.3", f"the next step runs again: {short(r3.sc)}")
    count(m, 3, "threaded steps")
    say("threaded steps: the same step replays, the next one runs")

    m = mark()
    a = tool(srv, "shell_run", {"handle": H, "cmd": f"echo {m}", "login": False, "env": {"A": "1", "B": "2"}}).ok()
    b = tool(srv, "shell_run", {"env": {"B": "2", "A": "1"}, "login": False, "cmd": f"echo {m}", "handle": H}).ok()
    want(b.sc["replayed"] is True and b.sc["job"] == a.sc["job"], "the order of keys must not matter")
    c = tool(srv, "shell_run", {"handle": H, "cmd": f"echo {m}", "login": False, "env": {"A": "1", "B": "3"}}).ok()
    want(c.sc["replayed"] is False, "another argument must run")
    d = tool(srv, "shell_run", {"handle": H, "cmd": f"echo {m}", "login": False, "env": {"A": "1", "B": "2"}, "run_id": "other"}).ok()
    want(d.sc["replayed"] is False, "another lane must run")
    count(m, 3, "key order, another argument, another lane")
    say("arguments compare as JSON values; another argument or lane runs")

    m = mark()
    args = {"handle": H, "cmd": f"echo {m}; sleep 2", "login": False}
    q1, q2 = tool_req("shell_run", args), tool_req("shell_run", args)
    p1, p2 = Pending(srv, q1), Pending(srv, q2)
    t1, t2 = as_tool(p1, q1, "shell_run").ok(), as_tool(p2, q2, "shell_run").ok()
    want(t1.sc["job"] == t2.sc["job"] and sorted([t1.sc["replayed"], t2.sc["replayed"]]) == [False, True],
         f"two identical concurrent calls: {short(t1.sc)} and {short(t2.sc)}")
    count(m, 1, "two identical concurrent calls")
    say("two identical concurrent calls make one job")

    f = W / "retry.txt"
    f.write_bytes(b"x")
    args = {"handle": H, "path": str(f), "if_match": sha(b"y"), "content": "z"}
    tool(srv, "fs_write", args).error("precondition_failed")
    f.write_bytes(b"y")
    t = tool(srv, "fs_write", args).ok()
    want(t.sc["replayed"] is False and f.read_bytes() == b"z", "a failed call must not be remembered: its repeat runs")
    g = W / "retry-new.txt"
    args = {"handle": H, "path": str(g), "if_match": "absent", "content": "new"}
    a = tool(srv, "fs_write", args).ok()
    b = tool(srv, "fs_write", args).ok()
    want(b.sc["replayed"] is True and b.sc["created"] is True and b.sc["sha256"] == a.sc["sha256"], f"a replayed create: {short(b.sc)}")
    say("fs_write: failures aren't remembered; a create replays instead of failing")

    t = run(srv, H, "cat", stdin=True, yield_ms=0).ok()
    w = {"handle": H, "job": t.sc["job"], "chars": "q\n", "yield_ms": 200}
    a = tool(srv, "shell_write", w).ok()
    b = tool(srv, "shell_write", w).ok()
    want(a.sc["replayed"] is False and b.sc["replayed"] is True, "a repeated shell_write must replay")
    p1 = tool(srv, "shell_write", {"handle": H, "job": t.sc["job"], "yield_ms": 0}).ok()
    p2 = tool(srv, "shell_write", {"handle": H, "job": t.sc["job"], "yield_ms": 0}).ok()
    want(p1.sc["replayed"] is False and p2.sc["replayed"] is False, "polls are never replays")
    e = tool(srv, "shell_write", {"handle": H, "job": t.sc["job"], "eof": True, "yield_ms": 5000}).ok()
    want(e.sc["head"] == "q\n", f"the job got its input twice: {e.sc['head']!r}")
    say("shell_write: a replay doesn't type twice; polls aren't replays")


# ---------------------------------------------------------------------------------------------
# lanes


# A job's first line: when it started, on the machine's clock (gate 00's mono_ms says why).
UPTIME = "cut -d' ' -f1 /proc/uptime"


def started(t):
    return float(t.sc["head"].split("\n", 1)[0])


def cmd_lanes():
    srv = Server()
    H = session(srv, "gate-lanes")

    def go(cmd, delay=0.0, **kw):
        time.sleep(delay)
        q = tool_req("shell_run", {"handle": H, "cmd": cmd, "login": False, **kw})
        return q, Pending(srv, q)

    qa, a = go(f"{UPTIME}; sleep 2")
    qb, b = go(UPTIME, 0.3)
    ta, tb = as_tool(a, qa, "shell_run").ok(), as_tool(b, qb, "shell_run").ok()
    want(started(tb) - started(ta) >= 1.9, f"one lane: the second job started {started(tb) - started(ta):.2f} s after the first; want ≥ 1.9")
    want(tb.sc["step"] == next_step(ta.sc["step"]), f"one lane's steps: {ta.sc['step']} then {tb.sc['step']}")
    say("one lane runs acting calls one at a time")

    qa, a = go(f"{UPTIME}; sleep 2", run_id="la")
    qb, b = go(f"{UPTIME}; sleep 2", 0.3, run_id="lb")
    ta, tb = as_tool(a, qa, "shell_run").ok(), as_tool(b, qb, "shell_run").ok()
    want(abs(started(tb) - started(ta)) < 1.0, f"two lanes: the jobs started {abs(started(tb) - started(ta)):.2f} s apart; want < 1")
    want(ta.sc["step"] == "0.0.1" and tb.sc["step"] == "0.0.1", f"each lane has its own step: {ta.sc['step']} {tb.sc['step']}")
    say("two lanes run in parallel")

    f = W / "lanes.txt"
    f.write_text("lanes\n")
    done = run(srv, H, "true").ok().sc["job"]
    qa, a = go("sleep 3")
    time.sleep(0.5)
    for name, args in (
        ("fs_read", {"handle": H, "path": str(f)}),
        ("wait_event", {"handle": H, "job": done, "timeout_ms": 0}),
        ("shell_write", {"handle": H, "job": done, "yield_ms": 0}),
        ("session_open", {"target": "dev-ssh", "open_key": "gate-lanes"}),
    ):
        t0 = now()
        tool(srv, name, args).ok()
        want(now() - t0 < 1.0, f"{name} waited {now() - t0:.2f} s for a busy lane")
    as_tool(a, qa, "shell_run").ok()
    say("read-only and session calls don't wait for a busy lane")

    reqs = []
    for i in range(3):
        reqs.append(go(f"{UPTIME}; sleep 0.5; echo order-{i}", 0.15))
    ts = [as_tool(p, q, "shell_run").ok() for q, p in reqs]
    starts = [started(t) for t in ts]
    want(starts == sorted(starts) and all(b - a >= 0.45 for a, b in zip(starts, starts[1:])), f"one lane keeps arrival order: {starts}")
    say("one lane keeps arrival order")

    results = {}

    def lane(n):
        out = []
        for i in range(3):
            out.append(run(srv, H, f"sleep 0.5; echo lane-{n}-{i}", run_id=f"f{n}").ok())
        results[n] = out

    t0 = now()
    threads = [threading.Thread(target=lane, args=(n,)) for n in range(4)]
    for th in threads:
        th.start()
    for th in threads:
        th.join(30)
    took = now() - t0
    want(len(results) == 4, "a lane of the fan-out failed")
    for n, out in results.items():
        want([t.sc["head"] for t in out] == [f"lane-{n}-{i}\n" for i in range(3)], f"lane f{n}'s outputs: {[t.sc['head'] for t in out]}")
        want(out[-1].sc["step"] == "0.0.3", f"lane f{n}'s step after three calls: {out[-1].sc['step']}")
    want(took < 5.0, f"four lanes of three 0.5 s calls took {took:.1f} s; in parallel, under 5")
    say(f"four lanes of three calls: right outputs and steps, {took:.1f} s")


# ---------------------------------------------------------------------------------------------
# waits (the config has [[mcp.client]] "salsa-gate-short", 2000 ms)

PROGRESS_MESSAGE = re.compile(r"^(waiting|job j-[0-9a-f]{24} (queued|running|exited|lost))$")


def timed(fn):
    t0 = now()
    value = fn()
    return value, now() - t0


def check_progress(resp, token, what, at_least):
    want(resp.ctype.startswith("text/event-stream"), f"{what}: Content-Type {resp.ctype!r}, want text/event-stream")
    want(resp.headers.get("cache-control") == "no-cache" and resp.headers.get("x-accel-buffering") == "no",
         f"{what}: SSE headers {resp.headers.get('cache-control')!r} {resp.headers.get('x-accel-buffering')!r}")
    want(len(resp.msgs) >= 1 and "result" in resp.msgs[-1], f"{what}: the stream doesn't end with the response")
    notes, times = resp.msgs[:-1], resp.times[:-1]
    want(len(notes) >= at_least, f"{what}: {len(notes)} progress notifications, want at least {at_least}")
    last, prev_t = -1, 0.0
    for n, t in zip(notes, times):
        want(n.get("method") == "notifications/progress" and "id" not in n, f"{what}: not a progress notification: {short(n)}")
        p = n.get("params") or {}
        want(p.get("progressToken") == token and type(p.get("progressToken")) is type(token), f"{what}: token {p.get('progressToken')!r}, want {token!r}")
        want(isinstance(p.get("progress"), int) and p["progress"] > last, f"{what}: progress {p.get('progress')!r} after {last}")
        want(isinstance(p.get("message"), str) and PROGRESS_MESSAGE.match(p["message"]), f"{what}: message {p.get('message')!r}")
        want(2.0 <= t - prev_t <= 5.0, f"{what}: a progress notification {t - prev_t:.2f} s after the previous one (or the call); want 2–5 s")
        last, prev_t = p["progress"], t
    return notes


def cmd_waits():
    srv = Server()
    H = session(srv, "gate-waits")
    short_client = "salsa-gate-short"

    t, took = timed(lambda: run(srv, H, "sleep 10", yield_ms=10000, run_id="w1", client=short_client).ok())
    want(t.sc["status"] == "running" and 1.8 <= took <= 3.5, f"shell_run by {short_client}: {t.sc['status']} after {took:.1f} s; want running after about 2 s")
    w, took = timed(lambda: tool(srv, "wait_event", {"handle": H, "job": t.sc["job"], "timeout_ms": 10000}, client=short_client).ok())
    want(w.sc["event"] == "timeout" and 1.8 <= took <= 3.5, f"wait_event by {short_client}: {w.sc['event']} after {took:.1f} s")
    for i, kw in enumerate(({"info": False}, {"client": short_client + "2"})):
        t, took = timed(lambda: run(srv, H, f"sleep 4; echo {i}", yield_ms=10000, run_id="w2", **kw).ok())
        want(t.sc["status"] == "exited" and 3.8 <= took <= 6.5, f"shell_run with {kw}: {t.sc['status']} after {took:.1f} s; no cap but 25 s applies")
    say("a configured client's 2 s cap, by clientInfo.name only")

    t0 = now()
    t = run(srv, H, "sleep 10", yield_ms=10000, timeout_ms=4000, run_id="w3", client=short_client).ok()
    want(t.sc["status"] == "running", f"a capped wait: {short(t.sc)}")
    w = tool(srv, "wait_event", {"handle": H, "job": t.sc["job"], "timeout_ms": 15000}).ok()
    took = now() - t0
    want(w.sc["event"] == "job_ended" and w.sc["timed_out"] is True and 3.8 <= took <= 9.0, f"timeout_ms 4000 isn't capped: {short(w.sc)} after {took:.1f} s")
    say("shell_run's timeout_ms isn't capped")

    t, took = timed(lambda: run(srv, H, "sleep 40", yield_ms=60000, run_id="w4").ok())
    want(t.sc["status"] == "running" and 24.0 <= took <= 28.0, f"yield_ms 60000: {t.sc['status']} after {took:.1f} s; want the 25 s cap")
    say("the 25 s cap")

    body, h = tool_req("shell_run", {"handle": H, "cmd": "sleep 7", "login": False, "yield_ms": 20000, "run_id": "w5"}, progress="pt-1")
    resp = srv.post(body, h)
    notes = check_progress(resp, "pt-1", "progress with a string token", 2)
    want(any(n["params"]["message"].startswith("job j-") for n in notes), "progress messages never name the job")
    T(resp, "shell_run", body["id"]).ok()
    qa = tool_req("shell_run", {"handle": H, "cmd": "sleep 5", "login": False, "run_id": "w6"})
    a = Pending(srv, qa)
    time.sleep(0.3)
    body, h = tool_req("shell_run", {"handle": H, "cmd": "true", "login": False, "run_id": "w6"}, progress=7)
    resp = srv.post(body, h)
    notes = check_progress(resp, 7, "progress with an integer token, behind a busy lane", 1)
    want(notes[0]["params"]["message"] == "waiting", f"while waiting for its lane, the message is {notes[0]['params']['message']!r}")
    as_tool(a, qa, "shell_run").ok()
    resp = call(srv, "tools/call", {"name": "shell_run", "arguments": {"handle": H, "cmd": "true", "login": False}})
    want(resp.ctype.startswith("application/json"), f"a call without progressToken: Content-Type {resp.ctype!r}")
    say("progress notifications every 3 s, then the response; JSON without a token")


# ---------------------------------------------------------------------------------------------
# cancel


def cmd_cancel():
    srv = Server()
    H = session(srv, "gate-cancel")

    m = mark()
    args = {"handle": H, "cmd": f"echo {m}; sleep 3; echo end", "login": False, "yield_ms": 20000}
    p = Pending(srv, tool_req("shell_run", args))
    time.sleep(1.0)
    p.drop()
    time.sleep(0.3)
    r = tool(srv, "shell_run", args).ok()
    want(r.sc["replayed"] is True and r.sc["status"] == "running", f"a replay right after a drop: {short(r.sc)}")
    want(jobs_with(m) == [r.sc["job"]], f"the replay names job {r.sc['job']}, but the spool has {jobs_with(m)}")
    _, took = timed(lambda: run(srv, H, "true").ok())
    want(took < 1.5, f"the lane was still busy {took:.1f} s after its client went")
    finished_normally(r.sc["job"], 8, "a job whose client went")
    say("a client that goes mid-wait: replay, a free lane, and the job runs to its end")

    qa = tool_req("shell_run", {"handle": H, "cmd": "sleep 3", "login": False})
    a = Pending(srv, qa)
    time.sleep(0.3)
    m = mark()
    args = {"handle": H, "cmd": f"echo {m}", "login": False}
    b = Pending(srv, tool_req("shell_run", args))
    time.sleep(0.5)
    b.drop()
    as_tool(a, qa, "shell_run").ok()
    time.sleep(1.0)
    count(m, 0, "a call whose client went while it waited for its lane")
    t = tool(srv, "shell_run", args).ok()
    want(t.sc["replayed"] is False, "a call that never ran must not be remembered")
    count(m, 1, "its repeat")
    say("a client that goes while its call waits for the lane: it never runs")

    m = mark()
    p = Pending(srv, tool_req("shell_run", {"handle": H, "cmd": f"echo {m}; sleep 4; echo end", "login": False, "yield_ms": 20000, "run_id": "c3"}, progress="c3"))
    want(p.first.wait(6), "no progress notification within 6 s")
    p.drop()
    job = wait_until(3, lambda: jobs_with(m), "the job of the dropped SSE stream exists")[0]
    finished_normally(job, 8, "a job whose SSE stream was dropped")
    say("a dropped SSE stream: the job runs to its end")

    m = mark()
    args = {"handle": H, "cmd": f"echo {m}; sleep 5", "login": False, "yield_ms": 1500, "run_id": "c4"}
    p = Pending(srv, tool_req("shell_run", args))
    time.sleep(1.0)
    p.drop()
    time.sleep(2.5)
    t = tool(srv, "shell_run", args).ok()
    want(t.sc["replayed"] is False, "2.5 s after a drop, the same call must run again")
    count(m, 2, "the 2 s window, counted from the drop")
    say("the replay window counts from the drop")

    pending = [
        Pending(srv, tool_req("shell_run", {"handle": H, "cmd": "sleep 30", "login": False, "yield_ms": 20000, "run_id": "s1"})),
    ]
    time.sleep(0.3)
    pending.append(Pending(srv, tool_req("shell_run", {"handle": H, "cmd": "true", "login": False, "run_id": "s1"})))
    pending.append(Pending(srv, tool_req("shell_run", {"handle": H, "cmd": "sleep 30", "login": False, "yield_ms": 20000, "run_id": "s2"}, progress="s2")))
    time.sleep(1.0)
    pid = int(ENV["SALSA_PID"])
    os.kill(pid, signal.SIGTERM)
    t0 = now()
    while alive(pid) and now() - t0 < 2.0:
        time.sleep(0.01)
    want(not alive(pid), "salsa serve was still running 2 s after SIGTERM, with MCP calls in flight")
    for p in pending:
        p.join(3)
        want(not p.is_alive(), "an MCP call was still open 3 s after salsa serve exited")
    say(f"salsa serve exited {now() - t0:.2f} s after SIGTERM, with calls waiting, queued on a lane and streaming")


# ---------------------------------------------------------------------------------------------
# stdio


class Proxy:
    """A `salsa mcp` process. A thread reads its stdout lines into `lines`."""

    def __init__(self, *args):
        self.err = open(W / "proxy.stderr", "ab")
        self.p = subprocess.Popen([ENV["SALSA_BIN"], "mcp", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.err)
        self.lines, self.cond = [], threading.Condition()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for raw in self.p.stdout:
            with self.cond:
                self.lines.append((now(), raw))
                self.cond.notify_all()

    def send(self, obj):
        line = obj if isinstance(obj, str) else compact(obj)
        self.p.stdin.write(line.encode() + b"\n")
        self.p.stdin.flush()

    def parsed(self):
        out = []
        for t, raw in self.lines:
            want(raw.endswith(b"\n"), f"salsa mcp wrote a partial line: {raw!r}")
            try:
                m = json.loads(raw)
            except ValueError:
                raise Fail(f"salsa mcp wrote a line that isn't JSON: {raw!r}")
            want(isinstance(m, dict) and m.get("jsonrpc") == "2.0", f"salsa mcp wrote a line that isn't JSON-RPC: {raw!r}")
            out.append((t, m))
        return out

    def answer(self, id, seconds=60):
        """The answer to request ID, and its index among the lines."""
        deadline = now() + seconds
        with self.cond:
            while True:
                for i, (_, m) in enumerate(self.parsed()):
                    if m.get("id") == id and type(m.get("id")) is type(id) and ("result" in m or "error" in m):
                        return m, i
                left = deadline - now()
                want(left > 0, f"salsa mcp gave no answer to id {id!r} within {seconds} s")
                self.cond.wait(left)

    def tool(self, name, args, id, **kw):
        body, _ = tool_req(name, args, id=id, **kw)
        self.send(body)
        m, _ = self.answer(id)
        want("result" in m, f"{name} through salsa mcp: {short(m)}")
        return Tx(m["result"], name)

    def close(self):
        if self.p.poll() is None:
            self.p.kill()
            self.p.wait()


class Tx(T):
    """A tool result that came through salsa mcp."""

    def __init__(self, result, name):
        self.resp, self.name, self.what = None, name, f"{name} (through salsa mcp)"
        self.r = result
        server_info(result, self.what)
        self.sc, self.content = result.get("structuredContent"), result.get("content")
        self.line = self.body = None


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def cmd_stdio():
    srv = Server()
    state = ENV["SALSA_STATE"]
    px = Proxy("--state-dir", state)
    try:
        stdio(srv, state, px)
    finally:
        px.close()


def stdio(srv, state, px):
    direct = call(srv, "server/discover", {}).answer()["result"]
    px.send(req("server/discover", {}, id="d1")[0])
    m, _ = px.answer("d1")
    want(m.get("result") == direct, f"server/discover through salsa mcp: {short(m)}")
    px.send(req("tools/list", {}, id=0)[0])
    m, _ = px.answer(0)
    want(m.get("result", {}).get("tools") == call(srv, "tools/list", {}).answer()["result"]["tools"], "tools/list through salsa mcp differs")
    say("server/discover and tools/list as over HTTP; ids 'd1' and 0")

    H = px.tool("session_open", {"target": "dev-ssh", "open_key": "gate-stdio"}, id=1).ok().sc["handle"]
    t = px.tool("shell_run", {"handle": H, "cmd": "echo via-proxy", "login": False}, id=2).ok()
    want(t.sc["status"] == "exited" and t.body == "via-proxy\n", f"shell_run through salsa mcp: {short(t.sc)}")
    body, _ = tool_req("shell_run", {"handle": H, "cmd": "sleep 4", "login": False, "run_id": "p"}, id=3, progress="sp")
    px.send(body)
    _, at = px.answer(3)
    lines = px.parsed()
    notes = [(t, m) for t, m in lines[:at] if m.get("method") == "notifications/progress" and m["params"].get("progressToken") == "sp"]
    want(len(notes) >= 1, "no progress line before the answer")
    want(lines[at][0] - notes[0][0] >= 0.5, "progress lines must be written as they arrive, not held back until the answer")
    say("a tool call, and progress lines before its answer")

    px.send(tool_req("shell_run", {"handle": H, "cmd": "sleep 3", "login": False, "run_id": "a"}, id=4)[0])
    px.send(tool_req("shell_run", {"handle": H, "cmd": "echo fast", "login": False, "run_id": "b"}, id=5)[0])
    _, slow = px.answer(4)
    _, fast = px.answer(5)
    want(fast < slow, "requests must be forwarded concurrently and answered as they finish")
    say("concurrent requests, answered as they finish")

    m = mark()
    args = {"handle": H, "cmd": f"echo {m}; sleep 3; echo end", "login": False, "yield_ms": 20000, "run_id": "c"}
    px.send(tool_req("shell_run", args, id=6)[0])
    time.sleep(1.0)
    px.send({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 6}})
    time.sleep(0.2)
    t = px.tool("shell_run", args, id=7).ok()
    want(t.sc["replayed"] is True and t.sc["status"] == "running", f"a replay after notifications/cancelled: {short(t.sc)}")
    finished_normally(t.sc["job"], 8, "a job whose call was cancelled")
    time.sleep(1.0)
    want(not any(m.get("id") == 6 for _, m in px.parsed()), "salsa mcp answered a cancelled request")
    say("notifications/cancelled: no answer, the job runs to its end, and a replay")

    px.send(tool_req("ünknown", {}, id=8)[0])
    m, _ = px.answer(8)
    want(m.get("error", {}).get("code") == -32602, f"a non-ASCII tool name must reach the edge (base64 Mcp-Name) and be unknown: {short(m)}")
    before = len(px.lines)
    px.send("{not json")
    wait_until(10, lambda: any(m.get("error", {}).get("code") == -32700 for _, m in px.parsed()[before:]), "a line that isn't JSON got -32700")
    say("a non-ASCII tool name; a line that isn't JSON")

    # A key that isn't the dev principal's, so the token request is refused.
    bad = W / "state-badkey"
    (bad / "tls").mkdir(parents=True, exist_ok=True)
    (bad / "dev-agent.json").write_bytes(Path(state, "dev-agent.json").read_bytes())
    (bad / "tls" / "cert.pem").write_bytes(Path(state, "tls", "cert.pem").read_bytes())
    keygen = subprocess.run([ENV["SALSA_BIN"], "principal", "keygen", str(bad / "dev-agent-key.pem")], capture_output=True)
    want(keygen.returncode == 0, f"salsa principal keygen failed: {keygen.stderr[:300]!r}")
    p2 = Proxy("--state-dir", str(bad))
    try:
        p2.send(req("server/discover", {}, id="x1")[0])
        m, _ = p2.answer("x1")
        want(m.get("error", {}).get("code") == -32600, f"a refused token request through salsa mcp: {short(m)}")
    finally:
        p2.close()
    p3 = Proxy("--state-dir", state, "--url", f"https://127.0.0.1:{free_port()}")
    try:
        p3.send(req("server/discover", {}, id="u1")[0])
        m, _ = p3.answer("u1")
        want(m.get("error", {}).get("code") == -32603 and m["error"].get("message", "").startswith("salsa mcp:"), f"an unreachable server: {short(m)}")
    finally:
        p3.close()
    say("a refused token request gets the request's id; an unreachable server is -32603")

    old = int(ENV["SALSA_PID"])
    os.kill(old, signal.SIGTERM)
    wait_until(3, lambda: not alive(old), "the first salsa serve exited")
    out = open(W / "serve2.stdout", "wb")
    serve = subprocess.Popen(
        [ENV["SALSA_BIN"], "serve", "--dev", "--listen", "127.0.0.1:0", "--state-dir", state, "--web-root",
         str(REPO / "web" / "dist"), "--config", ENV["CONFIG"]],
        stdout=out, stderr=open(W / "serve2.stderr", "wb"))
    try:
        wait_until(10, lambda: (W / "serve2.stdout").read_bytes().strip(), "the second salsa serve printed its startup line")
        H2 = px.tool("session_open", {"target": "dev-ssh", "open_key": "gate-stdio-2"}, id=9).ok().sc["handle"]
        say("salsa mcp picked up a restarted salsa serve (a new port and key)")

        px.send(req("server/discover", {}, id=10)[0])
        px.answer(10)
        px.parsed()
        say("every line salsa mcp wrote is a JSON-RPC message")

        p4 = Proxy("--state-dir", state)
        try:
            m = mark()
            p4.send(tool_req("shell_run", {"handle": H2, "cmd": f"echo {m}; sleep 2; echo end", "login": False, "yield_ms": 20000}, id=1)[0])
            job = wait_until(5, lambda: jobs_with(m), "the job started through salsa mcp exists")[0]
            p4.p.stdin.close()
            t0 = now()
            try:
                rc = p4.p.wait(timeout=2.5)
            except subprocess.TimeoutExpired:
                raise Fail("salsa mcp was still running 2.5 s after its stdin closed")
            want(rc == 0 and now() - t0 <= 2.0, f"salsa mcp exited {rc} {now() - t0:.2f} s after EOF; want 0 within 2 s")
            finished_normally(job, 8, "a job in flight when salsa mcp's stdin closed")
        finally:
            p4.close()
        say("EOF: salsa mcp exits 0 within 2 s, and the job runs to its end")
    finally:
        serve.send_signal(signal.SIGTERM)
        try:
            serve.wait(timeout=3)
        except subprocess.TimeoutExpired:
            serve.kill()


# ---------------------------------------------------------------------------------------------
# perf


def cmd_perf():
    px = Proxy("--state-dir", ENV["SALSA_STATE"])
    try:
        H = px.tool("session_open", {"target": "dev-ssh", "open_key": "gate-perf"}, id="open").ok().sc["handle"]
        samples = []
        for i in range(55):
            t0 = now()
            t = px.tool("shell_run", {"handle": H, "cmd": "true", "login": False, "call_id": f"perf-{i}"}, id=i).ok()
            took = (now() - t0) * 1000
            want(t.sc["status"] == "exited" and t.sc["exit_code"] == 0, f"perf run {i}: {short(t.sc)}")
            if i >= 5:
                samples.append(took)
    finally:
        px.close()
    samples.sort()

    def pct(p):
        k = max(1, -(-p * len(samples) // 100))
        return round(samples[k - 1], 3)

    print(compact({"run_ms": {"p50": pct(50), "p95": pct(95), "max": round(samples[-1], 3)}, "samples": len(samples)}))


def main():
    commands = {
        "protocol": cmd_protocol,
        "tools": cmd_tools,
        "retry": cmd_retry,
        "lanes": cmd_lanes,
        "waits": cmd_waits,
        "cancel": cmd_cancel,
        "stdio": cmd_stdio,
        "perf": cmd_perf,
    }
    if len(sys.argv) != 2 or sys.argv[1] not in commands:
        sys.exit(f"usage: mcp.py {'|'.join(commands)}")
    try:
        commands[sys.argv[1]]()
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr, flush=True)
        sys.exit(1)
    except Exception:
        import traceback

        traceback.print_exc()
        print("FAIL: an unexpected error in the probe (above); the server's answer may not be what the spec says", file=sys.stderr, flush=True)
        sys.exit(1)


if __name__ == "__main__":
    main()
