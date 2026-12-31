#!/usr/bin/env python3
"""A small MCP client for the clip agents-mcp (tools/clips/scenes/agents-mcp.mjs): it starts
`salsa mcp` (Salsa's MCP server over stdio), lists its tools, opens a desktop target and approves
the returns of desk/returns.html that need no manager, one tool call at a time, printing each
call and what came back. When a person takes the desktop over it waits for them to hand it back
(`wait_event`), looks again and goes on.

    mcp-client.py [--go FILE] [--pace S] [--progress FILE] TARGET -- SALSA MCP-ARGS...

`--go FILE` waits for FILE once its session is open, `--pace S` rests S seconds after each answer, and
`--progress FILE` gets a line for each return approved (the scene times the person's part by it).

It is a script, not a model: where it clicks is written below. Everything it does goes through
the same MCP tools a model's client calls. The standard library only.
"""

import json
import os
import subprocess
import sys
import time

# Where the page's rows and its Approve button are, on the clip's desktop (the scene checks them).
ROWS = [("R-2207", 195), ("R-2209", 291), ("R-2210", 339), ("R-2211", 387), ("R-2212", 436), ("R-2213", 484)]
ROW_X = int(os.environ.get("CLIP_ROW_X", "260"))
APPROVE = (int(os.environ.get("CLIP_APPROVE_X", "166")), 352)

DIM, BOLD, GREEN, AMBER, OFF = "\033[38;5;110m", "\033[1m", "\033[32m", "\033[1;33m", "\033[0m"


def say(text=""):
    sys.stdout.write(text + "\n")
    sys.stdout.flush()


class Client:
    def __init__(self, argv):
        self.proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.next = 0

    def send(self, method, params=None, notify=False):
        msg = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        if not notify:
            self.next += 1
            msg["id"] = self.next
        self.proc.stdin.write(json.dumps(msg) + "\n")
        self.proc.stdin.flush()
        if notify:
            return None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise SystemExit("salsa mcp ended")
            answer = json.loads(line)
            if answer.get("id") == self.next:
                return answer

    def call(self, tool, args):
        """One tools/call: (its structured answer, None), or (None, the error's code)."""
        answer = self.send("tools/call", {"name": tool, "arguments": args})
        if "error" in answer:
            data = answer["error"].get("data") or {}
            return None, data.get("code") or answer["error"].get("message", "error")
        result = answer["result"]
        text = " ".join(part["text"] for part in result.get("content", []) if part.get("type") == "text")
        if result.get("isError"):
            return None, text
        # Salsa answers in words: `handle=sh-… target=back-office … frame=3`.
        return dict(word.split("=", 1) for word in text.split() if "=" in word), None


def main():
    args = sys.argv[1:]
    go, pace, progress = None, 1.0, None
    while args and args[0] in ("--go", "--pace", "--progress"):
        if args[0] == "--go":
            go = args[1]
        elif args[0] == "--progress":
            progress = args[1]
        else:
            pace = float(args[1])
        args = args[2:]
    target, server = args[0], args[args.index("--") + 1:]
    say(f"{BOLD}MCP client{OFF} {DIM}(a script, no model){OFF}")
    say("> salsa mcp")
    c = Client(server)
    info = c.send("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "clip-client", "version": "1"}})["result"]
    c.send("notifications/initialized", notify=True)
    tools = c.send("tools/list")["result"]["tools"]
    say(f"{GREEN}<{OFF} {info['serverInfo']['name']} {info['serverInfo']['version']}, {len(tools)} tools")

    say(f"> session_open {target}")
    opened, err = c.call("session_open", {"target": target, "open_key": f"clip-{os.getpid()}"})
    if err:
        raise SystemExit(f"session_open: {err}")
    handle = opened["handle"]
    say(f"{GREEN}<{OFF} a desktop, {handle[:9]}…")
    while go and not os.path.exists(go):
        time.sleep(0.05)

    def act(label, x, y):
        """Clicks there. False when a person holds the desktop: then it has waited for them to
        hand it back, and looked at the screen again."""
        time.sleep(pace)
        sys.stdout.write(f"> act click {x},{y}  {DIM}{label}{OFF}")
        sys.stdout.flush()
        _, err = c.call("act", {"handle": handle, "actions": [{"type": "click", "x": x, "y": y}], "space": "screen", "call_id": f"c{c.next}"})
        if err is None:
            say(f"  {GREEN}ok{OFF}")
            return True
        code = next((c for c in ("control_revoked", "paused") if c in err), None)
        say(f"\n{AMBER}< {code or err[:80]}{OFF}")
        if code is None:
            time.sleep(3600)
        say(f"> wait_event  {DIM}a person has it{OFF}")
        while True:
            event, werr = c.call("wait_event", {"handle": handle, "timeout_ms": 25000})
            if werr is None and event.get("event") == "lease_returned" and event.get("lease") == "agent":
                break
            time.sleep(0.3)
        say(f"{GREEN}<{OFF} lease_returned")
        say("> observe")
        c.call("observe", {"handle": handle})
        say(f"{GREEN}<{OFF} the screen")
        return False

    for name, y in ROWS:
        # A return is two clicks; after a person's turn it starts again from the list.
        while not (act(name, ROW_X, y) and act("Approve", *APPROVE)):
            pass
        if progress:
            with open(progress, "a", encoding="utf-8") as f:
                f.write(name + "\n")
    say("> session_close")
    c.call("session_close", {"handle": handle})
    say(f"{GREEN}<{OFF} closed. Six returns approved.")
    time.sleep(3600)


if __name__ == "__main__":
    main()
