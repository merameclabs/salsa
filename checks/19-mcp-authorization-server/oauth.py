#!/usr/bin/env python3
"""Gate 19's scripted OAuth client. Run with `python3 -I`. It speaks to a login-mode `salsa serve`
at --base, trusting --ca, and prints one JSON object per run: the shell checks judge it with jq. It
needs no crypto library: PKCE is SHA-256, and a PASETO's claims are read without verifying it.

    oauth.py --base URL --ca FILE SUBCOMMAND …

    authorize   GET /oauth/authorize as a client's link: no cookie, no redirect followed
                {"status", "location", "content_type", "body", "request", "verifier", "challenge",
                 "state", "query"}  (request: the ID of a 303 to /app/consent/ID, or null)
    request     authorization_request_get: GET /api/v1/me/authorization-requests/ID with a session
                cookie                                                 {"status", "body"}
    decide      authorization_request_decide: POST /api/v1/me/authorization-requests/ID
                {"decision": …}, or --raw TEXT                         {"status", "body"}
    flow        authorize, request, decide when asked, then the token request for the code
                {"authorize", "request", "decide", "location", "params", "verifier", "state",
                 "token"}  (params: the location's query, each name to its list of values)
    token       POST /oauth/token with the given form                  {"status", "headers", "body"}
    refresh     the refresh_token grant                                {"status", "headers", "body"}
    grants      app_list: GET /api/v1/me/apps (the grants, as {"items", "next_cursor"})
                                                                       {"status", "body"}
    revoke      app_revoke: DELETE /api/v1/me/apps/ID with If-Match * (--if-match TAG; an empty
                TAG sends none)                                        {"status", "body"}
    mcp         one JSON-RPC request to /mcp                           {"status", "headers", "www", "body"}
    tool        tools/call                                             {"status", "www", "is_error", "sc", "text"}
    claims      a token's claims (its PASETO message), unverified
    browser     what a person does with an authorization URL a client printed: follow it to the
                consent page, decide, and deliver the redirect to a loopback callback
                {"request", "decide", "location", "callback_status"}
    bench-run   N `shell_run` calls of `true` on one kept-alive connection  {"bearer_run_ms": {...}}
    bench-refresh  N refresh grants in a row, each on a fresh connection    {"refresh_ms": {...}, "refresh_token"}
    serve       the subcommands above, one after another, for a script that would otherwise start
                a Python for each (lib.sh's oauth_serve and opj). A request on stdin is
                N, OUT, ERR and N arguments (a subcommand and its own), each ended by a NUL. It is
                run as `oauth.py --base URL --ca FILE ARGUMENTS…` would be, on connections of its
                own, with what that would print in OUT and its stderr in ERR; then its exit status
                is one line on stdout. It ends when stdin does.

Headers in "headers" are lowercased, the last value of a repeated one; "www" lists every
WWW-Authenticate value in order.
"""

import argparse
import base64
import contextlib
import hashlib
import http.client
import json
import os
import secrets
import socket
import ssl
import statistics
import sys
import time
import traceback
import urllib.parse

V = "2026-07-28"
SESSION_COOKIE = "__Host-salsa_session"


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def pkce():
    verifier = b64url(secrets.token_bytes(32))
    return verifier, b64url(hashlib.sha256(verifier.encode()).digest())


def kv(items):
    out = []
    for item in items or []:
        k, sep, v = item.partition("=")
        if not sep:
            sys.exit(f"oauth.py: {item!r} isn't NAME=VALUE")
        out.append((k, v))
    return out


def body_of(raw: bytes, ctype: str):
    text = raw.decode("utf-8", "replace")
    if "json" in (ctype or ""):
        try:
            return json.loads(text)
        except ValueError:
            return text
    return text


class Server:
    def __init__(self, base: str, ca: str):
        u = urllib.parse.urlsplit(base)
        if u.scheme != "https" or not u.hostname:
            sys.exit(f"oauth.py: --base {base!r} isn't an https URL")
        self.base = base.rstrip("/")
        self.host = u.hostname
        self.port = u.port or 443
        self.ctx = ssl.create_default_context(cafile=ca)
        self.conn = None

    def connect(self, keep=False):
        if keep and self.conn is not None:
            return self.conn
        conn = http.client.HTTPSConnection(self.host, self.port, context=self.ctx, timeout=30)
        conn.connect()
        # Each request goes out in one write; no Nagle delay waits for the server's ACK.
        conn.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        if keep:
            self.conn = conn
        return conn

    def send(self, method, path, headers=None, body=None, keep=False):
        if isinstance(body, (dict, list)):
            body = json.dumps(body, separators=(",", ":")).encode()
        elif isinstance(body, str):
            body = body.encode()
        conn = self.connect(keep)
        conn.putrequest(method, path, skip_accept_encoding=True)
        for k, v in (headers or {}).items():
            conn.putheader(k, v)
        conn.putheader("Content-Length", str(len(body or b"")))
        conn.endheaders(body)
        resp = conn.getresponse()
        raw = resp.read()
        if not keep:
            conn.close()
        hdrs = {}
        www = []
        for k, v in resp.getheaders():
            hdrs[k.lower()] = v
            if k.lower() == "www-authenticate":
                www.append(v)
        ctype = hdrs.get("content-type", "")
        return {"status": resp.status, "headers": hdrs, "www": www, "body": body_of(raw, ctype), "raw": raw}


