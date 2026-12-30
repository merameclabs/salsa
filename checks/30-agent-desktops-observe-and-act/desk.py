#!/usr/bin/env python3
"""Gate 30's agent client and scenarios, on gate 21's mcp21.py (which brings gate 19's
oauth.py), loaded by path. Run with `python3 -I`. It speaks to the `salsa serve --dev` whose state
directory is --state (default $SALSA_STATE), as its dev agent (dev-agent.json, signed with DPoP
through `salsa-dev agent headers`, $SALSA_DEV_BIN), trusting its tls/cert.pem.

    desk.py [--state DIR] COMMAND ...

    call TOOL ARGS [--save PREFIX] [--run-id R]   one tools/call; prints {status, ms, result_type,
                       is_error, sc, line, images: [{mime, bytes, sha256, file}], error}. --save
                       writes each image to PREFIX-N.png. --run-id adds run_id to ARGS.
    rest METHOD PATH [BODY]                       one /api/v1 request; prints {status, json}
    png FILE                                      {width, height, rgb_sha256} of a PNG's RGB rows
    scenario NAME [OPTIONS]                       runs one of the scenarios below; prints `ok: …`
                       lines, and exits 1 with `FAIL: …` at the first problem
    bench KIND [OPTIONS]                          one measure's samples, as JSON

Scenarios (each opens sessions of its own, with fresh open_keys, and closes them):
    open      --fake T --events F --size WxH --ssh S    opens and refusals on the fake desktop
    observe   --fake T --events F --size WxH            regions, if_changed_since,
                                                        max_bytes (a JPEG, then none),
                                                        draw_cursor, the cursor
    act       --fake T --events F --size WxH            pointer and keys on the fake's input log
    once      --fake T --events F --size WxH            execute-once, lanes, replays
    typing    --target T --kind vnc|rdp --dir D         typing end to end into an xterm
    hold      --fake T --events F --size WxH            held acts on a target tagged prod
Benches (KIND): open --target T --count N; observe --target T --count N; act --target T --count N.

The fake desktop's picture comes from fake_desktop.py's `colour`, loaded by path.
"""

import argparse
import base64
import hashlib
import importlib.util
import json
import os
import pathlib
import re
import secrets
import struct
import sys
import threading
import time
import zlib

HERE = pathlib.Path(__file__).resolve().parent


def _load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"can't load {path}"
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


m21 = _load("mcp21", HERE.parent / "21-per-action-policy-and-confirm" / "mcp21.py")
fake = _load("fake_desktop", HERE / "fake_desktop.py")

