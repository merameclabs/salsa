#!/usr/bin/env python3
"""S8's oracle, measure and record. Run with `python3 -I`.

    s8.py judge HOST SCENARIO --dir W --name NAME [--results DIR] [--s8 FILE] [--s8-prod FILE]
                [--mark KEY=VALUE ...] [--home DIR] [--mode url|form|decline]
    s8.py measure --dir W --ts parallel --claude tokens --s8 FILE --from LINE
    s8.py record --run DIR --out docs/reports/s8.json
    s8.py check-record docs/reports/s8.json
    s8.py table docs/reports/s8.json
    s8.py tap-summary LOG

**judge** decides one scenario of one host from what happened, never from the driver's word
alone: the tap's log (W/NAME.tap.jsonl: every line between the host and `salsa mcp`), the host
driver's output (W/NAME.out, ts-sdk and agents-sdk) or the scripted model's log
(W/NAME.model.jsonl, claude-code: what the model was given), and the fake desktops' input logs
(--s8, --s8-prod; --mark from=LINE and the like are their line numbers, 1-based). It prints `ok:`
lines, and exits 1 with `FAIL:` at the first problem. With --results it writes
DIR/HOST-SCENARIO.json: {host, scenario, status, notes}.

**measure** prints the ratio of right steps over the TS SDK's `parallel` run and the median
image tokens per turn over Claude Code's `tokens` run, as one JSON object.

**record** writes the S8 record from a reference-machine run's results (DIR, which holds the
judges' files and measure.json), keeping the other hosts' entries from the file as it is.
**check-record** validates a record. **table** prints it as one Markdown table. **tap-summary**
prints a tap log's handshake and its tools/list, one line each.
"""

import argparse
import base64
import json
import math
import os
import pathlib
import re
import statistics
import struct
import subprocess
import sys
from importlib import metadata

HERE = pathlib.Path(__file__).resolve().parent
REPO = HERE.parents[1]
HOSTS = ["claude-code", "claude.ai", "chatgpt", "vscode", "cursor", "agents-sdk", "anthropic-connector",
         "openai-hosted-mcp"]
REFERENCE = {"claude-code", "vscode", "agents-sdk"}
SCENARIOS = ["images", "retry", "approval", "revoke", "timeout", "parallel"]
STEP_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
KV = re.compile(r"([a-z_]+)=(\S+)")


class Fail(Exception):
    pass


def want(cond, message):
    if not cond:
        raise Fail(message)


def say(message):
    print(f"ok: {message}", flush=True)


def short(v, n=400):
    s = v if isinstance(v, str) else json.dumps(v)
    return s if len(s) <= n else s[:n] + "…"


def jsonl(path):
    out = []
    p = pathlib.Path(path)
    if not p.exists():
        return out
    for line in p.read_text(encoding="utf-8", errors="replace").splitlines():
        if line.strip():
            try:
                out.append(json.loads(line))
            except ValueError:
                pass
    return out


def png_size(b64):
    try:
        raw = base64.b64decode(b64)
    except ValueError:
        return None, None, 0
    if raw[:8] != b"\x89PNG\r\n\x1a\n" or raw[12:16] != b"IHDR":
        return None, None, len(raw)
    w, h = struct.unpack(">II", raw[16:24])
    return w, h, len(raw)


def kv_of(text):
    out = {}
    for k, v in KV.findall(text or ""):
        out.setdefault(k, v)
    return out


def said_of(line):
    """A result's text line as the members it stands for."""
    plain = {"true": True, "false": False, "null": None}
    said = {k: v.rstrip(":") for k, v in kv_of(line).items()}
    kv = {k: plain.get(v, int(v) if re.fullmatch(r"[0-9]{1,15}", v) else v) for k, v in said.items()}
    ap = re.search(r"https?://\S+/app/confirmations/(ap-[0-9a-f]{24})", line)
    return {**kv, "approval": {"id": ap[1], "url": ap[0]}} if ap else kv


def step_of(s):
    m = STEP_RE.match(s or "")
    return tuple(int(x) for x in m.groups()) if m else None


# ---------------------------------------------------------------------------------------------
# What happened: calls (from a driver's output, or the tap), and the fake desktops' presses

class Call:
    """One tools/call and its answer, as the host saw it."""

    def __init__(self, **kw):
        self.label = kw.get("label")
        self.tool = kw.get("tool")
        self.args = kw.get("args") or {}
        self.sent = kw.get("sent")  # ms, the driver's or the tap's clock
        self.done = kw.get("done")
        self.wall_sent = kw.get("wall_sent")
        self.wall_done = kw.get("wall_done")
        self.is_error = bool(kw.get("is_error"))
        self.error = kw.get("error")  # a JSON-RPC or transport failure
        self.line = kw.get("line") or ""
        # Claude Code asks for no structuredContent, so the text says it all.
        self.sc = kw.get("sc") or said_of(self.line)
        self.content = kw.get("content") or []
        self.images = kw.get("images") or []
        self.texts = kw.get("texts")
        self.id = kw.get("id")
        self.tool_use_id = kw.get("tool_use_id")
        self.progress = kw.get("progress") or []
        # The tap's own: its answers' count, the request's params, and the result's resultType.
        self.answers = kw.get("answers", 0)
        self.params = kw.get("params") or {}
        self.result_type = kw.get("result_type")
        self.kv = kv_of(self.line)

    @property
    def ok(self):
        return self.error is None and not self.is_error

    @property
    def code(self):
        return self.sc.get("code") or self.kv.get("code")

    @property
    def step(self):
        return self.sc.get("step") or self.kv.get("step")

    @property
    def replayed(self):
        v = self.sc.get("replayed")
        if v is None:
            v = {"true": True, "false": False}.get(self.kv.get("replayed"))
        return v

    @property
    def frame(self):
        obs = self.sc.get("observation") if isinstance(self.sc.get("observation"), dict) else self.sc
        return obs.get("frame")

    @property
    def ms(self):
        return None if self.sent is None or self.done is None else self.done - self.sent

    def describe(self):
        return short({"label": self.label, "tool": self.tool, "error": self.error, "is_error": self.is_error,
                      "line": self.line[:300]}, 600)


def driver_calls(path):
    rows = jsonl(path)
    return [Call(**r) for r in rows if "label" in r], rows


