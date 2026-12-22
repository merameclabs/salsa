"""The test of driver.mjs, the WebDriver server over the harness's browsers, and of the walk's page
scripts in a real page: `python3 -I tools/walk/driver_test.py` (the check browsers.driver).

The walk's own client (`walk.Driver`) and its own finding, clicking, filling and choosing
(`walk.Walk`) drive Playwright's Chromium and Firefox, headless, on a page served here with a CSP
that forbids eval and inline scripts, as Salsa's does, whose pieces are in shadow roots two deep,
as the app's lists and its agent panel are. So a change to FIND or DEEP is tried here in seconds,
with no server, and what the driver doesn't serve is said, not passed over."""
from __future__ import annotations

import argparse
import importlib.machinery
import importlib.util
import json
import os
import subprocess
import sys
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent

PAGE = """<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>walk fixture</title><link rel="stylesheet" href="/app.css"></head>
<body>
<button data-testid="top">Top</button> <output id="log">none</output>
<fixture-panel data-testid="panel"></fixture-panel>
<div id="pad"></div>
<input id="keys"> <output id="chord">none</output>
<script src="/app.js"></script></body></html>"""

CSS = "#pad { width: 300px; height: 120px; background: #ddd; } #cover { position: fixed; inset: 0; z-index: 9; }"

APP = """
try { eval('1'); document.body.dataset.eval = 'allowed'; } catch { document.body.dataset.eval = 'blocked'; }
const log = (text) => { document.getElementById('log').textContent = text; };
document.querySelector('[data-testid=top]').addEventListener('click', () => log('top'));
class Inner extends HTMLElement {
  connectedCallback() {
    const root = this.attachShadow({ mode: 'open' });
    root.innerHTML = '<button data-testid="deep">Deep</button><button data-testid="hidden" hidden>Hidden</button>' +
      '<input data-testid="field" value="old text"><output data-testid="typed">none</output>' +
      '<select data-testid="pick"><option value="a">Apple</option><option value="b">Banana</option></select>' +
      '<output data-testid="picked">none</output>';
    root.querySelector('[data-testid=deep]').addEventListener('click', () => log('deep'));
    root.querySelector('[data-testid=field]').addEventListener('input', (e) => {
      root.querySelector('[data-testid=typed]').textContent = e.target.value || 'empty';
    });
    root.querySelector('[data-testid=pick]').addEventListener('change', (e) => {
      root.querySelector('[data-testid=picked]').textContent = e.target.value;
    });
  }
}
class Panel extends HTMLElement {
  connectedCallback() {
    this.attachShadow({ mode: 'open' }).innerHTML = '<fixture-inner data-testid="inner"></fixture-inner>';
  }
}
customElements.define('fixture-inner', Inner);
customElements.define('fixture-panel', Panel);
const pad = document.getElementById('pad');
window.drag = [];
for (const type of ['mousedown', 'mousemove', 'mouseup']) {
  pad.addEventListener(type, (e) => window.drag.push([type, e.clientX, e.clientY, e.buttons]));
}
document.getElementById('keys').addEventListener('keydown', (e) => {
  if (e.key.length === 1 && (e.ctrlKey || e.altKey)) {
    document.getElementById('chord').textContent = [e.ctrlKey && 'Control', e.altKey && 'Alt', e.shiftKey && 'Shift', e.key].filter(Boolean).join('+');
    e.preventDefault();
  }
});
"""


def load(name: str):
    loader = importlib.machinery.SourceFileLoader(name, str(HERE / name))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


walk = load("walk")
# DRIVER_DEBUG=1: the driver's line per command on stderr.
DEBUG = ["--debug", "1"] if os.environ.get("DRIVER_DEBUG") else []


class Fixture(BaseHTTPRequestHandler):
    def do_GET(self):
        body, kind = {"/": (PAGE, "text/html"), "/app.js": (APP, "text/javascript"), "/app.css": (CSS, "text/css")}.get(self.path, ("", ""))
        self.send_response(200 if body else 404)
        self.send_header("Content-Type", f"{kind or 'text/plain'}; charset=utf-8")
        self.send_header("Content-Security-Policy", "default-src 'self'")
        self.send_header("Content-Length", str(len(body.encode())))
        self.end_headers()
        self.wfile.write(body.encode())

    def log_message(self, *_):
        pass


