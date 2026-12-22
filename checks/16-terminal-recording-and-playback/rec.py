#!/usr/bin/env python3
"""Gate 16's helpers for its checks: recording files, their JSONL and cast exports, and floods. Run
with `python3 -I`.

    rec.py segments FILE        the file's segments, one JSON line each: {"n", "offset", "size",
                                "index", "flags", "t_first_us", "t_last_us", "records"} (size counts
                                the 4-byte len), then {"header_end", "file_size", "torn_bytes"}.
                                Reads only the plaintext framing; checks nothing it doesn't need
    rec.py tamper FILE OP [K]   changes FILE in place, by segment number K (0-based):
                                flip-seal K, flip-index K, flip-prev K (a bit of that field),
                                edit-header (the target's first letter, so the JSON stays valid),
                                remove K, swap K (K and K+1), dup K (K twice),
                                append (16 bytes after the end), cut-last (inside the last segment),
                                cut-at K (exactly where segment K starts)
    rec.py bytes JSONL KIND     the decoded data of every KIND record (output or input), joined, to
                                stdout
    rec.py kinds JSONL          each record's kind, one per line, events as event:NAME
    rec.py seq-prefix FILE MARKER   FILE holds output bytes: after the first MARKER, is the rest an
                                exact prefix of `seq 1 N` with CRLF line ends? Prints {"ok",
                                "after_marker", "lines"}; exits 1 when it isn't
    rec.py cast CAST OUT        checks an asciicast v2 file: a header line, then [time, code, text]
                                events with codes o, i, r and m, in time order. Prints {"header",
                                "codes", "resizes", "markers", "sorted"}, and writes the joined o
                                text to OUT and the joined i text to OUT.i
"""

import base64
import json
import os
import struct
import sys

MAGIC = b"SALSAREC"
FIXED = 61  # index 8, prev 32, t_first 8, t_last 8, records 4, flags 1


def die(msg):
    sys.exit(f"rec.py: {msg}")


def read_layout(path):
    data = open(path, "rb").read()
    if data[:8] != MAGIC:
        die(f"{path} doesn't start with SALSAREC")
    (hlen,) = struct.unpack(">I", data[10:14])
    pos = 14 + hlen
    header_end = pos
    segs = []
    while pos < len(data):
        if len(data) - pos < 4:
            break
        (n,) = struct.unpack(">I", data[pos:pos + 4])
        if len(data) - pos - 4 < n:
            break
        fixed = data[pos + 4:pos + 4 + FIXED]
        index, = struct.unpack(">Q", fixed[0:8])
        t_first, t_last = struct.unpack(">QQ", fixed[40:56])
        (records,) = struct.unpack(">I", fixed[56:60])
        segs.append({
            "n": len(segs), "offset": pos, "size": 4 + n, "index": index, "flags": fixed[60],
            "t_first_us": t_first, "t_last_us": t_last, "records": records,
        })
        pos += 4 + n
    return data, header_end, segs, len(data) - pos


def cmd_segments(path):
    _, header_end, segs, torn = read_layout(path)
    for s in segs:
        print(json.dumps(s))
    print(json.dumps({"header_end": header_end, "file_size": os.path.getsize(path), "torn_bytes": torn}))


