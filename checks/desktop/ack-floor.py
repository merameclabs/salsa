#!/usr/bin/env python3
"""The ack floor on FreeRDP's shadow server, black-box: an agent's rdp desktop that no one
watches acks about two of its host's frames a second, while a call of the agent's gets every frame.
On gate 43's agent43.py (and through it gate 30's desk.py), loaded by path. Run with `python3 -I`
by ack-floor.sh, against the `salsa serve --dev` whose state directory is --state, with $SALSA_URL
and $SALSA_BIN set.

    ack-floor.py --state DIR --target T --display :N

1. The open settles; then the session's dev stats say `pacing: floor`.
2. A second xterm on the display prints 20 lines a second, which no call of the agent's caused: 3 s
   after it starts, over 4 s, the adapter receives at most 4 of the host's frames a second, and at
   least 1 (the picture keeps up), and the floor's acks count them.
3. An observe that settles for 3 s holds full rate: the host's frames come at least twice as fast.
4. An act types into the first xterm while the animation runs: it settles (the animation is left
   out, active). The animation stops; once the X screen is still, the floor alone (no call holds
   full rate) brings it: an observe with no settle 1.5 s later is the X screen (xwd).

It prints `ok: ...` lines, and `measured: {...}` with the rates; it exits 1 with `FAIL: ...`.
"""

import argparse
import importlib.util
import json
import os
import pathlib
import secrets
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
A43 = ROOT / "checks" / "43-settling-steps-and-staleness-on" / "agent43.py"


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


a43 = _load("agent43", A43)
d30 = a43.d30
Fail, want, say, must = d30.Fail, d30.want, d30.say, d30.must

# The animation: a second xterm, clear of the first one's top left, that prints 20 lines a second.
# wall clock: the animation prints the time only so that each line differs; nothing reads it.
ANIMATION = "while :; do date +%s.%N; sleep 0.05; done"
WINDOW = 4.0  # seconds over which the floor's rate is measured
FLOOR_MAX = 4.0  # frames a second, at most, under the floor (it acks 2; the shadow server
#                  slows down to it over a few seconds, where Windows stops at its window)
FLOOR_MIN = 1.0  # and at least: the picture keeps up


def x_env(display):
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XDG_SESSION_TYPE", "XAUTHORITY")}
    env["DISPLAY"] = display
    return env


def sid_of(state, handle):
    """The agent session's id, from the audit's session.opened, within 5 s."""
    end = time.monotonic() + 5
    while time.monotonic() < end:
        out = subprocess.run([os.environ["SALSA_BIN"], "audit", "list", "--json", "--limit", "0",
                              "--state-dir", state], capture_output=True, timeout=30)
        if out.returncode == 0:
            for e in json.loads(out.stdout).get("entries", []):
                if e.get("action") == "session.opened" and (e.get("detail") or {}).get("handle") == handle:
                    return e["subject"]
        time.sleep(0.1)
    raise Fail(f"no session.opened for {handle} in the audit within 5 s")


def stats(sid):
    out = subprocess.run(["curl", "-sS", "-k", "--max-time", "10", f"{os.environ['SALSA_URL']}/api/dev/sessions/{sid}/stats"],
                         capture_output=True, timeout=30)
    want(out.returncode == 0, f"the dev stats: curl exited {out.returncode}: {out.stderr[-300:]!r}")
    try:
        return json.loads(out.stdout)
    except ValueError:
        raise Fail(f"the dev stats aren't JSON: {out.stdout[:300]!r}")


def wait_stats(sid, ok, what, seconds=10):
    end = time.monotonic() + seconds
    s = stats(sid)
    while not ok(s):
        if time.monotonic() > end:
            raise Fail(f"{what} within {seconds} s: video {json.dumps(s.get('video', {}).get('pacing'))}, "
                       f"floor {json.dumps(s.get('video', {}).get('floor'))}")
        time.sleep(0.1)
        s = stats(sid)
    return s


