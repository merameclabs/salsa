"""Tests of checks/app/vendor.py, the fake provider: `python3 -I -m unittest discover -s checks/app
-p 'test_*.py'` (checks/app/gate.sh's `transcript.unit`)."""

import base64
import json
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent


class Vendor:
    """vendor.py on a free port, with a transcript of `count` answers whose ids are msg_0, msg_1…"""

    def __init__(self, count: int, *flags: str):
        self.dir = tempfile.TemporaryDirectory()
        d = Path(self.dir.name)
        exchanges = [{"status": 200, "response": {"id": f"msg_{i}"}} for i in range(count)]
        (d / "t.json").write_text(json.dumps({"exchanges": exchanges}))
        self.log = d / "log"
        self.proc = subprocess.Popen(
            [sys.executable, "-I", str(HERE / "vendor.py"), str(d / "t.json"), "--port-file", str(d / "port"),
             "--log", str(self.log), "--key-sha256", "0" * 64, *flags],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        assert self.proc.stderr is not None
        self.stderr = self.proc.stderr
        deadline = time.monotonic() + 20
        while not (d / "port").exists():
            if self.proc.poll() is not None or time.monotonic() > deadline:
                raise AssertionError(f"vendor.py didn't start: {self.stderr.read().decode()}")
            time.sleep(0.02)
        self.url = f"http://127.0.0.1:{(d / 'port').read_text()}/v1/messages"

    def ask(self, body) -> tuple[int, dict]:
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        req = urllib.request.Request(self.url, data=data, method="POST", headers={"x-api-key": "k"})
        try:
            with urllib.request.urlopen(req, timeout=20) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            with e:
                return e.code, json.loads(e.read())

    def close(self):
        self.proc.terminate()
        self.proc.wait(10)
        self.stderr.close()
        self.dir.cleanup()


def conversation(answers: int, words: int = 0) -> dict:
    """A Messages request whose conversation holds `answers` of the model's answers, and `words`
    messages of the person's sent mid-run (joined to the last user message, as the runner does)."""
    messages = [{"role": "user", "content": [{"type": "text", "text": "Check this machine"}]}]
    for i in range(answers):
        messages.append({"role": "assistant", "content": [{"type": "text", "text": f"answer {i}"}]})
        messages.append({"role": "user", "content": [{"type": "tool_result", "tool_use_id": f"t{i}", "content": "ok"}]})
    for i in range(words):
        messages[-1]["content"].append({"type": "text", "text": f"the person: {i}"})
    return {"model": "m", "max_tokens": 10, "messages": messages}


class ByTurn(unittest.TestCase):
    """--by-turn: each run's conversation gets the transcript from its beginning (a run stopped
    part-way put every later run of `pair demo`'s model out of step)."""

    def setUp(self):
        self.v = Vendor(3, "--by-turn")
        self.addCleanup(self.v.close)

    def id_of(self, body) -> str:
        status, answer = self.v.ask(body)
        self.assertEqual(status, 200, answer)
        return answer["id"]

    def test_each_conversation_starts_from_the_beginning(self):
        # A run that got two answers, then was stopped: the next run starts at the first.
        self.assertEqual([self.id_of(conversation(n)) for n in (0, 1)], ["msg_0", "msg_1"])
        self.assertEqual([self.id_of(conversation(n)) for n in (0, 1, 2)], ["msg_0", "msg_1", "msg_2"])

    def test_two_runs_at_once_and_a_message_mid_run(self):
        self.assertEqual(self.id_of(conversation(0)), "msg_0")
        self.assertEqual(self.id_of(conversation(0)), "msg_0")  # another run, beside it
        self.assertEqual(self.id_of(conversation(1, words=2)), "msg_1")  # the person said something
        self.assertEqual(self.id_of(conversation(1)), "msg_1")
        # The same turn asked again (a retry) gets the same answer.
        self.assertEqual(self.id_of(conversation(2)), "msg_2")
        self.assertEqual(self.id_of(conversation(2)), "msg_2")

    def test_past_the_end_and_no_conversation(self):
        self.assertEqual(self.v.ask(conversation(3)), (500, {"type": "error", "error": {
            "type": "transcript_exhausted", "message": "no more exchanges"}}))
        for body in ({"model": "m"}, b"not json"):
            status, answer = self.v.ask(body)
            self.assertEqual((status, answer["error"]["type"]), (400, "no_conversation"))
        lines = [json.loads(line) for line in self.v.log.read_text().splitlines()]
        self.assertEqual([line["n"] for line in lines], [3, None, None])


class InOrder(unittest.TestCase):
    """Without --by-turn, the Nth request gets the Nth answer, whatever its conversation."""

    def test_the_nth_request_gets_the_nth_answer(self):
        v = Vendor(2)
        self.addCleanup(v.close)
        self.assertEqual([v.ask(conversation(0))[1].get("id") for _ in range(2)], ["msg_0", "msg_1"])
        self.assertEqual(v.ask(conversation(0))[0], 500)

    def test_by_turn_refuses_redo_dropped(self):
        p = subprocess.run([sys.executable, "-I", str(HERE / "vendor.py"), "t.json", "--port-file", "p", "--log", "l",
                            "--key-sha256", "0", "--by-turn", "--redo-dropped"], capture_output=True, text=True)
        self.assertEqual(p.returncode, 2)
        self.assertIn("one or the other", p.stderr)


class Pace(unittest.TestCase):
    """--pace S: every answer waits S seconds (scale-lab's runs, each turn S seconds apart), and two
    at once wait side by side, not one after the other."""

    def test_each_answer_waits_and_two_wait_side_by_side(self):
        v = Vendor(3, "--by-turn", "--pace", "0.6")
        self.addCleanup(v.close)
        t = time.monotonic()
        self.assertEqual(v.ask(conversation(0))[1].get("id"), "msg_0")
        self.assertGreaterEqual(time.monotonic() - t, 0.6)
        got: list = []
        two = [threading.Thread(target=lambda n=n: got.append(v.ask(conversation(n))[1].get("id"))) for n in (1, 2)]
        t = time.monotonic()
        for th in two:
            th.start()
        for th in two:
            th.join()
        self.assertEqual(sorted(got), ["msg_1", "msg_2"])
        self.assertLess(time.monotonic() - t, 1.2)

    def test_a_negative_pace_is_refused(self):
        p = subprocess.run([sys.executable, "-I", str(HERE / "vendor.py"), "t.json", "--port-file", "p", "--log", "l",
                            "--key-sha256", "0", "--pace", "-1"], capture_output=True, text=True)
        self.assertEqual(p.returncode, 2)
        self.assertIn("--pace", p.stderr)


def results(*blocks) -> dict:
    """A Messages request whose model answered once, and whose next message is `blocks`."""
    body = conversation(1)
    body["messages"][-1]["content"] = list(blocks)
    return body


def result(content, error: bool) -> dict:
    block = {"type": "tool_result", "tool_use_id": "t0", "content": content}
    if error:
        block["is_error"] = True
    return block


TEXT = {"type": "text", "text": "Not run: the screen changed."}
IMAGE = {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo"}}


class Refuses(unittest.TestCase):
    """What the Messages API refuses of a turn's results: an errored `tool_result` that holds
    anything but text. Probed on the API, 2026-12-02."""

    def test_an_errored_result_with_a_screenshot_is_a_400_in_the_api_s_words(self):
        for flags in ((), ("--by-turn",)):
            v = Vendor(2, *flags)
            self.addCleanup(v.close)
            # The second result of the third message, as the API names it.
            status, answer = v.ask(results(result([TEXT], True), result([TEXT, IMAGE], True)))
            self.assertEqual((status, answer), (400, {"type": "error", "error": {
                "type": "invalid_request_error",
                "message": "messages.2.content.1.tool_result: all content must be type `text` if `is_error` is true"}}))
            # It used up no answer: the next request gets the one it would have.
            self.assertEqual(v.ask(results(result([TEXT], True), IMAGE))[1].get("id"), "msg_0" if not flags else "msg_1")
            lines = [json.loads(line) for line in v.log.read_text().splitlines()]
            self.assertEqual([line["n"] for line in lines], [None, 0 if not flags else 1])
            self.assertEqual(lines[0]["refused"], answer["error"]["message"])
            self.assertNotIn("refused", lines[1])

    def test_what_the_api_takes_is_answered(self):
        v = Vendor(5)
        self.addCleanup(v.close)
        for body in (
            results(result([TEXT, IMAGE], False)),  # a result that isn't an error holds its screen
            results(result([TEXT], True), IMAGE, TEXT),  # the screen after the results
            results(result("exit 1", True)),  # an errored result in words alone
            results(result([], True)),
            {"input": [result([TEXT, IMAGE], True)]},  # another vendor's request: not the Messages API's
        ):
            self.assertEqual(v.ask(body)[0], 200, body)



def png(width: int, height: int, pixel) -> bytes:
    """An 8-bit RGB PNG of `pixel(x, y)`, its rows filtered in turn by each of PNG's five filters."""
    rows, prev = [], bytes(width * 3)
    for y in range(height):
        raw = bytes(c for x in range(width) for c in pixel(x, y))
        kind, out = y % 5, bytearray()
        for i, v in enumerate(raw):
            a, b, c = raw[i - 3] if i >= 3 else 0, prev[i], prev[i - 3] if i >= 3 else 0
            if kind == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                guess = a if pa <= pb and pa <= pc else b if pb <= pc else c
            else:
                guess = (0, a, b, (a + b) >> 1)[kind]
            out.append((v - guess) & 255)
        rows.append(bytes([kind]) + bytes(out))
        prev = raw

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"".join(rows))) + chunk(b"IEND", b""))


