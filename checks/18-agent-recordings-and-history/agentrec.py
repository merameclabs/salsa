#!/usr/bin/env python3
"""Gate 18's black-box probes of agent recordings. Run with `python3 -I`, from
the checks' shell scripts, which start the test sshd and `salsa serve --dev` and export:

    SALSA_STATE    salsa serve's state directory (dev-agent.json, tls/cert.pem)
    SALSA_DEV_BIN  salsa-dev, whose `agent headers` gives each request its DPoP headers
    SALSA_BIN      salsa, for `salsa audit list --json`

    agentrec.py rest OUT --dir DIR --secret-ref NAME
        the REST scenario on dev-ssh. DIR is a scratch directory the target's account can write
        (fs paths are absolute), holding ar-secret.txt, a file with the vault secret's value.
        Writes OUT/calls.json: every call made, with the exact bytes sent and received, and
        whether the session's recording must hold it.
    agentrec.py mcp OUT --dir DIR
        the MCP scenario, the same way (DIR holds mr-file.txt, which it reads).
    agentrec.py check JSONL CALLS... --spool SPOOL [--secret FILE] [--closed]
        a recording (`salsa recording export ID --format jsonl`) against the calls of one session
        (each CALLS file a scenario's calls.json, in order): the header, the events, every call's
        records, byte for byte, and every job's output against the target's spool (SPOOL/JOB/out),
        masked. Prints a summary as JSON.
    agentrec.py cast CAST CALLS ID [--cut]
        the agent cast (`salsa recording export ID`) against the calls: its header and transcript;
        with --cut, a file over 4 KiB cut with its count.
    agentrec.py session-of HANDLE
        the session id of the agent session HANDLE, from `salsa audit list --json`.
    agentrec.py open [OPEN_KEY]
        opens a session on dev-ssh through REST; prints {"handle", "session"}.
    agentrec.py act NAME METHOD PATH [BODY]
        one REST call; prints {"status", "code", "retryable", "body"}.
    agentrec.py tool NAME TOOL ARGS_JSON
        one MCP tools/call; prints {"status", "is_error", "code", "retryable", "result"}.
    agentrec.py durable HANDLE SESSION N
        N warm shell_run calls; for each, the time from its response until the dev recording
        endpoint shows nothing pending. Prints {"n", "p50", "p95", "max"} in ms.
    agentrec.py flood HANDLE SESSION BYTES
        a job printing BYTES bytes of base64; the time from the request until the dev endpoint's
        durable_output_bytes has grown by BYTES with nothing pending. Prints {"mb_s", "lost_records",
        "seconds"}.
    agentrec.py lines-bench URL ID FIRST COUNT N
        N requests of recording_lines, GET /api/v1/recordings/ID/lines (no auth: --dev). Prints {"n", "p50", "p95", "max"}.

The first failure ends a subcommand with exit status 1 and a message on stderr.
"""

import base64
import http.client
import json
import os
import re
import ssl
import subprocess
import sys
import time
import urllib.parse
from pathlib import Path

ENV = os.environ
V = "2026-07-28"
H0 = "sh-" + "0" * 24
J_RE = re.compile(r"^j-[0-9a-f]{24}$")
TRACEPARENT = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"
MAX_BODY_RECORD = 65536
CAST_BODY_MAX = 4096
AGENT_KINDS = {"call", "request", "reply_data", "reply", "job_output"}
CALL_KEYS = ["call", "api", "method", "path", "tool", "rpc_id", "run_id", "traceparent", "bytes"]
REPLY_KEYS = ["call", "status", "content_type", "bytes", "complete"]


class Fail(Exception):
    pass


def want(cond, msg):
    if not cond:
        raise Fail(msg)


def say(msg):
    print(f"ok: {msg}", file=sys.stderr, flush=True)


def short(v, n=300):
    s = v.decode(errors="replace") if isinstance(v, bytes) else v if isinstance(v, str) else json.dumps(v)
    return s if len(s) <= n else s[:n] + "…"


def compact(obj):
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False)


def b64(data):
    return base64.b64encode(data).decode()


def unb64(text):
    return base64.b64decode(text.encode(), validate=True)


def pct(values, p):
    s = sorted(values)
    if not s:
        return None
    k = min(len(s) - 1, max(0, int(round(p / 100 * len(s) + 0.5)) - 1))
    return s[k]


def stats(values):
    return {"n": len(values), "p50": pct(values, 50), "p95": pct(values, 95), "max": max(values) if values else None}


# ---------------------------------------------------------------------------------------------
# HTTP


