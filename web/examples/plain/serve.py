#!/usr/bin/env python3
"""The plain example's backend (the embed kit): a static page on another
origin than Salsa's, and the routes through which it reaches Salsa. The page never calls Salsa's
API itself: this backend does, as its service principal, and offers the page only what it allows.

    python3 -I web/examples/plain/serve.py --agent-file FILE [--port 8453] --target NAME \
        [--target NAME ...] [--user demo@plain.example] [--page DIR] [--take-over]

- It binds 127.0.0.1 and serves `http://localhost:PORT/` (a secure context, so WebCrypto and
  WebTransport work without a certificate).
- `GET /` is index.html, with a strict CSP (the import map, if any, allowed by its hash) and
  Trusted Types; `/host.js` and `/host.css`; `/vendor/client/FILE` and `/vendor/elements/FILE` the
  two packages' `dist/` files. `GET /elements` is elements.html, the same four things drawn with
  Salsa's elements (`<salsa-targets>`, `<salsa-recordings>`, `<salsa-confirmations>`,
  `<salsa-agent>`), with its script `/elements.js`, on the same routes.
- `--page DIR` serves another page on the same routes: DIR/index.html at `/`, and DIR/assets/FILE
  at `/assets/FILE` (a bundler's output: the React example's `dist/`), in place of this
  directory's page.
- `POST /tickets` takes the page's `TicketRequest` and asks Salsa's `POST /api/v1/embed/tickets`
  as the agent file's principal (the Python SDK), for `--user`, and answers Salsa's status and body.
  It answers 403 `forbidden` for a target `--target` doesn't allow (a NAME ending in `*` matches
  by prefix). A join is a view of a run's desktop (`{view}`): only the session of one of the
  principal's runs on a target `--target` allows, else 404.
- `GET /api/targets?q=TEXT`: the targets the principal may use that `--target` allows, whose names
  have TEXT in them (`target_list`).
- `GET /api/recordings`: the principal's newest recordings of those targets (`recording_list`).
  `POST /api/playback` `{recording}` asks Salsa for a playback grant for one of them
  (`embed_playback`), with which the page's `<salsa-player>` reads the recording from Salsa itself:
  none of its bytes come through here. `GET /api/recordings/ID/records?from_ms=N` and
  `/api/recordings/ID/cast` are its bytes through this backend instead (`recording_records`,
  `recording_cast`), for a player whose source reads them here (the elements page's, the React
  example's).
- `POST /api/files` `{session}` asks Salsa for a file grant for the page's terminal session
  (`embed_files`, for `--user`), with which the page's `<salsa-terminal>` uploads and downloads that
  session's files with Salsa itself (`fileGrantSource`): none of their bytes come through here.
- `GET /api/may`: what the page's user may do beyond watching, `{take_over}`: true with
  `--take-over`. A run's view then has `control`, and `POST /api/sessions/HANDLE/lease` `{op,
  viewer}` pauses the agent on the session, takes the session over for the page's view `viewer`, or
  hands it back (`agent_session_lease`): only a session a view ticket would be minted for. Without
  it, the page only watches: its views have no `control`, and that route is 403.
- `GET /api/providers`: the LLM providers the principal may run tasks on (`provider_list`).
- `POST /api/runs` `{task, target, provider}` starts an agent run (`run_create`) on an allowed target;
  `GET /api/runs/ID/events?after=N` follows it (`run_events`, a long poll), `POST
  /api/runs/ID/stop` stops it (`run_stop`), `GET /api/runs/ID/confirmations/APPROVAL` says all
  that the action it holds does (`run_confirmation`), `POST` there with
  `{decision}` decides what it waits for (`run_decide`), `POST /api/runs/ID/messages` `{text}`
  says the person's words to it, a reply to a run that asks or a word mid-run (`run_message`), and
  `POST /api/runs/ID/wake` wakes one that sleeps in a wait (`run_wake`). Only the principal's runs on the targets
  `--target` allows: Salsa answers 404 for another principal's run, and the backend for a run on
  another target. It keeps no list of runs, so once restarted it still reaches the runs it started.
- `GET /api/confirmations`: what those runs wait for the person for: a held action, `{id, run,
  target, task, what, detail, expires_at}` (`run_list`, and `run_confirmation`, which has all that
  it does); a run that asks, `{id, kind: "asking", run, target, task, what}` (its `answer`);
  and a run that sleeps, `{id, kind: "sleeping", run, target, task, what, expires_at}` (its `wait`).
- Every route but `GET /` and the files answers 403 `forbidden` to a request from another page
  (its `Origin`, else its `Sec-Fetch-Site`), and a `POST` body over 64 KiB is 413 `too_large`.
  Errors are `{"error": {code, message}}`.
- It prints `plain: http://localhost:PORT/` first, then a line per ticket request:
  `ticket open NAME STATUS`, `ticket resume SESSION STATUS` or `ticket view SESSION STATUS`.

Standard library and the SDK (sdk/python/src, added to sys.path) only.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import contextlib
import json
import queue
import re
import sys
import threading
from collections.abc import Iterator
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, unquote, urlsplit

HERE = Path(__file__).resolve().parent
WEB = HERE.parents[1]
sys.path.insert(0, str(WEB.parent / "sdk" / "python" / "src"))

from salsa_sdk import Salsa, SalsaError  # noqa: E402

VENDOR = {"client": WEB / "packages" / "client" / "dist", "elements": WEB / "packages" / "elements" / "dist"}
TYPES = {".js": "text/javascript", ".wasm": "application/wasm", ".css": "text/css", ".html": "text/html"}
FILE = re.compile(r"^[A-Za-z0-9_.-]+$")
IMPORT_MAP = re.compile(r'<script type="importmap">(.*?)</script>', re.S)


def csp(index: str, authority: str) -> str:
    """The page's Content-Security-Policy: its import map, if any, by its hash, Salsa's authority for
    connections, and Trusted Types with the library's policy alone."""
    scripts = "'self' 'wasm-unsafe-eval'"
    m = IMPORT_MAP.search(index)
    if m is not None:
        digest = base64.b64encode(hashlib.sha256(m.group(1).encode()).digest()).decode()
        scripts += f" 'sha256-{digest}'"
    return (
        f"default-src 'none'; script-src {scripts}; style-src 'self'; "
        f"img-src 'self' data: blob:; connect-src 'self' wss://{authority} https://{authority}; "
        "worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; "
        "require-trusted-types-for 'script'; trusted-types salsa"
    )


