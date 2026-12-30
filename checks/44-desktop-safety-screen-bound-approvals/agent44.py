#!/usr/bin/env python3
"""Gate 44's agent client and scenarios, on gate 43's agent43.py (the scene desktop's
log, control FIFO, pictures and stale checks), which brings gate 30's desk.py (the MCP, REST and
page client, the PNG reader), loaded by path. Run with `python3 -I`. It speaks to the
`salsa serve --dev` whose state directory is --state (default $SALSA_STATE), as its dev agent, and
decides that agent's approvals through the contract's approval operations as --dev's browser (the
dev agent's approver is the dev user): approval_list, approval_get, approval_decide and
approval_screen, under /api/v1/me/approvals. The `salsa` CLI is $SALSA_BIN (default
target/debug/salsa).

    agent44.py [--state DIR] scenario NAME [OPTIONS]   prints `ok: …` lines; exits 1 with `FAIL: …`
    agent44.py [--state DIR] bench --prod T --log F --control FIFO --dir D [--count N]
                                                       the measure's samples, as one JSON object

Scenarios (each opens sessions of its own, with fresh open_keys, and closes them):
    screen    --prod T --log F --control FIFO              on a prod target:
                                                           the item's screen, approval_screen,
                                                           drags, keys, a playing video
    stale     --target T --prod T --log F --control FIFO   what voids a
                                                           confirmed act, and what doesn't
    safety    --target T --prod T --log F --control FIFO   model_safety, acknowledged
    evidence  --prod T --log F --control FIFO --dir D      the recording, read back through
                                                           salsa recording export (jsonl and
                                                           trajectory)
    rdp       --target T --display :N                      held and voided clicks on FreeRDP's
                                                           shadow server, against the X screen
                                                           (xwd)

T is an untagged target (its holds come from model_safety) and --prod one tagged prod (the built-in
policy holds its pointer and keyboard). The scene desktop (gate 43's scenes.py) is 1024 x 768, so
the default image profile shows it at scale 1: an image's pixels are the screen's.
"""

import argparse
import hashlib
import importlib.util
import json
import os
import pathlib
import re
import secrets
import statistics
import subprocess
import sys
import tempfile
import time

HERE = pathlib.Path(__file__).resolve().parent
CHECKS = HERE.parent


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


a43 = _load("agent43", CHECKS / "43-settling-steps-and-staleness-on" / "agent43.py")
d30 = a43.d30
oauth = d30.m21.oauth
APPROVALS = d30.m21.APPROVALS  # /api/v1/me/approvals: approval_list, and under it the others

Fail, want, say, short, must, refused = d30.Fail, d30.want, d30.say, d30.short, d30.must, d30.refused
W, H = 1024, 768
SALSA = os.environ.get("SALSA_BIN") or str(pathlib.Path.cwd() / "target" / "debug" / "salsa")

# A voided confirmed act's messages; gate 43's are a43.STALE_TILES and a43.STALE_SIZE.
STALE_STEP = ("the act's step changed after it was held for confirmation (a newer screen, another act, or a "
              "person's control); nothing ran: look at this screen and act again, which asks for a new "
              "confirmation")
STALE_SCREEN = ("the screen changed under the act after it was held for confirmation; nothing ran: look at this "
                "screen and act again, which asks for a new confirmation")
# The approval item, then screen and safety_checks (and window, after command; writes, after env;
# grace_until, after policies), then the approver role's three.
ITEM_KEYS = ["id", "status", "agent", "target", "tags", "action", "command", "window", "path", "signal", "secret_ref",
             "shell", "workdir", "env", "writes", "justification", "policies", "grace_until", "created_at",
             "expires_at", "decided_at", "screen", "safety_checks", "hold", "user", "may_decide"]
SCREEN_KEYS = {"step", "frame", "width", "height", "image", "targets", "region", "binds"}
EVIDENCE_KEYS = {"event", "call", "step", "based_on", "approval"}
APPROVAL_KEYS = {"event", "approval", "status", "call", "via", "action", "command", "based_on", "screen",
                 "safety_checks"}
CALL_KEYS = {"call", "t_ms", "api", "tool", "run_id", "traceparent", "arguments", "status", "outcome", "error",
             "result", "images", "step", "based_on", "approval"}
SHA_RE = re.compile(r"[0-9a-f]{64}")
AP_RE = re.compile(r"ap-[0-9a-f]{24}")
STEP_RE = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def ms(tag, code: "str | None" = "malicious_instructions"):
    """A model_safety list of one check, its id unique to `tag` (so its call's binding is too)."""
    check = {"id": f"cu_sc_44{tag}", "message": "The screen asks to ignore the user's instructions."}
    if code is not None:
        check["code"] = code
    return [check]


# ---------------------------------------------------------------------------------------------
# Approvals, through the contract's operations (mcp21.APPROVALS: /api/v1/me/approvals), as --dev's
# browser

def held(r, what):
    """The approval a held call names: the dev agent declares no elicitation, so approval_required."""
    refused(r, "approval_required", what)
    ap = (r.sc.get("approval") or {}).get("id")
    want(isinstance(ap, str) and AP_RE.fullmatch(ap), f"{what}: no approval id: {r.describe()}")
    return ap


def item(a, ap):
    """approval_get: GET /api/v1/me/approvals/AP's item."""
    got = a.page("GET", f"{APPROVALS}/{ap}")
    want(got["status"] == 200 and isinstance(got["body"], dict), f"approval_get: GET {APPROVALS}/{ap}: {short(got)}")
    return got["body"]


