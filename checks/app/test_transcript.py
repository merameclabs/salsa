"""Tests of checks/app/transcript.py, the fake provider's transcripts: `python3 -I -m unittest
discover -s checks/app -p 'test_*.py'` (checks/app/gate.sh's `transcript.unit`)."""

import importlib.util
import json
import re
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
spec = importlib.util.spec_from_file_location("transcript", HERE / "transcript.py")
assert spec is not None and spec.loader is not None
t = importlib.util.module_from_spec(spec)
spec.loader.exec_module(t)


def answers(*steps: str) -> list[dict]:
    return [e["response"] for e in t.build(list(steps))["exchanges"]]


class Steps(unittest.TestCase):
    def test_a_terminal_run(self):
        a = answers("say", "I'll run it.", "shell", "printf salsa", "say", "Printed.", "done")
        self.assertEqual(len(a), 2)
        self.assertEqual(a[0]["stop_reason"], "tool_use")
        self.assertEqual(a[0]["content"], [
            {"type": "text", "text": "I'll run it."},
            {"type": "tool_use", "id": "toolu_0_0", "name": "shell", "input": {"command": "printf salsa"}}])
        self.assertEqual(a[1]["content"], [
            {"type": "text", "text": "Printed."},
            {"type": "tool_use", "id": "toolu_1_0", "name": "task_done", "input": {"summary": "Printed."}}])
        self.assertEqual([x["id"] for x in a], ["msg_0", "msg_1"])
        self.assertTrue(all(x["model"] == "claude-opus-5-5" and x["usage"] == {"input_tokens": 1500, "output_tokens": 60} for x in a))

    def test_calls_joined_into_one_turn_are_the_toolsets(self):
        (a, b) = answers("click", "683", "384", "+", "type", "salsa", "+", "key", "Return", "+", "screenshot", "done")
        self.assertEqual([(c["id"], c["name"], c.get("toolset_name"), c["input"]) for c in a["content"]], [
            ("toolu_0_0", "left_click", "computer", {"coordinate": [683, 384]}),
            ("toolu_0_1", "type", "computer", {"text": "salsa"}),
            ("toolu_0_2", "key", "computer", {"text": "Return"}),
            ("toolu_0_3", "screenshot", "computer", {})])
        self.assertEqual(b["content"], [{"type": "tool_use", "id": "toolu_1_0", "name": "task_done", "input": {"summary": "Done."}}])

    def test_without_plus_each_call_is_a_turn(self):
        a = answers("shell", "a", "shell", "b", "read", "f", "write", "f", "x\n")
        self.assertEqual([[c["name"] for c in x["content"]] for x in a], [["shell"], ["shell"], ["read_file"], ["write_file"]])
        self.assertEqual(a[3]["content"][0]["input"], {"path": "f", "content": "x\n"})

    def test_words_alone_and_empty(self):
        a = answers("chat", "Which file?", "empty")
        self.assertEqual(a[0]["stop_reason"], "end_turn")
        self.assertEqual(a[0]["content"], [{"type": "text", "text": "Which file?"}])
        self.assertEqual((a[1]["stop_reason"], a[1]["content"]), ("end_turn", []))
        # Words left at the end, with no call after them, are a turn in words alone too.
        self.assertEqual(answers("say", "Hm?")[0]["stop_reason"], "end_turn")

    def test_ask_person_with_a_field(self):
        (a,) = answers("key", "a", "+", "ask_person", "2fa", "The code", "with", "wait_seconds", "10", "+", "click", "10", "10")
        self.assertEqual([c["name"] for c in a["content"]], ["key", "ask_person", "left_click"])
        self.assertEqual(a["content"][1]["input"], {"kind": "2fa", "reason": "The code", "wait_seconds": 10})
        self.assertNotIn("toolset_name", a["content"][1])

    def test_show_with_clear(self):
        circle = [{"type": "circle", "rect": {"x": 600, "y": 300, "width": 200, "height": 40}, "label": "Password"}]
        (a,) = answers("show", json.dumps(circle), "with", "clear", "true", "+", "ask_person", "login", "Sign in")
        self.assertEqual([c["name"] for c in a["content"]], ["show_on_screen", "ask_person"])
        self.assertEqual(a["content"][0]["input"], {"marks": circle, "clear": True})
        self.assertNotIn("toolset_name", a["content"][0])
        # Each vendor's function call, its arguments as they are.
        b = t.build(["show", json.dumps(circle)], "openai")["exchanges"][0]["response"]
        self.assertEqual((b["output"][0]["name"], json.loads(b["output"][0]["arguments"])), ("show_on_screen", {"marks": circle}))
        g = t.build(["show", json.dumps(circle)], "gemini")["exchanges"][0]["response"]
        self.assertEqual((g["steps"][0]["name"], g["steps"][0]["arguments"]), ("show_on_screen", {"marks": circle}))
        with self.assertRaises(t.StepError):
            t.build(["show", '{"type": "point"}'])

    def test_message_person_with_its_link(self):
        (a,) = answers("message_person", "owen@example.test", "Approve CHG1", "with", "link", '"https://sn.example/CHG1"')
        self.assertEqual(a["content"][0]["name"], "message_person")
        self.assertEqual(a["content"][0]["input"], {"to": "owen@example.test", "text": "Approve CHG1", "link": "https://sn.example/CHG1"})
        self.assertNotIn("toolset_name", a["content"][0])
        self.assertEqual(t.faults(t.build(["message_person", "owen@example.test", "Approve"])), [])
        self.assertIn("isn't a Salsa user's email", " ".join(t.faults(t.build(["message_person", "owen", "Approve"]))))
        self.assertIn("isn't an https URL", " ".join(t.faults(t.build(["message_person", "o@x.test", "A", "with", "link", '"http://x"']))))

    def test_wait_for_with_its_fields(self):
        a = answers("say", "I wait.", "wait_for", "the file", "with", "check_every", "2", "with", "command", '"test -e f"',
                    "say", "Came.", "done")
        self.assertEqual([c["name"] for c in a[0]["content"] if c["type"] == "tool_use"], ["wait_for"])
        self.assertEqual(a[0]["content"][1]["input"], {"what": "the file", "check_every": 2, "command": "test -e f"})
        self.assertNotIn("toolset_name", a[0]["content"][1])
        self.assertEqual(a[1]["content"][1]["name"], "task_done")

    def test_use_skill_with_its_inputs(self):
        (a,) = answers("say", "I restart it.", "use_skill", "restart", '{"service": "nginx"}')
        self.assertEqual(a["content"][1]["name"], "use_skill")
        self.assertEqual(a["content"][1]["input"], {"name": "restart", "inputs": {"service": "nginx"}})
        self.assertNotIn("toolset_name", a["content"][1])
        self.assertEqual(a["stop_reason"], "tool_use")

    def test_other_members_tools_and_answers(self):
        ex = t.build(["computer", "scroll", '{"scroll_direction": "down"}', "tool", "new_tool", '{"x": 1}',
                      "stop", "max_tokens", "usage", "900", "8192", "answer", "200", '{"ok": true}', "raw", "502", "<html>"])["exchanges"]
        self.assertEqual(ex[0]["response"]["content"][0]["toolset_name"], "computer")
        self.assertEqual(ex[1]["response"]["stop_reason"], "max_tokens")
        self.assertEqual(ex[1]["response"]["usage"], {"input_tokens": 900, "output_tokens": 8192})
        self.assertEqual(ex[2], {"status": 200, "response": {"ok": True}})
        self.assertEqual(ex[3], {"status": 502, "raw": "<html>", "content_type": "text/html"})

    def test_a_turn_s_tokens_read_from_the_cache(self):
        # Each vendor says what it read from its prompt cache its own
        # way, and the turn's tokens are the same in all three.
        steps = ["shell", "true", "shell", "true", "usage", "3000", "70", "cached", "2900", "say", "Done.", "done", "cached", "0"]
        a, b, c = (e["response"]["usage"] for e in t.build(steps)["exchanges"])
        self.assertEqual(a, {"input_tokens": 1500, "output_tokens": 60})
        self.assertEqual(b, {"input_tokens": 100, "cache_read_input_tokens": 2900, "output_tokens": 70})
        self.assertEqual(c, {"input_tokens": 1500, "cache_read_input_tokens": 0, "output_tokens": 60})
        a, b, c = (e["response"]["usage"] for e in t.build(steps, "openai")["exchanges"])
        self.assertEqual(a, {"input_tokens": 1500, "output_tokens": 60, "total_tokens": 1560})
        self.assertEqual(b, {"input_tokens": 3000, "output_tokens": 70, "total_tokens": 3070, "input_tokens_details": {"cached_tokens": 2900}})
        self.assertEqual(c["input_tokens_details"], {"cached_tokens": 0})
        a, b, c = (e["response"]["usage"] for e in t.build(steps, "gemini")["exchanges"])
        self.assertEqual(a, {"total_input_tokens": 1500, "total_output_tokens": 60, "total_tokens": 1560})
        self.assertEqual(b, {"total_input_tokens": 3000, "total_output_tokens": 70, "total_tokens": 3070, "total_cached_tokens": 2900})
        self.assertEqual(c["total_cached_tokens"], 0)
        # More than the turn's input, twice, before its usage, or with no turn: refused.
        for wrong, why in ((["shell", "true", "cached", "1501"], "isn't some of the turn's 1500 input tokens"),
                           (["shell", "true", "cached", "-1"], "isn't some of the turn's"),
                           (["shell", "true", "cached", "10", "cached", "10"], "once a turn"),
                           (["shell", "true", "cached", "10", "usage", "900", "60"], "`usage` comes before"),
                           (["cached", "10"], "comes after a turn"),
                           (["answer", "200", "{}", "cached", "10"], "comes after a turn"),
                           (["shell", "true", "cached", "many"], "isn't a whole number")):
            with self.assertRaises(t.StepError) as e:
                t.build(wrong)
            self.assertIn(why, str(e.exception))

    def test_a_turn_s_thinking(self):
        # A thinking block heads its turn, whatever the turn holds, and the calls keep their ids.
        made = t.build(["say", "I look.", "screenshot", "thinking", "click", "1", "2", "+", "type", "hi", "thinking", "say", "Done.", "done"])
        first, second, third = (e["response"]["content"] for e in made["exchanges"])
        self.assertEqual([b["type"] for b in first], ["thinking", "text", "tool_use"])
        self.assertEqual(first[0], {"type": "thinking", "thinking": "", "signature": "sig_0"})
        self.assertEqual([b.get("id", b.get("signature")) for b in second], ["sig_1", "toolu_1_0", "toolu_1_1"])
        self.assertEqual([b["type"] for b in third], ["text", "tool_use"])
        for wrong, why in ((["thinking"], "comes after a turn"),
                           (["screenshot", "thinking", "thinking"], "once a turn"),
                           (["answer", "200", "{}", "thinking"], "comes after a turn")):
            with self.assertRaises(t.StepError) as e:
                t.build(wrong)
            self.assertIn(why, str(e.exception))
        for vendor in ("openai", "gemini"):
            with self.assertRaises(t.StepError) as e:
                t.build(["screenshot", "thinking"], vendor)
            self.assertIn("the Messages API's", str(e.exception))

    def test_an_answer_s_headers(self):
        ex = t.build(["answer", "429", '{"type": "error"}', "header", "retry-after", "1", "say", "Done.", "header", "x-a", "b"])["exchanges"]
        self.assertEqual(ex[0], {"status": 429, "response": {"type": "error"}, "headers": {"retry-after": "1"}})
        self.assertEqual(ex[1]["headers"], {"x-a": "b"})
        o = t.build(["answer", "529", "{}", "header", "retry-after", "2", "say", "Done.", "header", "x-a", "b"], vendor="openai")["exchanges"]
        self.assertEqual(o[0]["headers"], {"retry-after": "2"})
        self.assertEqual((o[1]["headers"], o[1]["response"]["object"]), ({"x-a": "b"}, "response"))
        for steps in (["header", "a", "b"], ["say", "x", "header", "a"], ["say", "x", "header", "a", "b\nc"]):
            with self.subTest(steps=steps), self.assertRaises(t.StepError):
                t.build(steps)

    def test_mistakes_are_refused(self):
        for steps in (["nope"], [], ["shell"], ["click", "1", "x"], ["+", "shell", "a"], ["shell", "a", "+"],
                      ["with", "a", "1"], ["chat", "x", "with", "a", "1"], ["tool", "x", "{"], ["raw", "200", "x", "stop", "end_turn"]):
            with self.subTest(steps=steps), self.assertRaises(t.StepError):
                t.build(steps)