def site(cookie, post=False):
    h = {"Sec-Fetch-Site": "same-origin"}
    if cookie:
        h["Cookie"] = f"{SESSION_COOKIE}={cookie}"
    if post:
        h["Content-Type"] = "application/json"
    return h


def authorize(srv: Server, a):
    verifier, challenge = pkce()
    if a.challenge is not None:
        challenge = a.challenge
    state = a.state if a.state is not None else b64url(secrets.token_bytes(16))
    params = [
        ("response_type", "code"),
        ("client_id", a.client_id),
        ("redirect_uri", a.redirect_uri),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("scope", a.scope),
        ("resource", a.resource if a.resource is not None else srv.base + "/mcp"),
    ]
    if a.prompt is not None:
        params.append(("prompt", a.prompt))
    for k, v in kv(a.param):
        params = [(pk, pv) for pk, pv in params if pk != k] + [(k, v)]
    params += kv(a.dup)
    params = [(k, v) for k, v in params if k not in set(a.omit or [])]
    query = a.raw_query if a.raw_query is not None else urllib.parse.urlencode(params)
    r = srv.send("GET", "/oauth/authorize?" + query, {"Sec-Fetch-Site": "cross-site"})
    loc = r["headers"].get("location")
    request = None
    # The 303 goes to the app's consent page.
    if r["status"] == 303 and loc and loc.startswith("/app/consent/"):
        request = loc[len("/app/consent/"):]
    body = r["body"] if isinstance(r["body"], str) else json.dumps(r["body"])
    return {
        "status": r["status"],
        "location": loc,
        "content_type": r["headers"].get("content-type"),
        "body": body[:2000],
        "request": request,
        "verifier": verifier,
        "challenge": challenge,
        "state": state,
        "query": params,
    }


# The app's consent page's operations (the old page's /api/oauth/requests/ID is gone).
REQUESTS = "/api/v1/me/authorization-requests/"


def get_request(srv, cookie, rid):
    r = srv.send("GET", REQUESTS + urllib.parse.quote(rid, safe=""), site(cookie))
    return {"status": r["status"], "body": r["body"]}


def decide(srv, cookie, rid, decision, raw=None):
    body = raw if raw is not None else {"decision": decision}
    r = srv.send("POST", REQUESTS + urllib.parse.quote(rid, safe=""), site(cookie, post=True), body)
    return {"status": r["status"], "body": r["body"]}


def form_post(srv, pairs, headers=None, keep=False):
    h = {"Content-Type": "application/x-www-form-urlencoded"}
    h.update(dict(headers or []))
    r = srv.send("POST", "/oauth/token", h, urllib.parse.urlencode(pairs), keep=keep)
    return {"status": r["status"], "headers": r["headers"], "body": r["body"]}


def edit(pairs, set_, omit):
    for k, v in set_:
        pairs = [(pk, pv) for pk, pv in pairs if pk != k] + [(k, v)]
    return [(k, v) for k, v in pairs if k not in set(omit or [])]


def location_params(loc):
    if not loc:
        return {}
    return urllib.parse.parse_qs(urllib.parse.urlsplit(loc).query, keep_blank_values=True)


