#!/usr/bin/env python3
"""Gate 48's measure, run by perf.sh with PYTHONPATH at
sdk/python/src: for each adapter, one desktop session (image 1366x768), WARMUP turns, then TURNS
turns of one click and a screenshot at points that move across the screen. A turn's overhead is its
wall time less the time the SDK spent inside HTTP requests to Salsa (`Salsa.http_seconds`). Prints
{"claude": {"p50", "p95", "n"}, "openai": …, "gemini": …, "samples"} in ms on stdout.
"""

import argparse
import json
import math
import sys
import time

from salsa_sdk import Salsa
from salsa_sdk.adapters.anthropic import ClaudeComputer
from salsa_sdk.adapters.gemini import GeminiComputer
from salsa_sdk.adapters.openai import SalsaComputer


def q(xs, p):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, max(0, math.ceil(p * len(xs)) - 1))]


def point(i):
    return 100 + (i * 97) % 1100, 100 + (i * 61) % 560


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--agent-file", required=True)
    a.add_argument("--target", required=True)
    a.add_argument("--warmup", type=int, default=3)
    a.add_argument("--turns", type=int, default=30)
    args = a.parse_args()
    salsa = Salsa(args.agent_file)
    out = {}
    for name in ("claude", "openai", "gemini"):
        # wall clock: an open_key that differs from run to run
        desk = salsa.open_desktop(args.target, image=(1366, 768), open_key=f"perf48-{name}-{time.time_ns()}")
        if name == "claude":
            cc = ClaudeComputer(desk)

            def turn(i):
                x, y = point(i)
                cc.run([{"type": "tool_use", "id": f"toolu_p{i}a", "name": "left_click", "toolset_name": "computer",
                         "input": {"coordinate": [x, y]}},
                        {"type": "tool_use", "id": f"toolu_p{i}b", "name": "screenshot", "toolset_name": "computer",
                         "input": {}}])
        elif name == "openai":
            comp = SalsaComputer(desk)

            def turn(i):
                x, y = point(i)
                comp.click(x, y, "left")
                comp.screenshot()
        else:
            gc = GeminiComputer(desk)

            def turn(i):
                x, y = point(i)
                gc.run([{"type": "function_call", "id": f"fc_p{i}", "name": "click",
                         "arguments": {"x": x * 1000 // 1366, "y": y * 1000 // 768}}])
        samples = []
        for i in range(args.warmup + args.turns):
            t0, h0 = time.perf_counter(), salsa.http_seconds
            turn(i)
            overhead = (time.perf_counter() - t0) - (salsa.http_seconds - h0)
            if i >= args.warmup:
                samples.append(overhead * 1000)
        desk.close()
        out[name] = {"p50": round(q(samples, 0.5), 2), "p95": round(q(samples, 0.95), 2), "n": len(samples)}
        print(f"{name}: {out[name]}", file=sys.stderr)
    out["samples"] = min(v["n"] for v in out.values())
    salsa.close()
    print(json.dumps(out))
    return 0


if __name__ == "__main__":
    sys.exit(main())
