#!/usr/bin/env python3
"""Gate 17: a webhook witness for the gate's checks, on loopback over HTTPS. Run with `python3 -I`.

    witness.py serve --dir DIR --cert CERT --key KEY [--port PORT]

- Listens on 127.0.0.1:PORT (default: a free port) with the certificate CERT (PEM, its chain) and
  its key KEY, and prints one JSON line when it is ready: {"url", "port", "pid", "dir"}. The url
  is https://127.0.0.1:PORT/anchors.
- POST /anchors with a JSON object body that has an integer `seq` is an anchor: it appends the
  body, as received, and a newline to DIR/anchors.jsonl, and {"received_ms", "seq",
  "content_type"} to DIR/received.jsonl, then answers 204. A body that isn't such an object is 400.
- While DIR/down exists it is down: every request is 503, and nothing is stored.
- Anything else is 404 (another path) or 405 (another method). SIGTERM stops it.
"""

import argparse
import http.server
import json
import os
import signal
import ssl
import sys
import threading
import time

LOCK = threading.Lock()


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    dir = "."

    def log_message(self, format, *args):  # noqa: A002 (the base class names it)
        sys.stderr.write("witness: " + (format % args) + "\n")

    def answer(self, status, body=b""):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        if body:
            self.send_header("Content-Type", "text/plain")
        self.end_headers()
        if body:
            self.wfile.write(body)

    def do_GET(self):
        self.read_body()
        self.answer(503 if self.down() else 405, b"POST anchors to /anchors\n")

    def do_POST(self):
        body = self.read_body()
        if self.down():
            return self.answer(503, b"down\n")
        if self.path != "/anchors":
            return self.answer(404, b"no such path\n")
        try:
            anchor = json.loads(body)
        except ValueError:
            anchor = None
        if not (isinstance(anchor, dict) and isinstance(anchor.get("seq"), int)):
            return self.answer(400, b"the body must be a JSON object with an integer seq\n")
        line = body.rstrip(b"\r\n") + b"\n"
        # wall clock: held against the anchors' time_ms, which are on it
        got = {"received_ms": round(time.time() * 1000, 1), "seq": anchor["seq"],
               "content_type": self.headers.get("Content-Type", "")}
        with LOCK:
            with open(os.path.join(self.dir, "anchors.jsonl"), "ab") as f:
                f.write(line)
            with open(os.path.join(self.dir, "received.jsonl"), "a") as f:
                f.write(json.dumps(got) + "\n")
        self.answer(204)

    def read_body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n > 0 else b""

    def down(self):
        return os.path.exists(os.path.join(self.dir, "down"))


def main():
    ap = argparse.ArgumentParser(prog="witness.py")
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("serve")
    s.add_argument("--dir", required=True)
    s.add_argument("--cert", required=True)
    s.add_argument("--key", required=True)
    s.add_argument("--port", type=int, default=0)
    a = ap.parse_args()
    os.makedirs(a.dir, exist_ok=True)
    Handler.dir = a.dir
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(a.cert, a.key)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", a.port), Handler)
    server.daemon_threads = True
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    signal.signal(signal.SIGTERM, lambda *_: threading.Thread(target=server.shutdown).start())
    port = server.server_address[1]
    print(json.dumps({"url": f"https://127.0.0.1:{port}/anchors", "port": port, "pid": os.getpid(),
                      "dir": os.path.abspath(a.dir)}), flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
