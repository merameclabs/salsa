#!/usr/bin/env python3
"""Runs the browser suite's command, passes on its output, and ends when the command does.

    python3 -I tools/e2e-run/watch.py [--as WHO] LOG -- COMMAND [ARGS…]

It writes all COMMAND prints (stdout and stderr) to its own stdout and to LOG (emptied first, as
`tee LOG` does), and exits as COMMAND did (128+N for a signal N, as a shell says it). After
COMMAND's output (not in LOG) it says the signal COMMAND ended by, if any, and what COMMAND left
running that it ended, each line starting `WHO:` (`e2e` unless given).

Why: the servers and testenvs the suite starts (global-setup.ts) write to its output, so when
Playwright's runner dies without its teardown (a SIGKILL: an out-of-memory kill), they
live on holding the pipe, and a reader that waits for the pipe's end (`… | tee LOG`) waits forever:
a run by hand never ends, and a check's try waits out its timeout (2400 s for `e2e`). So this watches the command, not only the pipe: once
it has exited it reads what comes for 2 s more, then ends what the command left running (SIGTERM,
and 3 s later SIGKILL), and names each. It is the subreaper of what it starts (prctl), so what the
suite left is reparented to it however it was started (setsid, double fork), and found. What a
passing command leaves is ended and named too; its exit stays 0.

A SIGTERM to this alone is passed to the command (a Ctrl-C reaches the command as it is in the same
process group); either way it then waits for the command, and ends what it left.

`tools/e2e-run/e2e-run` (`just e2e`, and cluster.e2e) and `tools/checks/e2e.sh` (the
`e2e` and `e2e.changed` checks) run the suite through this. checks/scratch/e2e-run.sh and
checks/scratch/e2e-check.sh hold it.
"""

import ctypes
import os
import select
import signal
import subprocess
import sys
import time
from typing import NamedTuple

DRAIN_S, TERM_S, KILL_S = 2.0, 3.0, 2.0  # after the command's end: the pipe's last words; SIGTERM's grace; SIGKILL's


def subreaper() -> bool:
    """Makes this process the subreaper of what it starts (PR_SET_CHILD_SUBREAPER): an orphan of the
    suite's is reparented to it, not to init, so that descendants() finds it."""
    try:
        return ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) == 0
    except (OSError, AttributeError):
        return False


def table() -> dict[int, tuple[int, str]]:
    """Each process's parent and state ('Z' a zombie), from /proc."""
    out = {}
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        try:
            with open(f"/proc/{name}/stat", "rb") as f:
                stat = f.read().decode(errors="replace")
        except OSError:
            continue
        rest = stat[stat.rfind(")") + 2:].split()
        out[int(name)] = (int(rest[1]), rest[0])
    return out


def descendants(skip: set[int]) -> list[int]:
    """This process's living descendants, but for those in SKIP and theirs."""
    procs, kids = table(), {}
    for pid, (ppid, _) in procs.items():
        kids.setdefault(ppid, []).append(pid)
    out, todo = [], [os.getpid()]
    while todo:
        for pid in kids.get(todo.pop(), []):
            if pid not in skip:
                todo.append(pid)
                if procs[pid][1] != "Z":
                    out.append(pid)
    return out


def reap(skip: set[int]) -> None:
    """Reaps this process's dead children but for SKIP's (Popen's own): an orphan reparented to it ends here."""
    me = os.getpid()
    try:
        with open(f"/proc/{me}/task/{me}/children") as f:
            pids = [int(p) for p in f.read().split()]
    except OSError:
        pids = [pid for pid, (ppid, _) in table().items() if ppid == me]
    for pid in pids:
        if pid not in skip:
            try:
                os.waitpid(pid, os.WNOHANG)
            except ChildProcessError:
                pass


def named(pid: int) -> str:
    try:
        with open(f"/proc/{pid}/cmdline", "rb") as f:
            cmd = f.read().replace(b"\0", b" ").decode(errors="replace").strip()
    except OSError:
        cmd = ""
    return f"{pid} {cmd[:100] or '?'}"


def signalled(pids: list[int], sig: int) -> None:
    for pid in pids:
        try:
            os.kill(pid, sig)
        except OSError:
            pass


class Ended(NamedTuple):
    rc: int  # as a shell says it: 128+N for a signal N; 127 when it couldn't start
    left: dict[int, str]  # what the command left running, as ended: pid, its command line
    held: bool  # whether its output was still held when this stopped reading it
    reaper: bool  # whether this was the subreaper of what it left
    started: bool  # whether the command started at all