class Resp:
    def __init__(self, status, ctype, raw):
        self.status, self.ctype, self.raw = status, ctype, raw

    def json(self):
        try:
            return json.loads(self.raw)
        except ValueError:
            return None


class Server:
    """salsa serve --dev, from its state directory."""

    def __init__(self, state=None):
        state = Path(state or ENV["SALSA_STATE"])
        self.state = state
        self.agent_file = state / "dev-agent.json"
        self.url = json.loads(self.agent_file.read_text())["url"]
        self.host, port = self.url[len("https://"):].rsplit(":", 1)
        self.port = int(port)
        self.ctx = ssl.create_default_context(cafile=str(state / "tls" / "cert.pem"))
        self.dev = ENV.get("SALSA_DEV_BIN") or "salsa-dev"

    def auth(self, method, path):
        """A request's DPoP headers: a new token and a fresh proof."""
        url = self.url + path.split("?", 1)[0]
        out = subprocess.run([self.dev, "agent", "headers", "--agent-file", str(self.agent_file), "--method", method,
                              "--url", url], capture_output=True, text=True, timeout=60)
        want(out.returncode == 0, f"salsa-dev agent headers {method} {url} exited {out.returncode}: {out.stderr[:300]}")
        h = {}
        for line in out.stdout.splitlines():
            name, _, value = line.partition(": ")
            if name:
                h[name] = value
        return h

    def send(self, method, path, body=None, headers=None, auth=True, timeout=120):
        h = self.auth(method, path) if auth else {}
        h.update(headers or {})
        conn = http.client.HTTPSConnection(self.host, self.port, context=self.ctx, timeout=timeout)
        conn.putrequest(method, path, skip_accept_encoding=True)
        for k, v in h.items():
            conn.putheader(k, v)
        if body is not None:
            conn.putheader("Content-Length", str(len(body)))
        conn.endheaders(body)
        r = conn.getresponse()
        raw = r.read()
        ctype = r.getheader("Content-Type")
        conn.close()
        return Resp(r.status, ctype, raw)


class Calls:
    """The calls a scenario makes, with their exact bytes."""

    def __init__(self, srv):
        self.srv = srv
        self.calls = []
        self.jobs = []
        self.ids = 0

    def rest(self, method, path, body=None, tool=None, recorded=True, traceparent=None):
        data = None if body is None else (body if isinstance(body, bytes) else compact(body).encode())
        h = {}
        if data is not None:
            h["Content-Type"] = "application/json"
        if traceparent:
            h["traceparent"] = traceparent
        full = "/api/v1" + path
        r = self.srv.send(method, full, data, h)
        self.calls.append({
            "api": "rest", "method": method, "path": full, "tool": tool, "rpc_id": None, "run_id": None,
            "traceparent": traceparent, "request": b64(data or b""), "status": r.status, "content_type": r.ctype,
            "reply": b64(r.raw), "recorded": recorded,
        })
        return r

    def tool(self, name, args, recorded=True, progress=None):
        self.ids += 1
        rpc_id = self.ids if self.ids % 2 else f"r-{self.ids}"
        meta = {"io.modelcontextprotocol/protocolVersion": V, "salsa/structuredContent": True, "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {"name": "phase18", "version": "18"}}
        if progress is not None:
            meta["progressToken"] = progress
        params = {"name": name, "arguments": args, "_meta": meta}
        body = compact({"jsonrpc": "2.0", "id": rpc_id, "method": "tools/call", "params": params}).encode()
        h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
             "MCP-Protocol-Version": V, "Mcp-Method": "tools/call", "Mcp-Name": name}
        if isinstance(args.get("handle"), str):
            h["Mcp-Param-Handle"] = args["handle"]
        r = self.srv.send("POST", "/mcp", body, h)
        run_id = args.get("run_id") if isinstance(args.get("run_id"), str) else None
        self.calls.append({
            "api": "mcp", "method": "POST", "path": "/mcp", "tool": name, "rpc_id": rpc_id, "run_id": run_id,
            "traceparent": None, "request": b64(body), "status": r.status, "content_type": r.ctype,
            "reply": b64(r.raw), "recorded": recorded,
        })
        return r

    def save(self, out, **extra):
        out = Path(out)
        out.mkdir(parents=True, exist_ok=True)
        doc = {"calls": self.calls, "jobs": self.jobs}
        doc.update(extra)
        (out / "calls.json").write_text(json.dumps(doc, indent=1))