def flow(srv, a):
    out = {"authorize": authorize(srv, a), "request": None, "decide": None, "location": None,
           "params": {}, "verifier": None, "state": None, "token": None}
    out["verifier"], out["state"] = out["authorize"]["verifier"], out["authorize"]["state"]
    rid = out["authorize"]["request"]
    if rid is None:
        return out
    out["request"] = get_request(srv, a.cookie, rid)
    body = out["request"]["body"]
    if out["request"]["status"] != 200 or not isinstance(body, dict):
        return out
    if body.get("state") == "consent":
        if a.decision == "none":
            return out
        out["decide"] = decide(srv, a.cookie, rid, a.decision)
        d = out["decide"]["body"]
        out["location"] = d.get("location") if isinstance(d, dict) else None
    elif body.get("state") == "redirect":
        out["location"] = body.get("location")
    out["params"] = location_params(out["location"])
    code = out["params"].get("code", [None])[0]
    if code is None or a.no_exchange:
        return out
    pairs = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", a.redirect_uri),
             ("code_verifier", out["verifier"]), ("client_id", a.client_id),
             ("resource", a.resource if a.resource is not None else srv.base + "/mcp")]
    out["token"] = form_post(srv, edit(pairs, kv(a.token_param), a.token_omit), kv(a.token_header))
    return out


def refresh(srv, a, keep=False):
    pairs = [("grant_type", "refresh_token"), ("refresh_token", a.refresh_token), ("client_id", a.client_id),
             ("resource", srv.base + "/mcp")]
    return form_post(srv, edit(pairs, kv(a.param), a.omit), kv(a.header), keep=keep)


def meta():
    return {"io.modelcontextprotocol/protocolVersion": V, "salsa/structuredContent": True, "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": {"name": "salsa-gate-19", "version": "19"}}


_next_id = [1]


def mcp(srv, token, method, params, scheme="Bearer", extra=None, keep=False, no_auth=False):
    params = dict(params or {})
    params["_meta"] = meta()
    rid = _next_id[0]
    _next_id[0] += 1
    h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
         "MCP-Protocol-Version": V, "Mcp-Method": method}
    if method == "tools/call":
        h["Mcp-Name"] = params.get("name", "")
        handle = (params.get("arguments") or {}).get("handle")
        if isinstance(handle, str):
            h["Mcp-Param-Handle"] = handle
    if not no_auth:
        h["Authorization"] = f"{scheme} {token}"
    h.update(dict(extra or []))
    r = srv.send("POST", "/mcp", h, {"jsonrpc": "2.0", "id": rid, "method": method, "params": params}, keep=keep)
    return {"status": r["status"], "headers": r["headers"], "www": r["www"], "body": r["body"]}


def tool(srv, token, name, args, keep=False):
    r = mcp(srv, token, "tools/call", {"name": name, "arguments": args}, keep=keep)
    out = {"status": r["status"], "www": r["www"], "is_error": None, "sc": None, "text": None, "body": r["body"]}
    b = r["body"]
    if isinstance(b, dict) and isinstance(b.get("result"), dict):
        res = b["result"]
        out["is_error"] = bool(res.get("isError"))
        out["sc"] = res.get("structuredContent")
        out["text"] = "\n".join(c.get("text", "") for c in res.get("content", []) if isinstance(c, dict))
    return out


def claims(token):
    if not token.startswith("v4.public."):
        sys.exit("oauth.py: not a v4.public token")
    body = token[len("v4.public."):]
    if "." in body:
        sys.exit("oauth.py: the token has a footer")
    raw = base64.urlsafe_b64decode(body + "=" * (-len(body) % 4))
    return json.loads(raw[:-64])


def browser(srv, a):
    """Follow a printed authorization URL as a signed-in person: its 303 to the consent page,
    the consent API, the decision, then the redirect to a loopback callback."""
    u = urllib.parse.urlsplit(a.url)
    if f"{u.scheme}://{u.netloc}" != srv.base:
        sys.exit(f"oauth.py: {a.url} isn't on {srv.base}")
    r = srv.send("GET", u.path + "?" + u.query, {"Sec-Fetch-Site": "cross-site"})
    loc = r["headers"].get("location") or ""
    if r["status"] != 303 or not loc.startswith("/app/consent/"):
        return {"error": f"/oauth/authorize answered {r['status']} {loc!r}: {str(r['body'])[:300]}"}
    rid = loc[len("/app/consent/"):]
    out = {"request": get_request(srv, a.cookie, rid), "decide": None, "location": None, "callback_status": None}
    body = out["request"]["body"]
    if isinstance(body, dict) and body.get("state") == "consent":
        out["decide"] = decide(srv, a.cookie, rid, a.decision)
        d = out["decide"]["body"]
        out["location"] = d.get("location") if isinstance(d, dict) else None
    elif isinstance(body, dict):
        out["location"] = body.get("location")
    cb = urllib.parse.urlsplit(out["location"] or "")
    if cb.scheme == "http" and cb.hostname in ("127.0.0.1", "localhost"):
        conn = http.client.HTTPConnection(cb.hostname, cb.port or 80, timeout=30)
        conn.request("GET", cb.path + ("?" + cb.query if cb.query else ""))
        out["callback_status"] = conn.getresponse().status
        conn.close()
    return out