def run(cmd: list[str], log_path: str, *, cwd: str | None = None, env: dict | None = None,
        keep: frozenset[int] | set[int] = frozenset(), who: str = "e2e") -> Ended:
    """Runs CMD, its output to this process's stdout and to LOG_PATH (appended), until it has
    exited, then ends what it left: every descendant of this process but KEEP's (and theirs)."""
    reaper = subreaper()  # before the command starts, so that all it starts is found when it ends
    child = None

    def on_signal(sig, _):
        if child is not None and sig == signal.SIGTERM:
            child.send_signal(sig)

    signal.signal(signal.SIGINT, on_signal)
    signal.signal(signal.SIGTERM, on_signal)
    left: dict[int, str] = {}
    with open(log_path, "ab") as log:
        try:
            child = subprocess.Popen(cmd, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        except OSError as e:
            print(f"{who}: could not start {cmd[0]}: {e}", file=sys.stderr, flush=True)
            return Ended(127, left, False, reaper, False)
        fd = child.stdout.fileno()
        own = {child.pid, *keep}
        eof = False

        def pump(wait: float) -> None:
            """Passes on what the pipe gives within WAIT seconds (until it ends)."""
            nonlocal eof
            until = time.monotonic() + wait
            while not eof:
                try:
                    ready, _, _ = select.select([fd], [], [], max(0.0, until - time.monotonic()))
                except InterruptedError:
                    continue
                if not ready:
                    return
                try:
                    chunk = os.read(fd, 65536)
                except InterruptedError:
                    continue
                if not chunk:
                    eof = True
                    return
                log.write(chunk)
                log.flush()
                try:
                    sys.stdout.buffer.write(chunk)
                    sys.stdout.buffer.flush()
                except (BrokenPipeError, OSError):
                    pass  # the reader went; the log still has it all

        # While the command runs, and after it until the pipe ends or the drain's seconds are up.
        ended = None
        while not eof:
            pump(1.0 if ended is None else 0.2)
            reap(own)
            if ended is None and child.poll() is not None:
                ended = time.monotonic()
            if ended is not None and time.monotonic() - ended >= DRAIN_S:
                break
        rc = child.wait()
        # What the command left: ended whether or not it holds the pipe, read the while.
        for sig, grace in ((signal.SIGTERM, TERM_S), (signal.SIGKILL, KILL_S)):
            pids = descendants(set(keep))
            if not pids:
                break
            left.update((p, left.get(p) or named(p)) for p in pids)
            signalled(pids, sig)
            give_up = time.monotonic() + grace
            while time.monotonic() < give_up:
                pump(0.1)
                reap(own)
                if not descendants(set(keep)):
                    break
        pump(0.5)
        reap(own)
        held = not eof
        child.stdout.close()
    if rc < 0:  # ended by a signal: as a shell says it
        rc = 128 - rc
    return Ended(rc, left, held, reaper, True)


def killed_by(rc: int) -> str | None:
    """The signal's name, when RC is a shell's for a command a signal ended."""
    return signal.Signals(rc - 128).name if rc > 128 and rc - 128 in signal.valid_signals() else None


def said(e: Ended, who: str, what: str = "the suite", after_kill: str = "") -> list[str]:
    """The lines that say how the command ended and what it left, each starting `WHO:`."""
    lines = []
    sig = killed_by(e.rc)
    if sig:
        why = (" (npm passes on its runner's): Playwright's runner was killed, and its teardown didn't run. That is"
               " usually an out-of-memory kill, not the tests" + after_kill) if sig == "SIGKILL" else ""
        lines.append(f"{who}: {what} ended by {sig}{why}")
    if e.left:
        shown = list(e.left.values())[:10] + ([f"and {len(e.left) - 10} more"] if len(e.left) > 10 else [])
        lines.append(f"{who}: ended {len(e.left)} process(es) {what} left running (SIGTERM, then SIGKILL):")
        lines += [f"  {n}" for n in shown]
    if e.held:
        lines.append(f"{who}: something still held {what}'s output; it was left unread")
    if not e.reaper and e.started:
        lines.append(f"{who}: could not be {what}'s subreaper (prctl): what it left outside its tree may run on")
    return lines


def main(argv: list[str]) -> int:
    who = "e2e"
    if argv[:1] == ["--as"] and len(argv) > 1:
        who, argv = argv[1], argv[2:]
    if len(argv) < 3 or argv[1] != "--":
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        return 2
    open(argv[0], "wb").close()  # LOG is this run's alone, as `tee LOG` made it
    e = run(argv[2:], argv[0], who=who)
    lines = said(e, who)
    if lines:
        print("\n".join(lines), flush=True)
    return e.rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
