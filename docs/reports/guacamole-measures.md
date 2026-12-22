# Salsa and Guacamole 1.6 side by side, in numbers

Salsa aims for a remote desktop that "feels local". This report puts numbers on that beside
Apache Guacamole 1.6.0: for SSH, VNC and RDP, on the same targets, in the same browser, doing the
same work, the time from opening a connection to its first picture, the time from a key to the
picture that shows it, and the bandwidth between the browser and the product. Where Guacamole is
faster or lighter, it says so. It was measured in December 2026.

These are a lab's numbers, from one run on one network path. Nothing fails on a number: the check
`docs.measures` holds only that the numbers below are those of the recorded run beside this file,
[`guacamole-measures.json`](guacamole-measures.json), which names the commit and both products'
versions. A new run takes a pair of the two products set up as "How they were measured" says, and
the measuring tool, which isn't in this repository.

## In short

- **Input latency: level on all three,** within the spreads. From a key to its picture, SSH 43 ms
  against 49, VNC 92 against 93, RDP 77 against 76 (86 with Guacamole drawing the wallpaper too);
  medians of forty, the p10–p90 spreads overlapping on all three. Both include the rig's own 12 ms.
- **First picture: Salsa is quicker on SSH and RDP, and level on VNC.** SSH 527 ms against 610,
  VNC 402 against 388 (1.04 ×, the spreads overlapping: 393–764 against 384–412), RDP 3.2 s against
  4.9 s. Salsa dials the session's WebSocket while its launch and ticket are asked, and sends its
  `Open` behind its `Proof` rather than after `Welcome`. What is left on VNC, by step (below, "What
  follows"): about 14 ms at the median, in the steps after the connection, and three slow opens of
  ten.
- **Bandwidth: Salsa is lighter or level for most of the work.** Idle on all three is a quarter
  to a half of Guacamole's, both ways (0.8 to 1.3 kbit/s against 1.5 to 3.5). VNC's scrolling text
  (798 kbit/s down against 1305) and window drag (123 against 214) are lighter down, RDP's scrolling
  text far lighter (58 against 345), and SSH's scrolling text level down and half up. **Heavier:**
  RDP's window drag (1752 kbit/s down, 2.4 × Guacamole asking for the same wallpaper and themes;
  49 up against 25 to 27), VNC's typing (34 / 22 against 31 / 21) and its drag up (33 against 23),
  SSH's typing (22 / 21 against 16 / 20), and RDP's typing and scrolling text up (22 and 28 against
  20 to 22). What each costs and buys is under "What follows"; the list under the numbers has every
  case.
- **The run** (`20261211T060116Z`) went in two parts on one build: SSH, then VNC, RDP and RDP with
  wallpaper after Salsa was restarted on the pair. The data's `parts` names both; the numbers are
  one build's, each protocol measured on its own.

## The numbers

