#!/usr/bin/env python3
"""Writes the fuzz targets' seeds into corpus/TARGET/seed-*.

    python3 -I crates/salsa-fuzz/seeds.py [--vnc HOST:PORT]

- swp: every frame case of testdata/swp/vectors.json, and every message case framed on its channel;
- vt: testdata/term/*.bin, each after the 3-byte header for its .json's geometry;
- rfb: hand-built server streams (each security type Salsa takes, a refusal, a failed login, Raw,
  CopyRect, Cursor, DesktopSize, ServerCutText, the Extended Clipboard and Bell), and with --vnc
  one real opening recorded from a VNC server with no password (`salsa-dev testenv vnc --size
  256x192`) through a tap;
- gfx: each .sgfx under testdata/rdp/gfx/ (and hosts/) without its first line, cut at a record's
  end to fit 64 KiB (within -max_len), and each haven/*.bin as one record in ZGFX's uncompressed
  framing, after the records of windows-clearcodec.sgfx it needs.

- rdpdr: a host's requests built from MS-RDPEFS: a listing, reads of what the page offers, a copy
  out with its length first, a save through a renamed temporary file, and each other request once.

The campaign (`just fuzz`, `just fuzz-cmin`) then replaces corpus/TARGET with a minimized corpus
that grew from these.
"""

import argparse
import json
import pathlib
import socket
import struct
import sys
import time
import zlib

ROOT = pathlib.Path(__file__).resolve().parents[2]
CORPUS = ROOT / "crates" / "salsa-fuzz" / "corpus"
MAX_LEN = {"swp": 131_072, "vt": 65_536, "rfb": 262_144, "gfx": 524_288, "rdpdr": 65_536}
# A recording's seed: its records up to 64 KiB (the opening: the confirm, the reset, the surfaces
# and the first frames), well within -max_len. A whole recording takes about 300 ms a run in the
# fuzz build, and the gate's 30 s smoke run needs 2,000; the campaign's mutations reach the rest.
GFX_SEED_LEN = 65_536


def write(target, name, data):
    assert len(data) <= MAX_LEN[target], (target, name, len(data))
    path = CORPUS / target / f"seed-{name}"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def varint(n):
    """SWP's varint (QUIC's): 1, 2, 4 or 8 bytes, the top two bits the length."""
    if n < 1 << 6:
        return bytes([n])
    if n < 1 << 14:
        return struct.pack(">H", n | 0x4000)
    if n < 1 << 30:
        return struct.pack(">I", n | 0x8000_0000)
    return struct.pack(">Q", n | 0xC000_0000_0000_0000)


def swp():
    cases = json.loads((ROOT / "testdata" / "swp" / "vectors.json").read_text())["cases"]
    for case in cases:
        payload = bytes.fromhex(case["hex"])
        if case["kind"] == "frame":
            data = payload
        else:
            data = varint(case["channel"]) + b"\x00" + varint(len(payload)) + payload
        write("swp", case["name"], data)


def vt():
    for bin_path in sorted((ROOT / "testdata" / "term").glob("*.bin")):
        geometry = json.loads(bin_path.with_suffix(".json").read_text())
        cols, rows = geometry["cols"], geometry["rows"]
        assert 2 <= cols <= 200 and 1 <= rows <= 60, bin_path
        header = bytes([cols - 2, rows - 1, 255])  # chunks of 256 bytes
        write("vt", bin_path.stem, (header + bin_path.read_bytes())[: MAX_LEN["vt"]])


# --- rfb ----------------------------------------------------------------------------------------

PIXEL_FORMAT = bytes([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])


def opening(security, width=64, height=48):
    out = b"RFB 003.008\n" + bytes([1, security])
    if security == 2:
        out += bytes(range(16))  # the challenge
    out += struct.pack(">I", 0)  # SecurityResult: ok
    name = b"fuzz desktop"
    out += struct.pack(">HH", width, height) + PIXEL_FORMAT + struct.pack(">I", len(name)) + name
    return out


def rect(x, y, w, h, encoding, body=b""):
    return struct.pack(">HHHHi", x, y, w, h, encoding) + body


def update(*rects):
    return struct.pack(">BBH", 0, 0, len(rects)) + b"".join(rects)


def raw(x, y, w, h):
    return rect(x, y, w, h, 0, bytes((i * 37) & 0xFF for i in range(w * h * 4)))


