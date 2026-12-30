#!/usr/bin/env python3
"""The ack floor on VNC servers, black-box: what an agent loses by `agent_rate = "paced"`, which is
nothing. On ack-floor.py's helpers (and through them gates 43's and 30's), loaded by path. Run with
`python3 -I` by ack-floor-vnc.sh, once under each agent_rate, against the `salsa serve --dev` whose
state directory is --state, with $SALSA_URL, $SALSA_SWP, $SALSA_BIN and $SALSA_DEV_BIN set.

    ack-floor-vnc.py --state DIR --target T --display :N --rate paced|full_rate --scratch DIR

An xterm prints 20 lines a second all along, so that the floor always has something to hold back,
and a second one, 300 x 200 or so, is one colour, which it changes when told.

1. Unwatched, over 4 s, the session takes at most 3 frames a second when paced, and at least 1; and
   at full rate at least twice as many as that.
2. TURNS times the colour changes, and SEEN_MS later the agent takes a plain observe: its picture
   has the new colour every time, paced or not, at a different point of the floor's half second
   each time. Then ACTS times with an act on nothing (a pointer move) whose settle answers, THINKS
   seconds apart as a model's are: the same. Then as many acts with no colour changed, the animation
   alone moving ("act_alone"): most calls' case. (What animates is known by three changes in 3 s outside
   the acts, so acts closer together than that find it less well known under the floor.)
3. While a watcher is there (`salsa-dev probe watch`), paced or not, the frames are at least twice
   the paced ones', from its first second on, and it is paced again once it left.

It prints `ok: ...` lines, and last `measured: {...}`: the frames a second, and each call's median
and slowest time in ms; it exits 1 with `FAIL: ...`.
"""

import argparse
import importlib.util
import json
import os
import pathlib
import statistics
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


floor = _load("ack_floor", HERE / "ack-floor.py")
a43, d30 = floor.a43, floor.d30
Fail, want, say, must = d30.Fail, d30.want, d30.say, d30.must

WINDOW = 4.0  # seconds over which a rate is measured
PACED_MAX = 3.0  # frames a second, at most, under the floor (one each half second)
PACED_MIN = 1.0
TURNS = 16
ACTS = 8  # as many as the points of the half second below
THINKS = 3.0
# How long after the colour is asked for the agent looks: xterm draws it, and x11vnc, which polls its
# screen, sees it. Under the floor's half second, so that most turns fall where it holds a request.
SEEN_MS = 200
# The colour xterm: its place, and a point well inside it.
COLOUR_AT = "40x12+700+400"
POINT = (800, 480)
READER = 'while read -r c; do printf "\\033]11;%s\\007\\033[2J\\033[?25l" "$c"; done <"$0"'