def answer_of(raw):
    """An MCP reply's JSON-RPC response: the body, or the SSE stream's last message with an id."""
    text = raw.decode()
    if text.lstrip().startswith("{"):
        return json.loads(text)
    found = None
    for event in text.split("\n\n"):
        for line in event.split("\n"):
            if line.startswith("data: "):
                m = json.loads(line[len("data: "):])
                if "result" in m or "error" in m:
                    found = m
    return found


def sse_messages(raw):
    msgs = []
    for event in raw.decode().split("\n\n"):
        for line in event.split("\n"):
            if line.startswith("data: "):
                msgs.append(json.loads(line[len("data: "):]))
    return msgs


# ---------------------------------------------------------------------------------------------
# Scenarios


def scenario_rest(out, scratch, secret_ref):
    srv = Server()
    c = Calls(srv)
    r = c.rest("POST", "/sessions", {"target": "dev-ssh", "open_key": "phase18-rest"}, tool="session_open")
    want(r.status == 201, f"POST /sessions: HTTP {r.status}: {short(r.raw)}")
    h = r.json()["handle"]
    p = f"/sessions/{h}"

    def run(cmd, **kw):
        body = {"cmd": cmd, "login": False, "yield_ms": 20000}
        body.update(kw)
        return c.rest("POST", f"{p}/jobs", body, tool="shell_run")

    # 2: a small job, with a traceparent header.
    r = c.rest("POST", f"{p}/jobs", {"cmd": "printf 'AR-%s\\n' ONE; seq 1 3", "login": False, "yield_ms": 20000},
               tool="shell_run", traceparent=TRACEPARENT)
    want(r.status == 201 and r.json()["status"] == "exited", f"job 1: HTTP {r.status}: {short(r.raw)}")
    j1 = r.json()["job"]
    c.jobs.append(j1)
    # 3: 3 MB of output that ends at once: its launcher's tail stops short, so the adapter reads the
    # rest from the spool.
    r = run("head -c 3000000 /dev/zero | tr '\\0' a | fold -w 99; printf 'AR-%s\\n' BIG", max_output_tokens=10)
    want(r.status == 201 and r.json()["status"] == "exited", f"the 3 MB job: HTTP {r.status}: {short(r.raw)}")
    c.jobs.append(r.json()["job"])
    # 4: a reply over 4 KiB.
    r = run("seq 1 3000", max_output_tokens=50000)
    want(r.status == 201 and len(r.raw) > CAST_BODY_MAX + 100, f"the long reply: HTTP {r.status}, {len(r.raw)} bytes")
    c.jobs.append(r.json()["job"])
    # 5: sudo with the vault's secret; the fake sudo (mode echo) prints it, masked.
    r = run("echo after-sudo", sudo=True, sudo_secret_ref=secret_ref)
    want(r.status == 201 and r.json()["exit_code"] == 0, f"the sudo job: HTTP {r.status}: {short(r.raw)}")
    want("after-sudo" in r.json()["head"] and "*" in r.json()["head"], f"the sudo job's output: {short(r.raw)}")
    c.jobs.append(r.json()["job"])
    # 6: a job that prints the secret from a file, masked.
    r = run(f"cat '{scratch}/ar-secret.txt'; echo; printf 'AR-%s\\n' CAT")
    want(r.status == 201 and "AR-CAT" in r.json()["head"], f"the cat job: HTTP {r.status}: {short(r.raw)}")
    c.jobs.append(r.json()["job"])
    # 7: a poll of job 1.
    r = c.rest("POST", f"{p}/jobs/{j1}", {}, tool="shell_write")
    want(r.status == 200, f"shell_write poll: HTTP {r.status}: {short(r.raw)}")
    # 8, 9: a file written and read.
    path = f"{scratch}/ar-file.txt"
    r = c.rest("POST", f"{p}/fs/write", {"path": path, "content": "AR file\n", "if_match": "absent"}, tool="fs_write")
    want(r.status == 200, f"fs_write: HTTP {r.status}: {short(r.raw)}")
    r = c.rest("POST", f"{p}/fs/read", {"path": path}, tool="fs_read")
    want(r.status == 200, f"fs_read: HTTP {r.status}: {short(r.raw)}")
    # 10: a file over 4 KiB, which the cast cuts.
    r = c.rest("POST", f"{p}/fs/write", {"path": f"{scratch}/ar-long.txt", "content": "AR long \u20ac\n" * 500, "if_match": "absent"},
               tool="fs_write")
    want(r.status == 200, f"the long fs_write: HTTP {r.status}: {short(r.raw)}")
    # 11: an invalid request on the session: recorded with its 400.
    r = c.rest("POST", f"{p}/jobs", {"cmd": ""}, tool="shell_run")
    want(r.status == 400, f"an empty cmd: HTTP {r.status}: {short(r.raw)}")
    # An unknown handle: no session, so no recording holds it.
    r = c.rest("POST", f"/sessions/{H0}/jobs", {"cmd": "echo AR-NOWHERE", "login": False}, tool="shell_run",
               recorded=False)
    want(r.status == 410, f"an unknown handle: HTTP {r.status}: {short(r.raw)}")
    # 12: the close, the session's last call.
    r = c.rest("DELETE", p, tool="session_close")
    want(r.status == 204, f"DELETE {p}: HTTP {r.status}: {short(r.raw)}")
    c.save(out, handle=h)
    say(f"the REST scenario made {sum(x['recorded'] for x in c.calls)} recorded calls on {h}")


