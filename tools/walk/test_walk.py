"""Tests of tools/walk/walk that need no browser: `python3 -m unittest discover -s tools/walk`
(the check browsers.unit). The record's table, the capabilities, the typed command, the WebDriver
client against a fake server, a walk stopped part-way, and that every test id the walk clicks or
reads is one the app has."""
from __future__ import annotations

import argparse
import contextlib
import importlib.machinery
import io
import importlib.util
import json
import os
import random
import re
import signal
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest
from unittest import mock
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def load(name: str = "walk"):
    loader = importlib.machinery.SourceFileLoader(name, str(HERE / name))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


walk = load()


def until(what: str, fn, timeout: float = 20):
    end = time.monotonic() + timeout
    while not (v := fn()):
        if time.monotonic() > end:
            raise AssertionError(f"{what}: not within {timeout} s")
        time.sleep(0.05)
    return v


def gone(pid: int) -> bool:
    try:
        os.kill(pid, 0)
        return False
    except ProcessLookupError:
        return True


def record(browser: str, failed: dict[str, str] | None = None, paths: dict | None = None) -> dict:
    failed = failed or {}
    return {
        "browser": browser, "browser_name": browser.title(), "browser_version": "1.2", "system": "Windows Server 2025",
        "steps": [{"step": k, "ok": k not in failed, "detail": failed.get(k, "")} for k in walk.STEPS],
        "paths": paths or {},
    }


class Pure(unittest.TestCase):
    def test_capabilities_name_the_real_browser_and_trust_only_real_certificates(self):
        names = {b: walk.capabilities(b)["capabilities"]["alwaysMatch"]["browserName"] for b in walk.BROWSERS}
        self.assertEqual(names, {"chrome": "chrome", "edge": "MicrosoftEdge", "firefox": "firefox", "safari": "safari", "chromium": "chromium"})
        self.assertEqual(set(walk.NAMES), set(walk.BROWSERS))
        for b in walk.BROWSERS:
            self.assertIs(walk.capabilities(b)["capabilities"]["alwaysMatch"]["acceptInsecureCerts"], False)

    def test_the_typed_command_prints_what_its_echo_does_not_show(self):
        command, want = walk.marker(random.Random(7))
        a, b = map(int, re.fullmatch(r"echo walk-\$\(\((\d+)\+(\d+)\)\)", command).groups())
        self.assertEqual(want, f"walk-{a + b}")
        self.assertNotIn(want, command)

    def test_the_table_has_a_column_per_browser_a_row_per_step_and_a_note_per_failure(self):
        paths = {"ssh": {"transport": "webtransport"},
                 "rdp": {"transport": "wss", "egress": "v", "mode": {"h264": True, "webgl2": False, "wasm": True}}}
        out = walk.table([record("chrome", paths=paths), record("firefox", {"agent": "the join hung"})])
        lines = out.splitlines()
        self.assertEqual(lines[0], "| Step | Chrome 1.2<br>Windows Server 2025 | Firefox 1.2<br>Windows Server 2025 |")
        self.assertIn("| Agent: direct it, take over, hand back | ✓ | ✗ [1] |", lines)
        self.assertIn("| SSH's path | WebTransport | — |", lines)
        self.assertIn("| RDP's path | WSS · V (WebCodecs H.264, Canvas2D) | — |", lines)
        self.assertIn("| Passed | 11 of 11 | 10 of 11 |", lines)
        self.assertEqual(lines[-1], "1. Firefox, Agent: direct it, take over, hand back: the join hung")
        self.assertEqual(len([l for l in lines if l.startswith("| ") and "path" not in l]), 2 + len(walk.STEPS))

    def test_a_forced_transport_is_in_its_columns_head(self):
        r = record("safari")
        r["transport"] = "webtransport"
        self.assertEqual(walk.table([record("chrome"), r]).splitlines()[0],
                         "| Step | Chrome 1.2<br>Windows Server 2025 | Safari 1.2<br>Windows Server 2025<br>`?transport=webtransport` |")

    def test_a_step_not_run_says_so(self):
        r = record("edge")
        r["steps"] = r["steps"][:1]
        self.assertIn("| Agent: direct it, take over, hand back | not run |", walk.table([r]))

    def test_a_skipped_step_says_why_and_is_no_failure(self):
        r = record("firefox", {"agent": "the join hung"})
        r["steps"] = [s for s in r["steps"] if s["step"] not in ("rdp", "fullscreen")]
        r["skipped"] = {"rdp": "no WebGL2 here", "fullscreen": "no WebGL2 here"}
        lines = walk.table([record("chrome"), r]).splitlines()
        self.assertIn("| RDP: open, type, paste | ✓ | skipped [1] |", lines)
        self.assertIn("| Full screen and back (RDP) | ✓ | skipped [2] |", lines)
        self.assertIn("| Agent: direct it, take over, hand back | ✓ | ✗ [3] |", lines)
        self.assertIn("| Passed | 11 of 11 | 8 of 9 |", lines)
        self.assertIn("1. Firefox, RDP: open, type, paste: skipped: no WebGL2 here", lines)
        self.assertEqual(walk.summary_of(r), (8, 9))


