#!/usr/bin/env python3
"""An exchange to read by eye: a dropped call and a safe retry, through `salsa mcp`.

Run it from the repository with `just dev-ssh` running:

    python3 -I checks/08-mcp-server/retry-demo.py [salsa mcp's options]

It starts `target/debug/salsa mcp` (or $SALSA_BIN) and writes the exchange's lines to its stdin
one at a time, as a person pasting them would, filling in the handle H and the job id J from
the answers. Its open_key and call_id are new on every run (demo-<time>), so a repeated run
opens a new session instead of replaying the last one. Every line it sends is printed as `>`
and every line salsa mcp writes as `<`, with the seconds since the start, so what
happened can be read off the output. It judges nothing itself; it exits 1 only when an answer
it needs doesn't come.
"""

import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

META = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "salsa/structuredContent": True, "io.modelcontextprotocol/clientCapabilities": {},
}
START = time.monotonic()


def stamp():
    return f"{time.monotonic() - START:6.1f}s"


def say(text):
    print(f"{stamp()}   {text}", flush=True)


def call(id_, name, arguments, progress=None):
    meta = dict(META, progressToken=progress) if progress else META
    return {
        "jsonrpc": "2.0",
        "id": id_,
        "method": "tools/call",
        "params": {"name": name, "arguments": arguments, "_meta": meta},
    }


def main():
    repo = Path(__file__).resolve().parents[2]
    salsa = os.environ.get("SALSA_BIN", str(repo / "target/debug/salsa"))
    proxy = subprocess.Popen(
        [salsa, "mcp", *sys.argv[1:]],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        bufsize=1,
    )
    assert proxy.stdin and proxy.stdout
    stdin, stdout = proxy.stdin, proxy.stdout
    lines = queue.Queue()
    key = f"demo-{int(time.time())}"  # wall clock: a name that differs from run to run

    def read():
        for line in stdout:
            print(f"{stamp()} < {line.rstrip()}", flush=True)
            try:
                lines.put(json.loads(line))
            except ValueError:
                pass
        lines.put(None)

    threading.Thread(target=read, daemon=True).start()

    def send(message):
        text = json.dumps(message, separators=(",", ":"))
        print(f"{stamp()} > {text}", flush=True)
        stdin.write(text + "\n")
        stdin.flush()

    def until(match, timeout, what):
        deadline = time.monotonic() + timeout
        while (left := deadline - time.monotonic()) > 0:
            try:
                message = lines.get(timeout=left)
            except queue.Empty:
                break
            if message is None:
                say(f"salsa mcp exited before {what}")
                sys.exit(1)
            if match(message):
                return message
        say(f"no {what} after {timeout} s")
        sys.exit(1)

    def answer(id_):
        message = until(lambda m: m.get("id") == id_, 60, f"answer for id {id_}")
        return message.get("result", {}).get("structuredContent") or {}

    say("(1) open a session")
    send(call(1, "session_open", {"target": "dev-ssh", "open_key": key}))
    handle = answer(1).get("handle")
    if not handle:
        say("the answer has no handle")
        sys.exit(1)

    say(f"(2) run a long job, with H = {handle}")
    run = {
        "handle": handle,
        "cmd": "echo start; sleep 20; echo done",
        "call_id": key,
        "yield_ms": 60000,
    }
    send(call(2, "shell_run", run, progress="p2"))
    for _ in range(2):
        until(
            lambda m: m.get("method") == "notifications/progress",
            10,
            "progress line",
        )

    say("(3) after two progress lines, cancel id 2; then wait 5 s")
    send({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 2}})
    time.sleep(5)

    say("(4) the call of id 2 again, with id 3")
    send(call(3, "shell_run", run, progress="p2"))
    job = answer(3).get("job")

    say(f"(5) wait for the job, J = {job}")
    send(call(4, "wait_event", {"handle": handle, "job": job, "timeout_ms": 25000}))
    answer(4)

    stdin.close()
    proxy.wait(timeout=5)


if __name__ == "__main__":
    main()
