#!/usr/bin/env python3
"""A fake LLM provider for agent runs' checks (Agents in the app). Run with `python3 -I`; the standard
library only.

    vendor.py TRANSCRIPT --port-file F --log F --key-sha256 HEX [--hold N:FILE]... [--redo-dropped]
              [--by-turn] [--tls-cert PEM --tls-key PEM] [--seen N... --look M] [--pace S]

TRANSCRIPT is gate 48's format: {"exchanges": [{"status", "response"}]}. The Nth POST, whatever
its path, gets exchange N's status and response; after the last, 500 `transcript_exhausted`. An
exchange with `"raw"` instead of `"response"` answers that text as it is, as `"content_type"`
(`text/html` by default): a gateway's page, where a Messages answer was expected. An exchange's
`"headers"` ({name: value}) are its answer's too: a 429's `retry-after`.
`--hold N:FILE` keeps exchange N's answer until FILE exists (at most 300 s). With `--redo-dropped`
(a vendor of one run's, as tools/harness/agent-run starts), a held answer whose client goes away
before it is sent (the server stopped while the model thinks) isn't used up: the next request gets
exchange N again (held again, while FILE is missing), the log has N twice, and stderr says so.
With `--seen N` (held too, by `--hold N:FILE`), exchange N waits also for the model's screen: FILE
holds a colour, `#rrggbb` (tools/harness/yardstick-systems' ready mark), and N is answered only once
the newest screenshot the request carries shows it in its leftmost 32 columns (40 pixels of it, each
channel within 16). Until then a request gets exchange M of `--look M` (a screenshot call: the model
looks again), its ids suffixed `_lookK`, and N waits for the next: a page's word that it is ready
can come before the picture of it does. Such a request is logged once
it is answered, with `"n": null` and `"look": N` for a look. A screenshot this can't read (not an
8-bit PNG, RGB or RGBA, not interlaced) shows it, and stderr says so.
With `--by-turn` (a model several runs share), a request gets
exchange N where N is how many answers of the model's (`"role": "assistant"` messages, Anthropic's
Messages) its own conversation already holds: each run starts the transcript from its beginning,
whatever other runs did or do beside it (one stopped part-way, one sent a message, two at once).
A request with no `messages` list gets 400 `no_conversation`.
With `--pace S` every answer waits S seconds before it is sent (after its hold, if it has one): a
model that thinks, so that a run's turns come S seconds apart (scale-lab's runs, each looking at its
desktop every S seconds).
It refuses what the Messages API refuses of a turn's results (a fake that answers whatever it is
sent passes what fails a real model's run): a request whose `messages` hold a `tool_result` with
`is_error` true and anything but text in its content (a screenshot) gets 400
`invalid_request_error`, in the API's words, and uses up no exchange. Its log line has `"n": null`
and `"refused"`, the message.
An admin's test of the provider (`admin_provider_test`, which the app sends as one is set up: "Reply
with OK.") is no turn of the transcript: it gets a short answer, or 401 for a wrong key, uses up
no exchange and isn't logged.
With `--tls-cert` and `--tls-key` it speaks HTTPS: a gateway behind a private CA (checks/app/private-ca.sh
makes one, and a certificate for 127.0.0.1 it signed). A client that refuses its certificate is no
request, and isn't logged.

The log has one JSON line per request, written before it is answered: {"n", "path", "key_ok",
"auth", "version", "betas", "revision", "body"}, where `key_ok` says whether its key's SHA-256 is
--key-sha256 (the key itself is never written): its x-api-key (Anthropic's), else its
`Authorization: Bearer` (OpenAI's), else its x-goog-api-key (Gemini's), which `auth` names
(`x-api-key`, `bearer`, `x-goog-api-key` or null); `revision` is its Api-Revision (Gemini's); and
`body` the parsed JSON with every base64 PNG replaced by `png:WxH` (a `data:image/png;base64,`
URL's too). A request the client gave up on is logged too.
"""

import argparse
import base64
import binascii
import hashlib
import json
import os
import select
import socket
import struct
import sys
import threading
import time
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def png_tag(text):
    if text.startswith("data:image/png;base64,"):  # OpenAI's images are data URLs
        text = text[len("data:image/png;base64,"):]
    if not text.startswith("iVBORw0KGgo"):
        return None
    try:
        raw = base64.b64decode(text, validate=True)
    except (binascii.Error, ValueError):
        return None
    if len(raw) < 24:
        return None
    width, height = struct.unpack(">II", raw[16:24])
    return f"png:{width}x{height}"