def scenario_mcp(out, scratch):
    srv = Server()
    c = Calls(srv)

    def sc(r, what):
        a = answer_of(r.raw)
        want(r.status == 200 and a is not None and "result" in a, f"{what}: HTTP {r.status}: {short(r.raw)}")
        res = a["result"]
        want(not res.get("isError"), f"{what}: an error: {short(res)}")
        return res["structuredContent"]

    s = sc(c.tool("session_open", {"target": "dev-ssh", "open_key": "phase18-mcp"}), "session_open")
    h = s["handle"]
    # A job that outlasts one progress period (3 s), so its SSE reply holds a progress notification.
    r = c.tool("shell_run", {"handle": h, "cmd": "sleep 4; printf 'MR-%s\\n' ONE", "login": False, "run_id": "lane-a"},
               progress="p-18")
    want((r.ctype or "").startswith("text/event-stream"), f"shell_run with a progressToken: Content-Type {r.ctype!r}")
    notes = [m for m in sse_messages(r.raw) if m.get("method") == "notifications/progress"]
    want(len(notes) >= 1, f"the SSE reply has no progress notification: {short(r.raw)}")
    s = sc(r, "shell_run")
    want(s["status"] == "exited", f"shell_run: {short(s)}")
    c.jobs.append(s["job"])
    sc(c.tool("wait_event", {"handle": h, "job": s["job"], "timeout_ms": 0}), "wait_event")
    sc(c.tool("fs_read", {"handle": h, "path": f"{scratch}/mr-file.txt"}), "fs_read")
    # An unknown handle: a tool error, recorded nowhere.
    r = c.tool("shell_run", {"handle": H0, "cmd": "echo MR-NOWHERE"}, recorded=False)
    a = answer_of(r.raw)
    want(a and a["result"].get("isError") and a["result"]["structuredContent"]["code"] == "session_expired",
         f"an unknown handle: {short(r.raw)}")
    sc(c.tool("session_close", {"handle": h}), "session_close")
    c.save(out, handle=h)
    say(f"the MCP scenario made {sum(x['recorded'] for x in c.calls)} recorded calls on {h}")


# ---------------------------------------------------------------------------------------------
# The recording against the calls


def read_jsonl(path):
    lines = Path(path).read_text().splitlines()
    want(lines, f"{path} is empty")
    head = json.loads(lines[0])
    want(set(head) == {"header"}, f"the JSONL's first line isn't the header: {short(lines[0])}")
    end = json.loads(lines[-1])
    want(set(end) == {"end"}, f"the JSONL's last line isn't the end: {short(lines[-1])}")
    return head["header"], [json.loads(x) for x in lines[1:-1]], end["end"]


def masked(data, secrets):
    out = bytearray(data)
    for s in secrets:
        i = data.find(s)
        while i >= 0:
            out[i:i + len(s)] = b"*" * len(s)
            i = data.find(s, i + 1)
    return bytes(out)