def rfb_streams():
    agent = b"\x01"
    person = b"\x00"
    yield "none-raw", person + opening(1) + update(raw(0, 0, 64, 48))
    yield "vnc-auth-raw", person + opening(2) + update(raw(8, 8, 16, 16))
    yield "agent-copyrect", agent + opening(1) + update(
        raw(0, 0, 32, 32), rect(32, 16, 32, 32, 1, struct.pack(">HH", 0, 0))
    )
    cursor_w, cursor_h = 8, 8
    yield "cursor", person + opening(1) + update(
        rect(
            3,
            3,
            cursor_w,
            cursor_h,
            -239,
            bytes(cursor_w * cursor_h * 4) + b"\xf0" * ((cursor_w + 7) // 8 * cursor_h),
        )
    )
    yield "desktop-size", person + opening(1) + update(
        rect(0, 0, 128, 96, -223), raw(64, 48, 64, 48)
    )
    text = "Salsa été".encode("latin-1")
    yield "cut-text-bell", person + opening(1) + bytes([3, 0, 0, 0]) + struct.pack(
        ">I", len(text)
    ) + text + bytes([2]) + update(raw(0, 0, 4, 4))
    # The Extended Clipboard (cut texts whose length is negative): the server's caps, a notify, a
    # provide whose zlib stream holds the text's size and the text, a request and a peek. Then a
    # plain ServerCutText of 2 MiB, which the session skips: the stream ends inside it.
    def extended(flags, data=b""):
        return struct.pack(">B3xiI", 3, -(4 + len(data)), flags) + data

    utf8 = "héllo ✓ 世界\r\n".encode() + b"\0"
    deflate = zlib.compressobj()
    stream = deflate.compress(struct.pack(">I", len(utf8)) + utf8) + deflate.flush(zlib.Z_SYNC_FLUSH)
    yield "extended-clipboard", person + opening(1) + extended(0x1F000001, bytes(4)) + extended(
        0x08000001
    ) + extended(0x10000001, stream) + extended(0x02000001) + extended(0x04000000) + update(
        raw(0, 0, 4, 4)
    )
    yield "cut-text-too-large", person + opening(1) + bytes([3, 0, 0, 0]) + struct.pack(
        ">I", 2 * 1024 * 1024
    ) + bytes(64)
    reason = b"too many clients"
    yield "refused", person + b"RFB 003.008\n" + bytes([0]) + struct.pack(">I", len(reason)) + reason
    yield "auth-failed", person + b"RFB 003.008\n" + bytes([1, 2]) + bytes(16) + struct.pack(
        ">I", 1
    ) + struct.pack(">I", 6) + b"denied"
    yield "both-types", person + b"RFB 003.008\n" + bytes([2, 1, 2]) + bytes(16) + opening(1)[14:]


def tap(address):
    """A real opening: Salsa's own handshake bytes sent to a VNC server with no password, and
    everything it sends back for about a second, through to its first full update."""
    host, port = address.rsplit(":", 1)
    received = bytearray()
    with socket.create_connection((host, int(port)), timeout=5) as s:
        def read(n):
            while len(received) < n:
                chunk = s.recv(65536)
                if not chunk:
                    raise SystemExit("the VNC server closed the connection")
                received.extend(chunk)

        read(12)
        s.sendall(b"RFB 003.008\n")
        read(13)
        count = received[12]
        offered = bytes(received[13 : 13 + count])
        read(13 + count)
        if 1 not in offered:
            raise SystemExit(f"the VNC server offers {list(offered)}; the tap needs None (1)")
        s.sendall(b"\x01")
        s.sendall(b"\x01")  # ClientInit: shared
        # SetPixelFormat and SetEncodings, as rfb.rs's SET_PIXEL_FORMAT and SET_ENCODINGS.
        s.sendall(bytes([0, 0, 0, 0]) + PIXEL_FORMAT)
        s.sendall(bytes([2, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0x11, 0xFF, 0xFF, 0xFF, 0x21]))
        start = 13 + count + 4
        read(start + 24)
        width, height = struct.unpack(">HH", received[start : start + 4])
        s.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, width, height))
        s.settimeout(0.2)
        deadline = time.monotonic() + 1.5
        while time.monotonic() < deadline and len(received) < MAX_LEN["rfb"] - 1:
            try:
                chunk = s.recv(65536)
            except TimeoutError:
                continue
            if not chunk:
                break
            received.extend(chunk)
    return b"\x00" + bytes(received[: MAX_LEN["rfb"] - 1])


# --- gfx ----------------------------------------------------------------------------------------


def gfx():
    gfx_dir = ROOT / "testdata" / "rdp" / "gfx"
    for path in sorted(list(gfx_dir.glob("*.sgfx")) + list((gfx_dir / "hosts").glob("*.sgfx"))):
        data = path.read_bytes()
        assert data.startswith(b"salsa-gfx 1\n"), path
        rest = data[12:]
        out = bytearray()
        while len(rest) >= 4:
            (length,) = struct.unpack("<I", rest[:4])
            if len(out) + 4 + length > GFX_SEED_LEN or len(rest) < 4 + length:
                break
            out += rest[: 4 + length]
            rest = rest[4 + length :]
        write("gfx", path.stem, bytes(out))
    # windows-clearcodec.sgfx's first records: its CapabilitiesConfirm and ResetGraphics, without
    # which the relay takes no surface, then its CreateSurface and MapSurfaceToOutput, which a
    # WireToSurface1 needs.
    clear = (gfx_dir / "windows-clearcodec.sgfx").read_bytes()[12:]
    records = []
    while clear:
        (length,) = struct.unpack("<I", clear[:4])
        records.append(clear[: 4 + length])
        clear = clear[4 + length :]
    for path in sorted((gfx_dir / "haven").glob("*.bin")):
        prefix = b"".join(records[:2] if path.stem.startswith("create_surface") else records[:4])
        record = bytes([0xE0, 0x04]) + path.read_bytes()  # ZGFX: one segment, uncompressed
        write("gfx", "haven-" + path.stem, prefix + struct.pack("<I", len(record)) + record)


