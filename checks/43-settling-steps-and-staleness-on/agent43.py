#!/usr/bin/env python3
"""Gate 43's agent client and scenarios, on gate 30's desk.py (its MCP and REST client,
PNG reader and checks), loaded by path, and the scene desktop's geometry (scenes.py). Run with
`python3 -I`. It speaks to the `salsa serve --dev` whose state directory is --state (default
$SALSA_STATE), as its dev agent.

    agent43.py [--state DIR] scenario NAME [OPTIONS]   prints `ok: …` lines; exits 1 with `FAIL: …`
    agent43.py [--state DIR] bench --target T --log F --control FIFO [--count N]
                                                       the measure's samples, as one JSON object

Scenarios (each opens sessions of its own, with fresh open_keys, and closes them):
    corpus  --target T --log F --control FIFO [--runs N]   zero false settles
    modes   --target T --log F --control FIFO              until, min_ms,
                                                           timeouts, ignore, observe's settle, the
                                                           open's, active regions, validation, REST
    stale   --target T --log F --control FIFO              staleness and events
    rdp     --target T --display :N                        settle and staleness on FreeRDP's shadow
                                                           server, against the X screen (xwd)

The scene desktop (scenes.py) is 1024 x 768, so the default image profile (1366 x 768) shows it at
scale 1: an observation's PNG is the screen's pixels exactly.
"""

import argparse
import importlib.util
import itertools
import json
import os
import pathlib
import secrets
import subprocess
import sys
import threading
import time

HERE = pathlib.Path(__file__).resolve().parent
CHECKS = HERE.parent


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


d30 = _load("desk30", CHECKS / "30-agent-desktops-observe-and-act" / "desk.py")
sc = _load("scenes43", HERE / "scenes.py")
XWD_RGB = CHECKS / "26-rdp-desktop" / "xwd_rgb.py"

Fail, want, say, short, must, refused = d30.Fail, d30.want, d30.say, d30.short, d30.must, d30.refused
W, H = 1024, 768
QUIET = 0.300  # the default quiet_ms, in seconds
# The active span (3 s), and a margin: a reset followed by this long a pause leaves no tile active,
# whatever the last act's animation drew after its window closed and before the reset stopped it.
ACTIVE_CLEAR = 3.2
STALE_TILES = ("the screen changed under the act's target since your last look at it; nothing ran: "
               "look at this screen and act again")
STALE_SIZE = ("the screen's size changed since your last look at it; nothing ran: look at this screen "
              "and act again")
SETTLE_KEYS = {"until", "settled", "changed", "waited_ms"}
EVENT_KEYS = {"type", "rect", "screen", "image"}


# ---------------------------------------------------------------------------------------------
# The scene desktop: its log, its control FIFO, and its pictures

class SceneLog:
    def __init__(self, path):
        self.path = path

    def all(self):
        with open(self.path, encoding="utf-8") as f:
            return [json.loads(line) for line in f if line.strip()]

    def after(self, t, **match):
        return [e for e in self.all() if e.get("mono", 0) >= t and all(e.get(k) == v for k, v in match.items())]

    def wait(self, t, timeout=10, **match):
        """The first entry at or after monotonic time t that matches, waiting up to `timeout` s."""
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            got = self.after(t, **match)
            if got:
                return got[0]
            time.sleep(0.02)
        raise Fail(f"the scene desktop logged no {match} after {t:.3f} within {timeout} s")

    def input(self, t):
        return [e for e in self.after(t) if e["type"] in ("pointer", "key")]

    def reached(self, t, pred, timeout=5):
        """Whether an input at or after t that `pred` takes reaches the desktop within `timeout` s:
        an act that returns no screen answers once its inputs are sent, before the desktop has
        them."""
        end = time.monotonic() + timeout
        while True:
            if any(pred(e) for e in self.input(t)):
                return True
            if time.monotonic() >= end:
                return False
            time.sleep(0.02)


def ctl(fifo, **cmd):
    with open(fifo, "w", encoding="utf-8") as f:
        f.write(json.dumps(cmd) + "\n")


def reset(log, fifo, settle=0.4):
    """Every scene stopped and the start picture drawn; returns once that change has had `settle` s."""
    t = time.monotonic()
    ctl(fifo, reset=True)
    log.wait(t, type="change", what="reset")
    time.sleep(settle)


def picture(width, height, fills=()):
    """The start picture, with [(rect, colour)] on top, as RGB rows."""
    bg = bytes(sc.BG)
    rows = [bytearray(bg * width) for _ in range(height)]

    def fill(rect, colour):
        x, y, w, h = rect
        x0, y0, x1, y1 = max(0, x), max(0, y), min(width, x + w), min(height, y + h)
        for row in range(y0, y1):
            rows[row][x0 * 3:x1 * 3] = bytes(colour) * (x1 - x0)

    for name in sc.TRIGGERS:
        fill(sc.trigger_rect(name, height), sc.TRIGGERS[name][1])
    for rect, colour in fills:
        fill(rect, colour)
    return rows