def check(jsonl, call_files, spool, secret_file, closed):
    header, records, end = read_jsonl(jsonl)
    want(header.get("kind") == "agent", f"the header's kind is {header.get('kind')!r}, want agent")
    want((header.get("cols"), header.get("rows")) == (120, 40), f"the header's size is {header.get('cols')}×{header.get('rows')}")
    want(header.get("input") is False, f"the header's input is {header.get('input')!r}")
    want(header.get("principal") == "dev" and header.get("target") == "dev-ssh",
         f"the header's principal and target: {header.get('principal')!r}, {header.get('target')!r}")
    want(records and records[0].get("kind") == "event" and records[0].get("event") == "opened",
         f"the first record isn't the opened event: {short(records[0] if records else None)}")
    if closed:
        want(end["state"] == "complete", f"the recording is {end['state']}, want complete")
        last = records[-1]
        want(last.get("kind") == "event" and last.get("event") == "end" and last.get("reason") == "closed",
             f"the last record isn't end (closed): {short(last)}")
    secrets = []
    if secret_file:
        secrets = [Path(secret_file).read_bytes().rstrip(b"\n")]
        want(secrets[0], "the secret file is empty")
        raw = Path(jsonl).read_bytes()
        want(secrets[0] not in raw, "the secret is in the JSONL's text")
    calls, jobs = [], []
    for f in call_files:
        doc = json.loads(Path(f).read_text())
        calls += [c for c in doc["calls"] if c["recorded"]]
        jobs += doc["jobs"]
    # Every record of the new kinds, and their order.
    heads, reqs, datas, replies, outputs, ended = [], {}, {}, {}, {}, {}
    pos = {}
    for i, r in enumerate(records):
        k = r.get("kind")
        if k in ("request", "reply_data", "job_output"):
            d = unb64(r["data"])
            want(1 <= len(d) <= MAX_BODY_RECORD, f"record {i} ({k}) holds {len(d)} bytes: want 1–65536")
            if secrets:
                want(secrets[0] not in d, f"record {i} ({k}) holds the secret")
        if k == "call":
            want(list(r)[2:] == CALL_KEYS, f"call record {i}'s keys are {list(r)}")
            heads.append(r)
            pos.setdefault(("call", r["call"]), i)
        elif k == "request":
            reqs.setdefault(r["call"], []).append(unb64(r["data"]))
            pos.setdefault(("request", r["call"]), i)
        elif k == "reply_data":
            datas.setdefault(r["call"], []).append(unb64(r["data"]))
            pos.setdefault(("reply_data", r["call"]), i)
        elif k == "reply":
            want(list(r)[2:] == REPLY_KEYS, f"reply record {i}'s keys are {list(r)}")
            want(r["call"] not in replies, f"call {r['call']} has two reply records")
            replies[r["call"]] = r
            pos[("reply", r["call"])] = i
        elif k == "job_output":
            want(J_RE.match(r["job"] or ""), f"record {i}: a job_output with job {r.get('job')!r}")
            outputs.setdefault(r["job"], []).append((r["offset"], unb64(r["data"]), i))
        elif k == "event" and r.get("event") == "job_ended":
            want(set(r) == {"t_us", "kind", "event", "job", "status", "exit_code", "bytes"}, f"job_ended record {i}: {short(r)}")
            want(r["job"] not in ended, f"job {r['job']} ended twice")
            ended[r["job"]] = (r, i)
        elif k == "event" and r.get("event") == "end":
            pos["end"] = i
    numbers = [h["call"] for h in heads]
    want(numbers == list(range(1, len(heads) + 1)), f"the calls are numbered {numbers}, want 1–{len(heads)} in order")
    want(len(heads) == len(calls), f"the recording holds {len(heads)} calls; the client made {len(calls)} on the session")
    for n, (h, c) in enumerate(zip(heads, calls), start=1):
        what = f"call {n} ({c['api']} {c['tool']})"
        sent = unb64(c["request"])
        got = {k: h[k] for k in CALL_KEYS[1:]}
        exp = {"api": c["api"], "method": c["method"], "path": c["path"], "tool": c["tool"], "rpc_id": c["rpc_id"],
               "run_id": c["run_id"], "traceparent": c["traceparent"], "bytes": len(sent)}
        want(got == exp, f"{what}: the call record is {short(got)}, want {short(exp)}")
        want(b"".join(reqs.get(n, [])) == sent, f"{what}: the request records don't hold the request's bytes")
        received = unb64(c["reply"])
        want(b"".join(datas.get(n, [])) == received,
             f"{what}: the reply_data records ({sum(map(len, datas.get(n, [])))} bytes) aren't the {len(received)} bytes the client got")
        rep = replies.get(n)
        want(rep is not None, f"{what}: no reply record")
        want((rep["status"], rep["content_type"], rep["bytes"], rep["complete"]) == (c["status"], c["content_type"], len(received), True),
             f"{what}: the reply record is {short(rep)}; the client got HTTP {c['status']}, {c['content_type']!r}, {len(received)} bytes")
        order = [pos.get((k, n)) for k in ("call", "request", "reply_data", "reply")]
        seen = [x for x in order if x is not None]
        want(seen == sorted(seen) and order[0] == min(seen) and order[3] == max(seen),
             f"{what}: its records are out of order: call, request, reply_data, reply at {order}")
        if c["tool"] == "shell_run" and c["status"] in (200, 201):
            job = (json.loads(received) if c["api"] == "rest" else answer_of(received)["result"]["structuredContent"]).get("job")
            if job in outputs:
                first = min(i for _, _, i in outputs[job])
                want(first > order[0], f"{what}: job {job}'s output was recorded before the call")
    if closed:
        last_call = len(heads)
        want(pos.get(("reply", last_call), -1) < pos["end"] and pos[("call", last_call)] == max(pos[("call", k)] for k in range(1, last_call + 1)),
             "the closing call isn't the last, or its reply comes after the end")
        want(calls[-1]["tool"] == "session_close", f"the last recorded call is {calls[-1]['tool']}, want session_close")
    # Each job's output: whole, in order, without overlap, masked, then job_ended.
    spool = Path(spool)
    for job in jobs:
        want(job in outputs, f"job {job} has no job_output record")
        parts = sorted(outputs[job], key=lambda x: x[2])
        at = parts[0][0]
        want(at == 0, f"job {job}'s output starts at offset {at}, want 0")
        for off, d, i in parts:
            want(off == at, f"job {job}: record {i} has offset {off}, want {at}: overlapping or missing bytes")
            at += len(d)
        got = b"".join(d for _, d, _ in parts)
        real = (spool / job / "out").read_bytes()
        want(len(got) == len(real), f"job {job}: {len(got)} bytes recorded; its spool's out has {len(real)}")
        want(got == masked(real, secrets), f"job {job}: the recorded output isn't the spool's out, masked")
        want(job in ended, f"job {job} has no job_ended event")
        ev, i = ended[job]
        code = int((spool / job / "exit").read_text().strip())
        want((ev["status"], ev["exit_code"], ev["bytes"]) == ("exited", code, len(real)),
             f"job {job}: job_ended is {short(ev)}; want exited, exit code {code}, {len(real)} bytes")
        want(i > max(x for _, _, x in parts), f"job {job}: job_ended comes before its last output")
    print(json.dumps({"calls": len(heads), "jobs": len(jobs), "records": len(records),
                      "job_output_bytes": sum(len(d) for p in outputs.values() for _, d, _ in p)}))
    say(f"{len(heads)} calls byte-exact and {len(jobs)} jobs' output whole and masked")