# --- rdpdr --------------------------------------------------------------------------------------


def rdpdr():
    """Requests of a host for the one drive (device 1), as MS-RDPEFS 2.2.1.4 and 2.2.3.3 lay them
    out; `salsa_fuzz::rdpdr` says how records are framed."""
    out, count = bytearray(), 0

    def page(what, used=0):
        out.extend(struct.pack("<HBB", 0, what, used))

    def request(file, major, minor=0, body=b""):
        nonlocal count
        count += 1
        message = b"rDRI" + struct.pack("<5I", 1, file, count, major, minor) + body
        out.extend(struct.pack("<H", len(message)) + message)

    def text(s):
        return (s + "\0").encode("utf-16-le")

    def create(path, access, how, options=0):
        name = text(path)
        request(0, 0, body=struct.pack("<IQ5I", access, 0, 0x80, 7, how, options, len(name)) + name)

    def close(file):
        request(file, 2, body=bytes(32))

    def read(file, offset, length):
        request(file, 3, body=struct.pack("<IQ20x", length, offset))

    def put(file, offset, data):
        request(file, 4, body=struct.pack("<IQ20x", len(data), offset) + data)

    def set_info(file, kind, buffer):
        request(file, 6, body=struct.pack("<II24x", kind, len(buffer)) + buffer)

    def seed(name):
        nonlocal count
        write("rdpdr", name, bytes(out))
        out.clear()
        count = 0

    read_access, write_access, folder = 0x8000_0000, 0x4000_0000, 1
    page(0, 1)
    create("\\", read_access, 1, folder)
    for kind in (1, 2, 3, 12):
        pattern = text("\\*")
        request(1, 12, 1, struct.pack("<IBI23x", kind, 1, len(pattern)) + pattern)
        for _ in range(3):
            request(1, 12, 1, struct.pack("<IBI23x", kind, 0, 0))
    request(1, 12, 2, struct.pack("<BI27x", 1, 0x17))
    page(0, 2)
    close(1)
    seed("listing")

    page(0, 1)
    create("\\d\\big", read_access, 1)
    for i in range(4):
        read(1, i * 65536, 65536)
    page(2, 7)
    read(1, (1 << 33) - 10, 4096)
    page(2, 0)
    read(1, 0, 10)
    page(1, 1)
    close(1)
    seed("read-offered")

    create("\\copy.bin", write_access, 2)
    set_info(1, 20, struct.pack("<q", 3000))
    set_info(1, 19, struct.pack("<q", 3000))
    for offset in (2000, 0, 1000):
        put(1, offset, bytes([offset // 1000]) * 1000)
    set_info(1, 4, struct.pack("<4qI", 0, 0, 133_000_000_000_000_000, 0, 0x20))
    close(1)
    page(3, 1)
    for what in (4, 5, 5, 6):
        page(what, 0)
    seed("copy-out")

    create("\\doc", write_access, 2)
    put(1, 0, b"one")
    close(1)
    create("\\new.tmp", write_access, 2)
    put(2, 0, b"two")
    close(2)
    create("\\new.tmp", 0x0001_0000, 1)
    name = text("\\doc")
    set_info(3, 10, struct.pack("<BBI", 1, 0, len(name)) + name)
    close(3)
    page(3, 2)
    page(7, 1)
    create("\\doc", read_access, 1, 0x1000)
    close(4)
    seed("save-and-rename")

    create("\\f", read_access, 2, folder)
    create("\\f\\a", write_access, 5)
    for kind in (4, 5, 34, 35, 99):
        request(2, 5, body=struct.pack("<I28x", kind))
    for kind in (1, 3, 4, 5, 7, 99):
        request(2, 10, body=struct.pack("<I28x", kind))
    request(2, 17, body=struct.pack("<3I20x2Q", 3, 0, 1, 1, 0))
    request(2, 9)
    request(2, 14, body=struct.pack("<3I20x", 0, 0, 0x9003C))
    request(2, 11, body=struct.pack("<II24x", 1, 0))
    request(2, 20, body=struct.pack("<II24x", 1, 0))
    request(2, 99)
    set_info(1, 13, b"\1")
    set_info(2, 13, b"\1")
    close(2)
    set_info(1, 13, b"\1")
    close(1)
    seed("every-request")


def main():
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--vnc", help="HOST:PORT of a VNC server with no password, to tap")
    args = parser.parse_args()
    swp()
    vt()
    for name, data in rfb_streams():
        write("rfb", name, data)
    if args.vnc:
        write("rfb", "x11vnc-opening", tap(args.vnc))
    gfx()
    rdpdr()
    for target in MAX_LEN:
        print(target, len(list((CORPUS / target).iterdir())), file=sys.stderr)


if __name__ == "__main__":
    main()