# The longest a page's follow of a run waits for its next event, in milliseconds.
FOLLOW_WAIT_MS = 10_000
# The longest body the page posts, in bytes.
MAX_BODY = 65536
# A run's or a recording's id, as the page sends it in a path.
ID = re.compile(r"^[A-Za-z0-9_-]{1,128}$")


class Host:
    def __init__(self, agent_file: str, port: int, targets: list[str], user: str, page: Path = HERE, take_over: bool = False) -> None:
        self.agent_file = agent_file
        self.origin = f"http://localhost:{port}"
        self.targets = targets
        self.user = user
        self.take_over = take_over
        # The SDK's clients, each the principal's, one request at a time each: a run's follow
        # waits for seconds, so the page's other requests take another client.
        self.idle: queue.SimpleQueue[Salsa] = queue.SimpleQueue()
        first = Salsa(agent_file)
        self.idle.put(first)
        self.clients = [first]
        self.clients_lock = threading.Lock()
        self.page = page
        self.index = (page / "index.html").read_text(encoding="utf-8")
        self.policy = csp(self.index, urlsplit(first.url).netloc)
        # The plain example's second page, which draws the lists and the agent with Salsa's elements.
        self.elements = (HERE / "elements.html").read_text(encoding="utf-8") if page == HERE else None
        self.elements_policy = csp(self.elements, urlsplit(first.url).netloc) if self.elements is not None else ""

    @contextlib.contextmanager
    def salsa(self) -> Iterator[Salsa]:
        """An idle client of the principal's, or a new one."""
        try:
            client = self.idle.get_nowait()
        except queue.Empty:
            client = Salsa(self.agent_file)
            with self.clients_lock:
                self.clients.append(client)
        try:
            yield client
        finally:
            self.idle.put(client)

    def close(self) -> None:
        for client in self.clients:
            client.close()

    def allowed(self, target: str) -> bool:
        return any(target.startswith(t[:-1]) if t.endswith("*") else target == t for t in self.targets)

    def ticket(self, request: object) -> tuple[int, object, str]:
        """Salsa's answer to the page's request: status, body, and the log line."""
        if not isinstance(request, dict):
            return 400, error("invalid_request", "the body is a TicketRequest"), "ticket ? 400"
        kind, jwk = request.get("kind"), request.get("jwk")
        if kind == "open":
            target = request.get("target")
            if not isinstance(target, str) or not self.allowed(target):
                return 403, error("forbidden", "this page doesn't offer that target"), f"ticket open {target} 403"
            body = {"target": target, "user": self.user, "jwk": jwk}
            what = f"ticket open {target}"
        elif kind == "resume":
            session, viewer = request.get("session"), request.get("viewer")
            body = {"resume": session, "viewer": viewer, "user": self.user, "jwk": jwk}
            # The page's view of a run's desktop comes back with the control it had.
            if self.take_over and self.run_watched(session)[0] == 200:
                body["control"] = True
            what = f"ticket resume {session}"
        elif kind == "join":
            session = request.get("session")
            status, found = self.run_watched(session)
            if status != 200:
                return status, found, f"ticket view {session} {status}"
            body = {"view": session, "user": self.user, "jwk": jwk, "control": self.take_over}
            what = f"ticket view {session}"
        else:
            return 400, error("invalid_request", "kind is open, resume or join"), "ticket ? 400"
        status, answer = self.call(lambda api: api.embed_ticket(body))  # type: ignore[arg-type]
        return status, answer, f"{what} {status}"

    def call(self, ask: object) -> tuple[int, object]:
        """`ask(api)` as the principal: 200 and its answer, or Salsa's status and error."""
        try:
            with self.salsa() as salsa:
                return 200, ask(salsa.api)  # type: ignore[operator]
        except SalsaError as e:
            data = e.data if isinstance(e.data, dict) else {}
            message = data.get("message") or data.get("detail") or str(e)
            return e.status or 502, {"error": {"code": e.code, "message": message, "retryable": e.retryable}}

    def targets_list(self, q: str | None = None) -> tuple[int, object]:
        """The targets the principal may use that this page offers, whose names have `q` in them."""
        status, answer = self.call(lambda api: api.target_list(q=q or None, limit=200))
        if status != 200:
            return status, answer
        items = [t for t in answer["items"] if self.allowed(t["name"])]  # type: ignore[index]
        return 200, {"items": [{"name": t["name"], "kind": t["kind"], "host": t["host"]} for t in items]}

    def recordings(self) -> tuple[int, object]:
        """The principal's newest recordings of the targets this page offers."""
        status, answer = self.call(lambda api: api.recording_list(limit=50))
        if status != 200:
            return status, answer
        keep = ("id", "kind", "target", "started_at", "duration_ms", "state")
        items = [{k: r[k] for k in keep} for r in answer["items"] if self.allowed(r["target"])]  # type: ignore[index]
        return 200, {"items": items[:20]}

    def recording_bytes(self, id: str, what: str, from_ms: int) -> tuple[int, object]:
        """A recording's records (from `from_ms`) or its asciicast, if it is of a target this
        page offers."""
        status, found = self.call(lambda api: api.recording_get(id))
        if status != 200:
            return status, found
        if not self.allowed(found["target"]):  # type: ignore[index]
            return 403, error("forbidden", "this page doesn't offer that recording")
        if what == "cast":
            return self.call(lambda api: api.recording_cast(id))
        return self.call(lambda api: api.recording_records(id, from_ms=from_ms or None))

    def playback(self, request: object) -> tuple[int, object]:
        """A playback grant for a recording of a target this page offers: `{grant, url, expires_at}`,
        with which the page reads the recording from Salsa itself (`embed_playback`)."""
        recording = request.get("recording") if isinstance(request, dict) and len(request) == 1 else None
        if not isinstance(recording, str) or not ID.match(recording):
            return 400, error("invalid_request", "the body is {recording}")
        status, found = self.call(lambda api: api.recording_get(recording))
        if status != 200:
            return status, found
        if not self.allowed(found["target"]):  # type: ignore[index]
            return 403, error("forbidden", "this page doesn't offer that recording")
        return self.call(lambda api: api.embed_playback({"recording": recording}))

    def files(self, request: object) -> tuple[int, object]:
        """A file grant for the terminal session `{session}` this page opened for its user: `{grant,
        session, url, expires_at}`, with which the page's terminal moves the session's files with
        Salsa itself (`embed_files`). Salsa grants it only for the principal's embed terminal of
        `--user`: another session is 404."""
        session = request.get("session") if isinstance(request, dict) and len(request) == 1 else None
        if not isinstance(session, str) or not ID.match(session):
            return 400, error("invalid_request", "the body is {session}")
        return self.call(lambda api: api.embed_files({"session": session, "user": self.user}))

    def run_create(self, request: object) -> tuple[int, object]:
        """Starts an agent run of `{task, target, provider}` on a target this page offers."""
        if not isinstance(request, dict) or not isinstance(request.get("task"), str):
            return 400, error("invalid_request", "the body is {task, target, provider}")
        target = request.get("target")
        if not isinstance(target, str) or not self.allowed(target):
            return 403, error("forbidden", "this page doesn't offer that target")
        body = {"task": request["task"], "target": target}
        if isinstance(request.get("provider"), str):
            body["provider"] = request["provider"]
        return self.call(lambda api: api.run_create(body))  # type: ignore[arg-type]

    def confirmations(self) -> tuple[int, object]:
        """What the principal's runs on targets this page offers wait for the person for, as
        `run_list` gives them, newest first: for each run `waiting`, its confirmation, `{id, run,
        target, task, what, detail, expires_at}`, all of it (`run_confirmation`); for each run that
        asks, `{id: RUN, kind: "asking", run, target, task, what}`, `what` its model's words (its
        `answer`); for each run that sleeps, `{id: RUN, kind: "sleeping", run, target, task, what,
        expires_at}`, what it waits for, until when (its `wait`)."""
        status, answer = self.call(lambda api: api.run_list())
        if status != 200:
            return status, answer
        items = []
        for run in answer["items"]:  # type: ignore[index]
            if not self.allowed(run["target"]):
                continue
            mine = {"run": run["id"], "target": run["target"], "task": run["task"]}
            if run["state"] == "asking":
                items.append({"id": run["id"], "kind": "asking", **mine, "what": run["answer"] or ""})
                continue
            if run["state"] == "sleeping" and run["wait"] is not None:
                wait = run["wait"]
                items.append({"id": run["id"], "kind": "sleeping", **mine, "what": wait["what"], "expires_at": wait["until"]})
                continue
            if run["state"] != "waiting" or run["waiting"] is None:
                continue
            status, held = self.call(lambda api, run=run: api.run_confirmation(run["id"], run["waiting"]))
            if status != 200:
                continue  # it is decided, or its run ended, meanwhile
            # All that it does, for the person who confirms it: the action, then the rest below it.
            what, _, rest = held["text"].partition("\n")  # type: ignore[index]
            items.append({"id": run["waiting"], **mine, "what": what, "detail": rest or None, "expires_at": held["expires_at"]})  # type: ignore[index]
        return 200, {"items": items}

    def run_offered(self, id: str) -> tuple[int, object]:
        """200 when `id` is one of the principal's runs on a target this page offers, else 404, or
        Salsa's error. Salsa keeps the runs, so a restarted backend still finds them."""
        # From past its last event: the run alone, however long ago it started.
        status, answer = self.run_events(id, 2**53 - 1, 0)
        return (200, answer["run"]) if status == 200 else (status, answer)  # type: ignore[index]

    def run_watched(self, session: object) -> tuple[int, object]:
        """200 when `session` is the session of one of the principal's runs (`run_list`) on a target
        this page offers, else 404, or Salsa's error: the page watches the runs it directs."""
        status, answer = self.call(lambda api: api.run_list())
        if status != 200:
            return status, answer
        for run in answer["items"]:  # type: ignore[index]
            if isinstance(session, str) and run["session"] == session and self.allowed(run["target"]):
                return 200, run
        return 404, error("not_found", "no such session")

    def lease(self, session: str, request: object) -> tuple[int, object]:
        """Pauses the agent on `session`, takes it over for the page's view, or hands it back:
        `{op: pause | take_over | hand_back, viewer}`, `viewer` a take-over's alone."""
        if not self.take_over:
            return 403, error("forbidden", "this page only watches")
        op = request.get("op") if isinstance(request, dict) else None
        if op not in ("pause", "take_over", "hand_back"):
            return 400, error("invalid_request", "op is pause, take_over or hand_back")
        status, found = self.run_watched(session)
        if status != 200:
            return status, found
        body = {"op": op, "viewer": request.get("viewer")} if op == "take_over" else {"op": op}  # type: ignore[union-attr]
        return self.call(lambda api: api.agent_session_lease(session, body))  # type: ignore[arg-type]

    def run_events(self, id: str, after: int | None, wait_ms: int = FOLLOW_WAIT_MS) -> tuple[int, object]:
        """The run's events after `after`, waiting for one up to `wait_ms`; a run on a target this
        page doesn't offer is 404, as any run that isn't the principal's."""
        status, answer = self.call(lambda api: api.run_events(id, after=after, wait_ms=wait_ms))
        if status == 200 and not self.allowed(answer["run"]["target"]):  # type: ignore[index]
            return 404, error("not_found", "no such run")
        return status, answer

    def run_stop(self, id: str) -> tuple[int, object]:
        status, found = self.run_offered(id)
        if status != 200:
            return status, found
        return self.call(lambda api: api.run_stop(id))

    def run_decide(self, id: str, approval: str, request: object) -> tuple[int, object]:
        """Confirms or declines what the run waits for: `{decision: confirm | decline}`."""
        decision = request.get("decision") if isinstance(request, dict) else None
        if decision not in ("confirm", "decline"):
            return 400, error("invalid_request", "decision is confirm or decline")
        status, found = self.run_offered(id)
        if status != 200:
            return status, found
        return self.call(lambda api: api.run_decide(id, approval, {"decision": decision}))

    def run_confirmation(self, id: str, approval: str) -> tuple[int, object]:
        """All that the action the run holds does, in words, for the person who decides it."""
        status, found = self.run_offered(id)
        if status != 200:
            return status, found
        return self.call(lambda api: api.run_confirmation(id, approval))

    def run_message(self, id: str, request: object) -> tuple[int, object]:
        """Says the person's words to the run, `{text}`: the reply to a run that asks, or a word
        its next turn reads."""
        text = request.get("text") if isinstance(request, dict) else None
        if not isinstance(text, str):
            return 400, error("invalid_request", "the body is {text}")
        status, found = self.run_offered(id)
        if status != 200:
            return status, found
        return self.call(lambda api: api.run_message(id, {"text": text}))

    def run_wake(self, id: str) -> tuple[int, object]:
        """Wakes the run, which sleeps in a wait: it looks now."""
        status, found = self.run_offered(id)
        if status != 200:
            return status, found
        return self.call(lambda api: api.run_wake(id))


