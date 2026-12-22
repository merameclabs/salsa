"""Tests of measures.py: the numbers' spread, the report's tables from a run's data, and the
check that holds the report to its run (the check docs.parity.unit runs them)."""
from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
import re
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent


def load():
    loader = importlib.machinery.SourceFileLoader("measure", str(HERE / "measures.py"))
    spec = importlib.util.spec_from_loader("measure", loader)
    assert spec is not None
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


measure = load()


def run_data() -> dict:
    def product(first, key, down):
        bw = {w: [{"seconds": 20.0, "up": 1000, "down": down}, {"seconds": 20.0, "up": 2000, "down": down * 2}]
              for w in ("idle", "typing", "scroll")}
        return {"first_picture_ms": first, "key_ms": key, "bandwidth": bw, "frame_sizes": ["1280x800"]}
    results = {p: {"salsa": product([900, 950, 1000], [30, 40, None], 50000),
                   "guac": product([600, 700, 800], [60, 70, 80], 20000)} for p in measure.PROTOCOLS}
    for p in ("vnc", "rdp"):
        for prod in ("salsa", "guac"):
            results[p][prod]["bandwidth"]["drag"] = [{"seconds": 20.0, "up": 0, "down": 2500}]
    return {
        "run": {"id": "20261128T060000Z", "started": "a", "finished": "b", "tool_commit": "ddd722d1",
                "versions": {"salsa": "{\"version\":\"0.1.0\",\"commit\":\"a922c30c\"}", "salsa_commit": "a922c30c",
                             "guacamole": "guacamole/guacamole@sha256:aa", "guacd": "guacamole/guacd@sha256:bb"},
                "rig": {"browser": "Chromium 1 (headless)", "viewport": {"width": 1280, "height": 800},
                        "floor_ms": [10, 12, 14], "rtt_ms_salsa": [1, 2], "rtt_ms_guac": [1, 3],
                        "turn": {"held": True, "waited_s": 3.0},
                        "load": {"cores": 4, "cpu_busy": [0.2, 0.3, 0.25], "loadavg_1m": [1.0, 1.5, 1.2]}}},
        "results": results,
    }


class Numbers(unittest.TestCase):
    def test_spread(self):
        s = measure.spread([5, None, 1, 3, 2, 4])
        self.assertEqual((s["n"], s["lost"], s["median"], s["min"], s["max"]), (5, 1, 3, 1, 5))
        self.assertEqual(measure.spread([None]), {"n": 0, "lost": 1})

    def test_ms_says_what_was_lost(self):
        self.assertEqual(measure.ms([30, 40, None]), "35 ms (30–40, n=2, 1 not seen)")
        self.assertEqual(measure.ms([None, None]), "none of 2")

    def test_rate_is_kbit_per_second_over_each_runs_seconds(self):
        runs = [{"seconds": 10.0, "up": 1250, "down": 12500}, {"seconds": 20.0, "up": 0, "down": 50000}]
        self.assertEqual(measure.rate(runs, "down"), "15 (10–20)")
        self.assertEqual(measure.rate(runs, "up"), "0.5 (0.0–1.0)")
        self.assertEqual(measure.rate([], "up"), "–")