class Table(unittest.TestCase):
    def table(self, *argv: str) -> str:
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(walk.main(["table", *argv]), 0)
        return out.getvalue()

    def test_the_docs_record_makes_the_docs_table(self):
        # docs/reports/browser-matrix.json is a list of records: what the next browser's run adds to.
        out = self.table(str(ROOT / "docs/reports/browser-matrix.json"))
        self.assertIn(out, (ROOT / "docs/reports/browser-matrix.md").read_text())

    def test_a_list_and_a_record_make_one_table_and_one_list(self):
        with tempfile.TemporaryDirectory() as d:
            both, one, combined = Path(d, "both.json"), Path(d, "safari.json"), Path(d, "all.json")
            both.write_text(json.dumps([record("chrome"), record("firefox")]))
            one.write_text(json.dumps(record("safari", {"paste": "no paste"})))
            out = self.table(str(both), str(one), "--combined", str(combined))
            self.assertTrue(out.startswith("| Step | Chrome 1.2<br>Windows Server 2025 | Firefox 1.2<br>Windows Server 2025 | Safari 1.2"))
            self.assertEqual([r["browser"] for r in json.loads(combined.read_text())], ["chrome", "firefox", "safari"])
            # The list written is read back as it was given.
            self.assertEqual(self.table(str(combined)), out)
            # Safari walked again, added to the combined file: its column replaced, in its place.
            one.write_text(json.dumps(record("safari")))
            again = self.table(str(combined), str(one), "--combined", str(combined))
            self.assertEqual([r["browser"] for r in json.loads(combined.read_text())], ["chrome", "firefox", "safari"])
            self.assertNotIn("no paste", again)
            self.assertEqual(again.splitlines()[0].count("Safari"), 1)

    def test_a_file_that_is_no_record_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "x.json").write_text('{"value": 1}')
            with self.assertRaises(SystemExit) as e:
                walk.main(["table", str(Path(d, "x.json"))])
            self.assertIn("not a walk's record", str(e.exception.code))


class Arguments(unittest.TestCase):
    RUN = ["run", "--server", "https://s", "--webdriver", "http://127.0.0.1:1", "--browser", "chrome",
           "--user", "a@example.test", "--password-file", "/nonexistent"]

    def test_a_misnamed_step_is_refused_before_a_browser_starts(self):
        # Else it would run nothing, and "0 of 0 passed" exits 0.
        for steps in ("sign-in", "sign_in,agnet", ","):
            with self.subTest(steps=steps), self.assertRaises(SystemExit) as e, contextlib.redirect_stderr(io.StringIO()):
                walk.main(self.RUN + ["--steps", steps])
            self.assertEqual(e.exception.code, 2)


    def test_a_skip_names_a_step_and_says_why(self):
        for skip in ("sign-in=no such step", "rdp", "rdp= "):
            with contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit) as e:
                walk.main(["run", "--server", "https://s", "--webdriver", "http://127.0.0.1:1", "--browser", "firefox",
                           "--user", "a@example.test", "--password-file", "/nonexistent", "--skip", skip])
            self.assertEqual(e.exception.code, 2)
            self.assertIn("--skip:", err.getvalue())


