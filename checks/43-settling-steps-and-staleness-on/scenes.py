"""Gate 43's scene desktop: an RFB 3.8 server whose picture changes in timed scenes, for
the gate's checks of settling and staleness. It speaks as gate 30's fake desktop does (security
None, Raw rectangles, RGBX), and adds DesktopSize.

    python3 -I scenes.py PORT_FILE LOG_FILE CONTROL_FIFO [--size WxH] [--port N]

It listens on 127.0.0.1 on a free port (or on N: a desktop that comes back where it was), writes the port to PORT_FILE once it listens (and the FIFO
exists), and serves any number of connections, each on a thread, until it is killed.

**The picture** (`--size`, 1024x768 by default): background BG; four 64 x 64 trigger squares on
the bottom row, from the left: spinner, toast, flash, endless (TRIGGERS). A press of button 1 inside
a trigger starts its scene, unless it is running; a press anywhere else draws nothing.

**Scenes,** each timed from the press p (absolute times, so a late step doesn't delay the next):
- spinner: SPIN changes colour every 80 ms, 19 times (p to p+1440 ms); at p+1500 SPIN goes back to
  BG and PANEL is drawn in 4 bands of 48 rows, 40 ms apart (p+1500 to p+1620). Final: the panel.
- toast: from p+100, TOAST_SIZE slides in from the right edge at y = H-160, 16 px every 20 ms, 21
  steps, to x = W-336 (p+500). Final: the toast there.
- flash: LABEL in 4 bands of 24 rows, 20 ms apart, from p+50 (to p+110). Final: the label.
- endless: ENDLESS changes colour every 33 ms until a reset.
Control-started animations: video (VIDEO changes every 33 ms) and caret (CARET toggles every
530 ms), until stopped or reset.

**Control** (CONTROL_FIFO, one JSON object a line):
- {"start": "video" | "caret"} and {"stop": "video" | "caret"};
- {"draw": [x, y, w, h, r, g, b]}: a rectangle filled at once (an unsolicited change);
- {"reload": [x, y, w, h, r, g, b]}: the same rectangle, but only once F5 is pressed: what a page
  has that it shows when it is loaded again;
- {"resize": [w, h]}: the desktop becomes w x h (BG and the triggers), sent as DesktopSize to
  every connection that asked for it, then whole;
- {"reset": true}: every scene and animation stops, and the picture is drawn as at the start.

**The log,** one JSON object a line, flushed at once, `mono` = time.monotonic() (the check's clock):
- {"type": "change", "what": NAME, "rects": [[x, y, w, h], ...], "final": B}: each change of the
  picture, when it is made; `final` on a finite scene's last change. NAME is the scene, video,
  caret, draw, resize or reset;
- {"type": "scene", "name": NAME, "press": [x, y]} when a trigger starts a scene;
- {"type": "pointer", "x", "y", "buttons"}, {"type": "key", "keysym", "down"},
  {"type": "encodings", "list"}, {"type": "connect"}, {"type": "close"}, {"type": "control", ...}.
"""

import heapq
import json
import os
import socket
import struct
import sys
import threading
import time

BG = (96, 96, 96)
TRIGGERS = {  # name: (x offset on the bottom row, colour)
    "spinner": (0, (160, 32, 32)),
    "toast": (64, (32, 160, 32)),
    "flash": (128, (32, 32, 160)),
    "endless": (192, (160, 160, 32)),
}
SPIN = (448, 320, 64, 64)
SPIN_COLOURS = [(240, 240, 240), (200, 200, 60), (60, 200, 200), (200, 60, 200)]
PANEL = (320, 288, 384, 192)
PANEL_COLOUR = (30, 90, 200)
TOAST_SIZE = (320, 96)
TOAST_COLOUR = (250, 200, 40)
LABEL = (64, 64, 192, 96)
LABEL_COLOUR = (220, 40, 40)
ENDLESS = (768, 64, 128, 128)
VIDEO = (768, 448, 192, 128)
CARET = (600, 200, 2, 20)
CARET_COLOUR = (255, 255, 255)
HISTORY = 512  # changes kept for incremental updates; a connection further behind gets everything

# 32 bpp, depth 24, little-endian, true colour, maxima 255, shifts R 0, G 8, B 16: RGBX bytes.
PIXEL_FORMAT = struct.pack(">BBBBHHHBBB3x", 32, 24, 0, 1, 255, 255, 255, 0, 8, 16)
DESKTOP_SIZE = -223
F5 = 0xFFC2


def trigger_rect(name, height):
    x, _ = TRIGGERS[name]
    return (x, height - 64, 64, 64)