def summary(samples):
    s = sorted(samples)
    return {"p50": round(statistics.median(s), 3), "p95": round(s[max(0, int(len(s) * 0.95 + 0.5) - 1)], 3),
            "max": round(s[-1], 3), "n": len(s)}


def bench_run(srv, a):
    # Each call has a call_id of its own, as gate 08's bench (mcp.py perf): the same arguments
    # within 2 s would be answered by the execute-once memory, without running anything.
    times = []
    run = secrets.token_hex(4)
    for i in range(a.count):
        t0 = time.perf_counter()
        args = {"handle": a.handle, "cmd": "true", "login": False, "call_id": f"bench-{run}-{i}"}
        r = tool(srv, a.token, "shell_run", args, keep=True)
        times.append((time.perf_counter() - t0) * 1000)
        if r["status"] != 200 or r["is_error"] or (r["sc"] or {}).get("replayed") is not False:
            sys.exit(f"oauth.py bench-run: a call failed or was replayed: {json.dumps(r)[:600]}")
    return {"bearer_run_ms": summary(times)}


def bench_refresh(srv, a):
    times = []
    token = a.refresh_token
    for _ in range(a.count):
        a.refresh_token = token
        t0 = time.perf_counter()
        r = refresh(srv, a)
        times.append((time.perf_counter() - t0) * 1000)
        if r["status"] != 200 or not isinstance(r["body"], dict) or "refresh_token" not in r["body"]:
            sys.exit(f"oauth.py bench-refresh: a refresh failed: {json.dumps(r)[:600]}")
        token = r["body"]["refresh_token"]
    return {"refresh_ms": summary(times), "refresh_token": token}


def parser():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--base", required=True)
    p.add_argument("--ca", required=True)
    sub = p.add_subparsers(dest="cmd", required=True)

    def authz_args(q):
        q.add_argument("--client-id", required=True)
        q.add_argument("--redirect-uri", required=True)
        q.add_argument("--resource")
        q.add_argument("--scope", default="mcp offline_access")
        q.add_argument("--state")
        q.add_argument("--prompt")
        q.add_argument("--challenge")
        q.add_argument("--param", action="append", help="NAME=VALUE: set (or replace) a parameter")
        q.add_argument("--dup", action="append", help="NAME=VALUE: add a parameter again")
        q.add_argument("--omit", action="append", help="NAME: leave a parameter out")
        q.add_argument("--raw-query")

    q = sub.add_parser("authorize")
    authz_args(q)
    q = sub.add_parser("request")
    q.add_argument("--cookie", required=True)
    q.add_argument("id")
    q = sub.add_parser("decide")
    q.add_argument("--cookie", required=True)
    q.add_argument("--raw")
    q.add_argument("id")
    q.add_argument("decision", nargs="?", default="allow")
    q = sub.add_parser("flow")
    authz_args(q)
    q.add_argument("--cookie", required=True)
    q.add_argument("--decision", default="allow", choices=["allow", "deny", "none"])
    q.add_argument("--no-exchange", action="store_true")
    q.add_argument("--token-param", action="append")
    q.add_argument("--token-omit", action="append")
    q.add_argument("--token-header", action="append")
    q = sub.add_parser("token")
    q.add_argument("--form", action="append")
    q.add_argument("--header", action="append")
    q = sub.add_parser("refresh")
    q.add_argument("--client-id", required=True)
    q.add_argument("--refresh-token", required=True)
    q.add_argument("--param", action="append")
    q.add_argument("--omit", action="append")
    q.add_argument("--header", action="append")
    q = sub.add_parser("grants")
    q.add_argument("--cookie", required=True)
    q = sub.add_parser("revoke")
    q.add_argument("--cookie", required=True)
    q.add_argument("--if-match", default="*")
    q.add_argument("id")
    q = sub.add_parser("mcp")
    q.add_argument("--token", default="")
    q.add_argument("--scheme", default="Bearer")
    q.add_argument("--no-auth", action="store_true")
    q.add_argument("--header", action="append")
    q.add_argument("method")
    q.add_argument("params", nargs="?", default="{}")
    q = sub.add_parser("tool")
    q.add_argument("--token", required=True)
    q.add_argument("name")
    q.add_argument("arguments")
    q = sub.add_parser("claims")
    q.add_argument("token")
    q = sub.add_parser("browser")
    q.add_argument("--cookie", required=True)
    q.add_argument("--decision", default="allow", choices=["allow", "deny"])
    q.add_argument("url")
    q = sub.add_parser("bench-run")
    q.add_argument("--token", required=True)
    q.add_argument("--handle", required=True)
    q.add_argument("--count", type=int, default=50)
    q = sub.add_parser("bench-refresh")
    q.add_argument("--client-id", required=True)
    q.add_argument("--refresh-token", required=True)
    q.add_argument("--count", type=int, default=30)
    q.set_defaults(param=None, omit=None, header=None)
    sub.add_parser("serve")
    return p