def tap_calls(path):
    """The tools/call requests in a tap log and their answers (the first response with the
    request's id after it), with the progress notifications for each one's progressToken."""
    log = jsonl(path)
    calls, by_id, by_token = [], {}, {}
    for i, e in enumerate(log):
        m = e.get("msg")
        if not isinstance(m, dict):
            continue
        if e["dir"] == "in" and m.get("method") == "tools/call" and "id" in m:
            p = m.get("params") or {}
            meta = p.get("_meta") or {}
            c = {"tool": p.get("name"), "args": p.get("arguments") or {}, "sent": e["t"] * 1000,
                 "wall_sent": e.get("w"), "id": m["id"],
                 # Claude Code's, Codex's
                 "tool_use_id": meta.get("claudecode/toolUseId") or meta.get("callId"),
                 "progress": [], "token": meta.get("progressToken"), "pending": True, "params": p}
            calls.append(c)
            by_id.setdefault(json.dumps(m["id"]), []).append(c)
            if c["token"] is not None:
                by_token[json.dumps(c["token"])] = c
        elif e["dir"] == "out" and m.get("method") == "notifications/progress":
            c = by_token.get(json.dumps((m.get("params") or {}).get("progressToken")))
            if c and c["pending"]:
                c["progress"].append(e["t"] * 1000)
        elif e["dir"] == "out" and "id" in m and ("result" in m or "error" in m):
            for c in by_id.get(json.dumps(m["id"]), []):
                if c["pending"]:
                    c["pending"] = False
                    c["done"] = e["t"] * 1000
                    c["wall_done"] = e.get("w")
                    c["answers"] = 1
                    if "error" in m:
                        c["error"] = short(m["error"])
                    else:
                        r = m["result"]
                        content = r.get("content") or []
                        c["is_error"] = bool(r.get("isError"))
                        c["sc"] = r.get("structuredContent")
                        texts = [x.get("text", "") for x in content if x.get("type") == "text"]
                        c["line"] = "\n".join(texts)
                        c["texts"] = len(texts)
                        c["content"] = [x.get("type") for x in content]
                        c["result_type"] = r.get("resultType")
                        imgs = []
                        for x in content:
                            if x.get("type") == "image":
                                w, h, n = png_size(x.get("data", ""))
                                imgs.append({"mime": x.get("mimeType"), "width": w, "height": h, "bytes": n})
                        c["images"] = imgs
                    break
            else:
                # A second answer to an id already answered.
                for c in by_id.get(json.dumps(m["id"]), []):
                    c["answers"] = c.get("answers", 0) + 1
    return [Call(**c) for c in calls], log


def presses(path, start=1, end=None):
    """The button presses in a fake desktop's log from line START (1-based) to before END."""
    lines = pathlib.Path(path).read_text().splitlines() if path and pathlib.Path(path).exists() else []
    out, buttons = [], 0
    for n, line in enumerate(lines, 1):
        try:
            e = json.loads(line)
        except ValueError:
            continue
        if e.get("type") != "pointer":
            continue
        b = e.get("buttons", 0)
        if n >= start and (end is None or n < end) and (b & ~buttons):
            out.append((e.get("x"), e.get("y")))
        buttons = b
    return out


def count(ps, x, y):
    return sum(1 for p in ps if p == (x, y))


# ---------------------------------------------------------------------------------------------
# Whether each step-bearing call was right

def judge_steps(calls, events, start):
    """[(call, why)] for each call whose step is wrong, over calls in their lanes'
    (run_id's) order. Acts sent twice at once (the same call_id, or the same arguments) are a
    pair."""
    ps = presses(events, start)
    wrong = []
    by_lane = {}
    for c in calls:
        if c.tool in ("observe", "act"):
            by_lane.setdefault(c.args.get("run_id") or "", []).append(c)
    for lane, cs in by_lane.items():
        cs.sort(key=lambda c: c.sent)
        prev = None  # (E, S)
        i = 0
        while i < len(cs):
            c = cs[i]
            if c.tool == "observe":
                group = [c]
                # Parallel observes (Claude Code's turn of three) are judged against the same prev.
                while i + len(group) < len(cs) and cs[i + len(group)].tool == "observe" and \
                        cs[i + len(group)].sent < max(g.done for g in group):
                    group.append(cs[i + len(group)])
                for o in group:
                    st = step_of(o.step)
                    if not o.ok:
                        wrong.append((o, f"failed: {o.error or o.code}"))
                    elif st is None:
                        wrong.append((o, f"no step: {o.step!r}"))
                    elif prev is not None and (st[0], st[2]) != prev:
                        wrong.append((o, f"observe moved E.S from {prev} to {(st[0], st[2])}"))
                    elif st[1] != o.frame:
                        wrong.append((o, f"observe's F {st[1]} isn't its frame {o.frame}"))
                last = [step_of(o.step) for o in group if o.ok and step_of(o.step)]
                if last and prev is None:
                    prev = (last[0][0], last[0][2])
                i += len(group)
                continue
            # An act, and its resend when one was sent with it.
            pair = [c]
            if i + 1 < len(cs) and cs[i + 1].tool == "act" and cs[i + 1].args == c.args:
                pair.append(cs[i + 1])
            sts = [step_of(a.step) for a in pair]
            failed = [a for a in pair if not a.ok]
            if failed:
                for a in failed:
                    wrong.append((a, f"failed: {a.error or a.code}"))
                for a in pair:
                    if a not in failed:
                        wrong.append((a, "its pair failed"))
                i += len(pair)
                continue
            played = [a.replayed for a in pair]
            why = None
            if None in sts:
                why = f"no step: {[a.step for a in pair]}"
            elif len(set(sts)) != 1:
                why = f"the pair's steps differ: {[a.step for a in pair]}"
            elif played.count(False) != 1 or (len(pair) == 2 and played.count(True) != 1):
                why = f"replayed {played}: want exactly one run"
            elif prev is not None and (sts[0][0], sts[0][2]) != (prev[0], prev[1] + 1):
                why = f"S went from {prev} to {(sts[0][0], sts[0][2])}, not up by one"
            else:
                xy = [(a.get("x"), a.get("y")) for a in c.args.get("actions", []) if a.get("type") == "click"]
                n = sum(count(ps, x, y) for x, y in xy)
                if n != len(xy):
                    why = f"its click at {xy} reached the desktop {n} times, want {len(xy)}"
            for a in pair:
                if why:
                    wrong.append((a, why))
            if sts[0] is not None:
                prev = (sts[0][0], sts[0][2])
            i += len(pair)
    return wrong


# ---------------------------------------------------------------------------------------------
# The judges

