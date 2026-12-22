"""link (tools/harness/link), as a session runs it: a link to a server of the test's own carries bulk
data at its rates within 20% both ways and adds its delay, `set` changes the rate on open
connections, a server that refuses closes the connection, and `stop` leaves no process, port or file;
and the README's worked example is one a session can run as written (TheReadmesExample).

Run by checks/harness/gate.sh's `harness.link`: `python3 -I -m unittest discover -s tools/harness -p link_test.py`.
"""

from __future__ import annotations

import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

LINK = Path(__file__).resolve().parent / "link"
CHUNK = 1 << 14


class Upstream:
    """The server behind the link: on each connection its first byte says what it does.
    `S` sends bulk data until the client goes; `R` reads all it is sent; `E` echoes."""

    def __init__(self):
        self.sock = socket.socket()
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(16)
        self.port = self.sock.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                c, _ = self.sock.accept()
            except OSError:
                return
            threading.Thread(target=self.serve, args=(c,), daemon=True).start()

    def serve(self, c: socket.socket):
        with c:
            try:
                mode = c.recv(1)
                if mode == b"S":
                    data = b"x" * CHUNK
                    while True:
                        c.sendall(data)
                elif mode == b"R":
                    while c.recv(CHUNK):
                        pass
                elif mode == b"E":
                    while d := c.recv(CHUNK):
                        c.sendall(d)
            except OSError:
                pass

    def close(self):
        self.sock.close()


def link(*args: str, env: dict) -> str:
    p = subprocess.run([sys.executable, "-I", str(LINK), *args], capture_output=True, text=True, env=env, timeout=30)
    if p.returncode != 0:
        raise AssertionError(f"link {' '.join(args)} exited {p.returncode}: {p.stderr}")
    return p.stdout


def received_rate(sock: socket.socket, settle: float, window: float) -> float:
    """kbit/s read from `sock` over `window` seconds, after `settle` seconds of reading."""
    end = time.monotonic() + settle
    while time.monotonic() < end:
        sock.recv(CHUNK)
    n, start = 0, time.monotonic()
    end = start + window
    while time.monotonic() < end:
        n += len(sock.recv(CHUNK))
    return n * 8 / (time.monotonic() - start) / 1000


class SentCounter(threading.Thread):
    """Sends bulk data on `sock` as fast as it is taken, counting it."""

    def __init__(self, sock: socket.socket):
        super().__init__(daemon=True)
        self.sock, self.n = sock, 0

    def run(self):
        data = b"y" * 1024
        try:
            while True:
                self.sock.sendall(data)
                self.n += len(data)
        except OSError:
            pass


class LinkTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.env = {**os.environ, "LINK_STATE_DIR": self.dir.name}
        self.up = Upstream()
        self.addCleanup(self.up.close)
        self.addCleanup(self.dir.cleanup)
        self.addCleanup(lambda: link("stop", "--all", env=self.env))

    def connect(self, port: int, mode: bytes) -> socket.socket:
        s = socket.create_connection(("127.0.0.1", port), timeout=10)
        self.addCleanup(s.close)
        s.sendall(mode)
        return s

    def test_rates_delay_set_and_stop(self):
        st = json.loads(link("start", "t", "--to", f"127.0.0.1:{self.up.port}", "--down", "800", "--up", "400",
                             "--delay", "60", "--json", env=self.env))
        port, pid = st["port"], st["pid"]
        self.assertEqual((st["down"], st["up"], st["delay"]), (800, 400, 60))

        # The delay: a byte's round trip on an idle link takes twice it.
        e = self.connect(port, b"E")
        t = time.monotonic()
        e.sendall(b"!")
        self.assertEqual(e.recv(1), b"!")
        rtt = (time.monotonic() - t) * 1000
        self.assertGreaterEqual(rtt, 120, "the round trip is twice the delay")
        self.assertLess(rtt, 400)

        # Both ways at once, over the same 2 s: the down rate on the read side, the up rate counted
        # on what the upstream's socket took (the link's few kB of buffers are in the settle).
        up = SentCounter(self.connect(port, b"R"))
        up.start()
        down = self.connect(port, b"S")
        received_rate(down, 0.5, 0)
        n0, t0 = up.n, time.monotonic()
        got = received_rate(down, 0, 2.0)
        sent = (up.n - n0) * 8 / (time.monotonic() - t0) / 1000
        self.assertAlmostEqual(got, 800, delta=160, msg=f"down {got:.0f} kbit/s at --down 800")
        self.assertAlmostEqual(sent, 400, delta=80, msg=f"up {sent:.0f} kbit/s at --up 400")

        # set: the open connection's rate follows a step down.
        out = link("set", "t", "--down", "300", env=self.env)
        self.assertIn("down 300 kbit/s", out)
        got = received_rate(down, 0.4, 1.5)
        self.assertAlmostEqual(got, 300, delta=60, msg=f"down {got:.0f} kbit/s after set --down 300")
        status = json.loads(link("status", "t", "--json", env=self.env))
        self.assertEqual((status["down"], status["up"], status["delay"]), (300, 400, 60))

        # stop: the process group, the port and the files go.
        out = link("stop", "t", env=self.env)
        self.assertIn("Stopped link t", out)
        with self.assertRaises(ProcessLookupError):
            os.kill(pid, 0)
        with self.assertRaises(ConnectionRefusedError):
            socket.create_connection(("127.0.0.1", port), timeout=2).close()
        self.assertEqual(sorted(os.listdir(self.dir.name)), ["t.log"])
        self.assertIn("No link is running", link("list", env=self.env))

    def test_refusals(self):
        free = socket.socket()
        free.bind(("127.0.0.1", 0))
        dead = free.getsockname()[1]
        free.close()
        st = json.loads(link("start", "r", "--to", f"127.0.0.1:{dead}", "--json", env=self.env))
        # A server that refuses: the client's connection is closed, and the link keeps running.
        s = socket.create_connection(("127.0.0.1", st["port"]), timeout=5)
        self.assertEqual(s.recv(1), b"")
        s.close()
        # The same name again, a set out of range or not a number, a name that runs nothing: refused,
        # nothing changed.
        for args in (["start", "r", "--to", f"127.0.0.1:{dead}"], ["set", "r", "--loss", "101"],
                     ["set", "r", "--down", "nan"], ["set", "r", "--delay", "inf"],
                     ["set", "nothing", "--down", "1"], ["start", "x", "--to", "nowhere"]):
            p = subprocess.run([sys.executable, "-I", str(LINK), *args], capture_output=True, text=True, env=self.env)
            self.assertEqual(p.returncode, 1, args)
            self.assertTrue(p.stderr.startswith("link: "), p.stderr)
        status = json.loads(link("status", "r", "--json", env=self.env))
        self.assertEqual((status["pid"], status["refused"], status["connections_total"]), (st["pid"], 1, 1))

    def test_names_and_pids_not_its_own(self):
        # A NAME is a name, not a path: a file it would reach is left alone.
        sub = Path(self.dir.name) / "sub"
        sub.mkdir()
        for k in ("json", "set"):
            (sub / f"v.{k}").write_text("{}")
        for cmd in ("stop", "status", "set"):
            p = subprocess.run([sys.executable, "-I", str(LINK), cmd, "sub/v"], capture_output=True, text=True,
                               env=self.env)
            self.assertEqual(p.returncode, 1, cmd)
            self.assertIn("letters, digits", p.stderr)
        self.assertEqual(sorted(os.listdir(sub)), ["v.json", "v.set"])
        # A link that died unstopped left its pid, which another process has now: `stop --all` leaves
        # that process and its group alone, and clears the files.
        other = subprocess.Popen(["sleep", "30"], start_new_session=True)
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        (Path(self.dir.name) / "gone.json").write_text(json.dumps({"pid": other.pid, "port": 1, "to": "x:1"}))
        self.assertIn("No link was running", link("stop", "--all", env=self.env))
        self.assertIsNone(other.poll())
        self.assertFalse((Path(self.dir.name) / "gone.json").exists())


