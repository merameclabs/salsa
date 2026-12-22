"""deep_pins.py's rules: the deep gate lines whose scripts pin what a change alters.

    python3 -m unittest discover -s tools/checks -p 'test_deep_pins.py'   (`scratch.deep-pins`)
"""

from __future__ import annotations

import subprocess
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import deep_pins as P  # noqa: E402

FIXTURES = Path(__file__).resolve().parent / "testdata/pins/deep"


def diff(path: str, old: str, new: str) -> str:
    """A unified diff of one file, as git writes it (`git diff --no-index`, its paths made the repository's)."""
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        a, b = Path(d, "a"), Path(d, "b")
        a.write_text(old)
        b.write_text(new)
        out = subprocess.run(["git", "diff", "--no-index", "-U3", "--no-color", str(a), str(b)],
                             capture_output=True, text=True).stdout
    lines = out.splitlines()
    head = [f"diff --git a/{path} b/{path}", f"--- a/{path}", f"+++ b/{path}"]
    return "\n".join(head + [l for l in lines if not l.startswith(("diff ", "index ", "--- ", "+++ "))]) + "\n"


def run(path: str, old: str, new: str, scripts: dict[str, dict[str, str]]):
    return P.select(P.hunks_of(diff(path, old, new)), lambda p: old if p == path else None,
                    lambda p: new if p == path else None, scripts)


RUST_OLD = """pub struct Ticket {
    pub principal: Principal,
    pub jti: String,
    pub expires_at: i64,
    pub edge: String,
}
"""
RUST_NEW = RUST_OLD.replace("    pub edge: String,\n", "    pub edge: String,\n    pub login: Option<String>,\n")
JSON_OLD = """fn link(&self) -> Value {
    match self {
        Self::Quic { window } => serde_json::json!({"transport": "quic", "send_window": window}),
        Self::Wss => serde_json::json!({"transport": "wss", "send_window": null}),
    }
}
"""
JSON_NEW = JSON_OLD.replace('serde_json::json!({"transport": "wss", "send_window": null})', "link.json()")


class Shapes(unittest.TestCase):
    def test_a_field_s_siblings_are_its_struct_s(self):
        fields = P.changed_fields(P.hunks_of(diff("crates/x/src/t.rs", RUST_OLD, RUST_NEW)),
                                  lambda p: RUST_OLD, lambda p: RUST_NEW)
        self.assertEqual(fields, [("crates/x/src/t.rs", "login", {"principal", "jti", "expires_at", "edge"}, "edge")])

    def test_a_key_s_siblings_are_its_object_s_not_a_comment_s_nor_a_string_s(self):
        old = '// {"transport": "x", "other": 1}\nlet a = json!({"transport": "wss", "b": "{\\"c\\": 1}", "send_window": null});\n'
        shape = P.shape_of("crates/x/src/a.rs", old)
        self.assertEqual([n for n, _ in shape.at_line(2)], ["transport", "b", "send_window"])
        self.assertEqual(shape.at_line(1), [])

    def test_a_moved_field_and_a_test_s_count_for_nothing(self):
        moved = RUST_OLD.replace("    pub jti: String,\n", "") + "pub struct Other {\n    pub jti: String,\n}\n"
        self.assertEqual(P.changed_fields(P.hunks_of(diff("crates/x/src/t.rs", RUST_OLD, moved)),
                                          lambda p: RUST_OLD, lambda p: moved), [])
        self.assertEqual(P.changed_fields(P.hunks_of(diff("crates/x/src/t_tests.rs", RUST_OLD, RUST_NEW)),
                                          lambda p: RUST_OLD, lambda p: RUST_NEW), [])


class Pins(unittest.TestCase):
    SCRIPT = """jq -e '.link == {"transport": "wss", "send_window": null}' f
jq -e "(.body | keys == [\\"edge\\", \\"expires_at\\", \\"ticket\\", \\"webtransport\\"])" f
jq -e '(keys_unsorted | last) == "request" and .picture == [1280, 720] and .layers == 2' f
"""

    def test_a_script_s_comparisons_of_keys_and_values(self):
        pins = P.pins_of(self.SCRIPT)
        self.assertEqual(pins.keys, [(1, frozenset({"transport", "send_window"}), False),
                                     (2, frozenset({"edge", "expires_at", "ticket", "webtransport"}), False),
                                     (3, frozenset({"request"}), True)])
        self.assertEqual(pins.values, {("layers", "2"): 3})

    def test_a_shared_script_is_each_line_s_branch(self):
        text = "prelude\ncase $MODE in\n  a)\n    jq '. == {\"x1\": 1, \"y1\": 2}'\n    ;;\n  b)\n    jq '.n == 3'\n    ;;\nesac\n"
        self.assertEqual(P.pins_of(P.narrow(text, ["a"])).values, {})
        self.assertEqual(P.pins_of(P.narrow(text, ["b"])).keys, [])
        self.assertEqual(P.narrow(text, ["c"]), text)
        self.assertEqual(P.narrow(text, ["b"]).count("\n"), text.count("\n"))  # a pin's line stays the file's


