"""own-machine, where a real model's browser and shell run: what is seen from inside is alice's
machine on a network of its own, and own-look stops a program that was started any other way.
Run by the check harness.agent-run.unit."""

import contextlib
import importlib.machinery
import importlib.util
import os
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import unittest
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent


def own_look(where: Path = HERE):
    loader = importlib.machinery.SourceFileLoader("own_look", str(where / "own-look"))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader("own_look", loader))
    loader.exec_module(module)
    return module


class BareDesktop(unittest.TestCase):
    def test_no_shell_of_this_machine_is_left_on_the_desktop(self):
        """As `salsa-dev testenv vnc` starts one: an X server and an xterm with a shell in it."""
        look = own_look()
        x = subprocess.Popen(["Xvfb", "-displayfd", "1", "-nolisten", "tcp"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.addCleanup(x.stdout.close)
        self.addCleanup(x.wait)
        self.addCleanup(x.terminate)
        env = {**os.environ, "DISPLAY": f":{x.stdout.readline().strip()}"}
        with tempfile.TemporaryDirectory() as home:
            term = subprocess.Popen(["xterm", "-geometry", "100x30+0+0", "-e", "bash", "--noprofile", "--norc"], cwd=home, env={**env, "HOME": home}, stderr=subprocess.DEVNULL)
            self.addCleanup(term.wait)
            self.addCleanup(term.terminate)
            look.bare(env["DISPLAY"], os.getpid())
            self.assertNotIn("bash", look.below(term.pid).values())
            subprocess.run(["xdotool", "mousemove", "100", "100", "type", "touch leaked\n"], env=env, check=True)
            time.sleep(0.5)
            self.assertNotIn("leaked", os.listdir(home))
            self.assertIsNone(term.poll())


class OwnMachine(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="own-machine-", dir="/var/tmp")
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        for d in ("machine", "alice", "shared"):
            (self.dir / d).mkdir()
        (self.dir / "alice" / "notes.txt").write_text("hers\n")
        (self.dir / "shared" / "tool").write_text("shared\n")

    def cmd(self, *cmd: str, net: tuple = ()) -> list:
        return [HERE / "own-machine", self.dir / "machine", self.dir / "alice", *net, "--see", self.dir / "shared", "/tmp/s", *cmd]

    def inside(self, script: str, net: tuple = ()) -> str:
        env = {**os.environ, "MAIL_KEY": "mk-of-this-machine", "DISPLAY": ":0"}
        # Started with a connection for its input, and another open.
        ours, theirs = socket.socketpair()
        with ours, theirs:
            p = subprocess.run(self.cmd("sh", "-c", script, net=net), env=env, stdin=theirs, pass_fds=[ours.fileno()],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=60)
        self.assertEqual(p.returncode, 0, p.stderr)
        return p.stdout

    def test_it_is_alice_s_and_shows_nothing_of_this_one(self):
        self.assertEqual(self.inside("id -un; uname -n; ls /home; cat ~/notes.txt /tmp/s/tool").split(), ["alice", "office", "alice", "hers", "shared"])
        self.assertLessEqual(set(self.inside("ls /").split()), own_look().ROOT_OF_ALICE)
        self.assertEqual(self.inside("ls /tmp /root /var/tmp /dev/shm | grep -v :").split(), ["s"])
        self.assertEqual(self.inside("ls /dev/pts").split(), ["ptmx"])
        # The folder this test is in, and the home of whoever runs it.
        for path in {self.dir, HERE} | ({Path.home()} - {Path("/home/alice")}):
            self.assertEqual(self.inside(f"[ -e '{path}' ] || echo none"), "none\n", path)

    def test_no_process_and_no_key_of_this_one_is_in_reach(self):
        seen = self.inside("env; cat /proc/[0-9]*/environ | tr '\\0' '\\n'")
        self.assertNotIn("mk-of-this-machine", seen)
        self.assertNotIn("DISPLAY", seen)
        self.assertLess(len(self.inside("ls -d /proc/[0-9]*").split()), 6)

    def test_only_her_home_can_be_changed(self):
        self.inside("echo more >> ~/notes.txt; ! touch /tmp/s/new /usr/new 2>/dev/null; ! umount /home/alice 2>/dev/null")
        self.assertEqual((self.dir / "alice" / "notes.txt").read_text(), "hers\nmore\n")
        self.assertEqual(os.listdir(self.dir / "shared"), ["tool"])

    def serve(self, answer=lambda said: said) -> int:
        """A server on this machine's 127.0.0.1 that answers what it is sent, and its port."""
        server = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(server.close)

        def serve():
            with contextlib.suppress(OSError):
                while True:
                    with server.accept()[0] as s:
                        s.sendall(answer(s.recv(1000)))
        threading.Thread(target=serve, daemon=True).start()
        return server.getsockname()[1]

    def test_the_network_is_her_own(self):
        """Of this machine's, the port that is carried and no other; no abstract socket, no way out."""
        carried, other = self.serve(), self.serve()
        abstract = socket.socket(socket.AF_UNIX)
        self.addCleanup(abstract.close)
        abstract.bind("\0own-machine-" + str(os.getpid()))
        abstract.listen()
        script = f"""python3 -I - <<'E'
import errno, os, socket
def said(family, where):
    with socket.socket(family) as s:
        try:
            s.connect(where)
            s.sendall(b"CONNECT 192.0.2.1:443 HTTP/1.1")
            return s.recv(100).decode()
        except OSError as e:
            return errno.errorcode[e.errno]
for port in ({carried}, {other}): print(said(socket.AF_INET, ("127.0.0.1", port)))
print(said(socket.AF_INET, ("192.0.2.1", 443)))
print(said(socket.AF_UNIX, "\\0own-machine-{os.getpid()}"))
print([l.split(":")[0].strip() for l in open("/proc/net/dev")][2:], "@" in open("/proc/net/unix").read(), len(open("/proc/net/route").readlines()))
print([p for p in os.listdir("/proc/1/fd") if "socket" in os.readlink("/proc/1/fd/" + p)])
E"""
        # Words that ask a proxy for another address come to the one server like any others.
        self.assertEqual(self.inside(script, net=("--out", str(carried))).splitlines(),
                         ["CONNECT 192.0.2.1:443 HTTP/1.1", "ECONNREFUSED", "ENETUNREACH", "ECONNREFUSED", "['lo', 'office0'] False 1", "[]"])

    def test_only_a_port_of_127_0_0_1_is_carried(self):
        for port in ("192.0.2.1:443", "example.com", "0", "65536", "-1", ""):
            p = subprocess.run(self.cmd("true", net=("--out", port)), capture_output=True, text=True, timeout=60)
            self.assertNotEqual(p.returncode, 0, port)
            self.assertIn("isn't a port", p.stderr)

    def test_a_port_of_hers_is_carried_in_and_the_carriers_end_with_her(self):
        server = "import signal, sys, http.server as h; signal.signal(15, lambda *_: sys.exit(7)); s = h.HTTPServer(('127.0.0.1', 2222), h.SimpleHTTPRequestHandler); print('up', flush=True); s.serve_forever()"
        file = self.dir / "a port"
        for sig, code in ((15, 7), (9, -9)):
            child = subprocess.Popen(self.cmd("python3", "-I", "-c", server, net=("--in", "2222", str(file), "--out", str(self.serve()))),
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
            self.assertEqual(child.stdout.readline(), "up\n")
            port = int(file.read_text())
            with urllib.request.urlopen(f"http://127.0.0.1:{port}/", timeout=10) as r:
                self.assertIn("notes.txt", r.read().decode())
            child.send_signal(sig)
            self.assertEqual(child.wait(20), code)
            child.stdout.close()
            until = time.time() + 10
            while time.time() < until:
                try:
                    socket.create_connection(("127.0.0.1", port), 1).close()
                except ConnectionRefusedError:
                    break
                time.sleep(0.05)
            else:
                self.fail("the port is still carried")

    def test_own_look_sees_that_the_network_is_her_own(self):
        look, port = own_look(), self.serve(lambda _: b"")
        look.network([port], ["https://192.0.2.7/api"])
        # What would carry the way to the model's API is refused before anything is started.
        with self.assertRaisesRegex(RuntimeError, "must never reach"):
            look.network([port], [f"http://localhost:{port}"])
        # A machine on this one's network, as own-machine without own-network would make it, and one that carries nothing.
        for sham, why in (("while [ $1 = --out ]; do shift 2; done; exec \"$@\"", "would reach this machine's network"),
                          (f"while [ $1 = --out ]; do shift 2; done; exec '{HERE}/own-network' \"$@\"", "isn't reached")):
            tools = Path(tempfile.mkdtemp(dir=self.dir))
            for name in ("own-machine", "own-look"):
                shutil.copy(HERE / name, tools)
            (tools / "own-network").write_text(f"#!/bin/sh\n{sham}\n")
            (tools / "own-network").chmod(0o755)
            self.assertRaisesRegex(RuntimeError, why, own_look(tools).network, [], ["https://192.0.2.7/api"])

    def test_own_look_sees_whose_machine_a_program_is_on(self):
        look = own_look()
        script = "sleep 60 & echo up; wait"
        for cmd, fine in ((self.cmd("sh", "-c", script), True), (["sh", "-c", f"{script}; :"], False)):
            child = subprocess.Popen(cmd, stdout=subprocess.PIPE, text=True, start_new_session=True)
            try:
                self.assertEqual(child.stdout.readline(), "up\n")
                if fine:
                    look.processes(child.pid, "sleep")
                else:
                    self.assertRaisesRegex(RuntimeError, "sees this machine", look.processes, child.pid, "sleep")
            finally:
                os.killpg(child.pid, 9)
                child.wait()
                child.stdout.close()


if __name__ == "__main__":
    unittest.main()
