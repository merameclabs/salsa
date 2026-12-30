#!/usr/bin/env python3
"""Gate 21's scripted MCP client (and its bench), on gate 19's oauth.py, which it loads by path. Run
with `python3 -I`. It speaks to a `salsa serve` at --base, trusting --ca, and prints one JSON object
per run, for jq.

    mcp21.py --base URL --ca FILE SUBCOMMAND …

    call         one tools/call: NAME ARGUMENTS (JSON), as --token's Bearer (or --scheme) or, with
                 --agent-file, signed with DPoP as that agent through `salsa-dev agent headers`.
                 --elicit none|url|form|both|empty declares elicitation (empty: `{}`, form by the
                 spec's rule); --client NAME is clientInfo.name; --state S (or --state-json J)
                 and --responses JSON make it a retry; --progress asks for progress.
                 {"status", "ms", "result_type", "is_error", "sc", "inputs", "state", "error",
                  "text", "progress", "body"}
    approvals    approval_list: GET /api/v1/me/approvals                 {"status", "body"}
    approval     approval_get: GET /api/v1/me/approvals/ID               {"status", "body"}
    decide       approval_decide: POST /api/v1/me/approvals/ID {"decision": D}, or --raw TEXT
                                                                         {"status", "body"}
    canon        the SHA-256 (hex) of ARGUMENTS' canonical form: what an approval binds and
                 `policy.decided` records as `args`                       {"args"}
    bench-run    N allowed shell_run calls of `true` through --handle, on one kept-alive
                 connection                                              {"policy_run_ms": {...}}
    bench-confirm  N held shell_runs on --handle: each one's retry waits with its requestState
                 while --cookie's user confirms; the time from the confirmation's answer to the
                 retry's result                                          {"confirm_resume_ms": {...}}
    serve        the subcommands above, one after another, for a script that would otherwise start
                 a Python for each (lib.sh's m21_serve and mj), as oauth.py serve does and in its
                 form: N, OUT, ERR and N arguments on stdin, each ended by a NUL; what
                 `mcp21.py --base URL --ca FILE ARGUMENTS…` would print in OUT, its stderr in ERR,
                 and its exit status as one line on stdout. It ends when stdin does.

The approvals' calls are the contract's operations (api/openapi.json), by the `session` scheme: a
browser's, same-origin (`Sec-Fetch-Site: same-origin`), with the session cookie --cookie when one is
given (none in --dev, where a same-origin request is the dev user). Their refusals are problem
details: `.body.code` and `.body.detail`.
"""

import argparse
import hashlib
import importlib.util
import json
import os
import pathlib
import re
import secrets
import subprocess
import sys
import threading
import time
import urllib.parse

_OAUTH = pathlib.Path(__file__).resolve().parents[1] / "19-mcp-authorization-server" / "oauth.py"
_spec = importlib.util.spec_from_file_location("oauth19", _OAUTH)
assert _spec is not None and _spec.loader is not None, f"can't load {_OAUTH}"
oauth = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(oauth)

V = oauth.V
APPROVALS = "/api/v1/me/approvals"  # approval_list, approval_get, approval_decide
CAPS = {
    "none": None,
    "url": {"url": {}},
    "form": {"form": {}},
    "both": {"form": {}, "url": {}},
    "empty": {},
}
_next_id = [1]


def meta(elicit, client):
    caps = {}
    if CAPS[elicit] is not None:
        caps["elicitation"] = CAPS[elicit]
    return {"io.modelcontextprotocol/protocolVersion": V,
            "salsa/structuredContent": True, "io.modelcontextprotocol/clientCapabilities": caps,
            "io.modelcontextprotocol/clientInfo": {"name": client, "version": "21"}}


def dev_bin():
    return os.environ.get("SALSA_DEV_BIN") or str(pathlib.Path.cwd() / "target" / "debug" / "salsa-dev")


def dpop_headers(agent_file, url):
    """Fresh `Authorization: DPoP …` and `DPoP: …` headers for one request, from salsa-dev."""
    out = subprocess.run([dev_bin(), "agent", "headers", "--agent-file", agent_file, "--method", "POST",
                          "--url", url], capture_output=True, text=True, timeout=30)
    if out.returncode != 0:
        sys.exit(f"mcp21.py: salsa-dev agent headers exited {out.returncode}: {out.stderr[-600:]}")
    h = {}
    for line in out.stdout.splitlines():
        k, sep, v = line.partition(": ")
        if sep and k in ("Authorization", "DPoP"):
            h[k] = v.strip()
    if "Authorization" not in h:
        sys.exit(f"mcp21.py: salsa-dev agent headers printed no Authorization line: {out.stdout[:300]}")
    return h


def sse_messages(text):
    msgs = []
    for line in text.splitlines():
        if line.startswith("data: "):
            try:
                msgs.append(json.loads(line[len("data: "):]))
            except ValueError:
                pass
    return msgs


