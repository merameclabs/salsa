# Salsa and Apache Guacamole: the benchmark

Salsa and Apache Guacamole 1.6.0 on one machine, on the same three targets (an SSH shell, a VNC
desktop, an RDP desktop), in the same headless browser, behind a network link shaped with real
packets. [`bench/`](../../bench/README.md) is the tool, and anyone can run it again:

```sh
nix develop -c just release
nix develop .#bench -c bench/run up
nix develop .#bench -c bench/run measure --out bench/results/latest.json
nix develop .#bench -c bench/run report --readme
```

Everything between the two marks below is written by `bench/run report --readme` from
[`bench/results/latest.json`](../../bench/results/latest.json), which holds every sample of the
run, and the check `bench.report` fails when the two differ. Nothing fails on a number: where
Guacamole leads, the page says so, in a list of its own.

## How to read it

- **One product at a time.** Every measure is taken with one product's session open and the
  other's closed, and the two take turns at going first.
- **A row** is one indicator for one protocol on one profile of the link: each product's median,
  its p10 to p90 and the number of samples.
- **Who leads a row:** a lead counts when the medians differ by more than 5 % of the larger, or
  when both have at least three samples and their p10 to p90 spreads don't overlap. Otherwise
  the row is level. A row one product has no number for is in no count.
- **The profiles** are `bench/profiles.toml`'s: `lan` (unshaped), `broadband` (20 ms round trip,
  50/20 Mbit/s), `transcontinental` (120 ms, 20/10), `lossy-wifi` (40 ms, 4 ms jitter, 2 % loss
  each way, 20/10), `mobile` (150 ms, 20 ms jitter, 1 % loss, 5/1) and `constrained` (250 ms,
  1 Mbit/s / 512 kbit/s). The run measures what each really delivered before it starts.

## What each indicator is

- **First picture, web client cached:** from a click on the connection in the product's home page
  to the first frame that shows 90 % of what the session settles to, in a page of its own, after
  one open that isn't counted. **Empty cache:** the same from a navigation to the session's
  address in a browser profile that has cached nothing, so it includes downloading the web
  client; with the bytes that crossed the link by then, the requests, and the web client's code
  (JavaScript, WebAssembly, CSS) as sent and unpacked.
- **Key to picture:** from a key's DevTools event to the first frame that shows half of what it
  changed, in a shell: the SSH session's own, or a terminal on the desktop. Salsa's SSH terminal
  is measured as it ships, with its typeahead, which draws a predicted key before the target
  echoes it once the round trip is long enough: that is the product's behaviour, and the number
  is the time to the picture a person sees. The page doesn't say when the echo itself came, so
  that isn't here.
- **Bandwidth:** the bits a second that crossed the link each way, counted on the browser's end
  of it, over a timed piece of work: idle, typing (10 keys a second), text scrolling (a line
  every 20 ms), a window dragged by its title bar, and a 480 × 360 video in a window at 30 frames
  a second. On `lan` and `broadband`, where the link's rate doesn't cap it.
- **Motion:** the video's frames each carry the time they were made, in big blocks that survive
  any coding. Read from the page's pictures: the distinct frames shown a second, the longest
  time with no new frame, and the median age of a frame when it first showed (which includes
  the time the target's own screen takes to show it; the run records that).
- **Settled picture against the target's:** a screen of small type. A video is shown over it and
  then removed, and the page's picture of the session (a PNG screenshot of its box, the real
  pixels) is compared with the target's own framebuffer, taken at the same moment at the end of
  the wait: PSNR, SSIM and the share of pixels that are exactly the same. **Time to sharp:** the
  time from the video's removal (when its window was told to go: the target's screen is without
  it within 25 ms) until the page's picture is within 45 dB PSNR of the target's framebuffer,
  taken with it, and stays so to the end of the wait (6 s; 15 s on a link of 2 Mbit/s or less).
  A try that never gets there has no time: the table of tries says how close it came. The
  video must have shown in the page before its removal is timed, and the page is watched for
  the whole wait: a product that is seconds behind on a slow link shows the video's last
  seconds after the removal, and is sharp only after them.
- **Back after an outage:** with a desktop's session open and the video playing, every packet is
  dropped both ways for 5 s, then for 20 s: the time from the link's return to a frame made
  after it. Nothing touches the page meanwhile. The table further down says whether it was the
  same session and whether a person had to act; an SSH session's 20 s outage is there too, for
  whether the same shell was there after it.