def cmd_tamper(path, op, arg):
    data, header_end, segs, _ = read_layout(path)
    data = bytearray(data)

    def seg(k):
        if k >= len(segs):
            die(f"{path} has {len(segs)} segments, not {k + 1}")
        return segs[k]

    if op in ("flip-seal", "flip-index", "flip-prev"):
        s = seg(int(arg))
        at = {"flip-seal": s["offset"] + 4 + FIXED + 3, "flip-index": s["offset"] + 4 + 7,
              "flip-prev": s["offset"] + 4 + 8 + 5}[op]
        data[at] ^= 0x01
    elif op == "edit-header":
        key = b'"target":'
        i = data.find(key, 14, header_end)
        if i < 0:
            die("the header has no target")
        j = data.index(b'"', i + len(key)) + 1
        data[j] = ord("q") if data[j] != ord("q") else ord("z")
    elif op == "remove":
        s = seg(int(arg))
        del data[s["offset"]:s["offset"] + s["size"]]
    elif op == "swap":
        a, b = seg(int(arg)), seg(int(arg) + 1)
        first, second = data[a["offset"]:a["offset"] + a["size"]], data[b["offset"]:b["offset"] + b["size"]]
        data[a["offset"]:b["offset"] + b["size"]] = second + first
    elif op == "dup":
        s = seg(int(arg))
        piece = data[s["offset"]:s["offset"] + s["size"]]
        data[s["offset"] + s["size"]:s["offset"] + s["size"]] = piece
    elif op == "append":
        data += os.urandom(16)
    elif op == "cut-last":
        s = segs[-1]
        del data[s["offset"] + s["size"] // 2:]
    elif op == "cut-at":
        del data[seg(int(arg))["offset"]:]
    else:
        die(f"unknown tamper op {op}")
    with open(path, "wb") as f:
        f.write(data)


def records(path):
    with open(path) as f:
        lines = [json.loads(line) for line in f if line.strip()]
    if not lines or "header" not in lines[0]:
        die(f"{path}'s first line isn't {{\"header\": …}}")
    if "end" not in lines[-1]:
        die(f"{path}'s last line isn't {{\"end\": …}}")
    return lines[1:-1]


def cmd_bytes(path, kind):
    # In time order, as exports are (an input is written only once it is judged, up to 1 s after an
    # Enter typed later, which is written at once). sorted() keeps ties in order.
    out = bytearray()
    for r in sorted(records(path), key=lambda r: r["t_us"]):
        if r.get("kind") == kind:
            out += base64.b64decode(r["data"], validate=True)
    sys.stdout.buffer.write(out)


def cmd_kinds(path):
    for r in records(path):
        k = r.get("kind")
        print(f"event:{r.get('event')}" if k == "event" else k)


def cmd_seq_prefix(path, marker):
    data = open(path, "rb").read()
    m = marker.encode() + b"\r\n"
    i = data.find(m)
    if i < 0:
        print(json.dumps({"ok": False, "after_marker": 0, "lines": 0, "error": "no marker"}))
        sys.exit(1)
    rest = memoryview(data)[i + len(m):]
    pos, n = 0, 0
    # A block of lines at a time, compared whole: a line at a time in Python was 1 s of a 20 MB
    # flood's. The first block that differs is walked a line at a time below, for its message.
    block = 65536
    while pos < len(rest):
        want = ("\r\n".join(map(str, range(n + 1, n + block + 1))) + "\r\n").encode()
        got = rest[pos:pos + len(want)]
        if got != want[:len(got)]:
            break
        pos += len(got)
        n += block if len(got) == len(want) else bytes(got).count(b"\n")
    while pos < len(rest):
        want = f"{n + 1}\r\n".encode()
        got = bytes(rest[pos:pos + len(want)])
        if got != want[:len(got)]:
            print(json.dumps({"ok": False, "after_marker": len(rest), "lines": n,
                              "error": f"at line {n + 1}: {got[:40]!r}"}))
            sys.exit(1)
        pos += len(got)
        if len(got) == len(want):
            n += 1
    print(json.dumps({"ok": True, "after_marker": len(rest), "lines": n}))


def cmd_cast(path, out):
    with open(path, encoding="utf-8") as f:
        lines = [line for line in f.read().split("\n") if line]
    if not lines:
        die(f"{path} is empty")
    header = json.loads(lines[0])
    if not isinstance(header, dict):
        die("the cast's first line isn't an object")
    codes, resizes, markers, otext, itext = {}, [], [], [], []
    last, ordered = -1.0, True
    for line in lines[1:]:
        ev = json.loads(line)
        if not (isinstance(ev, list) and len(ev) == 3 and isinstance(ev[0], (int, float))
                and ev[1] in ("o", "i", "r", "m") and isinstance(ev[2], str)):
            die(f"a bad event line: {line[:120]}")
        if ev[0] < last:
            ordered = False
        last = ev[0]
        codes[ev[1]] = codes.get(ev[1], 0) + 1
        if ev[1] == "o":
            otext.append(ev[2])
        elif ev[1] == "i":
            itext.append(ev[2])
        elif ev[1] == "r":
            resizes.append(ev[2])
        else:
            markers.append(ev[2])
    with open(out, "w", encoding="utf-8") as f:
        f.write("".join(otext))
    with open(out + ".i", "w", encoding="utf-8") as f:
        f.write("".join(itext))
    print(json.dumps({"header": header, "codes": codes, "resizes": resizes, "markers": markers,
                      "sorted": ordered}))


def main(argv):
    if len(argv) < 3:
        die(__doc__)
    cmd, path = argv[1], argv[2]
    if cmd == "segments":
        cmd_segments(path)
    elif cmd == "tamper" and len(argv) in (4, 5):
        cmd_tamper(path, argv[3], argv[4] if len(argv) == 5 else None)
    elif cmd == "bytes" and len(argv) == 4:
        cmd_bytes(path, argv[3])
    elif cmd == "kinds":
        cmd_kinds(path)
    elif cmd == "seq-prefix" and len(argv) == 4:
        cmd_seq_prefix(path, argv[3])
    elif cmd == "cast" and len(argv) == 4:
        cmd_cast(path, argv[3])
    else:
        die(f"bad arguments: {argv[1:]}")


if __name__ == "__main__":
    main(sys.argv)