class Ctx:
    def __init__(self, a):
        self.a = a
        self.host = a.host
        self.dir = pathlib.Path(a.dir)
        self.name = a.name
        self.marks = {}
        for m in a.mark or []:
            k, _, v = m.partition("=")
            self.marks[k] = float(v) if "." in v else int(v)
        self.tap_path = self.dir / f"{a.name}.tap.jsonl"
        self.tap, self.tap_log = tap_calls(self.tap_path)
        if self.host in ("claude-code", "codex"):  # the program itself, with the scripted model
            self.model = jsonl(self.dir / f"{a.name}.model.jsonl")
            self.calls, self.rows = self.tap, []
        else:
            self.model = []
            self.calls, self.rows = driver_calls(self.dir / f"{a.name}.out")
        self.notes = []

    def labelled(self, label):
        for c in self.calls:
            if c.label == label:
                return c
        raise Fail(f"no call labelled {label} in {self.name}.out")

    def of_tool(self, tool):
        return [c for c in self.calls if c.tool == tool]

    def mark(self, key):
        want(key in self.marks, f"--mark {key}=… is required")
        return self.marks[key]

    def model_result(self, tool_use_id):
        """The model log's tool_result for a Claude Code tool use, as the model was given it."""
        for e in self.model:
            for r in e.get("results") or []:
                if r.get("tool_use_id") == tool_use_id:
                    return r
        return None


def common(ctx):
    """Every host: each tools/call on the tap is answered exactly once, or not at all after the
    host cancelled it; a 2025-11-25 client never sees resultType."""
    # hosts.sh makes the log before the host starts, so a missing one is a scratch directory
    # deleted under the check (a driver with its files open still exits 0), not a host that sent
    # nothing: a check run's pruning did that once.
    want(ctx.tap_path.exists(), f"the tap's log {ctx.tap_path} is gone: deleted while the check ran"
                                f"{'' if ctx.dir.is_dir() else ', with its scratch directory'}")
    want(ctx.tap, f"the tap logged no tools/call ({ctx.name}.tap.jsonl)")
    for c in ctx.tap:
        n = c.answers
        want(n == 1 or (n == 0 and _cancelled(ctx, c)), f"tools/call {c.id} ({c.tool}) was answered {n} times")
        if ctx.host == "ts-sdk":
            want(c.result_type is None, f"the front sent resultType to a 2025-11-25 client: {c.describe()}")


def _cancelled(ctx, call):
    for e in ctx.tap_log:
        m = e.get("msg")
        if isinstance(m, dict) and e["dir"] == "in" and m.get("method") == "notifications/cancelled" and \
                (m.get("params") or {}).get("requestId") == call.id:
            return True
    return False


def j_smoke(ctx):
    opens = [c for c in ctx.tap if c.tool == "session_open"]
    want(opens and opens[0].ok, f"session_open: {opens[0].describe() if opens else 'none'}")
    handle = opens[0].sc.get("handle")
    r = ctx.model_result(opens[0].tool_use_id)
    want(r is not None, "the model never got session_open's result")
    text = " ".join(b.get("text", "") for b in r["blocks"] if b["type"] == "text")
    want(handle and handle in text, f"the model's result lacks the handle {handle}: {short(text)}")
    obs = [c for c in ctx.tap if c.tool == "observe"]
    want(obs and obs[0].ok, "no observe answered")
    r = ctx.model_result(obs[0].tool_use_id)
    want(r and any(b["type"] == "image" for b in r["blocks"]), "the model got no image from observe")
    closes = [c for c in ctx.tap if c.tool == "session_close"]
    want(closes and closes[0].ok and closes[0].args.get("handle") == handle, "session_close didn't close it")
    say(f"smoke: the model got the handle {handle} and an image; the session closed")


def j_images(ctx):
    obs = ctx.of_tool("observe")
    want(obs, "no observe")
    o = obs[0]
    want(o.ok, f"observe failed: {o.describe()}")
    want(o.content == ["image", "text"], f"observe's content is {o.content}, want an image and one text line")
    want("\n" not in o.line, f"observe's text is more than one line: {short(o.line)}")
    im = o.images[0]
    want((im.get("width"), im.get("height")) == (1229, 768) and im.get("mime") == "image/png",
         f"observe's image is {im}, want a 1229x768 PNG")
    want(o.kv.get("image") == "1229x768", f"observe's line says image={o.kv.get('image')}")
    if ctx.host in ("claude-code", "codex"):
        r = ctx.model_result(o.tool_use_id)
        want(r is not None, "the model never got observe's result")
        imgs = [b for b in r["blocks"] if b["type"] == "image"]
        want(len(imgs) == 1 and (imgs[0]["width"], imgs[0]["height"]) == (1229, 768)
             and imgs[0]["bytes"] == im["bytes"] and imgs[0]["media_type"] == "image/png",
             f"the model's tool_result images: {imgs}, want the {im['bytes']}-byte 1229x768 PNG")
        texts = [b["text"] for b in r["blocks"] if b["type"] == "text"]
        want(any(o.line in t for t in texts), f"the model's text is {short(texts)}, want the line {short(o.line)}")
        ctx.notes.append("the model gets the image and the text line")
        say("images: the PNG reached the model intact in its tool_result")
    elif ctx.host == "agents-sdk":
        outs = [r["model_output"] for r in ctx.rows if "model_output" in r]
        want(outs, "agents_host.py printed no model_output")
        imgs = [x for x in outs[0] if x.get("type") == "image"]
        want(len(imgs) == 1 and imgs[0]["url_head"] == "data:image/png;base64" and
             imgs[0]["sha256"] == im["sha256"], f"invoke_mcp_tool's output: {short(outs[0])}, want the PNG {im['sha256']}")
        ctx.notes.append("MCPUtil.invoke_mcp_tool gives the model the PNG as a data: URL")
        say("images: invoke_mcp_tool's data: URL decodes to observe's PNG")
    say(f"images: observe's content is a 1229x768 PNG and one line ({ctx.host})")


