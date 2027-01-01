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
Run `2027-01-01T19:00:59Z`: Salsa `salsa 0.2.0` at `5d3e7c2ff483`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1018-aws.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **166** / 288 | **179** / 225 | **343** / 2686 | Salsa 18, level 0, Guacamole 0 |
| First picture, empty cache, ms | mobile | **2720** / 8994 | **2586** / 8655 | **2838** / 11480 | Salsa 5, level 0, Guacamole 1 |
| Key to picture, ms | broadband | **10.6** / 38.8 | **45.9** / 58 | **46.5** / 57.5 | Salsa 16, level 2, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.805** / 3.6 | **0.786** / 1.92 | **1.05** / 1.91 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.4** / 33.1 | **35** / 42.3 | **27.7** / 35.5 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **55.1** / 127 | **244** / 1703 | **94.6** / 933 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **177** / 665 | 474 / **455** | Salsa 2, level 1, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3536** / 9509 | **864** / 7754 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 50 / 48 | **41** / 73 | Salsa 10, level 1, Guacamole 1 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 31.2 | **60.7** / 26.5 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1392 / **1314** | – | Salsa 0, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **734** / 3166 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13635** / 17354 | **13290** / 17515 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **96.3** / 321 | **163** / 309 | **134** / 322 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **40.7** / 62 | **13.8** / 52.4 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **55.2** / 61.7 | **32.9** / 48.1 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **317** / 1398 | **294** / 1398 | **294** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **20.2** / 2594 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **222** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 201, level 14, Guacamole leads 7, of 222 rows.**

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

