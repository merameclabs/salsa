"""Gate 30's fake desktop: an RFB 3.8 server that draws a known picture and logs every
input event, for the gate's checks of observe and act.

    python3 -I fake_desktop.py PORT_FILE EVENTS_FILE [--size WxH]

It listens on 127.0.0.1 on a free port, writes the port to PORT_FILE once it listens, and serves
any number of connections, each on a thread, until it is killed. Security type None.

**The picture** (`colour(x, y)`), `--size` 1920x1080 by default:
- tiles of 32 x 32: tile (tx, ty) is (4·tx mod 256, 7·ty mod 256, 128 or 192, as tx + ty is even
  or odd);
- the bottom 64 rows are noise, a hash of (x, y), which no compressor shrinks much: they make a
  PNG of the screen hundreds of kilobytes;
- a press of any button paints a 9 x 9 white square centred on the pointer (clipped), on every
  connection's picture, and marks it changed.

**Updates:** a non-incremental FramebufferUpdateRequest gets its rectangle at once; an incremental
one waits until something changed, then gets the changed rectangles, as x11vnc does. Raw encoding
only; the pixel format is RGBX (32 bpp, little-endian, shifts 0, 8, 16), which ServerInit
announces and Salsa asks for; another one ends the connection.

**The log,** one JSON object a line, flushed at once, with `t` (seconds, monotonic):
- `{"type": "connect"}` and `{"type": "close"}`;
- `{"type": "encodings", "list": [...]}` for each SetEncodings;
- `{"type": "pointer", "x", "y", "buttons"}` for each PointerEvent;
- `{"type": "key", "keysym", "down"}` for each KeyEvent;
- `{"type": "cut", "bytes"}` for each ClientCutText.

The checks import this file (by path) for `colour` and `scene`.
"""

import json
import os
import socket
import struct
import sys
import threading
import time

TILE = 32
NOISE_ROWS = 64
MARK = 4  # the mark's half side: 9 x 9
# 32 bpp, depth 24, little-endian, true colour, maxima 255, shifts R 0, G 8, B 16: RGBX bytes.
PIXEL_FORMAT = struct.pack(">BBBBHHHBBB3x", 32, 24, 0, 1, 255, 255, 255, 0, 8, 16)


def colour(x, y, height):
    """The picture's colour at (x, y), before any mark, for a screen `height` rows high."""
    if y >= height - NOISE_ROWS:
        h = ((x * 73856093) ^ (y * 19349663) ^ 0x5BD1E995) & 0xFFFFFFFF
        h = (h * 2654435761) & 0xFFFFFFFF
        return (h & 255, (h >> 8) & 255, (h >> 16) & 255)
    tx, ty = x // TILE, y // TILE
    return ((tx * 4) & 255, (ty * 7) & 255, 128 if (tx + ty) % 2 == 0 else 192)


def scene(width, height):
    """The whole picture as RGBX rows, top to bottom."""
    rows = []
    tile_rows = {}
    for y in range(height):
        if y >= height - NOISE_ROWS:
            row = bytearray()
            for x in range(width):
                r, g, b = colour(x, y, height)
                row += bytes((r, g, b, 0))
            rows.append(row)
            continue
        ty = y // TILE
        if ty not in tile_rows:
            row = bytearray()
            for x in range(width):
                r, g, b = colour(x, y, height)
                row += bytes((r, g, b, 0))
            tile_rows[ty] = row
        rows.append(bytearray(tile_rows[ty]))
    return rows


class Desktop:
    def __init__(self, width, height, events):
        self.width, self.height = width, height
        self.rows = scene(width, height)
        self.lock = threading.Lock()
        self.changed = threading.Condition(self.lock)
        self.version = 0
        self.marks = []  # (version, x, y, w, h)
        self.events = events
        self.t0 = time.monotonic()

    def log(self, **event):
        event = {"t": round(time.monotonic() - self.t0, 4), **event}
        with self.lock:
            self.events.write(json.dumps(event) + "\n")
            self.events.flush()

    def mark(self, x, y):
        x0, y0 = max(0, x - MARK), max(0, y - MARK)
        x1, y1 = min(self.width, x + MARK + 1), min(self.height, y + MARK + 1)
        if x1 <= x0 or y1 <= y0:
            return
        with self.changed:
            for row in range(y0, y1):
                self.rows[row][x0 * 4:x1 * 4] = b"\xff\xff\xff\x00" * (x1 - x0)
            self.version += 1
            self.marks.append((self.version, x0, y0, x1 - x0, y1 - y0))
            self.changed.notify_all()

    def rect(self, x, y, w, h):
        """A Raw rectangle's header and pixels; the lock must be held."""
        out = bytearray(struct.pack(">HHHHi", x, y, w, h, 0))
        for row in range(y, y + h):
            out += self.rows[row][x * 4:(x + w) * 4]
        return out


def recv_exact(conn, n):
    data = b""
    while len(data) < n:
        chunk = conn.recv(n - len(data))
        if not chunk:
            raise EOFError
        data += chunk
    return data


