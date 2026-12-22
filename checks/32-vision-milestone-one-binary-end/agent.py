#!/usr/bin/env python3
"""Gate 32's scripted agent for people: the demo's MCP agent, signed in the way Claude Code signs
in, for checks done by hand. Run with `python3 -I`. It reads DIR/demo.json,
which `tools/demo-env.sh` (`just demo`) writes, and acts as the registered app it names
(`demo-agent`, "Demo agent") for the user who allows it in their browser.

    agent.py --demo DIR login [--timeout-s N]
        Prints the authorization URL (on stderr) for a person to open in the browser where they are
        signed in to Salsa; waits up to N s (default 300) for the consent's redirect to its own
        loopback callback; exchanges the code (PKCE) at /oauth/token; keeps the tokens in
        DIR/agent-token.json (mode 0600). Prints {"ok": true, "client_id", "expires_in", "sub"}.

    agent.py --demo DIR call TOOL ARGS [--save PREFIX]
        One MCP tools/call at URL/mcp with the kept token (refreshed first when it has under 60 s
        left), declaring no elicitation, so a held call answers approval_required. Prints
        {status, ms, result_type, is_error, sc, line, images: [{mime, bytes, sha256, file}], error}
        as gate 30's desk.py does; --save writes each image to PREFIX-N.png.

It loads gate 30's desk.py (and through it gate 21's mcp21.py and gate 19's oauth.py) by path.
"""

import argparse
import base64
import hashlib
import http.server
import importlib.util
import json
import os
import pathlib
import secrets
import sys
import threading
import time
import types
import urllib.parse
from typing import NoReturn

HERE = pathlib.Path(__file__).resolve().parent
CLIENT_INFO = "salsa-demo-agent"


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


desk = _load("desk30", HERE.parent / "30-agent-desktops-observe-and-act" / "desk.py")
m21 = desk.m21
oauth = m21.oauth


def die(message) -> NoReturn:
    print(f"FAIL: {message}", file=sys.stderr)
    sys.exit(1)


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