class StubPage:
    """A page whose fields never take what is typed."""
    def js(self, script, *args):
        return {walk.ELEMENT: "e1"} if script == walk.FIND else ""

    def click_el(self, el): pass
    def keys(self, *seq): pass
    def send(self, el, text): pass


class Steps(unittest.TestCase):
    def walk(self, **more):
        a = argparse.Namespace(server="https://s", browser="chrome", out=None, **more)
        return walk.Walk(a, StubPage())

    def test_a_skipped_step_is_not_run_and_the_rest_are(self):
        w = self.walk(skip=["rdp=no WebGL2 here: none = at all"])
        ran = []
        w.step = lambda key, fn: ran.append(key) or True
        w.run(["sign_in", "rdp", "agent"])
        self.assertEqual(ran, ["sign_in", "agent"])
        self.assertEqual(w.skipped, {"rdp": "no WebGL2 here: none = at all"})

    def test_a_browser_gone_under_a_step_ends_the_walk_at_once_and_says_so(self):
        # Safari's networking process crashed under the SSH step: every call after is refused.
        class Gone(StubPage):
            calls = 0
            def js(self, script, *args):
                Gone.calls += 1
                raise walk.WebDriverError("invalid session id", "")
            def screenshot(self):
                raise AssertionError("no screenshot of a browser that is gone")
        w = walk.Walk(argparse.Namespace(server="https://s", browser="safari", out="/nonexistent/r.json", ssh="s", vnc="v", rdp="r"), Gone())
        w.step("sign_in", lambda: "as someone")
        t0 = time.monotonic()
        w.run(["ssh", "copy", "vnc"])
        self.assertLess(time.monotonic() - t0, 5, "it waited on a browser that is gone")
        self.assertEqual([s["step"] for s in w.steps], ["sign_in", "ssh"])
        self.assertFalse(w.steps[1]["ok"])
        self.assertIn("session ended under the step", w.steps[1]["detail"])
        self.assertTrue(w.lost)
        self.assertEqual(walk.server_version(w), {})

    def test_a_wait_looks_again_soon_then_every_quarter_second_until_its_deadline(self):
        w = self.walk()
        now, slept = [100.0], []

        def sleep(seconds: float) -> None:
            slept.append(seconds)
            now[0] += seconds

        with mock.patch.object(walk, "time", argparse.Namespace(monotonic=lambda: now[0], sleep=sleep)):
            # There at the first look: no sleep at all.
            self.assertEqual(w.wait("it", lambda: "there"), "there")
            self.assertEqual(slept, [])
            # There at the eighth: the looks before it are close together, then a quarter-second apart.
            answers = iter([None, 0, "", False, [], None, None, {"element": 1}])
            self.assertEqual(w.wait("it", lambda: next(answers)), {"element": 1})
            self.assertEqual(slept, [0.02, 0.04, 0.08, 0.16, 0.25, 0.25, 0.25])
            # An error of the driver's is waited through like an answer that isn't true.
            slept.clear()
            answers = iter([walk.WebDriverError("stale element reference", ""), True])

            def stale():
                answer = next(answers)
                if isinstance(answer, Exception):
                    raise answer
                return answer

            self.assertIs(w.wait("it", stale), True)
            self.assertEqual(slept, [0.02])
            # Never there: the step fails once its deadline has passed, not before, with the last answer.
            slept.clear()
            start, looks = now[0], []
            with self.assertRaises(walk.StepFailed) as e:
                w.wait("the thing", lambda: looks.append(now[0]) or "", timeout=2)
            self.assertEqual(str(e.exception), "the thing: not within 2 s (last: )")
            self.assertEqual(slept, [0.02, 0.04, 0.08, 0.16, *[0.25] * 7])
            self.assertLess(looks[-2] - start, 2)
            self.assertGreater(looks[-1] - start, 2)
            self.assertEqual(now[0], looks[-1], "it slept after its deadline")

    def test_a_desktop_is_shown_well_when_its_details_have_a_picture_and_it_says_no_error(self):
        class Page(StubPage):
            error = None
            def js(self, script, *args):
                if "app-session-error" in args[0]:
                    return self.error
                return {"transport": "WebSocket", "egress": "Passthrough", "display": "1024 × 768"}[args[0].split("app-details-")[1][:-2]]
        page = Page()
        w = walk.Walk(argparse.Namespace(server="https://s", browser="firefox", out=None), page)
        self.assertEqual(w.desktop_shown_well("app-panel-r"), "Details: WebSocket, Passthrough, 1024 × 768")
        page.error = "The desktop can't be shown in this browser."
        with self.assertRaises(walk.StepFailed) as e:
            w.desktop_shown_well("app-panel-r")
        self.assertIn("can't be shown in this browser", str(e.exception))

    def test_a_drag_is_a_press_held_as_it_moves_then_a_release(self):
        # Firefox sends the move to the drag's start first, button up; a click of before the drag
        # can reach the hook after the walk looked (Chromium, under load).
        for left in ([1, 1, 1, 0], [0, 1, 1, 1, 0], [0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0],
                     [1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0]):
            self.assertTrue(walk.dragged(left), left)
        # A click, a move with too little held, the button let go part-way, never released, nothing.
        for left in ([1, 0], [0, 1, 1, 0], [1, 1, 1, 0, 0, 0], [1, 1, 1, 0, 1, 0], [1, 1, 1], [0, 0, 0, 0], []):
            self.assertFalse(walk.dragged(left), left)

    def test_a_forced_transport_loads_the_app_again_with_it_after_the_sign_in(self):
        # The provider sends the browser back to the bare /app/, which would race the transports.
        class Typed(StubPage):
            went: list = []
            typed = ""
            def goto(self, url): self.went.append(url)
            def type_text(self, text): self.typed = text
            def js(self, script, *args):
                return self.typed if script == "return arguments[0].value" else super().js(script, *args)
        with tempfile.NamedTemporaryFile("w", suffix=".pw") as pw:
            pw.write("pw\n")
            pw.flush()
            for transport, want in ((None, ["https://s/app/"]), ("webtransport", ["https://s/app/", "https://s/app/?transport=webtransport"])):
                with self.subTest(transport=transport):
                    w = walk.Walk(argparse.Namespace(server="https://s/", browser="safari", out=None, user="pw",
                                                     password_file=pw.name, transport=transport), Typed())
                    Typed.went = []
                    w.click = w.text_is = lambda *a, **k: None
                    detail = w.sign_in()
                    self.assertEqual(Typed.went, want)
                    self.assertEqual(detail.endswith("?transport=webtransport"), transport is not None)

    def test_a_reload_keeps_a_forced_transport_for_the_steps_after_it(self):
        # admin_roles reloads its page; the agent step's sessions come after, on what that load read.
        class At(StubPage):
            def __init__(self, url): self.url, self.went = url, []
            def current_url(self): return self.url
            def goto(self, url): self.went.append(url)
        for transport, at, want in (
                (None, "https://s/app/admin/users/u1", "https://s/app/admin/users/u1"),
                ("wss", "https://s/app/admin/users/u1", "https://s/app/admin/users/u1?transport=wss"),
                ("webtransport", "https://s/app/admin/users?q=fr&transport=wss", "https://s/app/admin/users?q=fr&transport=webtransport")):
            with self.subTest(transport=transport, at=at):
                page = At(at)
                walk.Walk(argparse.Namespace(server="https://s", browser="chrome", out=None, transport=transport), page).reload()
                self.assertEqual(page.went, [want])

    def test_a_field_that_did_not_take_a_secret_does_not_name_it(self):
        with self.assertRaises(walk.StepFailed) as e:
            self.walk().fill("#key", "sk-ant-not-for-the-record", secret=True, timeout=0)
        self.assertNotIn("sk-ant-not-for-the-record", str(e.exception))
        with self.assertRaises(walk.StepFailed) as e:
            self.walk().fill("#name", "walk", timeout=0)
        self.assertIn("'walk'", str(e.exception))