def start_driver(browser: str, *more: str) -> tuple[subprocess.Popen, dict]:
    proc = subprocess.Popen(["node", str(HERE / "driver.mjs"), "--browser", browser, *more, *DEBUG], stdout=subprocess.PIPE, text=True)
    line = proc.stdout.readline()
    if not line:
        raise AssertionError(f"driver.mjs --browser {browser} printed nothing (exit {proc.wait()})")
    return proc, json.loads(line)


class InABrowser:
    """The tests, for one browser (the subclasses below name it)."""
    browser = ""

    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.page = f"http://127.0.0.1:{cls.server.server_address[1]}/"
        cls.proc, cls.info = start_driver(cls.browser)
        cls.d = walk.Driver(cls.info["url"])
        cls.caps = cls.d.start(cls.browser)
        cls.w = walk.Walk(argparse.Namespace(server=cls.page, browser=cls.browser, out=None), cls.d)

    @classmethod
    def tearDownClass(cls):
        cls.d.quit()
        cls.proc.terminate()
        cls.proc.wait(timeout=20)
        cls.proc.stdout.close()
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.d.goto(self.page)

    def text(self, css: str) -> str:
        return self.w.text(css)

    def test_the_session_names_the_browser_and_the_window_takes_its_size(self):
        self.assertEqual(self.caps["browserName"], self.browser)
        self.assertRegex(self.caps["browserVersion"], r"^\d+\.")
        self.assertEqual(self.d.window(1024, 700), {"x": 0, "y": 0, "width": 1024, "height": 700})
        self.assertEqual(self.d.js("return [window.innerWidth, window.innerHeight]"), [1024, 700])
        self.assertEqual(self.d.current_url(), self.page)
        self.assertEqual(self.d.screenshot()[:8], b"\x89PNG\r\n\x1a\n")

    def test_a_script_runs_past_the_pages_csp_takes_arguments_and_awaits_a_promise(self):
        self.assertEqual(self.d.js("return document.body.dataset.eval"), "blocked")
        self.assertEqual(self.d.js("return arguments[0] + arguments[1].n", 2, {"n": 3}), 5)
        self.assertEqual(self.d.js("return new Promise((r) => setTimeout(() => r('later'), 20))"), "later")
        self.assertIsNone(self.d.js("return undefined"))
        with self.assertRaises(walk.WebDriverError) as e:
            self.d.js("throw new Error('the page said no')")
        self.assertEqual(e.exception.error, "javascript error")
        self.assertIn("the page said no", e.exception.message)

    def test_find_reaches_into_shadow_roots_two_deep_and_skips_what_is_hidden(self):
        el = self.w.find(walk.tid("deep"))
        self.assertIn(walk.ELEMENT, el)
        # An element goes back to the page as itself.
        self.assertEqual(self.d.js("return arguments[0].textContent", el), "Deep")
        self.assertIsNotNone(self.d.js(walk.FIND, walk.tid("deep"), walk.tid("panel")))
        self.assertIsNone(self.d.js(walk.FIND, walk.tid("deep"), walk.tid("top")))  # within the wrong element
        self.assertIsNone(self.d.js(walk.FIND, walk.tid("hidden"), None))
        with self.assertRaises(walk.StepFailed) as e:
            self.w.find(walk.tid("no-such-thing"), timeout=0.3)
        self.assertIn("no-such-thing", str(e.exception))

    def test_a_click_a_fill_and_a_choice_reach_an_element_in_a_shadow_root(self):
        self.w.click(walk.tid("deep"), within=walk.tid("panel"))
        self.assertEqual(self.text("#log"), "deep")
        self.w.fill(walk.tid("field"), "walk-1 $((2+3))")
        self.assertEqual(self.text(walk.tid("typed")), "walk-1 $((2+3))")
        self.w.fill(walk.tid("field"), "")
        self.assertEqual(self.text(walk.tid("typed")), "empty")
        self.w.choose(walk.tid("pick"), "b", walk.tid("inner"))
        self.assertEqual(self.text(walk.tid("picked")), "b")
        with self.assertRaises(walk.StepFailed):
            self.w.choose(walk.tid("pick"), "no-such-option", walk.tid("inner"))

    def test_a_covered_element_refuses_its_click_as_a_real_driver_does(self):
        self.d.js("const c = document.createElement('div'); c.id = 'cover'; document.body.append(c);")
        el = self.d.js(walk.FIND, walk.tid("top"), None)
        with self.assertRaises(walk.WebDriverError) as e:
            self.d.click_el(el)
        self.assertEqual(e.exception.error, "element click intercepted")
        self.assertEqual(self.text("#log"), "none")
        # The walk tries again until its own deadline: the click lands once the cover is gone.
        self.d.js("setTimeout(() => document.getElementById('cover').remove(), 300)")
        self.w.click(walk.tid("top"), timeout=10)
        self.assertEqual(self.text("#log"), "top")

    def test_the_shadow_hit_test_finds_an_element_on_top_in_a_shadow_root(self):
        # What a click falls back to when safaridriver refuses an element in a shadow root.
        deep = self.d.js(walk.FIND, walk.tid("deep"), None)
        at = self.d.js(walk.SHADOW_HIT, deep)
        self.assertEqual(len(at), 2)
        self.d.click_at(*at)
        self.assertEqual(self.text("#log"), "deep")
        # Not for an element of the document (the driver's own click is right there), nor one covered.
        self.assertIsNone(self.d.js(walk.SHADOW_HIT, self.d.js(walk.FIND, walk.tid("top"), None)))
        self.d.js("const c = document.createElement('div'); c.id = 'cover'; document.body.append(c);")
        self.assertIsNone(self.d.js(walk.SHADOW_HIT, deep))

    def test_an_element_of_a_page_that_is_gone_is_stale(self):
        el = self.d.js(walk.FIND, walk.tid("top"), None)
        self.d.goto(self.page)
        with self.assertRaises(walk.WebDriverError) as e:
            self.d.click_el(el)
        self.assertEqual(e.exception.error, "stale element reference")

    def test_keys_chords_and_a_drag_arrive_as_a_persons(self):
        self.d.click_el(self.d.js("return document.getElementById('keys')"))
        self.d.type_text("Ab$")
        self.d.keys("Backspace")
        self.assertEqual(self.d.js("return document.getElementById('keys').value"), "Ab")
        self.d.keys("Control+Alt+Shift+k")
        self.assertEqual(self.text("#chord"), "Control+Alt+Shift+k")  # the key as sent, as a real driver's
        # The modifiers are released: the next key is typed.
        self.d.type_text("c")
        self.assertEqual(self.d.js("return document.getElementById('keys').value"), "Abc")
        box = self.d.js("const r = document.getElementById('pad').getBoundingClientRect(); return [r.left, r.top];")
        self.d.drag(box[0] + 10, box[1] + 20, box[0] + 200, box[1] + 60)
        events = self.d.js("return window.drag")
        self.assertEqual(events[0][0], "mousemove")
        self.assertEqual(events[1][:3], ["mousedown", int(box[0] + 10), int(box[1] + 20)])
        self.assertEqual(events[-1][:3], ["mouseup", int(box[0] + 200), int(box[1] + 60)])
        held = [e for e in events if e[0] == "mousemove" and e[3] == 1]
        self.assertGreaterEqual(len(held), 2)

    def test_what_the_driver_does_not_serve_is_refused_by_name(self):
        with self.assertRaises(walk.WebDriverError) as e:
            self.d.s("GET", "/cookie")
        self.assertEqual(e.exception.error, "unknown command")
        self.assertIn("GET /cookie", e.exception.message)
        with self.assertRaises(walk.WebDriverError) as e:
            self.d.actions({"type": "wheel", "id": "wheel", "actions": [{"type": "scroll", "x": 0, "y": 0, "deltaX": 0, "deltaY": 10}]})
        self.assertEqual(e.exception.error, "unsupported operation")
        with self.assertRaises(walk.WebDriverError) as e:
            self.d.click_el({walk.ELEMENT: "e-none"})
        self.assertEqual(e.exception.error, "no such element")
        # One session: a second is refused as geckodriver refuses it, which the walk's client explains.
        with self.assertRaises(walk.WebDriverError) as e:
            walk.Driver(self.info["url"]).start(self.browser)
        self.assertIn("already started", e.exception.message)