def sanitize(value):
    if isinstance(value, dict):
        return {k: sanitize(v) for k, v in value.items()}
    if isinstance(value, list):
        return [sanitize(v) for v in value]
    if isinstance(value, str):
        return png_tag(value) or value
    return value


def newest_image(body):
    """The newest image the request's conversation holds: (its media type, its base64), or None."""
    found = None

    def walk(value):
        nonlocal found
        if isinstance(value, dict):
            source = value.get("source")
            if value.get("type") == "image" and isinstance(source, dict) and isinstance(source.get("data"), str):
                found = (source.get("media_type"), source["data"])
            for v in value.values():
                walk(v)
        elif isinstance(value, list):
            for v in value:
                walk(v)

    walk(body)
    return found


STRIP = 32


def left_strip(png):
    """The (r, g, b) of each pixel in the leftmost STRIP columns of an 8-bit RGB or RGBA PNG that
    isn't interlaced, row by row, or None for any other. A filter needs only the bytes left of and
    above a byte, so the rest of each row is never undone."""
    if png[:8] != b"\x89PNG\r\n\x1a\n":
        return None
    pos, idat, width, bpp, height = 8, [], None, 0, 0
    while pos + 8 <= len(png):
        size, kind = struct.unpack(">I4s", png[pos:pos + 8])
        chunk = png[pos + 8:pos + 8 + size]
        if kind == b"IHDR":
            width, height, depth, colour, _, _, interlace = struct.unpack(">IIBBBBB", chunk)
            if depth != 8 or colour not in (2, 6) or interlace:
                return None
            bpp = 3 if colour == 2 else 4
        elif kind == b"IDAT":
            idat.append(chunk)
        elif kind == b"IEND":
            break
        pos += 12 + size
    if width is None:
        return None
    try:
        raw = zlib.decompress(b"".join(idat))
    except zlib.error:
        return None
    stride, k = width * bpp + 1, min(width, STRIP) * bpp
    prev, pixels = bytearray(k), []
    for y in range(height):
        kind, line = raw[y * stride], bytearray(raw[y * stride + 1:y * stride + 1 + k])
        for x in range(k):
            a = line[x - bpp] if x >= bpp else 0
            b = prev[x]
            c = prev[x - bpp] if x >= bpp else 0
            if kind == 1:
                line[x] = (line[x] + a) & 255
            elif kind == 2:
                line[x] = (line[x] + b) & 255
            elif kind == 3:
                line[x] = (line[x] + ((a + b) >> 1)) & 255
            elif kind == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[x] = (line[x] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        pixels.extend(tuple(line[x:x + 3]) for x in range(0, k, bpp))
        prev = line
    return pixels


def shows(body, mark):
    """Whether the newest screenshot of the request `body` shows the colour `mark` (`#rrggbb`) in
    its leftmost columns: True too for one this can't read, which stderr names."""
    image = newest_image(body)
    if image is None:
        return False
    want = tuple(int(mark[i:i + 2], 16) for i in (1, 3, 5))
    try:
        pixels = left_strip(base64.b64decode(image[1])) if image[0] == "image/png" else None
    except (binascii.Error, ValueError):
        pixels = None
    if pixels is None:
        print(f"vendor: a screenshot ({image[0]}) this can't read: taken as showing {mark}", file=sys.stderr, flush=True)
        return True
    return sum(1 for p in pixels if all(abs(p[i] - want[i]) <= 16 for i in range(3))) >= 40


def suffixed(value, suffix):
    """`value` with each string `id` in it suffixed."""
    if isinstance(value, dict):
        return {k: (v + suffix if k == "id" and isinstance(v, str) else suffixed(v, suffix)) for k, v in value.items()}
    if isinstance(value, list):
        return [suffixed(v, suffix) for v in value]
    return value


def answers_in(body):
    """How many of the model's answers the request's conversation holds (--by-turn's exchange), or
    None when it has no `messages` list."""
    messages = body.get("messages") if isinstance(body, dict) else None
    if not isinstance(messages, list):
        return None
    return sum(1 for m in messages if isinstance(m, dict) and m.get("role") == "assistant")


def refusal(body):
    """Why the Messages API refuses the request `body`, in its words, or None: an errored
    `tool_result` holds text alone."""
    messages = body.get("messages") if isinstance(body, dict) else None
    if not isinstance(messages, list):
        return None
    for i, message in enumerate(messages):
        content = message.get("content") if isinstance(message, dict) else None
        if not isinstance(content, list):
            continue
        for j, block in enumerate(content):
            if not isinstance(block, dict) or block.get("type") != "tool_result" or block.get("is_error") is not True:
                continue
            inner = block.get("content")
            if isinstance(inner, list) and any(not isinstance(b, dict) or b.get("type") != "text" for b in inner):
                return f"messages.{i}.content.{j}.tool_result: all content must be type `text` if `is_error` is true"
    return None


def main():
    p = argparse.ArgumentParser()
    p.add_argument("transcript")
    p.add_argument("--port-file", required=True)
    p.add_argument("--log", required=True)
    p.add_argument("--key-sha256", required=True)
    p.add_argument("--hold", action="append", default=[])
    p.add_argument("--redo-dropped", action="store_true")
    p.add_argument("--by-turn", action="store_true")
    p.add_argument("--tls-cert")
    p.add_argument("--tls-key")
    p.add_argument("--seen", type=int, action="append", default=[])
    p.add_argument("--look", type=int)
    p.add_argument("--pace", type=float, default=0.0)
    a = p.parse_args()
    if a.pace < 0:
        p.error("--pace is seconds, 0 or more")
    if (a.tls_cert is None) != (a.tls_key is None):
        p.error("--tls-cert and --tls-key go together")
    if a.tls_cert is not None and a.redo_dropped:
        p.error("--redo-dropped peeks at a plain connection: not with --tls-cert")
    if a.by_turn and a.redo_dropped:
        p.error("--redo-dropped counts requests, --by-turn the conversation's answers: one or the other")
    with open(a.transcript, encoding="utf-8") as f:
        exchanges = json.load(f)["exchanges"]
    holds = {}
    for h in a.hold:
        n, _, path = h.partition(":")
        holds[int(n)] = path
    if a.seen and (a.look is None or not 0 <= a.look < len(exchanges)):
        p.error("--seen needs --look M, an exchange of the transcript's")
    if a.seen and a.by_turn:
        p.error("--seen answers some requests with a look, which --by-turn would count: one or the other")
    if any(n not in holds for n in a.seen):
        p.error("--seen N needs --hold N:FILE, whose FILE holds the colour")
    lock = threading.Lock()
    state = {"n": 0, "redo": [], "looks": 0}  # redo: answers the next requests get (--redo-dropped, --seen)
    log = open(a.log, "a", encoding="utf-8")

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, format, *args):  # noqa: A002 (the base class names it)
            pass

        def do_POST(self):
            length = int(self.headers.get("Content-Length") or 0)
            raw = self.rfile.read(length)
            try:
                parsed = json.loads(raw)
            except ValueError:
                parsed = None
            if b'"Reply with OK."' in raw and len(raw) < 2000:
                self.tested()
                return
            refused = refusal(parsed)
            if refused is not None:
                n = None
            elif a.by_turn:
                n = answers_in(parsed)
            else:
                with lock:
                    if state["redo"]:
                        n = state["redo"].pop(0)
                    else:
                        n = state["n"]
                        state["n"] += 1
            key = self.headers.get("x-api-key") or ""
            auth = "x-api-key" if key else None
            bearer = self.headers.get("Authorization") or ""
            if not key and bearer.startswith("Bearer "):  # OpenAI's
                key, auth = bearer[len("Bearer "):], "bearer"
            if not key and self.headers.get("x-goog-api-key"):  # Gemini's
                key, auth = self.headers.get("x-goog-api-key"), "x-goog-api-key"
            if parsed is not None:
                body = sanitize(parsed)
            else:
                body = {"text": raw[:2000].decode("utf-8", "replace")}
            line = {
                "n": n,
                "path": self.path,
                "key_ok": hashlib.sha256(key.encode()).hexdigest() == a.key_sha256,
                "auth": auth,
                "version": self.headers.get("anthropic-version"),
                "betas": self.headers.get("anthropic-beta"),
                "revision": self.headers.get("api-revision"),
                "body": body,
            }
            if refused is not None:
                line["refused"] = refused
            seen, k = n in a.seen, 0
            if not seen:
                with lock:
                    log.write(json.dumps(line) + "\n")
                    log.flush()
            if n in holds:
                deadline = time.monotonic() + 300
                while not os.path.exists(holds[n]) and time.monotonic() < deadline:
                    if a.redo_dropped and self.client_gone():
                        with lock:
                            state["redo"].append(n)
                            state["redo"].sort()
                        print(f"vendor: answer {n}'s client went away while it was held: the next request gets it",
                              file=sys.stderr, flush=True)
                        self.close_connection = True
                        return
                    time.sleep(0.02)
            if a.pace:
                time.sleep(a.pace)
            if seen:
                try:
                    with open(holds[n], encoding="utf-8") as f:
                        mark = f.read().strip()
                except OSError:
                    mark = ""
                if len(mark) == 7 and mark.startswith("#") and not shows(parsed, mark):
                    with lock:
                        state["redo"].append(n)
                        state["redo"].sort()
                        state["looks"] += 1
                        k = state["looks"]
                    line["n"], line["look"] = None, n
                    n = a.look
                with lock:
                    log.write(json.dumps(line) + "\n")
                    log.flush()
            content_type = "application/json"
            known = n is not None and n < len(exchanges)
            headers = exchanges[n].get("headers", {}) if known else {}
            if known and "raw" in exchanges[n]:
                status = exchanges[n]["status"]
                content_type = exchanges[n].get("content_type", "text/html")
                data = exchanges[n]["raw"].encode()
            else:
                if refused is not None:
                    status = 400
                    response = {"type": "error", "error": {"type": "invalid_request_error", "message": refused}}
                elif n is None:
                    status = 400
                    response = {"type": "error", "error": {"type": "no_conversation",
                                                           "message": "--by-turn needs the request's messages"}}
                elif n < len(exchanges):
                    status, response = exchanges[n]["status"], exchanges[n]["response"]
                    if line.get("look") is not None:
                        response = suffixed(response, f"_look{k}")
                else:
                    status = 500
                    response = {"type": "error", "error": {"type": "transcript_exhausted", "message": "no more exchanges"}}
                data = json.dumps(response).encode()
            try:
                self.send_response(status)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(data)))
                for name, value in headers.items():
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass

        def tested(self):
            """An admin's test of the provider: a short answer in the API of its key's header."""
            bearer = (self.headers.get("Authorization") or "").removeprefix("Bearer ")
            google = self.headers.get("x-goog-api-key") or ""
            key = self.headers.get("x-api-key") or bearer or google
            said = [{"type": "output_text" if bearer else "text", "text": "OK"}]
            if bearer:
                answer = {"status": "completed", "output": [{"type": "message", "content": said}]}
            elif google:
                answer = {"status": "completed", "steps": [{"type": "model_output", "content": said}]}
            else:
                answer = {"type": "message", "role": "assistant", "stop_reason": "end_turn", "content": said}
            status = 200
            if hashlib.sha256(key.encode()).hexdigest() != a.key_sha256:
                status = 401
                answer = {"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}}
            data = json.dumps(answer).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def client_gone(self):
            """Whether the client closed its end: it sends nothing while it waits for the answer, so
            the connection reads only as its end."""
            try:
                if not select.select([self.connection], [], [], 0)[0]:
                    return False
                return self.connection.recv(1, socket.MSG_PEEK) == b""
            except OSError:
                return True

        def do_GET(self):
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    if a.tls_cert is not None:
        import ssl

        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(a.tls_cert, a.tls_key)
        # The handshake is each connection's thread's, so that one a client refuses (an unknown
        # issuer) holds up no other.
        server.socket = context.wrap_socket(server.socket, server_side=True, do_handshake_on_connect=False)
        handle = Handler.handle

        def handshaken(self):
            try:
                self.connection.do_handshake()
            except (ssl.SSLError, OSError):
                self.close_connection = True
                return
            try:
                handle(self)
            except (ssl.SSLError, OSError):  # the client went away between requests
                pass

        Handler.handle = handshaken
    tmp = a.port_file + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(str(server.server_address[1]))
    os.replace(tmp, a.port_file)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
