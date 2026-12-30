#!/usr/bin/env python3
"""A stand-in for `systemctl --user` (quick-start-service.sh, checks/desktop/client-service.sh): it runs one service from its unit
file as systemd does, as far as the quick start and the Salsa client ask, and touches no systemd of the machine's.

Its state is in $FAKE_SYSTEMD: `down` there makes every command fail, as with no systemd; `calls`
has each command given. It starts ExecStartPre and ExecStart with the unit's StandardOutput and
StandardError ($FAKE_SYSTEMD/journal when it names none), stops with TERM, and starts nothing again
by itself.
"""

import os
import shlex
import signal
import subprocess
import sys
import time
from pathlib import Path

STATE = Path(os.environ["FAKE_SYSTEMD"])


def pid() -> int:
    """The service's main process, 0 when none runs."""
    try:
        main = int((STATE / "pid").read_text())
        stat = Path(f"/proc/{main}/stat").read_text()
    except (OSError, ValueError):
        return 0
    return 0 if stat.rsplit(")", 1)[1].split()[0] == "Z" else main


def plain(text: str) -> str:
    return text.replace("%%", "%")


def unit() -> dict[str, str]:
    """The unit as daemon-reload last read it: each key once."""
    lines = (STATE / "loaded").read_text().splitlines()
    return dict(line.split("=", 1) for line in lines if "=" in line and line[0] != "#")


def words(command: str) -> list[str]:
    return [plain(w).replace("$$", "$") for w in shlex.split(command)]


def output(setting: str | None) -> int:
    if setting is None:  # the journal, by default
        setting = f"append:{STATE}/journal".replace("%", "%%")
    how, path = plain(setting).split(":", 1)
    flag = {"truncate": os.O_TRUNC, "append": os.O_APPEND}[how]
    return os.open(path, os.O_WRONLY | os.O_CREAT | flag, 0o666)


def start() -> None:
    if pid():
        return
    keys = unit()
    os.umask(int(keys.get("UMask", "0022"), 8))

    def run(command: str) -> subprocess.Popen[bytes]:
        out, err = output(keys.get("StandardOutput")), output(keys.get("StandardError"))
        return subprocess.Popen(
            words(command), stdin=subprocess.DEVNULL, stdout=out, stderr=err, start_new_session=True
        )

    before = keys.get("ExecStartPre")
    if before and run(before.removeprefix("-")).wait() and not before.startswith("-"):
        sys.exit("ExecStartPre failed")
    (STATE / "pid").write_text(str(run(keys["ExecStart"]).pid))


def stop() -> None:
    main = pid()
    if main:
        os.kill(main, signal.SIGTERM)
        for _ in range(500):
            if not pid():
                return
            time.sleep(0.02)
        sys.exit("the service didn't stop")


def main() -> None:
    args = [a for a in sys.argv[1:] if a not in ("--user", "-q", "--quiet", "--value")]
    with (STATE / "calls").open("a") as calls:
        print(*sys.argv[1:], file=calls)
    if "--user" not in sys.argv or (STATE / "down").exists():
        sys.exit("Failed to connect to user scope bus")
    linked = STATE / "enabled"
    match args:
        case ["show-environment"]:
            pass
        case ["daemon-reload"]:
            if linked.exists():
                (STATE / "loaded").write_text(Path(linked.read_text()).read_text())
            else:
                (STATE / "loaded").unlink(missing_ok=True)
        case ["enable", path]:
            linked.write_text(path)
            (STATE / "loaded").write_text(Path(path).read_text())
        case ["show", "-p", "MainPID", _]:
            print(pid())
        case ["show", "-p", "NRestarts", _]:
            print(0)
        case ["show", "-p", "ExecStart", _]:
            if (STATE / "loaded").exists():
                command = words(unit()["ExecStart"])
                print(f"{{ path={command[0]} ; argv[]={' '.join(command)} ; }}")
        case ["is-active", _]:
            sys.exit(0 if pid() else 3)
        case ["start", _]:
            start()
        case ["stop", _]:
            stop()
        case ["restart", _]:
            stop()
            start()
        case ["disable", _]:
            linked.unlink(missing_ok=True)
        case _:
            sys.exit(f"fake systemctl: {args}")


main()
