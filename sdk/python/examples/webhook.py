#!/usr/bin/env python3
"""Is told by Salsa when an agent's run needs a person, and when it ended (`[[webhook]]`).

    python3 sdk/python/examples/webhook.py 8465 portal-webhook

It listens on this machine's port 8465; `portal-webhook` is the config's `secret_file`.
"""

import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

from salsa_sdk import SalsaError, read_webhook

port, secret_file = sys.argv[1:]
secret = Path(secret_file).read_text()
seen = set()


class Receiver(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        try:
            message = read_webhook(body, dict(self.headers), secret)
        except SalsaError as e:
            self.send_error(401, str(e))
            return
        # The receipt first, then the work: Salsa waits 10 seconds, then sends it again.
        self.send_response(204)
        self.end_headers()
        if self.headers["webhook-id"] in seen:
            return
        seen.add(self.headers["webhook-id"])
        data = message["data"]
        what = data.get("need") or data.get("state") or "read the runs again"
        # Done, its agent says, but its last change failed: look at it before you go by it.
        what += " unfinished" if data.get("unfinished") else ""
        print(message["type"], data.get("run"), what, flush=True)

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", int(port)), Receiver).serve_forever()
