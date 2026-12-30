#!/usr/bin/env python3
"""Whether a VNC desktop still answers (`silent_ms`), black-box, on the calm screen of a testenv. On gate
43's and 30's helpers, loaded by path. Run with `python3 -I` by alive-vnc.sh against the `salsa serve
--dev` whose state directory is --state, with $SALSA_URL and $SALSA_BIN set.

    alive-vnc.py --state DIR --target T --server PID --over MS

1. LOOKS observes a second apart, as an agent at work makes them: each says silent_ms null.
2. PAUSES observes, each more than ten seconds after the one before: null too, and their median is at
   most MS longer than at work: the answer they wait for.
3. The desktop's X server PID stops (SIGSTOP), its connections open. The next observe but ten seconds
   later says for how long it hasn't answered, with its picture all the same, and takes 3 s longer at
   most. Once the server goes on (SIGCONT) an observe says null again.

It prints `ok: ...` lines with the times, and exits 1 with `FAIL: ...`.
"""

import argparse
import importlib.util
import os
import pathlib
import signal
import statistics
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


a43 = _load("agent43", HERE.parent / "43-settling-steps-and-staleness-on" / "agent43.py")
d30 = a43.d30
Fail, want, say, must = d30.Fail, d30.want, d30.say, d30.must

LOOKS = 8
PAUSES = 3
PAUSE = 10.5  # past the ten seconds for which an answer counts
WAITS_MS = 3000


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", required=True)
    p.add_argument("--target", required=True)
    p.add_argument("--server", required=True, type=int)
    p.add_argument("--over", required=True, type=float)
    o = p.parse_args()
    a = d30.Agent(o.state)
    stopped = False
    try:
        _, got = a43.opened(a, o.target, f"session_open on {o.target}")
        hd = got["handle"]

        def look(what):
            """An observe: its silent_ms, and how long it took in ms."""
            r, t0, t1 = a43.timed(a, "observe", {"handle": hd})
            obs = must(r, f"{o.target}: {what}")
            want(obs["image"] is not None, f"{o.target}: {what}: no picture")
            return obs["silent_ms"], (t1 - t0) * 1000

        work, paused = [], []
        for times, pause, n in ((work, 1.0, LOOKS), (paused, PAUSE, PAUSES)):
            for k in range(n):
                time.sleep(pause)
                silent, ms = look(f"observe {k} after {pause} s")
                want(silent is None, f"{o.target}: silent for {silent} ms after {pause} s, and it answers")
                times.append(ms)
        at_work, after = statistics.median(work), statistics.median(paused)
        want(after <= at_work + o.over, f"{o.target}: an observe after {PAUSE} s took {after:.0f} ms, at work "
                                        f"{at_work:.0f} ms: more than {o.over:.0f} ms longer")
        say(f"{o.target}: an observe takes {at_work:.0f} ms at work and {after:.0f} ms after {PAUSE} s (the "
            f"least: {min(work):.0f} and {min(paused):.0f}; the most: {max(work):.0f} and {max(paused):.0f})")

        os.kill(o.server, signal.SIGSTOP)
        stopped = True
        look("the observe that asks a stopped desktop")
        time.sleep(PAUSE)
        silent, ms = look("the observe of a stopped desktop")
        want(silent is not None and silent >= PAUSE * 1000, f"{o.target}: stopped, and silent_ms is {silent}")
        want(ms <= after + WAITS_MS + 500, f"{o.target}: an observe of a stopped desktop took {ms:.0f} ms")
        os.kill(o.server, signal.SIGCONT)
        stopped = False
        again, _ = look("the observe of a desktop that goes on")
        want(again is None, f"{o.target}: goes on, and silent_ms is {again}")
        say(f"{o.target}: stopped with its connection open, it is said to be silent for {silent} ms, in {ms:.0f} ms")
        a43.close(a, hd)
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)
    finally:
        if stopped:
            os.kill(o.server, signal.SIGCONT)


if __name__ == "__main__":
    main()
