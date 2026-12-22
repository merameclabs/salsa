#!/usr/bin/env python3
"""Gate 48's assertions for loops.sh. Run with `python3 -I`.

    loops.py MODE --vlog F --out F --events F --from N [--held N] --screen WxH --image WxH

- `--vlog`: the fake vendor's log (vendor.py: one request a line, PNGs as `png:WxH:SHA`).
- `--out`: the example's `--json` output.
- `--events`: gate 30's fake desktop's input log; `--from N` skips its first N lines (before the
  run), and `--held N` marks the line count while the turn was held (a pause or an approval):
  nothing may be pressed before it.

Modes: claude-toolset, claude-20251124, lease, openai, gemini, openai-confirm, openai-decline,
openai-paused, gemini-confirm, gemini-decline, gemini-paused (confirmed while the session was
paused, then handed back: nothing ran, so nothing is acknowledged). Prints `ok: …` lines, or `FAIL: …` and exits 1.
"""

import argparse
import json
import re
import sys

PNG = re.compile(r"^png:(\d+)x(\d+):[0-9a-f]{16}$")
TYPED = [0x73, 0x61, 0x6C, 0x73, 0x61, 0xFF0D]  # s a l s a Return
NOT_RUN_LEASE = "Not run: a person took control of the desktop or paused it, and has handed it back."
HALT = "Not executed: an earlier computer action in this turn failed."
MCP_TOOLS = ["fs_read", "fs_write", "session_close", "session_open", "shell_run", "shell_write", "wait_event"]


class Fail(Exception):
    pass


def want(cond, msg):
    if not cond:
        raise Fail(msg)


def ok(msg):
    print(f"ok: {msg}")


def short(v, n=400):
    s = v if isinstance(v, str) else json.dumps(v)
    return s if len(s) <= n else s[:n] + "…"