class TheReadmesExample(unittest.TestCase):
    """The README's worked example (the code block of "A slow link: `link`"), as a session runs it, its order checked here and its `link` lines run
    against a server of the test's own. What it shows needs a live `just dev-ssh` and a desktop, more
    than this check's seconds: run as written, the first version started no browser, named a display
    of its own, and opened at 300 kbit/s straight into the heartbeat-timeout loop,
    so the send rate never followed the link. Until that was fixed the example opened at 3000 kbit/s and stepped down; it opens at
    300 again, the rate a person's slow line has, and desktop-slow-link.spec.ts holds the fix."""

    README = LINK.parent / "README.md"
    ITEM = "`heartbeat timeout`"  # the loop the section must still name
    MEASURED = "jq -e '.incoming_bps != null and .target_bps < 16000000'"
    setUp = LinkTest.setUp

    def section(self) -> str:
        text = self.README.read_text(encoding="utf-8")
        return text[text.index("### A slow link: `link`"):text.index("### An agent's LLM: the fake provider")]

    def block(self) -> list[str]:
        """The section's code block."""
        lines = self.section().split("```")[1].removeprefix("sh\n").splitlines()
        self.assertEqual(lines[0], "H=tools/harness")
        return lines

    def index(self, lines: list[str], what: str) -> int:
        found = [n for n, line in enumerate(lines) if what in line]
        self.assertTrue(found, f"the README's slow-link block has no {what!r}")
        return found[0]

    def link_commands(self, lines: list[str]) -> list[tuple[int, list[str]]]:
        """Each `$H/link …` of the block, as its words, up to the shell's next `|`, `;`, `)` or `#`."""
        out = []
        for n, line in enumerate(lines):
            if (i := line.find("$H/link ")) >= 0:
                rest = line[i + len("$H/link "):]
                for stop in "|;)#":
                    rest = rest.split(stop)[0]
                out.append((n, rest.split()))
        return out

    def test_its_order(self):
        lines = self.block()
        # The browser is started before a page is opened in it ("no browser is running").
        self.assertLess(self.index(lines, "$H/browser start"), self.index(lines, "$H/browser open"))
        # The video plays on dev-vnc's display as dev-ssh's log names it, not a display of its own.
        x = self.index(lines, "$H/term wait dev 'dev-vnc: Xvfb :\\d+'")
        video = self.index(lines, "$H/desk --display $X video")
        self.assertLess(x, video)
        cmds = self.link_commands(lines)
        (n_start, start), sets = cmds[0], [(n, c) for n, c in cmds if c[0] == "set"]
        self.assertEqual(start[:2], ["start", "vnc"])
        self.assertEqual(cmds[-1][1], ["stop", "vnc"])
        # It opens straight at 300 kbit/s, slower than the video, waits until the rate controller has
        # measured the link, and only then steps down: each step lower than the last, the first one
        # below the opening rate.
        down = float(start[start.index("--down") + 1])
        self.assertEqual(down, 300)
        measured = self.index(lines, self.MEASURED)
        self.assertTrue(sets)
        self.assertLess(n_start, measured)
        self.assertLess(measured, sets[0][0])
        steps = [float(c[c.index("--down") + 1]) for _, c in sets]
        self.assertEqual(steps, sorted(steps, reverse=True))
        self.assertLess(steps[0], down)
        # The videos it starts, it stops.
        self.assertIn("$H/desk --display $X video --stop", lines[-1])

    def test_it_names_the_loop_and_the_issue(self):
        section = self.section()
        self.assertTrue("heartbeat timeout" in section and self.ITEM in section, "the loop and its issue unnamed")
        # Starting the link with no limit loops too: it is not the README's advice.
        self.assertFalse("start the link with no limit" in section, "the no-limit way is still the advice")
        # Nor, since the fix, opening fast to step down: a desktop opens at the link's rate.
        self.assertFalse("Open a desktop fast" in section, "opening fast is still the advice")

    def test_its_link_lines_run(self):
        lines = self.block()
        for n, words in self.link_commands(lines):
            words = [w.replace("127.0.0.1:8443", f"127.0.0.1:{self.up.port}") for w in words]
            with self.subTest(line=lines[n]):
                link(*words, env=self.env)
        self.assertIn("No link is running", link("list", env=self.env))


if __name__ == "__main__":
    unittest.main()