class Caller:
    def __init__(self, srv, a):
        self.srv = srv
        self.token = getattr(a, "token", None)
        self.scheme = getattr(a, "scheme", "Bearer")
        self.agent_file = getattr(a, "agent_file", None)
        self.extra = oauth.kv(getattr(a, "header", None))
        self.elicit = getattr(a, "elicit", "none")
        self.client = getattr(a, "client", "salsa-gate-21")

    def call(self, name, args, state=None, state_json=None, responses=None, progress=False, keep=False):
        params = {"name": name, "arguments": args, "_meta": meta(self.elicit, self.client)}
        if progress:
            params["_meta"]["progressToken"] = f"p-{secrets.token_hex(4)}"
        if state_json is not None:
            params["requestState"] = state_json
        elif state is not None:
            params["requestState"] = state
        if responses is not None:
            params["inputResponses"] = responses
        rid = _next_id[0]
        _next_id[0] += 1
        h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
             "MCP-Protocol-Version": V, "Mcp-Method": "tools/call", "Mcp-Name": name}
        handle = (args or {}).get("handle")
        if isinstance(handle, str):
            h["Mcp-Param-Handle"] = handle
        if self.agent_file:
            h.update(dpop_headers(self.agent_file, self.srv.base + "/mcp"))
        elif self.token is not None:
            h["Authorization"] = f"{self.scheme} {self.token}"
        h.update(dict(self.extra))
        body = {"jsonrpc": "2.0", "id": rid, "method": "tools/call", "params": params}
        t0 = time.perf_counter()
        r = self.srv.send("POST", "/mcp", h, body, keep=keep)
        ms = (time.perf_counter() - t0) * 1000
        msg, notes = r["body"], []
        if "text/event-stream" in r["headers"].get("content-type", ""):
            msgs = sse_messages(r["raw"].decode("utf-8", "replace"))
            notes = [m.get("params", {}).get("message") for m in msgs if m.get("method") == "notifications/progress"]
            msg = next((m for m in msgs if "id" in m), None)
        out = {"status": r["status"], "ms": round(ms, 3), "result_type": None, "is_error": None, "sc": None,
               "inputs": None, "state": None, "error": None, "text": None, "progress": notes, "body": msg}
        if isinstance(msg, dict) and isinstance(msg.get("error"), dict):
            out["error"] = msg["error"]
        if isinstance(msg, dict) and isinstance(msg.get("result"), dict):
            res = msg["result"]
            out["result_type"] = res.get("resultType")
            out["is_error"] = res.get("isError")
            out["sc"] = res.get("structuredContent")
            out["inputs"] = res.get("inputRequests")
            out["state"] = res.get("requestState")
            if isinstance(res.get("content"), list):
                out["text"] = "\n".join(c.get("text", "") for c in res["content"] if isinstance(c, dict))
        return out


def page(srv, method, path, cookie, body=None):
    r = srv.send(method, path, oauth.site(cookie, post=method == "POST"), body)
    return {"status": r["status"], "body": r["body"]}


def canonical(value, skip=()):
    if isinstance(value, dict):
        keys = sorted(k for k, v in value.items() if v is not None and k not in skip)
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + canonical(value[k]) for k in keys) + "}"
    if isinstance(value, list):
        return "[" + ",".join(canonical(v) for v in value) + "]"
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def args_hash(args):
    return hashlib.sha256(canonical(args, ("handle", "run_id", "step", "call_id")).encode()).hexdigest()


def approval_of(r):
    """The ap-… id a held call named: its URL elicitation's (the app's /app/confirmations/ID), or its
    approval_required's."""
    url = None
    inputs = r.get("inputs") or {}
    if isinstance(inputs.get("confirm"), dict):
        url = inputs["confirm"].get("params", {}).get("url")
    if url is None and isinstance(r.get("sc"), dict) and isinstance(r["sc"].get("approval"), dict):
        return r["sc"]["approval"].get("id")
    if url:
        m = re.fullmatch(r"/app/confirmations/(ap-[0-9a-f]{24})", urllib.parse.urlsplit(url).path)
        return m.group(1) if m else None
    return None


def bench_run(srv, a):
    c = Caller(srv, a)
    times = []
    run = secrets.token_hex(4)
    for i in range(a.count):
        args = {"handle": a.handle, "cmd": "true", "login": False, "call_id": f"bench-{run}-{i}"}
        r = c.call("shell_run", args, keep=True)
        times.append(r["ms"])
        if r["status"] != 200 or r["result_type"] != "complete" or r["is_error"] or (r["sc"] or {}).get("replayed") is not False:
            sys.exit(f"mcp21.py bench-run: a call failed or was replayed: {json.dumps(r)[:600]}")
    return {"policy_run_ms": oauth.summary(times)}


