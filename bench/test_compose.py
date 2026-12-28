"""Tests of compose.py (the check bench.unit): the clips' plan, a recording's pictures laid out
in time, what a clip's own pictures say, the header's words, and ffmpeg's arguments."""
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
        self.assertEqual(compose.header_texts("motion", "vnc", mobile, "Salsa 0.2.0", "Apache Guacamole 1.6.0"),
                         {"left": "Salsa 0.2.0", "right": "Apache Guacamole 1.6.0",
                          "under": "Video in a window, VNC, on the mobile link: 150 ms round trip, 20 ms jitter, 1 % loss, 5 / 1 Mbit/s"})

    def test_names(self):
        self.assertEqual(compose.media_names("motion", "vnc", "lossy-wifi"),
                         {"video": "motion-vnc-lossy-wifi.webm", "inline": "motion-vnc-lossy-wifi.webp", "sheet": "motion-vnc-lossy-wifi-sheet.png"})

    def test_a_time_at_a_glance(self):
        self.assertEqual([compose.seconds_words(ms) for ms in (8.4, 99.4, 266, 994, 996, 6253)],
                         ["8 ms", "99 ms", "270 ms", "990 ms", "1.0 s", "6.3 s"])


class Plan(unittest.TestCase):
    def test_the_clips_recorded_are_the_plans_on_the_profiles_named(self):
        every = ["lan", "broadband", "transcontinental", "lossy-wifi", "mobile", "constrained"]
        plain = compose.takes(every)
        self.assertEqual(len(plain), sum(len(on) for _, _, on in compose.PLAN))
        self.assertEqual(compose.takes(["mobile"]), [("motion", "vnc", "mobile"), ("typing", "ssh", "mobile"), ("open", "rdp", "mobile")])
        self.assertEqual(compose.takes(["mobile"], clips=["typing"]), [("typing", "ssh", "mobile")])
        self.assertEqual(compose.takes(["mobile"], protocols=["rdp"], more=True),
                         [("open", "rdp", "mobile"), ("motion", "rdp", "mobile")])
        self.assertEqual(compose.takes(["nowhere"]), [])
        # --more adds, and takes nothing away; no clip is planned twice; each is a clip with
        # its words and its sheet.
        more = compose.takes(every, more=True)
        self.assertEqual(more[:len(plain)], plain)
        self.assertEqual(len(set(more)), len(more))
        self.assertTrue(all(clip in compose.CLIPS and clip in compose.SHEET for clip, _, _ in more))


class Captions(unittest.TestCase):
    """What is said under each product is read from its own recording."""

    def take(self, clip, **more):
        return {"clip": clip, "lead_ms": 1000, "end_ms": 3000, "zero": 50000, **more}

    def test_the_motion_scene_frames_a_second_and_how_far_behind(self):
        # A page that shows a new frame of the scene every 100 ms, each 200 ms old as it shows.
        readings = [{"t": 50600 + 100 * i, "code": 300 + 100 * i, "age": 200} for i in range(25)]
        self.assertIsNone(compose.motion_at(readings, 50500))
        self.assertEqual(compose.motion_at(readings, 50600)["fps"], 1)
        # In the second before 52 000: the frames first shown from 51 100 to 52 000, ten of them.
        self.assertEqual(compose.motion_at(readings, 52000), {"fps": 10, "behind_ms": 200})
        # The frame on the page ages until the next one comes.
        self.assertEqual(compose.motion_at(readings, 52050)["behind_ms"], 250)
        # The same frame drawn again is not another frame, and a picture with no frame says nothing.
        again = sorted(readings + [{"t": r["t"] + 50, "code": r["code"], "age": 250} for r in readings]
                       + [{"t": 51020, "code": None, "age": None}], key=lambda r: r["t"])
        self.assertEqual(compose.motion_at(again, 52000)["fps"], 10)
        said = compose.captions(self.take("motion", readings=readings))
        self.assertEqual(said[0], {"from": 1.0, "to": 1.5, "text": "waiting for the video"})
        self.assertEqual(said[-1]["text"], "10 frames a second · 200 ms behind")
        # The words cover the clip from its zero to its end with no gap, and all can be drawn.
        self.assertEqual((said[0]["from"], said[-1]["to"]), (1.0, 4.0))
        self.assertTrue(all(a["to"] == b["from"] for a, b in zip(said, said[1:])))
        self.assertTrue(all(compose.SAFE.match(c["text"]) for c in said))
        self.assertEqual(compose.said(self.take("motion", readings=readings)), {"fps": 10, "behind_ms": 200})
        self.assertEqual(compose.said(self.take("motion", readings=[])), {"fps": None, "behind_ms": None})

    def test_typing_says_the_median_key_so_far(self):
        keys = [{"t": 50000, "ms": 10}, {"t": 50110, "ms": 14}, {"t": 50220, "ms": 180}, {"t": 50330, "ms": None}]
        said = compose.captions(self.take("typing", keys=keys))
        self.assertEqual(said[0], {"from": 1.0, "to": 4.0, "text": "key to screen 14 ms"})
        late = compose.captions(self.take("typing", keys=[{"t": 50000, "ms": 700}, {"t": 50110, "ms": 800}]))
        self.assertEqual([c["text"] for c in late], ["no key on screen yet", "key to screen 750 ms"])
        self.assertEqual(compose.said(self.take("typing", keys=keys)), {"key_ms": 14, "keys_shown": 3, "keys": 4})

    def test_an_open_runs_a_stopwatch_to_its_first_picture(self):
        said = compose.captions(self.take("open", first_ms=378.4))
        self.assertEqual(said, [{"from": 1.0, "to": 1.3784, "timer": True}, {"from": 1.3784, "to": 4.0, "text": "first picture after 380 ms"}])
        # No picture within the clip: the stopwatch runs to its end.
        for first in (None, 9000):
            self.assertEqual(compose.captions(self.take("open", first_ms=first)), [{"from": 1.0, "to": 4.0, "timer": True}])
        self.assertEqual(compose.said(self.take("open", first_ms=378.4)), {"first_picture_ms": 378.4})


