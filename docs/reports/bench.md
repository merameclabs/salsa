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
Run `2027-01-02T05:27:29Z`: Salsa `salsa 0.2.0` at `f28fcc33689f`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **193** / 332 | **231** / 259 | **409** / 2725 | Salsa 17, level 1, Guacamole 0 |
| First picture, empty cache, ms | mobile | **2836** / 10094 | **2773** / 8521 | **2902** / 11082 | Salsa 5, level 1, Guacamole 0 |
| Key to picture, ms | broadband | **11.7** / 36.9 | **43.9** / 56.9 | **44.7** / 59.7 | Salsa 16, level 2, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.779** / 3.62 | **0.902** / 1.86 | **1.14** / 1.97 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.1** / 32.7 | **34.4** / 42 | **28.5** / 35.5 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54** / 125 | **264** / 1597 | **93.7** / 927 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **175** / 655 | 462 / 452 | Salsa 2, level 1, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3557** / 9533 | **859** / 7781 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **62** / 71 | **56** / 78 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 25.9 | **60.7** / 26.5 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | – | – | Salsa 0, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **646** / 3223 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **12972** / 17985 | **13219** / 17604 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **101** / 352 | **167** / 304 | **138** / 320 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **60.6** / 86 | **21.2** / 75.9 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **75.9** / 79.6 | **48.4** / 68.1 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **332** / 1398 | **309** / 1398 | **309** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **31.1** / 3554 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **226** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 202, level 16, Guacamole leads 3, of 221 rows.**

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

- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 456 against Salsa 478 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.8 against Salsa 65.8 kbit/s
- Motion: longest freeze, VNC, `constrained`: Guacamole 333 against Salsa 600 ms

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 185 (179–192, n=5) | 282 (273–30334, n=5) | Salsa |
| lan | VNC | 189 (165–213, n=5) | 189 (174–215, n=5) | level |
| lan | RDP | 384 (365–447, n=5) | 2638 (2625–2652, n=5) | Salsa |
| broadband | SSH | 193 (189–199, n=5) | 332 (291–339, n=5) | Salsa |
| broadband | VNC | 231 (225–239, n=5) | 259 (253–261, n=5) | Salsa |
| broadband | RDP | 409 (399–468, n=5) | 2725 (2719–2732, n=5) | Salsa |
| transcontinental | SSH | 490 (480–496, n=5) | 710 (709–723, n=5) | Salsa |
| transcontinental | VNC | 497 (494–508, n=5) | 806 (794–809, n=5) | Salsa |
| transcontinental | RDP | 688 (683–701, n=5) | 3312 (3308–3320, n=5) | Salsa |
| lossy-wifi | SSH | 304 (262–384, n=5) | 414 (406–665, n=5) | Salsa |
| lossy-wifi | VNC | 300 (281–337, n=5) | 414 (375–609, n=5) | Salsa |
| lossy-wifi | RDP | 489 (467–533, n=5) | 2948 (2848–4000, n=5) | Salsa |
| mobile | SSH | 644 (622–669, n=5) | 890 (866–905, n=5) | Salsa |
| mobile | VNC | 649 (616–1002, n=5) | 1117 (1094–1260, n=5) | Salsa |
| mobile | RDP | 885 (832–1416, n=5) | 3597 (3554–4264, n=5) | Salsa |
| constrained | SSH | 878 (874–885, n=5) | 1240 (1235–1247, n=5) | Salsa |
| constrained | VNC | 1422 (1415–1458, n=5) | 1851 (1850–1858, n=5) | Salsa |
| constrained | RDP | 1610 (1585–1616, n=5) | 4114 (4104–4295, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 519 (505–534, n=3) | 571 (536–573, n=3) | Salsa |
| lan | VNC | 510 (485–558, n=3) | 487 (472–487, n=3) | level |
| lan | RDP | 691 (684–710, n=3) | 2925 (2916–2950, n=3) | Salsa |
| mobile | SSH | 2836 (2455–3217, n=2) | 10094 (9634–10554, n=2) | Salsa |
| mobile | VNC | 2773 (2539–3008, n=2) | 8521 (5956–11086, n=2) | Salsa |
| mobile | RDP | 2902 (2727–3078, n=2) | 11082 (8572–13593, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 400 (385–402, n=3) | 2183 (2181–2185, n=3) | Salsa |
| lan | VNC | 477 (475–490, n=3) | 2182 (2180–2183, n=3) | Salsa |
| lan | RDP | 510 (501–514, n=3) | 2243 (2188–2245, n=3) | Salsa |
| mobile | SSH | 398 (397–399, n=2) | 2134 (2026–2243, n=2) | Salsa |
| mobile | VNC | 414 (410–419, n=2) | 2269 (2258–2280, n=2) | Salsa |
| mobile | RDP | 429 (422–436, n=2) | 2310 (2294–2327, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 20 (20–20, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 25 (25–25, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 25 (25–25, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | VNC | 22 (22–22, n=2) | 33.5 (32–35, n=2) | Salsa |
| mobile | RDP | 22 (22–22, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 332 (332–332, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 309 (309–309, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 309 (309–360, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 322 (322–322, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 299 (299–299, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 299 (299–299, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1269 (1269–1269, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1203 (1203–1203, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1203 (1203–1203, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1240 (1240–1240, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1174 (1174–1174, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1174 (1174–1174, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (9.54–19.9, n=20) | 22.5 (7.98–40.4, n=20) | Salsa |
| lan | VNC | 28.4 (20.3–31.6, n=20) | 41.5 (33.6–50.8, n=20) | Salsa |
| lan | RDP | 25.3 (18.2–31.9, n=20) | 41.2 (35.2–46.3, n=20) | Salsa |
| broadband | SSH | 11.7 (5.5–18.6, n=20) | 36.9 (30.6–53.4, n=20) | Salsa |
| broadband | VNC | 43.9 (38.1–51.5, n=20) | 56.9 (51.1–60.9, n=20) | Salsa |
| broadband | RDP | 44.7 (38.5–52.5, n=20) | 59.7 (53.3–65.4, n=20) | Salsa |
| transcontinental | SSH | 12.4 (5.56–18, n=20) | 138 (129–146, n=20) | Salsa |
| transcontinental | VNC | 146 (140–149, n=10) | 156 (151–164, n=10) | Salsa |
| transcontinental | RDP | 143 (138–150, n=10) | 160 (151–166, n=10) | Salsa |
| lossy-wifi | SSH | 11.8 (6.04–18.1, n=20) | 59.6 (50.6–75.7, n=20) | Salsa |
| lossy-wifi | VNC | 65.3 (58.7–76.9, n=10) | 78.4 (73.3–93.1, n=10) | Salsa |
| lossy-wifi | RDP | 66.4 (60.2–71.5, n=10) | 81 (75.9–86.8, n=10) | Salsa |
| mobile | SSH | 13.3 (6.32–20, n=20) | 169 (149–192, n=20) | Salsa |
| mobile | VNC | 170 (151–295, n=10) | 206 (183–211, n=10) | Salsa |
| mobile | RDP | 185 (165–203, n=10) | 183 (168–195, n=10) | level |
| constrained | SSH | 14.7 (5.75–18.3, n=20) | 263 (259–273, n=20) | Salsa |
| constrained | VNC | 274 (270–281, n=10) | 289 (280–293, n=10) | Salsa |
| constrained | RDP | 273 (269–282, n=10) | 287 (281–297, n=10) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.756 (0.721–0.858, n=6) | 3.59 (3.49–3.69, n=6) | Salsa |
| lan | VNC | 0.771 (0.676–1.05, n=6) | 1.87 (1.73–1.99, n=6) | Salsa |
| lan | RDP | 1.12 (0.639–1.3, n=6) | 1.8 (1.73–1.86, n=6) | Salsa |
| broadband | SSH | 0.779 (0.669–0.938, n=6) | 3.62 (3.54–3.69, n=6) | Salsa |
| broadband | VNC | 0.902 (0.624–1.18, n=6) | 1.86 (1.78–1.89, n=6) | Salsa |
| broadband | RDP | 1.14 (0.64–1.15, n=6) | 1.97 (1.83–2.14, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.33–1.47, n=6) | 4.24 (4.16–4.31, n=6) | Salsa |
| lan | VNC | 1.41 (1.28–1.48, n=6) | 2.94 (2.85–2.99, n=6) | Salsa |
| lan | RDP | 1.57 (1.23–1.63, n=6) | 2.93 (2.8–2.94, n=6) | Salsa |
| broadband | SSH | 1.38 (1.27–1.41, n=6) | 4.24 (4.22–4.31, n=6) | Salsa |
| broadband | VNC | 1.43 (1.23–1.63, n=6) | 2.91 (2.88–2.93, n=6) | Salsa |
| broadband | RDP | 1.57 (1.23–1.58, n=6) | 2.97 (2.89–3.06, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (14.4–15.1, n=3) | 32.5 (32.3–33, n=3) | Salsa |
| lan | VNC | 34.4 (34.4–35, n=3) | 42.4 (42.3–42.6, n=3) | Salsa |
| lan | RDP | 28.5 (27.2–28.6, n=3) | 35.7 (35.3–36.2, n=3) | Salsa |
| broadband | SSH | 15.1 (14.6–15.1, n=3) | 32.7 (32.2–32.8, n=3) | Salsa |
| broadband | VNC | 34.4 (34.4–34.5, n=3) | 42 (42–42.5, n=3) | Salsa |
| broadband | RDP | 28.5 (27.2–28.6, n=3) | 35.5 (35–35.8, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.2–15.8, n=3) | 27 (26.6–27.1, n=3) | Salsa |
| lan | VNC | 20.6 (20.6–21, n=3) | 26.6 (26.3–27, n=3) | Salsa |
| lan | RDP | 22.5 (22.4–22.8, n=3) | 26.8 (26.3–27, n=3) | Salsa |
| broadband | SSH | 15.5 (15.2–15.8, n=3) | 26.8 (26.6–27, n=3) | Salsa |
| broadband | VNC | 20.6 (20.6–20.8, n=3) | 26.5 (26.4–26.5, n=3) | Salsa |
| broadband | RDP | 22.1 (21.7–22.4, n=3) | 26.7 (26.6–26.8, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.3 (53.2–53.6, n=3) | 120 (120–120, n=3) | Salsa |
| lan | VNC | 267 (258–279, n=3) | 1589 (1581–1596, n=3) | Salsa |
| lan | RDP | 106 (105–106, n=3) | 928 (925–937, n=3) | Salsa |
| broadband | SSH | 54 (54–54.1, n=3) | 125 (125–125, n=3) | Salsa |
| broadband | VNC | 264 (234–266, n=3) | 1597 (1596–1605, n=3) | Salsa |
| broadband | RDP | 93.7 (93.6–98.9, n=3) | 927 (915–939, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.3–15.5, n=3) | 40.3 (40.3–40.5, n=3) | Salsa |
| lan | VNC | 12.6 (12.4–12.8, n=3) | 56.9 (56.9–57.6, n=3) | Salsa |
| lan | RDP | 26.9 (25.3–27, n=3) | 35.5 (35.5–36, n=3) | Salsa |
| broadband | SSH | 15.2 (15.1–15.6, n=3) | 41 (40.9–41.1, n=3) | Salsa |
| broadband | VNC | 12.3 (12–12.8, n=3) | 57.2 (56.7–57.9, n=3) | Salsa |
| broadband | RDP | 21 (20.9–21.1, n=3) | 35.9 (35.2–36.2, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 179 (176–181, n=3) | 666 (662–672, n=3) | Salsa |
| lan | RDP | 478 (470–495, n=3) | 456 (450–463, n=3) | Guacamole |
| broadband | VNC | 175 (170–176, n=3) | 655 (654–657, n=3) | Salsa |
| broadband | RDP | 462 (436–532, n=3) | 452 (449–458, n=3) | level |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 45.9 (45.8–46.2, n=3) | 67.7 (67.1–68.2, n=3) | Salsa |
| lan | RDP | 65.8 (64.1–66.5, n=3) | 54.8 (54.6–55.1, n=3) | Guacamole |
| broadband | VNC | 45.4 (45.2–45.7, n=3) | 66.6 (66.4–66.9, n=3) | Salsa |
| broadband | RDP | 43.9 (43.6–44.5, n=3) | 54.3 (53.6–54.5, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3553 (3544–3612, n=3) | 9513 (9499–9551, n=3) | Salsa |
| lan | RDP | 866 (865–885, n=3) | 7783 (7755–7806, n=3) | Salsa |
| broadband | VNC | 3557 (3540–3635, n=3) | 9533 (9509–9566, n=3) | Salsa |
| broadband | RDP | 859 (845–877, n=3) | 7781 (7755–7808, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.7 (39.7–40.2, n=3) | 115 (115–118, n=3) | Salsa |
| lan | RDP | 34.9 (34.6–34.9, n=3) | 96 (92–96.1, n=3) | Salsa |
| broadband | VNC | 39.7 (39.5–39.9, n=3) | 103 (103–104, n=3) | Salsa |
| broadband | RDP | 21.2 (20.6–21.2, n=3) | 86 (85.3–86, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29.5–30.5, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (25–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| transcontinental | VNC | 30.5 (29.5–30.5, n=3) | 30 (29.5–30.5, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (24.5–25.5, n=3) | level |
| lossy-wifi | VNC | 28.5 (26.5–29.5, n=3) | 11 (9.5–12, n=3) | Salsa |
| lossy-wifi | RDP | 23 (21.5–24, n=3) | 12.5 (9–13.5, n=3) | Salsa |
| mobile | VNC | 29.5 (28–30, n=3) | 6 (6–7, n=3) | Salsa |
| mobile | RDP | 24 (18.5–25, n=3) | 6.5 (6–8.5, n=3) | Salsa |
| constrained | VNC | 12.5 (6.5–15, n=3) | 3.5 (3–4, n=3) | Salsa |
| constrained | RDP | 14.5 (12–22.5, n=3) | 4 (3–7, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–50, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 50 (33.3–50, n=9) | 50 (50–50, n=9) | level |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 50 (33.3–50, n=3) | 50 (50–50, n=3) | level |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–50, n=3) | level |
| lossy-wifi | VNC | 117 (100–117, n=3) | 183 (150–200, n=3) | Salsa |
| lossy-wifi | RDP | 133 (117–133, n=3) | 200 (133–217, n=3) | Salsa |
| mobile | VNC | 83.3 (66.7–100, n=3) | 400 (350–433, n=3) | Salsa |
| mobile | RDP | 167 (66.7–283, n=3) | 250 (167–418, n=3) | Salsa |
| constrained | VNC | 600 (450–767, n=3) | 333 (333–600, n=3) | Guacamole |
| constrained | RDP | 150 (100–418, n=3) | 326 (317–600, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 51 (48–64, n=9) | 62 (54–73, n=9) | Salsa |
| lan | RDP | 44 (43–45, n=9) | 73 (64–75, n=9) | Salsa |
| broadband | VNC | 62 (59–76, n=9) | 71 (67–84, n=9) | Salsa |
| broadband | RDP | 56 (47–57, n=9) | 78 (75–97, n=9) | Salsa |
| transcontinental | VNC | 108 (108–124, n=3) | 122 (122–138, n=3) | Salsa |
| transcontinental | RDP | 138 (123–139, n=3) | 141 (141–141, n=3) | Salsa |
| lossy-wifi | VNC | 72 (72–105, n=3) | 172 (139–172, n=3) | Salsa |
| lossy-wifi | RDP | 103 (103–104, n=3) | 197 (180–214, n=3) | Salsa |
| mobile | VNC | 139 (139–139, n=3) | 567 (533–633, n=3) | Salsa |
| mobile | RDP | 154 (137–154, n=3) | 649 (249–716, n=3) | Salsa |
| constrained | VNC | 1061 (577–1111, n=3) | 6029 (4046–7729, n=3) | Salsa |
| constrained | RDP | 214 (197–231, n=3) | 4135 (569–4352, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.9 (26.8–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 25.9 (25.9–25.9, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 26.5 (26.5–26.5, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.946 (0.946–0.946, n=3) | Salsa |
| constrained | RDP | 1 (1–1, n=3) | 0.966 (0.966–0.966, n=3) | Salsa |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.7 (48.6–48.7, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.1 (46.1–46.1, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 43.9 (43.9–44.2, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 46.1 (46.1–46.1, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 288 (283–309, n=3) | – | – |
| lan | RDP | 220 (52.8–233, n=3) | – | – |
| constrained | VNC | 1387 (1004–1600, n=3) | – | – |
| constrained | RDP | 1434 (1153–1624, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 646 (626–676, n=3) | 3223 (3175–3331, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13219 (13160–14087, n=3) | 17604 (17281–17757, n=3) | Salsa |
| broadband | SSH | 12972 | 17985 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 31.1 (28.5–31.6, n=3) | 3554 (3513–3555, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 226 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 54.8 | 213 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 101 | 352 | Salsa |
| lan | VNC | 167 | 304 | Salsa |
| lan | RDP | 138 | 320 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.184 (0.176–0.203, n=6) | 0.427 (0.35–0.452, n=6) | Salsa |
| lan | VNC | 0.209 (0.183–0.28, n=6) | 0.278 (0.237–0.316, n=6) | Salsa |
| lan | RDP | 0.188 (0.171–0.202, n=6) | 0.238 (0.213–0.248, n=6) | Salsa |
| broadband | SSH | 0.167 (0.165–0.173, n=6) | 0.277 (0.263–0.286, n=6) | Salsa |
| broadband | VNC | 0.217 (0.175–0.298, n=6) | 0.244 (0.209–0.257, n=6) | Salsa |
| broadband | RDP | 0.174 (0.172–0.192, n=6) | 0.24 (0.205–0.246, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.53 (1.52–1.6, n=3) | 4.1 (2.73–5.06, n=3) | Salsa |
| lan | VNC | 2.28 (2.19–2.34, n=3) | 4.13 (3.48–5.13, n=3) | Salsa |
| lan | RDP | 2.54 (2.53–2.6, n=3) | 3.72 (3.63–3.73, n=3) | Salsa |
| broadband | SSH | 1.36 (1.28–1.4, n=3) | 1.92 (1.91–2.02, n=3) | Salsa |
| broadband | VNC | 2.11 (2.08–2.14, n=3) | 3.25 (3.21–3.31, n=3) | Salsa |
| broadband | RDP | 2.43 (2.36–2.45, n=3) | 3.56 (3.44–3.71, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 3.97 (3.94–4.13, n=3) | 29.3 (27.7–30.6, n=3) | Salsa |
| lan | VNC | 19.2 (19.1–19.6, n=3) | 31.3 (30.4–32.3, n=3) | Salsa |
| lan | RDP | 8.64 (8.59–8.72, n=3) | 18.7 (18.6–18.9, n=3) | Salsa |
| broadband | SSH | 3.74 (3.58–3.85, n=3) | 26.5 (26.2–28.3, n=3) | Salsa |
| broadband | VNC | 18.6 (18.6–18.9, n=3) | 29.7 (29.2–29.8, n=3) | Salsa |
| broadband | RDP | 8.23 (8–8.43, n=3) | 19.2 (18.4–19.2, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 36.4 (35.4–37, n=3) | 54.4 (53.3–55.2, n=3) | Salsa |
| lan | RDP | 25.7 (24.5–25.8, n=3) | 54.1 (53.2–54.9, n=3) | Salsa |
| broadband | VNC | 35.1 (34.9–35.8, n=3) | 53.5 (52.2–54.2, n=3) | Salsa |
| broadband | RDP | 23.8 (23.6–24.8, n=3) | 53.7 (51.8–54.7, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 58.4 (57.2–60.3, n=3) | 88.9 (87.9–91.5, n=3) | Salsa |
| lan | RDP | 22.5 (22.2–22.5, n=3) | 77.7 (77.6–77.8, n=3) | Salsa |
| broadband | VNC | 60.6 (60.1–61.5, n=3) | 86 (85.9–87.7, n=3) | Salsa |
| broadband | RDP | 21.2 (20.8–21.4, n=3) | 75.9 (74.2–76.2, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 8.01 (6.74–8.29, n=3) | 10.6 (10.4–10.8, n=3) | Salsa |
| lan | VNC | 7.39 (6.64–8.29, n=3) | 10.6 (10.5–10.7, n=3) | Salsa |
| lan | RDP | 9.42 (7.92–9.48, n=3) | 12.5 (10.3–13.1, n=3) | Salsa |
| broadband | SSH | 7.92 (6.77–8.46, n=3) | 10.2 (9.96–10.8, n=3) | Salsa |
| broadband | VNC | 7.58 (6.13–7.62, n=3) | 10.3 (10.3–10.4, n=3) | Salsa |
| broadband | RDP | 9.19 (7.26–9.42, n=3) | 12.8 (10.8–13.4, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 73.9 (73.1–76.7, n=3) | 82.6 (81.7–84.5, n=3) | Salsa |
| lan | RDP | 50.3 (49.6–50.4, n=3) | 68.4 (68.4–70.3, n=3) | Salsa |
| broadband | VNC | 75.9 (75.4–76.3, n=3) | 79.6 (79.6–82.4, n=3) | Salsa |
| broadband | RDP | 48.4 (46.9–49, n=3) | 68.1 (67.7–69.6, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 7.27 (6.08–7.3, n=3) | 8.17 (8.15–8.25, n=3) | Salsa |
| lan | VNC | 5.34 (5.2–5.73, n=3) | 12 (8.14–12.2, n=3) | Salsa |
| lan | RDP | 5.55 (5.41–5.86, n=3) | 8.59 (8.29–8.77, n=3) | Salsa |
| broadband | SSH | 6.8 (6.26–6.97, n=3) | 8.1 (8.1–8.26, n=3) | Salsa |
| broadband | VNC | 5.33 (5.15–5.72, n=3) | 12.2 (8.14–12.3, n=3) | Salsa |
| broadband | RDP | 5.58 (5.42–5.84, n=3) | 8.56 (8.29–8.59, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 6.09 (5.88–6.41, n=3) | 9.15 (9.15–9.82, n=3) | Salsa |
| lan | RDP | 6.56 (6.47–6.79, n=3) | 10.3 (10.2–10.3, n=3) | Salsa |
| broadband | VNC | 6.11 (6.02–6.42, n=3) | 9.16 (8.52–10.2, n=3) | Salsa |
| broadband | RDP | 6.48 (6.27–6.49, n=3) | 10.2 (9.94–10.4, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 288 ms, 309 ms, 283 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 220 ms, 233 ms, 53 ms |
| constrained | VNC | Salsa | 3 of 3 | 1600 ms, 1004 ms, 1387 ms |
| constrained | VNC | Guacamole | 0 of 3 | never (25.9 dB after 15 s), never (25.9 dB after 15 s), never (25.9 dB after 15 s) |
| constrained | RDP | Guacamole | 0 of 3 | never (26.5 dB after 15 s), never (26.5 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 1624 ms, 1434 ms, 1153 ms |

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
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (4); wss (WebTransport not offered or failed), v, av01.0.05M.08 (1) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 646 ms | yes | no |
| VNC | 5 s | Salsa | 676 ms | yes | no |
| VNC | 5 s | Salsa | 626 ms | yes | no |
| VNC | 20 s | Salsa | 14087 ms | yes | no |
| VNC | 20 s | Salsa | 13160 ms | yes | no |
| VNC | 20 s | Salsa | 13219 ms | yes | no |
| VNC | 5 s | Guacamole | 3175 ms | yes | no |
| VNC | 5 s | Guacamole | 3223 ms | yes | no |
| VNC | 5 s | Guacamole | 3331 ms | yes | no |
| VNC | 20 s | Guacamole | 17281 ms | no | no |
| VNC | 20 s | Guacamole | 17604 ms | no | no |
| VNC | 20 s | Guacamole | 17757 ms | no | no |
| SSH | 20 s | Guacamole | 17985 ms | no | no |
| SSH | 20 s | Salsa | 12972 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.06 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 50002 kbit/s | 20002 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 9998 kbit/s | 0 % | yes |
| `lossy-wifi` | 40 ms | 20002 kbit/s | 10004 kbit/s | 2.83 % | yes |
| `mobile` | 163 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 14 ms at the median (1–57, n=40).

## The machine while it ran

20.6 % of its CPU busy on average (43.1 % at p90, the run's own browser and both products included); the 1-minute load 1.24 on average, 3.57 at most, sampled every 5 s (n=993). The run took 82.8 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