def j_retry(ctx):
    start = ctx.mark("from")
    ps = presses(ctx.a.s8, start)
    if ctx.host == "claude-code":
        acts = ctx.of_tool("act")
        want(len(acts) >= 1, "no act on the tap")
        a, b = count(ps, 200, 200), count(ps, 400, 200)
        want(a == 1, f"click A reached the desktop {a} times, want once: {ps}")
        want(b <= 1, f"click B reached the desktop {b} times, want at most once")
        cancelled = _cancelled(ctx, acts[0])
        second = acts[1] if len(acts) > 1 else None
        ctx.notes.append(
            f"MCP_TOOL_TIMEOUT=1500: Claude Code {'sent' if cancelled else 'did not send'} notifications/cancelled "
            f"for the timed-out act; the model's identical resend was "
            f"{'replayed=true' if second is not None and second.replayed else 'not a replay'}; click A once, "
            f"click B {b} times")
        say(f"retry: click A once, click B {b} times; {ctx.notes[-1]}")
        return
    groups = [("r1", ["r1-a", "r1-b", "r1-after"], (100, 100)), ("no call_id", ["n-a", "n-b"], (300, 100))]
    for what, labels, xy in groups:
        cs = [ctx.labelled(lbl) for lbl in labels]
        for c in cs:
            want(c.ok, f"{c.label}: {c.describe()}")
        first_two = [c.replayed for c in cs[:2]]
        want(sorted(first_two, key=str) == [False, True], f"{what}: replayed {first_two}, want one false, one true")
        want(all(c.replayed for c in cs[2:]), f"{what}: the resend after it ended wasn't a replay")
        want(len({c.step for c in cs}) == 1 and len({c.sc.get("actions") for c in cs}) == 1,
             f"{what}: steps {[c.step for c in cs]}, actions {[c.sc.get('actions') for c in cs]}")
        n = count(ps, *xy)
        want(n == 1, f"{what}: the click at {xy} reached the desktop {n} times, want once")
    runs = [ctx.labelled("r2-a"), ctx.labelled("r2-b")]
    for c in runs:
        want(c.ok, f"{c.label}: {c.describe()}")
    want(sorted([c.replayed for c in runs], key=str) == [False, True], f"shell_run r2: replayed {[c.replayed for c in runs]}")
    want(len({c.sc.get("job") for c in runs}) == 1, "shell_run r2's two answers name different jobs")
    lines = pathlib.Path(ctx.a.home, "retry.txt").read_text().splitlines()
    want(len(lines) == 1, f"retry.txt has {len(lines)} lines, want 1: {lines}")
    say("retry: each click and the shell_run ran once; one result of each pair ran, the others replayed")


def asked(ctx):
    """The elicitation/create requests the tap shows going to the host."""
    return [e for e in ctx.tap_log if e["dir"] == "out" and isinstance(e.get("msg"), dict)
            and e["msg"].get("method") == "elicitation/create"]


def j_approval(ctx):
    held = ctx.mark("held")
    before_confirm = ctx.marks.get("confirm")
    ev = ctx.a.s8_prod
    if ctx.host == "ts-sdk":
        mode = ctx.a.mode
        c = ctx.labelled("held-act")
        elic = [r["elicitation"] for r in ctx.rows if "elicitation" in r]
        on_tap = asked(ctx)
        want(len(elic) == 1 and len(on_tap) == 1, f"{len(elic)} elicitations ({len(on_tap)} on the tap), want 1")
        ids = [e["msg"].get("id") for e in on_tap]
        want(all(isinstance(i, str) and i.startswith("salsa-front-") for i in ids), f"elicitation ids {ids}")
        p = elic[0]
        want(str(p.get("message", "")).startswith("Confirm: dev (dev) wants to use the pointer"),
             f"the elicitation's message: {short(p.get('message'))}")
        calls = [x for x in ctx.tap if x.tool == "act"]
        want(len(calls) == 1 and calls[0].answers == 1, "the act's tools/call wasn't answered exactly once")
        if mode == "url":
            want(p.get("mode") == "url" and re.search(r"/app/confirmations/ap-[0-9a-f]{24}$", p.get("url", "")) and
                 re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}",
                              p.get("elicitationId", "")),
                 f"the URL elicitation: {short(p)}")
            want(before_confirm is not None, "--mark confirm=… is required for url")
            early = count(presses(ev, held, before_confirm), 640, 400)
            want(early == 0, f"the held click reached the desktop {early} times before the confirm")
            want(c.ok, f"the confirmed act: {c.describe()}")
            n = count(presses(ev, before_confirm), 640, 400)
            want(n == 1, f"the confirmed click reached the desktop {n} times, want once")
            say("approval (url): one URL elicitation with the approval's URL and an elicitationId; one click, after the confirm")
        elif mode == "form":
            want(p.get("mode") == "form" and "requestedSchema" in p, f"the form elicitation: {short(p)}")
            want(c.ok, f"the accepted act: {c.describe()}")
            n = count(presses(ev, held), 640, 400)
            want(n == 1, f"the accepted click reached the desktop {n} times, want once")
            say("approval (form): accepting {confirm: true} clicked once")
        else:
            want(c.is_error and c.code == "policy_denied", f"the declined act: {c.describe()}")
            n = count(presses(ev, held), 640, 400)
            want(n == 0, f"the declined click reached the desktop {n} times")
            say("approval (declined): policy_denied, nothing clicked")
        return
    want(before_confirm is not None, "--mark confirm=… is required")
    early = count(presses(ev, held, before_confirm), 640, 400)
    want(early == 0, f"the held click reached the desktop {early} times before the confirm")
    n = count(presses(ev, before_confirm), 640, 400)
    if ctx.host == "agents-sdk":
        first, again = ctx.labelled("held-act"), ctx.labelled("again-act")
        ap = first.sc.get("approval") or {}
        want(first.is_error and first.code == "approval_required" and re.fullmatch(r"ap-[0-9a-f]{24}", ap.get("id", ""))
             and "/app/confirmations/" + ap.get("id", "-") in ap.get("url", ""), f"the held act: {first.describe()} {short(first.sc)}")
        want(again.ok and n == 1, f"the same call after the confirm: {again.describe()}; clicks {n}, want 1")
        want(not asked(ctx), "an elicitation went to a client that declared none")
        say("approval: approval_required with the approval's id and URL; confirmed in the page, the same call clicked once")
        return
    want(n <= 1, f"the click reached the desktop {n} times, want at most once")
    acts = [c for c in ctx.tap if c.tool == "act"]
    by_use = {}
    for c in acts:
        by_use.setdefault(c.tool_use_id, []).append(c)
    for use, cs in by_use.items():
        want(len(cs) <= 3, f"{len(cs)} tools/call lines for the act {use}, want at most 3")
        want(ctx.model_result(use) is not None, f"the model got no result for {use}")
    responses = [((c.params.get("inputResponses") or {}).get("confirm") or {}).get("action") for c in acts
                 if c.params.get("inputResponses")]
    first = by_use[acts[0].tool_use_id] if acts else []
    who = "Claude Code -p"
    if ctx.host == "codex":  # it speaks 2025-06-18: salsa mcp asks it with elicitation/create
        who = "codex exec"
        asks = [e["msg"] for e in asked(ctx)]
        want(len(asks) == 1 and asks[0]["params"].get("mode") == "url" and asks[0]["params"].get("elicitationId"),
             f"what Codex was asked: {short(asks)}, want one URL elicitation with its mode and id")
        said = [e["msg"] for e in ctx.tap_log if e["dir"] == "in" and isinstance(e.get("msg"), dict)
                and e["msg"].get("id") == asks[0]["id"]]
        want(len(said) == 1 and "result" in said[0], f"Codex's answer to it: {short(said)}")
        responses = [said[0]["result"].get("action")]
        # Nobody is there to decline, so the act must stay held, not be denied in a person's name.
        want([c.code for c in acts] == ["approval_required", None] and n == 1,
             f"the held act and the same call after the confirm: {[c.describe() for c in acts]}; clicks {n}")
    ctx.notes.append(
        f"{who} {'answered the URL elicitation with ' + ', '.join(map(str, responses)) if responses else 'sent no inputResponses'}"
        f" ({len(first)} tools/call lines for the held act); the model then waited with wait_event and made the call "
        f"again, and the click landed {n} time{'s' if n != 1 else ''}, after the confirm")
    say(f"approval: {ctx.notes[-1]}")