class Ffmpeg(unittest.TestCase):
    def test_the_video_is_both_boxes_side_by_side_in_a_royalty_free_codec(self):
        crops = ({"x": 72, "y": 72, "width": 1280, "height": 800}, {"x": 0, "y": 0, "width": 1280, "height": 800})
        said = ([{"from": 1.0, "to": 1.378, "timer": True}, {"from": 1.378, "to": 6.0, "text": "first picture after 380 ms"}],
                [{"from": 1.0, "to": 6.0, "timer": True}])
        args = compose.video_args(("s.txt", "g.txt"), crops, {"left": "l", "right": "r", "under": "u"}, said, 1, 6, "out.webm")
        graph = args[args.index("-filter_complex") + 1]
        # The same treatment for both: each cut to its session's box and scaled alike, Salsa first.
        self.assertIn("[0:v]fps=30,crop=1280:800:72:72,scale=640:400:flags=lanczos,setsar=1[v0]", graph)
        self.assertIn("[1:v]fps=30,crop=1280:800:0:0,scale=640:400:flags=lanczos,setsar=1[v1]", graph)
        # The header above, the captions' band under.
        self.assertIn("[v0][v1]hstack=inputs=2,pad=1280:512:0:64", graph)
        # The header's words are drawn as written: "1 % loss" is no expansion for ffmpeg to choke on.
        self.assertEqual(graph.count(":expansion=none:"), 3)
        # Each product's words are under its own half, each while it holds; a stopwatch runs
        # from the clip's zero.
        self.assertIn("drawtext=text='first picture after 380 ms':x=16:y=476:fontsize=24:fontcolor=white:enable='between(t,1.378,5.999)'", graph)
        self.assertEqual(graph.count("mod(floor(max(0\\,t-1)*10)\\,10)"), 2)
        self.assertIn(":x=656:y=476:fontsize=24:fontcolor=white:enable='between(t,1.000,5.999)'", graph)
        # No clock of the target's unless asked for: the motion clip's, as its scene's own.
        self.assertNotIn("on the desktop itself", graph)
        clock = compose.video_args(("s.txt", "g.txt"), crops, {"left": "l", "right": "r", "under": "u"}, ([], []), 1.5, 6, "out.webm", clock=True)
        self.assertIn("mod(floor(max(0\\,t-1.5)*100)\\,100)\\:d\\:2}':x=w-tw-16", clock[clock.index("-filter_complex") + 1])
        # A part of the box is shown at one remote pixel to a video pixel, whatever its shape.
        strip = ({"x": 72, "y": 72, "width": 640, "height": 120}, {"x": 0, "y": 0, "width": 640, "height": 120})
        graph = compose.video_args(("s.txt", "g.txt"), strip, {"left": "l", "right": "r", "under": "u"}, ([], []), 1, 6, "out.webm")
        graph = graph[graph.index("-filter_complex") + 1]
        self.assertIn("crop=640:120:72:72,scale=640:120:", graph)
        self.assertIn("pad=1280:232:0:64", graph)
        # Words ffmpeg would read as its own are refused, not drawn wrongly.
        with self.assertRaises(ValueError):
            compose.video_args(("s.txt", "g.txt"), crops, {"left": "l", "right": "r", "under": "u"}, ([{"from": 0, "to": 1, "text": "50 % of it's"}], []), 1, 6, "out.webm")
        self.assertEqual(args[args.index("-c:v") + 1], "libvpx-vp9")
        self.assertEqual((args[args.index("-t") + 1], args[-1]), ("6", "out.webm"))
        self.assertNotIn("libx264", args)
        self.assertEqual(args.count("-i"), 2)

    def test_the_inline_animation_and_the_sheet(self):
        args = compose.inline_args("v.webm", 20, 60, "v.webp")
        self.assertIn("fps=20,scale=900:-2:flags=lanczos", args)
        self.assertEqual((args[args.index("-c:v") + 1], args[args.index("-loop") + 1]), ("libwebp_anim", "0"))
        sheet = compose.sheet_args("v.webm", [1.0, 8.5], 1, "s.png")
        self.assertEqual([sheet[i + 1] for i, a in enumerate(sheet) if a == "-ss"], ["2", "9.5"])
        self.assertIn("[0:v][1:v]vstack=inputs=2[v]", sheet)
        # Each try is smaller than the one before.
        tries = compose.INLINE_TRIES
        self.assertTrue(all(a[0] * a[1] > b[0] * b[1] for a, b in zip(tries, tries[1:])))
        # The first tries keep the frames a second that tell a smooth picture from a halting one.
        self.assertGreaterEqual(tries[0][0], 20)


if __name__ == "__main__":
    unittest.main()
