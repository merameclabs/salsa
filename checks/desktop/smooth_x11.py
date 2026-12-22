"""VNC Tight: draws a still, smooth picture (a gradient in each colour) on an X display's root
window, for vnc-servers.sh: what no palette holds, and what a server's Tight encoder sends as full
colour or with its gradient filter.

    python3 -I smooth_x11.py DISPLAY_NUMBER X Y WIDTH HEIGHT

A plain X11 client over the display's Unix socket, without authentication (a testenv's Xvnc takes
local connections): CreateGC on the root window, then PutImage in strips of rows. It draws on the
root window itself, so the screen keeps one visual and `xwd -root` reads it at 32 bits a pixel as
gate 26's xwd_rgb.py wants (ffplay's window brought a second visual, and xwd's 24-bit
multi-visual dump). The picture stays until something is drawn over it."""

import socket
import struct
import sys


def recv_exact(s: socket.socket, n: int) -> bytes:
    data = b""
    while len(data) < n:
        chunk = s.recv(n - len(data))
        if not chunk:
            raise SystemExit("smooth_x11: the X server closed the connection")
        data += chunk
    return data


def main() -> int:
    display, x0, y0, w, h = (int(a) for a in sys.argv[1:6])
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.connect(f"/tmp/.X11-unix/X{display}")
    # Setup: little-endian, protocol 11.0, no authorization.
    s.sendall(struct.pack("<BxHHHHxx", ord("l"), 11, 0, 0, 0))
    status, _, _, _, length = struct.unpack("<BBHHH", recv_exact(s, 8))
    body = recv_exact(s, length * 4)
    if status != 1:
        raise SystemExit(f"smooth_x11: the X server refused the connection: {body[:200]!r}")
    rid_base = struct.unpack_from("<I", body, 4)[0]
    vendor_len, max_request = struct.unpack_from("<HH", body, 16)
    screens, formats = body[20], body[21]
    if screens < 1:
        raise SystemExit("smooth_x11: no screen")
    at = 32 + (vendor_len + 3) // 4 * 4
    bpp_of = {}
    for i in range(formats):
        depth, bpp = body[at + i * 8], body[at + i * 8 + 1]
        bpp_of[depth] = bpp
    at += formats * 8
    root = struct.unpack_from("<I", body, at)[0]
    root_depth = body[at + 38]
    if root_depth != 24 or bpp_of.get(24) != 32:
        raise SystemExit(f"smooth_x11: a root of depth {root_depth}, {bpp_of.get(root_depth)} bpp")
    gc = rid_base | 1
    # CreateGC (55): gc, drawable, no values.
    s.sendall(struct.pack("<BxHIII", 55, 4, gc, root, 0))
    # PutImage (72), ZPixmap (2), depth 24: B, G, R, X a pixel, in strips under the request limit.
    rows = max(1, min(h, (max_request * 4 - 24) // (w * 4)))
    for top in range(0, h, rows):
        n = min(rows, h - top)
        data = bytearray()
        for y in range(top, top + n):
            for x in range(w):
                r = x * 255 // max(1, w - 1)
                g = y * 255 // max(1, h - 1)
                b = (x + y) * 255 // max(1, w + h - 2)
                data += bytes((b, g, r, 0))
        s.sendall(
            struct.pack("<BBHIIHHhhBBxx", 72, 2, 6 + len(data) // 4, root, gc, w, n, x0, y0 + top, 0, 24)
            + data
        )
    # GetInputFocus (43), a round trip: every request before it was handled, or an error came.
    s.sendall(struct.pack("<BxH", 43, 1))
    reply = recv_exact(s, 32)
    if reply[0] != 1:
        raise SystemExit(f"smooth_x11: the X server answered with error {reply[1]}")
    s.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
