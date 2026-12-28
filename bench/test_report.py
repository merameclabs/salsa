"""Tests of report.py (the check bench.unit): the statistics, the rule that says who leads, the
tables' text, and the check that holds the docs to a results file."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import report  # noqa: E402


def sample(row_id, protocol, profile, product, values):
    return {"id": row_id, "protocol": protocol, "profile": profile, "product": product, "values": values}


def row(better, salsa, guacamole, unit="ms"):
    return {"id": "x", "protocol": "ssh", "profile": "lan", "unit": unit, "better": better,
            "salsa": report.spread(salsa), "guacamole": report.spread(guacamole)}


SAMPLES = [
    sample("input.latency", "ssh", "broadband", "salsa", [40, 42, 44, 46, 48]),
    sample("input.latency", "ssh", "broadband", "guacamole", [60, 62, 64, 66, 68]),
    sample("input.latency", "ssh", "lan", "salsa", [20, 21, 22]),
    sample("input.latency", "ssh", "lan", "guacamole", [20.5, 21, 21.5]),
    sample("first_picture.warm", "rdp", "broadband", "salsa", [1600, 1700, None]),
    sample("first_picture.warm", "rdp", "broadband", "guacamole", [300, 320, 310]),
    sample("smooth.fps", "vnc", "broadband", "salsa", [29.5]),
    sample("smooth.fps", "vnc", "broadband", "guacamole", [12.0]),
    sample("server.install_mb", "all", "lan", "salsa", [180.0]),
    sample("server.install_mb", "all", "lan", "guacamole", [900.0]),
    sample("clarity.psnr_db", "vnc", "lan", "salsa", [99]),
    sample("clarity.psnr_db", "vnc", "lan", "guacamole", []),
]


def results(samples=SAMPLES):
    return {
        "schema": 1, "kind": "salsa-bench", "mode": "full", "started": "2026-01-01T00:00:00Z", "elapsed_s": 3600,
        "salsa": {"version": "salsa 0.2.0", "commit": "abc123"},
        "guacamole": {"mode": "docker", "versions": {"guacd": "guacamole/guacd@sha256:11"}},
        "browser": {"name": "chromium", "version": "156.0", "channel": None}, "machine": {"cores": 4, "arch": "x86_64", "kernel": "6.8"},
        "profiles": {"broadband": {"measured": {"rtt_ms": 20.2, "down_kbit": 50001.6, "up_kbit": 19994, "round_trip_loss_pct": 0.0}, "ok": True},
                     "lan": {"measured": {"rtt_ms": 0.08, "down_kbit": None, "up_kbit": None, "round_trip_loss_pct": 0.0}, "ok": True}},
        "sessions": [
            {"profile": "lan", "protocol": "vnc", "product": "salsa", "transport": "webtransport", "transport_why": "won the race", "egress": "passthrough", "video_streams": []},
            {"profile": "lan", "protocol": "vnc", "product": "salsa", "transport": "webtransport", "transport_why": "won the race", "egress": "passthrough", "video_streams": []},
            {"profile": "broadband", "protocol": "vnc", "product": "salsa", "transport": "wss", "egress": "v", "video_streams": [{"codec": "av01.0.04M.08"}]},
            {"profile": "lan", "protocol": "vnc", "product": "guacamole", "transport": None, "egress": None},
        ],
        "outcomes": {"resilience": [
            {"protocol": "ssh", "drop_s": 5, "product": "salsa", "recover_ms": 420.0, "same_session": True, "acted": False},
            {"protocol": "ssh", "drop_s": 20, "product": "guacamole", "recover_ms": None, "same_session": False, "acted": True}],
                     "sharp": [{"profile": "constrained", "protocol": "vnc", "product": "salsa", "sharp_ms": None, "reached_db": 20.5, "best_db": 21, "window_s": 15},
                               {"profile": "constrained", "protocol": "vnc", "product": "salsa", "sharp_ms": 4200, "reached_db": 47.1, "best_db": 47.1, "window_s": 15}],
                     "failures": [{"profile": "lan", "protocol": "vnc", "product": "salsa", "during": "sharp", "why": "target_protocol"}]},
        "load": {"n": 10, "cpu_busy_mean_pct": 31.2, "cpu_busy_p90_pct": 60.0, "load1_mean": 2.5, "load1_max": 4.0},
        "scene_delays": [{"ms": 40}, {"ms": 60}, {"ms": 90}, {"ms": None}],
        "notes": ["a note"], "samples": samples, "rows": report.build_rows(samples),
    }


class Numbers(unittest.TestCase):
    def test_a_spread_is_of_values_that_were_seen(self):
        self.assertEqual(report.spread([5, 1, 3, 2, 4]), {"median": 3, "p10": 1, "p90": 5, "n": 5})
        self.assertEqual(report.spread(list(range(1, 22))), {"median": 11, "p10": 3, "p90": 19, "n": 21})
        self.assertEqual(report.spread([7]), {"median": 7, "p10": 7, "p90": 7, "n": 1})
        self.assertEqual(report.spread([2, 4]), {"median": 3, "p10": 2, "p90": 4, "n": 2})

    def test_what_wasnt_measured_isnt_a_number(self):
        self.assertEqual(report.spread([None, 4, float("nan"), True, "9", 6]), {"median": 5, "p10": 4, "p90": 6, "n": 2})
        self.assertEqual(report.spread([None]), {"median": None, "p10": None, "p90": None, "n": 0})

    def test_rows_are_one_for_each_indicator_protocol_and_profile_in_the_indicators_order(self):
        rows = report.build_rows(SAMPLES)
        self.assertEqual([(r["id"], r["protocol"], r["profile"]) for r in rows], [
            ("first_picture.warm", "rdp", "broadband"), ("input.latency", "ssh", "broadband"), ("input.latency", "ssh", "lan"),
            ("smooth.fps", "vnc", "broadband"), ("clarity.psnr_db", "vnc", "lan"), ("server.install_mb", "all", "lan")])
        first = rows[0]
        self.assertEqual((first["unit"], first["better"]), ("ms", "lower"))
        self.assertEqual(first["salsa"], {"median": 1650, "p10": 1600, "p90": 1700, "n": 2})
        self.assertEqual(rows[3]["better"], "higher")
        # Samples of one row given in pieces are one row's.
        pieces = [sample("input.latency", "ssh", "lan", "salsa", [1]), sample("input.latency", "ssh", "lan", "salsa", [3])]
        self.assertEqual(report.build_rows(pieces)[0]["salsa"]["n"], 2)

    def test_an_indicator_the_table_doesnt_know_keeps_its_own_unit(self):
        r = report.build_rows([{**sample("new.thing", "ssh", "lan", "salsa", [1]), "unit": "widgets", "better": "higher"}])[0]
        self.assertEqual((r["unit"], r["better"]), ("widgets", "higher"))


class Lead(unittest.TestCase):
    def test_medians_more_than_five_percent_apart_are_a_lead(self):
        self.assertEqual(report.lead(row("lower", [100], [106])), "salsa")
        self.assertEqual(report.lead(row("lower", [106], [100])), "guacamole")
        self.assertEqual(report.lead(row("higher", [100], [106])), "guacamole")
        self.assertEqual(report.lead(row("higher", [30], [12])), "salsa")

    def test_within_five_percent_and_overlapping_is_level(self):
        self.assertEqual(report.lead(row("lower", [100, 101, 102], [101, 102, 104])), "level")
        self.assertEqual(report.lead(row("lower", [100], [100])), "level")
        # Five percent of the larger, exactly, isn't more than it.
        self.assertEqual(report.lead(row("lower", [95], [100])), "level")
        self.assertEqual(report.lead(row("lower", [94.9], [100])), "salsa")

    def test_spreads_that_dont_overlap_are_a_lead_however_close(self):
        self.assertEqual(report.lead(row("lower", [100, 100.5, 101], [102, 102.5, 103])), "salsa")
        self.assertEqual(report.lead(row("higher", [100, 100.5, 101], [102, 102.5, 103])), "guacamole")
        # … but only with three samples each: two numbers that differ are no spread.
        self.assertEqual(report.lead(row("lower", [100, 101], [102, 103])), "level")
        self.assertEqual(report.lead(row("lower", [100, 100.5, 101], [102])), "level")

    def test_a_row_one_side_has_no_number_for_has_no_leader(self):
        self.assertIsNone(report.lead(row("lower", [], [5])))
        self.assertIsNone(report.lead(row("lower", [None], [None])))

    def test_zero_against_zero_and_against_something(self):
        self.assertEqual(report.lead(row("lower", [0], [0])), "level")
        self.assertEqual(report.lead(row("lower", [0], [3])), "salsa")

    def test_the_scoreboard_counts_the_rows_with_a_leader_or_level(self):
        self.assertEqual(report.scoreboard(report.build_rows(SAMPLES)), {"salsa": 3, "level": 1, "guacamole": 1, "total": 5})


class Text(unittest.TestCase):
    def test_numbers_have_three_digits_that_count(self):
        for x, want in [(1650, "1650"), (164.75, "165"), (41.53, "41.5"), (3.14159, "3.14"), (0.9731, "0.973"), (0.0412, "0.041"),
                        (20.0, "20"), (0, "0"), (99, "99"), (None, "–"), (1234567.8, "1234568")]:
            self.assertEqual(report.num(x), want, x)

    def test_a_cell_is_the_median_with_its_spread(self):
        self.assertEqual(report.cell(report.spread([40, 42, 44, 46, 48]), "ms"), "44 (40–48, n=5)")
        self.assertEqual(report.cell(report.spread([29.5]), "fps"), "29.5")
        self.assertEqual(report.cell(report.spread([]), "ms"), "–")

    def test_the_summary_has_a_line_an_indicator_with_the_leader_in_bold(self):
        lines = report.summary_table(report.build_rows(SAMPLES))
        self.assertEqual(lines[0], "| Indicator | Profile | SSH | VNC | RDP | Over all profiles |")
        body = {line.split(" | ")[0].lstrip("| "): line for line in lines[2:]}
        self.assertEqual(body["First picture, web client cached, ms"],
                         "| First picture, web client cached, ms | broadband | – | – | 1650 / **310** | Salsa 0, level 0, Guacamole 1 |")
        # Its headline profile, broadband; the count is over lan too, where the two are level.
        self.assertEqual(body["Key to picture, ms"], "| Key to picture, ms | broadband | **44** / 64 | – | – | Salsa 1, level 1, Guacamole 0 |")
        self.assertEqual(body["Motion: distinct frames shown, fps"],
                         "| Motion: distinct frames shown, fps | broadband | – | **29.5** / 12 | – | Salsa 1, level 0, Guacamole 0 |")
        # One number for the whole product: one cell.
        self.assertEqual(body["Server: installed size, MB"], "| Server: installed size, MB | lan | **180** / 900 |  |  | Salsa 1, level 0, Guacamole 0 |")
        # A row one product has no number for is in no count, and shows none.
        self.assertIn("| lan | – | – | – | Salsa 0, level 0, Guacamole 0 |", body["Settled picture against the target's, PSNR, dB"])
        self.assertNotIn("Bandwidth down, idle, kbit/s", body)

    def test_a_value_in_the_unit_a_person_reads(self):
        for x, unit, want in ((378, "ms", "378 ms"), (2678, "ms", "2.7 s"), (9.77, "ms", "9.8 ms"), (20, "ms", "20 ms"),
                              (15240, "kbit/s", "15 Mbit/s"), (2019, "kbit/s", "2 Mbit/s"), (299, "kB", "299 kB"), (1398, "kB", "1.4 MB"),
                              (26, "fps", "26 fps"), (5.0, "fps", "5 fps"), (31.9, "% of a core", "32 %"), (0, "ms", "0 ms"),
                              (12345, "MB", "12,345 MB")):
            self.assertEqual(report.value_words(x, unit), want)

    def test_how_far_apart_in_the_leaders_favour(self):
        self.assertEqual(report.times_words(row("lower", [10], [171])), "17× faster")
        self.assertEqual(report.times_words(row("lower", [2019], [15240], "kbit/s")), "7.5× less")
        self.assertEqual(report.times_words(row("higher", [26], [5], "fps")), "5.2× more")
        self.assertEqual(report.times_words(row("lower", [30], [10])), "Guacamole, 3× faster")
        self.assertEqual(report.times_words(row("lower", [100], [101])), "level")
        self.assertEqual(report.times_words(row("lower", [0], [5])), "–")

    def test_every_row_where_guacamole_leads_is_listed(self):
        self.assertEqual(report.guacamole_leads(report.build_rows(SAMPLES)),
                         ["- First picture, web client cached, RDP, `broadband`: Guacamole 310 against Salsa 1650 ms"])

    def test_the_page_has_everything_and_the_readme_the_summary(self):
        data = results()
        page = report.render_page(data)
        for text in ("Run `2026-01-01T00:00:00Z`: Salsa `salsa 0.2.0` at `abc123`; Guacamole (docker mode: guacd guacamole/guacd@sha256:11); "
                     "chromium 156.0, headless; 4 cores, x86_64, Linux 6.8.",
                     "**Salsa leads 3, level 1, Guacamole leads 1, of 5 rows.**",
                     "## Where Guacamole leads", "- First picture, web client cached, RDP, `broadband`",
                     "**Key to picture** (ms), lower is better (`input.latency`).",
                     "| broadband | SSH | 44 (40–48, n=5) | 64 (60–68, n=5) | Salsa |",
                     "| lan | SSH | 21 (20–22, n=3) | 21 (20.5–21.5, n=3) | level |",
                     "| lan | VNC | 99 | – | – |",
                     "| lan | VNC | webtransport (won the race), passthrough, – (2) |",
                     "| constrained | VNC | Salsa | 1 of 2 | never (20.5 dB after 15 s), 4200 ms |",
                     "taken off the frames' age: 60 ms at the median (40–90, n=3).",
                     "| broadband | VNC | wss, v, av01.0.04M.08 (1) |",
                     "| lan | VNC | Salsa | sharp | target_protocol |",
                     "| SSH | 5 s | Salsa | 420 ms | yes | no |",
                     "| SSH | 20 s | Guacamole | not within the wait | no | yes |",
                     "| `broadband` | 20.2 ms | 50002 kbit/s | 19994 kbit/s | 0 % | yes |",
                     "| `lan` | 0.08 ms | – | – | 0 % | yes |",
                     "31.2 % of its CPU busy on average", "The run took 60 min.", "- a note"):
            self.assertIn(text, page)
        readme = report.render_readme(data)
        self.assertIn("**Salsa leads 3, level 1, Guacamole leads 1, of 5 rows.**", readme)
        self.assertIn("[the full report](docs/reports/bench.md)", readme)
        self.assertNotIn("## Every row", readme)
        # README's table says each row in words, each value in the unit a person reads, the
        # leader's in bold, and how far apart they are: also where Guacamole leads.
        self.assertIn("| | Salsa | Guacamole | |", readme)
        self.assertIn("| A click to an RDP desktop's first picture, on broadband | 1.6 s | **310 ms** | Guacamole, 5.3× faster |", readme)
        self.assertIn("| Installed size | **180 MB** | 900 MB | 5× less |", readme)
        # A row the run doesn't have isn't in it.
        self.assertNotIn("1 Mbit/s link |", readme)
        # README shows the three clips it names: the first above the table, the animation
        # linking to the whole video, no still pictures; and the run in small print, last.
        self.assertTrue(readme.startswith("**A video playing in a window of a VNC desktop, over a phone's hotspot"))
        self.assertIn("(https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-mobile.webp)]"
                      "(https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-mobile.webm)", readme)
        self.assertLess(readme.index("motion-vnc-mobile.webp"), readme.index("| | Salsa | Guacamole | |"))
        for stem in ("typing-ssh-mobile", "open-rdp-broadband"):
            self.assertLess(readme.index("| Installed size |"), readme.index(f"bench-media/{stem}.webp"))
        self.assertNotIn("sheet.png", readme)
        self.assertTrue(readme.endswith("Linux 6.8.</sub>"))
        # The page has every clip of the videos' plan that is on a profile of the run, each
        # with its still pictures.
        for stem in ("motion-vnc-broadband", "motion-vnc-lan", "open-rdp-broadband", "typing-ssh-lan"):
            self.assertIn(f"bench-media/{stem}.webm)", page)
            self.assertIn(f"bench-media/{stem}-sheet.png)", page)
        self.assertNotIn("motion-vnc-mobile", page)
        self.assertIn("Nowhere in this run.", report.render_page(results(SAMPLES[:2])))
        # Tries a session failed under say nothing of sharpness.
        failed = {**data, "outcomes": {"sharp": [{"profile": "lan", "protocol": "vnc", "product": "salsa", "sharp_ms": None, "reached_db": 7.6, "window_s": 6}],
                                       "failures": [{"profile": "lan", "protocol": "vnc", "product": "salsa", "during": "time to sharp", "why": "x"}]}}
        self.assertIn("| lan | VNC | Salsa | – | the session failed in each of 1: see the sessions that failed |", report.render_page(failed))
        self.assertIn("None: every session lived through its work.", report.render_page({**data, "outcomes": {}}))
        # A try whose motion never showed in the page says so: it was no try of sharpness.
        unseen = {**data, "outcomes": {"sharp": [
            {"profile": "lan", "protocol": "vnc", "product": "salsa", "sharp_ms": None, "reached_db": 52.2, "window_s": 6, "shown": False},
            {"profile": "lan", "protocol": "vnc", "product": "salsa", "sharp_ms": 480, "reached_db": 52.2, "window_s": 6, "shown": True}]}}
        self.assertIn("| lan | VNC | Salsa | 1 of 2 | the motion never showed, 480 ms |", report.render_page(unseen))

    def test_a_quick_run_says_so(self):
        self.assertIn("Run `2026-01-01T00:00:00Z` (quick):", report.run_line({**results(), "mode": "quick"}))


class Machine(unittest.TestCase):
    def test_a_machine_with_no_cpu_left_at_p90_was_the_runs_limit(self):
        data = results()
        self.assertFalse(report.saturated(data))
        self.assertNotIn("The machine was the limit", report.render_page(data))
        data["load"]["cpu_busy_p90_pct"] = 89.9
        self.assertFalse(report.saturated(data))
        data["load"]["cpu_busy_p90_pct"] = 90.0
        self.assertTrue(report.saturated(data))
        self.assertIn("**The machine was the limit of this run:** 90 % busy at p90", report.render_page(data))
        self.assertFalse(report.saturated({}))


class Files(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        d = Path(self.tmp.name)
        (d / "docs/reports").mkdir(parents=True)
        self.saved = (report.ROOT, report.README, report.PAGE)
        report.ROOT, report.README, report.PAGE = d, d / "README.md", d / "docs/reports/bench.md"
        self.addCleanup(lambda: setattr(report, "ROOT", self.saved[0]) or setattr(report, "README", self.saved[1]) or setattr(report, "PAGE", self.saved[2]))
        report.README.write_text("# Salsa\n\nwords\n")
        report.PAGE.write_text(f"# The benchmark\n\nbefore\n\n{report.BEGIN}\nold\n{report.END}\n\nafter\n")
        self.results = d / "latest.json"
        self.results.write_text(json.dumps(results()))

    def test_write_then_check(self):
        report.README.write_text(f"# Salsa\n\n{report.BEGIN}\n{report.END}\n\nmore\n")
        data = report.load(self.results)
        self.assertEqual(len(report.check(data)), 2)
        self.assertEqual(report.write(data), ["docs/reports/bench.md", "README.md"])
        self.assertEqual(report.check(data), [])
        text = report.PAGE.read_text()
        self.assertTrue(text.startswith("# The benchmark\n\nbefore\n\n<!-- bench:begin -->\nRun `2026"))
        self.assertTrue(text.endswith("<!-- bench:end -->\n\nafter\n"))
        self.assertIn("| Installed size | **180 MB** | 900 MB | 5× less |", report.README.read_text())
        self.assertTrue(report.README.read_text().endswith("<!-- bench:end -->\n\nmore\n"))
        self.assertEqual(report.main(["check", str(self.results)]), 0)
        # A number edited by hand fails.
        report.README.write_text(report.README.read_text().replace("**180 MB**", "**18 MB**"))
        self.assertEqual(report.check(data), ["README.md: its block isn't what the results render (bench/run report --readme)"])
        self.assertEqual(report.main(["check", str(self.results)]), 1)

    def test_a_readme_without_its_markers_fails_too(self):
        data = report.load(self.results)
        self.assertIn(f"README.md has no {report.BEGIN} … {report.END}", report.check(data))
        with self.assertRaises(report.Failed):
            report.write(data)

    def test_a_page_without_its_markers_fails(self):
        report.PAGE.write_text("# The benchmark\n")
        self.assertIn(f"docs/reports/bench.md has no {report.BEGIN} … {report.END}", report.check(report.load(self.results)))
        with self.assertRaises(report.Failed):
            report.write(report.load(self.results))

    def test_results_that_arent_their_samples_are_refused(self):
        data = results()
        data["rows"][0]["salsa"]["median"] = 1
        self.results.write_text(json.dumps(data))
        with self.assertRaises(report.Failed) as e:
            report.load(self.results)
        self.assertIn("aren't those of their samples", str(e.exception))
        for change in ({"schema": 2}, {"kind": "other"}):
            self.results.write_text(json.dumps({**results(), **change}))
            with self.assertRaises(report.Failed):
                report.load(self.results)
        self.results.write_text("{")
        self.assertEqual(report.main(["check", str(self.results)]), 1)


if __name__ == "__main__":
    unittest.main()
