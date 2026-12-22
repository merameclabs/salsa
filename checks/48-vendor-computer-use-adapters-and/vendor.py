#!/usr/bin/env python3
"""Gate 48's fake vendor: it serves a vendor transcript to a vendor's SDK, or records one from a
real vendor. Run with `python3 -I`; the standard library only.

    vendor.py serve TRANSCRIPT --port-file F --log F [--hold N:FILE]...
    vendor.py record --upstream URL --out TRANSCRIPT --port-file F [--log F]

A transcript is JSON: {"vendor", "source", "notes", "exchanges": [{"method", "path", "status",
"response", "request"?}]}.

**serve** listens on 127.0.0.1 (a free port, written to --port-file once it listens). The Nth POST,
whatever its path, gets exchange N's status and response, in which every `{{handle}}` is the newest
`sh-` + 24 hex digits that any request so far carried; after the last exchange it answers 500
`{"error": {"type": "transcript_exhausted", ...}}`. `--hold N:FILE` keeps exchange N's answer until
FILE exists (at most 300 s; then 504). Any other method is 404. It refuses what the Messages API
refuses of a turn's results, as checks/app/vendor.py does (a fake that answered whatever
it was sent let through a loop that a real model failed at a stale screen): a POST to /v1/messages
whose `messages` hold a `tool_result` with `is_error` true and anything but text in its content (a
screenshot) gets 400 `invalid_request_error`, in the API's words, and uses up no exchange. Its log
line has `"n": null` and `"refused"`, the message.

**record** forwards each request to --upstream + its path (every header but Host, Content-Length,
Connection and Accept-Encoding), answers with the upstream's status, Content-Type and body, and
after each exchange rewrites --out with the transcript so far: the response verbatim, the request
sanitized (below), `source` `recorded YYYY-MM-DD MODEL` (the first request's `model`).

**The log** (both modes): one JSON line per request, written before it is answered: {"n", "method",
"path", "headers", "body"}, `headers` lowercased names to values without authorization, x-api-key,
x-goog-api-key, api-key and cookie; `body` the parsed JSON with every base64 PNG (a string that
starts `data:image/png;base64,` or `iVBORw0KGgo`) replaced by `png:WxH:SHA256` (its first 16 hex
digits), or {"text": …} when the body isn't JSON.
"""

import argparse
import base64
import binascii
import datetime
import hashlib
import json
import os
import re
import struct
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HANDLE = re.compile(rb"sh-[0-9a-f]{24}")
SECRET_HEADERS = {"authorization", "x-api-key", "x-goog-api-key", "api-key", "cookie"}
HOP_HEADERS = {"host", "content-length", "connection", "accept-encoding"}
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"


def png_tag(text):
    """`png:WxH:SHA256` for a base64 PNG string, else None."""
    data = text[len("data:image/png;base64,"):] if text.startswith("data:image/png;base64,") else text
    if not data.startswith("iVBORw0KGgo"):
        return None
    try:
        raw = base64.b64decode(data, validate=True)
    except (binascii.Error, ValueError):
        return None
    if raw[:8] != PNG_MAGIC or len(raw) < 24:
        return None
    width, height = struct.unpack(">II", raw[16:24])
    return f"png:{width}x{height}:{hashlib.sha256(raw).hexdigest()[:16]}"


def sanitize(value):
    if isinstance(value, dict):
        return {k: sanitize(v) for k, v in value.items()}
    if isinstance(value, list):
        return [sanitize(v) for v in value]
    if isinstance(value, str):
        return png_tag(value) or value
    return value


def parse_body(raw):
    try:
        return sanitize(json.loads(raw.decode("utf-8"))) if raw else None
    except (UnicodeDecodeError, json.JSONDecodeError):
        return {"text": raw.decode("utf-8", errors="replace")[:2000]}


def write_atomic(path, text):
    tmp = f"{path}.tmp{os.getpid()}"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)


def refusal(path, raw):
    """What the Messages API says of a request whose `messages` hold a `tool_result` with
    `is_error` true and anything but text in its content (a 400, probed on the API 2026-12-02),
    or None."""
    if not path.split("?")[0].endswith("/v1/messages"):
        return None
    try:
        body = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None
    messages = body.get("messages") if isinstance(body, dict) else None
    for i, message in enumerate(messages if isinstance(messages, list) else []):
        content = message.get("content") if isinstance(message, dict) else None
        for j, block in enumerate(content if isinstance(content, list) else []):
            if not isinstance(block, dict) or block.get("type") != "tool_result" or block.get("is_error") is not True:
                continue
            inner = block.get("content")
            if isinstance(inner, list) and any(not isinstance(b, dict) or b.get("type") != "text" for b in inner):
                return f"messages.{i}.content.{j}.tool_result: all content must be type `text` if `is_error` is true"
    return None