class FakeDriver(BaseHTTPRequestHandler):
    """A WebDriver server that wants its own Host header, as geckodriver does. A navigation waits
    for `release`, so that a walk can be stopped in the middle of a step."""
    calls: list = []
    release = threading.Event()

    def log_message(self, *_):
        pass

    def answer(self, status: int, value) -> None:
        body = json.dumps({"value": value}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):  # a walk stopped mid-request
            self.wfile.write(body)

    def handle_any(self, method: str) -> None:
        size = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(size)) if size else None
        FakeDriver.calls.append((method, self.path, body))
        if self.headers["Host"] != "127.0.0.1:4446":
            return self.answer(500, {"error": "unknown error", "message": f"Invalid Host header {self.headers['Host']}"})
        if self.path == "/session":
            return self.answer(200, {"sessionId": "s1", "capabilities": {"browserVersion": "161.0"}})
        if self.path.endswith("/execute/sync") and body["script"] == "throw":
            return self.answer(500, {"error": "javascript error", "message": "boom"})
        if self.path == "/session/s1/element/in-shadow/click":  # safaridriver, on an element in a shadow root
            return self.answer(400, {"error": "click intercepted", "message": ""})
        if self.path.endswith("/execute/sync") and body["script"] == walk.SHADOW_HIT:
            return self.answer(200, [10.5, 20.5] if body["args"][0][walk.ELEMENT] == "in-shadow" else None)
        if self.path == "/session/s1/element/covered/click":
            return self.answer(400, {"error": "click intercepted", "message": "covered"})
        if self.path == "/session/old":
            return self.answer(404, {"error": "invalid session id", "message": "gone"})
        if self.path.endswith("/url"):
            FakeDriver.release.wait(30)
        if self.path.endswith("/window/rect"):
            return self.answer(200, {"width": 1280, "height": 900})
        return self.answer(200, None)

    def do_POST(self):
        self.handle_any("POST")

    def do_GET(self):
        self.handle_any("GET")

    def do_DELETE(self):
        self.handle_any("DELETE")


