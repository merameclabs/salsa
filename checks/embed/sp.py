#!/usr/bin/env python3
"""One call of the runs' operations, the events stream or a playback grant, as a service principal,
by DPoP, through the Python SDK (the embed kit's black-box checks, runs.sh, watch.sh, events.sh and
playback.sh): an embedder's backend's calls.

    python3 -I checks/embed/sp.py AGENT_FILE providers
    python3 -I checks/embed/sp.py AGENT_FILE list
    python3 -I checks/embed/sp.py AGENT_FILE create TARGET PROVIDER TASK
    python3 -I checks/embed/sp.py AGENT_FILE events RUN [AFTER]     (waits up to 2 s for one)
    python3 -I checks/embed/sp.py AGENT_FILE stop RUN
    python3 -I checks/embed/sp.py AGENT_FILE decide RUN APPROVAL confirm|decline
    python3 -I checks/embed/sp.py AGENT_FILE stream [AFTER]         (embed_events; waits up to 2 s)
    python3 -I checks/embed/sp.py AGENT_FILE stream-now [AFTER]     (embed_events, what it holds now)
    python3 -I checks/embed/sp.py AGENT_FILE record TARGET          (an agent session of one job: its recording)
    python3 -I checks/embed/sp.py AGENT_FILE playback RECORDING     (embed_playback: a grant)

`stream-now` is for a read that expects nothing new: `stream` would wait out its 2 s for it.

It prints `{"status": N, "body": …}`: 200 and the answer, or Salsa's status and error envelope's
`{code, message}`, and exits 0 either way; 2 when the call failed without an answer.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "sdk" / "python" / "src"))

from salsa_sdk import Salsa, SalsaError  # noqa: E402


def main() -> int:
    agent_file, op, *args = sys.argv[1:]
    with Salsa(agent_file) as salsa:
        api = salsa.api
        def record() -> object:
            """An agent session on TARGET that runs one job and closes: `{recording}`, the agent
            recording listed after it that wasn't before (the caller makes one at a time; two
            started in the same second list in either order, so the newest isn't enough)."""
            before = {r["id"] for r in api.recording_list(kind="agent", limit=200)["items"]}
            handle = api.session_open({"target": args[0]})["handle"]
            api.shell_run(handle, {"cmd": "printf 'PLAYED-%s\\n' OK", "login": False})
            api.session_close(handle)
            new = [r["id"] for r in api.recording_list(kind="agent", limit=200)["items"] if r["id"] not in before]
            if len(new) != 1:
                raise SystemExit(f"sp.py record: {len(new)} new agent recordings, not 1: {new}")
            return {"recording": new[0]}

        calls = {
            "providers": lambda: api.provider_list(),
            "list": lambda: api.run_list(),
            "create": lambda: api.run_create({"target": args[0], "provider": args[1], "task": args[2]}),
            "events": lambda: api.run_events(args[0], after=int(args[1]) if len(args) > 1 else None, wait_ms=2000),
            "stop": lambda: api.run_stop(args[0]),
            "decide": lambda: api.run_decide(args[0], args[1], {"decision": args[2]}),
            "stream": lambda: api.embed_events(after=int(args[0]) if args else None, wait_ms=2000),
            "stream-now": lambda: api.embed_events(after=int(args[0]) if args else None, wait_ms=0),
            "record": record,
            "playback": lambda: api.embed_playback({"recording": args[0]}),
        }
        try:
            print(json.dumps({"status": 200, "body": calls[op]()}))
        except SalsaError as e:
            if e.status is None:
                print(f"sp.py {op}: {e}", file=sys.stderr)
                return 2
            print(json.dumps({"status": e.status, "body": {"code": e.code, "message": e.message}}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