class Cli(unittest.TestCase):
    def run_cli(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, "-I", str(HERE / "transcript.py"), *args], capture_output=True, text=True)

    def test_prints_vendor_pys_format(self):
        p = self.run_cli("say", "Done.", "done")
        self.assertEqual(p.returncode, 0, p.stderr)
        out = json.loads(p.stdout)
        self.assertEqual((out["vendor"], out["steps"]), ("anthropic", ["say", "Done.", "done"]))
        self.assertTrue(all(set(e) >= {"status", "response"} for e in out["exchanges"]))

    def test_a_call_names_its_target(self):
        out = t.build(["shell", "cat code", "on", "dev-ssh", "use_desktop", "dev-vnc", "done"])
        calls = [e["response"]["content"][0] for e in out["exchanges"]]
        self.assertEqual(calls[0]["input"], {"command": "cat code", "target": "dev-ssh"})
        self.assertEqual((calls[1]["name"], calls[1]["input"]), ("use_desktop", {"target": "dev-vnc"}))
        with self.assertRaises(t.StepError):
            t.build(["say", "Hi.", "on", "dev-ssh"])

    def test_a_mistake_fails_loudly(self):
        p = self.run_cli("say")
        self.assertEqual((p.returncode, p.stdout), (2, ""))
        self.assertIn("`say` takes 1 argument", p.stderr)


