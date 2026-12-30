#!/usr/bin/env python3
"""Gives an agent a task, follows it, answers it, and prints its result.

    python3 sdk/python/examples/task.py desk-1 'Which version of Firefox is installed here?'

The agent's questions and the actions the policy holds are asked here, on the terminal. A task it
answers in words alone waits for your reply too: an empty one takes the answer as the result.
"""

import sys

from salsa_sdk import Salsa, SalsaError

target, task = sys.argv[1:]
try:
    with Salsa() as salsa:
        run = salsa.start_run(task, target=target)
        result = run.result(
            on_question=lambda text: input(f"{text}\n> ") or None,
            on_confirmation=lambda text: input(f"{text}\nLet it? [y/N] ") == "y",
            on_event=lambda event: print(f"  {event['kind']}: {event['text']}"),
        )
        print(result)
except SalsaError as e:
    sys.exit(str(e))