class State:
    def __init__(self, args):
        self.args = args
        self.lock = threading.Lock()
        self.n = 0
        self.handle = None
        self.log = open(args.log, "a", encoding="utf-8") if args.log else None
        self.exchanges = []
        self.holds = {}
        self.transcript = None
        if args.mode == "serve":
            with open(args.transcript, encoding="utf-8") as f:
                self.transcript = json.load(f)
            self.exchanges = self.transcript["exchanges"]
            for hold in args.hold or []:
                n, _, path = hold.partition(":")
                self.holds[int(n)] = path

    def take(self, method, path, headers, raw, refused=None):
        """The request's exchange number (None for one `refused`, which uses up none) and the
        newest handle."""
        with self.lock:
            n = None if refused else self.n
            if refused is None:
                self.n += 1
            found = HANDLE.findall(raw)
            if found:
                self.handle = found[-1].decode()
            if self.log:
                shown = {k.lower(): v for k, v in headers.items() if k.lower() not in SECRET_HEADERS}
                line = {"n": n, "method": method, "path": path, "headers": shown, "body": parse_body(raw)}
                if refused:
                    line["refused"] = refused
                self.log.write(json.dumps(line) + "\n")
                self.log.flush()
            return n, self.handle


def make_handler(state):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, format, *args):
            pass

        def answer(self, status, body, content_type="application/json"):
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            self.answer(404, b'{"error": {"type": "not_found"}}')

        do_PUT = do_DELETE = do_PATCH = do_GET

        def do_POST(self):
            raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
            refused = refusal(self.path, raw) if state.args.mode == "serve" else None
            n, handle = state.take("POST", self.path, dict(self.headers), raw, refused)
            if refused:
                error = {"type": "invalid_request_error", "message": refused}
                self.answer(400, json.dumps({"type": "error", "error": error}).encode())
                return
            if state.args.mode == "record":
                self.forward(raw)
                return
            if n in state.holds:
                deadline = time.monotonic() + 300
                while not os.path.exists(state.holds[n]):
                    if time.monotonic() > deadline:
                        self.answer(504, b'{"error": {"type": "hold_timeout"}}')
                        return
                    time.sleep(0.05)
            if n >= len(state.exchanges):
                msg = f"the transcript has {len(state.exchanges)} exchanges; this is request {n + 1}"
                self.answer(500, json.dumps({"error": {"type": "transcript_exhausted", "message": msg}}).encode())
                return
            ex = state.exchanges[n]
            text = json.dumps(ex["response"])
            if handle:
                text = text.replace("{{handle}}", handle)
            self.answer(int(ex.get("status", 200)), text.encode())

        def forward(self, raw):
            url = state.args.upstream.rstrip("/") + self.path
            headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP_HEADERS}
            req = urllib.request.Request(url, data=raw, method="POST", headers=headers)
            try:
                with urllib.request.urlopen(req, timeout=600) as r:
                    status, body, ctype = r.status, r.read(), r.headers.get("Content-Type", "application/json")
            except urllib.error.HTTPError as e:
                status, body, ctype = e.code, e.read(), e.headers.get("Content-Type", "application/json")
            except OSError as e:
                status, ctype = 502, "application/json"
                body = json.dumps({"error": {"type": "upstream_unreachable", "message": str(e)}}).encode()
            try:
                response = json.loads(body.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                response = {"text": body.decode("utf-8", errors="replace")}
            with state.lock:
                request = parse_body(raw)
                state.exchanges.append({"method": "POST", "path": self.path, "status": status,
                                        "response": response, "request": request})
                model = next((e["request"].get("model") for e in state.exchanges
                              if isinstance(e.get("request"), dict) and e["request"].get("model")), "?")
                doc = {"vendor": state.args.vendor or vendor_of(state.args.upstream),
                       "source": f"recorded {datetime.date.today().isoformat()} {model}",
                       "notes": "", "exchanges": state.exchanges}
                write_atomic(state.args.out, json.dumps(doc, indent=1) + "\n")
            self.answer(status, body, ctype)

    return Handler


def vendor_of(url):
    for name, host in (("anthropic", "anthropic"), ("openai", "openai"), ("gemini", "googleapis")):
        if host in url:
            return name
    return "?"


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="mode", required=True)
    s = sub.add_parser("serve")
    s.add_argument("transcript")
    s.add_argument("--port-file", required=True)
    s.add_argument("--log")
    s.add_argument("--hold", action="append")
    r = sub.add_parser("record")
    r.add_argument("--upstream", required=True)
    r.add_argument("--out", required=True)
    r.add_argument("--port-file", required=True)
    r.add_argument("--log")
    r.add_argument("--vendor")
    args = p.parse_args()
    state = State(args)
    server = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(state))
    write_atomic(args.port_file, f"{server.server_address[1]}\n")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