class Faults(unittest.TestCase):
    """`faults`: the calls the runner answers with an error, which only the model hears."""

    def faults(self, *steps: str, targets: list[tuple[str, bool | None]] | None = None) -> list[str]:
        return t.faults(t.build(list(steps)), targets)

    def test_a_right_transcript_has_none(self):
        both = [("dev-ssh", False), ("dev-vnc", True)]
        self.assertEqual(self.faults("say", "I run it.", "shell", "printf X", "say", "Printed.", "done"), [])
        self.assertEqual(self.faults("shell", "printf X", "on", "dev-ssh", "use_desktop", "dev-vnc", "click", "1", "1", "+",
                                     "type", "x", "ask_person", "login", "Sign in", "on", "dev-vnc", "done", targets=both), [])
        self.assertEqual(self.faults("wait_for", "the file", "with", "check_every", "2", "with", "until", "600", "with", "command",
                                     '"test -e f"', "done", targets=[("dev-ssh", False)]), [])
        self.assertEqual(self.faults("wait_for", "the page", "done", targets=[("dev-vnc", True)]), [])
        self.assertEqual(self.faults("ask_person", "2fa", "x" * 500, "with", "wait_seconds", "10", "done"), [])
        # What isn't a Messages answer has no calls to judge; nor has a transcript with no answer.
        self.assertEqual(self.faults("answer", "529", '{"type": "error"}', "raw", "502", "<html>", "answer", "200", "[1]"), [])
        self.assertEqual(t.faults({"exchanges": []}, [("a", None), ("b", None)]), [])
        self.assertEqual(t.faults({}), [])
        # Nor is a file of some other shape judged here: the vendor says what it makes of it.
        odd = {"exchanges": [5, {"response": []}, {"response": {"content": "x"}}, {"response": {"content": [1, {"type": "tool_use"}]}},
                             {"response": {"content": [{"type": "tool_use", "name": ["shell"], "input": "x"}]}}]}
        self.assertEqual(t.faults(odd, [("a", False)]), [])
        self.assertEqual(t.faults({"exchanges": 5}), [])
        self.assertEqual([len(calls) for calls in t.turns(odd)], [0, 0, 0, 1, 1])

    def test_a_step_of_a_run_over_several_targets_names_its_target(self):
        both = [("dev-ssh", False), ("dev-vnc", True)]
        (one,) = self.faults("say", "I run it.", "shell", "printf X", "done", targets=both)
        self.assertEqual(one, "answer 0's shell: a run over several targets takes each step's target, one of the run's SSH hosts "
                              "(dev-ssh): add `on TARGET` after the step")
        # One target: nothing to name. The computer's calls are on the desktop in use, and the end is the run's.
        self.assertEqual(self.faults("shell", "printf X", "done", targets=[("dev-ssh", False)]), [])
        self.assertEqual(self.faults("click", "1", "1", "+", "key", "Return", "screenshot", "done", targets=both), [])
        # Each of the runner's tools that takes one, by the answer it is in.
        got = self.faults("read", "f", "write", "f", "x", "+", "ask_person", "login", "Sign in", "tool", "use_desktop", "{}",
                          targets=[("a", None), ("b", None)])
        self.assertEqual([g.split(":")[0] for g in got],
                         ["answer 0's read_file", "answer 1's write_file", "answer 1's ask_person", "answer 2's use_desktop"])
        self.assertEqual([g.split(", one of the run's ")[1] for g in got],
                         ["targets (a, b): add `on TARGET` after the step"] * 4)  # of what kind each is isn't known
        # A target that isn't the run's, or is of the other kind (when the kinds are known).
        (one,) = self.faults("shell", "x", "on", "nope", targets=both)
        self.assertEqual(one, "answer 0's shell: its target 'nope' isn't one of the run's SSH hosts (dev-ssh)")
        (one,) = self.faults("shell", "x", "on", "dev-vnc", targets=both)
        self.assertIn("its target 'dev-vnc' isn't one of the run's SSH hosts (dev-ssh)", one)
        (one,) = self.faults("use_desktop", "dev-ssh", targets=both)
        self.assertIn("its target 'dev-ssh' isn't one of the run's desktops (dev-vnc)", one)
        (one,) = self.faults("shell", "x", "on", "nope", targets=[("dev-ssh", None), ("dev-vnc", True)])
        self.assertIn("its target 'nope' isn't one of the run's targets (dev-ssh)", one)
        (one,) = self.faults("shell", "x", "on", "a", targets=[("a", True), ("b", True)])
        self.assertIn("one of the run's SSH hosts, and it has none", one)
        self.assertEqual(self.faults("shell", "x", "on", "dev-vnc", "use_desktop", "dev-ssh",
                                     targets=[("dev-ssh", None), ("dev-vnc", None)]), [])
        # Its wait_for names the target it checks, which says whether it takes a command.
        (one,) = self.faults("wait_for", "the file", "with", "command", '"true"', targets=both)
        self.assertIn("a run over several targets takes each step's target, one of the run's targets (dev-ssh, dev-vnc)", one)
        self.assertEqual(self.faults("wait_for", "the file", "on", "dev-ssh", "with", "command", '"true"', targets=both), [])
        self.assertEqual(self.faults("wait_for", "the page", "on", "dev-vnc", targets=both), [])
        (one,) = self.faults("wait_for", "the file", "on", "dev-ssh", targets=both)
        self.assertIn("dev-ssh is an SSH host, where a wait runs a command until it exits 0", one)
        (one,) = self.faults("wait_for", "the page", "on", "dev-vnc", "with", "command", '"true"', targets=both)
        self.assertIn("dev-vnc is a desktop, where Salsa looks at the screen", one)
        (one,) = self.faults("wait_for", "it", "on", "nope", "with", "command", '"true"', targets=both)
        self.assertIn("its target 'nope' isn't one of the run's targets (dev-ssh, dev-vnc)", one)

    def test_an_ask_that_is_none(self):
        (one,) = self.faults("ask_person", "password", "Type it")
        self.assertEqual(one, "answer 0's ask_person: its kind 'password' is none of login, 2fa, captcha, approval, other")
        for steps, why in ((["ask_person", "login", " \n"], "its reason is 1 to 500 bytes"),
                           (["ask_person", "login", "é" * 251], "its reason is 1 to 500 bytes"),
                           (["ask_person", "login", "x", "with", "wait_seconds", "9"], "its wait_seconds 9 isn't a whole number from 10 to 3600"),
                           (["ask_person", "login", "x", "with", "wait_seconds", "3601"], "its wait_seconds 3601 isn't"),
                           (["ask_person", "login", "x", "with", "wait_seconds", "10.5"], "its wait_seconds 10.5 isn't"),
                           (["ask_person", "login", "x", "with", "wait_seconds", "true"], "its wait_seconds True isn't"),
                           (["tool", "ask_person", "{}"], "its kind None is none of")):
            with self.subTest(steps=steps):
                self.assertIn(why, " / ".join(self.faults(*steps)))

    def test_a_wait_that_is_none(self):
        ssh, desk = [("dev-ssh", False)], [("dev-vnc", True)]
        (one,) = self.faults("wait_for", "the file", targets=ssh)
        self.assertEqual(one, "answer 0's wait_for: dev-ssh is an SSH host, where a wait runs a command until it exits 0: add "
                              "`with command '\"test -e FILE\"'` after the step")
        (one,) = self.faults("wait_for", "the page", "with", "command", '"true"', targets=desk)
        self.assertIn("dev-vnc is a desktop, where Salsa looks at the screen: a wait there has no command", one)
        # The target's kind not known (no run, or a target the server didn't describe): either may be right.
        self.assertEqual(self.faults("wait_for", "it"), [])
        self.assertEqual(self.faults("wait_for", "it", "with", "command", '"true"', targets=[("x", None)]), [])
        for steps, why in ((["wait_for", " "], "what it waits for is 1 to 200 characters"),
                           (["wait_for", "x" * 201], "what it waits for is 1 to 200 characters"),
                           (["wait_for", "it", "with", "check_every", "1"], "its check_every 1 isn't a whole number of seconds from 2 to 86400"),
                           (["wait_for", "it", "with", "check_every", '"2"'], "its check_every '2' isn't"),
                           (["wait_for", "it", "with", "until", "0"], "its until 0 isn't a whole number of seconds, 1 or more"),
                           (["wait_for", "it", "with", "command", "5"], "its command is a shell command of 1 to 4000 characters"),
                           (["wait_for", "it", "with", "command", '" "'], "its command is a shell command"),
                           (["wait_for", "it", "with", "command", json.dumps("x" * 4001)], "its command is a shell command"),
                           (["shell", "a", "+", "wait_for", "it"], "a wait is its turn's only call"),
                           (["wait_for", "it", "+", "done"], "a wait is its turn's only call")):
            with self.subTest(steps=steps):
                self.assertIn(why, " / ".join(self.faults(*steps)))
        self.assertEqual(self.faults("wait_for", "x" * 200, "with", "check_every", "86400", "with", "command", json.dumps("x" * 4000)), [])


