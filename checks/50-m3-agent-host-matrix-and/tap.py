#!/usr/bin/env python3
"""The S8 tap: an MCP stdio server's command, logged both ways.

    python3 -I tap.py LOG -- CMD ARGS...

It runs CMD, copies its own stdin to CMD's stdin and CMD's stdout to its own stdout, line by line
and unchanged, flushing each line. Every line is appended to LOG as one JSON object, `{"t":
MONOTONIC_S, "w": EPOCH_S, "dir": "in" | "out", "msg": PARSED_OR_RAW}`: "in" is what the host sent, "out" what
the server answered. CMD's stderr is its own. The tap's exit status is CMD's.
"""

import json
import subprocess
import sys
import threading
import time


def main():
    args = sys.argv[1:]
    if len(args) < 3 or args[1] != "--":
        sys.stderr.write("usage: tap.py LOG -- CMD ARGS...\n")
        return 2
    log_path, cmd = args[0], args[2:]
    log = open(log_path, "a", buffering=1, encoding="utf-8")
    lock = threading.Lock()

    def record(direction, raw):
        text = raw.decode("utf-8", "replace").rstrip("\r\n")
        try:
            msg = json.loads(text)
        except ValueError:
            msg = text
        # wall clock: "w" is for a person to read; "t" is what is measured
        line = json.dumps({"t": time.monotonic(), "w": time.time(), "dir": direction, "msg": msg},
                          ensure_ascii=False)
        with lock:
            log.write(line + "\n")
            log.flush()

    child = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0)
    assert child.stdin is not None and child.stdout is not None
    to_child, from_child = child.stdin, child.stdout

    def host_to_server():
        stdin = sys.stdin.buffer
        try:
            while True:
                raw = stdin.readline()
                if not raw:
                    break
                record("in", raw)
                to_child.write(raw)
                to_child.flush()
        except (BrokenPipeError, OSError):
            pass
        finally:
            try:
                to_child.close()
            except OSError:
                pass

    pump = threading.Thread(target=host_to_server, daemon=True)
    pump.start()
    stdout = sys.stdout.buffer
    try:
        while True:
            raw = from_child.readline()
            if not raw:
                break
            record("out", raw)
            stdout.write(raw)
            stdout.flush()
    except (BrokenPipeError, OSError):
        pass
    rc = child.wait()
    log.close()
    return rc


if __name__ == "__main__":
    sys.exit(main())
