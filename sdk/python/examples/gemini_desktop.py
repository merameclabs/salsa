#!/usr/bin/env python3
"""Gemini drives a Salsa desktop: the Interactions API's computer_use tool,
desktop environment, through salsa_sdk's GeminiComputer.

    GEMINI_API_KEY=… python3 sdk/python/examples/gemini_desktop.py --target dev-vnc \\
        'Click into the terminal, type echo hello, and press Return'

A call the model marks require_confirmation holds its act until the person who directs the agent
confirms it in Salsa's page.
"""

from __future__ import annotations

import sys

from _loop import EXIT_DONE, EXIT_TURNS, Out, main, parser
from google import genai

from salsa_sdk import Desktop, Salsa
from salsa_sdk.adapters.gemini import GeminiComputer


def loop(args, salsa: Salsa, desk: Desktop, out: Out) -> int:
    options = {"base_url": args.vendor_url, "retry_options": {"attempts": 1}}
    client = genai.Client(http_options=options if args.vendor_url else None)
    gc = GeminiComputer(desk)
    request = {"model": args.model, "input": gc.first_input(args.task), "tools": [gc.tool()]}
    for turn in range(1, args.max_turns + 1):
        interaction = client.interactions.create(**request)
        results = gc.run(interaction.steps)
        out.turn(turn, [r["call_id"] for r in results], gc.last_outcome)
        if not results:
            texts = [
                c.text
                for s in interaction.steps or []
                if s.type == "model_output"
                for c in s.content or []
                if getattr(c, "type", None) == "text"
            ]
            out.done(" ".join(texts))
            return EXIT_DONE
        request["input"] = results
        request["previous_interaction_id"] = interaction.id
    return EXIT_TURNS


if __name__ == "__main__":
    a = parser("Gemini drives a Salsa desktop.", model="gemini-4-hydrogen").parse_args()
    sys.exit(main(a, loop))