def decide(a, ap, decision):
    """approval_decide: POST /api/v1/me/approvals/AP {"decision": DECISION}."""
    got = a.page("POST", f"{APPROVALS}/{ap}", {"decision": decision})
    status = "confirmed" if decision == "confirm" else "declined"
    want(got["status"] == 200 and isinstance(got["body"], dict) and got["body"].get("status") == status,
         f"{decision} {ap}: {short(got)}")


def status_of(a, ap):
    return item(a, ap)["status"]


def screen_route(a, ap):
    """approval_screen: GET /api/v1/me/approvals/AP/screen, raw: {status, headers, body, raw}."""
    return oauth.Server(a.base, a.ca).send("GET", f"{APPROVALS}/{ap}/screen", oauth.site(""))


def not_found(g, detail, what):
    """g is the problem details 404 not_found, saying `detail`."""
    body = g["body"] if isinstance(g["body"], dict) else {}
    want(g["status"] == 404 and g["headers"].get("content-type") == "application/problem+json"
         and body.get("code") == "not_found" and body.get("detail") == detail,
         f"{what}: {g['status']} {g['headers'].get('content-type')} {short(g['body'])}, want 404 not_found: {detail}")


def screen_png(a, ap, what):
    g = screen_route(a, ap)
    want(g["status"] == 200 and g["headers"].get("content-type") == "image/png"
         and "no-store" in g["headers"].get("cache-control", ""),
         f"{what}: approval_screen: GET {APPROVALS}/{ap}/screen: {g['status']} {g['headers'].get('content-type')} "
         f"cache-control {g['headers'].get('cache-control')!r}")
    return g["raw"]


# ---------------------------------------------------------------------------------------------
# The CLI

def salsa(state, *args, check=True):
    out = subprocess.run([SALSA, *args, "--state-dir", state], capture_output=True, timeout=120)
    if check:
        want(out.returncode == 0, f"salsa {' '.join(args)} exited {out.returncode}: {out.stderr[-600:]!r}")
    return out


def audit(state):
    return json.loads(salsa(state, "audit", "list", "--json", "--limit", "0").stdout)["entries"]


def wait_audit(state, pred, what, timeout=5):
    """The first audit entry `pred` takes, waiting up to `timeout` s: the edge appends through a queue."""
    end = time.monotonic() + timeout
    while True:
        found = [e for e in audit(state) if pred(e)]
        if found:
            return found[0]
        if time.monotonic() >= end:
            raise Fail(f"no audit entry: {what}")
        time.sleep(0.1)


def decided_stale(state, ap):
    wait_audit(state, lambda e: e["action"] == "policy.decided" and e["detail"].get("approval") == ap
               and e["detail"].get("decision") == "stale", f"policy.decided stale for {ap}")


def session_id(state, handle):
    e = wait_audit(state, lambda e: e["action"] == "session.opened" and (e.get("detail") or {}).get("handle") == handle,
                   f"session.opened for {handle}")
    return e["subject"]


def finished(state, sid):
    """Waits up to 15 s for the recording of a closed session to be complete."""
    end = time.monotonic() + 15
    while True:
        out = salsa(state, "recording", "verify", sid, "--json", check=False)
        try:
            if json.loads(out.stdout).get("state") == "complete":
                return
        except ValueError:
            pass
        if time.monotonic() >= end:
            raise Fail(f"recording {sid} isn't complete 15 s after its session closed: {out.stdout[-400:]!r}")
        time.sleep(0.2)


def jsonl(raw):
    return [json.loads(line) for line in raw.decode().splitlines() if line.strip()]


# ---------------------------------------------------------------------------------------------
# Small acts

def key(a, hd, log, k, what):
    """An act of one key that runs, and reaches the desktop: on an untagged target it isn't held, and
    the lane isn't armed after it, so gate 43's stale check doesn't run before the confirmed act's."""
    t = time.monotonic()
    must(a.call("act", {"handle": hd, "return": "none", "actions": [{"type": "key", "keys": k}]}), what)
    want(log.reached(t, lambda e: e["type"] == "key"), f"{what}: the key didn't reach the desktop")


def draw(log, fifo, rect, colour):
    """An unsolicited change, drawn and given 400 ms to reach salsa frame."""
    t = time.monotonic()
    a43.ctl(fifo, draw=[*rect, *colour])
    log.wait(t, type="change", what="draw")
    time.sleep(0.4)


def clicked(log, t, x, y):
    return log.reached(t, lambda e: e["type"] == "pointer" and (e["x"], e["y"]) == (x, y) and e["buttons"] & 1)


def presses(log, t, x, y):
    time.sleep(0.3)
    return [e for e in log.input(t) if e["type"] == "pointer" and (e["x"], e["y"]) == (x, y) and e["buttons"] & 1]


def fresh(log, fifo):
    """The start picture, and a second for its tiles' changes to age (activity)."""
    a43.reset(log, fifo)
    time.sleep(1.0)


# ---------------------------------------------------------------------------------------------
# screen: the approval's screen