class Chromium(InABrowser, unittest.TestCase):
    browser = "chromium"


class Firefox(InABrowser, unittest.TestCase):
    browser = "firefox"

    def test_headed_on_a_display_it_is_in_the_pages_desktop_mode_and_takes_a_size(self):
        # `local` walks Firefox so: headed on an Xvfb of its own,
        # with WebGL2 by llvmpipe and H.264 by the dev shell's libavcodec, which an RDP desktop
        # needs; and its window rect answers, though Juggler's own wait for the size never ends there.
        xvfb = subprocess.Popen(["Xvfb", "-displayfd", "1", "-screen", "0", "1600x1200x24", "-nolisten", "tcp"],
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        try:
            display = ":" + xvfb.stdout.readline().strip()
            proc, info = start_driver("firefox", "--display", display)
            try:
                d = walk.Driver(info["url"])
                caps = d.start("firefox")
                self.assertIn(f"headed on {display}", caps["salsa:driver"])
                self.assertEqual(d.window(1024, 700), {"x": 0, "y": 0, "width": 1024, "height": 700})
                d.goto(self.page)
                self.assertEqual(d.js("return [window.innerWidth, window.innerHeight]"), [1024, 700])
                mode = d.js("return VideoDecoder.isConfigSupported({ codec: 'avc1.42c028', codedWidth: 1920, codedHeight: 1080 })"
                            ".then((a) => [a.supported, document.createElement('canvas').getContext('webgl2') !== null])")
                self.assertEqual(mode, [True, True], "[H.264, WebGL2]")
                d.quit()
                proc.terminate()
                self.assertEqual(proc.wait(timeout=20), 0)
            finally:
                proc.kill()
                proc.stdout.close()
        finally:
            xvfb.terminate()
            xvfb.wait(timeout=20)
            xvfb.stdout.close()


class Process(unittest.TestCase):
    def test_a_driver_whose_parent_is_gone_stops_and_takes_its_browser(self):
        parent = subprocess.Popen(["sleep", "600"])
        proc, info = start_driver("chromium", "--parent", str(parent.pid))
        try:
            d = walk.Driver(info["url"])
            d.start("chromium")
            parent.kill()
            parent.wait()
            self.assertEqual(proc.wait(timeout=20), 0)
            with self.assertRaises(OSError):
                d.call("GET", "/status", timeout=5)
        finally:
            proc.kill()
            proc.stdout.close()

    def test_a_session_ended_leaves_the_driver_ready_for_the_next(self):
        proc, info = start_driver("chromium")
        try:
            for _ in range(2):
                d = walk.Driver(info["url"])
                d.start("chromium")
                self.assertTrue(d.js("return true"))
                d.quit()
            self.assertIs(walk.Driver(info["url"]).call("GET", "/status")["ready"], True)
            proc.terminate()
            self.assertEqual(proc.wait(timeout=20), 0)
        finally:
            proc.kill()
            proc.stdout.close()

    def test_a_browser_that_is_no_browser_is_refused(self):
        proc = subprocess.run(["node", str(HERE / "driver.mjs"), "--browser", "edge"], capture_output=True, text=True, timeout=60)
        self.assertEqual(proc.returncode, 1)
        self.assertIn("--browser chromium|firefox", proc.stderr)


if __name__ == "__main__":
    if not os.environ.get("PLAYWRIGHT_BROWSERS_PATH"):
        sys.exit("driver_test.py: no PLAYWRIGHT_BROWSERS_PATH: run it in the dev shell (nix develop -c …)")
    t0 = time.monotonic()
    unittest.main(verbosity=1)
