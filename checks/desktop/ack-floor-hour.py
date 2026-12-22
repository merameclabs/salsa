#!/usr/bin/env python3
"""The ack floor on a real Windows host, for an hour (in a lab): an agent's rdp desktop that no one
watches, observed every 3 s, its picture current at each observe. On gate 43's agent43.py and
ack-floor.py's dev stats, loaded by path. Run with `python3 -I` by ack-floor-hour-lab.sh, in the dev
shell (ffmpeg decodes each picture), against the `salsa serve --dev` whose state directory is
--state, with $SALSA_URL and $SALSA_BIN set. The target's desktop runs the lab's workload
(its interop matrix installs it): a window that types, animates and scrolls above the taskbar.

    ack-floor-hour.py --state DIR --target T --out DIR [--minutes M] [--clock X,Y,W,H] [--pause X,Y]

1. The open settles; the session is paced by the floor and holds its host to SMALL_CACHE. The hour
   starts once two observes a second apart differ above the taskbar, within 30 s, and an `ok:` line
   says how long that took: a Windows host that takes a disconnected session back can draw black
   for 2 to 3 s first, which the open waits out (salsa frame tells the edge of the logon screen's
   surface deleted between frames), so the hour starts at once.
2. For M minutes (60), an observe with no settle every 3 s. Each picture is compared with the one
   before, 3 s earlier: above the taskbar it differs (the workload moves; the same picture twice is
   a frozen screen). An observe that fails (a call refused, no token for it as when the store's
   disk stalls, a connection that broke) is a problem like any other, and the next one is compared
   with the last picture there was; after LOST of them in a row (a minute) the session is taken
   for gone and the hour ends there. The taskbar's clock (--clock, by default the 90 x 40 px left of the bottom right
   corner's 50) changes when the wall clock's minute does, and only then: a picture taken more
   than SKEW s after a minute began that still shows the old one is stale, as is a minute with no
   change. wall clock: the host's clock and this machine's are compared, both kept by NTP.
3. Every 30 s the dev stats: `video.pacing` is `floor`, `gfx.small_cache` is true, and over each 30
   s the floor acked 1.5 to 2.5 frames a second and the host drew 1.5 to 3.5 (it waits at its
   window of unacknowledged frames).
4. At the end an act clicks the workload's Pause (--pause, a screen point): it settles on a changed
   screen, and two observes 2 s apart are then the same picture above the taskbar. A second click
   (Resume) and they differ again. The session closes: it never ended on its own.

It prints `ok: ...` lines and `measured: {...}`; every problem is kept to the end (an hour isn't
thrown away for one, and `measured:` has what there was of it), then it exits 1 with `FAIL: ...`
lines. --out gets ticks.jsonl (one line an
observe), and the PNG of the first observe, of each clock change's, of one in 100, and of any
problem's.
"""

import argparse
import hashlib
import http.client
import importlib.util
import json
import pathlib
import struct
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


floor = _load("ackfloor", HERE / "ack-floor.py")
# Gate 43's agent43.py and gate 30's desk.py as ack-floor.py loaded them: a second load would be a
# second Fail, and no `except Fail` here would catch the one floor.stats raises.
a43 = floor.a43
d30 = a43.d30
Fail, want, say, must = d30.Fail, d30.want, d30.say, d30.must

TICK = 3.0  # an observe every 3 s
STATS_EVERY = 10  # ticks between two readings of the dev stats
TASKBAR = 40  # px, at the bottom of the screen
# What a call ends in when it has no answer: a refusal (Fail), mcp21's exit when salsa-dev got no
# token for it, a connection that broke, a process (salsa-dev, ffmpeg, curl) that didn't end in time.
BROKE = (Fail, SystemExit, OSError, http.client.HTTPException, subprocess.TimeoutExpired)
LOST = 20  # failed observes in a row (a minute) after which the session is taken for gone
SKEW = 2.0  # s the host's clock, its taskbar's redraw and the floor's pace may put a change late
ACKS = (1.5, 2.5)  # the floor's acks a second
FRAMES = (1.5, 3.5)  # the host's frames a second under the floor


