"""Tests of tools/harness/desk: its mouse commands' xdotool calls, with no display (the real one is
the README's; `harness.browser`'s headed parts click a real one); `--display`, a display desk didn't
start; `desk chromium`, as the yardstick spec starts it, `desk video` and the keyboard focus that
`type`, `key` and `video` look after, on an Xvfb of the test's own (the dev shell's). checks/harness/gate.sh's `agent-run.unit` runs every test_*.py here."""

import importlib.machinery
import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load():
    loader = importlib.machinery.SourceFileLoader("salsa_desk", str(HERE / "desk"))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def own_xvfb() -> subprocess.Popen:
    """An Xvfb of the test's own, at its default dpi as a testenv's, on the first free display (its
    number is the first line of its stdout). -noreset, as a testenv's display, which its VNC server
    never leaves: Xvfb resets when its last client goes (between two xdotool calls, before a Chromium,
    an ffplay or an xterm connects), and drops or refuses the connections that come meanwhile."""
    return subprocess.Popen([shutil.which("Xvfb"), "-displayfd", "1", "-screen", "0", "800x600x24", "-nolisten", "tcp",
                             "-noreset"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True)


class Mouse(unittest.TestCase):
    def xdotool(self, *argv: str) -> list[str]:
        """The xdotool argument list `desk ARGV…` runs."""
        desk = load()
        calls = []
        desk.need = lambda: {"display": 99}
        desk.x = lambda s, tool, *args, **kw: calls.append([tool, *args]) or ""
        old = sys.argv
        sys.argv = ["desk", *argv]
        try:
            desk.main()
        finally:
            sys.argv = old
        self.assertEqual([c[0] for c in calls], ["xdotool"])
        return calls[0][1:]

    def test_scroll_with_a_modifier_holds_it_across_the_wheel(self):
        wheel = ["mousemove", "--sync", "600", "400", "click", "--repeat", "3", "--delay", "60"]
        self.assertEqual(self.xdotool("scroll", "600", "400", "down"), [*wheel, "5"])
        self.assertEqual(self.xdotool("scroll", "600,400", "down", "--mod", "shift"),
                         ["keydown", "shift", *wheel, "5", "keyup", "shift"])
        self.assertEqual(self.xdotool("scroll", "600 400", "up", "--clicks", "10", "--mod", "ctrl,alt"),
                         ["keydown", "ctrl", "keydown", "alt", *wheel[:6], "10", "--delay", "60", "4",
                          "keyup", "ctrl", "keyup", "alt"])

    def test_double_click_and_drag(self):
        self.assertEqual(self.xdotool("click", "10", "20", "--double", "--mod", "shift"),
                         ["keydown", "shift", "mousemove", "--sync", "10", "20", "click", "--repeat", "2", "--delay",
                          "80", "1", "keyup", "shift"])
        drag = self.xdotool("drag", "0", "0", "120", "60")
        self.assertEqual(drag[:5] + drag[-4:], ["mousemove", "--sync", "0", "0", "mousedown", "sleep", "0.05", "mouseup", "1"])
        self.assertEqual(drag[-7:-4], ["--sync", "120", "60"])

    def test_a_modifier_that_is_none_is_refused(self):
        with self.assertRaises(SystemExit) as e:
            self.xdotool("scroll", "1", "1", "down", "--mod", "hyper")
        self.assertEqual(e.exception.code, 1)


def run(desk, *argv: str) -> None:
    old = sys.argv
    sys.argv = ["desk", *argv]
    try:
        desk.main()
    finally:
        sys.argv = old


class NoReset(unittest.TestCase):
    """Every Xvfb the harness starts runs with -noreset (own_xvfb's docstring says why): `desk start`'s,
    these tests', test-browser.mjs's. Without it a call to the display failed about once in 200 at
    four tests at a time (harness.agent-run.unit's): unchecked, a Chromium's window stayed larger
    than the screen; else a Chromium, an ffplay or an xdotool said there was no display."""

    def test_the_desks_display_and_each_tests(self):
        self.assertIn("-noreset", load().xvfb_args("/x", ":5", 8, 6))
        for name in ("desk", "test_desk.py", "test-browser.mjs"):
            text = (HERE / name).read_text()
            for q in "'\"":
                screens, noresets = text.count(f"{q}-screen{q}"), text.count(f"{q}-noreset{q}")
                self.assertEqual(screens, noresets, f"{name}: an Xvfb started without -noreset")
            self.assertTrue("-screen" in text, f"{name} starts no Xvfb: this test's list is stale")


class OtherDisplay(unittest.TestCase):
    """--display: a display desk didn't start, such as a testenv's."""

    def setUp(self):
        self.desk = load()
        self.desk.display_exists = lambda n: n != 404
        self.calls = []
        self.desk.x = lambda s, tool, *args, **kw: self.calls.append((s["display"], tool, *args)) or ""
        # The desk's own display is :99: --display must win over it.
        self.desk.state = lambda: {"display": 99, "pid": 1, "size": "1280x800"}
        # Where the keys land is Focus's, below: here, only which display they go to.
        self.desk.keys_reach_a_window = lambda s: None

    def test_a_display_by_number_or_by_a_testenvs_json_before_or_after_the_command(self):
        run(self.desk, "--display", ":5", "key", "Return")
        run(self.desk, "key", "Return", "--display", "6")
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "vnc.json"
            f.write_text('{"port":5901,"display":":7","width":1024,"height":768}\n')
            run(self.desk, "--display", str(f), "click", "300", "200")
        run(self.desk, "type", "hi")
        self.assertEqual([c[0] for c in self.calls], [5, 6, 7, 99])
        self.assertEqual(self.calls[2][1:5], ("xdotool", "mousemove", "--sync", "300"))

    def test_what_is_no_display_is_refused_with_the_reason(self):
        for where, why in [(":404", "no X display :404 is running"),
                           ("/nonexistent/vnc.json", "neither :N nor a readable file"),
                           (__file__, 'no JSON line with a "display"')]:
            with self.subTest(where=where), self.assertRaises(SystemExit) as e, Captured() as err:
                run(self.desk, "--display", where, "screenshot")
            self.assertEqual(e.exception.code, 1)
            self.assertIn(why, err.text)
        self.assertEqual(self.calls, [])

    def test_start_and_stop_are_the_desks_own(self):
        for cmd in ("start", "stop"):
            with self.subTest(cmd=cmd), self.assertRaises(SystemExit), Captured() as err:
                run(self.desk, "--display", ":5", cmd)
            self.assertIn("its owner's", err.text)

    def test_x_tools_never_take_the_sessions_display_variables(self):
        old = dict(os.environ)
        os.environ.update(WAYLAND_DISPLAY="wayland-0", XAUTHORITY="/run/user/1/xauth", XDG_SESSION_TYPE="wayland")
        try:
            env = self.desk.x_env({"display": 5})
        finally:
            os.environ.clear()
            os.environ.update(old)
        self.assertEqual(env["DISPLAY"], ":5")
        for k in ("WAYLAND_DISPLAY", "XAUTHORITY", "XDG_SESSION_TYPE"):
            self.assertNotIn(k, env)


class Captured:
    """stderr, as text."""

    def __enter__(self):
        import io
        self.old, sys.stderr = sys.stderr, io.StringIO()
        return self

    def __exit__(self, *exc):
        self.text = sys.stderr.getvalue()
        sys.stderr = self.old
        return False


class ChromiumConfig(unittest.TestCase):
    """desk chromium's environment and switches: desktop-chromium.json's, which the yardstick spec reads."""

    def setUp(self):
        self.desk = load()
        self.config = json.loads((HERE / "desktop-chromium.json").read_text())

    def test_only_the_kept_variables_and_none_of_the_session(self):
        environ = {"PATH": "/bin", "USER": "dev", "FONTCONFIG_FILE": "", "TZ": ":UTC",
                   "DBUS_SESSION_BUS_ADDRESS": "unix:path=/run/user/1/bus", "XDG_RUNTIME_DIR": "/run/user/1",
                   "XDG_CONFIG_HOME": "/home/user/.config", "WAYLAND_DISPLAY": "wayland-0", "DISPLAY": ":0",
                   "HOME": "/home/user", "TMPDIR": "/home/user/tmp"}
        env = self.desk.chromium_env(5, Path("/h"), "/tmp/t", self.config, environ)
        self.assertEqual(env, {"LANG": "C.UTF-8", "HOME": "/h", "DISPLAY": ":5", "TMPDIR": "/tmp/t",
                               "PATH": "/bin", "USER": "dev", "TZ": ":UTC"})

    def test_switches_and_preferences(self):
        args = self.desk.chromium_args("/c", Path("/p"), (1024, 768), self.config, "abc=", "https://x/")
        self.assertEqual(args[:2], ["/c", "--user-data-dir=/p"])
        self.assertEqual(args[2:-3], self.config["args"])
        self.assertEqual(args[-3:], ["--window-size=1024,768", "--ignore-certificate-errors-spki-list=abc=", "https://x/"])
        self.assertEqual(self.desk.chromium_args("/c", Path("/p"), (1, 1), self.config, None, None)[-1], "about:blank")
        prefs = self.desk.chromium_preferences(self.config, Path("/h/Downloads"))
        self.assertEqual(prefs["download"]["default_directory"], "/h/Downloads")
        self.assertFalse(prefs["download"]["prompt_for_download"])
        self.assertNotIn("default_directory", self.config["preferences"]["download"])

    def test_the_yardstick_spec_reads_the_same_file_and_keeps_no_copy(self):
        spec = (HERE.parents[1] / "web/tests/e2e/app-yardstick.spec.ts").read_text()
        self.assertIn("tools/harness/desktop-chromium.json", spec)
        for copy in ("'FONTCONFIG_FILE'", "'--password-store=basic'", "password_manager_enabled"):
            self.assertNotIn(copy, spec)


class ChromiumOnADisplay(unittest.TestCase):
    """desk --display :N chromium, on an Xvfb of the test's own: its window fills the screen, its
    process has none of this session's D-Bus or XDG variables, a second URL goes to the same browser,
    and --stop ends it and its files."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="desk-test-"))
        self.assertIsNotNone(shutil.which("Xvfb"), "Xvfb isn't on PATH: run this inside `nix develop`")
        self.xvfb = own_xvfb()
        self.n = int(self.xvfb.stdout.readline())
        self.desk = load()
        self.desk.STATE_DIR = self.tmp
        self.desk.tools = lambda: {"xdotool": shutil.which("xdotool")}

    def tearDown(self):
        self.desk.chromium_stop(self.n, quiet=True)
        self.xvfb.terminate()
        self.xvfb.wait(10)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_chromium_as_on_a_desktop_target(self):
        # The session's own come back after: later tests run in it.
        old = {k: os.environ.get(k) for k in ("DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR")}
        os.environ["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=/nonexistent/bus"
        os.environ["XDG_RUNTIME_DIR"] = "/nonexistent"
        try:
            run(self.desk, "--display", f":{self.n}", "chromium", "data:text/html,<title>one</title>")
        finally:
            for k, v in old.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        info = json.loads((self.tmp / f"chromium-{self.n}.json").read_text())
        environ = dict(kv.split("=", 1) for kv in Path(f"/proc/{info['pid']}/environ").read_text().split("\0") if "=" in kv)
        self.assertEqual(environ["DISPLAY"], f":{self.n}")
        self.assertEqual(environ["HOME"], str(self.tmp / f"chromium-{self.n}" / "home"))
        for k in ("DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "WAYLAND_DISPLAY"):
            self.assertNotIn(k, environ)
        s = {"display": self.n}
        wid = self.desk.chromium_window(s, info["pid"]).split()[0]
        geometry = self.desk.x(s, "xdotool", "getwindowgeometry", "--shell", wid)
        self.assertIn("WIDTH=800\nHEIGHT=600", geometry)
        # A second URL opens in the running browser, as a person's second launch does.
        run(self.desk, "--display", str(self.n), "chromium", "data:text/html,<title>two</title>")
        deadline = time.monotonic() + 30
        while "two" not in self.desk.x(s, "xdotool", "getwindowname", wid, check=False):
            self.assertLess(time.monotonic(), deadline, "the second URL never showed")
            time.sleep(0.2)
        run(self.desk, "--display", f":{self.n}", "chromium", "--stop")
        self.assertFalse(self.desk.alive(info["pid"]))
        self.assertFalse(Path(info["tmp"]).exists())
        self.assertFalse((self.tmp / f"chromium-{self.n}.json").exists())

    def test_a_chromium_that_exits_is_said_and_leaves_nothing(self):
        os.environ["SALSA_CHROMIUM"] = shutil.which("false")
        made = []
        mkdtemp = self.desk.tempfile.mkdtemp
        self.desk.tempfile = type("T", (), {"mkdtemp": staticmethod(lambda **kw: made.append(mkdtemp(**kw)) or made[-1])})
        try:
            with self.assertRaises(SystemExit) as e, Captured() as err:
                run(self.desk, "--display", f":{self.n}", "chromium")
        finally:
            del os.environ["SALSA_CHROMIUM"]
        self.assertEqual(e.exception.code, 1)
        self.assertIn("Chromium exited 1", err.text)
        self.assertFalse((self.tmp / f"chromium-{self.n}.json").exists())
        self.assertEqual(len(made), 1)
        self.assertFalse(Path(made[0]).exists())


class Video(unittest.TestCase):
    """desk video: ffplay's testsrc2 on a display (the e2e suite's playVideo), on an Xvfb of the
    test's own: its window shows, a second start replaces the first, and --stop ends it and its file."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="desk-test-"))
        self.assertIsNotNone(shutil.which("Xvfb"), "Xvfb isn't on PATH: run this inside `nix develop`")
        self.assertIsNotNone(shutil.which("ffplay"), "ffplay isn't on PATH: run this inside `nix develop`")
        self.xvfb = own_xvfb()
        self.n = int(self.xvfb.stdout.readline())
        self.desk = load()
        self.desk.STATE_DIR = self.tmp
        self.desk.tools = lambda: {"xdotool": shutil.which("xdotool")}

    def tearDown(self):
        self.desk.video_stop(self.n)
        self.xvfb.terminate()
        self.xvfb.wait(10)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def run_desk(self, *argv: str):
        old = sys.argv
        sys.argv = ["desk", "--display", f":{self.n}", *argv]
        try:
            self.desk.main()
        finally:
            sys.argv = old

    def test_its_arguments(self):
        self.assertEqual(self.desk.video_args("/ff", "320x200", "5,6")[1:],
                         ["-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=320x200:rate=30",
                          "-left", "5", "-top", "6", "-window_title", "desk video"])
        for bad in (("320", "0,0"), ("320x200", "5")):
            with self.assertRaises(SystemExit):
                self.desk.video_args("/ff", *bad)

    def test_it_plays_until_stopped(self):
        # As where no session bus is (a service's environment): SDL then finds no X11 unless desk says.
        old = {k: os.environ.pop(k, None) for k in ("DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR")}
        self.addCleanup(lambda: os.environ.update({k: v for k, v in old.items() if v is not None}))
        self.run_desk("video", "--size", "160x90")
        first = json.loads((self.tmp / f"video-{self.n}.json").read_text())["pid"]
        self.assertTrue(self.desk.alive(first))
        self.run_desk("video", "--size", "160x90")
        second = json.loads((self.tmp / f"video-{self.n}.json").read_text())["pid"]
        self.assertNotEqual(first, second)
        self.assertFalse(self.desk.alive(first), "a second start ends the first")
        self.run_desk("video", "--stop")
        self.assertFalse(self.desk.alive(second))
        self.assertFalse((self.tmp / f"video-{self.n}.json").exists())

    def test_a_video_that_sigterm_doesnt_end_is_killed_and_its_window_gone_when_stop_returns(self):
        # As when ffplay's SIGTERM handler deadlocks (about one stop in a hundred): stopped, it ends
        # on no SIGTERM. The window goes a moment after the process, and the stop waits for that too.
        self.run_desk("video", "--size", "160x90")
        pid = json.loads((self.tmp / f"video-{self.n}.json").read_text())["pid"]
        os.kill(pid, signal.SIGSTOP)
        t0 = time.monotonic()
        self.run_desk("video", "--stop")
        self.assertLess(time.monotonic() - t0, 4, "the stop waited out more than its second's grace")
        self.assertFalse(self.desk.alive(pid))
        s = {"display": self.n}
        self.assertEqual(self.desk.x(s, "xdotool", "search", "--onlyvisible", "--name", "^desk video$", check=False), "")

    def test_stop_leaves_a_pid_not_its_own(self):
        # A video that ended unstopped left its pid, which another process has now.
        other = subprocess.Popen(["sleep", "30"], start_new_session=True)
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        (self.tmp / f"video-{self.n}.json").write_text(json.dumps({"pid": other.pid, "display": self.n}))
        self.run_desk("video", "--stop")
        self.assertIsNone(other.poll())
        self.assertFalse((self.tmp / f"video-{self.n}.json").exists())