# ---------------------------------------------------------------------------------------------
# The agent cast


def as_text(words):
    """Words as the transcript shows them, on lines of their own."""
    body = words.encode()
    if len(body) > CAST_BODY_MAX:
        cut = CAST_BODY_MAX
        while cut > 0 and (body[cut] & 0xC0) == 0x80:
            cut -= 1
        words = body[:cut].decode() + f"… ({len(body) - cut} more bytes)"
    text = re.sub(r"(?<!\r)\n", "\r\n", words)
    return text if text == "" or text.endswith("\r\n") else text + "\r\n"


def line_of(tool, args):
    """What a call's line says it does, up to its number."""
    if tool == "shell_run":
        return f"$ {args['cmd']}" + ("  (with sudo)" if args.get("sudo") else "")
    if tool in ("fs_read", "fs_write"):
        return f"{'reads' if tool == 'fs_read' else 'writes'} {args['path']}"
    return {"session_open": "opens the session", "session_close": "closes the session",
            "shell_write": "reads the job's output"}.get(tool, tool)


def check_cast(cast, call_files, rid, cut_expected):
    """The transcript says what each call did and what came of it, and never as the JSON it went in."""
    lines = Path(cast).read_text().splitlines()
    want(lines, "the cast is empty")
    head = json.loads(lines[0])
    want(head.get("version") == 2 and head.get("width") == 120 and head.get("height") == 40,
         f"the cast's header: {short(lines[0])}")
    want(head.get("title") == f"dev-ssh · {rid}", f"the cast's title is {head.get('title')!r}")
    events = [json.loads(x) for x in lines[1:]]
    times = [e[0] for e in events]
    want(times == sorted(times), "the cast's events aren't in time order")
    want(all(e[1] in ("o", "m") for e in events), f"the agent cast has events other than o and m: {sorted({e[1] for e in events})}")
    text = "".join(e[2] for e in events if e[1] == "o")
    calls = []
    for f in call_files:
        calls += [c for c in json.loads(Path(f).read_text())["calls"] if c["recorded"]]
    longs = 0
    for n, c in enumerate(calls, start=1):
        sent = json.loads(unb64(c["request"]) or b"{}")
        args = sent if c["api"] == "rest" else sent["params"]["arguments"]
        asked = line_of(c["tool"], args)
        found = re.search("\r\n" + re.escape(f"\x1b[1m{asked}") + r"[^\r\n]*\x1b\[0m\x1b\[2m  #" + str(n) + re.escape("\x1b[0m\r\n"), text)
        want(found, f"the cast lacks call {n}'s line, {asked!r}")
        after = text[found.end():]
        if c["tool"] == "fs_write":
            content = as_text(args["content"])
            longs += "more bytes)" in content
            want(after.startswith(content), f"the cast doesn't show what call {n} wrote after its line")
        got = unb64(c["reply"])
        if c["api"] == "rest":
            said, failed = json.loads(got or b"{}"), c["status"] >= 400
            if failed:
                said = said["error"]
        else:
            answer = answer_of(got)["result"]
            said, failed = answer["structuredContent"], answer.get("isError", False)
        if failed:
            why = as_text(f"{said['code']}: {said.get('message') or said['detail']}")
            want(f"\x1b[1;31m#{n} failed:\x1b[0m {why}" in after, f"the cast doesn't say why call {n} failed: {why!r}")
        elif c["tool"] == "fs_read":
            want(as_text(said["content"]) in after, f"the cast doesn't show what call {n} read")
    for json_key in ("jsonrpc", "structuredContent", "yield_ms"):
        want(json_key not in text, f"the cast shows a call's JSON: {json_key}")
    if cut_expected:
        want(longs, "no file over 4 KiB was cut with its count")
    want("\x1b[2m[exited 0]\x1b[0m\r\n" in text, "the cast has no job's end")
    want("AR-ONE\r\n" in text or "MR-ONE\r\n" in text, "the cast doesn't show a job's output, with CRLF")
    say(f"the cast reads as what {len(calls)} calls did and what came of them")