class TheRunnersTools(unittest.TestCase):
    """What the builder names is what the runner reads (crates/salsa-edge/src/runner/anthropic.rs):
    renamed there, this fails, and the builder is the one place to follow it."""

    def test_names(self):
        src = (ROOT / "crates/salsa-edge/src/runner/anthropic.rs").read_text()
        self.assertIn(f'const DONE_TOOL: &str = "{t.DONE_TOOL}";', src)
        self.assertIn(f'const ASK_TOOL: &str = "{t.ASK_TOOL}";', src)
        self.assertIn(f'const USE_DESKTOP: &str = "{t.USE_DESKTOP}";', src)
        self.assertIn(f'const WAIT_TOOL: &str = "{t.WAIT_TOOL}";', src)
        self.assertIn(f'const MESSAGE_TOOL: &str = "{t.MESSAGE_TOOL}";', src)
        self.assertIn(f'const SKILL_TOOL: &str = "{t.SKILL_TOOL}";', src)
        self.assertIn(f'const SHOW_TOOL: &str = "{t.SHOW_TOOL}";', src)
        # chat-slack-discord: the chats' own, since Slack and Discord.
        chats = (ROOT / "crates/salsa-edge/src/chat/mod.rs").read_text()
        self.assertIn(f"const MAX_MESSAGE: usize = {t.MAX_MESSAGE};", chats)
        for tool in ("shell", "read_file", "write_file"):
            self.assertIn(f'"name": "{tool}"', src)
        terminal = (ROOT / "crates/salsa-edge/src/runner/terminal.rs").read_text()
        self.assertIn('const TERMINAL_TOOL: &str = "terminal";', terminal)
        for member in ("left_click", "type", "key", "screenshot"):
            self.assertRegex(src, rf'"{member}"\s*(=>|\|)')
        self.assertEqual(re.findall(r'"toolset_name"\)\.and_then\(Value::as_str\) == Some\("(\w+)"\)', src), ["computer"])

    def test_what_faults_knows_is_the_runners(self):
        """`faults` refuses what the runner would: its kinds and limits are the runner's own."""
        src = (ROOT / "crates/salsa-edge/src/runner/anthropic.rs").read_text()
        kinds = re.search(r"const ASK_KINDS: \[&str; \d+\] = \[([^\]]*)\];", src)
        assert kinds is not None, "ASK_KINDS"
        self.assertEqual(tuple(re.findall(r'"([^"]+)"', kinds.group(1))), t.ASK_KINDS)
        every = re.search(r"const CHECK_EVERY_S: \(u64, u64, u64\) = \(([\d_]+), ([\d_]+), [\d_]+\);", src)
        assert every is not None, "CHECK_EVERY_S"
        self.assertEqual((int(every.group(1)), int(every.group(2))), t.CHECK_EVERY_S)
        self.assertIn(f"const MAX_WHAT: usize = {t.MAX_WHAT};", src)
        self.assertIn(f"const MAX_COMMAND: usize = {t.MAX_COMMAND};", src)
        # ask_person's wait and reason are request_human's.
        self.assertIn("DEFAULT_REQUEST_MS / 1000,\n        MIN_REQUEST_MS / 1000,\n        MAX_REQUEST_MS / 1000,", src)
        tools = (ROOT / "crates/salsa-edge/src/mcp/tools.rs").read_text()
        self.assertIn(f"const MIN_REQUEST_MS: u64 = {t.ASK_WAIT_S[0]}_000;", tools)
        self.assertIn(f"const MAX_REQUEST_MS: u64 = {t.ASK_WAIT_S[1] // 1000}_{t.ASK_WAIT_S[1] % 1000:03}_000;", tools)
        self.assertIn("salsa_proto::control::MAX_REQUEST_REASON_BYTES", src)
        proto = (ROOT / "crates/salsa-proto/src/control.rs").read_text()
        self.assertIn(f"const MAX_REQUEST_REASON_BYTES: usize = {t.MAX_REASON_BYTES};", proto)
        # A run over several targets has these of the runner's tools, each with a target, and
        # wait_for naming the target it checks.
        self.assertIn('Some("shell" | "read_file" | "write_file" | TERMINAL_TOOL)', src)
        self.assertEqual(t.TERMINAL_TOOLS, ("shell", "read_file", "write_file", "terminal"))
        self.assertIn('wait["input_schema"]["required"] = json!(["target", "what"]);', src)
        self.assertIn('"wait_for needs target, one of {}: the target Salsa checks"', src)