class Report(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.report, self.data = root / "docs/reports/guacamole-measures.md", root / "docs/reports/guacamole-measures.json"
        self.report.parent.mkdir(parents=True)
        self.report.write_text(f"# Prose\n\n{measure.BEGIN}\nold\n{measure.END}\n\nMore prose.\n")
        self.data.write_text(json.dumps(run_data()))
        for name, value in (("ROOT", root), ("REPORT", self.report), ("DATA", self.data)):
            p = mock.patch.object(measure, name, value)
            p.start()
            self.addCleanup(p.stop)

    def tearDown(self):
        self.tmp.cleanup()

    def test_render_has_every_protocol_and_measure(self):
        text = measure.render(run_data())
        for proto in ("SSH", "VNC", "RDP"):
            self.assertIn(f"| {proto} | first picture | 950 ms (900–1000, n=3) | 700 ms (600–800, n=3) |", text)
            self.assertIn(f"| {proto} | input latency |", text)
        self.assertIn("| VNC | a window dragged (20 s, ×1) | 1.0 (1.0–1.0) | 0.0 (0.0–0.0) |", text)
        self.assertNotIn("| SSH | a window dragged", text)
        self.assertIn("Salsa `0.1.0` at `a922c30c`", text)
        self.assertIn("`ddd722d1`", text)

    def test_the_rdp_variant_is_guacamoles_alone(self):
        d = run_data()
        d["results"]["rdp-full"] = {"guac": d["results"]["rdp"]["guac"]}
        text = measure.render(d)
        self.assertIn("| RDP, Guacamole with wallpaper and themes | first picture | – | 700 ms (600–800, n=3) |", text)
        self.assertIn("| RDP, Guacamole with wallpaper and themes | idle (30 s, ×2) | – | – |", text)
        self.assertEqual(measure.validate(d), [])

    def test_report_writes_between_the_markers_only(self):
        measure.report(self.data)
        text = self.report.read_text()
        self.assertTrue(text.startswith("# Prose\n\n"))
        self.assertTrue(text.endswith("\n\nMore prose.\n"))
        self.assertNotIn("\nold\n", text)
        self.assertEqual(measure.check(self.data), 0)

    def test_check_fails_on_a_number_that_isnt_the_runs(self):
        measure.report(self.data)
        self.report.write_text(self.report.read_text().replace("950 ms", "750 ms", 1))
        self.assertEqual(measure.check(self.data), 1)

    def test_check_fails_without_the_commit_or_a_version(self):
        measure.report(self.data)
        for key in ("salsa_commit", "guacd"):
            d = run_data()
            del d["run"]["versions"][key]
            self.data.write_text(json.dumps(d))
            measure.report(self.data)
            self.assertEqual(measure.check(self.data), 1, key)
        d = run_data()
        d["run"]["tool_commit"] = ""
        self.assertIn("the run has no tool_commit", measure.validate(d))

    def test_check_fails_when_a_protocol_or_measure_is_missing(self):
        d = run_data()
        del d["results"]["rdp"]["guac"]
        d["results"]["ssh"]["salsa"]["key_ms"] = [None]
        errors = measure.validate(d)
        self.assertIn("no rdp results for guac", errors)
        self.assertIn("ssh salsa: no key_ms", errors)

    def test_check_of_a_run_outside_the_repository_says_why_it_fails(self):
        measure.report(self.data)
        with tempfile.TemporaryDirectory() as other:
            d = run_data()
            d["results"]["ssh"]["salsa"]["first_picture_ms"] = [1, 2, 3]
            elsewhere = Path(other) / "m.json"
            elsewhere.write_text(json.dumps(d))
            self.assertEqual(measure.check(elsewhere), 1)

    def test_check_fails_when_a_product_was_read_from_another_picture_size(self):
        # Salsa's work read from an 800x600 screencast, Guacamole's from 1280x800.
        d = run_data()
        d["results"]["rdp"]["salsa"]["frame_sizes"] = ["1280x800", "800x600"]
        del d["results"]["vnc"]["guac"]["frame_sizes"]
        errors = measure.validate(d)
        self.assertIn("rdp salsa: pictures of 1280x800, 800x600, not the viewport's 1280x800", errors)
        self.assertIn("vnc guac: no frame_sizes (the pictures' sizes)", errors)
        self.assertEqual(measure.validate(run_data()), [])

    def test_check_fails_on_a_run_that_didnt_hold_the_lock_or_record_the_load(self):
        # A run beside a check run, and nothing to say whether the machine was quiet.
        d = run_data()
        d["run"]["rig"]["turn"] = {}
        d["run"]["rig"]["load"] = {"cores": 4, "cpu_busy": [], "loadavg_1m": []}
        errors = measure.validate(d)
        self.assertIn("the run didn't hold the machine's lock (GATE_TURN)", errors)
        self.assertIn("the run recorded no load of the machine", errors)
        self.assertIn("This machine's load wasn't recorded", measure.render(d))

    def test_the_report_says_how_the_run_was_isolated(self):
        text = measure.render(run_data())
        self.assertIn("The run held the machine's lock (GATE_TURN)", text)
        self.assertIn("This machine (4 cores) while it went: 25 % of its CPU busy (p90 30 %", text)
        self.assertIn("the 1-minute load 1.20 (max 1.50)", text)

    def test_a_run_by_protocol_says_each_locks_wait_and_the_paths_round_trip_from_the_host(self):
        # The lock a protocol at a time, and the path's
        # round trip as the host's TCP saw it (a TCP connect from here is the egress proxy's, 1 ms).
        d = run_data()
        d["run"]["rig"]["turn"] = {"held": True, "per_protocol": True, "waits": [
            {"protocol": "ssh", "waited_s": 12.4, "held_s": 600}, {"protocol": "vnc", "waited_s": 95, "held_s": 1260}]}
        for proto in measure.PROTOCOLS:
            d["results"][proto]["salsa"]["path_rtt"] = {"least_ms": [29.5, 30.1], "smoothed_ms": [31, 33]}
            d["results"][proto]["guac"]["path_rtt"] = {"least_ms": [30.0], "smoothed_ms": [32]}
        text = measure.render(d)
        self.assertIn("Each protocol's measures held the machine's lock (GATE_TURN)", text)
        self.assertIn("(SSH waited 12 s and held it 10 min, VNC waited 95 s and held it 21 min)", text)
        self.assertIn("`ss -ti`, while each protocol's session was open): Salsa 30 ms (30–30, n=6), "
                      "Guacamole 30 ms (30–30, n=3).", text)
        self.assertNotIn("a TCP connection from here", text)
        self.assertEqual(measure.validate(d), [])
        # The run of before keeps its words, so its report still checks.
        self.assertIn("The network path's round trip (a TCP connection from here): Salsa", measure.render(run_data()))

    def test_every_measure_where_salsa_is_slower_or_heavier_is_listed(self):
        # RDP typing and Salsa's heavier upstream once went unsaid.
        d = run_data()
        g = d["results"]["rdp"]["guac"]["bandwidth"]
        g["typing"] = [{"seconds": 20.0, "up": 500, "down": 500000}]  # Salsa lighter down, heavier up
        d["results"]["rdp-full"] = {"guac": {**d["results"]["rdp"]["guac"], "first_picture_ms": [100, 200, 300]}}
        worse, better = measure.comparisons(d["results"])
        self.assertIn("RDP, typing, up: Salsa 0.6 kbit/s, Guacamole 0.2 (3.0 ×), "
                      "Guacamole with wallpaper and themes 0.2 (3.0 ×)", worse)
        self.assertNotIn("RDP, typing, down", " ".join(worse))
        self.assertIn("RDP, typing, down: Salsa 30 kbit/s, Guacamole 200 (0.1 ×), "
                      "Guacamole with wallpaper and themes 200 (0.1 ×)", better)
        # Slower than one of Guacamole's rows is slower, whatever the other says.
        self.assertIn("RDP, first picture: Salsa 950 ms, Guacamole 700 (1.4 ×), "
                      "Guacamole with wallpaper and themes 200 (4.8 ×)", worse)
        self.assertIn("SSH, input latency: Salsa 35 ms, Guacamole 70 (0.5 ×)", better)
        self.assertIn("SSH, idle, down: Salsa 30 kbit/s, Guacamole 12 (2.5 ×)", worse)
        # Every measure both have is in one list, or the same at the precision shown (idle up here).
        for proto in ("SSH", "VNC", "RDP"):
            for what in ("first picture", "input latency", "idle, down", "typing, down", "scrolling text, down"):
                self.assertTrue(any(x.startswith(f"{proto}, {what}:") for x in worse + better), (proto, what))
        self.assertFalse(any(x.startswith("SSH, idle, up") for x in worse + better))
        text = measure.render(d)
        self.assertIn("**Where Salsa is slower or heavier**", text)
        self.assertIn("- RDP, typing, up: Salsa 0.6 kbit/s", text)

    def test_overlapping_spreads_are_said(self):
        res = {"ssh": {"salsa": {"first_picture_ms": [90, 100, 110]}, "guac": {"first_picture_ms": [95, 105, 115]}}}
        worse, better = measure.comparisons(res)
        self.assertEqual(worse, [])
        self.assertEqual(better, ["SSH, first picture: Salsa 100 ms, Guacamole 105 (0.95 ×; the spreads overlap)"])

    def test_check_fails_without_the_markers(self):
        self.report.write_text("# no markers\n")
        with self.assertRaises(measure.Failed):
            measure.check(self.data)


if __name__ == "__main__":
    unittest.main()
