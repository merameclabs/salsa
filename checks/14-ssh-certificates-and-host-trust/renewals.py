"""Checks one session's certificates in `ssh certificate issued` lines (loglines.py's JSON lines, on
stdin) against the renewal schedule, for a certificate lifetime of TTL seconds:

    renewals.py SESSION KIND TTL MIN_RENEWALS

- The first line is `renewal=false`, the rest `renewal=true`, at least MIN_RENEWALS of them.
- Each renewal comes TTL/3 after the last, within [TTL/3 − 1.1, TTL/3 + 1.5] s (signing times are
  whole seconds), and before the last one's `valid_before`.
- Each is valid for TTL seconds from when it was logged, within [TTL − 1, TTL + 1.5].
- Every serial differs, every `key` is the same, and every `kind` is KIND.
Prints a summary, and exits 1 with the reason on the first failure.
"""

import datetime
import json
import sys

session, kind, ttl, least = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
lines = sorted((json.loads(l) for l in sys.stdin if l.strip()), key=lambda l: l["t"])
lines = [l for l in lines if l.get("session") == session]


def bad(msg: str) -> None:
    sys.exit(f"FAIL: session {session}: {msg}. Its lines: {json.dumps(lines)}")


def before(l: dict) -> float:
    return datetime.datetime.strptime(l["valid_before"], "%Y-%m-%dT%H:%M:%SZ").replace(
        tzinfo=datetime.timezone.utc).timestamp()


if not lines:
    bad("no 'ssh certificate issued' line")
if lines[0]["renewal"] is not False or any(l["renewal"] is not True for l in lines[1:]):
    bad("want renewal=false on the first line only")
if len(lines) - 1 < least:
    bad(f"{len(lines) - 1} renewals, want at least {least}")
if len({l["serial"] for l in lines}) != len(lines):
    bad("a serial repeats")
if len({l["key"] for l in lines}) != 1:
    bad("the session key changed")
if any(l["kind"] != kind for l in lines):
    bad(f"a line's kind isn't {kind}")
third = ttl / 3
for a, b in zip(lines, lines[1:]):
    gap = b["t"] - a["t"]
    if not third - 1.1 <= gap <= third + 1.5:
        bad(f"a renewal came {gap:.2f} s after the last, want {third - 1.1:.1f}–{third + 1.5:.1f} s")
    if b["t"] >= before(a):
        bad(f"a renewal at {b['t']:.2f} came after the last certificate's valid_before {a['valid_before']}")
for l in lines:
    life = before(l) - l["t"]
    if not ttl - 1 <= life <= ttl + 1.5:
        bad(f"a certificate is valid for {life:.2f} s after it was logged, want {ttl - 1}–{ttl + 1.5} s")
print(f"session {session}: {len(lines) - 1} renewals, every {third:.1f} s, each before the last expired")