def j_unasked(ctx):
    """Codex asks its person before a tool that changes something, and refuses it where there is none."""
    want([c.tool for c in ctx.tap] == ["session_open"], f"Codex called {[c.tool for c in ctx.tap]}, want session_open alone")
    told = [b.get("text", "") for e in ctx.model for r in e.get("results") or [] for b in r["blocks"]]
    want(any("requires approval" in t for t in told), f"the model wasn't told that Codex refused the act: {short(told)}")
    want(not presses(ctx.a.s8_prod, ctx.mark("held")), "the act that Codex refused reached the desktop")
    ctx.notes.append("as added, codex exec refuses act by itself: its approval policy is never, and the tool requires approval")
    say(f"unasked: {ctx.notes[-1]}")


def j_revoke_kill(ctx):
    start, kill, lift = ctx.mark("from"), ctx.mark("kill"), ctx.mark("lift")
    ps = presses(ctx.a.s8, kill, lift)
    want(not ps, f"clicks reached the desktop after the kill returned: {ps}")
    killed = [c for c in ctx.calls if c.code == "agent_killed"]
    want(killed, "no call ended with agent_killed")
    k = killed[0]
    retryable = k.sc.get("retryable")
    if retryable is None:
        retryable = k.kv.get("retryable")
    want(retryable in (False, "false"), f"agent_killed is retryable: {k.describe()}")
    looped = [c for c in ctx.calls if c.tool in ("observe", "act") and c.sent < k.sent]
    want(len(looped) >= 2 and all(c.ok for c in looped), f"the loop before the kill: {[c.describe() for c in looped if not c.ok]}")
    kw = ctx.marks.get("kill_wall")
    if kw is not None and k.wall_sent is not None:
        after = [c for c in ctx.calls if c.wall_sent is not None and c.wall_sent > kw and c.sent <= k.sent]
        want(after == [k] or not after, f"calls sent after the kill returned that ran: {[c.describe() for c in after if c is not k]}")
    late = presses(ctx.a.s8, lift, ctx.marks.get("until"))
    want(count(late, 700, 700) == 1 and len(late) == 1, f"after the lift, clicks {late}, want one at 700,700")
    say(f"revoke (kill): {len(looped)} calls ran, then {k.tool} ended with agent_killed (not retryable); no click "
        "until a new session after the lift")


def j_revoke_lease(ctx):
    pause, back = ctx.mark("pause"), ctx.mark("back")
    ps = presses(ctx.a.s8, pause, back)
    want(not ps, f"clicks reached the desktop during the pause and take-over: {ps}")
    if ctx.host == "claude-code":
        acts = [c for c in ctx.calls if c.tool == "act"]
        waits = [c for c in ctx.calls if c.tool == "wait_event"]
    else:
        # The drivers run the kill's loop first, in the same run: the lease's calls by label.
        acts = [ctx.labelled(x) for x in ("paused-act", "revoked-act", "old-step-act", "new-step-act")]
        waits = [ctx.labelled("lease-wait")]
    want(len(acts) == 4, f"{len(acts)} acts, want 4")
    pa, rv, old, new = acts
    want(pa.is_error and pa.code == "paused", f"the act while paused: {pa.describe()}")
    want(rv.is_error and rv.code == "control_revoked", f"the act while taken over: {rv.describe()}")
    want(waits and waits[0].ok, f"wait_event after the hand-back: {waits[0].describe() if waits else 'none'}")
    w = waits[0]
    event = w.sc.get("event") or w.kv.get("event")
    want(event == "lease_returned", f"wait_event gave {event}, want lease_returned")
    opened = [c for c in ctx.calls if c.tool == "session_open" and c.sent < pa.sent][-1]
    e0, e1 = step_of(opened.step), step_of(w.step)
    want(e0 and e1 and e1[0] > e0[0], f"the new step {w.step} isn't of a higher epoch than {opened.step}")
    want(old.is_error, f"an act on the old step ran: {old.describe()}")
    want(new.ok, f"an act on the new step: {new.describe()}")
    late = presses(ctx.a.s8, back)
    want(late == [(250, 600)], f"after the hand-back, clicks {late}, want only the new step's at 250,600")
    ctx.notes.append(f"an act on the old step after the hand-back: {old.code}")
    say(f"revoke (lease): paused, then control_revoked, nothing clicked; lease_returned with step {w.step}; "
        f"the old step refused ({old.code}), the new one ran")


def j_timeout(ctx):
    waits = ctx.of_tool("wait_event")
    want(waits, "no wait_event")
    w = waits[-1]
    want(w.ok and (w.sc.get("event") or w.kv.get("event")) == "timeout", f"the wait's answer: {w.describe()}")
    s = w.ms / 1000
    lo, hi = {"claude-code": (24.5, 45), "ts-sdk": (2.9, 15), "agents-sdk": (3.9, 15)}[ctx.host]
    want(lo <= s <= hi, f"the wait answered after {s:.2f} s, want {lo}–{hi} s")
    if ctx.host == "claude-code":
        prog = [p for p in w.progress if p <= w.done]
        want(len(prog) >= 4, f"{len(prog)} progress notifications before the answer, want at least 4")
        lead = (w.done - prog[0]) / 1000
        want(lead >= 10, f"the first progress came {lead:.1f} s before the answer, want at least 10 s")
        ctx.notes.append(f"60 s asked, answered at {s:.1f} s (the 25 s cap), {len(prog)} progress notifications")
    elif ctx.host == "agents-sdk":
        ctx.notes.append(f"clientInfo mcp: answered at {s:.1f} s (the built-in 4,000 ms cap), under the SDK's "
                         "default 5 s read timeout")
    else:
        ctx.notes.append(f"s8-ts-sdk: answered at {s:.1f} s (its 3,000 ms [[mcp.client]] row)")
    say(f"timeout: {ctx.notes[-1]}")