def lines(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def size(text):
    m = PNG.match(text) if isinstance(text, str) else None
    return (int(m.group(1)), int(m.group(2))) if m else None


def wh(s):
    w, _, h = s.partition("x")
    return int(w), int(h)


class Run:
    def __init__(self, a):
        self.reqs = lines(a.vlog)
        self.out = lines(a.out)
        events = lines(a.events)
        self.events = events[a.from_:]
        self.held = None if a.held is None else a.held - a.from_
        self.screen = wh(a.screen)
        self.image = wh(a.image)

    def point(self, x, y, space="image"):
        sw, sh = self.screen
        if space == "norm1000":
            return x * sw / 1000, y * sh / 1000
        iw, ih = self.image
        return x * sw / iw, y * sh / ih

    def opened(self):
        want(any("opened" in o and re.fullmatch(r"sh-[0-9a-f]{24}", o["opened"] or "") for o in self.out),
             f"the example printed no {{\"opened\": HANDLE}} line: {short(self.out)}")

    def done(self):
        want(self.out and self.out[-1].get("done") is True, f"the example's last line isn't done: {short(self.out[-3:])}")

    def turn(self, n):
        t = [o for o in self.out if o.get("turn") == n]
        want(len(t) == 1, f"the example printed {len(t)} lines for turn {n}: {short(self.out)}")
        return t[0]

    def requests(self, n):
        refused = [q for q in self.reqs if q.get("refused")]
        want(not refused, f"the vendor refused a request as the API would: {short([q['refused'] for q in refused])}")
        want(len(self.reqs) == n, f"the vendor got {len(self.reqs)} requests, want {n}: {short([r['path'] for r in self.reqs])}")

    def typed_at(self, x, y, space="image", after=0):
        """One press of button 1 at the point (±2 px) after `after` events, then exactly TYPED."""
        ev = self.events[after:]
        presses = [i for i, e in enumerate(ev) if e.get("type") == "pointer" and e.get("buttons", 0) & 1]
        want(presses, f"no button press reached the desktop: {short(ev[-10:])}")
        first = ev[presses[0]]
        px, py = self.point(x, y, space)
        want(abs(first["x"] - px) <= 2 and abs(first["y"] - py) <= 2,
             f"the press landed at ({first['x']}, {first['y']}), want ({px:.0f}, {py:.0f}) ± 2")
        downs = [e["keysym"] for e in ev[presses[0]:] if e.get("type") == "key" and e.get("down")]
        want(downs == TYPED, f"the keys pressed after the click were {[hex(k) for k in downs]}, want s a l s a Return")
        ok(f"the click landed at ({first['x']}, {first['y']}) and salsa and Return were typed after it")

    def nothing_before_held(self):
        if self.held is None:
            return
        early = [e for e in self.events[: self.held] if (e.get("type") == "pointer" and e.get("buttons", 0) & 1)
                 or (e.get("type") == "key" and e.get("down"))]
        want(not early, f"input reached the desktop while the turn was held: {short(early)}")
        ok("nothing reached the desktop while the turn was held")

    def nothing_at_all(self):
        pressed = [e for e in self.events if (e.get("type") == "pointer" and e.get("buttons", 0) & 1)
                   or (e.get("type") == "key" and e.get("down"))]
        want(not pressed, f"input reached the desktop: {short(pressed)}")
        ok("nothing reached the desktop")


def claude(r, mode):
    toolset = mode == "claude-toolset"
    r.requests(2)
    q0, q1 = r.reqs[0]["body"], r.reqs[1]["body"]
    want(r.reqs[0]["path"].startswith("/v1/messages"), f"path {r.reqs[0]['path']}")
    betas = r.reqs[0]["headers"].get("anthropic-beta", "")
    want("context-management-2025-06-27" in betas, f"anthropic-beta is {betas!r}")
    if toolset:
        want(q0.get("tools") == [{"type": "computer_toolset_20260801"}], f"tools {short(q0.get('tools'))}")
        want("computer-use-2025-11-24" not in betas, f"the toolset was sent with {betas!r}")
    else:
        want(q0.get("tools") == [{"type": "computer_20251124", "name": "computer", "display_width_px": r.image[0],
                                  "display_height_px": r.image[1], "enable_zoom": True}], f"tools {short(q0.get('tools'))}")
        want("computer-use-2025-11-24" in betas, f"anthropic-beta is {betas!r}")
    edits = (q0.get("context_management") or {}).get("edits")
    want(edits == [{"type": "clear_tool_uses_20250919", "trigger": {"type": "input_tokens", "value": 100000},
                    "keep": {"type": "tool_uses", "value": 3}, "clear_at_least": {"type": "input_tokens", "value": 20000}}],
         f"context_management {short(edits)}")
    ok("the tool, the betas and server-side clearing")
    first = q0["messages"][0]
    want(first["role"] == "user", "the first message isn't the user's")
    imgs = [size(b.get("source", {}).get("data")) for b in first["content"] if isinstance(b, dict) and b.get("type") == "image"]
    want(len(imgs) == 1 and imgs[0] and max(imgs[0]) <= 2000, f"the first message's image: {short(first)}")
    want(any(b.get("type") == "text" for b in first["content"] if isinstance(b, dict)), "the first message has no task text")
    w, h = imgs[0] or (0, 0)
    ok(f"the first message has the task and a {w}x{h} screenshot")
    n0 = len(q0["messages"])
    want(q1["messages"][:n0] == q0["messages"], "the second request's history doesn't start with the first's: a message changed")
    want(len(q1["messages"]) == n0 + 2, f"the second request has {len(q1['messages'])} messages, want {n0 + 2}")
    calls = [b for b in q1["messages"][n0]["content"] if b.get("type") == "tool_use"]
    results = q1["messages"][n0 + 1]["content"]
    want([x.get("tool_use_id") for x in results] == [c["id"] for c in calls],
         f"results {short([x.get('tool_use_id') for x in results])} don't answer calls {short([c['id'] for c in calls])} in order")
    for res, call in zip(results, calls):
        want(res.get("type") == "tool_result" and not res.get("is_error"), f"result for {call['id']}: {short(res)}")
        if toolset:
            want(res.get("toolset_name") == "computer", f"result for {call['id']} lacks toolset_name: {short(res)}")
        else:
            want("toolset_name" not in res, f"the older tool's result carries toolset_name: {short(res)}")
    last = results[-1]["content"]
    shots = [size(b.get("source", {}).get("data")) for b in last if b.get("type") == "image"]
    want(shots and shots[0] == r.image, f"the screenshot's result: {short(last)}")
    for res in results[:-1]:
        texts = [b.get("text") for b in res["content"] if b.get("type") == "text"] if isinstance(res["content"], list) else [res["content"]]
        want("OK" in texts, f"an action's result isn't OK: {short(res)}")
    ok("every call has its result, in order, OK and the screenshot")
    r.opened()
    want(r.turn(1)["outcome"] == "ran", f"turn 1: {short(r.turn(1))}")
    r.done()
    r.typed_at(683, 384)


def lease(r):
    r.requests(3)
    q1 = r.reqs[1]["body"]
    content = q1["messages"][-1]["content"]
    results = [b for b in content if b.get("type") == "tool_result"]
    want(content[:4] == results and len(results) == 4 and all(x.get("is_error") for x in results),
         f"the held turn's results: {short(content)}")
    for res in results:
        want(res.get("toolset_name") == "computer", f"a result lacks toolset_name: {short(res)}")
        text = " ".join(b.get("text", "") for b in res["content"] if b.get("type") == "text")
        want(text.startswith(NOT_RUN_LEASE), f"a held result says {text!r}")
    for res in results:
        want(all(b.get("type") == "text" for b in res["content"]), f"an errored result holds more than text: {short(res)}")
    after = content[4:]
    want(len(after) == 1 and after[0].get("type") == "image" and size(after[0]["source"]["data"]) == r.image,
         f"the held turn's screen doesn't follow its results: {short(after)}")
    ok("the held turn's results all say not run, in text alone, with the screen after them")
    want(any(o.get("waiting") == "lease" and o.get("code") == "paused" for o in r.out), "the example never said it waits")
    want(r.turn(1)["outcome"] == "lease_returned" and r.turn(2)["outcome"] == "ran", f"turns: {short(r.out)}")
    r.done()
    r.nothing_before_held()
    r.typed_at(683, 384, after=r.held)


def openai(r):
    r.requests(4)
    q = [x["body"] for x in r.reqs]
    want(all(x["path"] == "/v1/responses" for x in r.reqs), f"paths {short([x['path'] for x in r.reqs])}")
    tools = q[0]["tools"]
    want([t["type"] for t in tools].count("computer") == 1, f"tools {short(tools)}")
    names = sorted(t.get("name") for t in tools if t["type"] == "function")
    want(names == MCP_TOOLS, f"the function tools are {names}, want {MCP_TOOLS}")
    ok("the computer tool and exactly Salsa's seven shell and file tools")

    def output(body, call_id, kind):
        items = [i for i in body["input"] if i.get("type") == kind and i.get("call_id") == call_id]
        want(len(items) == 1, f"no {kind} for {call_id} in {short([i.get('type') for i in body['input']])}")
        return items[0]

    want("handle=sh-" in json.dumps(output(q[1], "call_f1", "function_call_output")["output"]),
         "session_open's output has no handle=")
    want("salsa-mcp" in json.dumps(output(q[2], "call_f2", "function_call_output")["output"]),
         "shell_run's output has no salsa-mcp")
    ok("session_open and shell_run went through SalsaMCPServer")
    shot = output(q[3], "call_c3", "computer_call_output")
    want(size(shot["output"].get("image_url", "").removeprefix("data:image/png;base64,")) == r.image
         or size(shot["output"].get("image_url", "")) == r.image, f"the computer_call_output: {short(shot)}")
    want(not shot.get("acknowledged_safety_checks"), f"checks acknowledged without any: {short(shot)}")
    ok("the computer call's screenshot went back")
    r.done()
    r.typed_at(683, 384)


def gemini(r):
    r.requests(2)
    q0, q1 = r.reqs[0]["body"], r.reqs[1]["body"]
    want(r.reqs[0]["path"].endswith("/interactions"), f"path {r.reqs[0]['path']}")
    want(q0.get("tools") == [{"type": "computer_use", "environment": "desktop"}], f"tools {short(q0.get('tools'))}")
    first = []
    for item in q0["input"]:  # the SDK wraps a list of parts in a user_input item
        first.extend(item.get("content") or [] if item.get("type") == "user_input" else [item])
    want(any(i.get("type") == "text" for i in first) and any(size(i.get("data")) == r.image for i in first if i.get("type") == "image"),
         f"the first input: {short(q0['input'])}")
    ok("the desktop environment, the task and the first screenshot")
    want(q1.get("previous_interaction_id") == "int_1", f"previous_interaction_id {q1.get('previous_interaction_id')!r}")
    results = q1["input"]
    want([(x.get("type"), x.get("call_id"), x.get("name")) for x in results]
         == [("function_result", "fc_1", "click"), ("function_result", "fc_2", "type")], f"results {short(results)}")
    for res in results:
        want(not res.get("is_error"), f"an error result: {short(res)}")
        parts = res["result"]
        want(any(p.get("type") == "text" for p in parts) and any(size(p.get("data")) == r.image for p in parts if p.get("type") == "image"),
             f"a result without its text or screen: {short(res)}")
    ok("each call's function_result has its call_id, text and the screen")
    r.done()
    r.typed_at(500, 500, space="norm1000")


def confirm(r, mode):
    vendor, decision = mode.split("-")
    want(any(o.get("waiting") == "approval" and re.fullmatch(r"ap-[0-9a-f]{24}", o.get("id") or "") for o in r.out),
         f"the example never said it waits for approval: {short(r.out)}")
    r.nothing_before_held()
    if decision == "paused":
        want(any(o.get("waiting") == "lease" and o.get("code") == "paused" for o in r.out),
             f"the example never said it waits for the hand-back: {short(r.out)}")
        r.nothing_at_all()
        if vendor == "openai":
            # The Agents SDK would attach its acknowledgement to the call's output: none is sent.
            r.requests(1)
            want(any((o.get("error") or {}).get("code") == "not_run" for o in r.out), f"no not_run: {short(r.out)}")
            ok("the run ended unacknowledged: OpenAI got no computer_call_output")
        else:
            r.requests(2)
            results = r.reqs[1]["body"]["input"]
            for res in results:
                texts = [json.loads(p["text"]) for p in res["result"] if p.get("type") == "text"]
                want(res.get("is_error") and texts and (texts[0].get("error") or "").startswith(NOT_RUN_LEASE),
                     f"a result of the step that didn't run: {short(res)}")
                want(not any(t.get("safety_acknowledgement") for t in texts), f"acknowledged: {short(res)}")
            ok("every call says not run, and nothing is acknowledged")
            r.done()
        return
    if decision == "decline":
        r.requests(1)
        want(any((o.get("error") or {}).get("code") == "policy_denied" for o in r.out), f"no policy_denied: {short(r.out)}")
        r.nothing_at_all()
        return
    r.requests(2)
    q1 = r.reqs[1]["body"]
    if vendor == "openai":
        out = [i for i in q1["input"] if i.get("type") == "computer_call_output"]
        want(len(out) == 1, f"computer_call_output: {short(q1['input'])}")
        acks = out[0].get("acknowledged_safety_checks") or []
        want([a.get("id") for a in acks] == ["cu_sc_1"] and acks[0].get("code") == "malicious_instructions",
             f"acknowledged_safety_checks {short(acks)}")
        ok("the check was acknowledged after the confirmation")
        r.typed_at(200, 150, after=r.held)
    else:
        res = {x["call_id"]: x for x in q1["input"]}
        texts = {k: [json.loads(p["text"]) for p in v["result"] if p.get("type") == "text"] for k, v in res.items()}
        want(texts.get("fc_1") == [{"safety_acknowledgement": True}], f"fc_1's text {short(texts.get('fc_1'))}")
        want(texts.get("fc_2") == [{}], f"fc_2's text {short(texts.get('fc_2'))}")
        ok("the confirmed call's result says safety_acknowledgement")
        r.typed_at(500, 500, space="norm1000", after=r.held)
    r.done()


def main():
    p = argparse.ArgumentParser()
    p.add_argument("mode")
    p.add_argument("--vlog", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--events", required=True)
    p.add_argument("--from", dest="from_", type=int, required=True)
    p.add_argument("--held", type=int)
    p.add_argument("--screen", required=True)
    p.add_argument("--image", required=True)
    a = p.parse_args()
    try:
        r = Run(a)
        if a.mode in ("claude-toolset", "claude-20251124"):
            claude(r, a.mode)
        elif a.mode == "lease":
            lease(r)
        elif a.mode == "openai":
            openai(r)
        elif a.mode == "gemini":
            gemini(r)
        elif a.mode in ("openai-confirm", "openai-decline", "openai-paused", "gemini-confirm",
                        "gemini-decline", "gemini-paused"):
            confirm(r, a.mode)
        else:
            raise Fail(f"unknown mode {a.mode}")
    except Fail as e:
        print(f"FAIL: {a.mode}: {e}")
        return 1
    except (KeyError, IndexError, TypeError, ValueError, AttributeError) as e:
        print(f"FAIL: {a.mode}: unexpected shape: {type(e).__name__}: {e}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