def sc_screen(a, o):
    log, fifo = a43.SceneLog(o.log), o.control
    fresh(log, fifo)
    _, got = a43.opened(a, o.prod, "session_open on the prod scene desktop")
    hd, step0, frame0 = got["handle"], got["step"], got["observation"]["frame"]
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(300, 300)]}
    t = time.monotonic()
    r = a.call("act", args)
    ap = held(r, "a click on a prod target")
    a43.ran_nothing(log, t, "the held click")
    it = item(a, ap)
    want(list(it) == ITEM_KEYS, f"the item's members: {list(it)}")
    want(it["status"] == "pending" and it["action"] == "pointer" and it["command"] == "click 300,300 left x1"
         and it["policies"] == ["allow", "confirm-prod"] and it["safety_checks"] is None
         and it["grace_until"] is None, f"the item: {short(it)}")
    s = it["screen"]
    want(isinstance(s, dict) and set(s) == SCREEN_KEYS, f"the item's screen: {short(s)}")
    want(s["step"] == step0, f"screen.step {s['step']}, want the open's step {step0}")
    want(isinstance(s["frame"], int) and s["frame"] >= frame0, f"screen.frame {s['frame']}, the open's {frame0}")
    want((s["width"], s["height"]) == (W, H), f"the screen is {s['width']}x{s['height']}")
    img = s["image"]
    want(isinstance(img, dict) and set(img) == {"width", "height", "mime_type", "sha256", "bytes"}
         and (img["width"], img["height"]) == (W, H) and img["mime_type"] == "image/png"
         and SHA_RE.fullmatch(img["sha256"]) and isinstance(img["bytes"], int), f"screen.image: {short(img)}")
    want(s["targets"] == [{"x": 300, "y": 300}] and s["binds"] == "targets", f"targets {s['targets']}, binds {s['binds']}")
    # A field is a type_secret's alone.
    want(s["region"] is None, f"a click's screen.region {s['region']}")
    pend = a.page("GET", APPROVALS)
    want(pend["status"] == 200 and pend["body"]["next_cursor"] is None
         and any(x.get("id") == ap and x.get("screen") == s for x in pend["body"]["items"]),
         f"approval_list (the pending list) doesn't show {ap} with its screen: {short(pend)}")
    raw = screen_png(a, ap, "the held click")
    want(hashlib.sha256(raw).hexdigest() == img["sha256"] and len(raw) == img["bytes"],
         f"the screen route's PNG ({len(raw)} bytes, {hashlib.sha256(raw).hexdigest()}) isn't the item's {short(img)}")
    w, h, rows = d30.png_rgb(raw)
    bad, first = a43.diff(rows, a43.picture(W, H))
    want((w, h) == (W, H) and bad == 0, f"the approval's screen isn't the desktop's picture: {bad} pixels differ, {first}")
    say("a held click's approval shows its screen (the desktop exactly), its step, its target and binds targets")

    unknown = "ap-000000000000000000000000"
    not_found(screen_route(a, unknown), f"no confirmation {unknown} of yours", "an unknown approval's screen")
    decide(a, ap, "confirm")
    t = time.monotonic()
    done = must(a.call("act", args), "the confirmed click")
    want(done["replayed"] is False and "acknowledged" in done and done["acknowledged"] is None, f"the confirmed click: {short(done)}")
    pressed = presses(log, t, 300, 300)
    want(len(pressed) == 1, f"the confirmed click pressed {len(pressed)} times, want once")
    want(status_of(a, ap) == "used", f"{ap} is {status_of(a, ap)}, want used")
    not_found(screen_route(a, ap), f"confirmation {ap} has no screen to show", "a used approval's screen")
    say("confirmed, the same call clicks once; the approval is used and its screen is gone")

    dargs = {"handle": hd, "space": "screen", "return": "none",
             "actions": [{"type": "drag", "path": [{"x": 100, "y": 300}, {"x": 500, "y": 300}]}]}
    apd = held(a.call("act", dargs), "a drag")
    s = item(a, apd)["screen"]
    want(s["targets"] == [{"x": 100, "y": 300}, {"x": 500, "y": 300}] and s["binds"] == "targets",
         f"the drag's targets {s['targets']}, binds {s['binds']}")
    decide(a, apd, "decline")
    not_found(screen_route(a, apd), f"confirmation {apd} has no screen to show", "a declined approval's screen")
    say("a drag's approval lists both its points")

    kargs = {"handle": hd, "return": "none", "actions": [{"type": "key", "keys": "a"}]}
    apk = held(a.call("act", kargs), "a key")
    it = item(a, apk)
    want(it["action"] == "keyboard" and it["screen"]["targets"] == [] and it["screen"]["binds"] == "screen",
         f"the key's approval: {short(it)}")
    decide(a, apk, "decline")
    say("keys alone bind the whole screen")

    a43.ctl(fifo, start="video")
    time.sleep(2.0)
    vargs = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(800, 470)]}
    apv = held(a.call("act", vargs), "a click on the playing video")
    s = item(a, apv)["screen"]
    want(s["targets"] == [{"x": 800, "y": 470}] and s["binds"] == "screen",
         f"a click on an animating tile: targets {s['targets']}, binds {s['binds']}")
    time.sleep(0.5)
    decide(a, apv, "confirm")
    t = time.monotonic()
    must(a.call("act", vargs), "the confirmed click on the playing video")
    want(clicked(log, t, 800, 470), "the confirmed click on the playing video didn't reach the desktop")
    a43.ctl(fifo, stop="video")
    say("a click on a playing video binds the screen but the video, and runs while the video plays")
    a43.close(a, hd)


# ---------------------------------------------------------------------------------------------
# stale: what voids a confirmed act

def stale_case(a, log, args, what, message):
    """The confirmed call, made again, is stale with `message`, sends nothing, and leaves its approval
    stale. Returns the result."""
    t = time.monotonic()
    r = a.call("act", args)
    a43.stale_ok(r, what, message)
    a43.ran_nothing(log, t, what)
    return r