- **Server:** the memory (PSS) of each product's whole process tree, idle and with one session
  open; its CPU over each piece of work, as a share of one core (below); the time from its processes'
  start to its first HTTPS 200; and what it takes on disk (Salsa: its binary and the shared
  libraries it loads; Guacamole: guacd with its libraries, Tomcat, a Java runtime and the web
  application, or in docker mode Apache's two images).
- **Browser:** the CPU of every browser process over the typing and the video, as a share of one
  core, and the page's JavaScript heap at their end.
- **CPU, how it is read:** the run time the scheduler gave each thread (`/proc/PID/task/TID/schedstat`,
  in nanoseconds), summed over every thread of every process of the tree, read at the work's
  start and at its end. One reading and one sum serve both products' servers and the browser.
  A thread that starts meanwhile counts whole; threads that end meanwhile are counted from the
  tree's ticks. Where a thread's `schedstat` can't be read the tree's ticks (a hundredth of a
  second each) are used, and the run's notes say so.

## What the numbers can't say

- **The RDP host is xrdp, not Windows:** TLS without NLA, no Windows logon, no H.264 from the
  host. Against Windows both products' opens are slower and their pictures differ.
- **It is one machine.** The browser, both products and the desktops share its cores, and all
  video is decoded in software in a headless browser. The page says how busy the machine was.
  A run whose machine had 90 % or more of its CPU busy at the 90th percentile of the run measured
  how that machine shared its cores, not the products: the page says so, and the workflow
  publishes no such run (its results stay with the workflow's run). A hosted runner of two cores
  is sometimes such a machine. On one, with every core taken, Salsa's video (AV1 coded and
  decoded in software) fell behind Guacamole's pictures in how old a moving frame was, and in
  the browser's CPU; with cores to spare it leads both.
- **The pictures are read from DevTools' screencast,** which gives at most about 60 frames a
  second and has a cost of its own, in the browser's CPU: a JPEG of the whole page a frame, and
  Salsa's page is the larger, since its session is a box inside its app. Typing is measured with
  no screencast, since nothing reads its pictures. The video's browser CPU includes it, for both.
- **A session that failed under its work has no number for it,** and is listed.
- **A frame's age is less the target's own delay** in showing it, which is measured before each
  watch (by dumping the target's screen) to within a frame's time or so.
- **Salsa's terminal and desktops draw with WebGL,** which this headless browser does in
  software: its browser CPU, and its key to picture on a fast link, are of that browser, not of
  one with a GPU.
- **The transport is Salsa's own choice each time,** and the app remembers a link where
  WebTransport lost the race: the table of how its sessions travelled says what each profile got.

## The run

<!-- bench:begin -->
Run `2027-01-01T09:26:19Z`: Salsa `salsa 0.2.0` at `75e6b5328493`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **198** / 322 | **223** / 252 | **389** / 2715 | Salsa 18, level 0, Guacamole 0 |
| First picture, empty cache, ms | mobile | **3018** / 9807 | **3189** / 8466 | **2922** / 10836 | Salsa 5, level 0, Guacamole 1 |
| Key to picture, ms | broadband | **13.1** / 37.2 | **44.6** / 61.4 | **45.4** / 61.9 | Salsa 17, level 1, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.832** / 3.59 | **0.83** / 1.85 | **1.03** / 1.95 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.1** / 32.9 | **34.6** / 42.1 | **27.2** / 35.4 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.3** / 126 | **269** / 1606 | **94** / 928 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **176** / 656 | 485 / **453** | Salsa 2, level 1, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3533** / 9508 | **850** / 7803 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 62 / 60 | **54** / 80 | Salsa 9, level 1, Guacamole 2 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 53.8 | **60.7** / 26.5 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | **1476** / 4926 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **664** / 3183 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **12993** / 17972 | **13272** / 17585 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **95.8** / 327 | **162** / 314 | **133** / 326 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **54.5** / 82.1 | **20.1** / 72.1 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **70.1** / 77 | **45.8** / 66.2 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **317** / 1398 | **294** / 1398 | **294** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **28.9** / 3532 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 203, level 13, Guacamole leads 6, of 222 rows.**

## Side by side

Short clips of both products doing the same thing, recorded one after the other on the same link and put side by side at their true speed, Salsa on the left. The line under each product is read from its own pictures in that clip (bench/README.md, "The videos"), so it is that recording's number, not the tables' median. Each animation links to the whole video.

**A video playing in a window of a VNC desktop, over a LAN** (`lan`)

[![A video playing in a window of a VNC desktop, over a LAN: Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-lan.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-lan.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-lan-sheet.png)

**A video playing in a window of a VNC desktop, over home broadband (50 Mbit/s, 20 ms)** (`broadband`)

[![A video playing in a window of a VNC desktop, over home broadband (50 Mbit/s, 20 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-broadband.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-broadband.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-broadband-sheet.png)

**A video playing in a window of a VNC desktop, over across a continent (120 ms)** (`transcontinental`)

[![A video playing in a window of a VNC desktop, over across a continent (120 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-transcontinental.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-transcontinental.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-transcontinental-sheet.png)

**A video playing in a window of a VNC desktop, over lossy Wi-Fi (2 % loss)** (`lossy-wifi`)

[![A video playing in a window of a VNC desktop, over lossy Wi-Fi (2 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-lossy-wifi.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-lossy-wifi.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-lossy-wifi-sheet.png)

**A video playing in a window of a VNC desktop, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![A video playing in a window of a VNC desktop, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-mobile.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-mobile-sheet.png)

**A video playing in a window of a VNC desktop, over a 1 Mbit/s link (250 ms)** (`constrained`)

[![A video playing in a window of a VNC desktop, over a 1 Mbit/s link (250 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-constrained.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-constrained.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-vnc-constrained-sheet.png)

**A line typed in an SSH terminal, over across a continent (120 ms)** (`transcontinental`)

[![A line typed in an SSH terminal, over across a continent (120 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-transcontinental.webp)](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-transcontinental.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-transcontinental-sheet.png)

**A line typed in an SSH terminal, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![A line typed in an SSH terminal, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-mobile.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-mobile-sheet.png)

**A line typed in an SSH terminal, over a 1 Mbit/s link (250 ms)** (`constrained`)

[![A line typed in an SSH terminal, over a 1 Mbit/s link (250 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-constrained.webp)](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-constrained.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-constrained-sheet.png)

**An RDP connection opened from the home page, over home broadband (50 Mbit/s, 20 ms)** (`broadband`)

[![An RDP connection opened from the home page, over home broadband (50 Mbit/s, 20 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-broadband.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-broadband.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-broadband-sheet.png)

**An RDP connection opened from the home page, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![An RDP connection opened from the home page, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-mobile.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/open-rdp-mobile-sheet.png)

**A video playing in a window of a RDP desktop, over lossy Wi-Fi (2 % loss)** (`lossy-wifi`)

[![A video playing in a window of a RDP desktop, over lossy Wi-Fi (2 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-lossy-wifi.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-lossy-wifi.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-lossy-wifi-sheet.png)

**A video playing in a window of a RDP desktop, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![A video playing in a window of a RDP desktop, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-mobile.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-mobile-sheet.png)

**A video playing in a window of a RDP desktop, over a 1 Mbit/s link (250 ms)** (`constrained`)

[![A video playing in a window of a RDP desktop, over a 1 Mbit/s link (250 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-constrained.webp)](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-constrained.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/motion-rdp-constrained-sheet.png)

**A line typed in an SSH terminal, over a LAN** (`lan`)

[![A line typed in an SSH terminal, over a LAN: Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-lan.webp)](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-lan.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/typing-ssh-lan-sheet.png)

**An VNC connection opened from the home page, over home broadband (50 Mbit/s, 20 ms)** (`broadband`)

[![An VNC connection opened from the home page, over home broadband (50 Mbit/s, 20 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-vnc-broadband.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-vnc-broadband.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/open-vnc-broadband-sheet.png)

**An VNC connection opened from the home page, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![An VNC connection opened from the home page, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-vnc-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-vnc-mobile.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/open-vnc-mobile-sheet.png)

**An SSH connection opened from the home page, over home broadband (50 Mbit/s, 20 ms)** (`broadband`)

[![An SSH connection opened from the home page, over home broadband (50 Mbit/s, 20 ms): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-ssh-broadband.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-ssh-broadband.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/open-ssh-broadband-sheet.png)

**An SSH connection opened from the home page, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss)** (`mobile`)

[![An SSH connection opened from the home page, over a phone's hotspot (5 Mbit/s, 150 ms, 1 % loss): Salsa on the left, Guacamole on the right](https://github.com/merameclabs/salsa/raw/bench-media/open-ssh-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/open-ssh-mobile.webm)

![The same at a few instants](https://github.com/merameclabs/salsa/raw/bench-media/open-ssh-mobile-sheet.png)

## Where Guacamole leads

- First picture, empty cache, VNC, `lan`: Guacamole 432 against Salsa 469 ms
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 453 against Salsa 485 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.6 against Salsa 64.9 kbit/s
- Motion: longest freeze, VNC, `constrained`: Guacamole 438 against Salsa 559 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `lan`: Guacamole 53 against Salsa 58 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `transcontinental`: Guacamole 121 against Salsa 129 ms

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 170 (165–181, n=5) | 30292 (275–30329, n=5) | Salsa |
| lan | VNC | 171 (148–185, n=5) | 182 (177–187, n=5) | Salsa |
| lan | RDP | 338 (335–395, n=5) | 2617 (2610–2626, n=5) | Salsa |
| broadband | SSH | 198 (191–219, n=5) | 322 (292–329, n=5) | Salsa |
| broadband | VNC | 223 (213–227, n=5) | 252 (242–256, n=5) | Salsa |
| broadband | RDP | 389 (384–439, n=5) | 2715 (2707–2715, n=5) | Salsa |
| transcontinental | SSH | 491 (485–493, n=5) | 716 (709–727, n=5) | Salsa |
| transcontinental | VNC | 492 (480–492, n=5) | 801 (799–809, n=5) | Salsa |
| transcontinental | RDP | 674 (670–682, n=5) | 3310 (3301–3311, n=5) | Salsa |
| lossy-wifi | SSH | 264 (259–327, n=5) | 411 (360–1427, n=5) | Salsa |
| lossy-wifi | VNC | 271 (265–649, n=5) | 424 (363–1790, n=5) | Salsa |
| lossy-wifi | RDP | 473 (448–1056, n=5) | 2947 (2843–3994, n=5) | Salsa |
| mobile | SSH | 627 (623–826, n=5) | 879 (849–927, n=5) | Salsa |
| mobile | VNC | 644 (623–657, n=5) | 1192 (1089–1611, n=5) | Salsa |
| mobile | RDP | 846 (821–1062, n=5) | 3569 (3560–3658, n=5) | Salsa |
| constrained | SSH | 884 (873–899, n=5) | 1232 (1228–1238, n=5) | Salsa |
| constrained | VNC | 1455 (1427–1468, n=5) | 1851 (1838–1983, n=5) | Salsa |
| constrained | RDP | 1584 (1569–1610, n=5) | 4102 (4098–4111, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 456 (445–462, n=3) | 534 (528–574, n=3) | Salsa |
| lan | VNC | 469 (438–494, n=3) | 432 (394–456, n=3) | Guacamole |
| lan | RDP | 640 (612–644, n=3) | 2914 (2879–2935, n=3) | Salsa |
| mobile | SSH | 3018 (2537–3498, n=2) | 9807 (9045–10569, n=2) | Salsa |
| mobile | VNC | 3189 (2859–3520, n=2) | 8466 (6215–10718, n=2) | Salsa |
| mobile | RDP | 2922 (2676–3168, n=2) | 10836 (9076–12596, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 381 (380–384, n=3) | 2182 (2181–2183, n=3) | Salsa |
| lan | VNC | 459 (458–459, n=3) | 2204 (2181–2245, n=3) | Salsa |
| lan | RDP | 492 (492–497, n=3) | 2243 (2209–2245, n=3) | Salsa |
| mobile | SSH | 392 (392–392, n=2) | 2100 (1962–2239, n=2) | Salsa |
| mobile | VNC | 408 (401–416, n=2) | 2280 (2260–2300, n=2) | Salsa |
| mobile | RDP | 423 (415–431, n=2) | 2222 (2153–2291, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | VNC | 22 (22–22, n=2) | 33.5 (32–35, n=2) | Salsa |
| mobile | RDP | 22 (22–22, n=2) | 33 (31–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 317 (317–317, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 294 (294–315, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 294 (294–295, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 317 (317–317, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 294 (294–294, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 294 (294–294, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1219 (1219–1219, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1153 (1153–1153, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1153 (1153–1153, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1219 (1219–1219, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1153 (1153–1153, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1153 (1153–1153, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.8 (10.3–20.8, n=20) | 22.8 (12.2–34.9, n=20) | Salsa |
| lan | VNC | 26.3 (19.1–31.6, n=20) | 37.5 (31–42.9, n=20) | Salsa |
| lan | RDP | 23.7 (18.6–31.9, n=20) | 41 (31.7–49.7, n=20) | Salsa |
| broadband | SSH | 13.1 (5.74–20.4, n=20) | 37.2 (27.6–48.5, n=20) | Salsa |
| broadband | VNC | 44.6 (39.6–51.3, n=20) | 61.4 (51–69.7, n=20) | Salsa |
| broadband | RDP | 45.4 (41.4–50.4, n=20) | 61.9 (55.9–69, n=20) | Salsa |
| transcontinental | SSH | 11.5 (3.83–18.4, n=20) | 139 (129–152, n=20) | Salsa |
| transcontinental | VNC | 144 (142–147, n=10) | 156 (153–162, n=10) | Salsa |
| transcontinental | RDP | 144 (137–149, n=10) | 158 (151–165, n=10) | Salsa |
| lossy-wifi | SSH | 9.76 (4.77–14.6, n=20) | 59.6 (50.5–72.6, n=20) | Salsa |
| lossy-wifi | VNC | 66.5 (59.9–69.8, n=10) | 78.5 (73.6–84.7, n=10) | Salsa |
| lossy-wifi | RDP | 67.2 (63.2–73.8, n=10) | 79.7 (72.3–81.9, n=10) | Salsa |
| mobile | SSH | 9.86 (5.33–16.8, n=20) | 175 (147–192, n=20) | Salsa |
| mobile | VNC | 177 (140–203, n=10) | 199 (166–214, n=10) | Salsa |
| mobile | RDP | 184 (158–291, n=10) | 189 (161–212, n=10) | level |
| constrained | SSH | 12.7 (8.74–19.2, n=20) | 267 (258–277, n=20) | Salsa |
| constrained | VNC | 275 (270–280, n=10) | 286 (281–296, n=10) | Salsa |
| constrained | RDP | 277 (269–283, n=10) | 290 (286–295, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.753 (0.669–0.761, n=6) | 3.61 (3.49–3.68, n=6) | Salsa |
| lan | VNC | 0.786 (0.676–0.901, n=6) | 1.83 (1.68–1.87, n=6) | Salsa |
| lan | RDP | 1.04 (0.639–1.14, n=6) | 1.88 (1.73–1.92, n=6) | Salsa |
| broadband | SSH | 0.832 (0.616–0.938, n=6) | 3.59 (3.49–3.68, n=6) | Salsa |
| broadband | VNC | 0.83 (0.676–1.02, n=6) | 1.85 (1.78–1.97, n=6) | Salsa |
| broadband | RDP | 1.03 (0.64–1.14, n=6) | 1.95 (1.83–2.18, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.32 (1.31–1.33, n=6) | 4.25 (4.16–4.3, n=6) | Salsa |
| lan | VNC | 1.38 (1.28–1.42, n=6) | 2.91 (2.8–2.94, n=6) | Salsa |
| lan | RDP | 1.47 (1.23–1.63, n=6) | 2.94 (2.85–3.02, n=6) | Salsa |
| broadband | SSH | 1.38 (1.22–1.41, n=6) | 4.24 (4.17–4.3, n=6) | Salsa |
| broadband | VNC | 1.36 (1.34–1.43, n=6) | 2.91 (2.85–2.99, n=6) | Salsa |
| broadband | RDP | 1.47 (1.23–1.63, n=6) | 2.96 (2.93–3.02, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.1 (14.5–15.1, n=3) | 32.8 (31.7–33, n=3) | Salsa |
| lan | VNC | 35 (34.9–35, n=3) | 42.4 (42.2–43.2, n=3) | Salsa |
| lan | RDP | 27.3 (27.2–27.4, n=3) | 35.7 (35.6–35.9, n=3) | Salsa |
| broadband | SSH | 15.1 (14.6–15.2, n=3) | 32.9 (32.2–33, n=3) | Salsa |
| broadband | VNC | 34.6 (34.5–34.6, n=3) | 42.1 (42.1–42.6, n=3) | Salsa |
| broadband | RDP | 27.2 (27.1–27.4, n=3) | 35.4 (35–35.4, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.7 (15.3–15.7, n=3) | 27.1 (26.6–27.2, n=3) | Salsa |
| lan | VNC | 20.8 (20.7–21, n=3) | 26.7 (26.2–27, n=3) | Salsa |
| lan | RDP | 22 (21.6–22.4, n=3) | 26.8 (26.4–26.9, n=3) | Salsa |
| broadband | SSH | 15.6 (15.5–15.7, n=3) | 26.8 (26.5–26.9, n=3) | Salsa |
| broadband | VNC | 20.6 (20.5–20.6, n=3) | 26.4 (26.1–26.5, n=3) | Salsa |
| broadband | RDP | 21.6 (21.6–21.7, n=3) | 26.3 (26.3–26.5, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.7 (53.6–54.1, n=3) | 121 (120–121, n=3) | Salsa |
| lan | VNC | 247 (245–292, n=3) | 1604 (1603–1611, n=3) | Salsa |
| lan | RDP | 106 (106–106, n=3) | 924 (923–942, n=3) | Salsa |
| broadband | SSH | 54.3 (54.2–54.6, n=3) | 126 (126–131, n=3) | Salsa |
| broadband | VNC | 269 (262–290, n=3) | 1606 (1597–1628, n=3) | Salsa |
| broadband | RDP | 94 (93.6–94.4, n=3) | 928 (928–935, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.5–15.7, n=3) | 40.8 (40.4–40.9, n=3) | Salsa |
| lan | VNC | 12.5 (12.4–12.7, n=3) | 57.6 (57.3–58.5, n=3) | Salsa |
| lan | RDP | 25.1 (23.9–25.4, n=3) | 36.3 (35.6–36.4, n=3) | Salsa |
| broadband | SSH | 15.4 (15.1–15.5, n=3) | 41.7 (41.6–41.8, n=3) | Salsa |
| broadband | VNC | 12.5 (12.3–12.8, n=3) | 57.3 (57–58.3, n=3) | Salsa |
| broadband | RDP | 20.9 (20.7–21.5, n=3) | 35.4 (35.4–35.8, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 174 (174–180, n=3) | 663 (660–665, n=3) | Salsa |
| lan | RDP | 453 (446–498, n=3) | 449 (447–454, n=3) | level |
| broadband | VNC | 176 (171–176, n=3) | 656 (652–657, n=3) | Salsa |
| broadband | RDP | 485 (475–488, n=3) | 453 (452–454, n=3) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 46 (45.6–46.3, n=3) | 67.8 (67.2–68.8, n=3) | Salsa |
| lan | RDP | 64.9 (63.3–65.4, n=3) | 54.6 (54.3–54.6, n=3) | Guacamole |
| broadband | VNC | 45.5 (45.3–45.6, n=3) | 66.9 (66.7–67.5, n=3) | Salsa |
| broadband | RDP | 44.1 (42.7–44.2, n=3) | 54.7 (54.5–54.7, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3558 (3552–3570, n=3) | 9504 (9504–9516, n=3) | Salsa |
| lan | RDP | 857 (850–870, n=3) | 7806 (7791–7807, n=3) | Salsa |
| broadband | VNC | 3533 (3524–3601, n=3) | 9508 (9507–9537, n=3) | Salsa |
| broadband | RDP | 850 (849–867, n=3) | 7803 (7800–7805, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.8 (39.7–39.9, n=3) | 120 (118–124, n=3) | Salsa |
| lan | RDP | 34.6 (34.4–34.8, n=3) | 99.6 (95.6–101, n=3) | Salsa |
| broadband | VNC | 39.9 (39.5–40.3, n=3) | 104 (103–106, n=3) | Salsa |
| broadband | RDP | 20.9 (20.8–21.5, n=3) | 85.8 (84.4–86.9, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29.5–30.5, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (24.5–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 29.5 (29.5–30, n=3) | level |
| transcontinental | RDP | 25 (24.5–25, n=3) | 25 (25–25, n=3) | level |
| lossy-wifi | VNC | 29 (27–29.5, n=3) | 12.5 (10–13.5, n=3) | Salsa |
| lossy-wifi | RDP | 23 (22.5–24.5, n=3) | 11 (11–11, n=3) | Salsa |
| mobile | VNC | 26.5 (26–30, n=3) | 7 (6.5–7, n=3) | Salsa |
| mobile | RDP | 21.5 (19–24.5, n=3) | 6 (5.5–7.5, n=3) | Salsa |
| constrained | VNC | 17 (14–22.5, n=3) | 3 (2–4, n=3) | Salsa |
| constrained | RDP | 25 (25–25, n=3) | 3.5 (3–7, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | VNC | 33.3 (33.3–50, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–50, n=9) | level |
| transcontinental | VNC | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| transcontinental | RDP | 50 (50–83.3, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 83.3 (83.3–117, n=3) | 183 (133–200, n=3) | Salsa |
| lossy-wifi | RDP | 133 (117–183, n=3) | 217 (200–300, n=3) | Salsa |
| mobile | VNC | 217 (66.7–217, n=3) | 250 (217–283, n=3) | Salsa |
| mobile | RDP | 233 (83.3–250, n=3) | 367 (283–367, n=3) | Salsa |
| constrained | VNC | 559 (517–583, n=3) | 438 (383–600, n=3) | Guacamole |
| constrained | RDP | 83.3 (50–100, n=3) | 317 (317–333, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 58 (56–62, n=9) | 53 (42–57, n=9) | Guacamole |
| lan | RDP | 42 (32–50, n=9) | 70 (68–81, n=9) | Salsa |
| broadband | VNC | 62 (51–66, n=9) | 60 (58–63, n=9) | level |
| broadband | RDP | 54 (48–54, n=9) | 80 (79–80, n=9) | Salsa |
| transcontinental | VNC | 129 (129–129, n=3) | 121 (121–121, n=3) | Guacamole |
| transcontinental | RDP | 133 (133–133, n=3) | 137 (137–153, n=3) | Salsa |
| lossy-wifi | VNC | 81 (80–97, n=3) | 139 (122–155, n=3) | Salsa |
| lossy-wifi | RDP | 90 (90–90, n=3) | 177 (161–178, n=3) | Salsa |
| mobile | VNC | 130 (130–147, n=3) | 414 (280–463, n=3) | Salsa |
| mobile | RDP | 155 (138–171, n=3) | 549 (549–582, n=3) | Salsa |
| constrained | VNC | 639 (306–1006, n=3) | 6053 (4053–7803, n=3) | Salsa |
| constrained | RDP | 222 (206–222, n=3) | 5580 (3762–5647, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–27, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.9 (26.8–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 53.8 (31.2–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 26.5 (26.5–28, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (0.982–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 0.966 (0.966–0.981, n=3) | Salsa |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.7 (48.4–48.7, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 45.8 (45.5–45.8, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (85.3–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 46.1 (45.8–57.8, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 289 (286–292, n=3) | – | – |
| lan | RDP | 223 (213–241, n=3) | – | – |
| constrained | VNC | 1476 (935–1532, n=3) | 4926 (1254–8597, n=2) | Salsa |
| constrained | RDP | 1161 (962–1420, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 664 (661–705, n=3) | 3183 (3167–3321, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13272 (13160–13993, n=3) | 17585 (17292–17698, n=3) | Salsa |
| broadband | SSH | 12993 | 17972 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 28.9 (28.7–30.4, n=3) | 3532 (3293–3533, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 48.8 | 216 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 95.8 | 327 | Salsa |
| lan | VNC | 162 | 314 | Salsa |
| lan | RDP | 133 | 326 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.184 (0.175–0.187, n=6) | 0.413 (0.36–0.453, n=6) | Salsa |
| lan | VNC | 0.177 (0.153–0.201, n=6) | 0.271 (0.228–0.29, n=6) | Salsa |
| lan | RDP | 0.171 (0.156–0.208, n=6) | 0.235 (0.221–0.256, n=6) | Salsa |
| broadband | SSH | 0.162 (0.15–0.187, n=6) | 0.275 (0.244–0.293, n=6) | Salsa |
| broadband | VNC | 0.19 (0.164–0.209, n=6) | 0.201 (0.193–0.245, n=6) | Salsa |
| broadband | RDP | 0.179 (0.152–0.182, n=6) | 0.219 (0.209–0.242, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.5 (1.45–1.5, n=3) | 3.79 (2.66–4.59, n=3) | Salsa |
| lan | VNC | 2.15 (2.11–2.19, n=3) | 3.88 (3.33–5.68, n=3) | Salsa |
| lan | RDP | 2.31 (2.29–2.36, n=3) | 3.69 (3.56–3.71, n=3) | Salsa |
| broadband | SSH | 1.27 (1.24–1.31, n=3) | 1.88 (1.81–1.91, n=3) | Salsa |
| broadband | VNC | 2.08 (2.04–2.1, n=3) | 3.23 (3.15–3.39, n=3) | Salsa |
| broadband | RDP | 2.29 (2.29–2.35, n=3) | 3.47 (3.4–3.48, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 3.67 (3.58–3.7, n=3) | 27.9 (27.5–29.5, n=3) | Salsa |
| lan | VNC | 18 (17.3–18, n=3) | 30.8 (29.9–30.9, n=3) | Salsa |
| lan | RDP | 8.01 (7.95–8.2, n=3) | 18.4 (18–18.7, n=3) | Salsa |
| broadband | SSH | 3.42 (3.39–3.63, n=3) | 24.9 (24.8–25.2, n=3) | Salsa |
| broadband | VNC | 17.1 (16.7–17.2, n=3) | 28.6 (28–28.8, n=3) | Salsa |
| broadband | RDP | 7.84 (7.63–7.84, n=3) | 18.2 (18.2–18.9, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.7 (33.5–34, n=3) | 51.9 (51.5–53.6, n=3) | Salsa |
| lan | RDP | 23.8 (23.7–23.9, n=3) | 52.5 (50.9–53.6, n=3) | Salsa |
| broadband | VNC | 31.8 (31.8–32.2, n=3) | 50.3 (49.2–52, n=3) | Salsa |
| broadband | RDP | 23.5 (23–23.7, n=3) | 51.3 (51.2–51.4, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 55.6 (54.9–57.1, n=3) | 84.4 (83.8–87.4, n=3) | Salsa |
| lan | RDP | 20.5 (20–21, n=3) | 75.5 (72.1–75.7, n=3) | Salsa |
| broadband | VNC | 54.5 (53.4–57.4, n=3) | 82.1 (81.4–82.2, n=3) | Salsa |
| broadband | RDP | 20.1 (19.2–20.2, n=3) | 72.1 (72.1–73.2, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 8.11 (6.53–8.17, n=3) | 10.4 (9.67–11, n=3) | Salsa |
| lan | VNC | 7.23 (6.45–7.87, n=3) | 10.4 (10.2–10.7, n=3) | Salsa |
| lan | RDP | 8.96 (7.42–9.23, n=3) | 13.2 (10.3–13.3, n=3) | Salsa |
| broadband | SSH | 7.96 (6.62–7.97, n=3) | 10.2 (9.87–10.2, n=3) | Salsa |
| broadband | VNC | 7.38 (5.97–7.53, n=3) | 10.2 (10.1–10.3, n=3) | Salsa |
| broadband | RDP | 8.76 (7.41–8.85, n=3) | 12.4 (10.6–12.8, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 72.5 (72.4–72.8, n=3) | 78.4 (77.8–80, n=3) | Salsa |
| lan | RDP | 46.6 (46.2–48.4, n=3) | 67.5 (63.8–68.9, n=3) | Salsa |
| broadband | VNC | 70.1 (69.6–72.7, n=3) | 77 (75.4–77.8, n=3) | Salsa |
| broadband | RDP | 45.8 (45–47, n=3) | 66.2 (66–66.4, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 7.31 (6.18–7.36, n=3) | 8.17 (8.15–8.37, n=3) | Salsa |
| lan | VNC | 5.21 (5.05–5.57, n=3) | 12 (8.1–12.2, n=3) | Salsa |
| lan | RDP | 5.09 (5.08–5.56, n=3) | 8.54 (8.29–8.59, n=3) | Salsa |
| broadband | SSH | 6.69 (6.48–7.07, n=3) | 8.1 (8.09–8.24, n=3) | Salsa |
| broadband | VNC | 5.02 (5.02–5.45, n=3) | 12.1 (8.1–12.2, n=3) | Salsa |
| broadband | RDP | 5.25 (5.09–5.56, n=3) | 8.56 (8.29–8.56, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.91 (5.9–6.26, n=3) | 8.87 (8.72–8.88, n=3) | Salsa |
| lan | RDP | 6.11 (6.07–6.47, n=3) | 9.89 (9.14–10.4, n=3) | Salsa |
| broadband | VNC | 5.73 (5.73–6.14, n=3) | 10.2 (8.85–10.9, n=3) | Salsa |
| broadband | RDP | 6.27 (6.11–6.46, n=3) | 10.2 (10–10.2, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 292 ms, 289 ms, 286 ms |
| lan | VNC | Guacamole | 0 of 3 | never (27 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 241 ms, 223 ms, 213 ms |
| constrained | VNC | Salsa | 3 of 3 | 1476 ms, 935 ms, 1532 ms |
| constrained | VNC | Guacamole | 2 of 3 | never (31.2 dB after 15 s), 1254 ms, 8597 ms |
| constrained | RDP | Guacamole | 0 of 3 | never (26.5 dB after 15 s), never (28 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 1420 ms, 1161 ms, 962 ms |

## Sessions that failed

None: every session lived through its work.

## How Salsa's sessions travelled

| Profile | Protocol | Transport (why), egress, video codec (sessions) |
|---|---|---|
| lan | SSH | webtransport (won the race), –, – (8) |
| lan | VNC | webtransport (won the race), v, av01.0.05M.08 (8) |
| lan | RDP | webtransport (won the race), passthrough, – (8) |
| broadband | SSH | webtransport (won the race), –, – (8) |
| broadband | VNC | webtransport (won the race), v, av01.0.05M.08 (8) |
| broadband | RDP | webtransport (won the race), passthrough, – (7) |
| transcontinental | SSH | webtransport (won the race), –, – (5) |
| transcontinental | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| transcontinental | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | SSH | webtransport (won the race), –, – (5) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (4); wss (WebTransport not offered or failed), v, av01.0.05M.08 (1) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 664 ms | yes | no |
| VNC | 5 s | Salsa | 661 ms | yes | no |
| VNC | 5 s | Salsa | 705 ms | yes | no |
| VNC | 20 s | Salsa | 13993 ms | yes | no |
| VNC | 20 s | Salsa | 13160 ms | yes | no |
| VNC | 20 s | Salsa | 13272 ms | yes | no |
| VNC | 5 s | Guacamole | 3167 ms | yes | no |
| VNC | 5 s | Guacamole | 3183 ms | yes | no |
| VNC | 5 s | Guacamole | 3321 ms | yes | no |
| VNC | 20 s | Guacamole | 17292 ms | no | no |
| VNC | 20 s | Guacamole | 17585 ms | no | no |
| VNC | 20 s | Guacamole | 17698 ms | no | no |
| SSH | 20 s | Guacamole | 17972 ms | no | no |
| SSH | 20 s | Salsa | 12993 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.06 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 50002 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 163 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 13 ms at the median (4–35, n=40).

## The machine while it ran

19.6 % of its CPU busy on average (41.5 % at p90, the run's own browser and both products included); the 1-minute load 1.15 on average, 2.85 at most, sampled every 5 s (n=988). The run took 82.4 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
