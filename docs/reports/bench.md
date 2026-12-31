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
Run `2026-12-31T02:26:07Z`: Salsa `salsa 0.2.0` at `f3c94b750763`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **235** / 346 | 260 / 269 | **445** / 2732 | Salsa 16, level 2, Guacamole 0 |
| First picture, empty cache, ms | mobile | **3747** / 8708 | **2683** / 7736 | **3165** / 10324 | Salsa 5, level 1, Guacamole 0 |
| Key to picture, ms | broadband | **10** / 34.1 | **45.3** / 56.8 | **45.8** / 58.3 | Salsa 16, level 2, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.737** / 3.58 | **0.903** / 2.06 | **0.944** / 1.85 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.1** / 32.9 | **34.4** / 42.3 | **27.3** / 35.6 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **53.7** / 119 | **268** / 1552 | **93.2** / 932 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **174** / 660 | 502 / **449** | Salsa 2, level 1, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3546** / 9501 | **868** / 7765 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **64** / 72 | **52** / 85 | Salsa 11, level 1, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 26.5 | **60.7** / 26.5 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | – | – | Salsa 0, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **629** / 3464 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **12714** / 17598 | **13257** / 17453 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **94.7** / 306 | **161** / 292 | **131** / 306 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **59.7** / 90.6 | **21.6** / 79.2 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | 81.7 / 82.7 | **46.7** / 69 | Salsa 3, level 1, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **310** / 1398 | **287** / 1398 | **287** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **28.2** / 4178 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 200, level 19, Guacamole leads 2, of 221 rows.**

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

- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 449 against Salsa 502 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.6 against Salsa 71.5 kbit/s

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 213 (207–227, n=5) | 30353 (30345–30372, n=5) | Salsa |
| lan | VNC | 204 (178–209, n=5) | 205 (195–234, n=5) | level |
| lan | RDP | 414 (409–518, n=5) | 2652 (2640–2653, n=5) | Salsa |
| broadband | SSH | 235 (227–270, n=5) | 346 (309–355, n=5) | Salsa |
| broadband | VNC | 260 (254–277, n=5) | 269 (264–279, n=5) | level |
| broadband | RDP | 445 (435–528, n=5) | 2732 (2727–2739, n=5) | Salsa |
| transcontinental | SSH | 519 (512–530, n=5) | 725 (722–735, n=5) | Salsa |
| transcontinental | VNC | 549 (530–565, n=5) | 810 (798–813, n=5) | Salsa |
| transcontinental | RDP | 745 (742–746, n=5) | 3329 (3321–3331, n=5) | Salsa |
| lossy-wifi | SSH | 311 (292–1187, n=5) | 425 (420–438, n=5) | Salsa |
| lossy-wifi | VNC | 381 (314–668, n=5) | 410 (396–459, n=5) | Salsa |
| lossy-wifi | RDP | 535 (514–568, n=5) | 2868 (2864–3097, n=5) | Salsa |
| mobile | SSH | 661 (588–870, n=5) | 901 (881–940, n=5) | Salsa |
| mobile | VNC | 718 (680–886, n=5) | 1094 (1056–1195, n=5) | Salsa |
| mobile | RDP | 873 (796–1191, n=5) | 3584 (3571–4077, n=5) | Salsa |
| constrained | SSH | 919 (913–924, n=5) | 1248 (1240–1251, n=5) | Salsa |
| constrained | VNC | 1456 (1452–1484, n=5) | 1846 (1772–1980, n=5) | Salsa |
| constrained | RDP | 1671 (1613–1690, n=5) | 4128 (4122–4144, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 536 (527–581, n=3) | 590 (551–596, n=3) | Salsa |
| lan | VNC | 538 (523–593, n=3) | 525 (507–533, n=3) | level |
| lan | RDP | 720 (719–747, n=3) | 2960 (2942–2968, n=3) | Salsa |
| mobile | SSH | 3747 (3733–3760, n=2) | 8708 (7912–9504, n=2) | Salsa |
| mobile | VNC | 2683 (2445–2922, n=2) | 7736 (6090–9382, n=2) | Salsa |
| mobile | RDP | 3165 (2859–3471, n=2) | 10324 (7734–12913, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 374 (373–378, n=3) | 2182 (2182–2200, n=3) | Salsa |
| lan | VNC | 454 (450–454, n=3) | 2244 (2221–2246, n=3) | Salsa |
| lan | RDP | 489 (488–490, n=3) | 2187 (2186–2207, n=3) | Salsa |
| mobile | SSH | 388 (388–389, n=2) | 1985 (1855–2115, n=2) | Salsa |
| mobile | VNC | 423 (403–442, n=2) | 2120 (1955–2284, n=2) | Salsa |
| mobile | RDP | 438 (438–439, n=2) | 2310 (2302–2318, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 31 (31–31, n=2) | Salsa |
| mobile | VNC | 22.5 (22–23, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | RDP | 23 (23–23, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 310 (310–310, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 287 (287–339, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 287 (287–318, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 310 (310–310, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 287 (287–287, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 287 (287–287, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1197 (1197–1197, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1131 (1131–1131, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1131 (1131–1131, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1197 (1197–1197, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1131 (1131–1131, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1131 (1131–1131, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.2 (9.29–20.7, n=20) | 17.3 (10–24.3, n=20) | Salsa |
| lan | VNC | 25.6 (16.8–31.6, n=20) | 41.3 (29.9–44.6, n=20) | Salsa |
| lan | RDP | 18.5 (16.2–31.1, n=20) | 38.5 (34.3–43.5, n=20) | Salsa |
| broadband | SSH | 10 (4.73–17.4, n=20) | 34.1 (28.9–42.6, n=20) | Salsa |
| broadband | VNC | 45.3 (37.8–51.2, n=20) | 56.8 (51.3–64.1, n=20) | Salsa |
| broadband | RDP | 45.8 (38.1–49.7, n=20) | 58.3 (50–71.2, n=20) | Salsa |
| transcontinental | SSH | 7.8 (4.38–18.3, n=20) | 136 (127–142, n=20) | Salsa |
| transcontinental | VNC | 145 (139–148, n=10) | 159 (154–164, n=10) | Salsa |
| transcontinental | RDP | 144 (138–152, n=10) | 161 (152–170, n=10) | Salsa |
| lossy-wifi | SSH | 13.5 (6.21–20.5, n=20) | 56.1 (48.4–62.9, n=20) | Salsa |
| lossy-wifi | VNC | 69.3 (63.8–71.6, n=10) | 80.7 (76.1–88.3, n=10) | Salsa |
| lossy-wifi | RDP | 61.5 (57–65, n=10) | 76.4 (71.1–81.8, n=10) | Salsa |
| mobile | SSH | 9.98 (5.27–18.7, n=20) | 173 (142–202, n=20) | Salsa |
| mobile | VNC | 174 (150–360, n=10) | 190 (168–218, n=10) | Salsa |
| mobile | RDP | 185 (171–387, n=10) | 190 (177–208, n=10) | level |
| constrained | SSH | 11 (3.89–19.7, n=20) | 267 (259–274, n=20) | Salsa |
| constrained | VNC | 278 (272–282, n=10) | 285 (280–289, n=10) | level |
| constrained | RDP | 275 (268–280, n=10) | 288 (283–293, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.721–0.813, n=6) | 3.57 (3.22–3.68, n=6) | Salsa |
| lan | VNC | 0.839 (0.623–1.04, n=6) | 1.85 (1.78–1.86, n=6) | Salsa |
| lan | RDP | 0.918 (0.64–1.09, n=6) | 1.97 (1.73–2.07, n=6) | Salsa |
| broadband | SSH | 0.737 (0.624–0.858, n=6) | 3.58 (3.49–3.69, n=6) | Salsa |
| broadband | VNC | 0.903 (0.676–1.13, n=6) | 2.06 (1.89–2.13, n=6) | Salsa |
| broadband | RDP | 0.944 (0.692–1.2, n=6) | 1.85 (1.73–1.98, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.28–1.37, n=6) | 4.19 (4.16–4.31, n=6) | Salsa |
| lan | VNC | 1.36 (1.23–1.48, n=6) | 2.93 (2.88–2.94, n=6) | Salsa |
| lan | RDP | 1.46 (1.23–1.58, n=6) | 3 (2.88–3.02, n=6) | Salsa |
| broadband | SSH | 1.32 (1.23–1.41, n=6) | 4.23 (4.17–4.31, n=6) | Salsa |
| broadband | VNC | 1.46 (1.28–1.63, n=6) | 3.01 (2.93–3.02, n=6) | Salsa |
| broadband | RDP | 1.48 (1.28–1.66, n=6) | 2.91 (2.8–3.02, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (14.5–15, n=3) | 32.6 (32.5–33, n=3) | Salsa |
| lan | VNC | 34.8 (34.5–35, n=3) | 42.4 (42.2–42.7, n=3) | Salsa |
| lan | RDP | 27.4 (27.3–27.6, n=3) | 35.8 (35.4–36, n=3) | Salsa |
| broadband | SSH | 15.1 (14.7–15.2, n=3) | 32.9 (32.2–33.3, n=3) | Salsa |
| broadband | VNC | 34.4 (34.4–34.4, n=3) | 42.3 (42–42.5, n=3) | Salsa |
| broadband | RDP | 27.3 (27.1–27.4, n=3) | 35.6 (35.5–35.6, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.3–15.6, n=3) | 27.1 (27–27.3, n=3) | Salsa |
| lan | VNC | 20.6 (20.6–21, n=3) | 26.8 (26.6–26.9, n=3) | Salsa |
| lan | RDP | 21.8 (21.6–21.9, n=3) | 26.4 (26.3–26.8, n=3) | Salsa |
| broadband | SSH | 15.6 (15.4–15.8, n=3) | 27 (26.7–27.1, n=3) | Salsa |
| broadband | VNC | 20.4 (20.4–20.5, n=3) | 26.3 (26.2–26.3, n=3) | Salsa |
| broadband | RDP | 21.7 (21.7–22.4, n=3) | 26.2 (26.2–26.4, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53 (53–53.3, n=3) | 115 (113–116, n=3) | Salsa |
| lan | VNC | 285 (264–288, n=3) | 1543 (1536–1550, n=3) | Salsa |
| lan | RDP | 104 (104–105, n=3) | 932 (924–937, n=3) | Salsa |
| broadband | SSH | 53.7 (53.6–54, n=3) | 119 (115–120, n=3) | Salsa |
| broadband | VNC | 268 (258–269, n=3) | 1552 (1544–1560, n=3) | Salsa |
| broadband | RDP | 93.2 (93.2–99.4, n=3) | 932 (932–935, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.7 (15.1–15.8, n=3) | 39.8 (39.6–39.9, n=3) | Salsa |
| lan | VNC | 12.6 (12.6–12.9, n=3) | 55.8 (55.6–56.2, n=3) | Salsa |
| lan | RDP | 23.2 (22.2–23.3, n=3) | 35.8 (35.7–36, n=3) | Salsa |
| broadband | SSH | 15.6 (15.2–15.6, n=3) | 39.9 (39.9–40, n=3) | Salsa |
| broadband | VNC | 12.7 (12.3–12.8, n=3) | 55.3 (54.6–55.3, n=3) | Salsa |
| broadband | RDP | 21.3 (20.8–21.4, n=3) | 35.4 (35.1–35.5, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 179 (178–191, n=3) | 661 (655–670, n=3) | Salsa |
| lan | RDP | 473 (450–526, n=3) | 456 (453–458, n=3) | level |
| broadband | VNC | 174 (173–176, n=3) | 660 (657–663, n=3) | Salsa |
| broadband | RDP | 502 (463–505, n=3) | 449 (442–461, n=3) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 45.9 (45.7–46.5, n=3) | 67.4 (66.8–68.5, n=3) | Salsa |
| lan | RDP | 71.5 (71.2–72.5, n=3) | 54.6 (54.2–54.7, n=3) | Guacamole |
| broadband | VNC | 45.4 (45.3–45.5, n=3) | 67.2 (67–67.4, n=3) | Salsa |
| broadband | RDP | 48.7 (48–49.6, n=3) | 54.2 (53.4–54.9, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3540 (3500–3582, n=3) | 9509 (9507–9511, n=3) | Salsa |
| lan | RDP | 895 (877–908, n=3) | 7799 (7784–7800, n=3) | Salsa |
| broadband | VNC | 3546 (3544–3589, n=3) | 9501 (9493–9548, n=3) | Salsa |
| broadband | RDP | 868 (867–878, n=3) | 7765 (7729–7784, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.2 (39.2–40.1, n=3) | 131 (131–132, n=3) | Salsa |
| lan | RDP | 35.8 (35.6–36.3, n=3) | 108 (107–108, n=3) | Salsa |
| broadband | VNC | 40 (39.9–40, n=3) | 105 (104–107, n=3) | Salsa |
| broadband | RDP | 20.5 (20.4–21.1, n=3) | 86.7 (86.2–89.6, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29.5–30, n=9) | level |
| lan | RDP | 25 (24.5–25, n=9) | 25 (25–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (29.5–30, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (29.5–30.5, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (25–25, n=3) | level |
| lossy-wifi | VNC | 27 (26–28.5, n=3) | 11.5 (10–12.5, n=3) | Salsa |
| lossy-wifi | RDP | 24.5 (21.5–24.5, n=3) | 12 (10–13, n=3) | Salsa |
| mobile | VNC | 26.5 (17.5–30, n=3) | 6.5 (6.5–7, n=3) | Salsa |
| mobile | RDP | 23.5 (23–25.5, n=3) | 6 (6–6, n=3) | Salsa |
| constrained | VNC | 29.5 (26.5–30, n=3) | 4 (2.5–4.5, n=3) | Salsa |
| constrained | RDP | 15 (14–19, n=3) | 3.5 (3–7, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–50, n=9) | 50 (50–54.6, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 50 (33.3–50, n=9) | 50 (50–50, n=9) | level |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–63.4, n=9) | level |
| transcontinental | VNC | 50 (33.3–50, n=3) | 50 (50–66.7, n=3) | level |
| transcontinental | RDP | 50 (50–66.7, n=3) | 50 (50–50, n=3) | level |
| lossy-wifi | VNC | 117 (100–117, n=3) | 150 (150–250, n=3) | Salsa |
| lossy-wifi | RDP | 100 (100–150, n=3) | 267 (183–283, n=3) | Salsa |
| mobile | VNC | 250 (66.7–700, n=3) | 333 (250–350, n=3) | Salsa |
| mobile | RDP | 250 (66.7–250, n=3) | 300 (283–367, n=3) | Salsa |
| constrained | VNC | 66.7 (50–333, n=3) | 333 (317–592, n=3) | Salsa |
| constrained | RDP | 117 (100–133, n=3) | 317 (300–333, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 63 (49–70, n=9) | 63 (61–66, n=9) | level |
| lan | RDP | 40 (40–43, n=9) | 73 (65–87, n=9) | Salsa |
| broadband | VNC | 64 (62–73, n=9) | 72 (61–80, n=9) | Salsa |
| broadband | RDP | 52 (47–53, n=9) | 85 (85–92, n=9) | Salsa |
| transcontinental | VNC | 115 (115–115, n=3) | 134 (134–134, n=3) | Salsa |
| transcontinental | RDP | 137 (137–137, n=3) | 141 (140–141, n=3) | Salsa |
| lossy-wifi | VNC | 79 (79–79, n=3) | 152 (135–169, n=3) | Salsa |
| lossy-wifi | RDP | 97 (97–97, n=3) | 176 (175–209, n=3) | Salsa |
| mobile | VNC | 144 (127–211, n=3) | 322 (254–488, n=3) | Salsa |
| mobile | RDP | 161 (160–161, n=3) | 359 (308–458, n=3) | Salsa |
| constrained | VNC | 186 (186–203, n=3) | 5839 (3872–7305, n=3) | Salsa |
| constrained | RDP | 215 (199–215, n=3) | 5655 (3771–5671, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 26.5 (26.5–26.5, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 26.5 (26.5–28, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.965 (0.965–0.965, n=3) | Salsa |
| constrained | RDP | 1 (1–1, n=3) | 0.967 (0.966–0.981, n=3) | Salsa |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.3 (48.2–48.3, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 47.2 (47.2–47.4, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 49.9 (49.9–50.2, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 47.1 (46.8–58.8, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 313 (300–865, n=3) | – | – |
| lan | RDP | 236 (233–241, n=3) | – | – |
| constrained | VNC | 1677 (1657–2736, n=3) | – | – |
| constrained | RDP | 1526 (1224–1615, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 629 (568–636, n=3) | 3464 (3460–3574, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13257 (13209–14194, n=3) | 17453 (17279–17535, n=3) | Salsa |
| broadband | SSH | 12714 | 17598 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 28.2 (26.7–29, n=3) | 4178 (4083–4270, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 50 | 238 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 94.7 | 306 | Salsa |
| lan | VNC | 161 | 292 | Salsa |
| lan | RDP | 131 | 306 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.18 (0.17–0.186, n=6) | 0.432 (0.374–0.466, n=6) | Salsa |
| lan | VNC | 0.198 (0.164–0.311, n=6) | 0.255 (0.235–0.282, n=6) | Salsa |
| lan | RDP | 0.171 (0.153–0.179, n=6) | 0.262 (0.226–0.281, n=6) | Salsa |
| broadband | SSH | 0.173 (0.158–0.176, n=6) | 0.293 (0.275–0.301, n=6) | Salsa |
| broadband | VNC | 0.183 (0.178–0.187, n=6) | 0.223 (0.21–0.242, n=6) | Salsa |
| broadband | RDP | 0.192 (0.152–0.215, n=6) | 0.25 (0.213–0.268, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.31 (1.3–1.36, n=3) | 2.9 (2.76–4.21, n=3) | Salsa |
| lan | VNC | 2.16 (2.15–2.21, n=3) | 3.84 (3.3–4.61, n=3) | Salsa |
| lan | RDP | 2.26 (2.19–2.33, n=3) | 3.54 (3.51–3.63, n=3) | Salsa |
| broadband | SSH | 1.19 (1.16–1.23, n=3) | 2.05 (2.05–2.09, n=3) | Salsa |
| broadband | VNC | 2.14 (2.13–2.15, n=3) | 3.73 (3.52–3.79, n=3) | Salsa |
| broadband | RDP | 2.21 (2.17–2.22, n=3) | 3.58 (3.48–4.28, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 3.53 (3.5–3.61, n=3) | 34.1 (33.9–36, n=3) | Salsa |
| lan | VNC | 15.9 (15.8–16.1, n=3) | 29.1 (29–29.6, n=3) | Salsa |
| lan | RDP | 7.83 (7.69–8.24, n=3) | 18 (17.8–18.5, n=3) | Salsa |
| broadband | SSH | 3.46 (3.39–3.54, n=3) | 33.9 (33.3–34.8, n=3) | Salsa |
| broadband | VNC | 16.3 (16–16.5, n=3) | 28.8 (28.6–29, n=3) | Salsa |
| broadband | RDP | 7.45 (7.44–7.8, n=3) | 18.2 (17.9–18.5, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 32.3 (32.3–32.6, n=3) | 61.7 (60.6–62.6, n=3) | Salsa |
| lan | RDP | 29 (28.2–29.1, n=3) | 61.3 (60.8–62.2, n=3) | Salsa |
| broadband | VNC | 32.8 (32.5–33.6, n=3) | 62.5 (61.1–63.2, n=3) | Salsa |
| broadband | RDP | 27.8 (27.7–28.3, n=3) | 62.7 (60.7–64.4, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 58.2 (54.3–59.3, n=3) | 90.8 (89.8–95.7, n=3) | Salsa |
| lan | RDP | 22.6 (22–23.1, n=3) | 80.2 (80–80.3, n=3) | Salsa |
| broadband | VNC | 59.7 (58.8–61, n=3) | 90.6 (89.9–90.7, n=3) | Salsa |
| broadband | RDP | 21.6 (21.5–22, n=3) | 79.2 (78.6–79.6, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 7.61 (6.13–7.66, n=3) | 9.45 (9.21–9.82, n=3) | Salsa |
| lan | VNC | 7.31 (6.06–7.5, n=3) | 10.7 (10.5–11.2, n=3) | Salsa |
| lan | RDP | 8.72 (7.55–8.94, n=3) | 12.5 (10.7–12.5, n=3) | Salsa |
| broadband | SSH | 7.83 (6.91–7.89, n=3) | 10 (9.95–10.1, n=3) | Salsa |
| broadband | VNC | 7.46 (6.02–7.62, n=3) | 11.6 (11.6–12.3, n=3) | Salsa |
| broadband | RDP | 8.46 (7.07–8.85, n=3) | 12.7 (11.3–13.1, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 78.2 (76.2–79.4, n=3) | 80.9 (80.3–81, n=3) | Salsa |
| lan | RDP | 47.8 (46.7–49, n=3) | 66.9 (66.9–67.6, n=3) | Salsa |
| broadband | VNC | 81.7 (79.8–82.5, n=3) | 82.7 (82.4–82.9, n=3) | level |
| broadband | RDP | 46.7 (46.3–47, n=3) | 69 (68.9–69.9, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.54 (6.45–7.3, n=3) | 8.16 (8.16–8.24, n=3) | Salsa |
| lan | VNC | 5.16 (4.99–5.39, n=3) | 12.1 (8.11–12.3, n=3) | Salsa |
| lan | RDP | 5.06 (5.04–5.5, n=3) | 8.56 (8.39–8.6, n=3) | Salsa |
| broadband | SSH | 6.59 (6.41–7.12, n=3) | 8.09 (8.09–8.15, n=3) | Salsa |
| broadband | VNC | 5.01 (5–5.51, n=3) | 8.16 (8.12–8.25, n=3) | Salsa |
| broadband | RDP | 5.25 (5.2–5.5, n=3) | 8.61 (8.3–8.62, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.88 (5.67–6.09, n=3) | 9.21 (8.65–9.5, n=3) | Salsa |
| lan | RDP | 6.42 (6.26–6.49, n=3) | 9.24 (9.09–9.32, n=3) | Salsa |
| broadband | VNC | 6.25 (6–6.26, n=3) | 8.82 (8.66–8.84, n=3) | Salsa |
| broadband | RDP | 6.03 (5.98–6.25, n=3) | 9.35 (8.85–10, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 313 ms, 300 ms, 865 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 236 ms, 241 ms, 233 ms |
| constrained | VNC | Salsa | 3 of 3 | 2736 ms, 1657 ms, 1677 ms |
| constrained | VNC | Guacamole | 0 of 3 | never (26.5 dB after 15 s), never (26.5 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Guacamole | 0 of 3 | never (26.5 dB after 15 s), never (28 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 1526 ms, 1615 ms, 1224 ms |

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
| lossy-wifi | SSH | webtransport (won the race), –, – (4); wss (WebTransport not offered or failed), –, – (1) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.01M.08+av01.0.05M.08 (1); webtransport (won the race), v, av01.0.05M.08 (4) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 636 ms | yes | no |
| VNC | 5 s | Salsa | 568 ms | yes | no |
| VNC | 5 s | Salsa | 629 ms | yes | no |
| VNC | 20 s | Salsa | 14194 ms | yes | no |
| VNC | 20 s | Salsa | 13209 ms | yes | no |
| VNC | 20 s | Salsa | 13257 ms | yes | no |
| VNC | 5 s | Guacamole | 3460 ms | yes | no |
| VNC | 5 s | Guacamole | 3464 ms | yes | no |
| VNC | 5 s | Guacamole | 3574 ms | yes | no |
| VNC | 20 s | Guacamole | 17279 ms | no | no |
| VNC | 20 s | Guacamole | 17453 ms | no | no |
| VNC | 20 s | Guacamole | 17535 ms | no | no |
| SSH | 20 s | Guacamole | 17598 ms | no | no |
| SSH | 20 s | Salsa | 12714 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.08 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 9998 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 15.5 ms at the median (-1–47, n=40).

## The machine while it ran

21.4 % of its CPU busy on average (44.6 % at p90, the run's own browser and both products included); the 1-minute load 1.2 on average, 3.62 at most, sampled every 5 s (n=1011). The run took 84.3 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