class Select(unittest.TestCase):
    def test_a_struct_s_new_field_picks_the_line_that_pins_its_siblings(self):
        scripts = {"12.tickets.handoff": {"h.sh": Pins.SCRIPT}, "99.other": {"o.sh": "jq '.a == 1'"}}
        picked, _ = run("crates/x/src/t.rs", RUST_OLD, RUST_NEW, scripts)
        self.assertEqual([p.line for p in picked], ["12.tickets.handoff"])
        self.assertIn("'edge', 'expires_at'", picked[0].why)
        self.assertEqual(picked[0].path, "crates/x/src/t.rs")

    def test_a_removed_object_picks_the_line_that_compares_it_whole(self):
        run_, _ = run("crates/x/src/hub.rs", JSON_OLD, JSON_NEW, {"34.pt.acks": {"a.sh": Pins.SCRIPT}})
        self.assertEqual([p.line for p in run_], ["34.pt.acks"])

    def test_a_key_added_after_the_one_a_line_pins_as_the_last(self):
        old = 'json!({\n    "handle": h,\n    "request": r,\n})\n'
        new = old.replace('    "request": r,\n', '    "request": r,\n    "suspended": s,\n')
        run_, _ = run("crates/x/src/agents_api.rs", old, new, {"46.human.request": {"r.sh": Pins.SCRIPT}})
        self.assertEqual([p.line for p in run_], ["46.human.request"])
        self.assertIn("pins 'request' as the last key", run_[0].why)
        # Not one added before it: `request` is still the last.
        first = old.replace('    "handle": h,\n', '    "handle": h,\n    "suspended": s,\n')
        self.assertEqual(run("crates/x/src/agents_api.rs", old, first, {"46.human.request": {"r.sh": Pins.SCRIPT}})[0], [])

    def test_a_number_the_change_rewrites_picks_the_line_that_pins_it(self):
        old = "fn t() {\n    let watch = Settings { layers: 2, ..full };\n}\n"
        new = old.replace("layers: 2", "layers: 3")
        run_, _ = run("crates/salsa-encode/tests/backend.rs", old, new, {"45.rungs.native": {"r.sh": Pins.SCRIPT}})
        self.assertEqual([p.line for p in run_], ["45.rungs.native"])
        self.assertIn("`.layers == 2`", run_[0].why)
        other = old.replace("layers: 2", "layers: 2, depth: 4")  # more than the number changed: no pick
        self.assertEqual(run("crates/salsa-encode/tests/backend.rs", old, other, {"45.rungs.native": {"r.sh": Pins.SCRIPT}})[0], [])

    def test_not_a_common_name_one_name_or_a_pin_mostly_of_others(self):
        common = {f"9{i}.l": {f"s{i}.sh": "jq '. == {\"edge\": 1, \"expires_at\": 2}'"} for i in range(P.RARE + 1)}
        self.assertEqual(run("crates/x/src/t.rs", RUST_OLD, RUST_NEW, common)[0], [])
        one = {"91.l": {"s.sh": "jq '. == {\"edge\": 1, \"zzz\": 2}'"}}
        self.assertEqual(run("crates/x/src/t.rs", RUST_OLD, RUST_NEW, one)[0], [])
        mostly = {"91.l": {"s.sh": "jq 'keys == [\"edge\", \"expires_at\", \"a1\", \"a2\", \"a3\"]'"}}
        self.assertEqual(run("crates/x/src/t.rs", RUST_OLD, RUST_NEW, mostly)[0], [])

    def test_at_most_cap_lines_the_rarest_first(self):
        scripts = {f"9{i}.l": {f"s{i}.sh": "jq '. == {\"edge\": 1, \"expires_at\": 2}'"} for i in range(P.RARE)}
        scripts["80.rare"] = {"r.sh": "jq '. == {\"jti\": 1, \"principal\": 2}'"}
        run_, left = run("crates/x/src/t.rs", RUST_OLD, RUST_NEW, scripts)
        self.assertEqual(len(run_), P.CAP)
        self.assertEqual(run_[0].line, "80.rare")
        self.assertEqual(len(left), P.RARE + 1 - P.CAP)


class Recorded(unittest.TestCase):
    """The changes whose deep lines failed on main, having pinned what they changed on purpose,
    recorded when each merged (testdata/pins/deep/, a directory a change; its README says what
    each holds): the rules pick each line a text can see."""

    CASES = {
        "wss-link-gained-rate": "34.pt.acks",  # the WSS link gained rate, chunk, notsent_lowat
        "ticket-gained-login-claim": "12.tickets.handoff",  # a person's ticket gained a login claim
        "watch-rung-layers-two-to-three": "45.rungs.native",  # the watch rung's layers went from two to three
        "agent-session-last-key-suspended": "46.human.request",  # an agent session's last key is now suspended
    }

    def test_the_changes_that_broke_main(self):
        for case, want in self.CASES.items():
            d = FIXTURES / case
            read = lambda kind: lambda path: f.read_text() if (f := d / kind / f"{path}.txt").is_file() else None  # noqa: E731
            scripts = P.scripts_of(P.json.loads((d / "lines.json").read_text()), read("scripts"))
            self.assertTrue(scripts, case)
            run_, _ = P.select(P.hunks_of((d / "change.diff").read_text()), read("before"), read("after"), scripts)
            self.assertIn(want, [p.line for p in run_], f"{case}: {[p.why for p in run_]}")
            self.assertLessEqual(len(run_), P.CAP)


if __name__ == "__main__":
    unittest.main()
