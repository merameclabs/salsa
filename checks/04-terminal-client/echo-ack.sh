#!/usr/bin/env bash
# Gate 04 (black box): echo acknowledgements. The probe numbers its input and the controller's
# diffs acknowledge each input 50 ms or more after the server wrote it (in a diff of its own
# after 50 ms, or 250 ms for a key the page predicts, when no other carries it), also at a
# no-echo prompt where the screen doesn't change. Acks never go backwards, a viewer never gets one, and unnumbered
# input gets none.
set -euo pipefail
source "$REPO_ROOT/checks/03-terminal-fidelity/lib.sh"
trap cleanup EXIT

out="$GATE_TMP/echo-ack"
mkdir -p "$out/numbered" "$out/plain"
start_env

python3 - "$out" <<'PY'
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])


def write(path, steps):
    with open(path, "w") as f:
        for s in steps:
            f.write(json.dumps(s) + "\n")


quiet = {"quiet_ms": 300}
write(out / "numbered.jsonl", [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"join": "viewer"},
    {"numbered": True},
    {"type": "a"},                                                       # 1: echoed
    quiet,
    {"key": {"key": "Backspace", "code": "Backspace", "mods": 0}},       # 2
    quiet,
    {"type": "read -rs pw\r"},                                           # 3-14
    quiet,
    {"type": "z"},                                                       # 15: not echoed
    quiet,
    {"type": "\r"},                                                      # 16
    {"wait_prompt": True},
    {"paste": "q"},                                                      # 17
    quiet,
])
# The marker is computed by the shell, so the typed line never matches it.
write(out / "plain.jsonl", [
    {"wait_prompt": True, "timeout_ms": 15000},
    {"type": "echo h$((1))i\r"},
    {"wait": "h1i"},
    quiet,
])
PY

run_script "$out/numbered.jsonl" "$out/numbered" 80x24
run_script "$out/plain.jsonl" "$out/plain" 80x24

python3 - "$out" <<'PY'
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
N = 17
problems = []


def events(path):
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]


ev = events(out / "numbered" / "events.jsonl")
sent = {e["input_seq"]: e["t_ms"] for e in ev if e.get("type") == "Sent"}
if sorted(sent) != list(range(1, N + 1)):
    problems.append(f"the probe logged input_seq {sorted(sent)}, not 1..{N}")
acks = [(e["t_ms"], e["echo_ack"]) for e in ev if e.get("type") == "Diff" and "echo_ack" in e]
if not acks:
    problems.append("no controller Diff carried echo_ack")
for (_, a), (_, b) in zip(acks, acks[1:]):
    if b < a:
        problems.append(f"echo_ack went backwards: {a} then {b}")
        break
if acks and acks[-1][1] != N:
    problems.append(f"the last echo_ack was {acks[-1][1]}, not {N}")
for n, t_sent in sorted(sent.items()):
    first = next((t for t, a in acks if a >= n), None)
    if first is None:
        problems.append(f"input {n} was never acknowledged")
    elif not 50 <= first - t_sent <= 1000:
        problems.append(f"input {n} was first acknowledged {first - t_sent:.1f} ms after it was sent; "
                        "want 50 ms to 1 s")

viewer = events(out / "numbered" / "viewer.events.jsonl")
if not any(e.get("type") == "Diff" for e in viewer):
    problems.append("the viewer received no diff")
if any("echo_ack" in e for e in viewer if e.get("type") == "Diff"):
    problems.append("a viewer's Diff carried echo_ack")

plain = events(out / "plain" / "events.jsonl")
if any(e.get("type") == "Sent" for e in plain):
    problems.append("the unnumbered script logged Sent events")
if any("echo_ack" in e for e in plain if e.get("type") == "Diff"):
    problems.append("a Diff carried echo_ack although no input was numbered")

if problems:
    sys.exit("FAIL: " + "\n  ".join(problems))
print(f"ok: {N} numbered inputs acknowledged 50 ms to 1 s after they were sent; none to the viewer "
      "or for unnumbered input")
PY
