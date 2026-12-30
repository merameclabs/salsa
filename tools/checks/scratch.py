#!/usr/bin/env python3
"""Where a run of the tests keeps its temporary files: in RAM, when this machine has it.

    tools/checks/scratch.py MB COMMAND…    runs COMMAND with a TMPDIR of its own, removed after

A test that waits for a write to reach the disk (each of the Postgres tests does, thousands of
times) waits as long as the disk is busy with anything else, a build's output most of all, and
then fails on a limit for no fault of the code. So `just gate` (tools/checks/run) and `just test`
both take their TMPDIR from `parent` below. `just test` says how many MB its tests may write; with
less than that free, their files go to the system's temporary directory, as any program's do, and
the first line printed says which it was.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

RAM = "/dev/shm"


def in_ram(path: str) -> bool:
    kind = subprocess.run(["stat", "-f", "-c", "%T", path], capture_output=True, text=True).stdout.strip()
    return kind in ("tmpfs", "ramfs")


def free_mb(path: str) -> int:
    """What a file system in RAM still takes: its own free space, or the machine's memory when that is less."""
    room = shutil.disk_usage(path).free
    try:
        for line in Path("/proc/meminfo").read_text().splitlines():
            if line.startswith("MemAvailable:"):
                room = min(room, int(line.split()[1]) * 1024)
    except OSError:
        pass
    return room // (1024 * 1024)


def parent(need_mb: int = 0) -> str | None:
    """The directory to make a run's TMPDIR in: /dev/shm when the system's own isn't in RAM and there
    are `need_mb` MB free, else None, the system's."""
    if in_ram(tempfile.gettempdir()) or not os.access(RAM, os.W_OK) or free_mb(RAM) < need_mb:
        return None
    return RAM


def main(argv: list[str]) -> int:
    if len(argv) < 2 or not argv[0].isdigit():
        print("usage: tools/checks/scratch.py MB COMMAND…", file=sys.stderr)
        return 2
    need, command = int(argv[0]), argv[1:]
    tmp = tempfile.mkdtemp(prefix="salsa-test-", dir=parent(need))
    if in_ram(tmp):
        print(f"The tests' temporary files are in RAM: {tmp}", flush=True)
    else:
        print(f"The tests' temporary files are on the disk, in {tmp}: there aren't {need} MB of RAM free for them "
              f"in {RAM}. While something else keeps the disk busy, a test may run into its time limit.", flush=True)
    try:
        code = subprocess.run(command, env={**os.environ, "TMPDIR": tmp}).returncode
    except KeyboardInterrupt:
        code = 130
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return code if code >= 0 else 128 - code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