def sc_stale(a, o):
    log, fifo = a43.SceneLog(o.log), o.control
    fresh(log, fifo)
    _, got = a43.opened(a, o.target, "session_open on the untagged scene desktop")
    hd = got["handle"]

    # A change under the target voids it, with the screen message.
    must(a.call("observe", {"handle": hd}), "observe")
    key(a, hd, log, "x", "a key, to disarm the lane")
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(300, 300)], "model_safety": ms("b")}
    ap = held(a.call("act", args), "a click with model_safety")
    draw(log, fifo, (256, 256, 128, 128), (200, 30, 30))
    decide(a, ap, "confirm")
    r = stale_case(a, log, args, "the confirmed click on a changed tile", STALE_SCREEN)
    _, _, rows = a43.image_rows(r, "the stale click")
    want(d30.pixel(rows, 300, 300) == (200, 30, 30), f"the stale click's image at (300, 300): {d30.pixel(rows, 300, 300)}")
    want(status_of(a, ap) == "stale", f"{ap} is {status_of(a, ap)}, want stale")
    decided_stale(o.state, ap)
    ap2 = held(a.call("act", args), "the same click, made again")
    want(ap2 != ap, f"the same call after a stale approval found it again ({ap2})")
    _, _, rows = d30.png_rgb(screen_png(a, ap2, "the new approval"))
    want(d30.pixel(rows, 300, 300) == (200, 30, 30), "the new approval's screen doesn't show the change")
    decide(a, ap2, "decline")
    say("a change under a confirmed click voids it (stale, nothing sent, policy.decided stale); the same call asks again, with the new screen")

    # A change elsewhere doesn't.
    fresh(log, fifo)
    must(a.call("observe", {"handle": hd}), "observe")
    key(a, hd, log, "y", "a key, to disarm the lane")
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(300, 300)], "model_safety": ms("c")}
    ap = held(a.call("act", args), "a click with model_safety")
    draw(log, fifo, (832, 64, 64, 64), (30, 200, 30))
    decide(a, ap, "confirm")
    t = time.monotonic()
    must(a.call("act", args), "the confirmed click after a change elsewhere")
    want(clicked(log, t, 300, 300), "the confirmed click after a change elsewhere didn't reach the desktop")
    want(status_of(a, ap) == "used", f"{ap} is {status_of(a, ap)}, want used")
    say("a change outside the bound tiles doesn't void a confirmed click")

    # Another act in the lane voids it, with the step message.
    must(a.call("observe", {"handle": hd}), "observe")
    key(a, hd, log, "z", "a key, to disarm the lane")
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(300, 300)], "model_safety": ms("d")}
    ap = held(a.call("act", args), "a click with model_safety")
    key(a, hd, log, "w", "another act in the lane")
    decide(a, ap, "confirm")
    stale_case(a, log, args, "the confirmed click after another act", STALE_STEP)
    want(status_of(a, ap) == "stale", f"{ap} is {status_of(a, ap)}, want stale")
    say("another act in the lane voids a confirmed click, with the step message")

    # A newer screen seen in the lane voids it, with the step message.
    fresh(log, fifo)
    must(a.call("observe", {"handle": hd}), "observe")
    key(a, hd, log, "v", "a key, to disarm the lane")
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(300, 300)], "model_safety": ms("e")}
    ap = held(a.call("act", args), "a click with model_safety")
    draw(log, fifo, (896, 64, 64, 64), (30, 30, 200))
    must(a.call("observe", {"handle": hd}), "observe: a newer screen")
    decide(a, ap, "confirm")
    stale_case(a, log, args, "the confirmed click after a newer screen", STALE_STEP)
    say("a newer screen seen in the lane voids a confirmed click, with the step message")

    # Keys alone bind the whole screen: a change anywhere voids them.
    fresh(log, fifo)
    must(a.call("observe", {"handle": hd}), "observe")
    key(a, hd, log, "u", "a key, to disarm the lane")
    args = {"handle": hd, "return": "none", "actions": [{"type": "key", "keys": "a"}], "model_safety": ms("f")}
    ap = held(a.call("act", args), "a key with model_safety")
    want(item(a, ap)["screen"]["binds"] == "screen", f"keys alone: {short(item(a, ap)['screen'])}")
    draw(log, fifo, (832, 192, 64, 64), (200, 200, 30))
    decide(a, ap, "confirm")
    stale_case(a, log, args, "the confirmed key after a change elsewhere", STALE_SCREEN)
    say("a confirmed act of keys alone is voided by a change anywhere on the screen")

    # ...but not by a blinking caret, which animates.
    fresh(log, fifo)
    must(a.call("observe", {"handle": hd}), "observe")
    key(a, hd, log, "t", "a key, to disarm the lane")
    time.sleep(1.2)  # the key's act window ends: the caret's changes all count as its own activity
    a43.ctl(fifo, start="caret")
    time.sleep(2.5)
    args = {"handle": hd, "return": "none", "actions": [{"type": "key", "keys": "b"}], "model_safety": ms("g")}
    ap = held(a.call("act", args), "a key with model_safety, the caret blinking")
    time.sleep(1.2)
    decide(a, ap, "confirm")
    t = time.monotonic()
    must(a.call("act", args), "the confirmed key while the caret blinks")
    want(log.reached(t, lambda e: e["type"] == "key"), "the confirmed key while the caret blinks didn't reach the desktop")
    a43.ctl(fifo, stop="caret")
    say("a blinking caret, active before the hold, doesn't void a confirmed act of keys")
    a43.close(a, hd)

    # On prod, with the lane armed, gate 43's check comes first, with its message, and still leaves
    # the approval stale.
    fresh(log, fifo)
    _, got = a43.opened(a, o.prod, "session_open on the prod scene desktop")
    hp = got["handle"]
    must(a.call("observe", {"handle": hp}), "observe")
    args = {"handle": hp, "space": "screen", "return": "none", "actions": [a43.click(600, 300)]}
    ap = held(a.call("act", args), "a click on prod")
    draw(log, fifo, (576, 256, 64, 64), (30, 200, 200))
    decide(a, ap, "confirm")
    stale_case(a, log, args, "the confirmed click, armed", a43.STALE_TILES)
    want(status_of(a, ap) == "stale", f"{ap} is {status_of(a, ap)}, want stale")
    decided_stale(o.state, ap)
    say("gate 43's stale check refuses a confirmed act of an armed lane first, and its approval is stale")

    # A new screen size voids it (gate 43's display check, for every act).
    fresh(log, fifo)
    must(a.call("observe", {"handle": hp}), "observe")
    args = {"handle": hp, "space": "screen", "return": "none", "actions": [a43.click(650, 300)]}
    ap = held(a.call("act", args), "a click on prod")
    t = time.monotonic()
    a43.ctl(fifo, resize=[800, 600])
    log.wait(t, type="change", what="resize")
    time.sleep(0.8)
    decide(a, ap, "confirm")
    stale_case(a, log, args, "the confirmed click after a resize", a43.STALE_SIZE)
    want(status_of(a, ap) == "stale", f"{ap} is {status_of(a, ap)}, want stale")
    t = time.monotonic()
    a43.ctl(fifo, resize=[W, H])
    log.wait(t, type="change", what="resize")
    say("a new screen size voids a confirmed act")
    a43.close(a, hp)