def screen(mark, media_type: str = "image/png") -> dict:
    """A Messages request whose newest screenshot is a page with a stripe of `mark` (r, g, b) at its
    left edge, or none (None), over a gradient that every filter has work in."""
    def pixel(x: int, y: int) -> tuple[int, int, int]:
        if mark is not None and x < 16 and 10 <= y < 30:
            return mark
        return ((x * 7 + y) % 256, (y * 5) % 256, 200)

    data = base64.b64encode(png(64, 40, pixel)).decode() if media_type == "image/png" else "/9j/4AAQ"
    image = {"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data}}
    return results(result([TEXT, image], False))


class Seen(unittest.TestCase):
    """--seen N: exchange N waits until the screenshot it is sent shows the page's ready mark, and
    a request before then gets the look (else the page's word comes before the picture of it,
    and the act after it meets the picture of what came before)."""

    def setUp(self):
        self.d = tempfile.TemporaryDirectory()
        self.addCleanup(self.d.cleanup)
        self.ready = Path(self.d.name) / "sec-new-1"
        self.ready.write_text("#ff0080")
        # msg_0, msg_1 the transcript's turns, msg_2 its look.
        self.v = Vendor(3, "--hold", f"1:{self.ready}", "--seen", "1", "--look", "2")
        self.addCleanup(self.v.close)

    def test_a_screen_without_the_mark_gets_looks_until_it_shows_it(self):
        self.assertEqual(self.v.ask(screen(None))[1]["id"], "msg_0")
        self.assertEqual(self.v.ask(screen(None))[1]["id"], "msg_2_look1")
        self.assertEqual(self.v.ask(screen((0, 255, 128)))[1]["id"], "msg_2_look2")  # the page before's
        self.assertEqual(self.v.ask(screen((250, 6, 120)))[1]["id"], "msg_1")
        lines = [json.loads(line) for line in self.v.log.read_text().splitlines()]
        self.assertEqual([(line["n"], line.get("look")) for line in lines], [(0, None), (None, 1), (None, 1), (1, None)])

    def test_a_screenshot_it_cant_read_shows_the_mark(self):
        self.v.ask(screen(None))
        self.assertEqual(self.v.ask(screen(None, "image/jpeg"))[1]["id"], "msg_1")
        self.v.proc.terminate()
        self.v.proc.wait(10)
        self.assertIn("a screenshot (image/jpeg) this can't read", self.v.stderr.read().decode())

    def test_it_needs_a_hold_and_a_look(self):
        t = Path(self.d.name) / "t.json"
        t.write_text(json.dumps({"exchanges": [{"status": 200, "response": {}}] * 3}))
        for flags in (("--seen", "1", "--look", "2"), ("--hold", "1:f", "--seen", "1"),
                      ("--hold", "1:f", "--seen", "1", "--look", "9"),
                      ("--hold", "1:f", "--seen", "1", "--look", "2", "--by-turn")):
            p = subprocess.run([sys.executable, "-I", str(HERE / "vendor.py"), str(t), "--port-file", "p", "--log", "l",
                                "--key-sha256", "0", *flags], capture_output=True, text=True)
            self.assertEqual(p.returncode, 2, flags)
            self.assertIn("--seen", p.stderr, flags)


if __name__ == "__main__":
    unittest.main()
