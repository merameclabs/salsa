#!/usr/bin/env python3
"""An OpenAI Agents SDK agent drives a Salsa desktop: the computer tool
through salsa_sdk's SalsaComputer, and Salsa's shell and file tools through SalsaMCPServer.

    OPENAI_API_KEY=… python3 sdk/python/examples/openai_desktop.py --target dev-vnc \\
        --model MODEL 'Click into the terminal, type echo hello, and press Return'

A safety check the model raises holds its act until the person who directs the agent confirms it
in Salsa's page.
"""

from __future__ import annotations

import asyncio
import sys
from typing import Any

from _loop import EXIT_DONE, EXIT_TURNS, Out, main, parser
from agents import (
    Agent,
    MaxTurnsExceeded,
    OpenAIResponsesModel,
    RunHooks,
    Runner,
    set_tracing_disabled,
)
from openai import AsyncOpenAI

from salsa_sdk import Desktop, Salsa
from salsa_sdk.adapters.openai import SalsaComputer, SalsaMCPServer, computer_tool


class Turns(RunHooks[Any]):
    """Prints a line after each turn's results: its calls, and how the computer's batch went."""

    def __init__(self, out: Out, computer: SalsaComputer) -> None:
        self.out, self.computer = out, computer
        self.n, self.calls, self.left, self.desk = 0, [], 0, False

    async def on_llm_end(self, context: Any, agent: Any, response: Any) -> None:
        self.n += 1
        kinds = [(getattr(i, "type", None), getattr(i, "call_id", None)) for i in response.output]
        self.calls = [c for t, c in kinds if t in ("computer_call", "function_call")]
        self.desk = any(t == "computer_call" for t, _ in kinds)
        self.left = len(self.calls)
        if not self.calls:
            self.out.turn(self.n, [], "none")

    async def on_tool_end(self, context: Any, agent: Any, tool: Any, result: object) -> None:
        self.left -= 1
        if self.left == 0:
            self.out.turn(self.n, self.calls, self.computer.last_outcome if self.desk else "ran")


async def run(args, salsa: Salsa, desk: Desktop, out: Out) -> int:
    if args.vendor_url:
        set_tracing_disabled(True)
        client = AsyncOpenAI(base_url=args.vendor_url, max_retries=0)
        model: Any = OpenAIResponsesModel(model=args.model, openai_client=client)
    else:
        model = args.model
    tool = computer_tool(desk)
    server = SalsaMCPServer(salsa)
    await server.connect()
    agent = Agent(name="salsa-desktop", model=model, tools=[tool], mcp_servers=[server])
    first = desk.screenshot()
    task = [
        {
            "role": "user",
            "content": [
                {"type": "input_text", "text": args.task},
                {
                    "type": "input_image",
                    "image_url": f"data:{first.mime_type};base64,{first.b64()}",
                },
            ],
        }
    ]
    try:
        result = await Runner.run(
            agent, task, max_turns=args.max_turns, hooks=Turns(out, tool.computer)
        )
    except MaxTurnsExceeded:
        return EXIT_TURNS
    finally:
        await server.cleanup()
    out.done(str(result.final_output))
    return EXIT_DONE


if __name__ == "__main__":
    a = parser("An OpenAI agent drives a Salsa desktop.", model=None).parse_args()
    sys.exit(main(a, lambda *loop_args: asyncio.run(run(*loop_args))))