def toast_rect(step, width, height):
    """The toast after `step` steps (1-21): its rect, clipped to the screen."""
    x = width - 16 * step
    w = min(TOAST_SIZE[0], width - x)
    return (x, height - 160, w, TOAST_SIZE[1])


def final_picture(name, width, height):
    """What a finite scene leaves on top of the start picture: [(rect, colour)]."""
    if name == "spinner":
        return [(PANEL, PANEL_COLOUR)]
    if name == "toast":
        return [(toast_rect(21, width, height), TOAST_COLOUR)]
    if name == "flash":
        return [(LABEL, LABEL_COLOUR)]
    raise ValueError(name)


class Desktop:
    def __init__(self, width, height, log):
        self.lock = threading.Lock()
        self.changed = threading.Condition(self.lock)
        self.version = 0
        self.history = []  # (version, (x, y, w, h)); bounded by HISTORY
        self.log_file = log
        self.log_lock = threading.Lock()
        self.clients = set()
        self.running = {}  # name -> generation, while it runs
        self.generation = 0
        self.timers = []  # heap of (due, seq, generation, name, fn)
        self.seq = 0
        self.timer_cv = threading.Condition()
        self.width, self.height = width, height
        self.rows = []
        self.resized = 0  # bumped by each resize
        self.reload = None  # what the next F5 draws
        self._paint_start()

    # -- the picture --------------------------------------------------------------------------

    def _paint_start(self):
        """The start picture at the current size; the lock is held or not needed yet."""
        px = bytes((*BG, 0))
        self.rows = [bytearray(px * self.width) for _ in range(self.height)]
        for name in TRIGGERS:
            self._fill(trigger_rect(name, self.height), TRIGGERS[name][1])

    def _fill(self, rect, colour):
        x, y, w, h = self._clip(rect)
        if w <= 0 or h <= 0:
            return None
        px = bytes((*colour, 0)) * w
        for row in range(y, y + h):
            self.rows[row][x * 4:(x + w) * 4] = px
        return (x, y, w, h)

    def _clip(self, rect):
        x, y, w, h = rect
        x0, y0 = max(0, x), max(0, y)
        x1, y1 = min(self.width, x + w), min(self.height, y + h)
        return (x0, y0, x1 - x0, y1 - y0)

    def paint(self, what, fills, final=False):
        """Fills [(rect, colour)] as one change, logs it and wakes the connections. The time logged
        is taken before any connection can see the change, so no client sees it earlier."""
        with self.changed:
            rects = [r for r in (self._fill(rect, colour) for rect, colour in fills) if r]
            if not rects:
                return
            for r in rects:
                self.version += 1
                self.history.append((self.version, r))
            del self.history[:-HISTORY]
            mono = time.monotonic()
            self.changed.notify_all()
        self.log(mono=mono, type="change", what=what, rects=[list(r) for r in rects], final=final)

    def rect(self, x, y, w, h):
        """A Raw rectangle's header and pixels; the lock must be held."""
        out = bytearray(struct.pack(">HHHHi", x, y, w, h, 0))
        for row in range(y, y + h):
            out += self.rows[row][x * 4:(x + w) * 4]
        return out

    def log(self, mono=None, **event):
        event = {"mono": round(time.monotonic() if mono is None else mono, 6), **event}
        with self.log_lock:
            self.log_file.write(json.dumps(event) + "\n")
            self.log_file.flush()

    # -- timers -------------------------------------------------------------------------------

    def at(self, due, name, fn):
        with self.timer_cv:
            self.seq += 1
            heapq.heappush(self.timers, (due, self.seq, self.running.get(name), name, fn))
            self.timer_cv.notify()

    def timer_loop(self):
        while True:
            with self.timer_cv:
                while not self.timers:
                    self.timer_cv.wait()
                due, _, gen, name, fn = self.timers[0]
                now = time.monotonic()
                if due > now:
                    self.timer_cv.wait(due - now)
                    continue
                heapq.heappop(self.timers)
                current = self.running.get(name)
            if current is not None and current == gen:
                fn()

    def start(self, name, p):
        with self.timer_cv:
            if name in self.running:
                return False
            self.generation += 1
            self.running[name] = self.generation
        getattr(self, f"_{name}")(p)
        return True

    def stop(self, name):
        with self.timer_cv:
            self.running.pop(name, None)

    def done(self, name):
        self.stop(name)

    # -- the scenes ---------------------------------------------------------------------------

    def _spinner(self, p):
        for k in range(19):
            colour = SPIN_COLOURS[k % len(SPIN_COLOURS)]
            self.at(p + k * 0.080, "spinner", lambda c=colour: self.paint("spinner", [(SPIN, c)]))
        px, py, pw, _ = PANEL
        for k in range(4):
            band = (px, py + 48 * k, pw, 48)
            fills = ([(SPIN, BG)] if k == 0 else []) + [(band, PANEL_COLOUR)]
            last = k == 3

            def step(fills=fills, last=last):
                self.paint("spinner", fills, final=last)
                if last:
                    self.done("spinner")

            self.at(p + 1.500 + k * 0.040, "spinner", step)

    def _toast(self, p):
        for k in range(1, 22):
            def step(k=k):
                old = toast_rect(k - 1, self.width, self.height) if k > 1 else None
                new = toast_rect(k, self.width, self.height)
                fills = ([(old, BG)] if old else []) + [(new, TOAST_COLOUR)]
                self.paint("toast", fills, final=k == 21)
                if k == 21:
                    self.done("toast")

            self.at(p + 0.100 + (k - 1) * 0.020, "toast", step)

    def _flash(self, p):
        lx, ly, lw, _ = LABEL
        for k in range(4):
            def step(k=k):
                self.paint("flash", [((lx, ly + 24 * k, lw, 24), LABEL_COLOUR)], final=k == 3)
                if k == 3:
                    self.done("flash")

            self.at(p + 0.050 + k * 0.020, "flash", step)

    def _cycle(self, name, rect, period, colour_of, k=0, base=None):
        """Paints colour_of(k) now, and the next at base + (k + 1) * period."""
        base = time.monotonic() if base is None else base
        self.paint(name, [(rect, colour_of(k))])
        self.at(base + (k + 1) * period, name, lambda: self._cycle(name, rect, period, colour_of, k + 1, base))

    def _endless(self, p):
        self._cycle("endless", ENDLESS, 0.033, lambda k: ((k * 37) % 256, (k * 91) % 256, 128), base=p)

    def _video(self, p):
        self._cycle("video", VIDEO, 0.033, lambda k: ((k * 13) % 256, 64, (255 - k * 13) % 256), base=p)

    def _caret(self, p):
        self._cycle("caret", CARET, 0.530, lambda k: CARET_COLOUR if k % 2 == 0 else BG, base=p)

    # -- control ------------------------------------------------------------------------------

    def control(self, cmd):
        self.log(type="control", **{k: v for k, v in cmd.items()})
        if "start" in cmd and cmd["start"] in ("video", "caret"):
            self.start(cmd["start"], time.monotonic())
        elif "stop" in cmd:
            self.stop(cmd["stop"])
        elif "draw" in cmd:
            x, y, w, h, r, g, b = cmd["draw"]
            self.paint("draw", [((x, y, w, h), (r, g, b))])
        elif "reload" in cmd:
            self.reload = cmd["reload"]
        elif "resize" in cmd:
            w, h = cmd["resize"]
            with self.timer_cv:
                self.running.clear()
            with self.changed:
                self.width, self.height = int(w), int(h)
                self._paint_start()
                self.resized += 1
                self.version += 1
                self.history = [(self.version, (0, 0, self.width, self.height))]
                mono = time.monotonic()
                self.changed.notify_all()
            self.log(mono=mono, type="change", what="resize", rects=[[0, 0, self.width, self.height]], final=False)
        elif cmd.get("reset"):
            with self.timer_cv:
                self.running.clear()
            with self.changed:
                self._paint_start()
                self.version += 1
                self.history.append((self.version, (0, 0, self.width, self.height)))
                del self.history[:-HISTORY]
                mono = time.monotonic()
                self.changed.notify_all()
            self.log(mono=mono, type="change", what="reset", rects=[[0, 0, self.width, self.height]], final=False)

    def key(self, keysym, down):
        self.log(type="key", keysym=keysym, down=down)
        fresh = self.reload if down and keysym == F5 else None
        if fresh:
            self.reload = None
            self.control({"draw": fresh})

    def control_loop(self, path):
        while True:
            with open(path, encoding="utf-8") as f:  # blocks until a writer opens it
                for line in f:
                    line = line.strip()
                    if not line:
                        continue
                    try:
                        self.control(json.loads(line))
                    except (ValueError, TypeError, KeyError) as e:
                        self.log(type="error", detail=f"control: {e}")

    def press(self, x, y):
        for name in TRIGGERS:
            tx, ty, tw, th = trigger_rect(name, self.height)
            if tx <= x < tx + tw and ty <= y < ty + th:
                p = time.monotonic()
                if self.start(name, p):
                    # Logged at the press's time, which comes before any of the scene's changes.
                    self.log(mono=p, type="scene", name=name, press=[x, y])
                return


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
        self.seen = 0
        self.resized = 0
        self.pending = False
        self.buttons = 0
        self.sizes = False  # asked for DesktopSize
        self.send_lock = threading.Lock()
        self.closed = False

    def handshake(self):
        d = self.desk
        self.conn.sendall(b"RFB 003.008\n")
        recv_exact(self.conn, 12)
        self.conn.sendall(b"\x01\x01")  # one security type: None
        if recv_exact(self.conn, 1) != b"\x01":
            raise EOFError
        self.conn.sendall(struct.pack(">I", 0))
        recv_exact(self.conn, 1)
        name = b"salsa-scenes"
        with d.lock:
            self.conn.sendall(struct.pack(">HH", d.width, d.height) + PIXEL_FORMAT + struct.pack(">I", len(name)) + name)
            self.seen, self.resized = d.version, d.resized

    def due(self):
        """What a waiting request gets now, or None; the desktop's lock is held."""
        d = self.desk
        if self.resized != d.resized and self.sizes:
            self.resized = d.resized
            self.seen = d.version
            return [struct.pack(">HHHHi", 0, 0, d.width, d.height, DESKTOP_SIZE)]
        if d.version <= self.seen:
            return None
        oldest = d.history[0][0] if d.history else d.version + 1
        if self.seen + 1 < oldest or self.resized != d.resized:
            self.resized = d.resized
            rects = [d.rect(0, 0, d.width, d.height)]
        else:
            rects = [d.rect(*r) for (v, r) in d.history if v > self.seen]
        self.seen = d.version
        return rects

    def ready(self):
        """A waiting request has something to get; the desktop's lock is held."""
        d = self.desk
        return self.pending and (d.version > self.seen or self.resized != d.resized)

    def watcher(self):
        """Answers a waiting incremental request once something changes. It waits without the send
        lock, then takes it (always before the desktop's) and looks again, so two sends never
        cross and the reader is never kept from the send lock."""
        d = self.desk
        while True:
            with d.changed:
                while not self.ready():
                    if self.closed:
                        return
                    d.changed.wait(0.5)
            with self.send_lock:
                with d.changed:
                    if not self.ready():
                        continue
                    rects = self.due()
                    if rects is None:
                        continue
                    self.pending = False
                self.conn.sendall(struct.pack(">BxH", 0, len(rects)) + b"".join(rects))

    def run(self):
        d = self.desk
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
                    self.sizes = DESKTOP_SIZE in encodings
                    d.log(type="encodings", list=encodings)
                elif kind == 3:
                    inc, x, y, w, h = struct.unpack(">BHHHH", recv_exact(self.conn, 9))
                    with self.send_lock:
                        with d.changed:
                            if not inc and self.resized == d.resized:
                                x, y = min(x, d.width), min(y, d.height)
                                w, h = min(w, d.width - x), min(h, d.height - y)
                                rects = [d.rect(x, y, w, h)] if w and h else []
                                self.seen = d.version
                            else:
                                rects = self.due()
                                if rects is None:
                                    rects = []
                                    self.pending = True
                                    d.changed.notify_all()
                        if rects:
                            self.conn.sendall(struct.pack(">BxH", 0, len(rects)) + b"".join(rects))
                elif kind == 4:
                    down, keysym = struct.unpack(">B2xI", recv_exact(self.conn, 7))
                    d.key(keysym, bool(down))
                elif kind == 5:
                    buttons, x, y = struct.unpack(">BHH", recv_exact(self.conn, 5))
                    d.log(type="pointer", x=x, y=y, buttons=buttons)
                    if buttons & 1 and not self.buttons & 1:
                        d.press(x, y)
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
            with d.changed:
                d.changed.notify_all()
            d.log(type="close")
            try:
                self.conn.close()
            except OSError:
                pass


def main():
    args = sys.argv[1:]
    size = "1024x768"
    if "--size" in args:
        i = args.index("--size")
        size = args[i + 1]
        del args[i:i + 2]
    port = 0
    if "--port" in args:
        i = args.index("--port")
        port = int(args[i + 1])
        del args[i:i + 2]
    if len(args) != 3:
        sys.exit("usage: scenes.py PORT_FILE LOG_FILE CONTROL_FIFO [--size WxH] [--port N]")
    width, height = (int(v) for v in size.split("x"))
    log = open(args[1], "a", encoding="utf-8")
    fifo = args[2]
    if not os.path.exists(fifo):
        os.mkfifo(fifo, 0o600)
    desk = Desktop(width, height, log)
    threading.Thread(target=desk.timer_loop, daemon=True).start()
    threading.Thread(target=desk.control_loop, args=(fifo,), daemon=True).start()
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", port))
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
