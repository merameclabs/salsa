#!/usr/bin/env python3
"""TCP listeners that count the connections they accept, for gate 19's SSRF table: an address
the egress refuses must never see one. Run with `python3 -I`.

    listen.py --out FILE ADDR:PORT ...     (IPv6 as [ADDR]:PORT)

It writes FILE as {"ADDR:PORT": count, ...} at start and after every accepted connection (by a
rename), closes each connection at once, prints "ready" once every listener is bound, and runs
until SIGTERM.
"""

import argparse
import json
import os
import selectors
import signal
import socket
import sys

a = argparse.ArgumentParser()
a.add_argument("--out", required=True)
a.add_argument("addrs", nargs="+")
args = a.parse_args()

sel = selectors.DefaultSelector()
counts = {}
for spec in args.addrs:
    host, _, port = spec.rpartition(":")
    family = socket.AF_INET6 if host.startswith("[") else socket.AF_INET
    s = socket.socket(family, socket.SOCK_STREAM)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind((host.strip("[]"), int(port)))
    s.listen(64)
    s.setblocking(False)
    sel.register(s, selectors.EVENT_READ, spec)
    counts[spec] = 0


def write():
    tmp = args.out + ".tmp"
    with open(tmp, "w") as f:
        json.dump(counts, f)
    os.replace(tmp, args.out)


write()
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
print("ready", flush=True)
while True:
    for key, _ in sel.select():
        try:
            conn, _ = key.fileobj.accept()
        except BlockingIOError:
            continue
        conn.close()
        counts[key.data] += 1
        write()