def run(a):
    """One subcommand's answer."""
    srv = Server(a.base, a.ca)
    if a.cmd == "authorize":
        out = authorize(srv, a)
    elif a.cmd == "request":
        out = get_request(srv, a.cookie, a.id)
    elif a.cmd == "decide":
        out = decide(srv, a.cookie, a.id, a.decision, json.loads(a.raw) if a.raw is not None else None)
    elif a.cmd == "flow":
        out = flow(srv, a)
    elif a.cmd == "token":
        out = form_post(srv, kv(a.form), kv(a.header))
    elif a.cmd == "refresh":
        out = refresh(srv, a)
    elif a.cmd == "grants":
        r = srv.send("GET", "/api/v1/me/apps", site(a.cookie))
        out = {"status": r["status"], "body": r["body"]}
    elif a.cmd == "revoke":
        h = site(a.cookie)
        if a.if_match:
            h["If-Match"] = a.if_match
        r = srv.send("DELETE", "/api/v1/me/apps/" + urllib.parse.quote(a.id, safe=""), h)
        out = {"status": r["status"], "body": r["body"]}
    elif a.cmd == "mcp":
        out = mcp(srv, a.token, a.method, json.loads(a.params), a.scheme, kv(a.header), no_auth=a.no_auth)
    elif a.cmd == "tool":
        out = tool(srv, a.token, a.name, json.loads(a.arguments))
    elif a.cmd == "claims":
        out = claims(a.token)
    elif a.cmd == "browser":
        out = browser(srv, a)
    elif a.cmd == "bench-run":
        out = bench_run(srv, a)
    else:
        out = bench_refresh(srv, a)
    return out


def serve(parse, base, ca, run_one=None, fresh=None):
    """Runs the requests on stdin in turn (the module's docstring has their form). Each is what a
    process of its own would be: its arguments parsed by the same parser (parse, a function of the
    arguments), a Server (so a TLS context and connections) of its own, JSON-RPC ids from 1, and its
    exit status. Gate 21's mcp21.py serves its own subcommands through this: run_one (run by
    default) answers one, and fresh() resets what a new process would start without."""
    run_one = run_one or run
    me = os.path.basename(sys.argv[0])
    answers = sys.stdout
    enc, errors = answers.encoding, answers.errors
    buf = b""

    def word():
        nonlocal buf
        while b"\0" not in buf:
            chunk = os.read(0, 65536)
            if not chunk:
                return None
            buf += chunk
        w, _, buf = buf.partition(b"\0")
        return w.decode("utf-8", "surrogateescape")

    while True:
        n = word()
        if n is None:
            if buf:
                sys.exit(f"{me} serve: stdin ended inside a request")
            return
        if not n.isdigit():
            sys.exit(f"{me} serve: a request starts with its number of arguments, not {n[:40]!r}")
        words = [word() for _ in range(2 + int(n))]
        if None in words:
            sys.exit(f"{me} serve: stdin ended inside a request")
        out_path, err_path, argv = words[0], words[1], words[2:]
        _next_id[0] = 1
        if fresh is not None:
            fresh()
        rc = 0
        with open(out_path, "w", encoding=enc, errors=errors) as out, open(err_path, "w", encoding=enc, errors=errors) as err:
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                try:
                    a = parse(["--base", base, "--ca", ca, *argv])
                    if a.cmd == "serve":
                        sys.exit(f"{me} serve: `serve` isn't a request")
                    print(json.dumps(run_one(a), ensure_ascii=False))
                except SystemExit as stop:  # sys.exit(MESSAGE), and argparse's exit(2)
                    if stop.code is None or isinstance(stop.code, int):
                        rc = stop.code or 0
                    else:
                        print(stop.code, file=sys.stderr)
                        rc = 1
                except Exception:  # what would have ended a process of its own with a traceback
                    traceback.print_exc()
                    rc = 1
        answers.write(f"{rc}\n")
        answers.flush()


def main():
    p = parser()
    a = p.parse_args()
    if a.cmd == "serve":
        serve(p.parse_args, a.base, a.ca)
    else:
        print(json.dumps(run(a), ensure_ascii=False))


if __name__ == "__main__":
    main()