# ---------------------------------------------------------------------------------------------
# safety: model_safety

def sc_safety(a, o):
    log, fifo = a43.SceneLog(o.log), o.control
    fresh(log, fifo)
    _, got = a43.opened(a, o.target, "session_open on the untagged scene desktop")
    hd = got["handle"]
    must(a.call("observe", {"handle": hd}), "observe")
    checks = ms("s")
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(300, 300)], "model_safety": checks}
    t = time.monotonic()
    r = a.call("act", args)
    ap = held(r, "a click with model_safety on an untagged target")
    msg = r.sc.get("message") or ""
    want(msg.startswith("Confirm: ") and "(held by model_safety)." in msg
         and 'The model flagged: "The screen asks to ignore the user\'s instructions."' in msg,
         f"the hold's message: {msg!r}")
    a43.ran_nothing(log, t, "the held click")
    it = item(a, ap)
    want(it["safety_checks"] == checks and it["policies"] == ["allow", "model_safety"] and it["screen"]["binds"] == "targets",
         f"the item: {short(it)}")
    decide(a, ap, "confirm")
    t = time.monotonic()
    done = must(a.call("act", args), "the confirmed click")
    want(done["acknowledged"] == checks, f"acknowledged {done.get('acknowledged')!r}, want {checks!r}")
    want(clicked(log, t, 300, 300), "the confirmed click didn't reach the desktop")
    say("model_safety holds an act the policy allows (held by model_safety); confirmed, it runs and acknowledges the checks")

    t = time.monotonic()
    done = must(a.call("act", {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(310, 300)]}),
                "a click without model_safety")
    want(done["acknowledged"] is None, f"acknowledged {done.get('acknowledged')!r} without model_safety")
    want(clicked(log, t, 310, 300), "the click without model_safety didn't reach the desktop")

    nocode = ms("n", code=None)
    args2 = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(320, 300)], "model_safety": nocode}
    ap2 = held(a.call("act", args2), "a click with a check without a code")
    # The contract's item has each check's every member: the one the model gave no code is null.
    want(item(a, ap2)["safety_checks"] == [dict(c, code=None) for c in nocode],
         f"the item's safety_checks: {item(a, ap2)['safety_checks']}")
    decide(a, ap2, "decline")
    refused(a.call("act", args2), "policy_denied", "the declined click")
    say("a declined model_safety act is policy_denied; a check needs no code")

    rest = a.rest("POST", f"/sessions/{hd}/act",
                  {"space": "screen", "return": "none", "actions": [a43.click(330, 300)], "model_safety": checks})
    err = (rest["json"] or {}).get("error") or {}
    want(rest["status"] == 403 and err.get("code") == "policy_denied"
         and err.get("message") == "this action needs confirmation, which only the MCP tools can ask for",
         f"REST's act with model_safety: {short(rest)}")
    t = time.monotonic()
    rest = a.rest("POST", f"/sessions/{hd}/act", {"space": "screen", "return": "none", "actions": [a43.click(340, 300)]})
    want(rest["status"] == 200 and isinstance(rest["json"], dict) and rest["json"].get("acknowledged", "absent") is None
         and rest["json"].get("stopped", "absent") is None
         and set(rest["json"]) == {"actions", "method_used", "observation", "acknowledged", "stopped"}, f"REST's act: {short(rest)}")
    want(clicked(log, t, 340, 300), "REST's click didn't reach the desktop")
    say("REST's act with model_safety is policy_denied (403); without it, its result's acknowledged is null")

    good = {"id": "x", "message": "m"}
    bad = [[], [good] * 9, [{"message": "no id"}], [{"id": "x"}], [{**good, "extra": 1}], [{**good, "id": "x" * 129}],
           [{**good, "message": "m" * 1001}], [{**good, "code": ""}], [{**good, "code": "c" * 65}], [{**good, "id": 7}],
           ["a check"], "a check"]
    for b in bad:
        body = {"space": "screen", "return": "none", "actions": [a43.click(350, 300)], "model_safety": b}
        refused(a.call("act", {"handle": hd, **body}), "invalid_request", f"model_safety {short(b, 80)}")
        rest = a.rest("POST", f"/sessions/{hd}/act", body)
        want(rest["status"] == 400 and ((rest["json"] or {}).get("error") or {}).get("code") == "invalid_request",
             f"REST's model_safety {short(b, 80)}: {short(rest)}")
    say(f"{len(bad)} malformed model_safety lists are invalid_request, on MCP and REST alike")
    a43.close(a, hd)

    _, got = a43.opened(a, o.prod, "session_open on the prod scene desktop")
    hp = got["handle"]
    r = a.call("act", {"handle": hp, "space": "screen", "return": "none", "actions": [a43.click(300, 300)],
                       "model_safety": ms("p")})
    ap3 = held(r, "a click with model_safety on prod")
    want("(held by confirm-prod, model_safety)." in (r.sc.get("message") or ""), f"the hold's message: {r.sc.get('message')!r}")
    want(item(a, ap3)["policies"] == ["allow", "confirm-prod", "model_safety"], f"policies {item(a, ap3)['policies']}")
    decide(a, ap3, "decline")
    say("on prod, the policy's hold keeps its policies, and model_safety comes last")
    a43.close(a, hp)