def diff(rows, exp, skip=()):
    """(how many pixels differ, the first as (x, y, got, want)), outside the `skip` rects."""
    bad, first = 0, None
    for y, (a, b) in enumerate(zip(rows, exp)):
        if a == b:
            continue
        spans = sorted((sx, sx + sw) for sx, sy, sw, sh in skip if sy <= y < sy + sh)
        x = 0
        for s0, s1 in spans + [(len(a) // 3, len(a) // 3)]:
            if a[x * 3:s0 * 3] != b[x * 3:s0 * 3]:
                for i in range(x, s0):
                    if a[i * 3:i * 3 + 3] != b[i * 3:i * 3 + 3]:
                        bad += 1
                        first = first or (i, y, tuple(a[i * 3:i * 3 + 3]), tuple(b[i * 3:i * 3 + 3]))
            x = max(x, s1)
    if len(rows) != len(exp):
        bad += 1
        first = first or ("rows", len(rows), len(exp))
    return bad, first


def image_rows(r, what):
    want(len(r.images) == 1, f"{what}: {len(r.images)} images in the content: {r.describe()}")
    w, h, rows = d30.png_rgb(r.image_bytes())
    return w, h, rows


def tile_rect(rect, width=W, height=H):
    """The tile-aligned rectangle (64 x 64 tiles) that covers `rect`, clipped to the screen."""
    x, y, w, h = rect
    x0, y0 = (x // 64) * 64, (y // 64) * 64
    x1, y1 = min(width, -(-(x + w) // 64) * 64), min(height, -(-(y + h) // 64) * 64)
    return {"x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0}


def centre(rect):
    x, y, w, h = rect
    return x + w // 2, y + h // 2


def trigger(name):
    return centre(sc.trigger_rect(name, H))


def click(x, y):
    return {"type": "click", "x": x, "y": y}


def rect_json(rect):
    x, y, w, h = rect
    return {"x": x, "y": y, "width": w, "height": h}


def overlaps(a, b):
    """Two rects, each (x, y, w, h) or a JSON rect, overlap."""
    def t(r):
        return (r["x"], r["y"], r["width"], r["height"]) if isinstance(r, dict) else r
    ax, ay, aw, ah = t(a)
    bx, by, bw, bh = t(b)
    return ax < bx + bw and bx < ax + aw and ay < by + bh and by < ay + ah


# ---------------------------------------------------------------------------------------------
# Observations and results

def obs_shape(obs, what):
    """An Observation's members (an observe result adds handle, run_id and step), and the shape of
    settle, events and active_regions."""
    want(isinstance(obs, dict) and set(obs) - {"handle", "run_id", "step"} == d30.OBS_KEYS,
         f"{what}: the observation's members are {sorted(obs or {})}")
    s = obs["settle"]
    want(s is None or (isinstance(s, dict) and set(s) == SETTLE_KEYS), f"{what}: settle {s}")
    want(isinstance(obs["events"], list) and all(isinstance(e, dict) and set(e) == EVENT_KEYS for e in obs["events"]),
         f"{what}: events {short(obs['events'])}")
    want(isinstance(obs["active_regions"], list)
         and all(set(a) == {"x", "y", "width", "height", "hz"} for a in obs["active_regions"]),
         f"{what}: active_regions {short(obs['active_regions'])}")
    return obs


def settle_of(obs, what):
    s = obs_shape(obs, what)["settle"]
    want(isinstance(s, dict), f"{what}: no settle in the observation: {short(obs)}")
    return s


def kinds(obs):
    return [e["type"] for e in obs["events"]]


def unsolicited(obs):
    return [e["rect"] for e in obs["events"] if e["type"] == "unsolicited_change"]


def opened(a, target, what):
    r = a.call("session_open", {"target": target, "open_key": f"p43-{secrets.token_hex(4)}"})
    got = must(r, what)
    return r, got


def close(a, handle):
    must(a.call("session_close", {"handle": handle}), "session_close")


def timed(a, tool, args, keep=False):
    """(result, the monotonic time it was sent, the monotonic time its answer arrived)."""
    t0 = time.monotonic()
    r = a.call(tool, args, keep=keep)
    return r, t0, time.monotonic()


def ran_nothing(log, t, what):
    time.sleep(0.3)  # what an act sent would have reached the desktop by now
    got = log.input(t)
    want(got == [], f"{what}: the desktop got input: {short(got)}")


# ---------------------------------------------------------------------------------------------
# corpus: zero false settles

CORPUS = [
    # (name, the trigger, the background animation, how long to let it run before acting)
    ("spinner", "spinner", None, 0),
    ("toast", "toast", None, 0),
    ("flash+video", "flash", "video", 1.5),
    ("flash+caret", "flash", "caret", 2.2),
]
ANIMATION_RECT = {"video": sc.VIDEO, "caret": sc.CARET}


def run_scene(a, log, fifo, hd, scene, background, warm):
    """One run: reset, start the background, click the scene's trigger with settle timeout 5 s.
    Returns (verdict, detail): clean, false, void (the scene server stalled), late or unsettled."""
    reset(log, fifo)
    # A reset redraws the scene's tiles outside any act: three within 3 s would make them active,
    # and an act's settle rightly leaves active tiles out. Runs at least 2 s apart
    # keep them inactive; the pause comes before the act, outside what the run measures.
    time.sleep(max(0.0, 1.5 - warm))
    skip = []
    if background:
        ctl(fifo, start=background)
        time.sleep(warm)
        skip.append(ANIMATION_RECT[background])
    x, y = trigger(scene)
    t_sent = time.monotonic()
    # A call_id of its own: the runs' acts are alike, and execute-once replays a repeat within 2 s.
    r, _, t_answer = timed(a, "act", {"handle": hd, "space": "screen", "actions": [click(x, y)],
                                      "settle": {"timeout_ms": 5000}, "call_id": f"run-{secrets.token_hex(6)}"})
    got = must(r, f"{scene}: the act")
    want(got["replayed"] is False, f"{scene}: the act was a replay")
    obs = got["observation"]
    s = settle_of(obs, f"{scene}: the act's observation")
    want(s["until"] == "change_then_quiet", f"{scene}: settle.until {s['until']}, want the default")
    press = log.wait(t_sent, type="scene", name=scene)
    # Waited for, not read once: when the scene server stalls past the quiet window, the act
    # rightly answers before the scene ends, and the stall makes the run void (below).
    final = log.wait(press["mono"], type="change", what=scene, final=True)["mono"]
    changes = log.after(press["mono"], type="change", what=scene)
    times = [press["mono"]] + [c["mono"] for c in changes if c["mono"] <= final]
    stall = max(b - t for t, b in itertools.pairwise(times))
    _, _, rows = image_rows(r, f"{scene}: the act")
    bad, first = diff(rows, picture(W, H, sc.final_picture(scene, W, H)), skip)
    detail = (f"settled={s['settled']} changed={s['changed']} waited_ms={s['waited_ms']}, answer "
              f"{(t_answer - final) * 1000:+.0f} ms from the last change, {bad} pixels off the final picture "
              f"{first or ''}, longest gap in the scene {stall * 1000:.0f} ms")
    if stall >= QUIET - 0.05:
        return "void", detail
    if not s["settled"]:
        return "unsettled", detail
    if bad or t_answer < final + QUIET:
        return "false", detail
    if t_answer > final + QUIET + 2.0:
        return "late", detail
    want(s["changed"] is True, f"{scene}: settled without a change: {detail}")
    if background == "video":
        regions = obs["active_regions"]
        want(any(overlaps(g, sc.VIDEO) and g["hz"] >= 5 for g in regions),
             f"{scene}: no active region over the video {sc.VIDEO}: {short(regions)}")
    return "clean", detail


def sc_corpus(a, o):
    log = SceneLog(o.log)
    _, got = opened(a, o.target, "session_open on the scene desktop")
    hd = got["handle"]
    false, report = [], []
    for name, scene, background, warm in CORPUS:
        counts = {}
        for i in range(o.runs):
            verdict, detail = run_scene(a, log, o.control, hd, scene, background, warm)
            counts[verdict] = counts.get(verdict, 0) + 1
            if verdict == "false":
                false.append(f"{name} run {i + 1}: {detail}")
            want(verdict not in ("unsettled", "late"), f"{name} run {i + 1}: {verdict}: {detail}")
        report.append(f"{name}: {counts}")
        want(counts.get("clean", 0) >= o.runs - 2,
             f"{name}: only {counts.get('clean', 0)} clean runs of {o.runs} ({counts}): the scene server stalled; "
             "look at its log")
    want(not false, "false settles:\n  " + "\n  ".join(false))
    say("zero false settles: " + "; ".join(report))
    say("the quiet wait is gone: every clean spinner run answered after its 1.5 s spinner, its panel and 300 ms")

    for i in range(3):
        # The last run's endless frames after its act's window, and the resets, are changes outside
        # any act: three within 3 s make the tiles active, and the act's settle rightly leaves them
        # out (changed=false). Waiting out the span keeps this "an animation the act starts".
        reset(log, o.control, settle=ACTIVE_CLEAR)
        x, y = trigger("endless")
        r, t0, t1 = timed(a, "act", {"handle": hd, "space": "screen", "actions": [click(x, y)],
                                     "settle": {"timeout_ms": 2000}, "call_id": f"endless-{secrets.token_hex(6)}"})
        s = settle_of(must(r, "endless")["observation"], "endless")
        want(s["settled"] is False and s["changed"] is True and 1900 <= s["waited_ms"] <= 3000 and t1 - t0 < 6,
             f"endless run {i + 1}: {s}, answered in {t1 - t0:.2f} s")
    reset(log, o.control)
    say("an animation the act starts and never stops: settled=false, changed=true at the 2 s timeout, 3 of 3")
    close(a, hd)


# ---------------------------------------------------------------------------------------------
# modes: until, min_ms, timeouts, ignore, observe's settle, the open's, active regions, validation

def sc_modes(a, o):
    log = SceneLog(o.log)
    fifo = o.control
    reset(log, fifo)
    r, got = opened(a, o.target, "session_open on the scene desktop")
    hd = got["handle"]
    obs = got["observation"]
    s = settle_of(obs, "session_open")
    want(s["until"] == "quiet" and s["settled"] is True and s["waited_ms"] >= 300,
         f"session_open's settle: {s}")
    want(obs["events"] == [] and obs["active_regions"] == [], f"session_open: events {obs['events']}, "
         f"active_regions {obs['active_regions']}")
    want(r.line and r.line.endswith(f" omitted=null settled=true waited_ms={s['waited_ms']} events=null"),
         f"session_open's line: {r.line}")
    say(f"the open settles (until quiet, {s['waited_ms']} ms), with no events and no active regions")

    # The default: change_then_quiet.
    reset(log, fifo)
    x, y = trigger("flash")
    got = must(a.call("act", {"handle": hd, "space": "screen", "actions": [click(x, y)]}), "flash, default settle")
    s = settle_of(got["observation"], "flash")
    want(s["until"] == "change_then_quiet" and s["settled"] is True and s["changed"] is True, f"flash: {s}")
    say("an act with no settle settles until change_then_quiet")

    # until: change returns on the spinner's first frames, before the panel.
    reset(log, fifo)
    x, y = trigger("spinner")
    r, t0, t1 = timed(a, "act", {"handle": hd, "space": "screen", "actions": [click(x, y)],
                                 "settle": {"until": "change", "timeout_ms": 5000}})
    s = settle_of(must(r, "until change")["observation"], "until change")
    press = log.wait(t0, type="scene", name="spinner")
    want(s["until"] == "change" and s["settled"] is True and s["changed"] is True and t1 < press["mono"] + 1.4,
         f"until change: {s}, answered {(t1 - press['mono']) * 1000:.0f} ms after the press")
    _, _, rows = image_rows(r, "until change")
    want(tuple(rows[sc.SPIN[1] + 8][(sc.SPIN[0] + 8) * 3:(sc.SPIN[0] + 8) * 3 + 3]) in [tuple(c) for c in sc.SPIN_COLOURS],
         "until change: the image doesn't show the spinner")
    px, py = sc.PANEL[0] + 8, sc.PANEL[1] + 8
    want(tuple(rows[py][px * 3:px * 3 + 3]) == sc.BG, "until change: the panel is already there")
    say(f"until change answers at the spinner's first frames ({(t1 - press['mono']) * 1000:.0f} ms), before the panel")
    time.sleep(1.8)

    # until: quiet with min_ms, on a click that changes nothing.
    reset(log, fifo)
    r, t0, t1 = timed(a, "act", {"handle": hd, "space": "screen", "actions": [click(500, 600)],
                                 "settle": {"until": "quiet", "min_ms": 800}})
    s = settle_of(must(r, "quiet, min_ms 800")["observation"], "quiet, min_ms 800")
    want(s["settled"] is True and s["changed"] is False and s["waited_ms"] >= 800 and t1 - t0 >= 0.8,
         f"quiet with min_ms 800: {s}, answered in {t1 - t0:.3f} s")
    say(f"quiet honours min_ms: waited {s['waited_ms']} ms on a still screen")

    # A timeout with nothing changing.
    r, t0, t1 = timed(a, "act", {"handle": hd, "space": "screen", "actions": [click(510, 600)],
                                 "settle": {"timeout_ms": 1000}})
    s = settle_of(must(r, "timeout 1000")["observation"], "timeout 1000")
    want(s["settled"] is False and s["changed"] is False and 1000 <= s["waited_ms"] < 1600 and t1 - t0 >= 1.0,
         f"a timeout with nothing changing: {s}")
    want(r.line and " settled=false " in r.line, f"the timeout's line: {r.line}")
    say(f"change_then_quiet with no change: settled=false, changed=false, waited {s['waited_ms']} ms")

    # ignore: the endless animation the act starts, ignored, lets the flash settle; not ignored, it doesn't.
    for ignore in (True, False):
        # As the corpus's endless runs: the first pass's endless frames after its act would make
        # the tiles active, and the second's settle would then leave them out.
        reset(log, fifo, settle=ACTIVE_CLEAR)
        ex, ey = trigger("endless")
        fx, fy = trigger("flash")
        settle: dict = {"timeout_ms": 2500}
        if ignore:
            settle["ignore"] = [rect_json(sc.ENDLESS)]
        got = must(a.call("act", {"handle": hd, "space": "screen", "actions": [click(ex, ey), click(fx, fy)],
                                  "settle": settle}), f"endless and flash, ignore={ignore}")
        s = settle_of(got["observation"], "ignore")
        want(s["settled"] is ignore and s["changed"] is True, f"endless and flash, ignore={ignore}: {s}")
    reset(log, fifo)
    say("ignore leaves out an animation the act started: settled with it ignored, not without")

    # observe with settle waits for a change made without the agent; without settle it doesn't wait.
    reset(log, fifo)
    must(a.call("observe", {"handle": hd}), "observe, to take the reset's events")
    drawn = (100, 300, 128, 64)

    def later():
        time.sleep(0.6)
        ctl(fifo, draw=[*drawn, 0, 200, 0])

    t = threading.Thread(target=later)
    t.start()
    r, t0, t1 = timed(a, "observe", {"handle": hd, "settle": {"until": "change", "timeout_ms": 5000}})
    t.join()
    obs = must(r, "observe with settle")
    s = settle_of(obs, "observe with settle")
    draw = log.wait(t0, type="change", what="draw")
    want(s["until"] == "change" and s["settled"] is True and t1 >= draw["mono"], f"observe until change: {s}")
    want(tile_rect(drawn) in unsolicited(obs), f"observe until change: events {obs['events']}, want an "
         f"unsolicited_change {tile_rect(drawn)}")
    _, _, rows = image_rows(r, "observe with settle")
    want(tuple(rows[drawn[1] + 4][(drawn[0] + 4) * 3:(drawn[0] + 4) * 3 + 3]) == (0, 200, 0), "observe: the drawing isn't in its image")
    obs = must(a.call("observe", {"handle": hd}), "observe without settle")
    want(obs_shape(obs, "observe")["settle"] is None and obs["events"] == [], f"observe without settle: {short(obs)}")
    r, t0, t1 = timed(a, "observe", {"handle": hd, "settle": {}})
    s = settle_of(must(r, "observe settle {}"), "observe settle {}")
    want(s["until"] == "quiet" and s["settled"] is True and s["waited_ms"] >= 300, f"observe with settle {{}}: {s}")
    say("observe's settle waits for a change made without the agent, reports it, and defaults to quiet")

    # Active regions: a video that plays by itself; gone 3 s after it stops.
    reset(log, fifo)
    ctl(fifo, start="video")
    time.sleep(1.5)
    obs = must(a.call("observe", {"handle": hd}), "observe with the video playing")
    regions = obs_shape(obs, "observe with the video")["active_regions"]
    exp = [{"x": 768, "y": 448, "width": 192, "height": 64}, {"x": 768, "y": 512, "width": 192, "height": 64}]
    got_rects = [{k: g[k] for k in ("x", "y", "width", "height")} for g in regions]
    want(got_rects == exp and all(g["hz"] >= 5 for g in regions), f"active_regions {regions}, want {exp} at >= 5 Hz")
    ctl(fifo, stop="video")
    time.sleep(3.5)
    obs = must(a.call("observe", {"handle": hd}), "observe after the video stopped")
    want(obs["active_regions"] == [], f"active_regions 3.5 s after the video stopped: {obs['active_regions']}")
    say(f"active_regions cover the video's tiles ({[g['hz'] for g in regions]} Hz) and clear 3 s after it stops")

    # Validation: nothing runs.
    bad = [
        ({"min_ms": 3000, "timeout_ms": 1000}, "invalid_request", "settle.min_ms is over settle.timeout_ms"),
        ({"quiet_ms": 10}, "invalid_request", None),
        ({"timeout_ms": 30000}, "invalid_request", None),
        ({"until": "soon"}, "invalid_request", None),
        ({"other": 1}, "invalid_request", None),
        ({"ignore": [{"x": 1000, "y": 0, "width": 100, "height": 10}]}, "out_of_bounds", None),
    ]
    for settle, code, message in bad:
        t = time.monotonic()
        r = a.call("act", {"handle": hd, "space": "screen", "actions": [click(520, 600)], "settle": settle})
        refused(r, code, f"settle {settle}", message)
        ran_nothing(log, t, f"settle {settle}")
    say("settle's bounds, min_ms over timeout_ms and an ignore rect off the screen are refused, and run nothing")

    # REST takes settle and returns the members.
    rest = a.rest("POST", f"/sessions/{hd}/act", {"space": "screen", "actions": [click(530, 600)],
                                                   "settle": {"until": "quiet", "timeout_ms": 1000}})
    want(rest["status"] == 200, f"REST act with settle: {short(rest)}")
    robs = rest["json"]["observation"]
    want(set(robs) == d30.OBS_KEYS and robs["settle"]["until"] == "quiet" and robs["settle"]["settled"] is True,
         f"REST act's observation: {short(robs)}")
    rest = a.rest("POST", f"/sessions/{hd}/observe", {"settle": {"until": "quiet"}})
    want(rest["status"] == 200 and rest["json"]["settle"]["until"] == "quiet", f"REST observe with settle: {short(rest)}")
    rest = a.rest("POST", f"/sessions/{hd}/observe", {"settle": None})
    want(rest["status"] == 200 and rest["json"]["settle"] is None, f"REST observe with settle null: {short(rest)}")
    say("REST's act and observe take settle, and return settle, events and active_regions")
    close(a, hd)


# ---------------------------------------------------------------------------------------------
# stale: staleness and events

def stale_ok(r, what, message=STALE_TILES):
    refused(r, "stale_observation", what, message)
    s = r.sc
    want(set(s) == {"code", "message", "retryable", "handle", "run_id", "step", "observation"} and s["retryable"] is True,
         f"{what}: members {sorted(s)}")
    obs = obs_shape(s["observation"], what)
    want(obs["settle"] is None, f"{what}: the fresh observation settled: {obs['settle']}")
    want(s["step"].split(".")[1] == str(obs["frame"]), f"{what}: step {s['step']}, frame {obs['frame']}")
    want(r.line and r.line.startswith(f"error code=stale_observation retryable=true: {message} frame={obs['frame']} ")
         and r.line.endswith(f" step={s['step']}"), f"{what}: line {r.line!r}")
    want(len(r.images) == 1 and r.content[0].get("type") == "image", f"{what}: content {short(r.content, 300)}")
    return s


def sc_stale(a, o):
    log = SceneLog(o.log)
    fifo = o.control
    reset(log, fifo)
    _, got = opened(a, o.target, "session_open on the scene desktop")
    hd = got["handle"]
    step0 = got["step"]

    # A change under the target since the open's observation: stale; the same call again runs.
    dialog = (384, 288, 256, 128)
    t = time.monotonic()
    ctl(fifo, draw=[*dialog, 230, 230, 230])
    log.wait(t, type="change", what="draw")
    time.sleep(0.4)
    args = {"handle": hd, "space": "screen", "actions": [click(450, 320)], "return": "none",
            "step": step0, "call_id": f"c-{secrets.token_hex(3)}"}
    t = time.monotonic()
    r = a.call("act", args)
    s = stale_ok(r, "a click on a changed tile")
    ran_nothing(log, t, "the stale click")
    obs = s["observation"]
    want(kinds(obs) == ["unsolicited_change"] and unsolicited(obs) == [tile_rect(dialog)],
         f"the stale click's events {obs['events']}, want an unsolicited_change {tile_rect(dialog)}")
    want("events=unsolicited_change step=" in r.line, f"the stale click's line: {r.line}")
    _, _, rows = image_rows(r, "the stale click")
    want(tuple(rows[320][450 * 3:450 * 3 + 3]) == (230, 230, 230), "the stale click's image doesn't show the change")
    say("a click on a tile that changed since the observation is stale_observation, runs nothing, and carries "
        "the new screen with its unsolicited_change")
    t = time.monotonic()
    again = must(a.call("act", args), "the same call again")
    want(again["replayed"] is False, f"the same call again was a replay: {short(again)}")
    want(log.reached(t, lambda e: e["type"] == "pointer" and e["buttons"] == 1 and (e["x"], e["y"]) == (450, 320)),
         "the same call again didn't click")
    say("the same call again (step and call_id unchanged) runs: a stale refusal isn't remembered")

    # The second act after an observation isn't checked.
    t = time.monotonic()
    ctl(fifo, draw=[64, 448, 64, 64, 0, 0, 255])
    log.wait(t, type="change", what="draw")
    time.sleep(0.4)
    t = time.monotonic()
    must(a.call("act", {"handle": hd, "space": "screen", "actions": [click(80, 470)], "return": "none"}),
         "a second act, on a changed tile")
    want(log.reached(t, lambda e: e["type"] == "pointer" and (e["x"], e["y"]) == (80, 470)), "the second act didn't click")
    say("a second act since the observation isn't checked")

    def observe_then_draw(rect, colour):
        must(a.call("observe", {"handle": hd}), "observe")
        t = time.monotonic()
        ctl(fifo, draw=[*rect, *colour])
        log.wait(t, type="change", what="draw")
        time.sleep(0.4)

    # A key-only act has no target.
    observe_then_draw((64, 448, 64, 64), (255, 0, 0))
    t = time.monotonic()
    must(a.call("act", {"handle": hd, "actions": [{"type": "key", "keys": "a"}], "return": "none"}), "a key")
    want(log.reached(t, lambda e: e["type"] == "key"), "the key didn't reach the desktop")
    say("an act of keys alone has no target and isn't stale")

    # ignore leaves a tile out.
    observe_then_draw((192, 448, 64, 64), (255, 0, 255))
    t = time.monotonic()
    must(a.call("act", {"handle": hd, "space": "screen", "actions": [click(200, 460)], "return": "none",
                        "settle": {"ignore": [{"x": 192, "y": 448, "width": 64, "height": 64}]}}), "a click on an ignored tile")
    want(log.reached(t, lambda e: e["type"] == "pointer" and (e["x"], e["y"]) == (200, 460)), "the ignored click didn't run")
    say("a click on a changed tile under settle.ignore isn't stale")

    # An active region is left out.
    ctl(fifo, start="video")
    time.sleep(1.5)
    must(a.call("observe", {"handle": hd}), "observe with the video playing")
    time.sleep(0.4)
    t = time.monotonic()
    must(a.call("act", {"handle": hd, "space": "screen", "actions": [click(800, 470)], "return": "none"}),
         "a click on the video")
    want(log.reached(t, lambda e: e["type"] == "pointer" and (e["x"], e["y"]) == (800, 470)), "the click on the video didn't run")
    ctl(fifo, stop="video")
    say("a click on an active region (the video) isn't stale")

    # A drag's later point is a target.
    observe_then_draw((448, 576, 64, 64), (0, 255, 255))
    t = time.monotonic()
    r = a.call("act", {"handle": hd, "space": "screen", "return": "none",
                       "actions": [{"type": "drag", "path": [{"x": 100, "y": 600}, {"x": 470, "y": 590}]}]})
    stale_ok(r, "a drag whose second point changed")
    ran_nothing(log, t, "the stale drag")
    say("a drag is stale when the tile under a later point changed")

    # Events are reported once. The click on the video took no screen, so its window runs to 1,000 ms
    # after its last input and the stale drag sent none: wait it out, or the draw below
    # would be the agent's own.
    time.sleep(1.1)
    t = time.monotonic()
    ctl(fifo, draw=[640, 128, 64, 64, 10, 20, 30])
    log.wait(t, type="change", what="draw")
    time.sleep(0.4)
    obs = must(a.call("observe", {"handle": hd}), "observe after a change")
    want(unsolicited(obs) == [{"x": 640, "y": 128, "width": 64, "height": 64}], f"events {obs['events']}")
    obs = must(a.call("observe", {"handle": hd}), "observe again")
    want(obs["events"] == [], f"the next observation's events: {obs['events']}")
    say("an unsolicited_change is reported in the next observation, and only there")

    # REST acts aren't checked.
    must(a.call("observe", {"handle": hd}), "observe")
    a.rest("POST", f"/sessions/{hd}/observe", {})
    t = time.monotonic()
    ctl(fifo, draw=[704, 128, 64, 64, 30, 20, 10])
    log.wait(t, type="change", what="draw")
    time.sleep(0.4)
    t = time.monotonic()
    rest = a.rest("POST", f"/sessions/{hd}/act", {"space": "screen", "actions": [click(720, 150)], "return": "none"})
    want(rest["status"] == 200, f"a REST act on a changed tile: {short(rest)}")
    want(log.reached(t, lambda e: e["type"] == "pointer" and (e["x"], e["y"]) == (720, 150)), "the REST act didn't run")
    say("REST acts aren't stale-checked")

    # A new screen size makes every act stale, with display_changed.
    must(a.call("observe", {"handle": hd}), "observe")
    must(a.call("act", {"handle": hd, "actions": [{"type": "key", "keys": "b"}], "return": "none"}), "a key, to disarm")
    t = time.monotonic()
    ctl(fifo, resize=[800, 600])
    log.wait(t, type="change", what="resize")
    time.sleep(0.8)
    t = time.monotonic()
    r = a.call("act", {"handle": hd, "actions": [{"type": "key", "keys": "c"}], "return": "none"})
    s = stale_ok(r, "an act after a resize", STALE_SIZE)
    ran_nothing(log, t, "the act after a resize")
    obs = s["observation"]
    want(obs["screen"] == {"width": 800, "height": 600} and obs["events"][:1] == [
        {"type": "display_changed", "rect": None, "screen": {"width": 800, "height": 600},
         "image": {"width": 800, "height": 600}}], f"after the resize: screen {obs['screen']}, events {obs['events']}")
    want(r.line and "events=display_changed" in r.line, f"the resize's line: {r.line}")
    t = time.monotonic()
    must(a.call("act", {"handle": hd, "actions": [{"type": "key", "keys": "c"}], "return": "none", "step": s["step"]}),
         "the act again")
    want(log.reached(t, lambda e: e["type"] == "key"), "the act after the resize, again, didn't run")
    say("a new screen size makes the next act stale, even one of keys, with display_changed; then it runs")
    ctl(fifo, resize=[W, H])
    close(a, hd)


# ---------------------------------------------------------------------------------------------
# rdp: on FreeRDP's shadow server, against the X screen

def xwd(display):
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XDG_SESSION_TYPE", "XAUTHORITY")}
    env["DISPLAY"] = display
    raw = subprocess.run(["xwd", "-root", "-silent"], env=env, capture_output=True, timeout=30, check=True).stdout
    out = subprocess.run([sys.executable, "-I", str(XWD_RGB)], input=raw, capture_output=True, timeout=30, check=True)
    return out.stdout.decode().split()


def stable_xwd(display, what):
    """The X screen once two reads 500 ms apart agree, within 15 s."""
    end = time.monotonic() + 15
    last = xwd(display)
    while time.monotonic() < end:
        time.sleep(0.5)
        now = xwd(display)
        if now == last:
            return now
        last = now
    raise Fail(f"{what}: the X screen didn't stay still for 500 ms within 15 s")


def png_xwd(r, what):
    w, h, rows = image_rows(r, what)
    return [str(w), str(h), d30.rgb_sha256(rows)]


# How much later than the adapter records a frame its Done can reach the settle: salsa frame's
# compose, on a loaded machine (at most 124 ms in 447 frames at a load of 19 to 34).
COMPOSE_LAG = 0.150


def rec_frames(state, what):
    """The frames of the one recording in the state's spool (`salsa-dev rec frames`), once it is
    complete: [(ms, [width, height, sha256])…]."""
    spool = pathlib.Path(state) / "spool"
    recs = sorted(spool.glob("s-*.rec"))
    want(len(recs) == 1, f"{what}: {len(recs)} recordings in the spool, want 1")
    rid = recs[0].name.removesuffix(".rec")
    end = time.monotonic() + 15
    while True:
        out = subprocess.run([d30.m21.dev_bin(), "rec", "frames", "--state-dir", str(state), "--recording", rid],
                             capture_output=True, text=True, timeout=60)
        if out.returncode == 0 or time.monotonic() >= end:
            break
        time.sleep(0.2)
    want(out.returncode == 0, f"{what}: salsa-dev rec frames exited {out.returncode}: {out.stderr[-400:]}")
    return [(f["ms"], [str(f["width"]), str(f["height"]), f["sha256"]]) for f in json.loads(out.stdout)["frames"]]


def host_paused_after(frames, image):
    """How long the frames salsa recorded paused after the first one that showed `image` (its
    change), in ms, when that was long enough for a settle on their Dones to see QUIET with no
    change: at least QUIET less COMPOSE_LAG before the next frame that showed anything else.
    None when no frame showed `image`, or none paused so."""
    for i, (ms, pic) in enumerate(frames):
        if pic != image or (i and frames[i - 1][1] == image):
            continue
        after = next((m for m, p in frames[i + 1:] if p != image), None)
        if after is not None and after - ms >= (QUIET - COMPOSE_LAG) * 1000:
            return after - ms
    return None


def sc_rdp(a, o):
    _, got = opened(a, o.target, "session_open on the shadow server")
    hd = got["handle"]
    text = "for i in $(seq 1 20); do echo burst-$i; sleep 0.05; done; echo BURST-END\n"
    r = a.call("act", {"handle": hd, "space": "screen", "settle": {"timeout_ms": 8000},
                       "actions": [click(200, 100), {"type": "type", "text": text}]})
    s = settle_of(must(r, "the burst")["observation"], "the burst")
    want(s["settled"] is True and s["changed"] is True, f"the burst: {s}")
    still = stable_xwd(o.display, "after the burst")
    # The settle waits for QUIET with no change in the frames salsa receives. On a loaded machine
    # the desktop itself (Xvfb, the xterm, the shadow server) can send nothing for that long while
    # the shell still prints, and the settle rightly answers on that pause: the session's
    # recording, read once it is closed, then shows the pause after the image's frame.
    burst = png_xwd(r, "the burst")
    early = burst != still
    if not early:
        say("an act that runs a 1 s burst of output settles on the X screen as it ends")

    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XDG_SESSION_TYPE", "XAUTHORITY")}
    env["DISPLAY"] = o.display
    before = xwd(o.display)
    p = subprocess.Popen(["xmessage", "-geometry", "+300+300", "appeared on its own"], env=env)
    try:
        end = time.monotonic() + 15
        while xwd(o.display) == before and time.monotonic() < end:
            time.sleep(0.2)
        screen = stable_xwd(o.display, "the dialog")
        want(screen != before, "the dialog didn't appear on the X screen")
        r = a.call("act", {"handle": hd, "space": "screen", "actions": [click(320, 310)], "return": "none"})
        stale_ok(r, "a click on the dialog")
        want(png_xwd(r, "the stale click") == screen, "the stale click's image isn't the X screen with the dialog")
        want(p.poll() is None, "the dialog went away: the click reached it")
        say("a dialog that appeared on its own makes the next click on it stale; the image shows it")
    finally:
        p.terminate()
        p.wait(10)
    close(a, hd)
    if early:
        frames = rec_frames(o.state, "the burst's recording")
        paused = host_paused_after(frames, burst)
        want(paused is not None,
             f"the burst's settled image isn't the X screen once still: {still}, and the session's frames "
             f"didn't pause after it: settle {s}, image {burst}, frames {[(m, p[2][:12]) for m, p in frames]}")
        say(f"an act that runs a 1 s burst of output settles on the frames salsa received: the desktop sent "
            f"none for {paused} ms after its image, while the X screen went on to its end")


# ---------------------------------------------------------------------------------------------
# bench: the settle's overhead, and the first act after an observation

def bench(a, o):
    log = SceneLog(o.log)
    reset(log, o.control)
    _, got = opened(a, o.target, "the bench's session_open")
    hd = got["handle"]
    overhead, first = [], []
    fx, fy = trigger("flash")
    for _ in range(o.count):
        reset(log, o.control)
        # A reset redraws the flash's label outside any act: three of them within 3 s would make
        # its tiles active, and an act's settle leaves active tiles out. Spaced 2 s
        # apart, the label stays inactive; the pause comes before the act, outside its sample.
        time.sleep(1.5)
        r, t0, t1 = timed(a, "act", {"handle": hd, "space": "screen", "actions": [click(fx, fy)],
                                     "call_id": f"flash-{secrets.token_hex(6)}"}, keep=True)
        want(must(r, "a bench flash")["replayed"] is False, "a bench flash was a replay")
        s = settle_of(must(r, "a bench flash")["observation"], "a bench flash")
        want(s["settled"] is True, f"a bench flash didn't settle: {s}")
        press = log.wait(t0, type="scene", name="flash")
        final = [c for c in log.after(press["mono"], type="change", what="flash") if c.get("final")]
        want(final, "a bench flash: no final change logged")
        overhead.append((t1 - (final[0]["mono"] + QUIET)) * 1000)
    run = secrets.token_hex(4)
    for i in range(o.count):
        time.sleep(0.2)
        must(a.call("observe", {"handle": hd}, keep=True), "a bench observe")
        r = a.call("act", {"handle": hd, "space": "screen", "return": "none", "call_id": f"f-{run}-{i}",
                           "actions": [click(400 + (i % 40) * 10, 600)]}, keep=True)
        got = must(r, "a bench first act")
        want(got["replayed"] is False, "a bench first act was a replay")
        first.append(r.ms)
    close(a, hd)
    return {"overhead_ms": d30.m21.oauth.summary(overhead), "first_act_ms": d30.m21.oauth.summary(first)}


# ---------------------------------------------------------------------------------------------

SCENARIOS = {"corpus": sc_corpus, "modes": sc_modes, "stale": sc_stale, "rdp": sc_rdp}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", default=os.environ.get("SALSA_STATE"))
    sub = p.add_subparsers(dest="cmd", required=True)
    q = sub.add_parser("scenario")
    q.add_argument("name", choices=sorted(SCENARIOS))
    q.add_argument("--target", required=True)
    q.add_argument("--log")
    q.add_argument("--control")
    q.add_argument("--runs", type=int, default=10)
    q.add_argument("--display")
    q = sub.add_parser("bench")
    q.add_argument("--target", required=True)
    q.add_argument("--log", required=True)
    q.add_argument("--control", required=True)
    q.add_argument("--count", type=int, default=30)
    o = p.parse_args()
    if not o.state:
        sys.exit("agent43.py: no --state, and no $SALSA_STATE")
    a = d30.Agent(o.state)
    try:
        if o.cmd == "scenario":
            SCENARIOS[o.name](a, o)
        else:
            print(json.dumps(bench(a, o)))
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