def rgb(png):
    """(width, height, the picture's RGB bytes), decoded by ffmpeg."""
    want(png[:8] == b"\x89PNG\r\n\x1a\n", "an observe's image isn't a PNG")
    w, h = struct.unpack(">II", png[16:24])
    out = subprocess.run(["ffmpeg", "-loglevel", "error", "-i", "pipe:0", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"],
                         input=png, capture_output=True, timeout=30)
    want(out.returncode == 0 and len(out.stdout) == w * h * 3,
         f"ffmpeg decoded {len(out.stdout)} bytes of a {w} x {h} PNG: {out.stderr[-300:]!r}")
    return w, h, out.stdout


def crop_sha(w, raw, rect):
    x, y, cw, ch = rect
    h = hashlib.sha256()
    for row in range(y, y + ch):
        h.update(raw[(row * w + x) * 3:(row * w + x + cw) * 3])
    return h.hexdigest()


class Watch:
    """One observe's picture: when it was taken, and its two zones' hashes."""

    def __init__(self, a, handle, clock):
        r = a.call("observe", {"handle": handle})
        got = must(r, "an observe")
        self.at = time.time()  # wall clock: compared with the taskbar's clock
        self.ms = r.ms
        self.age_ms = got.get("age_ms") or 0
        self.taken = self.at - self.age_ms / 1000
        want(len(r.images) == 1, f"an observe brought {len(r.images)} images: {r.describe()}")
        self.png = r.image_bytes()
        self.w, self.h, raw = rgb(self.png)
        self.window = crop_sha(self.w, raw, (0, 0, self.w, self.h - TASKBAR))
        self.clock = crop_sha(self.w, raw, clock(self.w, self.h))


def rate(xs):
    xs = sorted(xs)
    return {"min": round(xs[0], 2), "p50": round(xs[len(xs) // 2], 2), "max": round(xs[-1], 2)} if xs else None


def point(s):
    x, y = (int(v) for v in s.split(","))
    return x, y


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", required=True)
    p.add_argument("--target", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--minutes", type=float, default=60)
    p.add_argument("--clock", help="the taskbar clock's rectangle, X,Y,W,H in screen pixels")
    p.add_argument("--pause", type=point, default=(56, 55), help="a point on the workload's Pause button")
    o = p.parse_args()
    out = pathlib.Path(o.out)
    out.mkdir(parents=True, exist_ok=True)
    if o.clock:
        fixed = tuple(int(v) for v in o.clock.split(","))
        clock = lambda w, h: fixed
    else:
        clock = lambda w, h: (w - 140, h - TASKBAR, 90, TASKBAR)
    problems = []

    def problem(text, watch=None, name=None):
        problems.append(text)
        print(f"problem: {text}", file=sys.stderr, flush=True)
        if watch is not None and len(problems) <= 20:
            (out / f"problem-{name}.png").write_bytes(watch.png)

    def broke(e):
        return str(e) if isinstance(e, (Fail, SystemExit)) else f"{type(e).__name__}: {e}"

    def attempt(what, f):
        """f(), or None with a problem when a call in it had no answer."""
        try:
            return f()
        except BROKE as e:
            problem(f"{what}: {broke(e)}")
            return None

    m = {}  # what was measured, as far as the run got
    a = d30.Agent(o.state)
    try:
        _, got = a43.opened(a, o.target, f"session_open on {o.target}")
        opened = time.monotonic()
        hd = got["handle"]
        sid = floor.sid_of(o.state, hd)
        s = floor.wait_stats(sid, lambda s: s["video"]["pacing"] == "floor", "the open's session paced by the floor", 30)
        want(s["gfx"]["small_cache"] is True, f"the agent's session isn't held to SMALL_CACHE: gfx {s['gfx']}")
        say(f"the agent's session on {o.target} is paced by the floor and holds its host to SMALL_CACHE "
            f"(caps {s['gfx'].get('caps')})")

        w0 = Watch(a, hd, clock)
        while True:
            time.sleep(1)
            w1 = Watch(a, hd, clock)
            if w1.window != w0.window and w1.clock == w0.clock:
                break
            want(time.monotonic() < opened + 30, "no two observes a second apart showed the workload moving within 30 s of the open")
            w0 = w1
        say(f"the workload was seen moving {time.monotonic() - opened:.1f} s after the open settled: the hour starts")

        ticks = (out / "ticks.jsonl").open("w")
        n = int(o.minutes * 60 / TICK)
        start = time.monotonic()
        prev = None
        made = same = flips = failed = lost = 0
        minutes = set()  # the wall clock's minutes that began between two observes
        lags, ages, calls, acks, frames, pacing = [], [], [], [], [], {}
        last_stats = (floor.stats(sid), time.monotonic())
        for i in range(n + 1):
            time.sleep(max(0.0, start + i * TICK - time.monotonic()))
            made = i + 1
            if i and i % STATS_EVERY == 0:
                s, t = attempt(f"observe {i}: the dev stats", lambda: floor.stats(sid)), time.monotonic()
                if s is not None:
                    s0, t0 = last_stats
                    acks.append((s["video"]["floor"]["acks"] - s0["video"]["floor"]["acks"]) / (t - t0))
                    frames.append((floor.frames(s) - floor.frames(s0)) / (t - t0))
                    pacing[s["video"]["pacing"]] = pacing.get(s["video"]["pacing"], 0) + 1
                    if s["video"]["pacing"] != "floor" or s["gfx"]["small_cache"] is not True:
                        problem(f"observe {i}: pacing {s['video']['pacing']}, small_cache {s['gfx']['small_cache']}")
                    if not ACKS[0] <= acks[-1] <= ACKS[1]:
                        problem(f"observe {i}: the floor acked {acks[-1]:.2f} frames a second since the last reading")
                    if not FRAMES[0] <= frames[-1] <= FRAMES[1]:
                        problem(f"observe {i}: the host drew {frames[-1]:.2f} frames a second since the last reading")
                    last_stats = (s, t)
            w = attempt(f"observe {i}", lambda: Watch(a, hd, clock))
            if w is None:
                failed += 1
                lost += 1
                ticks.write(json.dumps({"i": i, "at": round(time.time(), 3), "failed": True}) + "\n")  # wall clock: the log's
                ticks.flush()
                if lost == LOST:
                    problem(f"observe {i}: the last {LOST} observes failed: the session is taken for gone, and the hour ends here")
                    break
                continue
            lost = 0
            ages.append(w.age_ms)
            calls.append(w.ms)
            flipped = False
            if prev is None:
                (out / "first.png").write_bytes(w.png)
            else:
                if w.window == prev.window:
                    same += 1
                    problem(f"observe {i}: the picture above the taskbar is the one of {w.at - prev.at:.0f} s before", w, f"same-{i}")
                flipped = w.clock != prev.clock
                # The minutes that began between the two pictures, give or take SKEW.
                sure = int((w.taken - SKEW) // 60) > int((prev.taken + SKEW) // 60)
                maybe = int((w.taken + SKEW) // 60) > int((prev.taken - SKEW) // 60)
                if maybe:
                    minutes.add(int((w.taken + SKEW) // 60))
                if flipped:
                    flips += 1
                    lags.append(w.taken % 60 if w.taken % 60 < 30 else w.taken % 60 - 60)
                    if flips <= 3:
                        (out / f"clock-{flips}.png").write_bytes(w.png)
                    if not maybe:
                        problem(f"observe {i}: the taskbar's clock changed {w.taken % 60:.1f} s into a minute", w,
                                f"clock-late-{i}")
                elif sure:
                    problem(f"observe {i}: a minute began {w.taken % 60:.1f} s before this picture, whose "
                            f"taskbar clock is still that of the one before", w, f"clock-stale-{i}")
            if i % 100 == 50:
                (out / f"sample-{i}.png").write_bytes(w.png)
            ticks.write(json.dumps({"i": i, "at": round(w.at, 3), "age_ms": w.age_ms, "ms": round(w.ms, 1),
                                    "window": w.window[:12], "clock": w.clock[:12], "flipped": flipped}) + "\n")
            ticks.flush()
            prev = w
        ticks.close()
        elapsed = time.monotonic() - start
        # Each minute that began showed as one change of the clock (the first and last, within SKEW
        # of an observe, may or may not have).
        if not len(minutes) - 2 <= flips <= len(minutes):
            problem(f"the taskbar's clock changed {flips} times while {len(minutes)} minutes began")
        m = {"minutes": round(elapsed / 60, 1), "observes": made, "observes_failed": failed, "same_as_3s_before": same,
             "clock_changes": flips, "minutes_begun": len(minutes),
             "clock_change_s_into_minute": rate(lags), "age_ms": rate(ages), "observe_ms": rate(calls),
             "floor_acks_per_s": rate(acks), "host_frames_per_s": rate(frames), "pacing": pacing}
        want(lost < LOST, "no act at the end: the session is gone")
        say(f"{made} observes over {elapsed / 60:.1f} min: {failed} failed, {same} the same as 3 s before; the "
            f"taskbar's clock changed {flips} times as {len(minutes)} minutes began")

        r = a.call("act", {"handle": hd, "space": "screen", "settle": {"timeout_ms": 8000},
                           "actions": [a43.click(*o.pause)]})
        settle = a43.settle_of(must(r, "the act on Pause")["observation"], "the act on Pause")
        m.update({"act_ms": round(r.ms, 1), "act_settle": settle})
        if not (settle["settled"] is True and settle["changed"] is True):
            problem(f"the act on Pause: settle {settle}")
        time.sleep(1)
        w1 = Watch(a, hd, clock)
        time.sleep(2)
        w2 = Watch(a, hd, clock)
        if w1.window != w2.window:
            problem("after Pause, two observes 2 s apart differ above the taskbar: the click didn't pause the workload",
                    w2, "pause")
        must(a.call("act", {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(*o.pause)]}),
             "the act on Resume")
        time.sleep(2)
        w3 = Watch(a, hd, clock)
        if w3.window == w2.window:
            problem("after Resume, the picture is still the paused one", w3, "resume")
        s = floor.wait_stats(sid, lambda s: s["video"]["pacing"] == "floor", "paced by the floor again after the acts")
        m.update({"small_cache": s["gfx"]["small_cache"], "caps": s["gfx"].get("caps"), "frames": floor.frames(s)})
        say(f"an act after the hour settles (settle {json.dumps(settle)}), and the floor paces the session again")
        a43.close(a, hd)
    except BROKE as e:
        problem(broke(e))
    if m:
        print("measured: " + json.dumps(m), flush=True)
    if problems:
        for text in problems:
            print(f"FAIL: {text}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
