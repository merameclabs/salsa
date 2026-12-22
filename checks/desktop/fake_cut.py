"""A VNC server whose cut text is larger than Salsa reads, for vnc-clipboard.sh: what no server
the checks run sends in a plain ServerCutText (x11vnc cuts a selection at 262,144 bytes, and
TigerVNC sends Salsa its text in the Extended Clipboard).

    python3 -I fake_cut.py PORT_FILE BYTES AFTER

It listens on 127.0.0.1 on a free port, writes the port to PORT_FILE, and serves connections one
after another until it is killed. Each gets a None handshake in RFB 3.8 for a 64 x 48 framebuffer.
It has no Extended Clipboard: it sends no caps. At the client's first FramebufferUpdateRequest it
sends one update, a Raw rect of the whole framebuffer; then a ServerCutText of BYTES bytes, every
one `a`; then a ServerCutText holding AFTER. It reads what the client sends until it hangs up.
"""

import socket
import struct
import sys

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


def handshake(conn):
    conn.sendall(b"RFB 003.008\n")
    recv_exact(conn, 12)
    conn.sendall(bytes([1, 1]))  # one security type: None
    recv_exact(conn, 1)
    conn.sendall(struct.pack(">I", 0))  # SecurityResult: OK
    recv_exact(conn, 1)  # ClientInit
    name = b"fake"
    conn.sendall(struct.pack(">HH", WIDTH, HEIGHT) + PIXEL_FORMAT + struct.pack(">I", len(name)) + name)


def cut_text(text):
    return struct.pack(">B3xI", 3, len(text)) + text


def client_message(conn):
    """Reads one client message whole, and returns its type."""
    kind = recv_exact(conn, 1)[0]
    if kind == 2:  # SetEncodings
        (count,) = struct.unpack(">xH", recv_exact(conn, 3))
        recv_exact(conn, 4 * count)
    elif kind == 6:  # ClientCutText; an Extended Clipboard's length is negative
        (length,) = struct.unpack(">3xi", recv_exact(conn, 7))
        recv_exact(conn, abs(length))
    else:  # SetPixelFormat, FramebufferUpdateRequest, KeyEvent, PointerEvent
        recv_exact(conn, {0: 19, 3: 9, 4: 7, 5: 5}[kind])
    return kind


def serve(conn, size, after):
    handshake(conn)
    while client_message(conn) != 3:
        pass
    update = struct.pack(">BxH", 0, 1) + struct.pack(">HHHHi", 0, 0, WIDTH, HEIGHT, 0)
    conn.sendall(update + bytes(WIDTH * HEIGHT * 4))
    conn.sendall(cut_text(b"a" * size))
    conn.sendall(cut_text(after))
    while True:  # until the client hangs up
        client_message(conn)


def main():
    port_file, size, after = sys.argv[1], int(sys.argv[2]), sys.argv[3].encode("latin-1")
    listener = socket.socket()
    listener.bind(("127.0.0.1", 0))
    listener.listen(4)
    with open(port_file, "w") as f:
        f.write(f"{listener.getsockname()[1]}\n")
    while True:
        conn, _ = listener.accept()
        try:
            serve(conn, size, after)
        except (EOFError, OSError, KeyError):
            pass
        finally:
            conn.close()


if __name__ == "__main__":
    main()