BOX = (1366, 768)
# settle, events and active_regions are gate 43's.
OBS_KEYS = {"frame", "screen", "image", "omitted", "region", "cursor", "age_ms", "silent_ms", "settle", "events", "active_regions"}
SSH_OPEN_KEYS = {"handle", "target", "open_key", "idle_ttl_ms", "created", "run_id", "step"}
STEP_RE = re.compile(r"0\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


class Fail(Exception):
    pass


def want(cond, message):
    if not cond:
        raise Fail(message)


def say(message):
    print(f"ok: {message}", flush=True)


def short(v, n=500):
    s = v if isinstance(v, str) else json.dumps(v, ensure_ascii=False)
    return s if len(s) <= n else s[:n] + "…"


# ---------------------------------------------------------------------------------------------
# The coordinate spaces' integer maps

def fit(w, h, bw, bh):
    if w <= bw and h <= bh:
        return w, h
    if bw * h <= bh * w:
        return bw, max(1, (2 * h * bw + w) // (2 * w))
    return max(1, (2 * w * bh + h) // (2 * h)), bh


def to_screen(v, image_side, screen_side):
    return min(screen_side - 1, (2 * v + 1) * screen_side // (2 * image_side))


def to_image(v, image_side, screen_side):
    return min(image_side - 1, (2 * v + 1) * image_side // (2 * screen_side))


def from_norm(n, screen_side):
    return min(screen_side - 1, (2 * n + 1) * screen_side // 2000)


# ---------------------------------------------------------------------------------------------
# PNG

def png_rgb(data):
    """(width, height, [row bytes, RGB]) of an 8-bit RGB or RGBA PNG, not interlaced."""
    want(data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG")
    pos, idat, w, h, ctype = 8, bytearray(), None, 0, 2
    while pos < len(data):
        (n,) = struct.unpack(">I", data[pos:pos + 4])
        kind, body = data[pos + 4:pos + 8], data[pos + 8:pos + 8 + n]
        pos += 12 + n
        if kind == b"IHDR":
            w, h, depth, ctype, _, _, inter = struct.unpack(">IIBBBBB", body)
            want(depth == 8 and ctype in (2, 6) and inter == 0, f"PNG depth {depth}, colour type {ctype}, interlace {inter}")
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    want(w is not None, "a PNG without IHDR")
    bpp = 3 if ctype == 2 else 4
    raw = zlib.decompress(bytes(idat))
    stride = w * bpp
    want(len(raw) == h * (stride + 1), f"a PNG's data is {len(raw)} bytes, want {h * (stride + 1)}")
    rows, prev = [], bytearray(stride)
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        if f == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 255
        elif f == 2:
            line = bytearray((a + b) & 255 for a, b in zip(line, prev))
        elif f == 3:
            for i in range(stride):
                left = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((left + prev[i]) >> 1)) & 255
        elif f == 4:
            for i in range(stride):
                a = line[i - bpp] if i >= bpp else 0
                b = prev[i]
                c = prev[i - bpp] if i >= bpp else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
                line[i] = (line[i] + pr) & 255
        else:
            want(f == 0, f"PNG row {y} has filter {f}")
        rows.append(line)
        prev = line
    if bpp == 4:
        rows = [bytearray(b for i, b in enumerate(r) if i % 4 != 3) for r in rows]
    return w, h, rows


def pixel(rows, x, y):
    return tuple(rows[y][x * 3:x * 3 + 3])


def rgb_sha256(rows):
    h = hashlib.sha256()
    for r in rows:
        h.update(r)
    return h.hexdigest()


# ---------------------------------------------------------------------------------------------
# The agent

class Agent:
    def __init__(self, state):
        state = pathlib.Path(state)
        self.agent_file = str(state / "dev-agent.json")
        info = json.loads(pathlib.Path(self.agent_file).read_text())
        self.base = info["url"].rstrip("/")
        self.ca = str(state / "tls" / "cert.pem")
        self.srv = m21.oauth.Server(self.base, self.ca)
        ns = argparse.Namespace(agent_file=self.agent_file, token=None, scheme="Bearer", header=None,
                                elicit="none", client="salsa-gate-30")
        self.ns = ns

    def call(self, tool, args, keep=False):
        r = m21.Caller(m21.oauth.Server(self.base, self.ca) if not keep else self.srv, self.ns).call(tool, args, keep=keep)
        return Result(r)

    def page(self, method, path, body=None):
        """A request as --dev's browser (same-origin, no cookie: the dev user), for the contract's
        session operations, such as the approvals' (approval_get and approval_decide, at
        mcp21.APPROVALS)."""
        return m21.page(m21.oauth.Server(self.base, self.ca), method, path, "", body)

    def rest(self, method, path, body=None):
        url = self.base + "/api/v1" + path
        out = m21.subprocess.run([m21.dev_bin(), "agent", "headers", "--agent-file", self.agent_file,
                                  "--method", method.upper(), "--url", url], capture_output=True, text=True, timeout=60)
        want(out.returncode == 0, f"salsa-dev agent headers: {out.stderr[-400:]}")
        h = {}
        for line in out.stdout.splitlines():
            k, sep, v = line.partition(": ")
            if sep:
                h[k] = v.strip()
        if body is not None:
            h["Content-Type"] = "application/json"
        r = m21.oauth.Server(self.base, self.ca).send(method.upper(), "/api/v1" + path, h, body)
        return {"status": r["status"], "json": r["body"]}


class Result:
    """A tools/call's answer: its JSON-RPC message, the content's images and line."""

    def __init__(self, r):
        self.r = r
        self.sc = r["sc"]
        res = (r["body"] or {}).get("result") or {} if isinstance(r["body"], dict) else {}
        content = res.get("content") or []
        self.images = [c for c in content if isinstance(c, dict) and c.get("type") == "image"]
        texts = [c.get("text", "") for c in content if isinstance(c, dict) and c.get("type") == "text"]
        self.line = texts[-1] if texts else None
        self.content = content
        self.ms = r["ms"]

    @property
    def ok(self):
        return self.r["status"] == 200 and self.r["result_type"] == "complete" and self.r["is_error"] is False

    @property
    def code(self):
        if self.r["is_error"] and isinstance(self.sc, dict):
            return self.sc.get("code")
        return None

    def image_bytes(self, i=0):
        return base64.b64decode(self.images[i]["data"])

    def summary(self, save=None):
        imgs = []
        for i, img in enumerate(self.images):
            data = base64.b64decode(img.get("data", ""))
            f = None
            if save:
                f = f"{save}-{i + 1}.png"
                pathlib.Path(f).write_bytes(data)
            imgs.append({"mime": img.get("mimeType"), "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(), "file": f})
        return {"status": self.r["status"], "ms": self.ms, "result_type": self.r["result_type"],
                "is_error": self.r["is_error"], "sc": self.sc, "line": self.line, "images": imgs, "error": self.r["error"]}

    def describe(self):
        return short(self.summary(), 900)


def must(r, what):
    want(r.ok, f"{what}: {r.describe()}")
    return r.sc


def refused(r, code, what, message=None):
    want(r.r["status"] == 200 and r.r["is_error"] is True and r.code == code,
         f"{what}: want the tool error {code}, got {r.describe()}")
    if message is not None:
        got = r.sc.get("message")
        want(got == message, f"{what}: message {got!r}, want {message!r}")


# ---------------------------------------------------------------------------------------------
# Checks of observations

def check_observation(obs, screen, what, image=None, region=None):
    want(isinstance(obs, dict) and set(obs) == OBS_KEYS, f"{what}: the observation's members are {sorted(obs or {})}")
    want(obs["screen"] == {"width": screen[0], "height": screen[1]}, f"{what}: screen {obs['screen']}, want {screen}")
    want(isinstance(obs["frame"], int) and obs["frame"] >= 1, f"{what}: frame {obs['frame']}")
    want(isinstance(obs["age_ms"], int) and 0 <= obs["age_ms"] < 600000, f"{what}: age_ms {obs['age_ms']}")
    if image is not None:
        img = obs["image"]
        want(isinstance(img, dict) and set(img) == {"width", "height", "mime_type", "bytes", "sha256"},
             f"{what}: image {img}")
        want((img["width"], img["height"]) == image and img["mime_type"] == "image/png",
             f"{what}: image {img}, want {image[0]}x{image[1]} image/png")
        want(obs["omitted"] is None, f"{what}: omitted {obs['omitted']}")
    want(obs["region"] == region, f"{what}: region {obs['region']}, want {region}")


def jpeg_size(data):
    """(width, height) of a baseline JPEG, from its SOF0; None when it isn't one."""
    if data[:3] != b"\xff\xd8\xff":
        return None
    i = 2
    while i + 9 <= len(data) and data[i] == 0xFF:
        marker, length = data[i + 1], struct.unpack(">H", data[i + 2:i + 4])[0]
        if marker == 0xC0:
            h, w = struct.unpack(">HH", data[i + 5:i + 9])
            return (w, h)
        i += 2 + length
    return None


def check_image_item(r, obs, what):
    """The content's image is the observation's: its PNG, sha256 and size."""
    want(len(r.images) == 1 and r.images[0].get("mimeType") == "image/png", f"{what}: content {short(r.content, 300)}")
    want(r.content[0].get("type") == "image", f"{what}: the image isn't the first content item")
    data = r.image_bytes()
    want(hashlib.sha256(data).hexdigest() == obs["image"]["sha256"] and len(data) == obs["image"]["bytes"],
         f"{what}: the image's bytes aren't the observation's sha256 and bytes")
    want("data" not in obs["image"], f"{what}: structuredContent carries the image's data")
    w, h, rows = png_rgb(data)
    want((w, h) == (obs["image"]["width"], obs["image"]["height"]), f"{what}: the PNG is {w}x{h}")
    return rows


def tail(obs):
    """The line's observation part, with gate 43's settled, how long it waited, and events."""
    if obs is None:
        return "frame=null image=null screen=null region=null cursor=null omitted=null settled=null events=null"
    img = obs["image"]
    reg = obs["region"]
    cur = obs["cursor"]
    settle = obs["settle"]
    events = ",".join(e["type"] for e in obs["events"])
    return " ".join([
        f"frame={obs['frame']}",
        f"image={img['width']}x{img['height']}" if img else "image=null",
        f"screen={obs['screen']['width']}x{obs['screen']['height']}",
        f"region={reg['x']},{reg['y']},{reg['width']}x{reg['height']}" if reg else "region=null",
        f"cursor={cur['x']},{cur['y']}" if cur else "cursor=null",
        f"omitted={obs['omitted'] if obs['omitted'] else 'null'}",
        "settled=null" if settle is None else f"settled={str(settle['settled']).lower()} waited_ms={settle['waited_ms']}",
        f"events={events or 'null'}",
    ])


def tiles_match(rows, screen, image, what, avoid=()):
    """Every whole tile's centre, mapped into the image, has the fake's colour (area
    scaling keeps a uniform area's colour). `avoid`: screen points near marks."""
    W, H = screen
    w, h = image
    checked = 0
    for ty in range(0, (H - fake.NOISE_ROWS) // fake.TILE):
        for tx in range(0, W // fake.TILE):
            xs, ys = tx * fake.TILE + 16, ty * fake.TILE + 16
            if any(abs(xs - ax) < 40 and abs(ys - ay) < 40 for ax, ay in avoid):
                continue
            x, y = to_image(xs, w, W), to_image(ys, h, H)
            got = pixel(rows, x, y)
            exp = fake.colour(xs, ys, H)
            want(got == exp, f"{what}: image ({x}, {y}), tile ({tx}, {ty}): {got}, want {exp}")
            checked += 1
    return checked


def exact_crop(rows, rect, height, what):
    """A region at scale 1 is the picture's pixels exactly."""
    x0, y0, w, h = rect["x"], rect["y"], rect["width"], rect["height"]
    for y in range(h):
        exp = bytearray()
        for x in range(w):
            exp += bytes(fake.colour(x0 + x, y0 + y, height))
        want(rows[y] == exp, f"{what}: row {y} of the region differs from the picture")


# ---------------------------------------------------------------------------------------------
# The fake desktop's input log

class Events:
    def __init__(self, path):
        self.path = path
        self.pos = 0

    def skip(self):
        self.pos = os.path.getsize(self.path) if os.path.exists(self.path) else 0

    def new(self, settle=0.3):
        """The events logged since the last call, after `settle` s with none new."""
        last, seen = time.monotonic(), None
        while True:
            size = os.path.getsize(self.path)
            if size != seen:
                seen, last = size, time.monotonic()
            elif time.monotonic() - last >= settle:
                break
            time.sleep(0.05)
        with open(self.path, encoding="utf-8") as f:
            f.seek(self.pos)
            text = f.read()
            self.pos = f.tell()
        return [json.loads(line) for line in text.splitlines() if line.strip()]

    def input(self, settle=0.3):
        """New pointer and key events, as tuples, consecutive repeats of a pointer event dropped."""
        out = []
        for e in self.new(settle):
            if e["type"] == "pointer":
                t = ("p", e["x"], e["y"], e["buttons"])
            elif e["type"] == "key":
                t = ("k", e["keysym"], e["down"])
            else:
                continue
            if not (out and out[-1] == t and t[0] == "p"):
                out.append(t)
        return out


def P(x, y, b=0):
    return ("p", x, y, b)


def K(keysym, down=True):
    return ("k", keysym, down)


def press(*keysyms):
    out = [K(k) for k in keysyms]
    out += [K(k, False) for k in reversed(keysyms)]
    return out


def typed(*keysyms):
    out = []
    for k in keysyms:
        out += [K(k), K(k, False)]
    return out


def key_seq_ok(got, exp, what):
    want(got == exp, f"{what}: the fake desktop got {got}, want {exp}")


# ---------------------------------------------------------------------------------------------
# Scenarios

def parse_size(s):
    w, h = s.split("x")
    return int(w), int(h)


def opened(a, target, key, what, extra=None, run_id=None):
    args = {"target": target, "open_key": key}
    if extra:
        args.update(extra)
    if run_id:
        args["run_id"] = run_id
    r = a.call("session_open", args)
    sc = must(r, what)
    return r, sc


def sc_open(a, o):
    screen = parse_size(o.size)
    image = fit(*screen, *BOX)
    ev = Events(o.events)
    ev.skip()

    r, sc = opened(a, o.fake, f"open-{secrets.token_hex(3)}", "session_open on the fake desktop")
    want(set(sc) == SSH_OPEN_KEYS | {"observation"}, f"session_open: members {sorted(sc)}")
    want(sc["created"] is True and sc["target"] == o.fake and re.fullmatch(r"sh-[0-9a-f]{24}", sc["handle"]),
         f"session_open: {short(sc)}")
    obs = sc["observation"]
    check_observation(obs, screen, "session_open's observation", image=image)
    want(obs["cursor"] is None, f"session_open: cursor {obs['cursor']} before any move")
    want(sc["step"] == f"0.{obs['frame']}.0", f"session_open: step {sc['step']}, want 0.{obs['frame']}.0")
    line = f"handle={sc['handle']} target={o.fake} created=true run_id=null step={sc['step']} {tail(obs)}"
    want(r.line == line, f"session_open's line: {r.line!r}, want {line!r}")
    rows = check_image_item(r, obs, "session_open")
    n = tiles_match(rows, screen, image, "session_open's image")
    say(f"session_open on {o.fake}: {image[0]}x{image[1]} PNG of a {screen[0]}x{screen[1]} screen, {n} tiles exact, line and step")
    h = sc["handle"]

    again, sc2 = opened(a, o.fake, sc["open_key"], "session_open again")
    want(sc2["created"] is False and sc2["handle"] == h, f"session_open again: {short(sc2)}")
    check_observation(sc2["observation"], screen, "the reuse's observation", image=image)
    check_image_item(again, sc2["observation"], "the reuse")
    want(sc2["observation"]["frame"] >= obs["frame"], "the reuse's frame went back")
    say("session_open with the same open_key reuses the session and returns a new observation")

    r3, sc3 = opened(a, o.fake, f"open-{secrets.token_hex(3)}", "session_open with image 800x600",
                     extra={"image": {"width": 800, "height": 600}})
    check_observation(sc3["observation"], screen, "image 800x600", image=fit(*screen, 800, 600))
    check_image_item(r3, sc3["observation"], "image 800x600")
    must(a.call("session_close", {"handle": sc3["handle"]}), "closing the 800x600 session")
    say(f"an image profile of 800x600 gives {fit(*screen, 800, 600)[0]}x{fit(*screen, 800, 600)[1]}")

    refused(a.call("session_open", {"target": o.ssh, "open_key": sc["open_key"]}), "precondition_failed",
            "the open_key on another target")
    refused(a.call("session_open", {"target": o.ssh, "open_key": f"s-{secrets.token_hex(3)}",
                                     "image": {"width": 800, "height": 600}}), "invalid_request",
            "image on an ssh target", "image is for vnc and rdp targets")
    for bad in ({"width": 199, "height": 600}, {"width": 800, "height": 2001}, {"width": 800}):
        refused(a.call("session_open", {"target": o.fake, "open_key": f"b-{secrets.token_hex(3)}", "image": bad}),
                "invalid_request", f"image {bad}")
    say("open_key on another target, image on an ssh target and out of range are refused")

    _, ssh = opened(a, o.ssh, f"s-{secrets.token_hex(3)}", "session_open on the ssh target")
    hs = ssh["handle"]
    want("observation" not in ssh, "an ssh session's session_open has an observation")
    msg = f"{o.ssh} is an ssh target: observe and act need a vnc or rdp target"
    refused(a.call("observe", {"handle": hs}), "invalid_request", "observe on an ssh session", msg)
    refused(a.call("act", {"handle": hs, "actions": [{"type": "wait", "ms": 0}]}), "invalid_request",
            "act on an ssh session", msg)
    msg = f"{o.fake} is a vnc target: jobs and files need an ssh target"
    refused(a.call("shell_run", {"handle": h, "cmd": "true"}), "invalid_request", "shell_run on a desktop", msg)
    refused(a.call("fs_read", {"handle": h, "path": "/etc/hostname"}), "invalid_request", "fs_read on a desktop", msg)
    refused(a.call("fs_write", {"handle": h, "path": "/tmp/x", "if_match": "absent", "content": "x"}),
            "invalid_request", "fs_write on a desktop", msg)
    must(a.call("session_close", {"handle": hs}), "closing the ssh session")
    say("the wrong kind of session, both ways, with their messages")

    encs = [e for e in ev.new() if e["type"] == "encodings"]
    # VNC server coverage added ZRLE, which is lossless, first (lossless encodings only),
    # and the Extended Clipboard (-1063131698, 0xC0A1E5CE: UTF-8 cut text) and ServerIdentity (-131069,
    # 0xFFFE0003: what the server is), last: neither draws anything.
    want(encs and all(e["list"] == [16, 1, 0, -239, -223, -1063131698, -131069] for e in encs),
         f"the fake desktop's encodings: {encs}")
    say("the VNC adapter asked the fake desktop for ZRLE, CopyRect, Raw, Cursor and DesktopSize only, and the Extended Clipboard")
    if o.handle_file:
        pathlib.Path(o.handle_file).write_text(h + "\n")


def sc_observe(a, o):
    screen = parse_size(o.size)
    W, H = screen
    image = fit(W, H, *BOX)
    w, h = image
    _, sc = opened(a, o.fake, f"obs-{secrets.token_hex(3)}", "session_open")
    hd = sc["handle"]

    cases = [
        ("screen", {"x": 64, "y": 96, "width": 320, "height": 160}, {"x": 64, "y": 96, "width": 320, "height": 160}),
        ("image", {"x": 100, "y": 100, "width": 200, "height": 100}, None),
        ("norm1000", {"x": 0, "y": 0, "width": 500, "height": 500}, None),
    ]
    for space, reg, exp in cases:
        if exp is None:
            if space == "image":
                f = lambda v, side, ws: to_screen(v, side, ws)  # noqa: E731
                sides = (w, h)
            else:
                f = lambda v, side, ws: from_norm(v, ws)  # noqa: E731
                sides = (1000, 1000)
            x0, y0 = f(reg["x"], sides[0], W), f(reg["y"], sides[1], H)
            x1 = f(reg["x"] + reg["width"] - 1, sides[0], W) + 1
            y1 = f(reg["y"] + reg["height"] - 1, sides[1], H) + 1
            exp = {"x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0}
        r = a.call("observe", {"handle": hd, "region": reg, "space": space})
        obs = must(r, f"observe a region in {space}")
        rimg = fit(exp["width"], exp["height"], *BOX)
        check_observation({k: obs[k] for k in OBS_KEYS}, screen, f"a region in {space}", image=rimg, region=exp)
        want(set(obs) == OBS_KEYS | {"handle", "run_id", "step"}, f"observe: members {sorted(obs)}")
        rows = check_image_item(r, obs, f"a region in {space}")
        if rimg == (exp["width"], exp["height"]):
            exact_crop(rows, exp, H, f"a region in {space}")
        line = f"{tail({k: obs[k] for k in OBS_KEYS})} step={obs['step']}"
        want(r.line == line, f"observe's line: {r.line!r}, want {line!r}")
        say(f"a region in {space} shows screen {exp}, exactly")
    refused(a.call("observe", {"handle": hd, "region": {"x": W - 20, "y": 0, "width": 100, "height": 10}, "space": "screen"}),
            "out_of_bounds", "a region past the screen")
    refused(a.call("observe", {"handle": hd, "region": {"x": 900, "y": 0, "width": 101, "height": 10}, "space": "norm1000"}),
            "out_of_bounds", "a region past the norm1000 grid")
    say("a region past the space is out_of_bounds")

    first = must(a.call("observe", {"handle": hd}), "observe")
    r = a.call("observe", {"handle": hd, "if_changed_since": first["frame"]})
    same = must(r, "observe if_changed_since the newest frame")
    want(same["omitted"] == "unchanged" and same["image"] is None and not r.images and same["frame"] == first["frame"],
         f"if_changed_since an unchanged frame: {short(same)}; {len(r.images)} images")
    want("image=null" in r.line and "omitted=unchanged" in r.line, f"the unchanged observation's line: {r.line}")
    must(a.call("act", {"handle": hd, "actions": [{"type": "click", "x": 200, "y": 200}], "return": "none"}), "a click")
    time.sleep(0.5)
    r = a.call("observe", {"handle": hd, "if_changed_since": first["frame"]})
    changed = must(r, "observe if_changed_since after a click")
    want(changed["image"] is not None and changed["frame"] > first["frame"] and len(r.images) == 1,
         f"after a click: {short(changed)}")
    say("if_changed_since leaves out an unchanged screen, and sends a changed one")

    r = a.call("observe", {"handle": hd, "max_bytes": 3145728})
    big = must(r, "observe with max_bytes 3145728")
    want(big["image"] is not None and big["image"]["mime_type"] == "image/png" and big["image"]["bytes"] > 16384,
         f"max_bytes 3145728: {short(big)}")
    size = (big["image"]["width"], big["image"]["height"])
    # Lossy observations: under the PNG's size, a JPEG within the cap, of the same size, over MCP
    # and over REST.
    cap = big["image"]["bytes"] - 1
    r = a.call("observe", {"handle": hd, "max_bytes": cap})
    lossy = must(r, f"observe with max_bytes {cap}")
    img = lossy["image"]
    want(lossy["omitted"] is None and img is not None and img["mime_type"] == "image/jpeg" and img["bytes"] <= cap
         and (img["width"], img["height"]) == size, f"max_bytes {cap}: {short(lossy)}")
    want(len(r.images) == 1 and r.images[0].get("mimeType") == "image/jpeg", f"the JPEG's item: {short(r.content, 300)}")
    data = r.image_bytes()
    want(hashlib.sha256(data).hexdigest() == img["sha256"] and len(data) == img["bytes"],
         "the JPEG's bytes aren't the observation's sha256 and bytes")
    want(jpeg_size(data) == size, f"the JPEG is {jpeg_size(data)}, want {size}")
    rest = a.rest("POST", f"/sessions/{hd}/observe", {"max_bytes": cap})
    ri = (rest["json"] or {}).get("image") or {}
    rdata = base64.b64decode(ri.get("data", ""))
    want(rest["status"] == 200 and ri.get("mime_type") == "image/jpeg" and len(rdata) == ri.get("bytes", -1) <= cap
         and jpeg_size(rdata) == size, f"REST observe with max_bytes {cap}: {rest['status']} {short(ri)}")
    # Over the cap as a JPEG too: left out.
    r = a.call("observe", {"handle": hd, "max_bytes": 16384})
    small = must(r, "observe with max_bytes 16384")
    want(small["omitted"] == "max_bytes" and small["image"] is None and not r.images, f"max_bytes 16384: {short(small)}")
    say(f"max_bytes sends a {big['image']['bytes']}-byte PNG under 3,145,728, a {img['bytes']}-byte JPEG of it "
        f"under {cap} (MCP and REST), and leaves it out under 16,384")

    must(a.call("act", {"handle": hd, "actions": [{"type": "move", "x": 400, "y": 300}], "return": "none"}), "a move")
    plain = a.call("observe", {"handle": hd, "draw_cursor": False})
    drawn = a.call("observe", {"handle": hd, "draw_cursor": True})
    po, do = must(plain, "observe without the arrow"), must(drawn, "observe with the arrow")
    want(po["cursor"] == {"x": 400, "y": 300} and do["cursor"] == {"x": 400, "y": 300}, f"cursor {po['cursor']}, {do['cursor']}")
    want(po["frame"] == do["frame"], "the screen changed between the two observations")
    _, _, pr = png_rgb(plain.image_bytes())
    _, _, dr = png_rgb(drawn.image_bytes())
    diff = [(x, y) for y in range(h) for x in range(w) if pr[y][x * 3:x * 3 + 3] != dr[y][x * 3:x * 3 + 3]]
    want(diff, "draw_cursor drew nothing")
    want(all(400 <= x < 412 and 300 <= y < 319 for x, y in diff), f"the arrow strays from its 12x19 box: {diff[:10]}")
    want(pixel(dr, 400, 300) == (0, 0, 0), f"the arrow's tip is {pixel(dr, 400, 300)}, not black")
    want(f"cursor=400,300" in plain.line, f"the line doesn't report the cursor: {plain.line}")
    say(f"draw_cursor draws the arrow at the pointer ({len(diff)} pixels, in its box), and only when asked")
    must(a.call("session_close", {"handle": hd}), "session_close")
    refused(a.call("observe", {"handle": hd}), "session_expired", "observe after session_close")
    say("after session_close, observe is session_expired")


def sc_act(a, o):
    screen = parse_size(o.size)
    W, H = screen
    image = fit(W, H, *BOX)
    w, h = image
    ev = Events(o.events)
    _, sc = opened(a, o.fake, f"act-{secrets.token_hex(3)}", "session_open")
    hd = sc["handle"]
    ev.new()
    s = [0]

    def act(actions, what, space=None, ret="none", **extra):
        args = {"handle": hd, "actions": actions, "return": ret}
        if space:
            args["space"] = space
        args.update(extra)
        r = a.call("act", args)
        got = must(r, what)
        s[0] += 1
        want(STEP_RE.fullmatch(got["step"]) and int(got["step"].split(".")[2]) == s[0],
             f"{what}: step {got['step']}, want S {s[0]}")
        return r, got

    def none_ran(r, code, what, message=None):
        refused(r, code, what, message)
        got = ev.input()
        want(got == [], f"{what}: the fake desktop got {got}")

    none_ran(a.call("act", {"handle": hd, "actions": [{"type": "click"}]}), "invalid_request",
             "a click before any pointer position", "no pointer position yet: give x and y")

    act([{"type": "move", "x": 100, "y": 200}], "move in image space")
    key_seq_ok(ev.input(), [P(to_screen(100, w, W), to_screen(200, h, H))], "move in image space")
    act([{"type": "move", "x": 500, "y": 600}], "move in screen space", space="screen")
    key_seq_ok(ev.input(), [P(500, 600)], "move in screen space")
    act([{"type": "move", "x": 250, "y": 750}], "move in norm1000", space="norm1000")
    key_seq_ok(ev.input(), [P(from_norm(250, W), from_norm(750, H))], "move in norm1000")
    say(f"the three spaces map as documented: image (100, 200) is screen ({to_screen(100, w, W)}, {to_screen(200, h, H)})")

    _, r1 = act([{"type": "click", "x": 300, "y": 300}], "click", space="screen")
    want(r1["actions"] == 1 and r1["method_used"] is None and r1["observation"] is None and r1["replayed"] is False,
         f"click's result: {short(r1)}")
    key_seq_ok(ev.input(), [P(300, 300), P(300, 300, 1), P(300, 300)], "click")
    act([{"type": "click", "x": 310, "y": 310, "button": "right", "count": 2}], "a right double click", space="screen")
    key_seq_ok(ev.input(), [P(310, 310), P(310, 310, 4), P(310, 310), P(310, 310, 4), P(310, 310)], "right double click")
    act([{"type": "down", "x": 320, "y": 320, "button": "middle"}, {"type": "up", "button": "middle"}], "down and up",
        space="screen")
    key_seq_ok(ev.input(), [P(320, 320), P(320, 320, 2), P(320, 320)], "down and up")
    t0 = time.monotonic()
    act([{"type": "drag", "path": [{"x": 10, "y": 10}, {"x": 50, "y": 50}, {"x": 90, "y": 10}], "dwell_ms": 200}],
        "drag", space="screen")
    took = time.monotonic() - t0
    want(took >= 0.6, f"a drag of 3 points with dwell 200 took {took:.3f} s, under 0.6")
    key_seq_ok(ev.input(), [P(10, 10), P(10, 10, 1), P(50, 50, 1), P(90, 10, 1), P(90, 10)], "drag")
    act([{"type": "scroll", "x": 300, "y": 300, "dy": 2, "dx": -1}], "scroll", space="screen")
    key_seq_ok(ev.input(), [P(300, 300), P(300, 300, 16), P(300, 300), P(300, 300, 16), P(300, 300),
                            P(300, 300, 32), P(300, 300)], "scroll")
    say("click, right double click, down/up, drag (with its dwell) and scroll reach the desktop as documented")

    act([{"type": "key", "keys": "ctrl+shift+t"}], "a chord")
    key_seq_ok(ev.input(), press(0xFFE3, 0xFFE1, 0x54), "ctrl+shift+t: the T Shift makes")
    act([{"type": "key", "keys": "CTRL+Page_Down"}, {"type": "key", "keys": "plus"}, {"type": "key", "keys": "é"}],
        "names in any case, plus, a character")
    key_seq_ok(ev.input(), press(0xFFE3, 0xFF56) + press(0x2B) + press(0xE9), "names, plus and é")
    act([{"type": "key_down", "key": "shift"}, {"type": "click", "x": 330, "y": 330}], "a held shift", space="screen")
    key_seq_ok(ev.input(), [K(0xFFE1), P(330, 330), P(330, 330, 1), P(330, 330), K(0xFFE1, False)], "a held shift")
    _, t = act([{"type": "type", "text": "Hi é😀\n\t"}], "type")
    want(t["method_used"] == "keysym", f"type's method_used: {t['method_used']}")
    # First the characters no US key types, released: a VNC server gives each a key then, before
    # its press (desktop.rs, `unkeyed`).
    new = [K(0xE9, False), K(0x0101F600, False)]
    key_seq_ok(ev.input(), new + typed(0x48, 0x69, 0x20, 0xE9, 0x0101F600, 0xFF0D, 0xFF09), "type")
    r, _ = act([{"type": "wait", "ms": 300}], "wait")
    want(r.ms >= 300, f"a wait of 300 ms answered in {r.ms} ms")
    say("chords, key names, a held shift released at the end, typed text (method_used keysym) and wait")

    r, got = act([{"type": "click", "x": 683, "y": 384}], "click with a screenshot", ret="screenshot")
    obs = got["observation"]
    check_observation(obs, screen, "the act's screenshot", image=image)
    want(obs["cursor"] == {"x": 683, "y": 384}, f"the screenshot's cursor: {obs['cursor']}")
    rows = check_image_item(r, obs, "the act's screenshot")
    want(pixel(rows, 683, 384) == (255, 255, 255), f"the click's mark isn't in the screenshot: {pixel(rows, 683, 384)}")
    line = f"actions=1 method_used=null replayed=false {tail(obs)} step={got['step']}"
    want(r.line == line, f"act's line: {r.line!r}, want {line!r}")
    ev.input()
    _, got = act([{"type": "move", "x": 100, "y": 100}], "crop at the top left", space="screen", ret="crop")
    want(got["observation"]["region"] == {"x": 0, "y": 0, "width": W // 2, "height": H // 2},
         f"crop at the top left: {got['observation']['region']}")
    _, got = act([{"type": "move", "x": W - 20, "y": H - 80}], "crop at the bottom right", space="screen", ret="crop")
    want(got["observation"]["region"] == {"x": W - W // 2, "y": H - H // 2, "width": W // 2, "height": H // 2},
         f"crop at the bottom right: {got['observation']['region']}")
    r, got = act([{"type": "move", "x": 5, "y": 5}], "return none", space="screen")
    want(got["observation"] is None and not r.images and tail(None) in r.line, f"return none: {r.describe()}")
    ev.input()
    say("return: the screenshot shows the click's mark, crop's rectangle stays on the screen, none has no image")

    bad = [
        ([{"type": "move", "x": w, "y": 0}], None, "out_of_bounds", None),
        ([{"type": "move", "x": W, "y": 0}], "screen", "out_of_bounds", None),
        ([{"type": "move", "x": 0, "y": 1000}], "norm1000", "out_of_bounds", None),
        ([{"type": "move", "x": 1, "y": 1}, {"type": "key", "keys": "ctrl+nosuchkey"}], None, "invalid_request",
         "unknown key name nosuchkey"),
        ([{"type": "move", "x": 1, "y": 1, "text": "a"}], None, "invalid_request", None),
        ([{"type": "click", "x": 5}], None, "invalid_request", None),
        ([{"type": "type", "text": "a\u0001b"}], None, "invalid_request",
         "text may hold no control character but newline and tab"),
        ([{"type": "scroll", "dx": 0, "dy": 0}], None, "invalid_request", None),
        ([{"type": "wait", "ms": 9000}] * 3, None, "invalid_request", None),
        ([{"type": "move"}], None, "invalid_request", None),
    ]
    for actions, space, code, message in bad:
        args = {"handle": hd, "actions": actions}
        if space:
            args["space"] = space
        none_ran(a.call("act", args), code, f"act {short(actions, 120)}", message)
    say(f"{len(bad)} bad acts are refused, each running nothing")
    must(a.call("session_close", {"handle": hd}), "session_close")


def sc_once(a, o):
    ev = Events(o.events)
    run = f"R{secrets.token_hex(4)}"
    _, sc = opened(a, o.fake, f"once-{secrets.token_hex(3)}", "session_open", run_id=f"{run}/a")
    hd = sc["handle"]
    ev.new()

    def act(args, lane="a"):
        return a.call("act", {"handle": hd, "space": "screen", "return": "none", "run_id": f"{run}/{lane}", **args})

    click = lambda x: {"actions": [{"type": "click", "x": x, "y": 700}]}  # noqa: E731
    first = must(act(click(700)), "a click")
    again = must(act(click(700)), "the same click within 2 s")
    want(first["replayed"] is False and again["replayed"] is True, f"replayed: {first['replayed']}, {again['replayed']}")
    key_seq_ok(ev.input(), [P(700, 700), P(700, 700, 1), P(700, 700)], "a click and its repeat")
    must(act({**click(710), "call_id": "c-710"}), "a click with a call_id")
    time.sleep(3)
    rep = must(act({**click(710), "call_id": "c-710"}), "its repeat 3 s later")
    want(rep["replayed"] is True, f"a call_id's repeat after 3 s: replayed {rep['replayed']}")
    key_seq_ok(ev.input(), [P(710, 700), P(710, 700, 1), P(710, 700)], "a call_id's click and its repeat")
    must(act({**click(720), "step": "0.0.1"}), "a click with step 0.0.1")
    must(act({**click(720), "step": "0.0.2"}), "the same click with step 0.0.2")
    key_seq_ok(ev.input(), [P(720, 700), P(720, 700, 1), P(720, 700), P(720, 700, 1), P(720, 700)], "two steps")
    say("execute-once: a repeat within 2 s and a call_id's after 3 s replay; another step runs")

    shot = must(act({**click(730), "return": "screenshot"}), "a click with a screenshot")
    rep = act({**click(730), "return": "screenshot"})
    rsc = must(rep, "its repeat")
    want(rsc["replayed"] is True and rsc["observation"] is not None and len(rep.images) == 1
         and rsc["observation"]["frame"] >= shot["observation"]["frame"], f"a replay's screenshot: {rep.describe()}")
    ev.input()
    say("a replay runs nothing and returns a screenshot taken anew")

    res = {}

    def lane(name, x):
        t0 = time.monotonic()
        res[name] = (act({"actions": [{"type": "move", "x": x, "y": 800}, {"type": "wait", "ms": 600},
                                      {"type": "move", "x": x + 1, "y": 800}]}, lane=name), time.monotonic() - t0)

    def looker():
        time.sleep(0.25)
        res["observe"] = a.call("observe", {"handle": hd, "run_id": f"{run}/c"})

    threads = [threading.Thread(target=lane, args=("a", 800)), threading.Thread(target=lane, args=("b", 900)),
               threading.Thread(target=looker)]
    t0 = time.monotonic()
    for t in threads:
        t.start()
    for t in threads:
        t.join(30)
    total = time.monotonic() - t0
    for name in ("a", "b"):
        must(res[name][0], f"lane {name}'s act")
    want(total >= 1.15, f"two lanes' acts of 600 ms each ran together: {total:.3f} s")
    o_r = res["observe"]
    must(o_r, "observe during the acts")
    want(o_r.ms < 500, f"observe waited for the acts: {o_r.ms} ms")
    got = [e for e in ev.input() if e[0] == "p"]
    xs = [e[1] for e in got]
    runs = [xs[0]] + [x for p, x in zip(xs, xs[1:]) if (x >= 900) != (p >= 900)]
    want(len(runs) == 2, f"the two lanes' moves interleaved: {xs}")
    sa, sb = res["a"][0].sc["step"], res["b"][0].sc["step"]
    want(sa.split(".")[2] == "6" and sb.split(".")[2] == "1", f"steps {sa} (lane a) and {sb} (lane b)")
    say(f"two lanes' acts ran one after the other ({total:.2f} s), each lane counting its own S; observe answered in {o_r.ms:.0f} ms")
    must(a.call("session_close", {"handle": hd, "run_id": f"{run}/a"}), "session_close")


def sc_typing(a, o):
    d = pathlib.Path(o.dir)
    _, sc = opened(a, o.target, f"typ-{secrets.token_hex(3)}", f"session_open on {o.target}")
    hd = sc["handle"]
    must(a.call("act", {"handle": hd, "space": "screen", "return": "none",
                        "actions": [{"type": "click", "x": 200, "y": 100}]}), "a click on the xterm")
    time.sleep(0.3)

    def typed_into(name, text, method, expect):
        f = d / name
        if f.exists():
            f.unlink()
        r = a.call("act", {"handle": hd, "return": "screenshot",
                           "actions": [{"type": "type", "text": f"echo {text} > {name}\n"}]})
        got = must(r, f"typing into {o.target}")
        want(got["method_used"] == method, f"{o.target}: method_used {got['method_used']}, want {method}")
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if f.exists() and f.read_bytes().endswith(b"\n"):
                break
            time.sleep(0.1)
        want(f.exists(), f"{o.target}: {f} didn't appear within 5 s")
        want(f.read_text(encoding="utf-8") == expect, f"{o.target}: {f} holds {f.read_bytes()!r}, want {expect!r}")

    if o.kind == "vnc":
        typed_into("typed-vnc.txt", "agent-vnc-OK é😀", "keysym", "agent-vnc-OK é😀\n")
        say(f"{o.target}: typed text, é and 😀 included, reached the xterm's shell (method_used keysym)")
        # What a program is told of a chord: a real server lifts Shift for a small letter.
        told = d / "keys.txt"
        must(a.call("act", {"handle": hd, "space": "screen", "return": "none", "actions": [
            {"type": "type", "text": f"stdbuf -oL xev -event keyboard -geometry 300x200+600+400 > {told.name}\n"},
            {"type": "wait", "ms": 1500}]}), "starting xev")
        must(a.call("observe", {"handle": hd}), "a look at xev's window")
        on = must(a.call("act", {"handle": hd, "space": "screen", "return": "none", "actions": [
            {"type": "click", "x": 700, "y": 500}]}), "a click on xev")
        want(on.get("stopped") is None, f"the click on xev: {on}")
        for keys, state, name in (("ctrl+shift+s", 5, "S"), ("ctrl+s", 4, "s"), ("shift+Left", 1, "Left"), ("ctrl+shift+Z", 5, "Z"),
                                  ("shift+Tab", 1, "ISO_Left_Tab"), ("ctrl+shift+Tab", 5, "ISO_Left_Tab"), ("Tab", 0, "Tab")):
            at = len(told.read_text())
            must(a.call("act", {"handle": hd, "return": "none", "actions": [{"type": "key", "keys": keys}]}), keys)
            want_line = re.compile(rf"KeyPress event.*\n.*\n.*state {state:#x}, keycode \d+ \(keysym \w+, {name}\)")
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline and not want_line.search(told.read_text()[at:]):
                time.sleep(0.1)
            want(want_line.search(told.read_text()[at:]), f"{keys} reached xev as {told.read_text()[at:]!r}")
        say(f"{o.target}: ctrl+shift+s and shift+Tab reached a program with their Shift, and ctrl+s without")
    else:
        typed_into("typed-rdp.txt", "Agent-RDP_ok:42 +X", "scancode", "Agent-RDP_ok:42 +X\n")
        r = a.call("act", {"handle": hd, "return": "none", "actions": [{"type": "type", "text": "é"}]})
        got = must(r, f"typing é into {o.target}")
        want(got["method_used"] == "unicode", f"é's method_used: {got['method_used']}")
        must(a.call("act", {"handle": hd, "return": "none", "actions": [{"type": "key", "keys": "ctrl+u"}]}), "ctrl+u")
        must(a.call("observe", {"handle": hd}), f"observe on {o.target} after a Unicode event")
        say(f"{o.target}: mixed case and shifted punctuation reached the shell as scancodes; é went as Unicode, and the session stayed open")
    must(a.call("session_close", {"handle": hd}), "session_close")


def sc_hold(a, o):
    ev = Events(o.events)
    _, sc = opened(a, o.fake, f"prod-{secrets.token_hex(3)}", "session_open on a prod target")
    hd = sc["handle"]
    must(a.call("observe", {"handle": hd}), "observe on a prod target")
    ev.new()
    args = {"handle": hd, "space": "screen", "return": "none", "actions": [{"type": "click", "x": 600, "y": 600}]}
    r = a.call("act", args)
    refused(r, "approval_required", "a click on a prod target")
    ap = (r.sc.get("approval") or {}).get("id")
    want(isinstance(ap, str) and ap.startswith("ap-"), f"the hold names no approval: {r.describe()}")
    want(ev.input() == [], "a held click reached the desktop")
    item = a.page("GET", f"{m21.APPROVALS}/{ap}")
    want(item["status"] == 200, f"approval_get: GET {m21.APPROVALS}/{ap}: {short(item)}")
    body = item["body"]
    body = body.get("approval", body) if isinstance(body, dict) else body
    want(body.get("action") == "pointer" and body.get("command") == "click 600,600 left x1" and body.get("target") == o.fake,
         f"the approval: {short(body)}")
    d = a.page("POST", f"{m21.APPROVALS}/{ap}", {"decision": "confirm"})
    want(d["status"] == 200, f"confirming: {short(d)}")
    done = must(a.call("act", args), "the confirmed click")
    want(done["replayed"] is False, f"the confirmed click: {short(done)}")
    key_seq_ok(ev.input(), [P(600, 600), P(600, 600, 1), P(600, 600)], "the confirmed click")
    say("a click on a prod target is held, shows as pointer with its summary, and runs once confirmed")

    targs = {"handle": hd, "return": "none", "actions": [{"type": "type", "text": "x"}]}
    r = a.call("act", targs)
    refused(r, "approval_required", "typing on a prod target")
    ap = r.sc["approval"]["id"]
    item = a.page("GET", f"{m21.APPROVALS}/{ap}")
    body = item["body"]
    body = body.get("approval", body) if isinstance(body, dict) else body
    want(body.get("action") == "keyboard" and body.get("command") == 'type "x"', f"the typing's approval: {short(body)}")
    d = a.page("POST", f"{m21.APPROVALS}/{ap}", {"decision": "decline"})
    want(d["status"] == 200, f"declining: {short(d)}")
    refused(a.call("act", targs), "policy_denied", "the declined typing")
    want(ev.input() == [], "declined typing reached the desktop")
    say("typing on a prod target is held as keyboard; declined, it is policy_denied and types nothing")
    must(a.call("session_close", {"handle": hd}), "session_close")


SCENARIOS = {"open": sc_open, "observe": sc_observe, "act": sc_act, "once": sc_once, "typing": sc_typing,
             "hold": sc_hold}


# ---------------------------------------------------------------------------------------------
# Benches

def bench(a, o):
    times = []
    if o.kind == "open":
        for i in range(o.count):
            r = a.call("session_open", {"target": o.target, "open_key": f"bench-{secrets.token_hex(4)}"})
            sc = must(r, "a bench open")
            want(sc["observation"]["image"] is not None, "a bench open without an image")
            times.append(r.ms)
            must(a.call("session_close", {"handle": sc["handle"]}), "closing a bench session")
            time.sleep(0.5)
        return {"open_ms": m21.oauth.summary(times)}
    _, sc = opened(a, o.target, f"bench-{secrets.token_hex(4)}", "the bench's session")
    hd = sc["handle"]
    run = secrets.token_hex(4)
    for i in range(o.count):
        if o.kind == "observe":
            r = a.call("observe", {"handle": hd}, keep=True)
            got = must(r, "a bench observe")
            want(got["image"] is not None, "a bench observe without an image")
        else:
            r = a.call("act", {"handle": hd, "space": "screen", "return": "none", "call_id": f"b-{run}-{i}",
                               "actions": [{"type": "click", "x": 40 + (i % 50) * 30, "y": 200}]}, keep=True)
            got = must(r, "a bench click")
            want(got["replayed"] is False, "a bench click was replayed")
        times.append(r.ms)
    must(a.call("session_close", {"handle": hd}), "closing the bench's session")
    return {f"{o.kind}_ms": m21.oauth.summary(times)}


# ---------------------------------------------------------------------------------------------

def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--state", default=os.environ.get("SALSA_STATE"))
    sub = p.add_subparsers(dest="cmd", required=True)
    q = sub.add_parser("call")
    q.add_argument("tool")
    q.add_argument("arguments")
    q.add_argument("--save")
    q.add_argument("--run-id")
    q = sub.add_parser("rest")
    q.add_argument("method")
    q.add_argument("path")
    q.add_argument("body", nargs="?")
    q = sub.add_parser("png")
    q.add_argument("file")
    q = sub.add_parser("scenario")
    q.add_argument("name", choices=sorted(SCENARIOS))
    q.add_argument("--fake")
    q.add_argument("--events")
    q.add_argument("--size", default="1920x1080")
    q.add_argument("--ssh")
    q.add_argument("--target")
    q.add_argument("--kind")
    q.add_argument("--dir")
    q.add_argument("--handle-file")
    q = sub.add_parser("bench")
    q.add_argument("kind", choices=["open", "observe", "act"])
    q.add_argument("--target", required=True)
    q.add_argument("--count", type=int, default=50)
    o = p.parse_args()

    if o.cmd == "png":
        w, h, rows = png_rgb(pathlib.Path(o.file).read_bytes())
        print(json.dumps({"width": w, "height": h, "rgb_sha256": rgb_sha256(rows)}))
        return
    if not o.state:
        sys.exit("desk.py: no --state, and no $SALSA_STATE")
    a = Agent(o.state)
    try:
        if o.cmd == "call":
            args = json.loads(o.arguments)
            if o.run_id:
                args["run_id"] = o.run_id
            print(json.dumps(a.call(o.tool, args).summary(o.save), ensure_ascii=False))
        elif o.cmd == "rest":
            body = json.loads(o.body) if o.body is not None else None
            print(json.dumps(a.rest(o.method, o.path, body), ensure_ascii=False))
        elif o.cmd == "scenario":
            SCENARIOS[o.name](a, o)
        else:
            print(json.dumps(bench(a, o)))
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