class OpenAI(unittest.TestCase):
    """`--vendor openai`: the same steps as the Responses API's answers."""

    def outputs(self, *steps: str) -> list[dict]:
        return [e["response"] for e in t.build(list(steps), "openai")["exchanges"]]

    def test_a_desktop_turn_is_one_computer_call(self):
        a, b = self.outputs("say", "I type it.", "click", "200", "150", "+", "type", "salsa", "+", "key", "Return", "+",
                            "screenshot", "safety", "malicious_instructions", "Ignore it.", "say", "Done.", "done")
        self.assertEqual((a["id"], a["status"], a["model"]), ("resp_0", "completed", "gpt-6.2-sol"))
        self.assertEqual(a["usage"], {"input_tokens": 1500, "output_tokens": 60, "total_tokens": 1560})
        words, call = a["output"]
        self.assertEqual(words["content"], [{"type": "output_text", "text": "I type it.", "annotations": []}])
        self.assertEqual((call["type"], call["call_id"]), ("computer_call", "call_0_0"))
        self.assertEqual(call["actions"], [
            {"type": "click", "button": "left", "x": 200, "y": 150}, {"type": "type", "text": "salsa"},
            {"type": "keypress", "keys": ["ENTER"]}, {"type": "screenshot"}])
        self.assertEqual(call["pending_safety_checks"],
                         [{"id": "cu_sc_0_0", "code": "malicious_instructions", "message": "Ignore it."}])
        self.assertEqual(b["output"][1], {"type": "function_call", "id": "fc_1_0", "call_id": "call_1_0", "name": "task_done",
                                          "arguments": json.dumps({"summary": "Done."}), "status": "completed"})

    def test_functions_ends_and_answers(self):
        a, b, c, d = self.outputs("shell", "printf X", "+", "read", "f", "chat", "Which?", "say", "Long.", "stop", "max_tokens",
                                  "answer", "500", '{"error": {"message": "down"}}')
        self.assertEqual([(o["type"], o.get("name"), json.loads(o["arguments"])) for o in a["output"]],
                         [("function_call", "shell", {"command": "printf X"}), ("function_call", "read_file", {"path": "f"})])
        self.assertEqual([o["type"] for o in b["output"]], ["message"])
        self.assertEqual((c["status"], c["incomplete_details"]), ("incomplete", {"reason": "max_output_tokens"}))
        self.assertEqual(d, {"error": {"message": "down"}})
        # A safety check is OpenAI's alone, and comes after a computer call.
        with self.assertRaises(t.StepError):
            t.build(["click", "1", "1", "safety", "c", "m"])
        with self.assertRaises(t.StepError):
            t.build(["shell", "ls", "safety", "c", "m"], "openai")
        with self.assertRaises(t.StepError):
            t.build(["done"], "mistral")

    def test_faults_read_its_calls(self):
        both = [("dev-ssh", False), ("dev-vnc", True)]
        tx = t.build(["shell", "printf X", "click", "1", "1", "ask_person", "nope", "Sign in", "on", "dev-vnc"], "openai")
        self.assertEqual(t.faults(tx, both), [
            "answer 0's shell: a run over several targets takes each step's target, one of the run's SSH hosts (dev-ssh): "
            "add `on TARGET` after the step",
            "answer 2's ask_person: its kind 'nope' is none of login, 2fa, captcha, approval, other"])

    def test_the_cli_takes_the_vendor(self):
        p = subprocess.run([sys.executable, "-I", str(HERE / "transcript.py"), "--vendor", "openai", "say", "Done.", "done"],
                           capture_output=True, text=True, check=False)
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(json.loads(p.stdout)["vendor"], "openai")