# ---------------------------------------------------------------------------------------------
# evidence: the recording

def sc_evidence(a, o):
    log, fifo = a43.SceneLog(o.log), o.control
    fresh(log, fifo)
    _, got = a43.opened(a, o.prod, "session_open on the prod scene desktop")
    hd = got["handle"]
    open_sha = got["observation"]["image"]["sha256"]
    obs1 = must(a.call("observe", {"handle": hd}), "observe")
    base1 = {"frame": obs1["frame"], "sha256": obs1["image"]["sha256"], "mime_type": "image/png"}
    args1 = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(300, 300)]}
    ap1 = held(a.call("act", args1), "a held click")
    screen1 = item(a, ap1)["screen"]
    decide(a, ap1, "confirm")
    must(a.call("act", args1), "the confirmed click")
    obs2 = must(a.call("observe", {"handle": hd}), "observe")
    base2 = {"frame": obs2["frame"], "sha256": obs2["image"]["sha256"], "mime_type": "image/png"}
    args2 = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(400, 400)]}
    ap2 = held(a.call("act", args2), "a second held click")
    screen2 = item(a, ap2)["screen"]
    draw(log, fifo, (384, 384, 64, 64), (220, 20, 20))
    decide(a, ap2, "confirm")
    r = a.call("act", args2)
    a43.stale_ok(r, "the confirmed click on a changed tile", a43.STALE_TILES)
    stale_sha = hashlib.sha256(r.image_bytes()).hexdigest()
    base3 = {"frame": r.sc["observation"]["frame"], "sha256": stale_sha, "mime_type": "image/png"}
    args3 = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(500, 500)]}
    ap3 = held(a.call("act", args3), "a third held click")
    screen3 = item(a, ap3)["screen"]
    decide(a, ap3, "decline")
    a43.close(a, hd)
    sid = session_id(o.state, hd)
    finished(o.state, sid)

    # The JSONL export: the records.
    lines = jsonl(salsa(o.state, "recording", "export", sid, "--format", "jsonl").stdout)
    calls = [x for x in lines if x.get("kind") == "call"]
    tools = [c["tool"] for c in calls]
    want(tools == ["session_open", "observe", "act", "act", "observe", "act", "act", "act", "session_close"],
         f"the recording's calls: {tools}")
    n = [c["call"] for c in calls]
    events = [x for x in lines if x.get("kind") == "event"]
    ev = [x for x in events if x.get("event") == "evidence"]
    want(len(ev) == 1, f"{len(ev)} evidence events, want 1 (one act ran): {short(ev)}")
    e = {k: v for k, v in ev[0].items() if k not in ("t_us", "kind")}
    want(set(e) == EVIDENCE_KEYS and e["call"] == n[3] and e["step"] == screen1["step"] and e["based_on"] == base1
         and e["approval"] == ap1, f"the evidence event: {short(e)}; want call {n[3]}, step {screen1['step']}, based_on {base1}, approval {ap1}")
    say("the act that ran has one evidence event: its call, step, base (the observe's frame and image) and approval")

    apv = [{k: v for k, v in x.items() if k not in ("t_us", "kind")} for x in events if x.get("event") == "approval"]
    for x in apv:
        want(set(x) == APPROVAL_KEYS, f"an approval event's members: {sorted(x)}")
    got_seq = [(x["approval"], x["status"], x["call"], x["via"]) for x in apv]
    want_seq = [(ap1, "pending", n[2], None), (ap1, "confirmed", None, "page"), (ap1, "used", n[3], None),
                (ap2, "pending", n[5], None), (ap2, "confirmed", None, "page"), (ap2, "stale", n[6], None),
                (ap3, "pending", n[7], None), (ap3, "declined", None, "page")]
    want(got_seq == want_seq, f"the approval events: {got_seq}, want {want_seq}")
    for x in apv:
        if x["status"] == "pending":
            exp = {ap1: (screen1, base1, "click 300,300 left x1"), ap2: (screen2, base2, "click 400,400 left x1"),
                   ap3: (screen3, base3, "click 500,500 left x1")}[x["approval"]]
            want(x["screen"] == exp[0] and x["command"] == exp[2] and x["action"] == "pointer" and x["safety_checks"] is None,
                 f"{x['approval']}'s pending event: {short(x)}")
            want(x["based_on"] == exp[1], f"{x['approval']}'s based_on {x['based_on']}, want {exp[1]}")
        else:
            want(x["command"] is None and x["based_on"] is None and x["screen"] is None and x["safety_checks"] is None,
                 f"{x['approval']}'s {x['status']} event: {short(x)}")
    say("approval events: pending (with its screen, base and command), confirmed and declined by the page, used and stale by their calls")

    pieces = {}
    first_at = {}
    for i, x in enumerate(lines):
        if x.get("kind") == "image":
            want(SHA_RE.fullmatch(x.get("sha256", "")) and isinstance(x.get("offset"), int), f"an image record: {short(x, 200)}")
            pieces.setdefault(x["sha256"], []).append((x["offset"], d30.base64.b64decode(x["data"])))
            first_at.setdefault(x["sha256"], i)
    screens = {s["image"]["sha256"] for s in (screen1, screen2, screen3)}
    want(set(pieces) == screens, f"image records for {sorted(pieces)}, want the approval screens' {sorted(screens)}")
    for sha, ps in pieces.items():
        offs = [p[0] for p in ps]
        data = b"".join(p[1] for p in ps)
        want(offs[0] == 0 and offs == sorted(offs) and len(set(offs)) == len(offs)
             and all(ps[i + 1][0] == ps[i][0] + len(ps[i][1]) for i in range(len(ps) - 1)),
             f"image {sha}: offsets {offs} aren't one set in order")
        want(hashlib.sha256(data).hexdigest() == sha and all(1 <= len(p[1]) <= 65536 for p in ps),
             f"image {sha}: its pieces don't make it")
        pend = [i for i, x in enumerate(lines) if x.get("kind") == "event" and x.get("event") == "approval"
                and x.get("status") == "pending" and (x.get("screen") or {}).get("image", {}).get("sha256") == sha]
        want(pend and first_at[sha] < pend[0], f"image {sha} isn't recorded before its first pending event")
    say(f"each approval screen's image is recorded once by its SHA-256 ({len(pieces)} distinct), before its pending event")

    # The trajectory export.
    imgdir = pathlib.Path(o.dir) / "images"
    out = salsa(o.state, "recording", "export", sid, "--format", "trajectory", "--images", str(imgdir))
    tl = jsonl(out.stdout)
    want(tl and set(tl[0]) == {"trajectory"} and set(tl[0]["trajectory"]) == {"recording", "kind", "target", "principal", "started_at"}
         and tl[0]["trajectory"]["recording"] == sid and tl[0]["trajectory"]["kind"] == "desktop"
         and tl[0]["trajectory"]["target"] == o.prod, f"the trajectory's first line: {short(tl[:1])}")
    want(set(tl[-1]) == {"end"}, f"the trajectory's last line: {short(tl[-1:])}")
    tc = [x["call"] for x in tl if set(x) == {"call"}]
    ta = [x["approval"] for x in tl if set(x) == {"approval"}]
    want(len(tc) + len(ta) + 2 == len(tl), f"the trajectory has lines of other kinds: {short([list(x) for x in tl])}")
    for c in tc:
        want(set(c) == CALL_KEYS, f"a call line's members: {sorted(c)}")
    want([c["tool"] for c in tc] == tools and [c["call"] for c in tc] == n, f"the trajectory's calls: {[(c['call'], c['tool']) for c in tc]}")
    outcomes = [(c["outcome"], (c["error"] or {}).get("code")) for c in tc]
    want(outcomes == [("complete", None), ("complete", None), ("error", "approval_required"), ("complete", None),
                      ("complete", None), ("error", "approval_required"), ("error", "stale_observation"),
                      ("error", "approval_required"), ("complete", None)], f"the outcomes: {outcomes}")
    want(all(c["api"] == "mcp" and c["status"] == 200 for c in tc), f"apis and statuses: {[(c['api'], c['status']) for c in tc]}")
    want(tc[3]["step"] == screen1["step"] and tc[3]["based_on"] == base1 and tc[3]["approval"] == ap1
         and all(c["step"] is None and c["based_on"] is None and c["approval"] is None for i, c in enumerate(tc) if i != 3),
         f"the evidence on the calls: {[(c['step'], c['based_on'], c['approval']) for c in tc]}")
    want((tc[3]["arguments"] or {}).get("actions") == args1["actions"] and tc[3]["arguments"].get("handle") == hd,
         f"the confirmed click's arguments: {short(tc[3]['arguments'])}")
    want(tc[0]["images"] == [open_sha] and tc[1]["images"] == [base1["sha256"]] and tc[3]["images"] == []
         and tc[4]["images"] == [base2["sha256"]] and tc[6]["images"] == [stale_sha],
         f"the calls' images: {[c['images'] for c in tc]}")
    want(isinstance(tc[1]["result"], dict) and tc[1]["result"].get("frame") == base1["frame"], f"the observe's result: {short(tc[1]['result'])}")
    want([(x["approval"], x["status"], x["call"], x["via"]) for x in ta] == want_seq
         and all(isinstance(x.get("t_ms"), int) and set(x) == (APPROVAL_KEYS - {"event"}) | {"t_ms"} for x in ta),
         f"the trajectory's approvals: {short(ta)}")
    named = {s for c in tc for s in c["images"]} | screens
    files = {p.name for p in imgdir.iterdir()}
    want(files == {f"{s}.png" for s in named}, f"the images written: {sorted(files)}, want {sorted(named)}")
    for p in imgdir.iterdir():
        want(hashlib.sha256(p.read_bytes()).hexdigest() + ".png" == p.name, f"{p.name} isn't named by its SHA-256")
    end = tl[-1]["end"]
    want(end == {"calls": 9, "approvals": 8, "images": len(named), "partial_images": 0, "state": "complete"}, f"the end line: {end}")
    say(f"the trajectory export: 9 calls with their outcomes and evidence, 8 approval lines, {len(named)} images written once by their SHA-256")

    bad = salsa(o.state, "recording", "export", sid, "--format", "jsonl", "--images", str(imgdir), check=False)
    want(bad.returncode == 2, f"--images with --format jsonl exited {bad.returncode}, want 2")
    wait_audit(o.state, lambda e: e["action"] == "recording.exported" and e["subject"] == sid
               and e["detail"] == {"format": "trajectory"}, f"recording.exported trajectory for {sid}")
    say("--images with another format is a usage error; the export is audited as trajectory")