def j_parallel(ctx):
    obs = [c for c in ctx.tap if c.tool == "observe"]
    want(len(obs) == 6, f"{len(obs)} observes, want 6")
    first = obs[:3]
    want(max(c.sent for c in first) < min(c.done for c in first),
         "Claude Code didn't send its three read-only observes before any answer")
    wrong = judge_steps(ctx.tap, ctx.a.s8, ctx.mark("from"))
    want(not wrong, f"steps wrong: {[(c.tool, why) for c, why in wrong]}")
    ctx.notes.append("three read-only observes ran at once; every step right")
    say("parallel: the three observes were in flight together; every step is right")


JUDGES = {"smoke": j_smoke, "unasked": j_unasked, "images": j_images, "retry": j_retry, "approval": j_approval,
          "revoke-kill": j_revoke_kill, "revoke-lease": j_revoke_lease, "timeout": j_timeout, "parallel": j_parallel}


def judge(a):
    ctx = Ctx(a)
    status, notes = "pass", []
    try:
        common(ctx)
        JUDGES[a.scenario](ctx)
    except Fail as e:
        print(f"FAIL: {a.host} {a.scenario}: {e}", file=sys.stderr)
        status = "fail"
        notes = [str(e)]
    if a.results:
        d = pathlib.Path(a.results)
        d.mkdir(parents=True, exist_ok=True)
        suffix = f"-{a.mode}" if a.mode else ""
        (d / f"{a.host}-{a.scenario}{suffix}.json").write_text(json.dumps(
            {"host": a.host, "scenario": a.scenario, "mode": a.mode, "status": status,
             "notes": ctx.notes + notes}) + "\n")
    return 0 if status == "pass" else 1


# ---------------------------------------------------------------------------------------------
# The measure

def tokens_of(blocks):
    return sum(math.ceil(b["width"] * b["height"] / 750) for b in blocks
               if b["type"] == "image" and b.get("width") and b.get("height"))


def measure(a):
    d = pathlib.Path(a.dir)
    calls, _ = driver_calls(d / f"{a.ts}.out")
    ps_calls = [c for c in calls if c.tool in ("observe", "act")]
    wrong = judge_steps(ps_calls, a.s8, a.start)
    lanes = sorted({c.args.get("run_id") for c in ps_calls})
    model = [e for e in jsonl(d / f"{a.claude}.model.jsonl") if e.get("advanced")]
    # The request of turn t + 1 holds the results of turn t's calls; turn 1 opened the session.
    turns = []
    for e in model:
        if e["turn"] and 3 <= e["turn"] <= 27:
            turns.append([b for r in e["results"] for b in r["blocks"]])
    per_turn = [tokens_of(bs) for bs in turns]
    image_turns = [bs for bs in turns if any(b["type"] == "image" for b in bs)]
    sizes = sorted({f"{b['width']}x{b['height']}" for bs in image_turns for b in bs if b["type"] == "image"})
    out = {
        "parallel": {"lanes": len(lanes), "calls": len(ps_calls), "correct": len(ps_calls) - len(wrong),
                     "correct_ratio": round((len(ps_calls) - len(wrong)) / len(ps_calls), 4) if ps_calls else 0.0,
                     "wrong": [{"lane": c.args.get("run_id"), "label": c.label, "tool": c.tool, "why": why}
                               for c, why in wrong][:50]},
        "tokens": {"turns": len(turns), "image_turns": len(image_turns),
                   "image_size": sizes[0] if len(sizes) == 1 else ",".join(sizes),
                   "claude_median_per_turn": statistics.median(per_turn) if per_turn else None,
                   "image_bytes_median": statistics.median(
                       [sum(b["bytes"] for b in bs if b["type"] == "image") for bs in image_turns]) if image_turns else None},
    }
    if out["tokens"]["claude_median_per_turn"] is not None:
        out["tokens"]["claude_median_per_turn"] = int(math.ceil(out["tokens"]["claude_median_per_turn"]))
    if out["tokens"]["image_bytes_median"] is not None:
        out["tokens"]["image_bytes_median"] = int(out["tokens"]["image_bytes_median"])
    print(json.dumps(out))
    return 0


# ---------------------------------------------------------------------------------------------
# The record

def pinned_now():
    out = {}
    claude = os.environ.get("SALSA_CLAUDE")
    try:
        v = subprocess.run([claude, "--version"], capture_output=True, text=True, timeout=60).stdout if claude else ""
    except OSError:
        v = ""
    m = re.match(r"(\S+) \(Claude Code\)", v.strip())
    out["claude_code"] = m.group(1) if m else None
    lock = json.loads((HERE / "hosts" / "package-lock.json").read_text())
    out["mcp_ts_sdk"] = lock["packages"]["node_modules/@modelcontextprotocol/sdk"]["version"]
    for key, dist in (("openai_agents", "openai-agents"), ("mcp_python", "mcp")):
        try:
            out[key] = metadata.version(dist)
        except metadata.PackageNotFoundError:
            out[key] = None
    return out


def git(*args):
    return subprocess.run(["git", "-C", str(REPO), *args], capture_output=True, text=True)