def bench_confirm(srv, a):
    a.elicit = "url"
    c = Caller(srv, a)
    times = []
    run = secrets.token_hex(4)
    for i in range(a.count):
        args = {"handle": a.handle, "cmd": f"true # {run}-{i}", "login": False}
        held = c.call("shell_run", args)
        ap = approval_of(held)
        if held["result_type"] != "input_required" or not held["state"] or not ap:
            sys.exit(f"mcp21.py bench-confirm: the call wasn't held: {json.dumps(held)[:600]}")
        got = {}

        def retry():
            r = Caller(oauth.Server(a.base, a.ca), a).call(
                "shell_run", args, state=held["state"], responses={"confirm": {"action": "accept"}})
            got["r"], got["end"] = r, time.perf_counter()

        t = threading.Thread(target=retry)
        t.start()
        time.sleep(0.3)  # the retry is waiting by now
        d = page(srv, "POST", f"{APPROVALS}/{ap}", a.cookie, {"decision": "confirm"})
        answered = time.perf_counter()
        t.join(30)
        r = got.get("r")
        if d["status"] != 200 or r is None or r["result_type"] != "complete" or r["is_error"]:
            sys.exit(f"mcp21.py bench-confirm: confirm {d['status']}, retry {json.dumps(r)[:600]}")
        if r["ms"] < 250:
            sys.exit(f"mcp21.py bench-confirm: the retry answered in {r['ms']} ms, before the confirmation")
        times.append((got["end"] - answered) * 1000)
    return {"confirm_resume_ms": oauth.summary(times)}


def cookie_args(argv):
    """argv with `--cookie VALUE` as `--cookie=VALUE`: argparse takes a VALUE that starts with -,
    as a session cookie can, for an option."""
    out, i = [], 0
    while i < len(argv):
        if argv[i] == "--cookie" and i + 1 < len(argv):
            out.append(f"--cookie={argv[i + 1]}")
            i += 2
        else:
            out.append(argv[i])
            i += 1
    return out


def parser():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--base", required=True)
    p.add_argument("--ca", required=True)
    sub = p.add_subparsers(dest="cmd", required=True)

    def who(q):
        q.add_argument("--token")
        q.add_argument("--scheme", default="Bearer")
        q.add_argument("--agent-file")
        q.add_argument("--header", action="append")
        q.add_argument("--elicit", default="none", choices=sorted(CAPS))
        q.add_argument("--client", default="salsa-gate-21")

    q = sub.add_parser("call")
    who(q)
    q.add_argument("--state")
    q.add_argument("--state-json")
    q.add_argument("--responses")
    q.add_argument("--progress", action="store_true")
    q.add_argument("name")
    q.add_argument("arguments")
    for name in ("approvals", "approval", "decide"):
        q = sub.add_parser(name)
        q.add_argument("--cookie", default="")
        if name != "approvals":
            q.add_argument("id")
        if name == "decide":
            q.add_argument("decision", nargs="?", default="confirm")
            q.add_argument("--raw")
    q = sub.add_parser("canon")
    q.add_argument("arguments")
    q = sub.add_parser("bench-run")
    who(q)
    q.add_argument("--handle", required=True)
    q.add_argument("--count", type=int, default=50)
    q = sub.add_parser("bench-confirm")
    who(q)
    q.add_argument("--cookie", required=True)
    q.add_argument("--handle", required=True)
    q.add_argument("--count", type=int, default=20)
    sub.add_parser("serve")
    return p


def run(a):
    """One subcommand's answer."""
    srv = oauth.Server(a.base, a.ca)
    if a.cmd == "call":
        responses = json.loads(a.responses) if a.responses is not None else None
        state_json = json.loads(a.state_json) if a.state_json is not None else None
        out = Caller(srv, a).call(a.name, json.loads(a.arguments), state=a.state, state_json=state_json,
                                  responses=responses, progress=a.progress)
    elif a.cmd == "approvals":
        out = page(srv, "GET", APPROVALS, a.cookie)
    elif a.cmd == "approval":
        out = page(srv, "GET", f"{APPROVALS}/{a.id}", a.cookie)
    elif a.cmd == "decide":
        body = a.raw if a.raw is not None else {"decision": a.decision}
        out = page(srv, "POST", f"{APPROVALS}/{a.id}", a.cookie, body)
    elif a.cmd == "canon":
        out = {"args": args_hash(json.loads(a.arguments))}
    elif a.cmd == "bench-run":
        out = bench_run(srv, a)
    else:
        out = bench_confirm(srv, a)
    return out


def fresh():
    _next_id[0] = 1


def main():
    p = parser()

    def parse(argv):
        return p.parse_args(cookie_args(argv))

    a = parse(sys.argv[1:])
    if a.cmd == "serve":
        oauth.serve(parse, a.base, a.ca, run, fresh)
    else:
        print(json.dumps(run(a), ensure_ascii=False))


if __name__ == "__main__":
    main()
