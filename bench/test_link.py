"""Tests of link.py, the shaped link's pure half: `python3 -m unittest discover -s bench -p 'test_*.py'`
(the check bench.unit). No namespace and no tc: the profiles' file, the commands a profile comes
to, the counters' reading and the self-test's verdict."""
from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import link  # noqa: E402

DEVICES = {"down": "s0", "up": "b0"}


class Profiles(unittest.TestCase):
    def test_the_files_profiles_are_the_six(self):
        profiles = link.load_profiles()
        self.assertEqual(list(profiles), ["lan", "broadband", "transcontinental", "lossy-wifi", "mobile", "constrained"])
        self.assertFalse(profiles["lan"].shaped)
        m = profiles["mobile"]
        self.assertEqual((m.rtt_ms, m.jitter_ms, m.loss_pct, m.down_kbit, m.up_kbit, m.queue_ms), (150, 20, 1, 5000, 1000, 100))
        c = profiles["constrained"]
        self.assertEqual((c.rtt_ms, c.down_kbit, c.up_kbit, c.loss_pct), (250, 1000, 512, 0))

    def test_a_profile_that_makes_no_sense_is_refused(self):
        for text, said in [
            ("[x]\nrtt = 3", "unknown key rtt"),
            ("[x]\nrtt_ms = -1", "0 or more"),
            ('[x]\nrtt_ms = "20"', "must be a number"),
            ("[x]\nrtt_ms = true", "must be a number"),
            ("[x]\nloss_pct = 100", "under 100"),
            ("[x]\nrtt_ms = 10\njitter_ms = 6", "over the one-way delay"),
            ("[x]\ndown_kbit = 1.5", "whole number"),
            ("x = 1", "not a table"),
        ]:
            with self.assertRaises(link.ProfileError) as e:
                link.parse_profiles(text)
            self.assertIn(said, str(e.exception))


class Commands(unittest.TestCase):
    def test_an_unshaped_profile_removes_both_qdiscs(self):
        got = link.tc_commands(link.Profile("lan"), DEVICES)
        self.assertEqual(got, {"down": [["qdisc", "del", "dev", "s0", "root"]], "up": [["qdisc", "del", "dev", "b0", "root"]]})

    def test_half_the_round_trip_each_way_and_each_ways_own_rate(self):
        p = link.Profile("broadband", rtt_ms=20, down_kbit=50000, up_kbit=20000)
        got = link.tc_commands(p, DEVICES)
        self.assertEqual(got["down"], [
            ["qdisc", "replace", "dev", "s0", "root", "handle", "1:", "netem", "delay", "10ms", "limit", "100000"],
            # 4 ms of 50 Mbit/s in the bucket, 100 ms of it in the buffer.
            ["qdisc", "replace", "dev", "s0", "parent", "1:1", "handle", "10:", "tbf", "rate", "50000kbit", "burst", "25000", "limit", "625000"],
        ])
        self.assertEqual(got["up"][0][3], "b0")
        self.assertEqual(got["up"][1][8:], ["tbf", "rate", "20000kbit", "burst", "10000", "limit", "250000"])

    def test_jitter_and_loss_go_to_netem_with_the_rate_that_keeps_order(self):
        p = link.load_profiles()["mobile"]
        down = link.tc_commands(p, DEVICES)["down"]
        self.assertEqual(down[0][7:], ["netem", "delay", "75ms", "20ms", "loss", "random", "1%", "rate", "10gbit", "seed", "20261",
                                       "limit", "100000"])
        # Each way its own seed, the same every time; none where nothing is random.
        self.assertEqual(link.tc_commands(p, DEVICES)["up"][0][-4:], ["seed", "20262", "limit", "100000"])
        self.assertNotIn("seed", link.netem_args(link.Profile("x", rtt_ms=40)))
        # A repeat has draws of its own, the same for whichever product's turn it is.
        third = link.tc_commands(p, DEVICES, turn=3)
        self.assertEqual((third["down"][0][-3], third["up"][0][-3]), ("20267", "20268"))
        self.assertEqual(link.tc_commands(p, DEVICES, turn=3), third)
        # No jitter: nothing for netem to keep in order, so no rate there.
        self.assertNotIn("rate", link.netem_args(link.Profile("x", rtt_ms=40, loss_pct=2)))
        self.assertEqual(link.netem_args(link.Profile("x", rtt_ms=0.5)), ["delay", "0.25ms", "limit", "100000"])

    def test_a_slow_bottleneck_still_holds_a_few_frames(self):
        # 512 kbit/s: 100 ms is 6400 bytes, four frames; the buffer is eight, the bucket two.
        self.assertEqual(link.tbf_args(512, 100), ["rate", "512kbit", "burst", "3028", "limit", "12112"])
        self.assertEqual(link.tbf_args(5000, 100), ["rate", "5000kbit", "burst", "3028", "limit", "62500"])
        self.assertEqual(link.tbf_args(5000, 400)[-1], "250000")

    def test_a_direction_with_no_rate_loses_its_bucket(self):
        p = link.Profile("delay-only", rtt_ms=100, down_kbit=8000)
        got = link.tc_commands(p, DEVICES)
        self.assertEqual(got["down"][1][7:10], ["10:", "tbf", "rate"])
        self.assertEqual(got["up"], [
            ["qdisc", "replace", "dev", "b0", "root", "handle", "1:", "netem", "delay", "50ms", "limit", "100000"],
            ["qdisc", "del", "dev", "b0", "parent", "1:1", "handle", "10:"],
        ])


