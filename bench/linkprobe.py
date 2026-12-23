#!/usr/bin/env python3
"""The link's self-test (`bench/run link --verify`): what a profile really delivers, measured
with UDP datagrams across the shaped link, so that no transport's own recovery hides the link.

    linkprobe.py serve ADDR PORT            in the products' namespace, until stopped
    linkprobe.py probe ADDR PORT [--down-kbit N] [--up-kbit N]     in the browser's; prints JSON

- **Round trip and loss:** 1000 small datagrams, one every 5 ms, each echoed by the server. The
  round trip is the echoes' median; the loss is the share that never came back (a datagram
  crosses the link twice, so each way's loss counts once).
- **Rate:** a 4 s flood of full-size datagrams one way at 1.5 times the profile's rate, the far
  end counting what arrives between its 2nd and 4th second, in Ethernet frames as netem counts
  them (the payload, 28 bytes of UDP and IP header, 14 of Ethernet). Only a direction the
  profile paces is flooded.
"""
from __future__ import annotations

import argparse
import json
import socket
import statistics
import struct
import sys
import time

PAYLOAD = 1400
OVERHEAD = 42  # UDP, IPv4 and Ethernet headers
ECHOES = 1000
ECHO_GAP = 0.005
FLOOD_SECONDS = 4.0
WINDOW = (1.0, 3.5)  # of the flood, from its first datagram


def flood(sock: socket.socket, addr, kbit: int) -> None:
    """Full-size datagrams to `addr` at `kbit` (frames' bits), for FLOOD_SECONDS."""
    per_second = kbit * 1000 / 8 / (PAYLOAD + OVERHEAD)
    data = b"F" + bytes(PAYLOAD - 1)
    start = time.monotonic()
    sent = 0
    while (now := time.monotonic()) - start < FLOOD_SECONDS:
        due = int((now - start) * per_second) + 1
        while sent < due:
            try:
                sock.sendto(data, addr)
            except OSError:
                pass  # the local queue is full: a drop, as the link's
            sent += 1
        time.sleep(0.001)


class Counter:
    """What a flood's receiver saw: the frames' bytes inside WINDOW."""

    def __init__(self) -> None:
        self.first: float | None = None
        self.bytes = 0
        self.last = 0.0

    def add(self, n: int) -> None:
        now = time.monotonic()
        if self.first is None:
            self.first = now
        t = now - self.first
        self.last = t
        if WINDOW[0] <= t < WINDOW[1]:
            self.bytes += n + OVERHEAD

    def kbit(self) -> float | None:
        if self.first is None or self.last < WINDOW[1]:
            return None
        return self.bytes * 8 / (WINDOW[1] - WINDOW[0]) / 1000


def serve(addr: str, port: int) -> None:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
    sock.bind((addr, port))
    print(f"linkprobe: serving on {addr}:{port}", flush=True)
    counter = Counter()
    while True:
        data, peer = sock.recvfrom(65536)
        kind = data[:1]
        if kind == b"E":  # an echo
            sock.sendto(data, peer)
        elif kind == b"F":  # the browser's flood
            counter.add(len(data))
        elif kind == b"R":  # a new flood from the browser follows
            counter = Counter()
            sock.sendto(b"R", peer)
        elif kind == b"Q":  # what did the flood come to
            sock.sendto(b"Q" + json.dumps({"kbit": counter.kbit()}).encode(), peer)
        elif kind == b"D":  # flood the browser
            (kbit,) = struct.unpack("!I", data[1:5])
            flood(sock, peer, kbit)


def ask(sock: socket.socket, addr, message: bytes, tries: int = 20) -> bytes:
    """A control datagram and its answer, sent again while the link loses it."""
    sock.settimeout(1.0)
    for _ in range(tries):
        sock.sendto(message, addr)
        try:
            while True:
                data, _ = sock.recvfrom(65536)
                if data[:1] == message[:1]:
                    return data
        except socket.timeout:
            continue
    raise SystemExit(f"linkprobe: no answer from {addr[0]}:{addr[1]}")


def probe(addr: str, port: int, down_kbit: int, up_kbit: int) -> dict:
    server = (addr, port)
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
    ask(sock, server, b"R")

    # Echoes: sent on a clock, read as they come.
    sock.settimeout(0)
    sent: dict[int, float] = {}
    rtts: list[float] = []

    def drain(until: float) -> None:
        while True:
            left = until - time.monotonic()
            if left <= 0:
                return
            sock.settimeout(left)
            try:
                data, _ = sock.recvfrom(65536)
            except (socket.timeout, BlockingIOError):
                return
            if data[:1] == b"E" and len(data) >= 5:
                (seq,) = struct.unpack("!I", data[1:5])
                if seq in sent:
                    rtts.append((time.monotonic() - sent.pop(seq)) * 1000)

    start = time.monotonic()
    for seq in range(ECHOES):
        sent[seq] = time.monotonic()
        sock.sendto(b"E" + struct.pack("!I", seq) + bytes(59), server)
        drain(start + (seq + 1) * ECHO_GAP)
    drain(time.monotonic() + 2.0)
    out: dict = {"probes": ECHOES, "echoed": len(rtts)}
    out["round_trip_loss_pct"] = round((ECHOES - len(rtts)) / ECHOES * 100, 2)
    if rtts:
        q = statistics.quantiles(rtts, n=10) if len(rtts) > 10 else [min(rtts)] * 9
        out.update(rtt_ms=round(statistics.median(rtts), 2), rtt_min_ms=round(min(rtts), 2),
                   rtt_p10_ms=round(q[0], 2), rtt_p90_ms=round(q[8], 2))
    else:
        out.update(rtt_ms=None)

    out["down_kbit"] = out["up_kbit"] = None
    if down_kbit:
        counter = Counter()
        sock.settimeout(1.5)
        sock.sendto(b"D" + struct.pack("!I", int(down_kbit * 1.5)), server)
        end = time.monotonic() + FLOOD_SECONDS + 4
        while time.monotonic() < end:
            try:
                data, _ = sock.recvfrom(65536)
            except socket.timeout:
                if counter.first is not None:
                    break
                continue
            if data[:1] == b"F":
                counter.add(len(data))
        kbit = counter.kbit()
        out["down_kbit"] = None if kbit is None else round(kbit, 1)
    if up_kbit:
        ask(sock, server, b"R")
        flood(sock, server, int(up_kbit * 1.5))
        time.sleep(1.5)  # the queue drains
        kbit = json.loads(ask(sock, server, b"Q")[1:])["kbit"]
        out["up_kbit"] = None if kbit is None else round(kbit, 1)
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("serve", "probe"):
        p = sub.add_parser(name)
        p.add_argument("addr")
        p.add_argument("port", type=int)
        if name == "probe":
            p.add_argument("--down-kbit", type=int, default=0)
            p.add_argument("--up-kbit", type=int, default=0)
    args = ap.parse_args()
    if args.cmd == "serve":
        serve(args.addr, args.port)
        return 0
    print(json.dumps(probe(args.addr, args.port, args.down_kbit, args.up_kbit)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
