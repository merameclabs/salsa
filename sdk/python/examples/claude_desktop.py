#!/usr/bin/env python3
"""Claude drives a Salsa desktop: the Messages API's computer toolset (or
the older computer_20251124 tool) through salsa_sdk's ClaudeComputer.

    ANTHROPIC_API_KEY=… python3 sdk/python/examples/claude_desktop.py --target dev-vnc \\
        'Click into the terminal, type echo hello, and press Return'

The person who directs the agent watches the session in Salsa's page, and can pause it, take it
over and hand it back. The history only grows: old screenshots are cleared by the API
(context_management), never pruned here.
"""

from __future__ import annotations

import sys

import anthropic
from _loop import EXIT_DONE, EXIT_TURNS, Out, main, parser

from salsa_sdk import Desktop, Salsa
from salsa_sdk.adapters.anthropic import ClaudeComputer


def loop(args, salsa: Salsa, desk: Desktop, out: Out) -> int:
    kw = {"base_url": args.vendor_url, "max_retries": 0} if args.vendor_url else {}
    client = anthropic.Anthropic(**kw)
    cc = ClaudeComputer(desk, tool=args.tool)
    task = {"type": "text", "text": args.task}
    messages = [{"role": "user", "content": [task, cc.first_screenshot()]}]
    for turn in range(1, args.max_turns + 1):
        m = client.beta.messages.create(
            model=args.model, max_tokens=16000, messages=messages, **cc.params()
        )
        messages.append({"role": "assistant", "content": m.content})
        results = cc.run(m.content)
        calls = [r["tool_use_id"] for r in results if r["type"] == "tool_result"]
        out.turn(turn, calls, cc.last_outcome)
        if not results:
            out.done(" ".join(b.text for b in m.content if b.type == "text"))
            return EXIT_DONE
        messages.append({"role": "user", "content": results})
    return EXIT_TURNS


if __name__ == "__main__":
    a = parser("Claude drives a Salsa desktop.", model="claude-opus-5-5", tool=True).parse_args()
    sys.exit(main(a, loop))