def error(code: str, message: str) -> dict[str, object]:
    return {"error": {"code": code, "message": message, "retryable": False}}


def handler(host: Host) -> type[BaseHTTPRequestHandler]:
    class Handler(BaseHTTPRequestHandler):
        server_version = "plain"
        sys_version = ""

        def log_message(self, format: str, *args: object) -> None:  # noqa: A002
            pass

        def send(self, status: int, body: bytes, kind: str, headers: dict[str, str] | None = None) -> None:
            try:
                self.send_response(status)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.send_header("X-Content-Type-Options", "nosniff")
                for name, value in (headers or {}).items():
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                # The page left (a reload in the middle of a follow's long poll, say).
                self.close_connection = True

        def json(self, status: int, body: object) -> None:
            self.send(status, json.dumps(body).encode(), "application/json")

        def answer(self, status: int, body: object, kind: str) -> None:
            if isinstance(body, bytes) and status == 200:
                self.send(200, body, kind)
            else:
                self.json(status, body)

        def same_page(self) -> bool:
            """Whether the request comes from this page: its Origin, else its Sec-Fetch-Site."""
            origin = self.headers.get("Origin")
            if origin is not None:
                return origin == host.origin
            return self.headers.get("Sec-Fetch-Site") == "same-origin"

        def length(self) -> int | None:
            """The body's Content-Length, None when it isn't a number."""
            try:
                return max(0, int(self.headers.get("Content-Length") or 0))
            except ValueError:
                return None

        def body(self) -> object:
            length = self.length()
            if length is None:
                return None
            try:
                return json.loads(self.rfile.read(length) or b"null")
            except ValueError:
                return None

        def do_GET(self) -> None:  # noqa: N802
            url = urlsplit(self.path)
            path = url.path
            if path == "/":
                self.send(200, host.index.encode(), "text/html; charset=utf-8", {"Content-Security-Policy": host.policy})
                return
            if path == "/elements" and host.elements is not None:
                self.send(200, host.elements.encode(), "text/html; charset=utf-8", {"Content-Security-Policy": host.elements_policy})
                return
            if path in ("/host.js", "/host.css", "/elements.js") and host.page == HERE:
                f = HERE / path[1:]
                self.send(200, f.read_bytes(), TYPES[f.suffix])
                return
            parts = path.split("/")
            if len(parts) == 3 and parts[1] == "assets" and host.page != HERE and FILE.match(parts[2]):
                f = host.page / "assets" / parts[2]
                if f.suffix in TYPES and f.is_file():
                    self.send(200, f.read_bytes(), TYPES[f.suffix])
                    return
            if len(parts) == 4 and parts[1] == "vendor" and parts[2] in VENDOR and FILE.match(parts[3]):
                f = VENDOR[parts[2]] / parts[3]
                if f.suffix in TYPES and f.is_file():
                    self.send(200, f.read_bytes(), TYPES[f.suffix])
                    return
            if parts[1:2] != ["api"]:
                self.json(404, error("not_found", "not found"))
                return
            if not self.same_page():
                self.json(403, error("forbidden", "requests come from this page only"))
                return
            query = {k: v[-1] for k, v in parse_qs(url.query).items()}
            number = int(query["after"]) if query.get("after", "").isdigit() else None
            ids = [unquote(p) for p in parts[3:]]
            if not all(ID.match(i) for i in ids):
                self.json(404, error("not_found", "not found"))
            elif parts[2:] == ["targets"]:
                self.json(*host.targets_list(query.get("q")))
            elif parts[2:] == ["confirmations"]:
                self.json(*host.confirmations())
            elif parts[2:] == ["may"]:
                self.json(200, {"take_over": host.take_over})
            elif parts[2:] == ["providers"]:
                self.json(*host.call(lambda api: api.provider_list()))
            elif parts[2:] == ["recordings"]:
                self.json(*host.recordings())
            elif parts[2:3] == ["recordings"] and len(ids) == 2 and ids[1] in ("records", "cast"):
                from_ms = int(query["from_ms"]) if query.get("from_ms", "").isdigit() else 0
                kind = "application/vnd.salsa.records" if ids[1] == "records" else "application/x-asciicast"
                self.answer(*host.recording_bytes(ids[0], ids[1], from_ms), kind)
            elif parts[2:3] == ["runs"] and len(ids) == 2 and ids[1] == "events":
                self.json(*host.run_events(ids[0], number))
            elif parts[2:3] == ["runs"] and len(ids) == 3 and ids[1] == "confirmations":
                self.json(*host.run_confirmation(ids[0], ids[2]))
            else:
                self.json(404, error("not_found", "not found"))

        def do_POST(self) -> None:  # noqa: N802
            parts = urlsplit(self.path).path.split("/")
            if parts[1:] != ["tickets"] and parts[1:2] != ["api"]:
                self.json(404, error("not_found", "not found"))
                return
            if not self.same_page():
                self.json(403, error("forbidden", "requests come from this page only"))
                return
            if (self.length() or 0) > MAX_BODY:
                self.close_connection = True
                self.json(413, error("too_large", f"the body is over {MAX_BODY // 1024} KiB"))
                return
            request = self.body()
            ids = [unquote(p) for p in parts[3:]]
            if parts[1:] == ["tickets"]:
                status, body, line = host.ticket(request)
                print(line, flush=True)
                self.json(status, body)
            elif not all(ID.match(i) for i in ids):
                self.json(404, error("not_found", "not found"))
            elif parts[2:] == ["playback"]:
                self.json(*host.playback(request))
            elif parts[2:] == ["files"]:
                self.json(*host.files(request))
            elif parts[2:] == ["runs"]:
                self.json(*host.run_create(request))
            elif parts[2:3] == ["runs"] and len(ids) == 2 and ids[1] == "stop":
                self.json(*host.run_stop(ids[0]))
            elif parts[2:3] == ["runs"] and len(ids) == 3 and ids[1] == "confirmations":
                self.json(*host.run_decide(ids[0], ids[2], request))
            elif parts[2:3] == ["runs"] and len(ids) == 2 and ids[1] == "messages":
                self.json(*host.run_message(ids[0], request))
            elif parts[2:3] == ["runs"] and len(ids) == 2 and ids[1] == "wake":
                self.json(*host.run_wake(ids[0]))
            elif parts[2:3] == ["sessions"] and len(ids) == 2 and ids[1] == "lease":
                self.json(*host.lease(ids[0], request))
            else:
                self.json(404, error("not_found", "not found"))

    return Handler


def main() -> int:
    parser = argparse.ArgumentParser(description="The plain example's backend")
    parser.add_argument("--agent-file", required=True)
    parser.add_argument("--port", type=int, default=8453)
    parser.add_argument("--target", action="append", required=True)
    parser.add_argument("--user", default="demo@plain.example")
    parser.add_argument("--page", type=Path, default=HERE, help="the page's directory: index.html and assets/")
    parser.add_argument("--take-over", action="store_true", help="the page's user may take its runs' desktops over")
    args = parser.parse_args()
    host = Host(args.agent_file, args.port, args.target, args.user, args.page.resolve(), args.take_over)
    server = ThreadingHTTPServer(("127.0.0.1", args.port), handler(host))
    server.daemon_threads = True
    print(f"plain: {host.origin}/", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
        host.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