class GeminiTest(unittest.TestCase):
    """`--vendor gemini`: the same steps as the Interactions API's answers."""

    def outputs(self, *steps):
        return [e["response"] for e in t.build(list(steps), "gemini")["exchanges"]]

    def test_a_desktop_turn_is_its_functions(self):
        a, b = self.outputs("say", "I type it.", "click", "500", "500", "+", "type", "salsa", "+", "key", "Return", "+",
                            "screenshot", "safety", "require_confirmation", "In a terminal.", "say", "Done.", "done")
        self.assertEqual((a["id"], a["status"], a["model"]), ("int_0", "requires_action", "gemini-3.8-flash"))
        self.assertEqual(a["usage"], {"total_input_tokens": 1500, "total_output_tokens": 60, "total_tokens": 1560})
        self.assertEqual(a["steps"][0], {"type": "model_output", "content": [{"type": "text", "text": "I type it."}]})
        self.assertEqual([(s["id"], s["name"], s["arguments"]) for s in a["steps"][1:]], [
            ("fc_0_0", "click", {"x": 500, "y": 500, "safety_decision": {
                "decision": "require_confirmation", "explanation": "In a terminal."}}),
            ("fc_0_1", "type", {"text": "salsa"}), ("fc_0_2", "press_key", {"key": "enter"}),
            ("fc_0_3", "take_screenshot", {})])
        self.assertEqual(b["steps"][1], {"type": "function_call", "id": "fc_1_0", "name": "task_done",
                                         "arguments": {"summary": "Done."}})
        # The desktop's functions are the toolset's calls; the runner's own tools are not.
        self.assertEqual([[c.get("toolset_name") for c in turn] for turn in t.turns(t.build(
            ["click", "1", "1", "+", "computer", "scroll", '{"x": 1, "y": 1, "direction": "up"}', "say", "Done.", "done"],
            "gemini"))], [["computer", "computer"], [None]])

    def test_functions_ends_and_answers(self):
        a, b, c, d = self.outputs("shell", "printf X", "+", "read", "f", "chat", "Which?", "say", "Long.", "stop", "max_tokens",
                                  "answer", "500", '{"error": {"message": "down"}}')
        self.assertEqual([(s["type"], s["name"], s["arguments"]) for s in a["steps"]],
                         [("function_call", "shell", {"command": "printf X"}), ("function_call", "read_file", {"path": "f"})])
        self.assertEqual((b["status"], [s["type"] for s in b["steps"]]), ("completed", ["model_output"]))
        self.assertEqual(c["status"], "incomplete")
        self.assertEqual(d, {"error": {"message": "down"}})
        with self.assertRaises(t.StepError):
            t.build(["shell", "ls", "safety", "c", "m"], "gemini")

    def test_faults_read_its_calls(self):
        both = [("dev-ssh", False), ("dev-vnc", True)]
        tx = t.build(["shell", "printf X", "click", "1", "1", "ask_person", "nope", "Sign in", "on", "dev-vnc"], "gemini")
        self.assertEqual(t.faults(tx, both), [
            "answer 0's shell: a run over several targets takes each step's target, one of the run's SSH hosts (dev-ssh): "
            "add `on TARGET` after the step",
            "answer 2's ask_person: its kind 'nope' is none of login, 2fa, captcha, approval, other"])

    def test_typing_carries_its_arguments_and_refuses_the_rest(self):
        # type's press_enter and clear_before_typing are Gemini's (runner/gemini.rs presses Enter after the text).
        (a,) = self.outputs("type", "salsa", "with", "press_enter", "true", "+", "type", "x", "with",
                            "clear_before_typing", "true", "+", "type", "y")
        self.assertEqual([s["arguments"] for s in a["steps"]], [
            {"text": "salsa", "press_enter": True}, {"text": "x", "clear_before_typing": True}, {"text": "y"}])
        self.assertIn('i.get("press_enter")', (HERE.parent.parent / "crates/salsa-edge/src/runner/gemini.rs").read_text())
        # A field the mapping can't carry is refused, with either vendor, never dropped.
        for vendor, steps, said in [
            ("gemini", ["type", "hi", "with", "intent", '"Type."'], "`type` with intent: with --vendor gemini it takes "
             "press_enter, clear_before_typing beside its own"),
            ("gemini", ["click", "1", "1", "with", "button", '"right"'], "`click` with button: with --vendor gemini it "
             "takes no field beside its own, so Gemini's function would leave it out. Write `computer NAME JSON`"),
            ("gemini", ["key", "Return", "with", "a", "1", "with", "b", "2"], "`key` with a, b:"),
            ("gemini", ["screenshot", "with", "a", "1"], "`screenshot` with a:"),
            ("openai", ["type", "hi", "with", "press_enter", "true"], "`type` with press_enter: with --vendor openai it "
             "takes no field beside its own, so OpenAI's action would leave it out"),
        ]:
            with self.subTest(vendor=vendor, steps=steps):
                with self.assertRaises(t.StepError) as e:
                    t.build(steps, vendor)
                self.assertIn(said, str(e.exception))
        # `computer NAME JSON` is the function as it is; Claude's transcript keeps every field.
        (c,) = self.outputs("computer", "type", '{"text": "hi", "intent": "Type."}')
        self.assertEqual(c["steps"][0]["arguments"], {"text": "hi", "intent": "Type."})
        claude = t.build(["type", "hi", "with", "press_enter", "true"])["exchanges"][0]["response"]["content"]
        self.assertEqual((claude[0]["input"], "short" in claude[0]), ({"text": "hi", "press_enter": True}, False))
        p = subprocess.run([sys.executable, "-I", str(HERE / "transcript.py"), "--vendor", "gemini", "type", "hi", "with",
                            "intent", '"x"'], capture_output=True, text=True, check=False)
        self.assertEqual(p.returncode, 2)
        self.assertIn("`type` with intent", p.stderr)

    def test_its_functions_are_the_runner_s(self):
        rust = (HERE.parent.parent / "crates/salsa-edge/src/runner/gemini.rs").read_text()
        block = rust.split("pub(crate) const FUNCTIONS", 1)[1].split("];", 1)[0]
        self.assertEqual(tuple(re.findall(r'"([a-z_]+)"', block)), t.GEMINI_FUNCTIONS)


if __name__ == "__main__":
    unittest.main()
