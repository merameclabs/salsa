"""Gate 41's reader of the records stream, for the gate's checks.

    python3 -I records.py full BODY JSONL SID DURATION_MS TARGET
        a whole recording's stream: 200's layout, the summary's keys in order and their values,
        the records equal to the JSONL export's (times and kinds; bytes for display, cursor,
        pointer and audio), a pointer record at (100, 100), and the end marker last
    python3 -I records.py tail BODY FULL_BODY FROM_MS
        a stream from FROM_MS: its summary's from_ms and start_ms, at most a cursor and a pointer
        context record before an Epoch at start_ms, then exactly FULL_BODY's records from that
        Epoch on
    python3 -I records.py sound JSONL
        an rdp recording's audio records (OpusFrame without red, seq rising by one, at least 100)
        and a pointer record at (100, 100)
    python3 -I records.py refused BODY
        the contract's problem details: recording_invalid naming segment 0
    python3 -I records.py timeline BODY
        prints the summary's timeline as JSON

Each prints `ok: …` and exits 0, or exits with a message. Other checks import it by path for
`read`, `swp` and `uint`.
"""

import base64
import json
import struct
import sys

KINDS = {
    1: "output", 2: "input", 3: "redacted", 4: "resize", 5: "gap", 6: "lost", 7: "event",
    16: "call", 17: "request", 18: "reply_data", 19: "reply", 20: "job_output",
    32: "display", 33: "cursor", 34: "pointer", 35: "audio",
    # The audit track, and display checkpoints, which a desktop records by default.
    36: "audit", 37: "checkpoint",
}
BINARY = {"display", "cursor", "pointer", "audio", "audit", "checkpoint"}
SUMMARY_KEYS = [
    "format", "recording", "kind", "target", "principal", "started_at", "duration_ms", "state",
    "from_ms", "start_ms", "epochs_ms", "timeline", "truncated",
]
MAX_SUMMARY = 4 * 1024 * 1024
MAX_RECORD = 1_048_640


def read(data):
    """The stream's summary, its records as (t_us, kind, payload), and whether its end came."""
    if len(data) < 4:
        raise ValueError("no summary length")
    (n,) = struct.unpack(">I", data[:4])
    if not 2 <= n <= MAX_SUMMARY or len(data) < 4 + n:
        raise ValueError(f"a summary length of {n} in {len(data)} bytes")
    summary = json.loads(data[4:4 + n], object_pairs_hook=lambda pairs: dict(pairs))
    keys = list(json.loads(data[4:4 + n], object_pairs_hook=lambda pairs: [k for k, _ in pairs]))
    if keys != SUMMARY_KEYS:
        raise ValueError(f"the summary's keys are {keys}, not {SUMMARY_KEYS}")
    pos, records, ended = 4 + n, [], False
    while pos < len(data):
        if len(data) - pos < 13:
            raise ValueError(f"a record head cut at byte {pos}")
        t_us, kind, size = struct.unpack(">QBI", data[pos:pos + 13])
        pos += 13
        if kind == 0:
            if t_us != 0 or size != 0:
                raise ValueError(f"kind 0 that isn't the end marker at byte {pos - 13}")
            ended = True
            if pos != len(data):
                raise ValueError(f"{len(data) - pos} bytes after the end marker")
            break
        if size > MAX_RECORD or len(data) - pos < size:
            raise ValueError(f"a record of {size} bytes at byte {pos - 13}")
        records.append((t_us, kind, data[pos:pos + size]))
        pos += size
    return summary, records, ended


def varint(b, i):
    """A QUIC variable-length integer (SWP §1) at b[i:]: its value and the next index."""
    first = b[i]
    size = 1 << (first >> 6)
    value = first & 0x3F
    for j in range(1, size):
        value = (value << 8) | b[i + j]
    return value, i + size


def swp(payload):
    """An SWP message: its type, and its fields by tag."""
    t, i = varint(payload, 0)
    fields = {}
    while i < len(payload):
        tag, i = varint(payload, i)
        size, i = varint(payload, i)
        fields[tag] = payload[i:i + size]
        i += size
    return t, fields


def uint(b):
    return varint(b, 0)[0]


def jsonl(path):
    """The JSONL export's records, as (t_us, kind name, bytes or None)."""
    out = []
    for line in open(path, encoding="utf-8"):
        o = json.loads(line)
        if "header" in o or "end" in o:
            continue
        name = o["kind"] if isinstance(o["kind"], str) else KINDS.get(o["kind"], o["kind"])
        data = base64.b64decode(o["data"]) if name in BINARY else None
        out.append((o["t_us"], name, data))
    return out


def pointer_at(records, x, y):
    for _, kind, payload in records:
        if KINDS.get(kind) == "pointer":
            t, f = swp(payload)
            if t == 2 and uint(f[1]) == x and uint(f[2]) == y:
                return True
    return False