class Client(threading.Thread):
    def __init__(self, desk, conn):
        super().__init__(daemon=True)
        self.desk, self.conn = desk, conn
        self.seen = 0  # the desktop's version this connection has been sent
        self.pending = False
        self.buttons = 0
        self.send_lock = threading.Lock()

    def send(self, data):
        with self.send_lock:
            self.conn.sendall(data)

    def handshake(self):
        d = self.desk
        self.send(b"RFB 003.008\n")
        recv_exact(self.conn, 12)
        self.send(b"\x01\x01")  # one security type: None
        if recv_exact(self.conn, 1) != b"\x01":
            raise EOFError
        self.send(struct.pack(">I", 0))
        recv_exact(self.conn, 1)  # ClientInit's shared flag
        name = b"salsa-fake"
        self.send(struct.pack(">HH", d.width, d.height) + PIXEL_FORMAT + struct.pack(">I", len(name)) + name)
        with d.lock:
            self.seen = d.version

    def changed_rects(self):
        """The rectangles changed since this connection was last sent them; the lock must be held."""
        d = self.desk
        rects = [d.rect(x, y, w, h) for (v, x, y, w, h) in d.marks if v > self.seen]
        self.seen = d.version
        return rects

    def watcher(self):
        """Answers a waiting incremental request once something changes. Rectangles are taken and
        sent under the send lock (always taken before the desktop's), so two sends never cross."""
        d = self.desk
        while True:
            with d.changed:
                while not (self.pending and d.version > self.seen):
                    if not d.changed.wait(0.5) and self.closed:
                        return
            with self.send_lock:
                with d.changed:
                    if not (self.pending and d.version > self.seen):
                        continue
                    rects = self.changed_rects()
                    self.pending = False
                self.conn.sendall(struct.pack(">BxH", 0, len(rects)) + b"".join(rects))

    def run(self):
        d = self.desk
        self.closed = False
        try:
            self.handshake()
            d.log(type="connect")
            threading.Thread(target=self.watcher, daemon=True).start()
            while True:
                kind = recv_exact(self.conn, 1)[0]
                if kind == 0:
                    pf = recv_exact(self.conn, 19)[3:]
                    if pf[:2] != PIXEL_FORMAT[:2] or pf[3:4] != b"\x01" or pf[10:13] != PIXEL_FORMAT[10:13]:
                        d.log(type="error", detail="unsupported pixel format")
                        return
                elif kind == 2:
                    (n,) = struct.unpack(">xH", recv_exact(self.conn, 3))
                    encodings = list(struct.unpack(f">{n}i", recv_exact(self.conn, 4 * n)))
                    d.log(type="encodings", list=encodings)
                elif kind == 3:
                    inc, x, y, w, h = struct.unpack(">BHHHH", recv_exact(self.conn, 9))
                    with self.send_lock:
                        with d.changed:
                            if not inc:
                                x, y = min(x, d.width), min(y, d.height)
                                w, h = min(w, d.width - x), min(h, d.height - y)
                                rects = [d.rect(x, y, w, h)] if w and h else []
                                self.seen = d.version
                            elif d.version > self.seen:
                                rects = self.changed_rects()
                            else:
                                rects = []
                                self.pending = True
                        if rects:
                            self.conn.sendall(struct.pack(">BxH", 0, len(rects)) + b"".join(rects))
                elif kind == 4:
                    down, keysym = struct.unpack(">B2xI", recv_exact(self.conn, 7))
                    d.log(type="key", keysym=keysym, down=bool(down))
                elif kind == 5:
                    buttons, x, y = struct.unpack(">BHH", recv_exact(self.conn, 5))
                    d.log(type="pointer", x=x, y=y, buttons=buttons)
                    if buttons & 7 & ~self.buttons:
                        d.mark(x, y)
                    self.buttons = buttons
                elif kind == 6:
                    (n,) = struct.unpack(">3xI", recv_exact(self.conn, 7))
                    recv_exact(self.conn, n)
                    d.log(type="cut", bytes=n)
                else:
                    d.log(type="error", detail=f"unknown message type {kind}")
                    return
        except (EOFError, OSError):
            pass
        finally:
            self.closed = True
            d.log(type="close")
            try:
                self.conn.close()
            except OSError:
                pass


def main():
    args = sys.argv[1:]
    size = "1920x1080"
    if "--size" in args:
        i = args.index("--size")
        size = args[i + 1]
        del args[i:i + 2]
    if len(args) != 2:
        sys.exit("usage: fake_desktop.py PORT_FILE EVENTS_FILE [--size WxH]")
    width, height = (int(v) for v in size.split("x"))
    events = open(args[1], "a", encoding="utf-8")
    desk = Desktop(width, height, events)
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(16)
    with open(args[0] + ".tmp", "w") as f:
        f.write(f"{srv.getsockname()[1]}\n")
    os.replace(args[0] + ".tmp", args[0])
    while True:
        conn, _ = srv.accept()
        conn.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        Client(desk, conn).start()


if __name__ == "__main__":
    main()