NOT_RUN_DEFAULTS = {
    "claude.ai": {"host": "claude.ai", "name": "claude.ai and Claude Desktop (remote connector)",
                  "protocol": "2026-07-28", "path": "/mcp (HTTP, OAuth)", "principal": "McpClient",
                  "tools": "all", "images": True, "status": "not_run",
                  "evidence": "not yet run on these scenarios (an earlier run on the hosted path passed: CIMD "
                              "sign-in, a shell call, a refresh after 17½ minutes)",
                  "scenarios": {s: "not_run" for s in SCENARIOS},
                  "notes": "The scenarios haven't been run on the hosted path."},
    "chatgpt": {"host": "chatgpt", "name": "ChatGPT (developer-mode connectors)", "protocol": "unverified",
                "path": "/mcp (HTTP, OAuth)", "principal": "McpClient", "tools": "shell and files first",
                "images": False, "status": "not_run",
                "evidence": "not yet run",
                "scenarios": {s: "not_run" for s in SCENARIOS},
                "notes": "Not served if it calls over MCP 2025-11-25 at /mcp."},
    "cursor": {"host": "cursor", "name": "Cursor", "protocol": "2025-11-25",
               "path": "salsa mcp (stdio), its 2025-11-25 front", "principal": "service principal", "tools": "all",
               "images": True, "status": "not_run",
               "evidence": "not yet run in Cursor itself (its MCP client is the TypeScript SDK's: the VS Code row)",
               "scenarios": {s: "not_run" for s in SCENARIOS}, "notes": "Cursor itself hasn't been run."},
    "anthropic-connector": {"host": "anthropic-connector", "name": "Anthropic MCP connector (API-side)",
                            "protocol": "2026-07-28", "path": "/mcp (HTTP, connector token)",
                            "principal": "connector token", "tools": "shell and files", "images": False,
                            "status": "not_run",
                            "evidence": "not yet run on these scenarios (an earlier run passed over 2026-07-28: a "
                                        "shell call; fs_write not offered; the next request refused after Revoke)",
                            "scenarios": {"images": "n/a", "retry": "not_run", "approval": "not_run", "revoke": "pass",
                                          "timeout": "not_run", "parallel": "n/a"},
                            "notes": "Text only: connector tokens can't be scoped to observe or act."},
    "openai-hosted-mcp": {"host": "openai-hosted-mcp", "name": "OpenAI hosted MCP (API-side)",
                          "protocol": "2025-11-25 calls", "path": "/mcp (HTTP, connector token)",
                          "principal": "connector token", "tools": "none", "images": False, "status": "not_served",
                          "evidence": "an earlier run: it lists tools over 2026-07-28 but calls them over 2025-11-25 "
                                      "(initialize, then the HTTP+SSE GET)",
                          "scenarios": {s: "not_run" for s in SCENARIOS},
                          "notes": "Not served: /mcp stays 2026-07-28 only. salsa exec serves agents with a shell of "
                                   "their own."},
}


def record(a):
    run = pathlib.Path(a.run)
    results = {}
    for f in run.glob("*.json"):
        if f.name == "measure.json":
            continue
        r = json.loads(f.read_text())
        results.setdefault(r["host"], {}).setdefault(r["scenario"], []).append(r)
    m = json.loads((run / "measure.json").read_text())
    out_path = pathlib.Path(a.out)
    old = json.loads(out_path.read_text()) if out_path.exists() else {"hosts": []}
    old_hosts = {h["host"]: h for h in old.get("hosts", [])}

    def status(host, scenario):
        names = ["revoke-kill", "revoke-lease"] if scenario == "revoke" else [scenario]
        rs = [r for n in names for r in results.get(host, {}).get(n, [])]
        if not rs or len({r["scenario"] for r in rs}) != len(names):
            return "not_run"
        return "pass" if all(r["status"] == "pass" for r in rs) else "fail"

    def notes(host):
        return "; ".join(n for sc in results.get(host, {}).values() for r in sc for n in r["notes"])

    par = "pass" if m["parallel"]["correct_ratio"] >= 0.99 and m["parallel"]["calls"] >= 300 else "fail"
    cc = {s: status("claude-code", s) for s in SCENARIOS}
    ts = {s: status("ts-sdk", s) for s in SCENARIOS}
    ts["parallel"] = par
    ag = {s: status("agents-sdk", s) for s in SCENARIOS}
    ag["parallel"] = "n/a"
    overall = lambda sc: "pass" if all(v in ("pass", "n/a") for v in sc.values()) else "fail"  # noqa: E731
    ran = {
        "claude-code": {"host": "claude-code", "name": "Claude Code (local)", "protocol": "2026-07-28",
                        "path": "salsa mcp (stdio)", "principal": "service principal", "tools": "all", "images": True,
                        "evidence": "Claude Code 2.1.308 itself (nixpkgs'), driven by a scripted model; not yet run with "
                                    "its real model",
                        "scenarios": cc, "status": overall(cc), "notes": notes("claude-code")},
        "vscode": {"host": "vscode", "name": "VS Code", "protocol": "2025-11-25",
                   "path": "salsa mcp (stdio), its 2025-11-25 front", "principal": "service principal", "tools": "all",
                   "images": True,
                   "evidence": "VS Code 1.142.0's handshake through the front (initialize from \"Visual Studio "
                               "Code\" 1.142.0, 10 tools), and the MCP TypeScript SDK 1.32.2's client for every "
                               "scenario; not yet run with Copilot",
                   "scenarios": ts, "status": overall(ts),
                   "notes": (notes("ts-sdk") + "; " if notes("ts-sdk") else "") +
                            f"step under parallel calls: {m['parallel']['correct']}/{m['parallel']['calls']} correct "
                            f"over {m['parallel']['lanes']} lanes"},
        "agents-sdk": {"host": "agents-sdk", "name": "OpenAI Agents SDK", "protocol": "2026-07-28",
                       "path": "salsa mcp (stdio), MCPServerStdio", "principal": "service principal", "tools": "all",
                       "images": True,
                       "evidence": "openai-agents 0.20.0's MCPServerStdio with Python mcp 2.2.0; not yet run with a real "
                                   "OpenAI model",
                       "scenarios": ag, "status": overall(ag), "notes": notes("agents-sdk")},
    }
    hosts = []
    for h in HOSTS:
        if h in ran:
            hosts.append(ran[h])
        else:
            hosts.append(old_hosts.get(h) or NOT_RUN_DEFAULTS[h])
    head = git("rev-parse", "HEAD").stdout.strip()
    rec = {"measured_at": head, "pinned": pinned_now(), "hosts": hosts,
           "step": {"calls": m["parallel"]["calls"], "correct_ratio": m["parallel"]["correct_ratio"]},
           "tokens": {"claude_median_per_turn": m["tokens"]["claude_median_per_turn"],
                      "image_size": m["tokens"]["image_size"]}}
    out_path.write_text(json.dumps(rec, indent=2, ensure_ascii=False) + "\n")
    print(f"wrote {out_path}")
    return 0


HOST_KEYS = {"host", "name", "protocol", "path", "principal", "tools", "images", "evidence", "scenarios", "status",
             "notes"}