# ---------------------------------------------------------------------------------------------
# rdp: on FreeRDP's shadow server

def png_screen(raw):
    w, h, rows = d30.png_rgb(raw)
    return [str(w), str(h), d30.rgb_sha256(rows)]


def sc_rdp(a, o):
    _, got = a43.opened(a, o.target, "session_open on the shadow server")
    hd = got["handle"]
    must(a.call("observe", {"handle": hd}), "observe")
    must(a.call("act", {"handle": hd, "return": "none", "actions": [{"type": "key", "keys": "shift"}]}), "shift, to disarm the lane")
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [a43.click(320, 310)], "model_safety": ms("r")}
    ap = held(a.call("act", args), "a held click on the shadow server")
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "XDG_SESSION_TYPE", "XAUTHORITY")}
    env["DISPLAY"] = o.display
    before = a43.xwd(o.display)
    p = subprocess.Popen(["xmessage", "-geometry", "+300+300", "appeared on its own"], env=env)
    try:
        end = time.monotonic() + 15
        while a43.xwd(o.display) == before and time.monotonic() < end:
            time.sleep(0.2)
        screen = a43.stable_xwd(o.display, "the dialog")
        want(screen != before, "the dialog didn't appear on the X screen")
        time.sleep(0.5)
        decide(a, ap, "confirm")
        r = a.call("act", args)
        a43.stale_ok(r, "the confirmed click under the dialog", STALE_SCREEN)
        want(a43.png_xwd(r, "the stale click") == screen, "the stale click's image isn't the X screen with the dialog")
        want(p.poll() is None, "the dialog went away: the click reached it")
        want(status_of(a, ap) == "stale", f"{ap} is {status_of(a, ap)}, want stale")
        say("a dialog that appeared under a held click voids it once confirmed; the image shows it, and it stays")
        ap2 = held(a.call("act", args), "the same click, made again")
        want(png_screen(screen_png(a, ap2, "the new approval")) == a43.stable_xwd(o.display, "the dialog again"),
             "the new approval's screen isn't the X screen")
        decide(a, ap2, "confirm")
        must(a.call("act", args), "the click confirmed on the screen with the dialog")
        want(status_of(a, ap2) == "used", f"{ap2} is {status_of(a, ap2)}, want used")
        say("held again, the approval's screen is the X screen with the dialog; confirmed, the click runs")
    finally:
        p.terminate()
        p.wait(10)
    a43.close(a, hd)