class Demo:
    def __init__(self, dir_):
        self.dir = pathlib.Path(dir_)
        f = self.dir / "demo.json"
        try:
            self.j = json.loads(f.read_text())
        except (OSError, ValueError) as e:
            die(f"can't read {f}: {e}: start `just demo` first")
        self.url = self.j["url"].rstrip("/")
        self.ca = self.j["ca"]
        self.client_id = self.j["agent"]["client_id"]
        self.token_file = self.dir / "agent-token.json"

    def server(self):
        return oauth.Server(self.url, self.ca)

    def keep(self, body):
        if not isinstance(body, dict) or not body.get("access_token"):
            die(f"/oauth/token gave no access token: {json.dumps(body)[:400]}")
        kept = {
            "url": self.url,
            "client_id": self.client_id,
            "access_token": body["access_token"],
            "refresh_token": body.get("refresh_token"),
            # wall clock: as the server's, which ends the token; the file outlives this process
            "expires_at": time.time() + int(body.get("expires_in") or 600),
        }
        fd = os.open(self.token_file, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as out:
            json.dump(kept, out)
        return kept

    def token(self):
        try:
            kept = json.loads(self.token_file.read_text())
        except (OSError, ValueError):
            die(f"no token in {self.token_file}: run `agent.py --demo {self.dir} login` first")
        if kept.get("url") != self.url:
            die(f"{self.token_file} is for {kept.get('url')}, not {self.url}: run login again")
        if kept["expires_at"] - time.time() < 60:  # wall clock: expires_at is on it
            if not kept.get("refresh_token"):
                die("the access token expired and there is no refresh token: run login again")
            pairs = [("grant_type", "refresh_token"), ("refresh_token", kept["refresh_token"]),
                     ("client_id", self.client_id), ("resource", self.url + "/mcp")]
            r = oauth.form_post(self.server(), pairs)
            if r["status"] != 200:
                die(f"the refresh grant answered {r['status']}: {json.dumps(r['body'])[:400]}: run login again")
            kept = self.keep(r["body"])
        return kept["access_token"]


def login(demo, timeout_s):
    got = {}
    done = threading.Event()

    class Callback(http.server.BaseHTTPRequestHandler):
        def do_GET(self):  # noqa: N802 (http.server's name)
            u = urllib.parse.urlsplit(self.path)
            if u.path == "/callback" and not done.is_set():
                got.update({k: v[0] for k, v in urllib.parse.parse_qs(u.query).items()})
                done.set()
            body = b"<!doctype html><title>agent</title><p>Back in the demo agent: you can close this tab.</p>"
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, format, *args):  # noqa: A002 (http.server's name)
            del format, args

    httpd = http.server.HTTPServer(("127.0.0.1", 0), Callback)
    port = httpd.server_address[1]
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    verifier = b64url(secrets.token_bytes(32))
    challenge = b64url(hashlib.sha256(verifier.encode()).digest())
    state = b64url(secrets.token_bytes(16))
    redirect = f"http://127.0.0.1:{port}/callback"
    query = urllib.parse.urlencode([
        ("response_type", "code"), ("client_id", demo.client_id), ("redirect_uri", redirect),
        ("code_challenge", challenge), ("code_challenge_method", "S256"), ("state", state),
        ("scope", "mcp offline_access"), ("resource", demo.url + "/mcp"),
    ])
    print("Open this URL in the browser where you are signed in to Salsa, and click Allow:", file=sys.stderr)
    print(f"{demo.url}/oauth/authorize?{query}", file=sys.stderr, flush=True)
    if not done.wait(timeout_s):
        httpd.shutdown()
        die(f"no answer from the browser within {timeout_s} s")
    httpd.shutdown()
    if got.get("state") != state:
        die(f"the callback's state isn't this sign-in's: {got}")
    if "code" not in got:
        die(f"the callback has no code: {got}")
    pairs = [("grant_type", "authorization_code"), ("code", got["code"]), ("redirect_uri", redirect),
             ("code_verifier", verifier), ("client_id", demo.client_id), ("resource", demo.url + "/mcp")]
    r = oauth.form_post(demo.server(), pairs)
    if r["status"] != 200:
        die(f"/oauth/token answered {r['status']}: {json.dumps(r['body'])[:400]}")
    kept = demo.keep(r["body"])
    sub = None
    try:
        sub = oauth.claims(kept["access_token"]).get("sub")
    except (SystemExit, ValueError, KeyError):
        pass
    print(json.dumps({"ok": True, "client_id": demo.client_id,
                      "expires_in": int(kept["expires_at"] - time.time()), "sub": sub}))  # wall clock: expires_at is on it


def call(demo, tool, arguments, save):
    try:
        args = json.loads(arguments)
    except ValueError as e:
        die(f"ARGS isn't JSON: {e}")
    if not isinstance(args, dict):
        die("ARGS must be a JSON object")
    caller = m21.Caller(demo.server(), types.SimpleNamespace(
        token=demo.token(), scheme="Bearer", agent_file=None, header=None, elicit="none", client=CLIENT_INFO))
    r = caller.call(tool, args)
    print(json.dumps(desk.Result(r).summary(save), ensure_ascii=False))
    if r["result_type"] is None:
        sys.exit(1)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--demo", required=True, help="the demo's directory, which holds demo.json")
    sub = p.add_subparsers(dest="cmd", required=True)
    q = sub.add_parser("login")
    q.add_argument("--timeout-s", type=int, default=300)
    q = sub.add_parser("call")
    q.add_argument("tool")
    q.add_argument("arguments")
    q.add_argument("--save")
    o = p.parse_args()
    demo = Demo(o.demo)
    if o.cmd == "login":
        login(demo, o.timeout_s)
    else:
        call(demo, o.tool, o.arguments, o.save)


if __name__ == "__main__":
    main()