<!-- measures:begin (checks/docs/measures.py report writes this part) -->
Run `20261211T060116Z`: Salsa `0.1.0` at `344b44a2`, Guacamole `guacamole/guacamole@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40` (guacd `guacamole/guacd@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f`), measured by the measuring tool at `96bea36e`; Chromium 156.0.8078.4 (Playwright's, headless), 1280×800. The data: [`guacamole-measures.json`](guacamole-measures.json).

The rig's own floor (a key to its picture on a page that draws at once, no network): 12 ms (4–18, n=20). The network path's round trip (the least the pair's host's TCP saw on each of the browser's connections to the product, `ss -ti`, while each protocol's session was open): Salsa 23 ms (22–24, n=6), Guacamole 25 ms (23–26, n=24).

Each protocol's measures held the machine's lock (GATE_TURN), which every check run and browser run takes, so none ran beside them; it was given up between protocols (SSH waited 428 s and held it 13 min, VNC waited 345 s and held it 17 min, RDP waited 591 s and held it 23 min, RDP, Guacamole with wallpaper and themes waited 246 s and held it 11 min). This machine (7 cores) while it went: 11 % of its CPU busy (p90 54 %, the run's own browser included), the 1-minute load 1.52 (max 8.00), sampled every 10 s, n=385.

**Time to a first picture and input latency:** the median, (p10–p90) and the number of samples.

| Protocol | Measure | Salsa | Guacamole |
|---|---|---|---|
| SSH | first picture | 527 ms (507–883, n=10) | 610 ms (592–674, n=10) |
| SSH | input latency | 43 ms (35–50, n=40) | 49 ms (43–62, n=40) |
| VNC | first picture | 402 ms (393–764, n=10) | 388 ms (384–412, n=10) |
| VNC | input latency | 92 ms (80–97, n=40) | 93 ms (85–108, n=40) |
| RDP | first picture | 3194 ms (3104–3847, n=10) | 4895 ms (4760–4996, n=10) |
| RDP | input latency | 77 ms (56–89, n=40) | 76 ms (57–96, n=40) |
| RDP, Guacamole with wallpaper and themes | first picture | – | 5102 ms (5068–5331, n=10) |
| RDP, Guacamole with wallpaper and themes | input latency | – | 86 ms (59–101, n=40) |

**Bandwidth:** kbit/s between the browser and the product, as the pair's host counted the IP bytes, the median and (min–max) over the repeats.

| Protocol | Work | Salsa down | Salsa up | Guacamole down | Guacamole up |
|---|---|---|---|---|---|
| SSH | idle (30 s, ×3) | 0.8 (0.8–0.8) | 1.2 (1.2–1.3) | 3.0 (3.0–3.2) | 3.5 (3.5–3.6) |
| SSH | typing (20 s, ×3) | 22 (21–22) | 21 (21–21) | 16 (16–18) | 20 (20–21) |
| SSH | scrolling text (20 s, ×3) | 45 (45–46) | 17 (16–17) | 46 (45–47) | 33 (32–33) |
| VNC | idle (30 s, ×3) | 0.9 (0.8–0.9) | 1.3 (1.3–1.3) | 1.7 (1.7–1.7) | 2.5 (2.5–2.5) |
| VNC | typing (20 s, ×3) | 34 (34–34) | 22 (22–22) | 31 (30–32) | 21 (21–21) |
| VNC | scrolling text (20 s, ×3) | 798 (786–801) | 24 (24–24) | 1305 (1226–1342) | 34 (32–34) |
| VNC | a window dragged (20 s, ×3) | 123 (110–129) | 33 (31–33) | 214 (210–260) | 23 (23–24) |
| RDP | idle (30 s, ×3) | 0.9 (0.8–0.9) | 1.3 (1.2–1.3) | 1.6 (1.5–2.1) | 2.4 (2.3–2.5) |
| RDP | typing (20 s, ×3) | 17 (17–17) | 22 (22–22) | 18 (18–19) | 20 (20–21) |
| RDP | scrolling text (20 s, ×3) | 58 (56–60) | 28 (27–28) | 345 (321–396) | 22 (22–23) |
| RDP | a window dragged (20 s, ×3) | 1752 (1740–1788) | 49 (49–49) | 101 (96–102) | 25 (25–25) |
| RDP, Guacamole with wallpaper and themes | idle (30 s, ×3) | – | – | 1.5 (1.5–1.7) | 2.4 (2.3–2.4) |
| RDP, Guacamole with wallpaper and themes | typing (20 s, ×3) | – | – | 20 (19–20) | 21 (21–21) |
| RDP, Guacamole with wallpaper and themes | scrolling text (20 s, ×3) | – | – | 380 (370–415) | 22 (22–23) |
| RDP, Guacamole with wallpaper and themes | a window dragged (20 s, ×3) | – | – | 736 (659–765) | 27 (26–28) |

**Where Salsa is slower or heavier**, by the medians above (each against every Guacamole row of its protocol, with Salsa's median over Guacamole's):

- SSH, typing, down: Salsa 22 kbit/s, Guacamole 16 (1.4 ×)
- SSH, typing, up: Salsa 21 kbit/s, Guacamole 20 (1.04 ×)
- VNC, first picture: Salsa 402 ms, Guacamole 388 (1.04 ×; the spreads overlap)
- VNC, typing, down: Salsa 34 kbit/s, Guacamole 31 (1.08 ×)
- VNC, typing, up: Salsa 22 kbit/s, Guacamole 21 (1.04 ×)
- VNC, a window dragged, up: Salsa 33 kbit/s, Guacamole 23 (1.4 ×)
- RDP, input latency: Salsa 77 ms, Guacamole 76 (1.01 ×; the spreads overlap), Guacamole with wallpaper and themes 86 (0.9 ×; the spreads overlap)
- RDP, typing, up: Salsa 22 kbit/s, Guacamole 20 (1.07 ×), Guacamole with wallpaper and themes 21 (1.06 ×)
- RDP, scrolling text, up: Salsa 28 kbit/s, Guacamole 22 (1.3 ×), Guacamole with wallpaper and themes 22 (1.3 ×)
- RDP, a window dragged, down: Salsa 1752 kbit/s, Guacamole 101 (17.3 ×), Guacamole with wallpaper and themes 736 (2.4 ×)
- RDP, a window dragged, up: Salsa 49 kbit/s, Guacamole 25 (1.9 ×), Guacamole with wallpaper and themes 27 (1.8 ×)

**Where Salsa is quicker or lighter:**

- SSH, first picture: Salsa 527 ms, Guacamole 610 (0.9 ×; the spreads overlap)
- SSH, input latency: Salsa 43 ms, Guacamole 49 (0.9 ×; the spreads overlap)
- SSH, idle, down: Salsa 0.8 kbit/s, Guacamole 3.0 (0.3 ×)
- SSH, idle, up: Salsa 1.2 kbit/s, Guacamole 3.5 (0.4 ×)
- SSH, scrolling text, down: Salsa 45 kbit/s, Guacamole 46 (0.99 ×; the spreads overlap)
- SSH, scrolling text, up: Salsa 17 kbit/s, Guacamole 33 (0.5 ×)
- VNC, input latency: Salsa 92 ms, Guacamole 93 (0.99 ×; the spreads overlap)
- VNC, idle, down: Salsa 0.9 kbit/s, Guacamole 1.7 (0.5 ×)
- VNC, idle, up: Salsa 1.3 kbit/s, Guacamole 2.5 (0.5 ×)
- VNC, scrolling text, down: Salsa 798 kbit/s, Guacamole 1305 (0.6 ×)
- VNC, scrolling text, up: Salsa 24 kbit/s, Guacamole 34 (0.7 ×)
- VNC, a window dragged, down: Salsa 123 kbit/s, Guacamole 214 (0.6 ×)
- RDP, first picture: Salsa 3194 ms, Guacamole 4895 (0.7 ×), Guacamole with wallpaper and themes 5102 (0.6 ×)
- RDP, idle, down: Salsa 0.9 kbit/s, Guacamole 1.6 (0.6 ×), Guacamole with wallpaper and themes 1.5 (0.6 ×)
- RDP, idle, up: Salsa 1.3 kbit/s, Guacamole 2.4 (0.5 ×), Guacamole with wallpaper and themes 2.4 (0.5 ×)
- RDP, typing, down: Salsa 17 kbit/s, Guacamole 18 (0.92 ×), Guacamole with wallpaper and themes 20 (0.9 ×)
- RDP, scrolling text, down: Salsa 58 kbit/s, Guacamole 345 (0.2 ×), Guacamole with wallpaper and themes 380 (0.2 ×)
<!-- measures:end -->

## How they were measured

**The pair** is one AWS `t4g.large` (Graviton) that runs Salsa, built from the commit named above,
beside Apache's `guacamole/guacd:1.6.0` and `guacamole/guacamole:1.6.0` images
(PostgreSQL, nginx in front). The targets are an Ubuntu 24.04 `t3.small` (sshd; TigerVNC's Xvnc,
1600 × 900, with Xfce) and a Windows Server 2025 `t3.large` (RDP with NLA), which both products
reach on their private addresses in one subnet. Both products record every session: Salsa always,
Guacamole because the pair gives each connection a recording path.

**The browser** is one headless Chromium (Playwright's), 1280 × 800, signed in to both products,
on a 7-core arm64 machine that reaches the pair in AWS over the internet, through an egress proxy
of its own network (below, "One network path"). The work runs
in one product, then the other, for each protocol in turn. For everything after the first picture,
Salsa's session is in its own Full screen, so that both products show the remote screen at
1280 × 800, one remote pixel to a page pixel (Guacamole's session fills the page). An RDP desktop
takes that size in both; the VNC desktop stays 1600 × 900, of which both show the top left. The
browser's window is the viewport's size (`--window-size`): headless Chromium's is otherwise
800 × 600, and a full screen then crops the screencast to it. Every time below is read from frames of 1280 × 800 for both products: the run records each
one's sizes, and the check refuses a run whose sizes differ.

**The machine to itself.** The browser's machine also runs builds and tests. Each protocol's
measures hold its lock on check runs and browser runs (`GATE_TURN`, the optional hook the checks'
tooling takes), alone, in a browser run of their own, so none ran beside them. The lock is given up
between protocols; the numbers' heading says how long each protocol waited for it and held it. A
build doesn't take the lock, so the run also records the machine's CPU and load while each protocol
held it, which are under the numbers' heading, with its number of cores.

**The pictures** are DevTools' screencast of the page (`Page.startScreencast`): the compositor's
frames, each with its time, about 60 a second. The measuring tool reads them the same way
for both products, in the rectangle of the product's session (Salsa's `<salsa-terminal>` or
`<salsa-desktop>`, Guacamole's display), every second pixel of every second row, two pixels
differing when a channel differs by more than 48 (JPEG's noise stays under it).

- **Time to a first picture:** the product's home page is loaded, then a click on the connection.
  The time is from the click to the first frame that shows 90 % of what the session settles to
  (the settled picture's pixels other than its background colour). Settled means the session said
  it was connected (Salsa's `salsa-ready` event, Guacamole's status dialog gone) and its picture
  then held still for 1.5 s (2.5 s, and at least 8 s from the click, for RDP: Windows shows its
  Welcome first). Each of the ten opens is a page of its own and a new connection, after one that
  isn't counted. Sign-in isn't in it.
- **Input latency:** forty keys (`x`) typed into a shell: the SSH session's own, and on the
  desktops a terminal window (xfce4-terminal on VNC, a cmd console on RDP) that a scene puts in the
  middle of the screen. The time is from the key's DevTools input event to the first frame that
  shows half of what the key changed (the frame before the key against the frame once the picture
  settled). A key whose picture never changed is counted as "not seen".
- **Bandwidth:** the IP bytes both ways between the browser and the product's port (Salsa's TCP and
  UDP 8443, Guacamole's TCP 8444), counted by nftables on the pair's host, over three runs each of:
  idle (30 s, the session open and nothing done), typing (20 s, ten keys a second into the shell),
  scrolling text (20 s, a line of 64 characters every 20 ms printed in the shell or terminal
  window) and, on the desktops, a window dragged (20 s, the terminal window dragged by its title
  bar 240 px and back, about a pixel a millisecond).

**The rig's own floor** is the same measure of input latency on a page that draws at the keydown,
with no network: the time Chromium itself takes from the input event to a frame, plus the
screencast's quantisation. Every latency above includes it.

**The rig's keys.** A chord's letter goes lowercase (`Control+u`), as a keyboard sends it with no
Shift. Playwright's `Control+U` is a `U` with no Shift, which no keyboard sends: Salsa passes the
keysym on, TigerVNC presses Shift to type the `U`, and the terminal takes Ctrl+Shift+U, GTK's
Unicode entry, which swallows the keys after it.

### Where this differs from the validation rig

`docs/design/validation.md` §1 describes the rig Salsa's own numbers come from. This one is
simpler, and the same for both products:

- **Not glass to glass.** §1 injects input with a USB HID microcontroller and sees the panel with a
  photodiode. Here input enters at DevTools (after the OS's input stack) and the picture is the
  compositor's frame (before scan-out and the panel), so the numbers leave out the keyboard, the
  OS, the display and the panel. What they cover is the browser, the network, the gateway and the
  target, which is where the two products differ.
- **Frames, not Perfetto.** §1's browser-internal timing is Perfetto's; here a frame's time is the
  screencast's, about 16.7 ms apart, so a time is known to a frame.
- **No gateway timestamps and no field telemetry.** §1's T1 (SO_TIMESTAMPING) and per-frame
  telemetry are Salsa's own; Guacamole has neither, so nothing here uses them.
- **One network path, not §2's matrix.** No netem, no loss, no rate cap: the browser's machine to
  the pair, a round trip of about 25 to 30 ms, which the run records as the pair's host's TCP sees
  it (`ss -ti` on the browser's connections, each one's least round trip: under the numbers'
  heading). A TCP connect from the browser's machine says nothing of it: its egress goes through a
  local proxy, which accepts a connection at once and makes its own onward. What the browser pays for a new connection shows it: about 180 ms to a TLS
  connection's WebSocket with either product. A longer path would add its round trips to both
  products' first picture and latency.
- **Headless Chromium, software rendering.** No GPU and no proprietary codecs (Playwright's
  Chromium has no H.264): each product draws with what it chooses in such a browser.

## What couldn't be compared, and why

- **RDP's picture isn't the same picture by default.** Salsa's sessions ask Windows for the
  wallpaper and themes (IronRDP's performance flags, less font smoothing: `salsa-adapter`'s
  `rdp/connect.rs`); Guacamole's defaults turn both off, so its desktop is black and flat and
  cheaper to send. The run measures Guacamole a second time on a connection that asks for them
  (`pair-rdp-full`, its `enable-wallpaper` and `enable-theming`): the row "RDP, Guacamole with
  wallpaper and themes", which is the like-for-like one for RDP's drag and first picture. Both
  drag windows as an outline (full-window drag off in both).
- **The SSH sign-in differs.** Salsa logs in to the target with a certificate from its CA,
  Guacamole with the password, as the pair sets them up. Both are each product's way.
- **Salsa's typeahead was at its threshold.** It shows predicted keys above a 30 ms round trip,
  which is about this path's: the page numbered its keys in the SSH session, which it does only
  while typeahead could show. Salsa's SSH latency,
  43 ms, is about the round trip and the rig's floor (23 to 25 + 12), the echo's time rather than
  a prediction's. On a longer path
  it would draw keys before the target echoes them; Guacamole has nothing like it. Measuring that
  needs §2's network matrix, which the pair doesn't have. The numbering costs bytes: below,
  "What follows", SSH typing.
- **Salsa's WebTransport.** Every Salsa session in the run went over WSS: the run records each
  counted open's transport (`transports` in the data), and all thirty were `wss`. The reason is the
  network of the browser's machine, not the pair: it sends no UDP out, so WebTransport's handshake
  to the pair's UDP 8443 never gets an answer. A person on a network that drops UDP is in the same
  place. The app remembers such an edge for an hour and offers its sessions WSS alone meanwhile, so
  only the first open there pays the race's 250 ms head start: in this
  run, each protocol's warm-up open, which isn't counted (SSH's took 1.7 s, its counted opens
  0.5 to 1.0). The warm-up remembered the edge: no counted open raced, and each dialed its
  WebSocket ahead of its ticket (above, "What follows", first picture on VNC). Salsa over QUIC isn't
  measured here: this machine can't reach it. The byte counts take in both (Salsa's TCP and UDP
  8443).
- **The VNC desktop is bigger than the view.** Xvnc's 1600 × 900 is shown at one to one, the top
  left 1280 × 800 of it in both. Both send the whole framebuffer's changes whatever is in view.
  Salsa fits a desktop larger than its box to it by default (`zoom`); the measure
  sets its desktop to 100% in the Full screen, as Guacamole shows it, so that the drag finds the
  scene's title bar.
- **A sharper picture isn't measured.** Bytes are counted, not what they buy: text sharpness, the
  codec's quality, frame rate. Where Salsa is heavier, part of it may be a sharper picture.
- **Sign-in and reconnects.** The first picture starts at a click in a signed-in home page; signing
  in isn't timed. The RDP opens after the first reconnect to the user's disconnected session
  (Windows shows its Welcome, then the desktop), which is what a person reopening a desktop sees.

## What follows where Salsa is slower or heavier

The list under the numbers ("Where Salsa is slower or heavier") is made from the run's data, so it
names every case. Below is what each is made of and what it buys. The looks by step and by message
were made on the pair right after the run, in the same browser (for the opens, Performance resource
timings and the element's `salsa-status` events from the page's click, and Salsa's log on the
host).

- **First picture on VNC** (402 ms against 388, 1.04 ×, the spreads overlapping; SSH is quicker,
  527 against 610). The session's WebSocket is dialed while the launch and the ticket are asked
  (where the page knows its connection will be WSS: it remembers WebTransport lost to the edge, as
  this network teaches it; `transport-memory.ts`), and its `Open` goes behind its `Proof`, in the
  same flight. By step, from the click, medians of eight opens each, right after the run, in ms:

  | Step | Salsa SSH | Salsa VNC |
  |---|---|---|
  | the launch asked, and the WebSocket made beside it | 46 | 49 |
  | the launch answered; the ticket answered | 105; 192 | 100; 197 |
  | the WebSocket open: `Hello` | 218 | 221 |
  | `Challenge`; `Proof` and `Open` sent together | 256 | 262 |
  | `Welcome` | 295 | 296 |
  | `Opened` (the element's `open`) | 493 | 353 |
  | `salsa-ready` | 515 | 421 |

  (Guacamole's, from an earlier run: a token at 4 ms, its WebSocket made at 182 and open at
  250, its display shown 33 ms after.) The WebSocket's TLS through the proxy, about 170 ms, runs
  beside the requests and ends a little after the ticket, so the requests are off the critical
  path: putting the launch and the ticket in one request would save nothing here. What VNC still pays after its connection opens that Guacamole's tunnel doesn't, about
  200 ms in all against Guacamole's about 130 to its picture:
  - **the proof's round trip** (`Hello` to `Challenge`, about 40 ms): the edge's nonce, which proof
    of possession signs (SWP §7). Signing a nonce the client makes would let `Proof` go with
    `Hello`; that changes what the proof proves, so it isn't done;
  - **the open on the target** (`Proof` and `Open` to `Opened`, about 90 ms): a round trip, the
    adapter, its sandbox and RFB's handshake;
  - **the first picture** (`Opened` to `salsa-ready`, about 70 ms): RFB's first update, read and
    composed, then its first access unit at the edge, and the page's decode. Part of it was
    OpenH264's start, which now happens ahead of the picture (below).

  **The encoder started before the picture** (measured on a local stand-in for this desktop, at
  the same 1192 × 712, not on the pair). Of the first access unit's 13 ms in `salsa encode`,
  about 5 were the kernel's: a new encoder's memory and that of the decoder `salsa encode` keeps of
  what the viewers show, faulted in at their first use (about 3,100 and 3,600 pages; a 64 × 64
  OpenH264 encode at the process's start, tried first, saved none of it). `salsa frame` now sends
  the picture's `Geometry` as soon as the surface exists, right after `Opened`, rather than with
  the first picture, and `salsa encode` makes the stream's encoder and decoder then, from the black
  picture, while RFB's first update is on its way (about 30 ms here): the first access unit took
  8 ms rather than 13. Medians of eleven opens over WSS, before and after:

  | On the stand-in | before | after |
  |---|---|---|
  | `Opened` to OpenH264's start, at the edge | 34 | 1 |
  | `Opened` to the first access unit, at the edge | 42.5 | 39.0 |
  | `Opened` to `salsa-ready`, in the page | 48 | 42 |

  What it costs: the first access unit is the encoder's second IDR, whose rate control starts from
  the black one's, so it is sharper and larger (13.9 kB against 9.5 here); the access units after
  it are as before. The rest of `Opened` to the picture on the stand-in is RFB's first update read
  and composed (about 30 ms, in a debug build), the picture's conversion (about 4 ms)
  and the IDR's encode and decode (about 4).

  Three of the ten counted VNC opens took 740, 764 and 2540 ms (and SSH's two of ten, 883 and 1034,
  Guacamole's SSH one, 1013); the eight opens by step just after had none, so they aren't in any
  step above. On SSH the steps are the same until `Opened`, which waits for the login with a
  certificate and the shell (about 200 ms after the `Open`), and its first output follows at once.
- **SSH typing** (22 kbit/s down against 16, 21 up against 20): typeahead's numbering. On this path, at
  typeahead's 30 ms threshold, the page numbers its keys, and each key's echo comes in two diffs:
  one that acknowledges the key's number, one with its character (18.4 diffs a second
  for 10 keys, each acknowledged up). On a 1 ms path a key is one diff. What it buys: the page
  knows which keys the target has echoed, so it can draw a prediction and take it back. The lever
  left is the acknowledgement and the echo in one diff when they come together. Up, a kbit/s
  over Guacamole's, 21 against 20: about what one run differs from the next.
- **VNC typing** (34 / 22 against 31 / 21): one H.264 access unit a key, about 250 bytes,
  and up, each key's press and release and one `Presented` an access
  unit. Down is 1.1 × Guacamole's, which sends the glyph's changed pixels as an image. What it
  buys: one codec for every picture of the desktop, a video's included, at the same quality.
- **VNC's window drag, up** (33 against 23; down is about half Guacamole's, 123 against 214): a `Pointer` message for each
  move (21 a second) and a `Presented` for each access unit (13 a second), each a WebSocket message
  and a TCP segment of its own. Down, about 14 kbit/s of the drag's 120 is the cursor's shape, sent again
  each time Xfce changes it (the move cursor, then the arrow: about once a second here); a cache of
  shapes the page has seen would save it.
- **VNC's scrolling text** is lighter, 798 kbit/s against 1305. The opener's stream goes at most
  15 pictures a second while nobody is at the keys and the picture looks like text; a video keeps
  its frame rate. What the picture gives up: smoothness of text scrolling
  while nobody types; each picture is as sharp as before.
- **RDP's window drag** (1752 kbit/s down against 736 with wallpaper and themes, 101 without;
  49 up against 25 to 27). Down is Windows' own codec stream: a count by message found 1627 kbit/s of packed
  payloads (`Packed`, t14) and none sent unpacked, at about 25 frames a second. Guacamole decodes Windows' pictures and sends the pixels that changed,
  re-encoded; Salsa passes Windows' encoding through, which the gateway never decodes outside
  `salsa frame`'s sandbox, and which ends at Windows' full quality (the Progressive codec's last
  pass). That is what the 2.4 × buys; a lighter drag would mean asking Windows for less (a lower
  quality or frame rate while the picture moves), which is a product choice, not taken here. Up: a `Pointer`
  for each move and one WebSocket message a frame for its `Received` and `Presented`, 48 messages
  a second against Guacamole's mouse and sync instructions.
- **RDP's typing and scrolling text, up** (22 and 28 against 20 to 22): a key is two messages up
  (press and release, as in Guacamole), and each frame's feedback one more. Down, both are lighter
  than Guacamole's.
- **Input latency** is level on all three (SSH 43 against 49, VNC 92 against 93, RDP 77 against
  76 and 86), within the spreads: nothing here says either is quicker by a margin a person would
  feel on this path. RDP's is a millisecond over Guacamole's without wallpaper, which the list
  above names as slower: within one run's noise.