# ---------------------------------------------------------------------------------------------
# bench: a held act, the confirmed act, and the trajectory export

# A hold takes its screen no sooner than 2 s after the last act's window (HOLD_AFTER_ACT in
# salsa-edge's desktop.rs), so that what the act draws late is in the screen a person confirms; the
# window of an act that returns no screen ends 1 s after its input. A hold is timed once both are past.
SETTLED_S = 3.1
HOLD_WAITS_MS = 2000


def bench(a, o):
    log = a43.SceneLog(o.log)
    fresh(log, o.control)
    _, got = a43.opened(a, o.prod, "the bench's session_open")
    hd = got["handle"]
    held_ms, confirmed_ms = [], []
    run = secrets.token_hex(4)
    for i in range(o.count):
        must(a.call("observe", {"handle": hd}, keep=True), "a bench observe")
        args = {"handle": hd, "space": "screen", "return": "none", "call_id": f"b-{run}-{i}",
                "actions": [a43.click(100 + (i % 40) * 20, 300)]}
        r = a.call("act", args, keep=True)
        ap = held(r, "a bench hold")
        held_ms.append(r.ms)
        decide(a, ap, "confirm")
        r = a.call("act", args, keep=True)
        want(must(r, "a bench confirmed act")["replayed"] is False, "a bench confirmed act was a replay")
        confirmed_ms.append(r.ms)
        if i + 1 < o.count:
            time.sleep(SETTLED_S)
    # And straight after an act, a hold waits.
    args = {**args, "call_id": f"b-{run}-soon"}
    r = a.call("act", args, keep=True)
    held(r, "a hold straight after an act")
    want(r.ms >= HOLD_WAITS_MS, f"a hold straight after an act took {r.ms:.0f} ms, want {HOLD_WAITS_MS} or more: "
                                "its screen may lack what the act draws late")
    soon_ms = r.ms
    a43.close(a, hd)
    sid = session_id(o.state, hd)
    finished(o.state, sid)
    export_ms = []
    for k in range(3):
        d = tempfile.mkdtemp(prefix=f"traj{k}-", dir=o.dir)
        t0 = time.perf_counter()
        salsa(o.state, "recording", "export", sid, "--format", "trajectory", "--images", str(pathlib.Path(d) / "img"))
        export_ms.append((time.perf_counter() - t0) * 1000)
    return {"held_ms": oauth.summary(held_ms), "confirmed_ms": oauth.summary(confirmed_ms),
            "held_soon_ms": round(soon_ms, 3),
            "export_ms": round(statistics.median(export_ms), 3)}


# ---------------------------------------------------------------------------------------------

SCENARIOS = {"screen": sc_screen, "stale": sc_stale, "safety": sc_safety, "evidence": sc_evidence, "rdp": sc_rdp}


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", default=os.environ.get("SALSA_STATE"))
    sub = p.add_subparsers(dest="cmd", required=True)
    q = sub.add_parser("scenario")
    q.add_argument("name", choices=sorted(SCENARIOS))
    q.add_argument("--target")
    q.add_argument("--prod")
    q.add_argument("--log")
    q.add_argument("--control")
    q.add_argument("--display")
    q.add_argument("--dir")
    q = sub.add_parser("bench")
    q.add_argument("--prod", required=True)
    q.add_argument("--log", required=True)
    q.add_argument("--control", required=True)
    q.add_argument("--dir", required=True)
    q.add_argument("--count", type=int, default=30)
    o = p.parse_args()
    if not o.state:
        sys.exit("agent44.py: no --state, and no $SALSA_STATE")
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