def spawn_xterm(display, geometry, *command):
    return subprocess.Popen(["xterm", "-geometry", geometry, "-e", *command], env=floor.x_env(display),
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def rate(sid):
    """The session's frames a second over WINDOW."""
    s0, t0 = floor.stats(sid), time.monotonic()
    time.sleep(WINDOW)
    s1, t1 = floor.stats(sid), time.monotonic()
    return (s1["frames"] - s0["frames"]) / (t1 - t0)


def colour(n):
    """The n-th colour, no two alike and none a terminal's own."""
    return (40 + n * 13 % 200, 200 - n * 7 % 150, 60 + n * 29 % 180)


def shows(r, rgb, what):
    w, _, rows = a43.image_rows(r, what)
    x, y = POINT
    row = rows[y]
    want(x < w, f"{what}: the picture is {w} wide")
    return tuple(row[x * 3:x * 3 + 3]) == rgb


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", required=True)
    p.add_argument("--target", required=True)
    p.add_argument("--display", required=True)
    p.add_argument("--rate", choices=["paced", "full_rate"], required=True)
    p.add_argument("--scratch", required=True)
    o = p.parse_args()
    paced = o.rate == "paced"
    what = f"{o.target}, {o.rate}"
    a = d30.Agent(o.state)
    fifo = os.path.join(o.scratch, f"colour-{o.target}-{o.rate}")
    os.mkfifo(fifo)
    procs = []
    pipe = None
    try:
        procs.append(spawn_xterm(o.display, "30x6+700+0", "bash", "--noprofile", "--norc", "-c", floor.ANIMATION))
        procs.append(spawn_xterm(o.display, COLOUR_AT, "bash", "--noprofile", "--norc", "-c", READER, fifo))
        pipe = os.open(fifo, os.O_WRONLY)

        def paint(rgb):
            os.write(pipe, "#{:02x}{:02x}{:02x}\n".format(*rgb).encode())

        time.sleep(1)
        want(all(x.poll() is None for x in procs), "an xterm exited")
        _, got = a43.opened(a, o.target, f"session_open on {what}")
        hd = got["handle"]
        sid = floor.sid_of(o.state, hd)
        pacing = "floor" if paced else "frame"
        floor.wait_stats(sid, lambda s: s["video"]["pacing"] == pacing and s["pacing"]["paced"] is paced,
                         f"{what}: paced by the {pacing}")

        fps = rate(sid)
        if paced:
            want(PACED_MIN <= fps <= PACED_MAX, f"{what}: {fps:.2f} frames a second, not {PACED_MIN} to {PACED_MAX}")
        else:
            want(fps >= 2 * PACED_MAX, f"{what}: {fps:.2f} frames a second at full rate")
        say(f"{what}: {fps:.2f} frames a second of a 20 Hz animation, unwatched")

        times = {"observe": [], "act": [], "act_alone": []}
        stale = dict.fromkeys(times, 0)
        for n, call in enumerate(["observe"] * TURNS + ["act"] * ACTS + ["act_alone"] * ACTS):
            tool = call.removesuffix("_alone")
            # Each turn at another point of the floor's half second.
            time.sleep((0.6 if tool == "observe" else THINKS) + n % 8 * 0.0625)
            if call == tool:
                rgb = colour(n)
                paint(rgb)
            time.sleep(SEEN_MS / 1000)
            args = {"handle": hd}
            if tool == "act":
                args |= {"space": "screen", "settle": {"until": "quiet", "timeout_ms": 5000},
                         "actions": [{"type": "move", "x": 500 + n, "y": 300}]}
            r, t0, t1 = a43.timed(a, tool, args)
            must(r, f"{what}: {call} {n}")
            times[call].append((t1 - t0) * 1000)
            stale[call] += not shows(r, rgb, f"{what}: {call} {n}")
        want(not any(stale.values()), f"{what}: pictures without what the screen had shown for {SEEN_MS} ms, "
                                      f"of {TURNS} observes and {ACTS} acts: {stale}")
        say(f"{what}: {TURNS} observes and {2 * ACTS} acts each saw what the screen had shown for {SEEN_MS} ms")

        script = os.path.join(o.scratch, f"watch-{o.target}-{o.rate}.jsonl")
        with open(script, "w", encoding="utf-8") as f:
            f.write(json.dumps({"sleep_ms": int(WINDOW * 1000) + 4000}) + "\n" + json.dumps({"close": True}) + "\n")
        watch = subprocess.Popen([os.environ["SALSA_DEV_BIN"], "probe", "watch", "--url", os.environ["SALSA_SWP"],
                                  "--insecure", "--join", hd, "--script", script, "--out", script + ".out"],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        procs.append(watch)
        floor.wait_stats(sid, lambda s: s["video"]["pacing"] == "frame" and s["pacing"]["paced"] is False,
                         f"{what}: full rate for a watcher")
        watched = rate(sid)
        want(watched >= 2 * PACED_MAX, f"{what}: {watched:.2f} frames a second with a watcher there")
        want(watch.wait(30) == 0, f"{what}: the watcher: {watch.stderr.read()[-600:]}")
        floor.wait_stats(sid, lambda s: s["pacing"]["paced"] is paced, f"{what}: paced again once the watcher left")
        say(f"{what}: {watched:.2f} frames a second while somebody watches")
        a43.close(a, hd)
        print("measured: " + json.dumps(
            {"target": o.target, "rate": o.rate, "fps": round(fps, 2), "watched_fps": round(watched, 2)}
            | {f"{k}_ms": {"p50": round(statistics.median(v), 1), "max": round(max(v), 1)} for k, v in times.items()}))
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)
    finally:
        if pipe is not None:
            os.close(pipe)
        for x in procs:
            if x.poll() is None:
                x.terminate()
            x.wait(10)


if __name__ == "__main__":
    main()
