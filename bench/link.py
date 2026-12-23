"""The shaped link's pure half: the profiles (profiles.toml), the tc commands that apply one, and
the reading of the link's counters. bench/run runs the commands; test_link.py tests these.

The link is a veth pair between the products' network namespace and the browser's. A qdisc shapes
a device's egress only, so each direction has its own: `down` (products to browser) on the
products' end, `up` on the browser's end.
"""
from __future__ import annotations

import json
import math
import tomllib
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROFILES = HERE / "profiles.toml"

KEYS = {"rtt_ms", "jitter_ms", "loss_pct", "down_kbit", "up_kbit", "queue_ms"}
# An Ethernet frame of the link's MTU.
FRAME_BYTES = 1514
DEFAULT_QUEUE_MS = 100
# netem's queue holds the packets it is delaying, whatever their size: room for any rate here.
NETEM_LIMIT = 100000
# With jitter, netem is given a rate no packet waits for: it then sends each packet no sooner
# than the one before it, where on its own it would let a packet overtake a slower one.
ORDER_RATE = "10gbit"
# netem's seeds, one a direction: a profile's loss and jitter are the same sequence every time.
SEEDS = {"down": 20261, "up": 20262}
# The least a bottleneck's buffer holds, whatever its rate, in frames.
MIN_QUEUE_FRAMES = 8


class ProfileError(ValueError):
    pass


@dataclass(frozen=True)
class Profile:
    name: str
    rtt_ms: float = 0
    jitter_ms: float = 0
    loss_pct: float = 0
    down_kbit: int = 0
    up_kbit: int = 0
    queue_ms: float = DEFAULT_QUEUE_MS

    @property
    def shaped(self) -> bool:
        return bool(self.rtt_ms or self.jitter_ms or self.loss_pct or self.down_kbit or self.up_kbit)

    def as_dict(self) -> dict:
        return {"name": self.name, "rtt_ms": self.rtt_ms, "jitter_ms": self.jitter_ms, "loss_pct": self.loss_pct,
                "down_kbit": self.down_kbit, "up_kbit": self.up_kbit, "queue_ms": self.queue_ms}


def parse_profiles(text: str) -> dict[str, Profile]:
    """The profiles of a profiles.toml's text, by name, in the file's order."""
    out: dict[str, Profile] = {}
    for name, table in tomllib.loads(text).items():
        if not isinstance(table, dict):
            raise ProfileError(f"{name}: not a table")
        unknown = set(table) - KEYS
        if unknown:
            raise ProfileError(f"{name}: unknown key {sorted(unknown)[0]}")
        for key, value in table.items():
            if isinstance(value, bool) or not isinstance(value, (int, float)) or value < 0:
                raise ProfileError(f"{name}: {key} must be a number, 0 or more")
        p = Profile(name=name, **table)
        if p.loss_pct >= 100:
            raise ProfileError(f"{name}: loss_pct must be under 100")
        if p.jitter_ms > p.rtt_ms / 2:
            raise ProfileError(f"{name}: jitter_ms is over the one-way delay (rtt_ms / 2)")
        for key in ("down_kbit", "up_kbit"):
            if getattr(p, key) != int(getattr(p, key)):
                raise ProfileError(f"{name}: {key} must be a whole number")
        out[name] = p
    return out


def load_profiles(path: Path = PROFILES) -> dict[str, Profile]:
    return parse_profiles(path.read_text())


def _num(x: float) -> str:
    """A number as tc takes it: no exponent, no trailing zeros."""
    return f"{x:.3f}".rstrip("0").rstrip(".")


def netem_args(profile: Profile, direction: str = "down", turn: int = 0) -> list[str]:
    """netem's arguments for one direction: the delay, its jitter and the loss, the same each
    way, and each way's own seed for what is random in them."""
    delay = profile.rtt_ms / 2
    args: list[str] = []
    if delay or profile.jitter_ms:
        args += ["delay", f"{_num(delay)}ms"]
        if profile.jitter_ms:
            args += [f"{_num(profile.jitter_ms)}ms"]
    if profile.loss_pct:
        args += ["loss", "random", f"{_num(profile.loss_pct)}%"]
    if profile.jitter_ms:
        args += ["rate", ORDER_RATE]
    if profile.loss_pct or profile.jitter_ms:
        # The same draws each time the profile is put on the link for the same turn: what one
        # product's measure loses and when, the other's does. Another turn (a repeat) has
        # other draws: with one seed for all, every open would lose the same packet.
        args += ["seed", str(SEEDS[direction] + 2 * turn)]
    return args + ["limit", str(NETEM_LIMIT)]


def tbf_args(kbit: int, queue_ms: float) -> list[str]:
    """The bottleneck of one direction: a token bucket at the rate, whose buffer is counted in
    bytes, as a link's is (a small packet takes a small part of it). The bucket is 4 ms of the
    rate and at least two frames; the buffer `queue_ms` of the rate and at least
    MIN_QUEUE_FRAMES frames."""
    per_second = kbit * 1000 / 8
    burst = max(2 * FRAME_BYTES, math.ceil(per_second * 0.004))
    limit = max(MIN_QUEUE_FRAMES * FRAME_BYTES, math.ceil(per_second * queue_ms / 1000))
    return ["rate", f"{int(kbit)}kbit", "burst", str(burst), "limit", str(limit)]