# ---------------------------------------------------------------------------------------------
# Single calls, and the bench's loops


def audit_session(handle):
    out = subprocess.run([ENV.get("SALSA_BIN", "salsa"), "audit", "list", "--json", "--limit", "0",
                          "--state-dir", ENV["SALSA_STATE"]], capture_output=True, text=True, timeout=60)
    want(out.returncode == 0, f"salsa audit list exited {out.returncode}: {out.stderr[:300]}")
    for e in json.loads(out.stdout)["entries"]:
        if e["action"] == "session.opened" and e["detail"].get("handle") == handle:
            return e["subject"]
    return None


def session_of(handle):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        sid = audit_session(handle)
        if sid:
            return sid
        time.sleep(0.1)
    raise Fail(f"no session.opened audit entry names the handle {handle}")


def open_session(open_key):
    srv = Server()
    body = {"target": "dev-ssh"}
    if open_key:
        body["open_key"] = open_key
    r = srv.send("POST", "/api/v1/sessions", compact(body).encode(), {"Content-Type": "application/json"})
    want(r.status in (200, 201), f"POST /sessions: HTTP {r.status}: {short(r.raw)}")
    h = r.json()["handle"]
    print(json.dumps({"handle": h, "session": session_of(h)}))


def act(method, path, body):
    srv = Server()
    data = None if body is None else body.encode()
    h = {"Content-Type": "application/json"} if data is not None else {}
    r = srv.send(method, "/api/v1" + path, data, h)
    j = r.json() if r.raw else None
    err = (j or {}).get("error") if isinstance(j, dict) else None
    print(json.dumps({"status": r.status, "code": err and err.get("code"), "retryable": err and err.get("retryable"),
                      "body": j}))


def tool(name, args):
    c = Calls(Server())
    r = c.tool(name, json.loads(args))
    a = answer_of(r.raw) if r.raw else None
    res = (a or {}).get("result") or {}
    scd = res.get("structuredContent") or {}
    print(json.dumps({"status": r.status, "is_error": bool(res.get("isError")), "code": scd.get("code"),
                      "retryable": scd.get("retryable"), "result": res}))


def recording_json(srv, sid):
    conn = http.client.HTTPSConnection(srv.host, srv.port, context=srv.ctx, timeout=10)
    conn.request("GET", f"/api/dev/sessions/{sid}/recording")
    r = conn.getresponse()
    raw = r.read()
    conn.close()
    want(r.status == 200, f"GET /api/dev/sessions/{sid}/recording: HTTP {r.status}: {short(raw)}")
    return json.loads(raw)