class Client(unittest.TestCase):
    def setUp(self):
        FakeDriver.calls = []
        FakeDriver.release.clear()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), FakeDriver)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"

    def tearDown(self):
        FakeDriver.release.set()
        self.server.shutdown()
        self.server.server_close()

    def test_a_session_a_walk_before_left_is_ended_first_and_its_file_goes_with_the_session(self):
        with tempfile.TemporaryDirectory() as tmp:
            sf = Path(tmp, "firefox.session")
            dead = subprocess.Popen([sys.executable, "-c", ""])
            dead.wait()
            sf.write_text(f"old {dead.pid}\n")
            d = walk.Driver(self.url, "127.0.0.1:4446", sf)
            with contextlib.redirect_stderr(io.StringIO()):
                d.start("firefox")
            self.assertEqual([c[:2] for c in FakeDriver.calls[:2]], [("DELETE", "/session/old"), ("POST", "/session")])
            self.assertEqual(sf.read_text().split(), ["s1", str(os.getpid())])
            d.quit()
            self.assertFalse(sf.exists())

    def test_a_session_a_running_walk_holds_is_not_ended_by_a_second(self):
        with tempfile.TemporaryDirectory() as tmp:
            sf = Path(tmp, "firefox.session")
            with subprocess.Popen(["sleep", "30"]) as running:
                sf.write_text(f"theirs {running.pid}\n")
                with self.assertRaises(SystemExit) as e:
                    walk.Driver(self.url, "127.0.0.1:4446", sf).start("firefox")
                running.kill()
            self.assertIn(f"another walk (pid {running.pid})", str(e.exception.code))
            self.assertEqual(FakeDriver.calls, [])
            self.assertTrue(sf.exists())

    def test_a_walk_stopped_by_sigterm_ends_its_browser_session(self):
        # geckodriver allows one session: one left open refuses every later walk.
        with tempfile.TemporaryDirectory() as tmp:
            pw, sf = Path(tmp, "pw"), Path(tmp, "firefox.session")
            pw.write_text("secret")
            p = subprocess.Popen([sys.executable, "-I", str(HERE / "walk"), "run", "--server", "https://salsa.invalid",
                                  "--webdriver", self.url, "--webdriver-host", "127.0.0.1:4446", "--browser", "firefox",
                                  "--user", "a@example.test", "--password-file", str(pw), "--session-file", str(sf),
                                  "--steps", "sign_in", "--out", str(Path(tmp, "r.json"))],
                                 stderr=subprocess.PIPE, text=True)
            try:
                until("the walk's first step", lambda: any(c[1] == "/session/s1/url" for c in FakeDriver.calls))
                self.assertEqual(sf.read_text().split(), ["s1", str(p.pid)])
                p.send_signal(signal.SIGTERM)
                _, err = p.communicate(timeout=30)
            finally:
                p.kill()
            self.assertEqual(p.returncode, 128 + signal.SIGTERM, err)
            self.assertIn(("DELETE", "/session/s1"), [c[:2] for c in FakeDriver.calls], err)
            self.assertFalse(sf.exists())
            self.assertIn("stopped (SIGTERM)", err)
            self.assertNotIn("Traceback", err)

    def test_a_session_through_a_tunnel_sends_the_drivers_own_host(self):
        d = walk.Driver(self.url, "127.0.0.1:4446")
        caps = d.start("firefox")
        self.assertEqual((d.sid, caps["browserVersion"]), ("s1", "161.0"))
        with self.assertRaises(walk.WebDriverError) as e:
            d.js("throw")
        self.assertEqual(e.exception.error, "javascript error")
        d.quit()
        self.assertEqual(FakeDriver.calls[-1][:2], ("DELETE", "/session/s1"))

    def test_without_the_host_the_drivers_refusal_is_the_error(self):
        with self.assertRaises(walk.WebDriverError) as e:
            walk.Driver(self.url).start("firefox")
        self.assertIn("Invalid Host header", str(e.exception))

    def test_safaris_refused_click_in_a_shadow_root_is_a_mouse_click_there(self):
        d = walk.Driver(self.url, "127.0.0.1:4446")
        d.sid = "s1"
        d.click_el({walk.ELEMENT: "in-shadow"})
        acts = FakeDriver.calls[-2][2]["actions"][0]["actions"]
        self.assertEqual(FakeDriver.calls[-2][1], "/session/s1/actions")
        self.assertEqual([(a["type"], a.get("x"), a.get("y")) for a in acts],
                         [("pointerMove", 10, 20), ("pointerDown", None, None), ("pointerUp", None, None)])
        # Covered for real: W3C's error, which the walk's click waits out.
        with self.assertRaises(walk.WebDriverError) as e:
            d.click_el({walk.ELEMENT: "covered"})
        self.assertEqual((e.exception.error, e.exception.message), ("element click intercepted", "covered"))

    def test_a_chord_holds_its_modifiers_and_releases_them_in_reverse(self):
        d = walk.Driver(self.url, "127.0.0.1:4446")
        d.sid = "s1"
        d.keys("Control+Alt+Shift+Enter")
        acts = FakeDriver.calls[0][2]["actions"][0]["actions"]
        k = walk.KEY
        self.assertEqual([(a["type"], a["value"]) for a in acts], [
            ("keyDown", k["Control"]), ("keyDown", k["Alt"]), ("keyDown", k["Shift"]), ("keyDown", k["Enter"]),
            ("keyUp", k["Enter"]), ("keyUp", k["Shift"]), ("keyUp", k["Alt"]), ("keyUp", k["Control"])])
        # The main Enter (code "Enter"), which the escape chord names: \ue007 is the keypad's.
        self.assertEqual(k["Enter"], "\ue006")
        # A lone "+" is a key, not a chord.
        d.keys("+")
        self.assertEqual([a["value"] for a in FakeDriver.calls[-2][2]["actions"][0]["actions"]], ["+", "+"])


