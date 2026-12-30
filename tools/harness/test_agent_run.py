"""Tests of tools/harness/agent-run against a stand-in for the server's API, --dev's or a signed-in
server's with its test IdP: `python3 -I -m unittest discover -s tools/harness -p 'test_*.py'`
(checks/harness/gate.sh's `agent-run.unit`). The real servers are the README's ("An agent's LLM:
the fake provider"), as a session runs them."""

import http.client
import json
import os
import re
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
AGENT_RUN = HERE / "agent-run"


def serve(handler) -> tuple[ThreadingHTTPServer, str]:
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    # shutdown() waits for serve_forever's next poll: at its default half second, closing a test's
    # two servers was a second of each test's time, and 21 s of the 26 the suite took.
    threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"


# A binary body: every byte value, as a video's are.
VIDEO = bytes(range(256)) * 4


def start(api) -> dict:
    """The first run asked of `api`, without its start_key, which it has."""
    body = dict([c for c in api.calls if c[0] == "POST"][0][3])
    if not re.fullmatch(r"agent-run-[0-9a-f]{32}", body.pop("start_key", "")):
        raise AssertionError(f"no start_key of agent-run's: {api.calls}")
    return body


class Api:
    """The operations agent-run calls, as --dev answers them: the providers there are (`providers`,
    what `admin_provider_list` answers), a provider that is already there (so the first PUT is
    refused) or not, its removal, the targets it describes to an admin (`targets`, a name's settings:
    `admin_target_get`; any other is 404), and `run_create` (one target, or `targets`).

    With `users` (an email's roles) it is a signed-in server instead, as `just dev-login`'s: nobody
    is anyone without a session, which /auth/oidc/start, the test IdP's password page (a server of
    its own, as Dex is) and the callback give; `me` answers the person's roles, the admin's
    operations want the role admin, and a run is its owner's (another's is 404).

    For tools/harness/api: the sessions open now (`live`, which `live_session_list` answers two to
    a page, and `admin_live_session_end` ends one; --dev's `/api/dev/sessions/ID/stats` reads one),
    `admin_target_put` with its preconditions, and the agent's operations (`/sessions`, and a path
    that is no operation at all, as the server's agent API answers it), which take an agent's
    `Authorization: DPoP` and proof alone."""

    def __init__(self, exists: bool = True, run_status: int = 201, delete_status: int = 204,
                 users: dict[str, list[str]] | None = None):
        self.calls: list[tuple[str, str, dict, dict]] = []
        self.exists, self.run_status, self.delete_status = exists, run_status, delete_status
        self.stop_status = 200  # what run_stop answers
        self.users = users
        self.providers: list[dict] = []
        self.targets: dict[str, dict] = {}
        self.owner: str | None = None  # ru-test's
        self.lost = 0  # how many starts get no answer: the connection closes, the run is there
        self.never_ends = False  # ru-test stays running: its events never have the end
        self.idp_cookies: list[str] = []  # what the IdP was sent as cookies: never the server's
        self.live: list[dict] = []  # the sessions open now, newest first (LiveSession's members)
        api = self

        class Idp(BaseHTTPRequestHandler):
            """The test IdP's password page: redirects to a form, whose POST redirects to the callback."""

            def log_message(self, format, *args):  # noqa: A002
                pass

            def answer(self, status: int, body: str = "", location: str | None = None) -> None:
                data = body.encode()
                self.send_response(status)
                if location is not None:
                    self.send_header("Location", location)
                self.send_header("Content-Type", "text/html")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def handle_any(self):
                n = int(self.headers.get("Content-Length") or 0)
                sent = self.rfile.read(n).decode() if n else ""
                if self.headers.get("cookie"):
                    api.idp_cookies.append(self.headers["cookie"])
                at = urllib.parse.urlsplit(self.path)
                state = urllib.parse.parse_qs(at.query).get("state", [""])[0]
                form = f'<html><form method="post" action="/dex/login?back=&amp;state={state}"><input name="login"></form></html>'
                if self.command == "GET" and at.path == "/dex/auth":
                    return self.answer(302, location=f"/dex/auth/local?state={state}")  # relative, as Dex's
                if self.command == "GET" and at.path == "/dex/auth/local":
                    return self.answer(302, location=f"/dex/login?back=&state={state}")
                if self.command == "GET" and at.path == "/dex/login":
                    return self.answer(200, form)
                if self.command == "POST" and at.path == "/dex/login":
                    given = urllib.parse.parse_qs(sent)
                    email = given.get("login", [""])[0]
                    if email in (api.users or {}) and given.get("password") == ["password"]:
                        code = urllib.parse.quote(email)
                        return self.answer(303, location=f"{api.url}/auth/oidc/callback?code={code}&state={state}")
                    return self.answer(200, form)  # Dex shows the form again
                return self.answer(404)

            do_GET = do_POST = handle_any

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, format, *args):  # noqa: A002
                pass

            def answer(self, status: int, doc: dict | bytes, headers: list[tuple[str, str]] | None = None) -> None:
                raw = isinstance(doc, bytes)
                data = doc if raw else b"" if status == 204 else json.dumps(doc).encode()
                self.send_response(status)
                for name, value in headers or []:
                    self.send_header(name, value)
                self.send_header("Content-Type", "video/mp4" if raw else "application/json")
                self.send_header("Content-Length", str(len(data)))
                try:
                    self.end_headers()
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass  # its client was stopped while it asked (the SIGTERM test)

            def cookies(self) -> dict[str, str]:
                pairs = [c.strip().partition("=") for c in (self.headers.get("cookie") or "").split(";") if c.strip()]
                return {name: value for name, _, value in pairs}

            def sign_in(self) -> bool:
                """The signed-in server's own part of a sign-in; False for any other path."""
                at = urllib.parse.urlsplit(self.path)
                if self.command == "GET" and at.path == "/auth/oidc/start":
                    self.answer(303, {}, [("Location", f"{api.idp_url}/dex/auth?client_id=salsa&state=st-1"),
                                          ("Set-Cookie", "__Host-salsa_login=st-1; Path=/; Secure; HttpOnly; Max-Age=600")])
                    return True
                if self.command == "GET" and at.path == "/auth/oidc/callback":
                    q = urllib.parse.parse_qs(at.query)
                    if self.cookies().get("__Host-salsa_login") != "st-1" or q.get("state") != ["st-1"]:
                        self.answer(400, {"code": "invalid_request", "detail": "no sign-in was started here"})
                        return True
                    self.answer(303, {}, [("Location", "/"),
                                          ("Set-Cookie", f"__Host-salsa_session=s-{q['code'][0]}; Path=/; Secure; HttpOnly; Max-Age=43200"),
                                          ("Set-Cookie", "__Host-salsa_login=; Path=/; Secure; HttpOnly; Max-Age=0")])
                    return True
                return False

            def handle_any(self):
                n = int(self.headers.get("Content-Length") or 0)
                body = json.loads(self.rfile.read(n)) if n else {}
                if api.users is not None and self.sign_in():
                    return None
                api.calls.append((self.command, self.path, {k.lower(): v for k, v in self.headers.items()}, body))
                at = urllib.parse.urlsplit(self.path)
                if at.path.startswith("/api/v1/sessions") or self.path == "/api/v1/admin/targets" and self.command == "POST":
                    # The agent API: an agent's DPoP token and proof, and never a cookie.
                    if not (self.headers.get("authorization") or "").startswith("DPoP ") or not self.headers.get("dpop"):
                        return self.answer(401, {"error": {"code": "unauthenticated", "message": "the request needs "
                                                           "Authorization: DPoP <token> and a DPoP proof"}})
                    if self.command == "GET" and at.path == "/api/v1/sessions":
                        return self.answer(200, {"sessions": [{"handle": s["handle"], "target": s["target"]}
                                                              for s in api.live if s["handle"]]})
                    if self.command == "DELETE" and at.path.startswith("/api/v1/sessions/"):
                        handle = at.path.rsplit("/", 1)[1]
                        if not any(s["handle"] == handle for s in api.live):
                            return self.answer(410, {"error": {"code": "gone"}})
                        api.live = [s for s in api.live if s["handle"] != handle]
                        return self.answer(204, {})
                    return self.answer(404, {"error": {"code": "not_found"}})
                if self.command == "GET" and at.path.startswith("/api/dev/sessions/") and at.path.endswith("/stats"):
                    sid = at.path.split("/")[4]
                    if not any(s["id"] == sid for s in api.live):
                        return self.answer(404, b"no such session")
                    return self.answer(200, {"pss_kb": 1000, "frames": 2})
                who = None
                if api.users is not None:
                    who = self.cookies().get("__Host-salsa_session", "")[2:]
                    if who not in api.users or "__Host-salsa_login" in self.cookies():
                        return self.answer(401, {"code": "unauthenticated", "detail": "sign in first"})
                    if self.path == "/api/v1/me":
                        return self.answer(200, {"email": who, "roles": api.users[who], "admin": "admin" in api.users[who]})
                    if self.path.startswith("/api/v1/admin/") and "admin" not in api.users[who]:
                        return self.answer(403, {"code": "forbidden", "detail": "you aren't an admin of this server"})
                if self.command == "GET" and at.path == "/api/v1/live-sessions":
                    if who is not None and "admin" not in api.users[who]:
                        return self.answer(403, {"code": "forbidden", "detail": "only an admin or an auditor reads the live sessions"})
                    q = urllib.parse.parse_qs(at.query)
                    start = int(q.get("cursor", ["0"])[0])
                    more = start + 2 < len(api.live)
                    return self.answer(200, {"items": api.live[start:start + 2], "next_cursor": str(start + 2) if more else None})
                if self.command == "POST" and at.path.startswith("/api/v1/admin/live-sessions/") and at.path.endswith("/end"):
                    sid = at.path.split("/")[5]
                    if not any(s["id"] == sid for s in api.live):
                        return self.answer(404, {"code": "not_found"})
                    api.live = [s for s in api.live if s["id"] != sid]
                    return self.answer(204, {})
                if self.command == "PUT" and self.path.startswith("/api/v1/admin/targets/"):
                    name = urllib.parse.unquote(self.path.rsplit("/", 1)[1])
                    if self.headers.get("if-none-match") == "*":
                        if name in api.targets:
                            return self.answer(412, {"code": "exists"})
                        api.targets[name] = body
                        return self.answer(201, {"settings": body})
                    if self.headers.get("if-match") is None:
                        return self.answer(428, {"code": "precondition_required"})
                    if name not in api.targets:
                        return self.answer(412, {"code": "not_found"})
                    api.targets[name] = body
                    return self.answer(200, {"settings": body})
                if self.command == "GET" and self.path == "/api/v1/recordings/s-1/video":
                    return self.answer(200, VIDEO)  # a body that isn't text
                if self.command == "GET" and self.path == "/api/v1/admin/providers":
                    return self.answer(200, {"items": api.providers})
                if self.command == "GET" and self.path.startswith("/api/v1/admin/targets/"):
                    name = urllib.parse.unquote(self.path.rsplit("/", 1)[1])
                    if name not in api.targets:
                        return self.answer(404, {"code": "not_found"})
                    return self.answer(200, {"settings": {"name": name, **api.targets[name]}, "source": "config"})
                if self.command == "PUT" and self.path.startswith("/api/v1/admin/providers/"):
                    if self.headers.get("if-none-match") == "*" and api.exists:
                        return self.answer(409, {"code": "exists"})
                    return self.answer(200 if api.exists else 201, {"name": self.path.rsplit("/", 1)[1]})
                if self.command == "DELETE" and self.path.startswith("/api/v1/admin/providers/"):
                    if self.headers.get("if-match") != "*":
                        return self.answer(428, {"code": "precondition_required"})
                    return self.answer(api.delete_status, {})
                if self.command == "POST" and self.path == "/api/v1/runs":
                    if api.run_status != 201:
                        return self.answer(api.run_status, {"code": "not_found", "message": "no target nope"})
                    api.owner = who
                    if api.lost > 0:
                        api.lost -= 1
                        self.close_connection = True
                        return None
                    return self.answer(201, {"id": "ru-test", "state": "starting"})
                if self.path.startswith("/api/v1/runs/ru-test/") and who != api.owner:
                    return self.answer(404, {"code": "not_found"})  # another's run: as if it weren't there
                if self.command == "POST" and self.path == "/api/v1/runs/ru-test/stop":
                    if api.stop_status != 200:
                        return self.answer(api.stop_status, {"code": "internal", "detail": "the run's stop failed"})
                    return self.answer(200, {"id": "ru-test", "state": "stopped"})
                if self.command == "GET" and self.path.startswith("/api/v1/runs/ru-test/events"):
                    ended = "after=" in self.path and not api.never_ends
                    if api.never_ends:
                        time.sleep(0.05)  # a long poll with nothing new
                    events = [{"seq": 2, "kind": "ended", "text": "Done."}] if ended else [{"seq": 1, "kind": "started"}]
                    return self.answer(200, {"events": events, "after": 2 if ended else 1,
                                             "run": {"state": "done" if ended else "running"}})
                return self.answer(404, {})

            do_GET = do_PUT = do_POST = do_DELETE = handle_any

        self.server, self.url = serve(Handler)
        self.idp, self.idp_url = serve(Idp)

    def who(self, call: tuple[str, str, dict, dict]) -> str:
        """Whose session a call came with."""
        cookie = call[2].get("cookie", "")
        return cookie.partition("__Host-salsa_session=s-")[2].split(";")[0]

    def close(self):
        for server in (self.server, self.idp):
            server.shutdown()
            server.server_close()