def durable(handle, sid, n):
    srv = Server()
    samples = []
    for i in range(n):
        body = compact({"cmd": f"echo durable-{i}", "login": False, "yield_ms": 10000}).encode()
        h = srv.auth("POST", f"/api/v1/sessions/{handle}/jobs")
        h["Content-Type"] = "application/json"
        r = srv.send("POST", f"/api/v1/sessions/{handle}/jobs", body, h, auth=False)
        t0 = time.monotonic()
        want(r.status == 201, f"durable call {i}: HTTP {r.status}: {short(r.raw)}")
        while True:
            j = recording_json(srv, sid)
            if j["pending_bytes"] == 0:
                break
            want(time.monotonic() - t0 < 10, f"durable call {i}: still pending after 10 s: {short(j)}")
            time.sleep(0.005)
        samples.append((time.monotonic() - t0) * 1000)
    print(json.dumps(stats(samples)))


def flood(handle, sid, nbytes):
    srv = Server()
    before = recording_json(srv, sid)
    cmd = f"base64 -w 76 /dev/urandom | head -c {nbytes}"
    body = compact({"cmd": cmd, "login": False, "yield_ms": 0, "max_output_tokens": 10}).encode()
    h = srv.auth("POST", f"/api/v1/sessions/{handle}/jobs")
    h["Content-Type"] = "application/json"
    t0 = time.monotonic()
    r = srv.send("POST", f"/api/v1/sessions/{handle}/jobs", body, h, auth=False)
    want(r.status == 201, f"the flood job: HTTP {r.status}: {short(r.raw)}")
    goal = before["durable_output_bytes"] + nbytes
    while True:
        j = recording_json(srv, sid)
        if j["durable_output_bytes"] >= goal and j["pending_bytes"] == 0:
            break
        want(time.monotonic() - t0 < 300, f"the flood isn't recorded after 300 s: {short(j)}")
        time.sleep(0.02)
    s = time.monotonic() - t0
    print(json.dumps({"mb_s": nbytes / 1e6 / s, "seconds": s, "lost_records": j["lost_records"]}))


def lines_bench(url, rid, first, count, n):
    u = urllib.parse.urlsplit(url)
    ctx = ssl.create_default_context(cafile=str(Path(ENV["SALSA_STATE"]) / "tls" / "cert.pem"))
    samples = []
    for i in range(n):
        conn = http.client.HTTPSConnection(u.hostname, u.port, context=ctx, timeout=60)
        t0 = time.monotonic()
        conn.request("GET", f"/api/v1/recordings/{rid}/lines?first={first}&count={count}")
        r = conn.getresponse()
        raw = r.read()
        samples.append((time.monotonic() - t0) * 1000)
        conn.close()
        want(r.status == 200, f"lines request {i}: HTTP {r.status}: {short(raw)}")
        j = json.loads(raw)
        want(len(j["lines"]) == count and j["complete"], f"lines request {i}: {len(j['lines'])} lines, complete {j['complete']}")
    print(json.dumps(stats(samples)))


def main(argv):
    if not argv:
        raise Fail("usage: see the docstring")
    cmd, rest = argv[0], argv[1:]

    def opt(name, default=None):
        if name in rest:
            i = rest.index(name)
            v = rest[i + 1]
            del rest[i:i + 2]
            return v
        return default

    def flag(name):
        if name in rest:
            rest.remove(name)
            return True
        return False

    if cmd == "rest":
        scratch, ref = opt("--dir"), opt("--secret-ref")
        scenario_rest(rest[0], scratch, ref)
    elif cmd == "mcp":
        scratch = opt("--dir")
        scenario_mcp(rest[0], scratch)
    elif cmd == "check":
        spool, secret, closed = opt("--spool"), opt("--secret"), flag("--closed")
        check(rest[0], rest[1:], spool, secret, closed)
    elif cmd == "cast":
        cut = flag("--cut")
        check_cast(rest[0], rest[1:-1], rest[-1], cut)
    elif cmd == "session-of":
        print(session_of(rest[0]))
    elif cmd == "open":
        open_session(rest[0] if rest else None)
    elif cmd == "act":
        act(rest[1], rest[2], rest[3] if len(rest) > 3 else None)
    elif cmd == "tool":
        tool(rest[1], rest[2])
    elif cmd == "durable":
        durable(rest[0], rest[1], int(rest[2]))
    elif cmd == "flood":
        flood(rest[0], rest[1], int(rest[2]))
    elif cmd == "lines-bench":
        lines_bench(rest[0], rest[1], int(rest[2]), int(rest[3]), int(rest[4]))
    else:
        raise Fail(f"unknown subcommand {cmd}")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)