def form_ids(source: str) -> set[str]:
    """The test ids of the forms a page of the app makes with admin/form.tsx: `useForm('ID', …)`'s
    fields are ID-NAME for each `form.field('NAME', …)` and `form.select('NAME', …)`, its dialog
    ID-dialog, and its submit the `buttons` head (else ID) with -save or -submit."""
    ids = re.findall(r"useForm\(\s*'([a-z0-9-]+)'", source)
    names = re.findall(r"form\.(?:field|select)\(\s*'([a-z0-9-]+)'", source)
    if "<FormDialog" in source:
        names.append("dialog")
    heads = re.findall(r'buttons="([a-z0-9-]+)"', source) or ids
    send = "save" if 'send="save"' in source else "submit"
    return {f"{i}-{n}" for i in ids for n in names} | {f"{h}-{send}" for h in heads if ids}


class TheApp(unittest.TestCase):
    def test_a_form_s_test_ids_are_its_fields_alone(self):
        page = """const form = useForm('app-x-edit', { key: '' });
            <FormDialog form={form} buttons="app-x" send="save">{form.field('key', t('x.key'))}"""
        self.assertEqual(form_ids(page), {"app-x-edit-key", "app-x-edit-dialog", "app-x-save"})
        self.assertEqual(form_ids("form.field('key', 'Key')"), set())

    def test_every_test_id_the_walk_uses_is_in_the_app(self):
        source = (HERE / "walk").read_text()
        # tid("…"), and tid('…') inside an f-string.
        ids = set(re.findall(r'tid\(\s*["\']([a-z0-9-]+)["\']\s*\)', source))
        prefixes = set(re.findall(r'tid\(f"([a-z0-9-]+-)\{', source))
        self.assertIn("app-session-desktop", ids)
        self.assertIn("salsa-target-", prefixes)
        self.assertGreater(len(ids), 30)
        # The app's own, and @salsa/elements' (its lists are <salsa-targets>, <salsa-recordings>).
        files = [p.read_text() for d in ("web/app/src", "web/packages/elements/src")
                 for p in (ROOT / d).rglob("*.ts*") if not p.name.endswith(".test.ts")]
        app = "\n".join(files)
        quoted = set(re.findall(r"""['"`]([a-z][a-z0-9-]*)['"`]""", app)) | {i for f in files for i in form_ids(f)}
        built = set(re.findall(r"`([a-z][a-z0-9-]*-)\$\{", app))
        # An id is there whole and quoted, or the app builds it: `app-agents-nav-${id}` makes
        # app-agents-nav-providers. The start is two parts or more: `app-${x}` would make any id.
        # (Matching a substring, app-target, gone, was found inside app-targets-picker.)
        def there(i: str) -> bool:
            parts = i.split("-")
            return i in quoted or any("-".join(parts[:n]) + "-" in built for n in range(2, len(parts)))
        def prefix_there(p: str) -> bool:
            return p in built or any(q.startswith(p) for q in quoted)
        missing = sorted([i for i in ids if not there(i)] + [p + "{" for p in prefixes if not prefix_there(p)])
        self.assertEqual(missing, [], "test ids the walk uses that web/app/src and web/packages/elements/src no longer have")


if __name__ == "__main__":
    unittest.main()