class KeysGo(unittest.TestCase):
    """Where keys typed now would go, on a display with no window manager."""

    def test_none_and_a_pointer_over_no_window_are_nowhere(self):
        desk = load()
        xterm = {"id": 7, "box": [0, 0, 604, 394], "name": "xterm"}
        self.assertIsNone(desk.keys_go(7, (900, 700), [xterm]), "a window has the focus")
        self.assertIsNone(desk.keys_go(desk.POINTER_ROOT, (603, 393), [xterm]), "the pointer is over the xterm")
        self.assertIn("no window is under it at 604,394", desk.keys_go(desk.POINTER_ROOT, (604, 394), [xterm]))
        self.assertIn("is None", desk.keys_go(desk.NONE, (10, 10), [xterm]))
        self.assertIn("no window is under it", desk.keys_go(desk.POINTER_ROOT, (10, 10), []))


class Focus(unittest.TestCase):
    """The keyboard focus on an Xvfb with no window manager, as a testenv's: `type` and `key` give it
    to the only window when the keys would reach none, or refuse naming `desk focus`; `video` and
    `video --stop` leave it where they found it."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="desk-test-"))
        for tool in ("Xvfb", "xterm", "ffplay"):
            self.assertIsNotNone(shutil.which(tool), f"{tool} isn't on PATH: run this inside `nix develop`")
        self.xvfb = own_xvfb()
        self.n = int(self.xvfb.stdout.readline())
        self.desk = load()
        self.desk.STATE_DIR = self.tmp
        self.desk.tools = lambda: {"xdotool": shutil.which("xdotool")}
        self.s = {"display": self.n, "other": True}

    def tearDown(self):
        self.desk.video_stop(self.n)
        self.xvfb.terminate()
        self.xvfb.wait(10)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def xterm(self, at: str, *cmd: str) -> int:
        """An xterm at `+X+Y` running cmd: its window's id, once it shows."""
        known = {w["id"] for w in self.desk.top_windows(self.s)}
        with open(self.tmp / "xterm.err", "a") as err:
            proc = subprocess.Popen([shutil.which("xterm"), "-geometry", f"40x8{at}", "-e", *cmd],
                                    env=self.desk.x_env(self.s), stdout=subprocess.DEVNULL, stderr=err,
                                    start_new_session=True)
        self.addCleanup(proc.wait)
        self.addCleanup(proc.kill)
        deadline = time.monotonic() + 15
        while not (new := [w["id"] for w in self.desk.top_windows(self.s) if w["id"] not in known]):
            self.assertIsNone(proc.poll(), (self.tmp / "xterm.err").read_text())
            self.assertLess(time.monotonic(), deadline, "the xterm never showed")
            time.sleep(0.05)
        return new[0]

    def desk_run(self, *argv: str):
        run(self.desk, "--display", f":{self.n}", *argv)

    def focus(self) -> int:
        return self.desk.focus_of(self.s)

    def test_type_with_the_focus_none_reaches_the_only_window(self):
        typed = self.tmp / "typed"
        wid = self.xterm("+0+0", "sh", "-c", f'read l; printf %s "$l" >{typed}.part; mv {typed}.part {typed}; sleep 60')
        self.desk.set_focus(self.s, self.desk.NONE)
        with Captured() as err:
            self.desk_run("type", "hello there")
            self.desk_run("key", "Return")
        self.assertIn(f"its keyboard focus is None): gave the focus to {wid}", err.text)
        deadline = time.monotonic() + 10
        while not typed.exists():
            self.assertLess(time.monotonic(), deadline, "the keys never reached the xterm")
            time.sleep(0.05)
        self.assertEqual(typed.read_text(), "hello there")
        self.assertEqual(self.focus(), wid)

    def test_several_windows_and_the_keys_reaching_none_is_refused_naming_desk_focus(self):
        typed = self.tmp / "typed"
        self.xterm("+0+0", "sleep", "60")
        wid = self.xterm("+400+300", "sh", "-c", f'read l; printf %s "$l" >{typed}.part; mv {typed}.part {typed}; sleep 60')
        # The focus follows the pointer: over a window, the keys go there and desk changes nothing.
        self.desk.set_focus(self.s, self.desk.POINTER_ROOT)
        self.desk_run("move", "450", "350")
        self.desk.keys_reach_a_window(self.s)
        self.assertEqual(self.focus(), self.desk.POINTER_ROOT)
        # Over none, or with the focus None, they would go nowhere: refused, with the windows listed.
        self.desk_run("move", "350", "200")
        for focus in (self.desk.POINTER_ROOT, self.desk.NONE):
            self.desk.set_focus(self.s, focus)
            with self.subTest(focus=focus), self.assertRaises(SystemExit) as e, Captured() as err:
                self.desk_run("type", "lost")
            self.assertEqual(e.exception.code, 1)
            self.assertIn(f"`desk --display :{self.n} focus WINDOW`", err.text)
            self.assertIn(f"{wid}  400,300", err.text)
        # desk focus by id: the keys reach that window, wherever the pointer is.
        self.desk_run("focus", str(wid))
        self.desk_run("type", "found")
        self.desk_run("key", "Return")
        deadline = time.monotonic() + 10
        while not typed.exists():
            self.assertLess(time.monotonic(), deadline, "the keys never reached the xterm")
            time.sleep(0.05)
        self.assertEqual(typed.read_text(), "found")
        # Several match: no WINDOW, or a class both have (an xterm is named for its command).
        for which in ([], ["xterm"]):
            with self.subTest(which=which), self.assertRaises(SystemExit), Captured() as err:
                self.desk_run("focus", *which)
            self.assertIn("2 of the top-level windows", err.text)
            self.assertIn(f"{wid}  400,300 244x108  sh (XTerm)", err.text)

    def test_video_and_its_stop_leave_the_focus_where_they_found_it(self):
        wid = self.xterm("+0+0", "sleep", "60")
        for earlier in (wid, self.desk.POINTER_ROOT):
            with self.subTest(earlier=earlier):
                self.desk.set_focus(self.s, earlier)
                self.desk_run("video", "--size", "160x90", "--at", "400,300")
                self.assertEqual(self.focus(), earlier, "ffplay's window took the focus")
                # As when SDL's window has it (a click in it, say): its close leaves it None.
                self.desk_run("focus", "^desk video$")
                self.desk_run("video", "--stop")
                self.assertEqual(self.focus(), earlier)
        # A focus of None isn't given back: PointerRoot is.
        self.desk.set_focus(self.s, self.desk.NONE)
        self.desk_run("video", "--size", "160x90")
        self.desk_run("video", "--stop")
        self.assertEqual(self.focus(), self.desk.POINTER_ROOT)


if __name__ == "__main__":
    unittest.main()
