"""Tests of tools/walk/local that need no browser and no build (the check browsers.unit):
its arguments, what it skips, and that what it started is stopped. The walk it runs is the check
browsers.walk."""
from __future__ import annotations

import contextlib
import importlib.machinery
import importlib.util
import io
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name: str):
    loader = importlib.machinery.SourceFileLoader(name, str(HERE / name))
    spec = importlib.util.spec_from_loader(name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


local = load("local")
walk = local.walk


def gone(pid: int) -> bool:
    try:
        os.kill(pid, 0)
        return False
    except ProcessLookupError:
        return True


class Arguments(unittest.TestCase):
    def refused(self, *argv: str) -> str:
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(SystemExit) as e:
            local.main(list(argv))
        self.assertEqual(e.exception.code, 2)
        return err.getvalue()

    def test_a_misnamed_step_or_browser_is_refused_before_anything_starts(self):
        self.assertIn("sign-in: the steps are sign_in,ssh", self.refused("--steps", "sign-in"))
        self.assertIn("none: the steps are", self.refused("--steps", ""))
        self.assertIn("--browser: edge: of chromium, firefox", self.refused("--browser", "edge"))
        self.assertIn("--browser: : of chromium, firefox", self.refused("--browser", ""))

    def test_nodes_out_of_range_are_refused_before_anything_starts(self):
        self.assertIn("--nodes: 0: 1 (one server, the default) to 9", self.refused("--nodes", "0"))
        self.assertIn("--nodes: 10: 1", self.refused("--nodes", "10"))

    def test_a_failed_step_on_a_cluster_names_the_nodes_its_connections_went_to(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = local.Env(Path(tmp), [], nodes=3)
            env.front_log.write_text('{"t": 100.5, "client": 1, "node": "n2"}\n{"t": 101.0, "client": 2, "node": "n3"}\n'
                                     '{"t": 200.0, "client": 3, "node": "n1"}\n')
            record = {"browser_name": "Chromium", "steps": [
                {"step": "sign_in", "ok": True, "from": 99.0, "to": 102.0},
                {"step": "ssh", "ok": False, "from": 100.0, "to": 102.0},
            ]}
            said = env.nodes_of(record)
            self.assertEqual(len(said), 1, said)
            self.assertIn("Chromium ssh: cluster: the front's connections from ", said[0])
            self.assertIn(": n2 took 1, n3 took 1", said[0])
            self.assertEqual(local.Env(Path(tmp), []).nodes_of(record), [])  # one server: nothing to name

    def test_a_browser_left_with_no_step_to_run_is_refused_with_the_reason(self):
        # Nothing is skipped here now (Firefox walks the RDP desktop on an Xvfb): a skip of the
        # kind there was, to prove the refusal still holds for the next.
        step, why = "rdp", "this browser has no WebGL2 here, so an RDP desktop has no way to it"
        with mock.patch.dict(local.SKIPPED, {"firefox": {step: why}}):
            said = self.refused("--browser", "chromium,firefox", "--steps", step)
        self.assertIn(f"firefox runs none of {step} here", said)
        self.assertIn(why[:40], said)

    def test_a_missing_build_says_what_builds_it(self):
        was = dict(os.environ)
        os.environ["SALSA_BIN"] = "/nonexistent/salsa"
        try:
            with self.assertRaises(SystemExit) as e:
                local.binary("salsa")
        finally:
            os.environ.clear()
            os.environ.update(was)
        self.assertIn("no /nonexistent/salsa: `just walk` builds it", str(e.exception.code))


class Skipped(unittest.TestCase):
    def test_what_is_skipped_is_a_step_of_a_browser_with_a_reason_the_walk_takes(self):
        for browser, steps in local.SKIPPED.items():
            self.assertIn(browser, local.BROWSERS)
            self.assertIn(browser, walk.BROWSERS)
            for step, why in steps.items():
                self.assertIn(step, walk.STEPS)
                self.assertGreater(len(why), 20)
        # A step no browser here can run would be walked nowhere on this machine.
        for step in walk.STEPS:
            self.assertTrue(any(step not in local.SKIPPED.get(b, {}) for b in local.BROWSERS), step)

    def test_the_hosts_are_those_of_steps_the_walk_has(self):
        self.assertLessEqual(local.NEEDS_VNC | local.NEEDS_RDP, set(walk.STEPS))


class Stopping(unittest.TestCase):
    def test_down_stops_all_it_started_newest_first_and_kills_what_ignores_sigterm(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = local.Env(Path(tmp), [])
            order = Path(tmp) / "order"
            stops = lambda name: ["bash", "-c", f"trap 'echo {name} >>{order}; exit 0' TERM; echo up; while :; do sleep 0.05; done"]
            first = env.start("first", stops("first"))
            second = env.start("second", stops("second"))
            deaf = env.start("deaf", ["bash", "-c", "trap '' TERM; echo up; while :; do sleep 0.05; done"])
            for name in ("first", "second", "deaf"):  # each has set its trap
                end = time.monotonic() + 10
                while "up" not in (Path(tmp) / f"{name}.log").read_text():
                    self.assertLess(time.monotonic(), end)
                    time.sleep(0.01)
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                env.down(grace=0.5)
            self.assertTrue(all(gone(p.pid) for p in (first, second, deaf)))
            self.assertEqual(order.read_text().split(), ["second", "first"])
            self.assertIn("deaf (pid", err.getvalue())
            self.assertIn("SIGKILL", err.getvalue())
            self.assertEqual(env.procs, [])
            env.down()  # a second time is safe

    def test_a_headed_browsers_display_is_an_xvfb_of_the_walks_and_goes_with_it(self):
        self.assertEqual(local.HEADED, {"firefox"})
        # So the walk skips nothing: Firefox's RDP desktop and its full screen run here.
        self.assertEqual(local.SKIPPED, {})
        self.assertIn("headed on an Xvfb", local.system_text("firefox"))
        self.assertIn("headless", local.system_text("chromium"))
        with tempfile.TemporaryDirectory() as tmp:
            env = local.Env(Path(tmp), [])
            display = local.xvfb(env, "firefox")
            self.assertRegex(display, r"^:\d+$")
            self.assertNotEqual(display, os.environ.get("DISPLAY"))
            (name, xvfb), = env.procs
            self.assertEqual(name, "xvfb-firefox")
            self.assertIsNone(xvfb.poll())
            self.assertTrue(Path(f"/tmp/.X11-unix/X{display[1:]}").exists())
            env.down()
            self.assertTrue(gone(xvfb.pid))

    def test_salsa_serve_on_the_held_port_is_up_once_it_says_it_listens_not_once_the_port_accepts(self):
        # held_port's socket listens from before salsa serve runs: a connect proves nothing. A
        # stand-in serve on it starts for a second, then prints salsa serve's `listening` line.
        with tempfile.TemporaryDirectory() as tmp:
            env = local.Env(Path(tmp), [])
            fake = ("import json, os, socket, time; s = socket.socket(fileno=3); time.sleep(1); "
                    "print(json.dumps({'event': 'listening', 'pid': os.getpid()}), flush=True); time.sleep(60)")
            env.start("serve", [sys.executable, "-I", "-c", fake], popen=env.held.popen)
            try:
                t0 = time.monotonic()
                env.wait_listening(timeout=30)
                self.assertGreaterEqual(time.monotonic() - t0, 0.9)
                self.assertIn('"event": "listening"', (Path(tmp) / "serve.log").read_text())
            finally:
                env.down(grace=1)

    def test_salsa_serve_that_ends_before_it_listens_is_named_with_what_it_said(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = local.Env(Path(tmp), [])
            env.start("serve", [sys.executable, "-I", "-c", "import sys; sys.exit('salsa serve: no such config')"],
                      popen=env.held.popen)
            try:
                with self.assertRaises(SystemExit) as e:
                    env.wait_listening(timeout=30)
                self.assertIn("no such config", str(e.exception.code))
            finally:
                env.down(grace=1)

    def test_a_program_that_dies_before_its_line_is_named_with_what_it_said(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = local.Env(Path(tmp), [])
            with self.assertRaises(SystemExit) as e:
                env.json_line("idp", ["bash", "-c", "echo 'no dex here' >&2; exit 3"])
            self.assertIn("idp failed (3)", str(e.exception.code))
            self.assertIn("no dex here", str(e.exception.code))
            env.down()

    def test_the_hosts_logs_are_kept_beside_the_drivers_and_nothing_else_of_theirs(self):
        with tempfile.TemporaryDirectory() as tmp:
            work, home = Path(tmp) / "work", Path(tmp) / "salsa-vnc.x"
            work.mkdir()
            home.mkdir()
            (home / "x11vnc.log").write_text("ReadExact: select timeout\n")
            (home / "xterm.log").write_text("")
            (home / "passwd").write_text("secret\n")
            env = local.Env(work, [])
            env.json_line("vnc", ["bash", "-c", f"echo '{{\"port\": 1, \"dir\": \"{home}\"}}'; exec sleep 30"])
            env.json_line("driver-chromium", ["bash", "-c", "echo '{\"url\": \"http://x\"}'; exec sleep 30"])
            self.assertEqual(env.keep_host_logs(), ["vnc-x11vnc.log", "vnc-xterm.log"])
            self.assertEqual((work / "vnc-x11vnc.log").read_text(), "ReadExact: select timeout\n")
            self.assertFalse(list(work.glob("*passwd*")))
            env.down(grace=1)
            # A host whose directory is gone already: nothing to keep, and no error.
            shutil.rmtree(home)
            self.assertEqual(env.keep_host_logs(), [])

    def test_a_walk_alone_records_the_hosts_pauses_and_under_a_check_leaves_that_to_the_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            was = os.environ.pop("GATE_RUN_LOGS", None)
            try:
                env = local.Env(Path(tmp), [])
                log = local.record_pauses(env)
                self.assertEqual(log, Path(tmp) / "vm-pauses.log")
                end = time.monotonic() + 10
                while not (log.is_file() and log.read_text().startswith("# vm-pauses: ")):
                    self.assertLess(time.monotonic(), end)
                    time.sleep(0.01)
                env.down(grace=5)
                os.environ["GATE_RUN_LOGS"] = tmp
                self.assertIsNone(local.record_pauses(local.Env(Path(tmp), [])))
            finally:
                os.environ.pop("GATE_RUN_LOGS", None)
                if was is not None:
                    os.environ["GATE_RUN_LOGS"] = was


class TakesTheTurn(unittest.TestCase):
    """`local` alone takes the machine's lock (`$GATE_TURN … --hold`) and gives it back as it ends;
    under a holder (GATE_TURN_HELD), or with no GATE_TURN, it takes nothing. GATE_TURN names a
    stand-in for the lock's command, `fake-turn turn`."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.said = self.tmp / "said"
        fake = self.tmp / "fake-turn"
        fake.write_text(f"""#!/bin/bash
echo "$*" >>{self.said}
[ "$FAKE_TURN" = refuse ] && exit 4
echo held
cat >/dev/null
echo gave back >>{self.said}
""")
        fake.chmod(0o755)
        self.was = dict(os.environ)
        os.environ["GATE_TURN"] = f"{fake} turn"
        os.environ.pop("GATE_TURN_HELD", None)

    def tearDown(self):
        os.environ.clear()
        os.environ.update(self.was)
        for f in self.tmp.iterdir():
            f.unlink()
        self.tmp.rmdir()

    def test_it_holds_the_turn_until_it_gives_it_back(self):
        turn = local.Turn()
        turn.take()
        self.assertEqual(self.said.read_text().split("\n")[0], f"turn --why tools/walk/local in {local.ROOT} --hold")
        self.assertIsNone(turn.holder.poll())  # held while the walk runs
        turn.give_back()
        self.assertEqual(turn.holder.returncode, 0)
        self.assertTrue(self.said.read_text().endswith("gave back\n"))
        turn.give_back()  # a second time is safe

    def test_under_a_holder_it_takes_nothing(self):
        os.environ["GATE_TURN_HELD"] = "a `just gate` (merge)"
        turn = local.Turn()
        turn.take()
        turn.give_back()
        self.assertIsNone(turn.holder)
        self.assertFalse(self.said.exists())

    def test_a_turn_it_could_not_take_is_said_and_nothing_is_left(self):
        os.environ["FAKE_TURN"] = "refuse"
        turn = local.Turn()
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as e:
            turn.take()
        self.assertIn("GATE_TURN's command exited (4) before it took the lock", str(e.exception.code))
        self.assertIsNotNone(turn.holder.returncode)

    def test_a_turn_whose_command_is_not_there_is_said(self):
        os.environ["GATE_TURN"] = str(self.tmp / "nothing")
        with self.assertRaises(SystemExit) as e:
            local.Turn().take()
        self.assertIn("could not start GATE_TURN's command", str(e.exception.code))

    def test_with_no_turn_to_take_it_takes_nothing(self):
        del os.environ["GATE_TURN"]
        turn = local.Turn()
        turn.take()
        turn.give_back()
        self.assertIsNone(turn.holder)
        self.assertFalse(self.said.exists())


if __name__ == "__main__":
    unittest.main()
