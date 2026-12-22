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
MAX_LEN = {"swp": 131_072, "vt": 65_536, "rfb": 262_144, "gfx": 524_288}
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
    for target in MAX_LEN:
        print(target, len(list((CORPUS / target).iterdir())), file=sys.stderr)


if __name__ == "__main__":
    main()
