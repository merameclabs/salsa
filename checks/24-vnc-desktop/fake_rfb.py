"""A misbehaving RFB server for gate 24's checks: what x11vnc never sends.

    python3 -I fake_rfb.py MODE PORT_FILE

It listens on 127.0.0.1 on a free port, writes the port to PORT_FILE, and serves connections one
after another until it is killed. MODE:
- old-version: greets with RFB 003.002, which Salsa refuses (target_unsupported). It was 3.3 until
  VNC server coverage brought RFB 3.3 and 3.7;
- vencrypt-only: RFB 3.8, offering only security type 19, VeNCrypt, and in it only the sub-type
  TLSVnc, anonymous TLS, which Salsa refuses (target_unsupported). It offered VeNCrypt and nothing
  more until VNC VeNCrypt brought its X.509 sub-types;
- bad-rect: a whole None handshake for a 64 x 48 framebuffer, then a first update with one Raw rect
  at (60, 40), 16 x 16: outside the framebuffer (target_protocol);
- bad-encoding: the same handshake, then a rect of encoding 5 (Hextile), which Salsa never asks for
  (target_protocol). It was 16, ZRLE, until VNC server coverage asked for ZRLE, then 7, Tight,
  until VNC Tight asked for Tight.
"""

import socket
import struct
import sys
import time

WIDTH, HEIGHT = 64, 48
# 32 bpp, depth 24, little-endian, true colour, maxima 255, shifts 16, 8, 0.
PIXEL_FORMAT = struct.pack(">BBBBHHHBBB3x", 32, 24, 0, 1, 255, 255, 255, 16, 8, 0)


def recv_exact(conn, n):
    data = b""
    while len(data) < n:
        chunk = conn.recv(n - len(data))
        if not chunk:
            raise EOFError
        data += chunk
    return data


def drain(conn, seconds):
    """Reads what the client sends for a while: its SetPixelFormat, SetEncodings and requests."""
    conn.settimeout(0.05)
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            if not conn.recv(65536):
                raise EOFError
        except socket.timeout:
            pass
    conn.settimeout(None)


def handshake(conn):
    conn.sendall(b"RFB 003.008\n")
    recv_exact(conn, 12)
    conn.sendall(bytes([1, 1]))  # one security type: None
    recv_exact(conn, 1)
    conn.sendall(struct.pack(">I", 0))  # SecurityResult: OK
    recv_exact(conn, 1)  # ClientInit
    name = b"fake"
    conn.sendall(struct.pack(">HH", WIDTH, HEIGHT) + PIXEL_FORMAT + struct.pack(">I", len(name)) + name)


def serve(conn, mode):
    if mode == "old-version":
        conn.sendall(b"RFB 003.002\n")
    elif mode == "vencrypt-only":
        conn.sendall(b"RFB 003.008\n")
        recv_exact(conn, 12)
        conn.sendall(bytes([1, 19]))
        recv_exact(conn, 1)  # VeNCrypt chosen
        conn.sendall(bytes([0, 2]))  # VeNCrypt 0.2
        recv_exact(conn, 2)
        conn.sendall(bytes([0, 1]) + struct.pack(">I", 258))  # accepted; one sub-type, TLSVnc
    elif mode in ("bad-rect", "bad-encoding"):
        handshake(conn)
        drain(conn, 0.3)
        if mode == "bad-rect":
            x, y, w, h, encoding = 60, 40, 16, 16, 0
        else:
            x, y, w, h, encoding = 0, 0, 16, 16, 5
        update = struct.pack(">BxH", 0, 1) + struct.pack(">HHHHi", x, y, w, h, encoding)
        conn.sendall(update + bytes(w * h * 4))
    else:
        sys.exit(f"unknown mode {mode}")
    drain(conn, 30)  # until the client hangs up


def main():
    mode, port_file = sys.argv[1], sys.argv[2]
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(4)
    with open(port_file, "w") as f:
        f.write(f"{listener.getsockname()[1]}\n")
    while True:
        conn, _ = listener.accept()
        try:
            serve(conn, mode)
        except (EOFError, OSError):
            pass
        finally:
            conn.close()


if __name__ == "__main__":
    main()
