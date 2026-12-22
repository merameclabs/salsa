#!/usr/bin/env python3
"""Ctrl-C typed on a terminal, as a person types it (checks/demo-local/walk.sh).

    ctrl_c.py --after FILE --out LOG [--deadline S] -- CMD...

Runs CMD on a pseudo-terminal of its own, as the session's foreground job (a terminal's shell
runs it so), with what it prints copied to LOG. Once FILE exists it types Ctrl-C (the terminal
sends SIGINT to its foreground process group, whichever that is: a program CMD runs in the
foreground may hold it), then waits for CMD to exit and prints its status: the exit code, or 128
plus the signal that ended it. Exits 1 when CMD ends before FILE exists, or outlives the deadline
(SIGKILL to its process group then).
"""

import argparse
import os
import pty
import select
import signal
import sys
import time


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--after", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--deadline", type=float, default=60.0)
    ap.add_argument("cmd", nargs="+")
    args = ap.parse_args()

    pid, fd = pty.fork()
    if pid == 0:
        os.execvp(args.cmd[0], args.cmd)
    end = time.monotonic() + args.deadline
    typed = False
    status = None
    with open(args.out, "wb") as log:
        while time.monotonic() < end:
            if not typed and os.path.exists(args.after):
                os.write(fd, b"\x03")
                typed = True
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    data = b""
                log.write(data)
                log.flush()
            done, st = os.waitpid(pid, os.WNOHANG)
            if done:
                status = st
                break
    if status is None:
        os.killpg(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        print(f"ctrl_c: {args.cmd[0]} outlived {args.deadline:.0f} s", file=sys.stderr)
        return 1
    if not typed:
        print(
            f"ctrl_c: {args.cmd[0]} exited before {args.after} existed", file=sys.stderr
        )
        return 1
    print(
        os.waitstatus_to_exitcode(status)
        if os.WIFEXITED(status)
        else 128 + os.WTERMSIG(status)
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