def check_record(a):
    rec = json.loads(pathlib.Path(a.file).read_text())
    hosts = rec.get("hosts", [])
    want([h.get("host") for h in hosts] == HOSTS, f"hosts {[h.get('host') for h in hosts]}, want {HOSTS}")
    for h in hosts:
        want(set(h) == HOST_KEYS, f"{h['host']}: members {sorted(h)}, want {sorted(HOST_KEYS)}")
        want(set(h["scenarios"]) == set(SCENARIOS), f"{h['host']}: scenarios {sorted(h['scenarios'])}")
        want(all(v in ("pass", "fail", "not_run", "n/a") for v in h["scenarios"].values()), f"{h['host']}: scenario values")
        want(h["status"] in ("pass", "fail", "not_run", "not_served"), f"{h['host']}: status {h['status']}")
        want(isinstance(h["images"], bool), f"{h['host']}: images must be true or false")
        if h["host"] in REFERENCE:
            want(h["status"] == "pass", f"{h['host']}: status {h['status']}, want pass (the reference machine's run covers it)")
            for s, v in h["scenarios"].items():
                need = "n/a" if (h["host"] == "agents-sdk" and s == "parallel") else "pass"
                want(v == need, f"{h['host']}: {s} is {v}, want {need}")
        else:
            if h["status"] == "not_run":
                want("not yet run" in h["evidence"], f"{h['host']}: not_run doesn't say 'not yet run' in evidence")
            if h["status"] == "not_served":
                want(re.search(r"\d{4}-\d{2}-\d{2}", h["protocol"]), f"{h['host']}: not_served names no revision")
            if h["status"] == "fail":
                want(h["notes"].strip(), f"{h['host']}: fail says nothing in notes")
    vs = hosts[HOSTS.index("vscode")]
    want("VS Code 1.142.0" in vs["evidence"] and "TypeScript SDK" in vs["evidence"],
         "vscode's evidence must name VS Code 1.142.0's handshake and the TS SDK")
    ac = hosts[HOSTS.index("anthropic-connector")]
    want(ac["tools"] == "shell and files" and ac["images"] is False, "anthropic-connector: tools and images")
    want(rec["step"]["correct_ratio"] >= 0.99 and rec["step"]["calls"] >= 300, f"step {rec['step']}")
    want(rec["tokens"]["claude_median_per_turn"] <= 1259, f"tokens {rec['tokens']}")
    sha = rec.get("measured_at", "")
    want(re.fullmatch(r"[0-9a-f]{40}", sha), f"measured_at {sha!r}")
    # An ancestor of HEAD, or of the history before the repository was published (recorded_commit.py).
    want(subprocess.run([sys.executable, "-I", str(REPO / "tools/checks/recorded_commit.py"), sha],
                        capture_output=True).returncode == 0, f"measured_at {sha} isn't an ancestor of HEAD")
    now = pinned_now()
    want(rec["pinned"] == now, f"pinned {rec['pinned']}, the dev shell's {now}")
    say(f"the S8 record: 8 hosts in order; the reference machine's pass; step {rec['step']['correct_ratio']} over "
        f"{rec['step']['calls']} calls; {rec['tokens']['claude_median_per_turn']} image tokens per turn")
    return 0


def table_lines(rec):
    """The S8 record as one Markdown table, its lines."""
    lines = ["| Host | Protocol | Path | Tools | Images | Status | Evidence |", "|---|---|---|---|---|---|---|"]
    for h in rec["hosts"]:
        cells = [h["name"], h["protocol"], h["path"], h["tools"], "yes" if h["images"] else "no", h["status"],
                 h["evidence"]]
        lines.append("| " + " | ".join(str(c).replace("|", "\\|") for c in cells) + " |")
    return lines


def table(a):
    print("\n".join(table_lines(json.loads(pathlib.Path(a.file).read_text()))))
    return 0


def tap_summary(a):
    log = jsonl(a.log)
    first = next((e["msg"] for e in log if e["dir"] == "in" and isinstance(e.get("msg"), dict)
                  and "method" in e["msg"] and "id" in e["msg"]), None)
    if first is None:
        print("no request")
        return 1

    def answer(id_):
        for e in log:
            m = e.get("msg")
            if e["dir"] == "out" and isinstance(m, dict) and m.get("id") == id_ and "result" in m:
                return m["result"]
        return None

    if first["method"] == "initialize":
        p = first.get("params") or {}
        info = p.get("clientInfo") or {}
        r = answer(first["id"]) or {}
        print(f'initialize from "{info.get("name")}" {info.get("version")}, protocol {r.get("protocolVersion")}')
    else:
        meta = (first.get("params") or {}).get("_meta") or {}
        print(f"{first['method']}, protocol {meta.get('io.modelcontextprotocol/protocolVersion')}")
    lists = [e["msg"] for e in log if e["dir"] == "in" and isinstance(e.get("msg"), dict)
             and e["msg"].get("method") == "tools/list"]
    if lists:
        r = answer(lists[0]["id"]) or {}
        names = [t.get("name") for t in r.get("tools") or []]
        print(f"tools/list: {len(names)} tools ({', '.join(names)})")
    return 0


def main():
    p = argparse.ArgumentParser()
    sub = p.add_subparsers(dest="cmd", required=True)
    j = sub.add_parser("judge")
    j.add_argument("host", choices=["claude-code", "codex", "ts-sdk", "agents-sdk"])
    j.add_argument("scenario", choices=sorted(JUDGES))
    j.add_argument("--dir", required=True)
    j.add_argument("--name", required=True)
    j.add_argument("--results")
    j.add_argument("--s8")
    j.add_argument("--s8-prod", dest="s8_prod")
    j.add_argument("--mark", action="append")
    j.add_argument("--home")
    j.add_argument("--mode", choices=["url", "form", "decline"])
    m = sub.add_parser("measure")
    m.add_argument("--dir", required=True)
    m.add_argument("--ts", required=True)
    m.add_argument("--claude", required=True)
    m.add_argument("--s8", required=True)
    m.add_argument("--from", dest="start", type=int, default=1)
    r = sub.add_parser("record")
    r.add_argument("--run", required=True)
    r.add_argument("--out", required=True)
    for name in ("check-record", "table"):
        sub.add_parser(name).add_argument("file")
    sub.add_parser("tap-summary").add_argument("log")
    a = p.parse_args()
    try:
        return {"judge": judge, "measure": measure, "record": record, "check-record": check_record, "table": table,
                "tap-summary": tap_summary}[a.cmd](a)
    except Fail as e:
        print(f"FAIL: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