def tc_commands(profile: Profile, devices: dict[str, str], turn: int = 0) -> dict[str, list[list[str]]]:
    """The tc commands that put `profile` on the link: {"down": [...], "up": [...]}, each a list
    of argument lists (without `tc` itself), run in order. `devices` names each direction's
    device: `down` the products' end of the veth pair, `up` the browser's.

    A shaped direction is netem (delay, jitter, loss) with a token bucket under it (the rate
    and its buffer), which is netem's own documented way to add a rate. `replace` changes a live
    qdisc in place, so a session lives through a change of profile. A `del` may fail (there was
    nothing to remove): bench/run lets it.
    """
    out: dict[str, list[list[str]]] = {}
    for direction in ("down", "up"):
        dev = devices[direction]
        kbit = int(profile.down_kbit if direction == "down" else profile.up_kbit)
        if not profile.shaped:
            out[direction] = [["qdisc", "del", "dev", dev, "root"]]
            continue
        commands = [["qdisc", "replace", "dev", dev, "root", "handle", "1:", "netem", *netem_args(profile, direction, turn)]]
        if kbit:
            commands.append(["qdisc", "replace", "dev", dev, "parent", "1:1", "handle", "10:", "tbf",
                             *tbf_args(kbit, profile.queue_ms)])
        else:
            commands.append(["qdisc", "del", "dev", dev, "parent", "1:1", "handle", "10:"])
        out[direction] = commands
    return out


def parse_link_stats(text: str) -> dict:
    """`ip -s -j link show dev DEV`'s counters for the browser's end of the pair: what the browser
    received (`down`) and sent (`up`), in bytes and packets, as the device counted them. Ethernet
    frames: each packet's IP bytes and 14 of header. Both are counted on the far side of the
    shaping: a packet netem dropped is in neither."""
    data = json.loads(text)
    if not isinstance(data, list) or len(data) != 1:
        raise ValueError("expected one link")
    stats = data[0].get("stats64") or data[0].get("stats")
    if not stats:
        raise ValueError("the link has no statistics")
    return {
        "down_bytes": stats["rx"]["bytes"], "down_packets": stats["rx"]["packets"],
        "up_bytes": stats["tx"]["bytes"], "up_packets": stats["tx"]["packets"],
    }


def parse_qdisc_stats(text: str) -> dict:
    """`tc -s -j qdisc show dev DEV`'s root qdisc: its kind, what it sent and what it dropped."""
    for q in json.loads(text):
        if q.get("root"):
            return {"kind": q.get("kind"), "bytes": q.get("bytes", 0), "packets": q.get("packets", 0),
                    "drops": q.get("drops", 0), "overlimits": q.get("overlimits", 0)}
    return {"kind": None, "bytes": 0, "packets": 0, "drops": 0, "overlimits": 0}


def expectations(profile: Profile) -> dict:
    """What `link --verify` holds a profile to: the round trip a small packet takes, the rate
    each way that a flood comes through at (the profile's, less what the link loses), and the
    share of echoes lost (there and back, each way's loss independent)."""
    keep = 1 - profile.loss_pct / 100
    return {
        "rtt_ms": profile.rtt_ms,
        "down_kbit": round(profile.down_kbit * keep, 1) or None,
        "up_kbit": round(profile.up_kbit * keep, 1) or None,
        "round_trip_loss_pct": round((1 - keep ** 2) * 100, 3),
    }


def verdict(profile: Profile, measured: dict) -> list[str]:
    """What of `measured` (linkprobe.py's probe) is outside the profile's tolerances; empty when
    the link delivers the profile.

    - the round trip (the echoes' median): from 0.5 ms under the profile's to 15 % + 3 ms over;
    - a rate: within 8 % of the expected one;
    - loss: within four standard errors of the expected share, for the number of echoes sent.
    A direction with no rate isn't measured, and an unshaped link's round trip is held under 3 ms.
    """
    want = expectations(profile)
    bad: list[str] = []
    rtt = measured.get("rtt_ms")
    low, high = want["rtt_ms"] - 0.5, want["rtt_ms"] * 1.15 + 3
    if rtt is None or not low <= rtt <= high:
        bad.append(f"round trip {rtt} ms, expected {low:.1f} to {high:.1f}")
    for key in ("down_kbit", "up_kbit"):
        if want[key]:
            got = measured.get(key)
            if got is None or abs(got - want[key]) > want[key] * 0.08:
                bad.append(f"{key} {got}, expected {want[key] * 0.92:.0f} to {want[key] * 1.08:.0f}")
    p = want["round_trip_loss_pct"] / 100
    n = measured.get("probes") or 0
    if not n:
        bad.append("no echoes sent")
    else:
        got = measured["round_trip_loss_pct"] / 100
        slack = 4 * math.sqrt(max(p * (1 - p), 1 / n) / n)
        if abs(got - p) > slack:
            bad.append(f"round-trip loss {got * 100:.2f} %, expected {p * 100:.2f} ± {slack * 100:.2f}")
    return bad
