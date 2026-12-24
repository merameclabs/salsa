"""Tests of compose.py (the check bench.unit): a recording's pictures laid out in time, the
header's words, and ffmpeg's arguments."""
from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compose  # noqa: E402

F = [{"file": "a.jpg", "t": 900}, {"file": "b.jpg", "t": 1500}, {"file": "c.jpg", "t": 1600}, {"file": "d.jpg", "t": 4000}, {"file": "e.jpg", "t": 9000}]


class Timing(unittest.TestCase):
    def test_each_picture_stays_until_the_next_and_a_stall_is_as_long_as_it_was(self):
        got = compose.frame_list(F, 1000, 5000)
        self.assertEqual([name for name, _ in got], ["a.jpg", "b.jpg", "c.jpg", "d.jpg"])
        self.assertEqual([round(s, 3) for _, s in got], [0.5, 0.1, 2.4, 1.0])
        # The whole is the span, to the millisecond: nothing sped up, nothing dropped.
        self.assertAlmostEqual(sum(s for _, s in got), 4.0)

    def test_the_first_picture_is_what_was_on_the_page_at_the_start(self):
        self.assertEqual(compose.frame_list(F, 1550, 1700), [("b.jpg", 0.05), ("c.jpg", 0.1)])
        # Nothing drawn yet at the start: the first picture there is, from the start.
        self.assertEqual(compose.frame_list(F, 500, 1000), [("a.jpg", 0.5)])
        with self.assertRaises(ValueError):
            compose.frame_list([], 0, 1)

    def test_pictures_out_of_order_are_put_in_order(self):
        self.assertEqual(compose.frame_list(list(reversed(F)), 1000, 5000), compose.frame_list(F, 1000, 5000))

    def test_the_concat_list_names_the_last_picture_twice(self):
        text = compose.concat_text([("a.jpg", 0.5), ("b.jpg", 1.25)])
        self.assertEqual(text, "ffconcat version 1.0\nfile 'a.jpg'\nduration 0.5000\nfile 'b.jpg'\nduration 1.2500\nfile 'b.jpg'\n")


class Words(unittest.TestCase):
    def test_a_profile_in_words(self):
        mobile = {"name": "mobile", "rtt_ms": 150, "jitter_ms": 20, "loss_pct": 1, "down_kbit": 5000, "up_kbit": 1000}
        self.assertEqual(compose.profile_words(mobile), "150 ms round trip, 20 ms jitter, 1 % loss, 5 / 1 Mbit/s")
        self.assertEqual(compose.profile_words({"name": "constrained", "rtt_ms": 250, "down_kbit": 1000, "up_kbit": 512}),
                         "250 ms round trip, 1 / 0.512 Mbit/s")
        self.assertEqual(compose.profile_words({"name": "lan", "rtt_ms": 0}), "no shaping")
        self.assertEqual(compose.header_texts("vnc", mobile, "Salsa 0.2.0", "Apache Guacamole 1.6.0"),
                         {"left": "Salsa 0.2.0", "right": "Apache Guacamole 1.6.0",
                          "under": "VNC on mobile: 150 ms round trip, 20 ms jitter, 1 % loss, 5 / 1 Mbit/s"})

    def test_names(self):
        self.assertEqual(compose.media_names("vnc", "lossy-wifi"),
                         {"video": "vnc-lossy-wifi.webm", "inline": "vnc-lossy-wifi.webp", "sheet": "vnc-lossy-wifi-sheet.png"})


class Ffmpeg(unittest.TestCase):
    def test_the_video_is_both_boxes_side_by_side_in_a_royalty_free_codec(self):
        crops = ({"x": 72, "y": 72, "width": 1280, "height": 800}, {"x": 0, "y": 0, "width": 1280, "height": 800})
        args = compose.video_args(("s.txt", "g.txt"), crops, {"left": "l", "right": "r", "under": "u"}, 1, 26.5, "out.webm")
        graph = args[args.index("-filter_complex") + 1]
        # The same treatment for both: each cut to its session's box and scaled alike, Salsa first.
        self.assertIn("[0:v]fps=30,crop=1280:800:72:72,scale=640:400:flags=lanczos,setsar=1[v0]", graph)
        self.assertIn("[1:v]fps=30,crop=1280:800:0:0,scale=640:400:flags=lanczos,setsar=1[v1]", graph)
        self.assertIn("[v0][v1]hstack=inputs=2,pad=1280:456:0:56", graph)
        # The header's words are drawn as written: "1 % loss" is no expansion for ffmpeg to choke on.
        self.assertEqual(graph.count(":expansion=none:"), 3)
        # The clock is at zero at the click.
        self.assertIn("%{pts\\:hms\\:-1}", graph)
        self.assertEqual(args[args.index("-c:v") + 1], "libvpx-vp9")
        self.assertEqual((args[args.index("-t") + 1], args[-1]), ("26.5", "out.webm"))
        self.assertNotIn("libx264", args)
        self.assertEqual(args.count("-i"), 2)

    def test_the_inline_animation_and_the_sheet(self):
        args = compose.inline_args("v.webm", 8, 55, "v.webp")
        self.assertIn("fps=8,scale=900:-2:flags=lanczos", args)
        self.assertEqual((args[args.index("-c:v") + 1], args[args.index("-loop") + 1]), ("libwebp_anim", "0"))
        sheet = compose.sheet_args("v.webm", [1.0, 8.5], 1, "s.png")
        self.assertEqual([sheet[i + 1] for i, a in enumerate(sheet) if a == "-ss"], ["2", "9.5"])
        self.assertIn("[0:v][1:v]vstack=inputs=2[v]", sheet)
        # Each try is smaller than the one before.
        tries = compose.INLINE_TRIES
        self.assertTrue(all(a[0] * a[1] > b[0] * b[1] for a, b in zip(tries, tries[1:])))


if __name__ == "__main__":
    unittest.main()