- First picture, empty cache, VNC, `lan`: Guacamole 346 against Salsa 367 ms
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 455 against Salsa 474 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.4 against Salsa 57.5 kbit/s
- Motion: longest freeze, VNC, `mobile`: Guacamole 250 against Salsa 267 ms
- Motion: longest freeze, VNC, `constrained`: Guacamole 333 against Salsa 500 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `lan`: Guacamole 43 against Salsa 48 ms
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 1314 against Salsa 1392 ms

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 152 (143–155, n=5) | 30279 (30248–30303, n=5) | Salsa |
| lan | VNC | 126 (124–148, n=5) | 140 (135–168, n=5) | Salsa |
| lan | RDP | 303 (291–307, n=5) | 2581 (2574–2587, n=5) | Salsa |
| broadband | SSH | 166 (160–173, n=5) | 288 (284–300, n=5) | Salsa |
| broadband | VNC | 179 (172–188, n=5) | 225 (217–227, n=5) | Salsa |
| broadband | RDP | 343 (337–357, n=5) | 2686 (2672–2689, n=5) | Salsa |
| transcontinental | SSH | 468 (465–472, n=5) | 690 (682–695, n=5) | Salsa |
| transcontinental | VNC | 466 (459–470, n=5) | 793 (784–794, n=5) | Salsa |
| transcontinental | RDP | 645 (632–650, n=5) | 3279 (3273–3283, n=5) | Salsa |
| lossy-wifi | SSH | 266 (249–348, n=5) | 372 (326–615, n=5) | Salsa |
| lossy-wifi | VNC | 248 (246–269, n=5) | 372 (344–450, n=5) | Salsa |
| lossy-wifi | RDP | 416 (405–442, n=5) | 2821 (2805–3061, n=5) | Salsa |
| mobile | SSH | 585 (579–808, n=5) | 867 (837–883, n=5) | Salsa |
| mobile | VNC | 625 (577–664, n=5) | 1136 (1057–1246, n=5) | Salsa |
| mobile | RDP | 811 (780–930, n=5) | 3548 (3514–4209, n=5) | Salsa |
| constrained | SSH | 866 (845–868, n=5) | 1211 (1209–1216, n=5) | Salsa |
| constrained | VNC | 1431 (1430–1438, n=5) | 1846 (1819–1867, n=5) | Salsa |
| constrained | RDP | 1533 (1523–1545, n=5) | 4290 (4284–4544, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 356 (346–356, n=3) | 448 (432–452, n=3) | Salsa |
| lan | VNC | 367 (324–385, n=3) | 346 (314–360, n=3) | Guacamole |
| lan | RDP | 501 (498–531, n=3) | 2775 (2774–2797, n=3) | Salsa |
| mobile | SSH | 2720 (2552–2888, n=2) | 8994 (8062–9925, n=2) | Salsa |
| mobile | VNC | 2586 (2535–2638, n=2) | 8655 (7471–9839, n=2) | Salsa |
| mobile | RDP | 2838 (2570–3105, n=2) | 11480 (9176–13784, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 382 (379–384, n=3) | 2181 (2181–2183, n=3) | Salsa |
| lan | VNC | 461 (458–461, n=3) | 2193 (2183–2244, n=3) | Salsa |
| lan | RDP | 393 (390–492, n=3) | 2187 (2187–2187, n=3) | Salsa |
| mobile | SSH | 393 (392–394, n=2) | 2201 (2138–2263, n=2) | Salsa |
| mobile | VNC | 415 (411–419, n=2) | 2144 (2127–2162, n=2) | Salsa |
| mobile | RDP | 421 (410–432, n=2) | 2298 (2285–2310, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 32 (31–33, n=2) | Salsa |
| mobile | VNC | 22 (22–22, n=2) | 31.5 (31–32, n=2) | Salsa |
| mobile | RDP | 22 (22–22, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 317 (317–317, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 294 (294–346, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 294 (294–314, n=3) | 1398 (1398–1398, n=3) | Salsa |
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
| lan | SSH | 17 (10.3–21.7, n=20) | 18.8 (11.5–31.3, n=20) | Salsa |
| lan | VNC | 25.8 (22.2–32.3, n=20) | 38.9 (33.3–44.7, n=20) | Salsa |
| lan | RDP | 25.2 (16.2–29.9, n=20) | 38.6 (31.2–47.1, n=20) | Salsa |
| broadband | SSH | 10.6 (7.27–19.4, n=20) | 38.8 (29.1–46, n=20) | Salsa |
| broadband | VNC | 45.9 (41.3–51, n=20) | 58 (49.6–67.5, n=20) | Salsa |
| broadband | RDP | 46.5 (37.6–49, n=20) | 57.5 (50.8–64.4, n=20) | Salsa |
| transcontinental | SSH | 10.5 (4.32–17.2, n=20) | 138 (132–146, n=20) | Salsa |
| transcontinental | VNC | 145 (142–150, n=10) | 157 (152–162, n=10) | Salsa |
| transcontinental | RDP | 146 (141–149, n=10) | 164 (154–166, n=10) | Salsa |
| lossy-wifi | SSH | 9.42 (4.94–16.8, n=20) | 57.4 (52.4–77.5, n=20) | Salsa |
| lossy-wifi | VNC | 70.1 (61.3–118, n=10) | 80.2 (73–90.6, n=10) | Salsa |
| lossy-wifi | RDP | 62.6 (59–74, n=10) | 81 (71.2–231, n=10) | Salsa |
| mobile | SSH | 11.3 (5.67–18.1, n=20) | 176 (146–203, n=20) | Salsa |
| mobile | VNC | 186 (171–213, n=10) | 191 (171–206, n=10) | level |
| mobile | RDP | 182 (159–215, n=10) | 198 (180–209, n=10) | Salsa |
| constrained | SSH | 15.5 (7.48–18.9, n=20) | 267 (260–272, n=20) | Salsa |
| constrained | VNC | 277 (269–282, n=10) | 287 (283–291, n=10) | Salsa |
| constrained | RDP | 278 (267–282, n=10) | 289 (280–298, n=10) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.836 (0.669–0.914, n=6) | 3.51 (3.31–3.68, n=6) | Salsa |
| lan | VNC | 0.813 (0.676–1.08, n=6) | 1.9 (1.68–1.93, n=6) | Salsa |
| lan | RDP | 0.829 (0.692–0.954, n=6) | 1.82 (1.68–1.88, n=6) | Salsa |
| broadband | SSH | 0.805 (0.721–0.938, n=6) | 3.6 (3.49–3.68, n=6) | Salsa |
| broadband | VNC | 0.786 (0.624–1.13, n=6) | 1.92 (1.79–1.98, n=6) | Salsa |
| broadband | RDP | 1.05 (0.64–1.2, n=6) | 1.91 (1.78–1.93, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.39 (1.28–1.42, n=6) | 4.26 (4.16–4.31, n=6) | Salsa |
| lan | VNC | 1.42 (1.28–1.56, n=6) | 2.91 (2.8–2.97, n=6) | Salsa |
| lan | RDP | 1.4 (1.28–1.42, n=6) | 2.91 (2.8–2.98, n=6) | Salsa |
| broadband | SSH | 1.35 (1.31–1.39, n=6) | 4.26 (4.17–4.3, n=6) | Salsa |
| broadband | VNC | 1.38 (1.23–1.42, n=6) | 2.94 (2.86–2.97, n=6) | Salsa |
| broadband | RDP | 1.51 (1.23–1.69, n=6) | 2.94 (2.85–2.96, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (14.5–15.1, n=3) | 32.8 (32.1–32.9, n=3) | Salsa |
| lan | VNC | 35.2 (35–35.4, n=3) | 42.3 (42.3–42.4, n=3) | Salsa |
| lan | RDP | 27.9 (27.2–28, n=3) | 35.8 (35.3–36.1, n=3) | Salsa |
| broadband | SSH | 15.4 (14.8–15.4, n=3) | 33.1 (32.1–33.1, n=3) | Salsa |
| broadband | VNC | 35 (34.6–35.2, n=3) | 42.3 (42.3–42.5, n=3) | Salsa |
| broadband | RDP | 27.7 (27.6–27.8, n=3) | 35.5 (35.2–35.6, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.2–15.7, n=3) | 27.1 (26.8–27.2, n=3) | Salsa |
| lan | VNC | 21.3 (21–21.5, n=3) | 26.6 (26.6–26.7, n=3) | Salsa |
| lan | RDP | 21.8 (21.6–22.5, n=3) | 27 (26.5–27.4, n=3) | Salsa |
| broadband | SSH | 15.8 (15.4–15.8, n=3) | 27 (27–27.1, n=3) | Salsa |
| broadband | VNC | 20.9 (20.8–21.1, n=3) | 26.5 (26.5–27.3, n=3) | Salsa |
| broadband | RDP | 21.9 (21.7–22.2, n=3) | 27 (26.4–27.6, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54 (54–54.2, n=3) | 126 (123–126, n=3) | Salsa |
| lan | VNC | 250 (248–271, n=3) | 1679 (1672–1680, n=3) | Salsa |
| lan | RDP | 106 (106–106, n=3) | 936 (936–946, n=3) | Salsa |
| broadband | SSH | 55.1 (54.8–55.4, n=3) | 127 (127–128, n=3) | Salsa |
| broadband | VNC | 244 (241–279, n=3) | 1703 (1698–1704, n=3) | Salsa |
| broadband | RDP | 94.6 (94.2–94.6, n=3) | 933 (928–933, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.3 (14.9–15.6, n=3) | 41.7 (41.7–42.1, n=3) | Salsa |
| lan | VNC | 12.5 (12.4–12.7, n=3) | 60.6 (60.6–60.8, n=3) | Salsa |
| lan | RDP | 21.2 (20.5–22.1, n=3) | 36.4 (35.4–36.4, n=3) | Salsa |
| broadband | SSH | 15.4 (15.1–15.5, n=3) | 42.6 (42.5–42.7, n=3) | Salsa |
| broadband | VNC | 12.7 (12.4–12.8, n=3) | 60.7 (60.3–61.1, n=3) | Salsa |
| broadband | RDP | 20.8 (20.7–21.2, n=3) | 35.7 (35.5–35.9, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 174 (173–175, n=3) | 666 (663–667, n=3) | Salsa |
| lan | RDP | 458 (431–482, n=3) | 453 (450–457, n=3) | level |
| broadband | VNC | 177 (172–177, n=3) | 665 (659–665, n=3) | Salsa |
| broadband | RDP | 474 (469–488, n=3) | 455 (445–456, n=3) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 45.8 (45.8–45.9, n=3) | 67.8 (67.7–68.2, n=3) | Salsa |
| lan | RDP | 57.5 (55.9–57.7, n=3) | 54.4 (54.3–54.6, n=3) | Guacamole |
| broadband | VNC | 45.7 (45.6–45.9, n=3) | 67.1 (67–67.5, n=3) | Salsa |
| broadband | RDP | 41.8 (41.4–42, n=3) | 54.2 (53.3–55.2, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3606 (3585–3631, n=3) | 9524 (9523–9537, n=3) | Salsa |
| lan | RDP | 881 (875–881, n=3) | 7813 (7805–7815, n=3) | Salsa |
| broadband | VNC | 3536 (3511–3555, n=3) | 9509 (9501–9520, n=3) | Salsa |
| broadband | RDP | 864 (859–867, n=3) | 7754 (7744–7809, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.8 (39.6–40.2, n=3) | 123 (119–124, n=3) | Salsa |
| lan | RDP | 34.5 (34.5–35.1, n=3) | 98 (96.8–99.4, n=3) | Salsa |
| broadband | VNC | 39 (38.9–39.4, n=3) | 114 (112–114, n=3) | Salsa |
| broadband | RDP | 20.6 (20.6–20.6, n=3) | 95.8 (95.5–98.1, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (29.5–30, n=9) | 30 (30–30, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (29.5–30, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (25–25, n=9) | level |
| transcontinental | VNC | 30 (29.5–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (24.5–25, n=3) | level |
| lossy-wifi | VNC | 29 (26–29, n=3) | 12 (9.5–12.5, n=3) | Salsa |
| lossy-wifi | RDP | 24 (22.5–25, n=3) | 12.5 (9–13.5, n=3) | Salsa |
| mobile | VNC | 26 (15.5–29.5, n=3) | 6.5 (6–8, n=3) | Salsa |
| mobile | RDP | 25 (24.5–25.5, n=3) | 9 (7.5–9, n=3) | Salsa |
| constrained | VNC | 20.5 (9.5–30, n=3) | 3 (3–3.5, n=3) | Salsa |
| constrained | RDP | 25 (25–25, n=3) | 4.5 (3–6.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–66.7, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 50 (33.3–66.7, n=3) | 50 (50–50, n=3) | level |
| transcontinental | RDP | 50 (50–50, n=3) | 66.7 (50–100, n=3) | Salsa |
| lossy-wifi | VNC | 117 (100–117, n=3) | 183 (150–217, n=3) | Salsa |
| lossy-wifi | RDP | 117 (50–133, n=3) | 183 (183–200, n=3) | Salsa |
| mobile | VNC | 267 (66.7–600, n=3) | 250 (167–283, n=3) | Guacamole |
| mobile | RDP | 83.3 (66.7–83.3, n=3) | 217 (167–350, n=3) | Salsa |
| constrained | VNC | 500 (66.7–649, n=3) | 333 (333–523, n=3) | Guacamole |
| constrained | RDP | 100 (66.7–100, n=3) | 490 (333–517, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 48 (34–51, n=9) | 43 (41–51, n=9) | Guacamole |
| lan | RDP | 29 (28–40, n=9) | 57 (54–59, n=9) | Salsa |
| broadband | VNC | 50 (45–62, n=9) | 48 (47–62, n=9) | level |
| broadband | RDP | 41 (39–45, n=9) | 73 (63–83, n=9) | Salsa |
| transcontinental | VNC | 104 (104–104, n=3) | 112 (112–112, n=3) | Salsa |
| transcontinental | RDP | 114 (114–114, n=3) | 123 (123–123, n=3) | Salsa |
| lossy-wifi | VNC | 64 (64–80, n=3) | 119 (119–152, n=3) | Salsa |
| lossy-wifi | RDP | 81 (81–81, n=3) | 153 (152–220, n=3) | Salsa |
| mobile | VNC | 121 (120–138, n=3) | 272 (272–272, n=3) | Salsa |
| mobile | RDP | 141 (141–141, n=3) | 242 (225–308, n=3) | Salsa |
| constrained | VNC | 598 (165–1116, n=3) | 5861 (4162–7544, n=3) | Salsa |
| constrained | RDP | 188 (188–205, n=3) | 3777 (2161–5328, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–27, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 31.2 (31.2–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 26.5 (26.5–28, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.982 (0.982–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 0.966 (0.966–0.981, n=3) | Salsa |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.7 (48.4–48.7, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46 (45.8–46, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 85.3 (85.3–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 46.1 (46.1–57.8, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 232 (213–255, n=3) | – | – |
| lan | RDP | 43.6 (41.1–203, n=3) | – | – |
| constrained | VNC | 1392 (1156–1468, n=3) | 1314 | Guacamole |
| constrained | RDP | 987 (956–990, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 734 (649–1849, n=3) | 3166 (3134–3171, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13290 (13220–13518, n=3) | 17515 (17287–17659, n=3) | Salsa |
| broadband | SSH | 13635 | 17354 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 20.2 (20.1–21, n=3) | 2594 (2550–2619, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 222 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 50.9 | 218 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 96.3 | 321 | Salsa |
| lan | VNC | 163 | 309 | Salsa |
| lan | RDP | 134 | 322 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.168 (0.161–0.171, n=6) | 0.432 (0.38–0.506, n=6) | Salsa |
| lan | VNC | 0.167 (0.156–0.195, n=6) | 0.221 (0.215–0.252, n=6) | Salsa |
| lan | RDP | 0.154 (0.144–0.168, n=6) | 0.196 (0.18–0.238, n=6) | Salsa |
| broadband | SSH | 0.147 (0.137–0.151, n=6) | 0.268 (0.25–0.274, n=6) | Salsa |
| broadband | VNC | 0.184 (0.148–0.205, n=6) | 0.21 (0.185–0.213, n=6) | Salsa |
| broadband | RDP | 0.172 (0.138–0.257, n=6) | 0.227 (0.195–0.232, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.29 (1.23–1.31, n=3) | 2.48 (2.32–3.31, n=3) | Salsa |
| lan | VNC | 1.73 (1.64–1.79, n=3) | 2.82 (2.66–3.11, n=3) | Salsa |
| lan | RDP | 1.88 (1.55–2.06, n=3) | 2.94 (2.48–3.08, n=3) | Salsa |
| broadband | SSH | 0.824 (0.818–0.875, n=3) | 1.38 (1.3–1.4, n=3) | Salsa |
| broadband | VNC | 1.75 (1.74–1.83, n=3) | 2.45 (2.41–2.8, n=3) | Salsa |
| broadband | RDP | 1.46 (1.38–1.94, n=3) | 2.58 (2.55–3, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 2.7 (2.53–2.96, n=3) | 23.2 (22.6–24.1, n=3) | Salsa |
| lan | VNC | 13 (12.4–13.7, n=3) | 23.6 (22.9–23.7, n=3) | Salsa |
| lan | RDP | 6.16 (5.25–6.22, n=3) | 13.3 (12.1–14.2, n=3) | Salsa |
| broadband | SSH | 2.13 (2.07–2.23, n=3) | 18.7 (18.1–19, n=3) | Salsa |
| broadband | VNC | 13.1 (12.5–15, n=3) | 21.4 (21.4–21.8, n=3) | Salsa |
| broadband | RDP | 4.97 (4.92–6.33, n=3) | 13.1 (13–14.4, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 22.3 (21.4–22.4, n=3) | 36.7 (35.7–37.2, n=3) | Salsa |
| lan | RDP | 17.7 (16.8–17.8, n=3) | 35.4 (34.2–37.3, n=3) | Salsa |
| broadband | VNC | 24.2 (23.4–26.9, n=3) | 36.5 (35.1–36.7, n=3) | Salsa |
| broadband | RDP | 16.5 (16–18.1, n=3) | 35.2 (34.1–36.1, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 36 (35.5–41.3, n=3) | 62.7 (62.3–66.7, n=3) | Salsa |
| lan | RDP | 15.5 (14.9–15.5, n=3) | 53.5 (52.7–54.6, n=3) | Salsa |
| broadband | VNC | 40.7 (40.1–42.5, n=3) | 62 (60.6–64.2, n=3) | Salsa |
| broadband | RDP | 13.8 (13.5–14.6, n=3) | 52.4 (51.5–55.1, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 7.04 (6.12–7.15, n=3) | 9.5 (9.3–9.75, n=3) | Salsa |
| lan | VNC | 5.84 (4.76–6.06, n=3) | 8.95 (8.33–9.05, n=3) | Salsa |
| lan | RDP | 7.11 (6.47–8.13, n=3) | 9.7 (9.57–10.9, n=3) | Salsa |
| broadband | SSH | 5.4 (4.58–5.75, n=3) | 8.15 (7.84–8.28, n=3) | Salsa |
| broadband | VNC | 5.95 (5.26–6.66, n=3) | 8 (7.52–8.32, n=3) | Salsa |
| broadband | RDP | 6.77 (5.2–8.16, n=3) | 9.68 (8.16–11.2, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 49.1 (48.8–55.8, n=3) | 59.5 (57.8–60.4, n=3) | Salsa |
| lan | RDP | 35.9 (34.8–36.1, n=3) | 47.3 (45.1–49.5, n=3) | Salsa |
| broadband | VNC | 55.2 (55–57, n=3) | 61.7 (57.1–65.3, n=3) | Salsa |
| broadband | RDP | 32.9 (31.9–34.8, n=3) | 48.1 (46.6–54.4, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.73 (6.29–7.34, n=3) | 8.17 (8.14–8.24, n=3) | Salsa |
| lan | VNC | 5.05 (5.04–5.46, n=3) | 12.1 (8.1–12.3, n=3) | Salsa |
| lan | RDP | 5.23 (5.22–5.55, n=3) | 8.48 (8.32–8.52, n=3) | Salsa |
| broadband | SSH | 7.15 (6.33–7.34, n=3) | 8.13 (8.1–8.13, n=3) | Salsa |
| broadband | VNC | 5.17 (5.05–5.57, n=3) | 12.2 (8.67–12.4, n=3) | Salsa |
| broadband | RDP | 5.08 (5.07–5.68, n=3) | 8.58 (8.42–8.59, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.75 (5.75–6.14, n=3) | 9.02 (8.46–10.2, n=3) | Salsa |
| lan | RDP | 6.51 (6.1–6.54, n=3) | 9.99 (9.99–10.1, n=3) | Salsa |
| broadband | VNC | 5.89 (5.82–6.13, n=3) | 8.62 (8.46–10.1, n=3) | Salsa |
| broadband | RDP | 6.51 (6.42–6.52, n=3) | 10.1 (9.72–10.2, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 255 ms, 232 ms, 213 ms |
| lan | VNC | Guacamole | 0 of 3 | never (27 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 203 ms, 41 ms, 44 ms |
| constrained | VNC | Salsa | 3 of 3 | 1392 ms, 1468 ms, 1156 ms |
| constrained | VNC | Guacamole | 1 of 3 | never (31.2 dB after 15 s), 1314 ms, never (31.2 dB after 15 s) |
| constrained | RDP | Guacamole | 0 of 3 | never (26.5 dB after 15 s), never (28 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 987 ms, 956 ms, 990 ms |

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
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 1849 ms | yes | no |
| VNC | 5 s | Salsa | 649 ms | yes | no |
| VNC | 5 s | Salsa | 734 ms | yes | no |
| VNC | 20 s | Salsa | 13518 ms | yes | no |
| VNC | 20 s | Salsa | 13220 ms | yes | no |
| VNC | 20 s | Salsa | 13290 ms | yes | no |
| VNC | 5 s | Guacamole | 3134 ms | yes | no |
| VNC | 5 s | Guacamole | 3166 ms | yes | no |
| VNC | 5 s | Guacamole | 3171 ms | yes | no |
| VNC | 20 s | Guacamole | 17287 ms | no | no |
| VNC | 20 s | Guacamole | 17515 ms | no | no |
| VNC | 20 s | Guacamole | 17659 ms | no | no |
| SSH | 20 s | Guacamole | 17354 ms | no | no |
| SSH | 20 s | Salsa | 13635 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.2 ms | – | – | 0 % | yes |
| `broadband` | 20.2 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 20002 kbit/s | 9998 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.2 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 20 ms at the median (8–35, n=40).

## The machine while it ran

15.5 % of its CPU busy on average (35.1 % at p90, the run's own browser and both products included); the 1-minute load 0.81 on average, 3.04 at most, sampled every 5 s (n=963). The run took 80.3 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