def frames(s):
    return s["gfx"]["frames"]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", default=os.environ.get("SALSA_STATE"))
    p.add_argument("--target", required=True)
    p.add_argument("--display", required=True)
    o = p.parse_args()
    a = d30.Agent(o.state)
    anim = None
    try:
        _, got = a43.opened(a, o.target, "session_open on the shadow server")
        hd = got["handle"]
        sid = sid_of(o.state, hd)
        s = wait_stats(sid, lambda s: s["video"]["pacing"] == "floor", "the open's session paced by the floor")
        want(s["video"]["floor"]["paced"] is True and s["video"]["floor"]["held"] is False,
             f"the floor: {s['video']['floor']}")
        want(s["gfx"]["small_cache"] is True, f"the agent's session isn't held to SMALL_CACHE: gfx {s['gfx']}")
        say("an agent's rdp desktop that no one watches is paced by the floor, and holds its host to SMALL_CACHE")

        anim = subprocess.Popen(["xterm", "-geometry", "30x6+700+0", "-e", "bash", "--noprofile", "--norc", "-c",
                                 ANIMATION], env=x_env(o.display), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(3)
        want(anim.poll() is None, "the animation's xterm exited")
        s0, t0 = stats(sid), time.monotonic()
        time.sleep(WINDOW)
        s1, t1 = stats(sid), time.monotonic()
        floor_fps = (frames(s1) - frames(s0)) / (t1 - t0)
        acks = s1["video"]["floor"]["acks"] - s0["video"]["floor"]["acks"]
        want(s1["video"]["pacing"] == "floor", f"pacing {s1['video']['pacing']} under the animation")
        want(FLOOR_MIN <= floor_fps <= FLOOR_MAX,
             f"under the floor the host drew {floor_fps:.2f} frames a second of a 20 Hz animation; "
             f"want {FLOOR_MIN} to {FLOOR_MAX}")
        want(acks >= FLOOR_MIN * WINDOW, f"the floor acked {acks} frames in {WINDOW} s")
        say(f"unwatched, the host drew {floor_fps:.2f} frames a second of a 20 Hz animation; the floor acked {acks}")

        s0, t0 = stats(sid), time.monotonic()
        r = a.call("observe", {"handle": hd, "settle": {"until": "quiet", "quiet_ms": 5000, "timeout_ms": 3000}})
        must(r, "an observe that settles for 3 s")
        s1, t1 = stats(sid), time.monotonic()
        full_fps = (frames(s1) - frames(s0)) / (t1 - t0)
        want(full_fps >= 2 * floor_fps,
             f"while an observe settled the host drew {full_fps:.2f} frames a second, under twice the "
             f"floor's {floor_fps:.2f}")
        say(f"while an observe settles: {full_fps:.2f} frames a second (full rate)")

        text = f"echo floor-{secrets.token_hex(3)}\n"
        r = a.call("act", {"handle": hd, "space": "screen", "settle": {"timeout_ms": 8000},
                           "actions": [a43.click(200, 100), {"type": "type", "text": text}]})
        s = a43.settle_of(must(r, "an act beside the animation")["observation"], "an act beside the animation")
        want(s["settled"] is True and s["changed"] is True, f"the act beside the animation: {s}")
        say("an act beside the animation settles")

        anim.terminate()
        anim.wait(10)
        anim = None
        screen = a43.stable_xwd(o.display, "after the animation stopped")
        time.sleep(1.5)
        want(stats(sid)["video"]["pacing"] == "floor", "no longer paced by the floor after the act")
        r = a.call("observe", {"handle": hd})
        want(a43.png_xwd(r, "the observe under the floor") == screen,
             "an observe under the floor, 1.5 s after the X screen went still, isn't the X screen")
        say("under the floor, an observe 1.5 s after the screen went still shows it as it is")
        print("measured: " + json.dumps({"floor_fps": round(floor_fps, 2), "full_fps": round(full_fps, 2),
                                         "floor_acks": acks}))
        a43.close(a, hd)
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)
    finally:
        if anim is not None:
            anim.terminate()
            anim.wait(10)


if __name__ == "__main__":
    main()
