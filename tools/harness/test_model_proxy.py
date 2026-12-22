"""Tests of tools/harness/model-proxy against a stand-in for the Messages API
(checks/harness/gate.sh's `agent-run.unit` runs every test_*.py here)."""

import http.server
import json
import os
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

PROXY = Path(__file__).resolve().parent / "model-proxy"
IMAGE = {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}}
ANSWER = {"type": "message", "role": "assistant", "stop_reason": "tool_use", "input_transformations": [],
          "content": [{"type": "thinking", "thinking": "", "signature": "s"}, {"type": "tool_use", "id": "t", "name": "look", "input": {}}],
          "usage": {"input_tokens": 10, "cache_read_input_tokens": 60, "cache_creation_input_tokens": 30, "output_tokens": 5}}
REFUSED = {"type": "error", "error": {"type": "invalid_request_error", "message": "The block is bound to a different conversation."}}


class Upstream:
    """Answers each request with the next of `answers` (a status and a body), and keeps what it got."""

    def __init__(self, answers):
        got = self.got = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_POST(self):  # noqa: N802
                body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                got.append((self.path, {k.lower(): v for k, v in self.headers.items()}, body))
                status, answer = answers[len(got) - 1]
                data = json.dumps(answer).encode()
                self.send_response(status)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}/gateway"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class ModelProxy(unittest.TestCase):
    def start(self, upstream: Upstream, *args: str) -> tuple[str, str]:
        """A proxy on `upstream`: its base URL and its log."""
        d = tempfile.mkdtemp(prefix="model-proxy-test-")
        self.addCleanup(lambda: subprocess.run(["rm", "-rf", d], check=False))
        p = subprocess.Popen([sys.executable, "-I", str(PROXY), upstream.url, "--log", f"{d}/log", "--port-file", f"{d}/port", *args],
                             stdout=subprocess.PIPE, text=True, start_new_session=True)

        assert p.stdout is not None
        out = p.stdout

        def stop():
            os.killpg(p.pid, signal.SIGTERM)
            p.wait(timeout=10)
            out.close()

        self.addCleanup(stop)
        said = json.loads(out.readline())
        deadline = time.monotonic() + 10
        while not os.path.exists(f"{d}/port") and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertEqual((said["pid"], str(said["port"]), said["log"]), (p.pid, Path(f"{d}/port").read_text(), f"{d}/log"))
        return said["base_url"], said["log"]

    def ask(self, base: str, path: str, body: dict, betas: str | None = None) -> tuple[int, dict]:
        headers = {"x-api-key": "sk-test", "anthropic-version": "2023-06-01", "content-type": "application/json"}
        if betas:
            headers["anthropic-beta"] = betas
        try:
            with urllib.request.urlopen(urllib.request.Request(base + path, json.dumps(body).encode(), headers), timeout=30) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            with e:
                return e.code, json.loads(e.read())

    def test_each_request_is_sent_on_with_the_check_forced_and_logged(self):
        upstream = Upstream([(200, ANSWER), (400, REFUSED)])
        self.addCleanup(upstream.close)
        base, log = self.start(upstream)
        first = {"model": "m", "max_tokens": 9, "system": [{"type": "text", "text": "S", "cache_control": {"type": "ephemeral"}}],
                 "messages": [{"role": "user", "content": [{"type": "text", "text": "Look"}, IMAGE]}]}
        second = {**first, "messages": [{"role": "user", "content": [{"type": "text", "text": "Look"}, {"type": "text", "text": "(gone)"}]},
                                         {"role": "assistant", "content": ANSWER["content"]},
                                         {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": [IMAGE]}]}]}
        # The answer is the upstream's, a refusal too.
        self.assertEqual(self.ask(base, "/v1/messages", first), (200, ANSWER))
        self.assertEqual(self.ask(base, "/v1/messages?beta=true", second, "some-beta-2026-01-01"), (400, REFUSED))
        # What went on: the run's request and its key, with the check's field and its beta.
        (path, headers, body), (path2, headers2, body2) = upstream.got
        self.assertEqual((path, headers["anthropic-beta"]), ("/gateway/v1/messages?beta=true", "thinking-binding-controls-2026-08-01"))
        self.assertEqual((path2, headers2["anthropic-beta"]),
                         ("/gateway/v1/messages?beta=true", "some-beta-2026-01-01,thinking-binding-controls-2026-08-01"))
        self.assertEqual((headers["x-api-key"], headers["anthropic-version"]), ("sk-test", "2023-06-01"))
        forced = {"type": "adaptive", "block_binding": {"prefix_mismatch_behavior": "error"}}
        self.assertEqual((body, body2), ({**first, "thinking": forced}, {**second, "thinking": forced}))
        # The log: the request as the run sent it, its image a digest, and what came of it.
        one, two = (json.loads(line) for line in Path(log).read_text().splitlines())
        self.assertEqual((one["n"], one["path"], one["betas"], one["status"], one["stop_reason"], one["content"], one["usage"], one["error"]),
                         (0, "/v1/messages", None, 200, "tool_use", ["thinking", "tool_use"], ANSWER["usage"], None))
        self.assertNotIn("thinking", one["body"])
        self.assertRegex(one["body"]["messages"][0]["content"][1]["source"]["data"], r"^png:[0-9a-f]{12}$")
        self.assertEqual((two["n"], two["status"], two["error"]), (1, 400, REFUSED["error"]["message"]))
        # --read: a line a request; the second doesn't begin with the first, whose image left.
        p = subprocess.run([sys.executable, "-I", str(PROXY), "--read", log], capture_output=True, text=True, timeout=30)
        self.assertEqual(p.stdout.splitlines(), [
            "0: 200 messages=1 images=1 thinking=0 begins=- input=100 cached=60 (60%) written=30 out=5 stop=tool_use",
            "1: 400 messages=3 images=1 thinking=1 begins=differs at message 0 of 1 input=0 cached=0 (-) written=0 out=0 stop=None "
            "error=The block is bound to a different conversation."])

    def test_another_mode_and_none(self):
        upstream = Upstream([(200, ANSWER), (200, ANSWER)])
        self.addCleanup(upstream.close)
        body = {"model": "m", "max_tokens": 9, "thinking": {"type": "adaptive", "display": "summarized"},
                "messages": [{"role": "user", "content": "Hi"}]}
        base, _ = self.start(upstream, "--force", "drop_block")
        self.ask(base, "/v1/messages", body)
        self.assertEqual(upstream.got[0][2]["thinking"],
                         {"type": "adaptive", "display": "summarized", "block_binding": {"prefix_mismatch_behavior": "drop_block"}})
        # off: as it came, to the path it came to, with no beta.
        base, log = self.start(upstream, "--force", "off")
        self.ask(base, "/v1/messages", body)
        path, headers, sent = upstream.got[1]
        self.assertEqual((path, headers.get("anthropic-beta"), sent), ("/gateway/v1/messages", None, body))
        # A log whose second request begins with its first says so.
        with open(log, "a", encoding="utf-8") as f:
            f.write(json.dumps({"n": 1, "status": 200, "body": {"messages": body["messages"] + [{"role": "assistant", "content": "Yes"}]}}) + "\n")
        p = subprocess.run([sys.executable, "-I", str(PROXY), "--read", log], capture_output=True, text=True, timeout=30)
        self.assertIn(" begins== ", p.stdout.splitlines()[1])


if __name__ == "__main__":
    unittest.main()
