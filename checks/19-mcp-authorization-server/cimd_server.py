#!/usr/bin/env python3
"""A test CIMD host for gate 19's checks: an HTTPS server that serves client metadata documents,
and misbehaves on request. Run with `python3 -I`.

    cimd_server.py --addr ADDR --port PORT --cert FILE --key FILE --dir DIR --log FILE

- GET /NAME answers DIR/NAME's bytes, with `Content-Type: application/json`, or 404.
- DIR/NAME.meta, when it exists, is JSON that changes the answer: {"status": N, "headers":
  {NAME: VALUE}, "delay_s": SECONDS}. A delay stalls before the status line.
- Every request's method and path is appended to the log, one line each, as it arrives.
- It prints "ready" once it listens, and runs until SIGTERM.
"""

import argparse
import http.server
import json
import signal
import ssl
import sys
import time
from pathlib import Path

a = argparse.ArgumentParser()
a.add_argument("--addr", required=True)
a.add_argument("--port", type=int, required=True)
a.add_argument("--cert", required=True)
a.add_argument("--key", required=True)
a.add_argument("--dir", required=True)
a.add_argument("--log", required=True)
args = a.parse_args()
ROOT = Path(args.dir)
LOG = open(args.log, "a", buffering=1)


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_GET(self):
        LOG.write(f"{self.command} {self.path}\n")
        name = self.path.lstrip("/").split("?")[0]
        f = ROOT / name
        if "/" in name or name.startswith(".") or not f.is_file():
            body, status, headers, delay = b'{"error":"not_found"}', 404, {}, 0
        else:
            body, status, headers, delay = f.read_bytes(), 200, {}, 0
            meta = ROOT / (name + ".meta")
            if meta.is_file():
                m = json.loads(meta.read_text())
                status = m.get("status", 200)
                headers = m.get("headers", {})
                delay = m.get("delay_s", 0)
        if delay:
            time.sleep(delay)
        self.send_response(status)
        if not any(k.lower() == "content-type" for k in headers):
            self.send_header("Content-Type", "application/json")
        for k, v in headers.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)
        self.close_connection = True


class Server(http.server.ThreadingHTTPServer):
    address_family = 10 if ":" in args.addr else 2  # AF_INET6 or AF_INET
    daemon_threads = True


srv = Server((args.addr, args.port), Handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(args.cert, args.key)
srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
print("ready", flush=True)
srv.serve_forever()