class Counters(unittest.TestCase):
    def test_the_browsers_end_received_is_down_and_sent_is_up(self):
        text = json.dumps([{"ifname": "b0", "stats64": {"rx": {"bytes": 1000, "packets": 10}, "tx": {"bytes": 200, "packets": 4}}}])
        self.assertEqual(link.parse_link_stats(text), {"down_bytes": 1000, "down_packets": 10, "up_bytes": 200, "up_packets": 4})
        with self.assertRaises(ValueError):
            link.parse_link_stats("[]")
        with self.assertRaises(ValueError):
            link.parse_link_stats(json.dumps([{"ifname": "b0"}]))

    def test_the_root_qdisc_is_read(self):
        text = json.dumps([{"kind": "netem", "handle": "1:", "root": True, "bytes": 5, "packets": 1, "drops": 2, "overlimits": 0},
                           {"kind": "tbf", "handle": "10:", "parent": "1:1", "bytes": 9, "packets": 3, "drops": 7}])
        self.assertEqual(link.parse_qdisc_stats(text), {"kind": "netem", "bytes": 5, "packets": 1, "drops": 2, "overlimits": 0})
        self.assertIsNone(link.parse_qdisc_stats("[]")["kind"])


class Verdict(unittest.TestCase):
    def setUp(self):
        self.mobile = link.load_profiles()["mobile"]

    def test_what_a_profile_is_held_to(self):
        self.assertEqual(link.expectations(self.mobile),
                         {"rtt_ms": 150, "down_kbit": 4950.0, "up_kbit": 990.0, "round_trip_loss_pct": 1.99})
        self.assertEqual(link.expectations(link.Profile("lan")),
                         {"rtt_ms": 0, "down_kbit": None, "up_kbit": None, "round_trip_loss_pct": 0})

    def test_a_link_that_delivers_the_profile_passes(self):
        good = {"rtt_ms": 165.5, "down_kbit": 5002.0, "up_kbit": 996.7, "round_trip_loss_pct": 2.4, "probes": 1000}
        self.assertEqual(link.verdict(self.mobile, good), [])
        self.assertEqual(link.verdict(link.Profile("lan"), {"rtt_ms": 0.07, "round_trip_loss_pct": 0.0, "probes": 1000}), [])

    def test_each_thing_outside_is_said(self):
        for change, said in [
            ({"rtt_ms": 0.1}, "round trip 0.1 ms"),
            ({"rtt_ms": 300}, "round trip 300 ms"),
            ({"rtt_ms": None}, "round trip None"),
            ({"down_kbit": 4000}, "down_kbit 4000"),
            ({"up_kbit": 1200}, "up_kbit 1200"),
            ({"up_kbit": None}, "up_kbit None"),
            ({"round_trip_loss_pct": 10.4}, "round-trip loss 10.40 %"),
            ({"round_trip_loss_pct": 0.0}, "round-trip loss 0.00 %"),
            ({"probes": 0}, "no echoes"),
        ]:
            measured = {"rtt_ms": 165.5, "down_kbit": 5002.0, "up_kbit": 996.7, "round_trip_loss_pct": 2.4, "probes": 1000, **change}
            bad = link.verdict(self.mobile, measured)
            self.assertEqual(len(bad), 1, (change, bad))
            self.assertIn(said, bad[0])

    def test_an_unshaped_link_with_loss_or_delay_fails(self):
        lan = link.Profile("lan")
        self.assertTrue(link.verdict(lan, {"rtt_ms": 20, "round_trip_loss_pct": 0.0, "probes": 1000}))
        self.assertTrue(link.verdict(lan, {"rtt_ms": 0.1, "round_trip_loss_pct": 1.0, "probes": 1000}))


if __name__ == "__main__":
    unittest.main()