# A signed-in server's people and their roles: `just dev-login`'s bob, carol (here with none) and
# frank, and two with more.
USERS = {"alice@example.test": ["ops", "staff"], "bob@example.test": ["lab"], "carol@example.test": [],
         "frank@example.test": ["admin"], "grace@example.test": ["admin", "staff"]}


class AgentRun(unittest.TestCase):
    def setUp(self):
        self.home = tempfile.mkdtemp(prefix="agent-run-test-")
        os.mkdir(os.path.join(self.home, "scratch"))  # its files go there, when there is one
        self.pids: list[int] = []

    def tearDown(self):
        for pid in self.pids:
            try:
                os.killpg(pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
        subprocess.run(["rm", "-rf", self.home], check=True)

    def run_it(self, api: Api, *args: str, target: str = "box") -> subprocess.CompletedProcess:
        env = {**{k: v for k, v in os.environ.items() if k != "SALSA_SLOT"}, "HOME": self.home}
        p = subprocess.run([sys.executable, "-I", str(AGENT_RUN), target, "Print it", "--url", api.url, *args],
                           capture_output=True, text=True, env=env, timeout=60)
        return p

    def plain(self, api: Api, *args: str) -> subprocess.CompletedProcess:
        env = {**{k: v for k, v in os.environ.items() if k != "SALSA_SLOT"}, "HOME": self.home}
        return subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--url", api.url, *args],
                              capture_output=True, text=True, env=env, timeout=60)

    def bare(self, *args: str) -> subprocess.CompletedProcess:
        """agent-run with no --url (and no SALSA_SLOT): --stop with the JSON alone, and --stop-all."""
        env = {**{k: v for k, v in os.environ.items() if k != "SALSA_SLOT"}, "HOME": self.home}
        return subprocess.run([sys.executable, "-I", str(AGENT_RUN), *args], capture_output=True, text=True, env=env, timeout=60)

    def assert_gone(self, port: int) -> None:
        deadline = time.monotonic() + 10
        while True:  # the vendor is gone: its port refuses
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=2)
            except urllib.error.HTTPError:
                pass  # still answering (its GET is 404)
            except (urllib.error.URLError, OSError):
                return
            self.assertLess(time.monotonic(), deadline, "the vendor still answers")
            time.sleep(0.1)

    def test_starts_the_vendor_replaces_the_provider_and_starts_the_run(self):
        api = Api()
        self.addCleanup(api.close)
        p = self.run_it(api, "--", "say", "I run it.", "shell", "printf X", "say", "Printed.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual((out["run"], out["target"]), ("ru-test", "box"))
        self.assertRegex(out["provider"], r"^fake-[0-9a-f]{8}$")  # the run's own
        self.assertNotIn("targets", out)
        self.assertNotIn("removed", out)  # without --wait the vendor and the provider stay
        self.assertEqual(out["app"], f"{api.url}/app/targets/box")
        self.assertTrue(out["dir"].startswith(os.path.join(self.home, "scratch", "agent-run-")), out["dir"])
        puts = [c for c in api.calls if c[0] == "PUT"]
        # Made if it isn't there; refused as there, replaced.
        self.assertEqual([(c[2].get("if-none-match"), c[2].get("if-match")) for c in puts], [("*", None), (None, "*")])
        provider = puts[1][3]
        self.assertEqual(provider["base_url"], f"http://127.0.0.1:{out['port']}")
        self.assertEqual((provider["kind"], provider["run_tokens"], provider["roles"]), ("anthropic", 2_000_000, []))
        self.assertEqual(start(api), {"task": "Print it", "target": "box", "provider": out["provider"]})
        self.assertEqual(puts[0][1], f"/api/v1/admin/providers/{out['provider']}")
        self.assertTrue(all(c[2].get("sec-fetch-site") == "same-origin" for c in api.calls))
        # The vendor answers with the transcript, and wants the provider's key.
        req = urllib.request.Request(f"http://127.0.0.1:{out['port']}/v1/messages", data=b"{}", method="POST",
                                     headers={"x-api-key": provider["key"]})
        with urllib.request.urlopen(req, timeout=10) as r:
            first = json.loads(r.read())
        self.assertEqual(first["content"][1]["input"], {"command": "printf X"})
        logged = [json.loads(line) for line in Path(out["log"]).read_text().splitlines()]
        self.assertEqual([x["key_ok"] for x in logged], [True])

    def test_a_new_provider_and_a_transcript_file_and_wait(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        tx = Path(self.home, "t.json")
        tx.write_text(json.dumps({"exchanges": []}))
        p = self.run_it(api, "--transcript", str(tx), "--provider", "mine", "--tokens", "5", "--wait", "30")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual(len([c for c in api.calls if c[0] == "PUT"]), 1)
        self.assertEqual(out["state"], "done")
        self.assertEqual([json.loads(line)["kind"] for line in Path(out["events"]).read_text().splitlines()], ["started", "ended"])
        # The vendor stopped and the provider it named removed; the files stay.
        self.assertEqual((out["provider"], out["removed"]), ("mine", True))
        self.assertEqual([(c[0], c[1]) for c in api.calls if c[0] == "DELETE"], [("DELETE", "/api/v1/admin/providers/mine")])
        self.assertTrue(Path(out["log"]).exists())
        self.assert_gone(out["port"])

    def test_no_run(self):
        api = Api()
        self.addCleanup(api.close)
        env = {**os.environ, "HOME": self.home}
        p = subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--no-run", "--url", api.url, "--", "say", "Done.", "done"],
                           capture_output=True, text=True, env=env, timeout=60)
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual(set(out), {"provider", "pid", "port", "log", "dir", "url"})
        self.assertEqual(out["url"], api.url)  # the server it is on, which --stop goes to
        self.assertRegex(out["provider"], r"^fake-[0-9a-f]{8}$")
        # The providers there are (those on vendors that are gone go first), then its own.
        self.assertEqual([c[0] for c in api.calls], ["GET", "PUT", "PUT"])
        self.assertEqual(api.calls[0][1], "/api/v1/admin/providers")

    def test_an_answer_held_when_the_server_goes_is_the_resumed_runs(self):
        api = Api()
        self.addCleanup(api.close)
        go = Path(self.home, "go")
        p = self.plain(api, "--no-run", "--hold", f"0:{go}", "--", "say", "First.", "done", "say", "Second.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        key = [c for c in api.calls if c[0] == "PUT"][-1][3]["key"]
        log = Path(out["log"])

        def ask() -> http.client.HTTPConnection:
            c = http.client.HTTPConnection("127.0.0.1", out["port"], timeout=30)
            c.request("POST", "/v1/messages", body=b"{}", headers={"x-api-key": key, "content-type": "application/json"})
            return c

        def lines() -> list[int]:
            return [json.loads(x)["n"] for x in log.read_text().splitlines()] if log.exists() else []

        # The server asks, and goes away while the answer is held (a restart while the model thinks).
        c = ask()
        deadline = time.monotonic() + 10
        while lines() != [0]:
            self.assertLess(time.monotonic(), deadline, lines())
            time.sleep(0.02)
        c.close()
        err = Path(out["dir"], "err")
        while "answer 0's client went away" not in err.read_text():
            self.assertLess(time.monotonic(), deadline, err.read_text())
            time.sleep(0.02)
        # The resumed run asks again: answer 0, held until go, as if the first had never been asked.
        c = ask()
        while lines() != [0, 0]:
            self.assertLess(time.monotonic(), deadline, lines())
            time.sleep(0.02)
        go.touch()
        first = json.loads(c.getresponse().read())
        c.close()
        self.assertEqual(first["content"][0]["text"], "First.")
        c = ask()
        second = json.loads(c.getresponse().read())
        c.close()
        self.assertEqual(second["content"][0]["text"], "Second.")
        self.assertEqual(lines(), [0, 0, 1])

    def test_a_start_with_no_answer_is_sent_again_with_its_key(self):
        api = Api(exists=False)
        api.lost = 1
        self.addCleanup(api.close)
        p = self.run_it(api, "--", "say", "Done.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        self.pids.append(json.loads(p.stdout)["pid"])
        first, again = (c[3] for c in api.calls if c[0] == "POST")
        self.assertEqual(first, again)
        start(api)

    def test_a_refused_run_fails_loudly_and_stops_the_vendor(self):
        api = Api(run_status=404)
        self.addCleanup(api.close)
        p = self.run_it(api, "--", "say", "Done.", "done")
        self.assertEqual((p.returncode, p.stdout), (1, ""))
        self.assertIn("starting the run: 404", p.stderr)
        d = Path(p.stderr.strip().rsplit(" ", 1)[1])
        self.assert_gone(int((d / "port").read_text()))
        # The provider it set up is removed too: no provider is left on a vendor that is gone.
        deletes = [c[1] for c in api.calls if c[0] == "DELETE"]
        self.assertEqual(len(deletes), 1)
        self.assertRegex(deletes[0], r"^/api/v1/admin/providers/fake-[0-9a-f]{8}$")
        self.assertIn("removed the provider fake-", p.stderr)

    def test_a_run_that_outlasts_the_wait_is_stopped_with_its_vendor_and_provider(self):
        api = Api(exists=False, users=USERS)
        api.never_ends = True
        self.addCleanup(api.close)
        # The wait is a deadline of agent-run's own, read after its first look at the run: as short
        # as this, it still sees the run running.
        p = self.run_it(api, "--as", "bob", "--wait", "0.2", "--", "say", "Done.", "done")
        self.assertEqual((p.returncode, p.stdout), (1, ""))
        self.assertIn("run ru-test didn't end within 0.2 s (it is running", p.stderr)
        self.assertIn("stopped the run ru-test (stopped)", p.stderr)
        d = Path(p.stderr.strip().rsplit(" ", 1)[1])
        self.assert_gone(int((d / "port").read_text()))
        # The run as its person, then the provider as the admin.
        last = [(c[0], c[1].rsplit("/", 1)[1], api.who(c)) for c in api.calls if c[0] in ("POST", "DELETE")][1:]
        self.assertEqual([(m, w) for m, _, w in last], [("POST", "bob@example.test"), ("DELETE", "frank@example.test")])
        self.assertEqual(last[0][1], "stop")

    def test_stopped_part_way_it_leaves_no_run_vendor_or_provider(self):
        for sig in (signal.SIGTERM, signal.SIGINT):
            api = Api(exists=False)
            api.never_ends = True
            self.addCleanup(api.close)
            env = {**{k: v for k, v in os.environ.items() if k != "SALSA_SLOT"}, "HOME": self.home}
            p = subprocess.Popen([sys.executable, "-I", str(AGENT_RUN), "box", "Print it", "--url", api.url, "--wait", "60",
                                  "--", "say", "Done.", "done"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
            deadline = time.monotonic() + 30
            while not any("/events" in c[1] for c in api.calls):  # it follows the run
                self.assertLess(time.monotonic(), deadline, api.calls)
                self.assertIsNone(p.poll(), "agent-run exited before it followed the run")
                time.sleep(0.02)
            p.send_signal(sig)
            out, err = p.communicate(timeout=30)
            self.assertEqual((p.returncode, out), (1, ""), err)
            self.assertIn(f"stopped by {sig.name}", err)
            self.assertIn("stopped the run ru-test (stopped)", err)
            self.assertIn("removed the provider fake-", err)
            d = Path(err.strip().rsplit(" ", 1)[1])
            self.assert_gone(int((d / "port").read_text()))
            self.assertEqual([c[0] for c in api.calls if c[0] in ("POST", "DELETE")], ["POST", "POST", "DELETE"])

    def test_runs_one_after_another_each_have_their_own_provider(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        outs = []
        for _ in range(2):
            p = self.run_it(api, "--", "say", "Done.", "done")
            self.assertEqual(p.returncode, 0, p.stderr)
            outs.append(json.loads(p.stdout))
            self.pids.append(outs[-1]["pid"])
        self.assertNotEqual(outs[0]["provider"], outs[1]["provider"])
        self.assertNotEqual(outs[0]["port"], outs[1]["port"])
        runs = [c[3]["provider"] for c in api.calls if c[0] == "POST"]
        self.assertEqual(runs, [outs[0]["provider"], outs[1]["provider"]])
        bases = {c[1].rsplit("/", 1)[1]: c[3]["base_url"] for c in api.calls if c[0] == "PUT"}
        for out in outs:  # each provider on its own run's vendor
            self.assertEqual(bases[out["provider"]], f"http://127.0.0.1:{out['port']}")

    def test_a_run_over_several_targets(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        p = self.run_it(api, "--target", "desk", "--target", "box", "--", "say", "Done.", "done", target="box,web")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        run = start(api)
        # In the order given, each once; the first is the run's target, as the Runs view sends them.
        self.assertEqual(run, {"task": "Print it", "targets": ["box", "web", "desk"], "provider": out["provider"]})
        self.assertEqual((out["target"], out["targets"]), ("box", ["box", "web", "desk"]))
        self.assertEqual(out["app"], f"{api.url}/app/runs")
        p = self.run_it(api, "--", "done", target="box,,web")
        self.assertEqual(p.returncode, 2)
        self.assertIn("an empty target", p.stderr)

    def test_stop_stops_the_vendor_and_removes_the_provider(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        p = self.run_it(api, "--", "say", "Done.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        f = Path(self.home, "run.json")
        f.write_text(p.stdout)
        # The JSON, or a file holding it; a second time is safe, and says the vendor was gone already.
        for given, vendor in ((p.stdout.strip(), "stopped"), (str(f), "gone")):
            s = self.plain(api, "--stop", given)
            self.assertEqual(s.returncode, 0, s.stderr)
            self.assertEqual(json.loads(s.stdout), {"run": "ru-test", "state": "stopped", vendor: out["pid"],
                                                    "provider": out["provider"], "removed": True, "dir": out["dir"]})
        self.assert_gone(out["port"])
        self.assertEqual([c[1] for c in api.calls if c[0] == "DELETE"], [f"/api/v1/admin/providers/{out['provider']}"] * 2)
        # The run first (as the app's Stop), then its vendor and its provider.
        self.assertEqual([c[1] for c in api.calls if c[0] in ("DELETE", "POST")][1:3],
                         ["/api/v1/runs/ru-test/stop", f"/api/v1/admin/providers/{out['provider']}"])
        # A --no-run's JSON has no run: its vendor and its provider alone.
        n = self.plain(api, "--stop", json.dumps({k: v for k, v in out.items() if k != "run"}))
        self.assertEqual(n.returncode, 0, n.stderr)
        self.assertNotIn("run", json.loads(n.stdout))
        self.assertTrue(Path(out["log"]).exists())
        # A refusal is loud.
        api.delete_status = 403
        s = self.plain(api, "--stop", p.stdout)
        self.assertEqual(s.returncode, 1)
        self.assertIn(f"removing the provider {out['provider']}: 403", s.stderr)
        s = self.plain(api, "--stop", "nope")
        self.assertEqual(s.returncode, 2)
        self.assertIn("--stop takes the JSON", s.stderr)

    def test_a_run_as_a_person_on_a_signed_in_server(self):
        api = Api(exists=False, users=USERS)
        self.addCleanup(api.close)
        p = self.run_it(api, "--as", "bob", "--wait", "30", "--", "say", "Done.", "done", target="lab-ssh")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual((out["as"], out["admin"], out["url"]), ("bob@example.test", "frank@example.test", api.url))
        self.assertEqual((out["state"], out["removed"]), ("done", True))
        # Who he is, as himself; the provider, for his roles, by the admin; the run and its events, as himself.
        by = [(c[0], c[1].split("?")[0], api.who(c)) for c in api.calls]
        provider = f"/api/v1/admin/providers/{out['provider']}"
        self.assertEqual(by, [("GET", "/api/v1/me", "bob@example.test"),
                              ("GET", "/api/v1/admin/providers", "frank@example.test"),
                              ("PUT", provider, "frank@example.test"),
                              ("POST", "/api/v1/runs", "bob@example.test"),
                              ("GET", "/api/v1/runs/ru-test/events", "bob@example.test"),
                              ("GET", "/api/v1/runs/ru-test/events", "bob@example.test"),
                              ("DELETE", provider, "frank@example.test")])
        self.assertEqual(api.calls[2][3]["roles"], ["lab"])
        # As a browser's own page calls: same-origin, from the server's origin.
        self.assertTrue(all(c[2].get("sec-fetch-site") == "same-origin" and c[2].get("origin") == api.url for c in api.calls))
        self.assertEqual(api.idp_cookies, [])  # the server's cookies stay the server's

    def test_stop_signs_in_again_as_the_runs_person_and_its_admin(self):
        api = Api(exists=False, users=USERS)
        self.addCleanup(api.close)
        p = self.run_it(api, "--as", "bob@example.test", "--", "say", "Done.", "done", target="lab-ssh")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        del api.calls[:]
        env = {**{k: v for k, v in os.environ.items() if k != "SALSA_SLOT"}, "HOME": self.home}
        # No --url: the JSON names the server, and who to be there.
        s = subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--stop", p.stdout], capture_output=True, text=True,
                           env=env, timeout=60)
        self.assertEqual(s.returncode, 0, s.stderr)
        self.assertEqual(json.loads(s.stdout)["state"], "stopped")  # as its owner: another's run is 404, and would stay
        self.assertEqual([(c[0], c[1], api.who(c)) for c in api.calls],
                         [("POST", "/api/v1/runs/ru-test/stop", "bob@example.test"),
                          ("DELETE", f"/api/v1/admin/providers/{out['provider']}", "frank@example.test")])
        self.assert_gone(out["port"])
        s = self.plain(api, "--stop", p.stdout, "--as", "bob")
        self.assertEqual(s.returncode, 2)
        self.assertIn("--stop takes only", s.stderr)

    def test_an_admin_starts_a_run_of_their_own_and_admin_names_another(self):
        api = Api(exists=False, users=USERS)
        self.addCleanup(api.close)
        p = self.plain(api, "--no-run", "--as", "frank", "--", "say", "Done.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual((out["as"], out["admin"]), ("frank@example.test", "frank@example.test"))
        self.assertEqual({api.who(c) for c in api.calls}, {"frank@example.test"})
        self.assertEqual([c for c in api.calls if c[0] == "PUT"][0][3]["roles"], ["admin"])
        del api.calls[:]
        p = self.plain(api, "--no-run", "--as", "alice", "--admin", "grace", "--", "say", "Done.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual((out["as"], out["admin"]), ("alice@example.test", "grace@example.test"))
        self.assertEqual([(c[0], api.who(c)) for c in api.calls],
                         [("GET", "alice@example.test"), ("GET", "grace@example.test"), ("PUT", "grace@example.test")])
        self.assertEqual(api.calls[2][3]["roles"], ["ops", "staff"])

    def test_who_cannot_be_the_person_or_the_admin_is_refused_with_the_reason(self):
        api = Api(exists=False, users=USERS)
        self.addCleanup(api.close)

        def refused(*args: str) -> str:
            p = self.run_it(api, *args, "--", "say", "Done.", "done")
            self.assertEqual((p.returncode, p.stdout), (1, ""), p.stderr)
            self.assertEqual([c for c in api.calls if c[0] in ("PUT", "POST")], [])  # no provider, no run
            # And no vendor: nothing of it is left in the scratch directory.
            self.assertNotIn("the vendor's files", p.stderr)
            self.assertEqual(os.listdir(os.path.join(self.home, "scratch")), [])
            return p.stderr

        # A person with no role can have no provider; no such person; an admin who isn't one.
        self.assertIn("carol@example.test has no role there", refused("--as", "carol"))
        self.assertIn("the IdP refused them", refused("--as", "zed"))
        err = refused("--as", "bob", "--admin", "alice")
        self.assertIn("listing the providers as alice@example.test: 403", err)
        self.assertIn("isn't an admin there (--admin USER names one)", err)
        # A signed-in server, and nobody named: who starts the run?
        self.assertIn("this server wants a sign-in: say who starts the run, --as USER", refused())
        # --as on a server with no sign-in (--dev).
        dev = Api(exists=False)
        self.addCleanup(dev.close)
        p = self.run_it(dev, "--as", "bob", "--", "say", "Done.", "done")
        self.assertEqual((p.returncode, p.stdout), (1, ""))
        self.assertIn("--as is for a signed-in server (`just dev-login`", p.stderr)
        self.assertEqual([c[1] for c in dev.calls], ["/auth/oidc/start"])  # asked, and nothing else
        # No server at all: which one to start.
        dev.close()
        p = self.run_it(dev, "--as", "bob", "--", "say", "Done.", "done")
        self.assertEqual(p.returncode, 1)
        self.assertIn("is `just dev-login` running", p.stderr)
        p = self.run_it(api, "--admin", "frank", "--", "done")
        self.assertEqual(p.returncode, 2)
        self.assertIn("say who starts the run too, --as USER", p.stderr)

    def test_a_run_from_a_skill(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        env = {**{k: v for k, v in os.environ.items() if k != "SALSA_SLOT"}, "HOME": self.home}

        def run(*args: str) -> subprocess.CompletedProcess:
            return subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--url", api.url, *args, "--", "say", "Done.", "done"],
                                  capture_output=True, text=True, env=env, timeout=60)

        # The skill alone (its description is the task), with its inputs; a value may hold `=`.
        p = run("box", "--skill", "restart", "--input", "service=nginx", "--input", "why=a=b")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual((out["run"], out["skill"]), ("ru-test", "restart"))
        self.assertEqual(start(api),
                         {"provider": out["provider"], "target": "box", "skill": "restart",
                          "inputs": {"service": "nginx", "why": "a=b"}})
        # With the person's own words too, and no inputs.
        del api.calls[:]
        p = run("box", "Do it now", "--skill", "restart")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertEqual(start(api),
                         {"provider": out["provider"], "target": "box", "task": "Do it now", "skill": "restart"})
        for args, why in ((["box", "Do it", "--input", "a=b"], "name the skill, --skill NAME"),
                          (["box", "--skill", "restart", "--input", "a"], "--input takes NAME=VALUE"),
                          (["box", "--skill", "restart", "--input", "a=1", "--input", "a=2"], "each name once"),
                          (["--no-run", "--skill", "restart"], "or --no-run"),
                          (["box"], "give TARGET and TASK (or --skill NAME)")):
            p = run(*args)
            self.assertEqual(p.returncode, 2, args)
            self.assertIn(why, p.stderr)

    def test_providers_whose_vendors_are_gone_are_removed_first(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        with socket.socket() as s:  # a port nothing listens on: a vendor that is gone
            s.bind(("127.0.0.1", 0))
            dead = s.getsockname()[1]

        def provider(name: str, base_url: str) -> dict:
            return {"name": name, "settings": {"kind": "anthropic", "base_url": base_url, "roles": []}}

        api.providers = [provider("fake", f"http://127.0.0.1:{dead}"), provider("live", api.url),
                         provider("theirs", "https://api.anthropic.com"), provider("odd", "http://127.0.0.1:x")]
        p = self.run_it(api, "--", "say", "Done.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.pids.append(out["pid"])
        self.assertIn(f"removed the provider fake: its vendor at 127.0.0.1:{dead} is gone", p.stderr)
        # The dead one alone, before its own is set up: one that answers, or isn't this machine's, stays.
        self.assertEqual([(c[0], c[1]) for c in api.calls][:3],
                         [("GET", "/api/v1/admin/providers"), ("DELETE", "/api/v1/admin/providers/fake"),
                          ("PUT", f"/api/v1/admin/providers/{out['provider']}")])
        self.assertEqual(len([c for c in api.calls if c[0] == "DELETE"]), 1)
        # A removal the server refuses is loud, and nothing is started.
        del api.calls[:]
        api.delete_status = 403
        p = self.run_it(api, "--", "say", "Done.", "done")
        self.assertEqual((p.returncode, p.stdout), (1, ""))
        self.assertIn("removing the provider fake: 403", p.stderr)
        self.assertEqual([c for c in api.calls if c[0] in ("PUT", "POST")], [])

    def refused(self, api: Api, *args: str, target: str = "box", asked: int = 0) -> str:
        """A run agent-run refuses for its transcript: what it said. Nothing was started (no vendor,
        no provider, no run, no files), and the server was asked `asked` things."""
        del api.calls[:]
        p = self.run_it(api, *args, target=target)
        self.assertEqual((p.returncode, p.stdout), (1, ""), p.stderr)
        self.assertEqual([c for c in api.calls if c[0] != "GET"], [], p.stderr)
        self.assertEqual(len(api.calls), asked, api.calls)
        self.assertNotIn("the vendor's files", p.stderr)
        self.assertEqual(os.listdir(os.path.join(self.home, "scratch")), [])
        self.assertIn("the runner would answer with an error, which only the model would hear, so nothing is started", p.stderr)
        self.assertIn("--as-is starts the run all the same", p.stderr)
        return p.stderr

    def started(self, api: Api, *args: str, target: str = "box") -> subprocess.CompletedProcess:
        p = self.plain(api, *args) if "--no-run" in args else self.run_it(api, *args, target=target)
        self.assertEqual(p.returncode, 0, p.stderr)
        self.pids.append(json.loads(p.stdout)["pid"])
        return p

    def test_a_step_with_no_target_in_a_run_over_several_is_refused_before_anything_starts(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        # Known from the run's targets alone: the server isn't asked.
        err = self.refused(api, "--", "say", "I run it.", "shell", "printf X", "say", "Printed.", "done", target="box,desk")
        self.assertIn("agent-run: the transcript has a call the runner would answer with an error", err)
        self.assertIn("  answer 0's shell: a run over several targets takes each step's target, one of the run's targets "
                      "(box, desk): add `on TARGET` after the step\n", err)
        err = self.refused(api, "--target", "desk", "--", "shell", "a", "on", "web", "read", "f", "done")
        self.assertIn("the transcript has 2 calls", err)
        self.assertIn("answer 0's shell: its target 'web' isn't one of the run's targets (box, desk)", err)
        self.assertIn("answer 1's read_file: a run over several targets takes each step's target", err)
        # A transcript file is read as the steps' is.
        tx = Path(self.home, "t.json")
        made = subprocess.run([sys.executable, "-I", str(HERE.parents[1] / "checks/app/transcript.py"), "--out", str(tx),
                               "shell", "printf X", "done"], capture_output=True, text=True)
        self.assertEqual(made.returncode, 0, made.stderr)
        self.assertIn("answer 0's shell", self.refused(api, "--transcript", str(tx), target="box,desk"))
        # With the server's word on what each target is: a terminal's step on the desktop.
        api.targets = {"box": {"kind": "ssh", "tags": []}, "desk": {"kind": "vnc", "tags": []}}
        steps = ["--", "shell", "printf X", "on", "desk", "done"]
        err = self.refused(api, *steps, target="box,desk", asked=3)  # the providers, and the two targets
        self.assertIn("answer 0's shell: its target 'desk' isn't one of the run's SSH hosts (box)", err)
        self.assertEqual([c[1] for c in api.calls][1:], ["/api/v1/admin/targets/box", "/api/v1/admin/targets/desk"])
        # Named, the run starts; so does a wrong one that is asked for as it is, and one target's needs no name.
        p = self.started(api, "--", "shell", "printf X", "on", "box", "use_desktop", "desk", "click", "1", "1", "done", target="box,desk")
        self.assertEqual(p.stderr, "")
        self.assertEqual([c for c in api.calls if c[0] == "POST"][-1][3]["targets"], ["box", "desk"])
        p = self.started(api, "--as-is", *steps, target="box,desk")
        self.assertEqual(p.stderr, "")
        del api.calls[:]
        self.started(api, "--", "shell", "printf X", "done")
        self.assertEqual([c[1] for c in api.calls if "/targets/" in c[1]], [])  # and nothing to ask about it

    def test_an_ask_or_a_wait_that_is_none_is_refused(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        err = self.refused(api, "--", "ask_person", "password", "Type it", "done")
        self.assertIn("answer 0's ask_person: its kind 'password' is none of login, 2fa, captcha, approval, other", err)
        err = self.refused(api, "--", "shell", "a", "+", "wait_for", "the file", "with", "check_every", "1", "done")
        self.assertIn("answer 0's wait_for: a wait is its turn's only call", err)
        self.assertIn("answer 0's wait_for: its check_every 1 isn't a whole number of seconds from 2 to 86400", err)
        # For a provider alone too: the run is the app's, on this transcript.
        del api.calls[:]
        p = self.plain(api, "--no-run", "--", "ask_person", "sudo", "Type it", "done")
        self.assertEqual((p.returncode, p.stdout, api.calls), (1, "", []), p.stderr)
        self.assertIn("its kind 'sudo' is none of", p.stderr)
        # What a wait takes is the target's kind's, which the server says: an SSH host's has a command, a desktop's none.
        api.targets = {"box": {"kind": "ssh", "tags": []}, "desk": {"kind": "rdp", "tags": ["prod"]}}
        err = self.refused(api, "--", "wait_for", "the file", "done", asked=2)
        self.assertIn("answer 0's wait_for: box is an SSH host, where a wait runs a command until it exits 0", err)
        err = self.refused(api, "--", "wait_for", "the page", "with", "command", '"true"', "done", target="desk", asked=2)
        self.assertIn("answer 0's wait_for: desk is a desktop, where Salsa looks at the screen", err)
        # Over several targets, the one the wait names.
        err = self.refused(api, "--", "wait_for", "the file", "with", "command", '"true"', "done", target="box,desk")
        self.assertIn("answer 0's wait_for: a run over several targets takes each step's target", err)
        err = self.refused(api, "--", "wait_for", "the file", "on", "box", "done", target="box,desk", asked=3)
        self.assertIn("answer 0's wait_for: box is an SSH host, where a wait runs a command until it exits 0", err)
        p = self.started(api, "--", "wait_for", "the file", "with", "command", '"test -e f"', "done")
        self.assertEqual(p.stderr, "")
        p = self.started(api, "--", "wait_for", "the page", "done", target="desk")
        self.assertEqual(p.stderr, "")  # tagged prod, and no command to hold
        # A target the server doesn't describe: not known to be wrong, so the run's own answer says.
        p = self.started(api, "--", "wait_for", "the file", "done", target="other")
        self.assertEqual(p.stderr, "")
        # Not JSON, or not a transcript.
        tx = Path(self.home, "t.json")
        for text, why in (("{", "isn't JSON"), ("[]", "isn't vendor.py's")):
            tx.write_text(text)
            del api.calls[:]
            p = self.run_it(api, "--transcript", str(tx))
            self.assertEqual((p.returncode, p.stdout, api.calls), (1, "", []), p.stderr)
            self.assertIn(why, p.stderr)

    def test_a_wait_with_a_command_on_a_target_tagged_prod_is_warned_of_in_one_line(self):
        api = Api(exists=False, users=USERS)
        self.addCleanup(api.close)
        api.targets = {"prod-ssh": {"kind": "ssh", "tags": ["eu", "prod"]}, "lab-ssh": {"kind": "ssh", "tags": ["lab"]}}
        wait = ["--", "say", "I wait.", "wait_for", "the file", "with", "command", '"test -e f"', "say", "Came.", "done"]
        p = self.started(api, "--as", "alice", *wait, target="prod-ssh")
        self.assertRegex(p.stderr, r"\Aagent-run: warning: prod-ssh is tagged prod, where the built-in policy holds an agent's "
                                   r"command: answer 0's wait_for ends at its first check \(`woke`, refused: .*"
                                   r"without SALSA_DEV_TAGS=prod, `just dev-login`'s lab-ssh\n\Z")
        # The admin asked what the target is (its person may not), and the run started all the same.
        asked = [c for c in api.calls if "/admin/targets/" in c[1]]
        self.assertEqual([(c[1], api.who(c)) for c in asked], [("/api/v1/admin/targets/prod-ssh", "frank@example.test")])
        self.assertEqual(len([c for c in api.calls if c[0] == "POST"]), 1)
        # No such tag, or --as-is with one: no warning, and the warning stays.
        p = self.started(api, "--as", "bob", *wait, target="lab-ssh")
        self.assertEqual(p.stderr, "")
        p = self.started(api, "--as", "alice", "--as-is", *wait, target="prod-ssh")
        self.assertIn("warning: prod-ssh is tagged prod", p.stderr)
        # In a run over several targets, the target the wait names.
        on = ["--", "wait_for", "the file", "on", "TARGET", "with", "command", '"test -e f"', "done"]
        p = self.started(api, "--as", "alice", *[w.replace("TARGET", "prod-ssh") for w in on], target="lab-ssh,prod-ssh")
        self.assertIn("agent-run: warning: prod-ssh is tagged prod", p.stderr)
        p = self.started(api, "--as", "alice", *[w.replace("TARGET", "lab-ssh") for w in on], target="lab-ssh,prod-ssh")
        self.assertEqual(p.stderr, "")

    def test_stop_rm_removes_the_runs_files_and_only_those(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        p = self.started(api, "--", "say", "Done.", "done")
        out = json.loads(p.stdout)
        self.assertTrue(Path(out["dir"], "transcript.json").exists())
        for vendor in ("stopped", "gone"):  # a second time is safe: stopped, removed and gone already
            s = self.plain(api, "--stop", p.stdout, "--rm")
            self.assertEqual(s.returncode, 0, s.stderr)
            self.assertEqual(json.loads(s.stdout), {"run": "ru-test", "state": "stopped", "files": "removed", vendor: out["pid"],
                                                    "provider": out["provider"], "removed": True, "dir": out["dir"]})
            self.assertFalse(Path(out["dir"]).exists())
        self.assert_gone(out["port"])
        self.assertEqual(os.listdir(os.path.join(self.home, "scratch")), [])
        # Whatever the JSON names, only a directory agent-run made is removed.
        mine = Path(self.home, "scratch", "notes")
        mine.mkdir()
        (mine / "err").write_text("mine")
        named = Path(self.home, "scratch", "agent-run-abcdefgh")  # its name, and none of its files
        named.mkdir()
        link = Path(self.home, "scratch", "agent-run-12345678")
        link.symlink_to(mine)
        for d in (mine, named, link, Path(self.home)):
            s = self.plain(api, "--stop", json.dumps({**out, "dir": str(d)}), "--rm")
            self.assertEqual((s.returncode, s.stdout), (1, ""), d)
            self.assertIn(f"--rm: {d} isn't a directory agent-run made", s.stderr)
            self.assertTrue(d.exists())
        self.assertEqual((mine / "err").read_text(), "mine")
        # A stop that fails still stops the vendor and removes the files (what it was asked to),
        # says what failed, and exits 1.
        p = self.started(api, "--", "say", "Done.", "done")
        out = json.loads(p.stdout)
        api.delete_status = 403
        s = self.plain(api, "--stop", p.stdout, "--rm")
        self.assertEqual((s.returncode, s.stdout), (1, ""))
        self.assertIn(f"removing the provider {out['provider']}: 403", s.stderr)
        self.assertIn(f"the vendor (pid {out['pid']}) is stopped and its files removed", s.stderr)
        self.assertFalse(Path(out["dir"]).exists())
        # Again, while the server still refuses: the vendor was gone already, and it says so.
        s = self.plain(api, "--stop", p.stdout, "--rm")
        self.assertEqual((s.returncode, s.stdout), (1, ""))
        self.assertIn(f"the vendor (pid {out['pid']}) is gone already and its files removed", s.stderr)
        self.assert_gone(out["port"])
        # --rm is --stop's.
        p = self.run_it(api, "--rm", "--", "done")
        self.assertEqual(p.returncode, 2)
        self.assertIn("--rm removes a stopped run's files: with --stop JSON", p.stderr)

    def test_stop_with_the_json_alone_goes_to_the_runs_server_and_always_stops_the_vendor(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        p = self.started(api, "--", "say", "Done.", "done")  # with --url, and no --as
        out = json.loads(p.stdout)
        # The run's stop fails (500): the vendor is stopped all the same, the provider removed, and it exits 1.
        api.stop_status = 500
        s = self.bare("--stop", p.stdout)
        self.assertEqual((s.returncode, s.stdout), (1, ""), s.stderr)
        self.assertIn("stopping the run ru-test: 500", s.stderr)
        self.assert_gone(out["port"])
        self.assertEqual([(c[0], c[1]) for c in api.calls[-2:]],
                         [("POST", "/api/v1/runs/ru-test/stop"), ("DELETE", f"/api/v1/admin/providers/{out['provider']}")])
        # Again once the server answers: no --url, the JSON's server.
        api.stop_status = 200
        s = self.bare("--stop", p.stdout)
        self.assertEqual(s.returncode, 0, s.stderr)
        self.assertEqual(json.loads(s.stdout)["state"], "stopped")
        # No server at all: the vendor still goes.
        p = self.started(api, "--no-run", "--", "say", "Done.", "done")
        out = json.loads(p.stdout)
        api.close()
        s = self.bare("--stop", p.stdout, "--rm")
        self.assertEqual(s.returncode, 1)
        self.assertIn(f"is `just dev-ssh` running, on {api.url}?", s.stderr)
        self.assert_gone(out["port"])
        self.assertFalse(Path(out["dir"]).exists())

    def test_stop_never_signals_a_pid_that_is_no_longer_its_vendor(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        p = self.started(api, "--no-run", "--", "say", "Done.", "done")
        out = json.loads(p.stdout)
        other = subprocess.Popen(["sleep", "60"], start_new_session=True)  # what the pid is now someone else's
        self.addCleanup(other.kill)
        s = self.plain(api, "--stop", json.dumps({**out, "pid": other.pid}))
        self.assertEqual(s.returncode, 0, s.stderr)
        self.assertIsNone(other.poll())
        self.assertEqual(self.plain(api, "--stop", p.stdout).returncode, 0)
        self.assert_gone(out["port"])

    def test_stop_all_stops_the_vendors_this_slots_runs_left(self):
        api = Api(exists=False)
        self.addCleanup(api.close)
        left = [json.loads(self.started(api, *args, "--", "say", "Done.", "done").stdout) for args in ((), ("--no-run",))]
        stopped = json.loads(self.started(api, "--", "say", "Done.", "done").stdout)
        self.assertEqual(self.plain(api, "--stop", json.dumps(stopped)).returncode, 0)
        # Another slot's run, which this slot's --stop-all leaves alone.
        env = {**os.environ, "HOME": self.home, "SALSA_SLOT": "7"}
        q = subprocess.run([sys.executable, "-I", str(AGENT_RUN), "--no-run", "--url", api.url, "--", "done"],
                           capture_output=True, text=True, env=env, timeout=60)
        self.assertEqual(q.returncode, 0, q.stderr)
        theirs = json.loads(q.stdout)
        self.pids.append(theirs["pid"])
        self.assertTrue(os.path.basename(theirs["dir"]).startswith("slot7-agent-run-"))
        s = self.bare("--stop-all")
        self.assertEqual(s.returncode, 0, s.stderr)
        self.assertEqual(json.loads(s.stdout), {"stopped": sorted(({"pid": o["pid"], "dir": o["dir"]} for o in left),
                                                                  key=lambda x: x["dir"]), "dirs": 3})
        for o in left:
            self.assert_gone(o["port"])
            self.assertTrue(Path(o["dir"]).is_dir())  # its files stay: --rm removes them
        # A second time is safe; with --rm the directories go, and only this slot's.
        s = self.bare("--stop-all", "--rm")
        self.assertEqual(s.returncode, 0, s.stderr)
        self.assertEqual(json.loads(s.stdout), {"stopped": [], "dirs": 3, "removed": 3})
        self.assertEqual(os.listdir(os.path.join(self.home, "scratch")), [os.path.basename(theirs["dir"])])
        # Theirs still answers (its GET is 404).
        with self.assertRaises(urllib.error.HTTPError):
            urllib.request.urlopen(f"http://127.0.0.1:{theirs['port']}/", timeout=5)
        s = self.bare("--stop-all", "--url", api.url)
        self.assertEqual(s.returncode, 2)
        self.assertIn("--stop-all takes only --rm", s.stderr)

    def test_bad_steps_and_no_server(self):
        api = Api()
        self.addCleanup(api.close)
        p = self.run_it(api, "--", "nope")
        self.assertEqual(p.returncode, 1)
        self.assertIn("no step 'nope'", p.stderr)
        self.assertEqual(api.calls, [])
        self.assertEqual(os.listdir(os.path.join(self.home, "scratch")), [])  # nothing ran: nothing is kept
        api.close()
        p = self.run_it(api, "--", "done")
        self.assertEqual(p.returncode, 1)
        self.assertIn("is `just dev-ssh` running", p.stderr)
        p = self.run_it(api)
        self.assertEqual(p.returncode, 2)
        self.assertIn("give the transcript", p.stderr)
        p = self.run_it(api, "--no-run", "--", "done")
        self.assertEqual(p.returncode, 2)
        self.assertIn("or --no-run", p.stderr)
        p = self.plain(api, "--stop", "{}", "--", "done")
        self.assertEqual(p.returncode, 2)
        self.assertIn("--stop takes only", p.stderr)


class TheReadmesExamples(unittest.TestCase):
    """Every agent-run the README shows, in a code block or in its words, is one agent-run starts:
    no call of its transcript is one the runner answers with an error (`faults`), on `just
    dev-ssh`'s targets as they are. A README that shows a refused call as the way, or the
    way as refused, fails here."""

    README = HERE / "README.md"
    # `just dev-ssh`'s targets and the lab's that the README names: whether each is a desktop.
    DESKTOP = {"dev-ssh": False, "prod-ssh": False, "lab-ssh": False, "dev-vnc": True, "dev-vnc-tiger": True}

    def invocations(self) -> list[str]:
        """Each `$H/agent-run …` with steps: a code block's line (its `\\` lines joined), or a
        span in backticks in the words (its lines joined)."""
        text = self.README.read_text(encoding="utf-8")
        out = []
        for n, block in enumerate(text.split("```")):
            if n % 2:  # a code block
                for line in block.replace("\\\n", " ").splitlines():
                    i = line.find("$H/agent-run ")
                    if i >= 0:
                        out.append(line[i:])
            else:
                out += [span for span in re.findall(r"`([^`]*)`", block.replace("\n", " ")) if span.startswith("$H/agent-run ")]
        return [o for o in out if " -- " in o]

    def test_each_is_one_the_runner_would_take(self):
        import importlib.util
        import shlex
        spec = importlib.util.spec_from_file_location("salsa_transcript", HERE.parents[1] / "checks/app/transcript.py")
        T = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(T)
        seen = self.invocations()
        self.assertGreaterEqual(len(seen), 10, seen)
        self.assertTrue(any(" wait_for " in o and "," in o.split()[1] for o in seen), "no wait over several targets")
        for line in seen:
            with self.subTest(line=line):
                words = shlex.split(line, comments=True)[1:]
                if words and words[-1].endswith(")"):
                    words[-1] = words[-1][:-1]  # the end of `X=$(…)`
                if "--as-is" in words:
                    continue
                cut = words.index("--")
                options, steps = words[:cut], words[cut + 1:]
                targets = []
                if options and not options[0].startswith("-"):
                    targets = options[0].split(",")
                if "--target" in options:
                    targets = options[options.index("--target") + 1].split(",")
                vendor = options[options.index("--vendor") + 1] if "--vendor" in options else "anthropic"
                doc = T.build(steps, vendor)
                self.assertEqual(T.faults(doc, [(t, self.DESKTOP.get(t)) for t in targets]), [])


if __name__ == "__main__":
    unittest.main()