def full(body, jsonl_path, sid, duration_ms, target):
    summary, records, ended = read(open(body, "rb").read())
    want = {"format": 1, "recording": sid, "kind": "desktop", "target": target, "principal": "dev",
            "state": "complete", "from_ms": 0, "duration_ms": int(duration_ms), "timeline": [],
            "truncated": False}
    for key, value in want.items():
        if summary[key] != value:
            sys.exit(f"the summary's {key} is {summary[key]!r}, want {value!r}")
    if len(summary["epochs_ms"]) != 1:
        sys.exit(f"epochs_ms is {summary['epochs_ms']}, want one Epoch")
    if not ended:
        sys.exit("no end marker")
    exported = jsonl(jsonl_path)
    if len(exported) != len(records):
        sys.exit(f"{len(records)} records streamed, {len(exported)} exported")
    for n, ((t, k, payload), (et, ename, edata)) in enumerate(zip(records, exported)):
        name = KINDS.get(k, k)
        if t != et or name != ename or (edata is not None and payload != edata):
            sys.exit(f"record {n}: streamed ({t}, {name}), exported ({et}, {ename}), or their bytes differ")
    display = [p for _, k, p in records if k == 32]
    if not display or display[0][0] != 1:
        sys.exit("the first display record isn't an Epoch")
    epoch_t = next(t for t, k, p in records if k == 32 and p[0] == 1)
    if summary["epochs_ms"][0] != epoch_t // 1000:
        sys.exit(f"epochs_ms {summary['epochs_ms']}, but the Epoch is at {epoch_t} us")
    if not pointer_at(records, 100, 100):
        sys.exit("no pointer record at (100, 100)")
    print(f"ok: {len(records)} records, as exported, a pointer at (100, 100), and the end marker")


def tail(body, full_body, from_ms):
    summary, records, ended = read(open(body, "rb").read())
    _, every, _ = read(open(full_body, "rb").read())
    if not ended:
        sys.exit("no end marker")
    if summary["from_ms"] != int(from_ms):
        sys.exit(f"from_ms is {summary['from_ms']}, want {from_ms}")
    first = next((i for i, (_, k, _) in enumerate(records) if k == 32), None)
    if first is None or records[first][2][0] != 1:
        sys.exit("the stream's first display record isn't an Epoch")
    start = records[first][0]
    if summary["start_ms"] != start // 1000 or summary["start_ms"] != summary["epochs_ms"][-1]:
        sys.exit(f"start_ms is {summary['start_ms']}; the Epoch is at {start} us, epochs_ms {summary['epochs_ms']}")
    context = [KINDS.get(k, k) for _, k, _ in records[:first]]
    if context not in ([], ["cursor"], ["pointer"], ["cursor", "pointer"]):
        sys.exit(f"the records before the Epoch are {context}: at most a cursor, then a pointer")
    if any(t >= start for t, _, _ in records[:first]):
        sys.exit("a context record isn't older than the Epoch")
    at = next(i for i, (t, k, p) in enumerate(every) if t == start and k == 32 and p[0] == 1)
    if records[first:] != every[at:]:
        sys.exit("the records from the Epoch on differ from the whole stream's")
    print(f"ok: {len(context)} context records, then the Epoch at {start} us and the rest")


def sound(jsonl_path):
    exported = jsonl(jsonl_path)
    frames = []
    for _, name, data in exported:
        if name != "audio":
            continue
        t, f = swp(data)
        if t != 1 or 3 in f or 1 not in f or 2 not in f:
            sys.exit(f"an audio record isn't an OpusFrame without red: type {t}, tags {sorted(f)}")
        if not 1 <= len(f[2]) <= 1275:
            sys.exit(f"an audio record's Opus is {len(f[2])} bytes")
        frames.append(uint(f[1]))
    if len(frames) < 100:
        sys.exit(f"{len(frames)} audio records, want at least 100")
    if any(b != a + 1 for a, b in zip(frames, frames[1:])):
        sys.exit("the audio records' seq doesn't rise by one")
    records = [(t, {v: k for k, v in KINDS.items()}[n], d) for t, n, d in exported if d is not None]
    if not pointer_at(records, 100, 100):
        sys.exit("no pointer record at (100, 100)")
    print(f"ok: {len(frames)} audio records from seq {frames[0]}, and a pointer at (100, 100)")


def refused(body):
    e = json.load(open(body, encoding="utf-8"))
    if e.get("code") != "recording_invalid" or e.get("status") != 409 or "segment 0" not in e.get("detail", ""):
        sys.exit(f"the refusal: {e}")
    print(f"ok: {e['code']}: {e['detail']}")


def main():
    mode, args = sys.argv[1], sys.argv[2:]
    if mode == "timeline":
        summary, _, _ = read(open(args[0], "rb").read())
        print(json.dumps(summary["timeline"]))
        return
    {"full": full, "tail": tail, "sound": sound, "refused": refused}[mode](*args)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, IndexError, json.JSONDecodeError) as e:
        sys.exit(f"{type(e).__name__}: {e}")
