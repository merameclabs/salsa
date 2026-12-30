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
  tree's ticks. `/proc/PID/stat`'s ticks alone, which this replaced, are a hundredth of a second
  each: over six seconds an idle server's few thousandths of a core came out in steps of 0.17 %,
  and to either product's side by chance. Where a thread's `schedstat` can't be read the ticks
  are used, and the run's notes say so. An idle session is measured three times, ten seconds
  each.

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
- **The times to sharp of a run made before the measure was repaired count from 3.1 s after
  the video's removal,** against a single picture of the target's screen, and end at the
  third sharp picture: [bench/README.md](../../bench/README.md), "The measures", says what was
  wrong and what the same build read afterwards. Such a run's 320 to 340 ms is a page that was
  sharp at some time in the first 3.4 s; the run's commit says which it is.
- **A frame's age is less the target's own delay** in showing it, which is measured before each
  watch (by dumping the target's screen) to within a frame's time or so.
- **Salsa's terminal and desktops draw with WebGL,** which this headless browser does in
  software: its browser CPU, and its key to picture on a fast link, are of that browser, not of
  one with a GPU.
- **The transport is Salsa's own choice each time,** and the app remembers a link where
  WebTransport lost the race: the table of how its sessions travelled says what each profile got.

## The run

<!-- bench:begin -->
Run `2026-12-30T18:26:22Z`: Salsa `salsa 0.2.0` at `b9387d731cec`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **235** / 342 | 258 / 270 | **429** / 2731 | Salsa 17, level 1, Guacamole 0 |
| First picture, empty cache, ms | mobile | **3431** / 6190 | **2717** / 10244 | **3367** / 10353 | Salsa 5, level 1, Guacamole 0 |
| Key to picture, ms | broadband | **13.2** / 35.2 | **44.4** / 58.5 | **44.3** / 57.7 | Salsa 16, level 2, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.752** / 3.55 | **1.03** / 1.83 | **0.988** / 1.84 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.3** / 32.9 | **34.4** / 42.1 | **27.3** / 35.4 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **53.6** / 120 | **262** / 1560 | **93.5** / 930 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **174** / 658 | 468 / 450 | Salsa 2, level 1, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3509** / 9531 | **880** / 7794 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **63** / 75 | **56** / 91 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 26.5 | **60.7** / 25.2 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | – | – | Salsa 0, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **606** / 3380 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13099** / 17979 | **13212** / 17523 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **96.1** / 304 | **165** / 291 | **132** / 303 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **58.3** / 90.2 | **21.2** / 79 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | 77.8 / 81 | **46.3** / 66.6 | Salsa 3, level 1, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **310** / 1398 | **287** / 1398 | **288** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **27.7** / 3994 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 202, level 17, Guacamole leads 2, of 221 rows.**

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

- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 453 against Salsa 491 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.7 against Salsa 69.9 kbit/s

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 204 (195–207, n=5) | 30325 (279–30350, n=5) | Salsa |
| lan | VNC | 164 (162–183, n=5) | 203 (181–203, n=5) | Salsa |
| lan | RDP | 391 (381–414, n=5) | 2637 (2635–2643, n=5) | Salsa |
| broadband | SSH | 235 (213–245, n=5) | 342 (331–350, n=5) | Salsa |
| broadband | VNC | 258 (255–266, n=5) | 270 (261–290, n=5) | level |
| broadband | RDP | 429 (417–515, n=5) | 2731 (2729–2748, n=5) | Salsa |
| transcontinental | SSH | 509 (504–515, n=5) | 719 (712–723, n=5) | Salsa |
| transcontinental | VNC | 528 (517–534, n=5) | 804 (795–807, n=5) | Salsa |
| transcontinental | RDP | 729 (721–733, n=5) | 3328 (3314–3329, n=5) | Salsa |
| lossy-wifi | SSH | 303 (289–1179, n=5) | 412 (374–420, n=5) | Salsa |
| lossy-wifi | VNC | 334 (302–628, n=5) | 447 (398–550, n=5) | Salsa |
| lossy-wifi | RDP | 526 (518–617, n=5) | 2924 (2846–3045, n=5) | Salsa |
| mobile | SSH | 627 (608–726, n=5) | 915 (852–929, n=5) | Salsa |
| mobile | VNC | 668 (660–1127, n=5) | 1202 (1053–1393, n=5) | Salsa |
| mobile | RDP | 874 (862–889, n=5) | 3589 (3555–4262, n=5) | Salsa |
| constrained | SSH | 913 (902–916, n=5) | 1245 (1235–1251, n=5) | Salsa |
| constrained | VNC | 1449 (1440–1455, n=5) | 1847 (1841–1981, n=5) | Salsa |
| constrained | RDP | 1636 (1619–1658, n=5) | 4121 (4111–4312, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 502 (484–519, n=3) | 571 (569–590, n=3) | Salsa |
| lan | VNC | 493 (474–495, n=3) | 509 (444–522, n=3) | level |
| lan | RDP | 677 (672–746, n=3) | 2943 (2941–2981, n=3) | Salsa |
| mobile | SSH | 3431 (3147–3715, n=2) | 6190 (5871–6510, n=2) | Salsa |
| mobile | VNC | 2717 (2456–2979, n=2) | 10244 (9242–11246, n=2) | Salsa |
| mobile | RDP | 3367 (3280–3454, n=2) | 10353 (7484–13223, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 375 (372–376, n=3) | 2182 (2180–2183, n=3) | Salsa |
| lan | VNC | 452 (384–454, n=3) | 2243 (2199–2249, n=3) | Salsa |
| lan | RDP | 489 (395–495, n=3) | 2192 (2188–2223, n=3) | Salsa |
| mobile | SSH | 391 (390–393, n=2) | 2018 (1788–2248, n=2) | Salsa |
| mobile | VNC | 409 (394–424, n=2) | 2039 (1783–2295, n=2) | Salsa |
| mobile | RDP | 464 (451–477, n=2) | 2303 (2301–2304, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | VNC | 22.5 (22–23, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | RDP | 23 (23–23, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 310 (310–310, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 287 (287–339, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 288 (287–318, n=3) | 1398 (1398–1398, n=3) | Salsa |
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
| lan | SSH | 14.1 (7.62–21.6, n=20) | 16.7 (9.24–33.3, n=20) | Salsa |
| lan | VNC | 21.8 (17.8–30.5, n=20) | 36.6 (29.5–41.7, n=20) | Salsa |
| lan | RDP | 22.6 (17.1–28.1, n=20) | 41.4 (31.7–44, n=20) | Salsa |
| broadband | SSH | 13.2 (4.71–17.9, n=20) | 35.2 (26.8–41.9, n=20) | Salsa |
| broadband | VNC | 44.4 (38.1–50.8, n=20) | 58.5 (51.6–70.1, n=20) | Salsa |
| broadband | RDP | 44.3 (38.1–50.1, n=20) | 57.7 (51.6–69.1, n=20) | Salsa |
| transcontinental | SSH | 10.7 (5.06–19.2, n=20) | 136 (131–146, n=20) | Salsa |
| transcontinental | VNC | 144 (137–146, n=10) | 157 (154–166, n=10) | Salsa |
| transcontinental | RDP | 141 (137–147, n=10) | 159 (152–167, n=10) | Salsa |
| lossy-wifi | SSH | 15 (5.19–18.8, n=20) | 57.3 (51.1–75.8, n=20) | Salsa |
| lossy-wifi | VNC | 70.4 (65.3–125, n=10) | 78.9 (68.8–83.6, n=10) | Salsa |
| lossy-wifi | RDP | 61.7 (54.5–68.1, n=10) | 81.2 (80.1–83.4, n=10) | Salsa |
| mobile | SSH | 13.1 (5.09–17.2, n=20) | 173 (135–187, n=20) | Salsa |
| mobile | VNC | 178 (151–217, n=10) | 178 (168–199, n=10) | level |
| mobile | RDP | 180 (146–380, n=10) | 178 (159–209, n=10) | level |
| constrained | SSH | 10.7 (5.21–15.8, n=20) | 268 (263–277, n=20) | Salsa |
| constrained | VNC | 271 (267–276, n=10) | 286 (282–293, n=10) | Salsa |
| constrained | RDP | 275 (271–279, n=10) | 288 (282–297, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.669–0.813, n=6) | 3.55 (3.5–3.63, n=6) | Salsa |
| lan | VNC | 0.762 (0.623–0.9, n=6) | 1.87 (1.73–1.92, n=6) | Salsa |
| lan | RDP | 0.918 (0.639–1.14, n=6) | 1.82 (1.68–1.86, n=6) | Salsa |
| broadband | SSH | 0.752 (0.669–0.774, n=6) | 3.55 (2.91–3.68, n=6) | Salsa |
| broadband | VNC | 1.03 (0.623–1.18, n=6) | 1.83 (1.78–1.9, n=6) | Salsa |
| broadband | RDP | 0.988 (0.692–1.18, n=6) | 1.84 (1.83–1.97, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.28–1.37, n=6) | 4.24 (4.18–4.28, n=6) | Salsa |
| lan | VNC | 1.37 (1.23–1.51, n=6) | 2.94 (2.85–2.94, n=6) | Salsa |
| lan | RDP | 1.46 (1.23–1.63, n=6) | 2.93 (2.8–2.98, n=6) | Salsa |
| broadband | SSH | 1.31 (1.27–1.38, n=6) | 4.26 (4.22–4.3, n=6) | Salsa |
| broadband | VNC | 1.49 (1.23–1.69, n=6) | 2.89 (2.85–2.93, n=6) | Salsa |
| broadband | RDP | 1.44 (1.28–1.67, n=6) | 2.93 (2.91–3.01, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (15–15.6, n=3) | 32.7 (32.4–33.2, n=3) | Salsa |
| lan | VNC | 34.4 (34.4–34.9, n=3) | 42.3 (42.2–42.4, n=3) | Salsa |
| lan | RDP | 27.5 (27.3–27.7, n=3) | 35.6 (35.4–35.7, n=3) | Salsa |
| broadband | SSH | 15.3 (14.8–15.3, n=3) | 32.9 (32–32.9, n=3) | Salsa |
| broadband | VNC | 34.4 (34.4–34.4, n=3) | 42.1 (41.8–42.4, n=3) | Salsa |
| broadband | RDP | 27.3 (27.1–27.3, n=3) | 35.4 (35.1–35.5, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.4–16.6, n=3) | 27.1 (26.9–27.2, n=3) | Salsa |
| lan | VNC | 20.7 (20.7–20.7, n=3) | 26.5 (26.4–26.5, n=3) | Salsa |
| lan | RDP | 21.7 (21.5–22.4, n=3) | 26.5 (26.4–26.8, n=3) | Salsa |
| broadband | SSH | 15.8 (15.6–15.8, n=3) | 26.7 (26.6–27, n=3) | Salsa |
| broadband | VNC | 21.4 (21.2–21.4, n=3) | 26.4 (26.2–26.5, n=3) | Salsa |
| broadband | RDP | 22.4 (22.1–22.4, n=3) | 26.4 (26.3–26.5, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.1 (53.1–53.4, n=3) | 115 (115–115, n=3) | Salsa |
| lan | VNC | 246 (213–265, n=3) | 1551 (1543–1551, n=3) | Salsa |
| lan | RDP | 105 (104–106, n=3) | 933 (932–939, n=3) | Salsa |
| broadband | SSH | 53.6 (53.6–54.5, n=3) | 120 (120–120, n=3) | Salsa |
| broadband | VNC | 262 (236–303, n=3) | 1560 (1560–1567, n=3) | Salsa |
| broadband | RDP | 93.5 (92.7–93.6, n=3) | 930 (928–938, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.6–15.7, n=3) | 40.1 (39.9–40.2, n=3) | Salsa |
| lan | VNC | 12.5 (12.4–12.6, n=3) | 55.6 (55–56.5, n=3) | Salsa |
| lan | RDP | 21.9 (21.8–22.1, n=3) | 35.5 (35.4–36.1, n=3) | Salsa |
| broadband | SSH | 15.4 (15.1–16, n=3) | 40.2 (40.1–40.3, n=3) | Salsa |
| broadband | VNC | 12.4 (12.1–12.9, n=3) | 56.4 (55.2–56.8, n=3) | Salsa |
| broadband | RDP | 21.1 (20.8–21.4, n=3) | 36.1 (35.9–36.3, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 177 (176–187, n=3) | 659 (658–668, n=3) | Salsa |
| lan | RDP | 491 (452–518, n=3) | 453 (443–464, n=3) | Guacamole |
| broadband | VNC | 174 (171–177, n=3) | 658 (655–659, n=3) | Salsa |
| broadband | RDP | 468 (442–509, n=3) | 450 (445–457, n=3) | level |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 46.2 (45.6–46.8, n=3) | 67.2 (67.2–68.1, n=3) | Salsa |
| lan | RDP | 69.9 (69.7–70.4, n=3) | 54.7 (53.7–55.3, n=3) | Guacamole |
| broadband | VNC | 45.7 (45.3–45.8, n=3) | 67.4 (66.8–67.4, n=3) | Salsa |
| broadband | RDP | 48.7 (47.3–49.9, n=3) | 54.6 (54.3–55.1, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3574 (3521–3625, n=3) | 9511 (9505–9534, n=3) | Salsa |
| lan | RDP | 890 (889–890, n=3) | 7795 (7756–7807, n=3) | Salsa |
| broadband | VNC | 3509 (3507–3606, n=3) | 9531 (9513–9578, n=3) | Salsa |
| broadband | RDP | 880 (880–881, n=3) | 7794 (7785–7811, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.7 (39.5–40.1, n=3) | 129 (127–132, n=3) | Salsa |
| lan | RDP | 35.8 (35.2–36.2, n=3) | 108 (108–109, n=3) | Salsa |
| broadband | VNC | 39.6 (39.2–40.1, n=3) | 104 (104–105, n=3) | Salsa |
| broadband | RDP | 21.1 (21–21.4, n=3) | 87.7 (87.7–88.7, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (25–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (29.5–30, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (25–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (25–25, n=3) | level |
| lossy-wifi | VNC | 29 (26.5–29, n=3) | 11.5 (9–12, n=3) | Salsa |
| lossy-wifi | RDP | 24 (22.5–24, n=3) | 11.5 (9.5–12, n=3) | Salsa |
| mobile | VNC | 28.5 (26–30, n=3) | 6.5 (6–7.5, n=3) | Salsa |
| mobile | RDP | 22 (21.5–25, n=3) | 6 (6–8.5, n=3) | Salsa |
| constrained | VNC | 29.5 (27.5–30, n=3) | 3.5 (3–4.5, n=3) | Salsa |
| constrained | RDP | 25 (25–25, n=3) | 3 (3–7.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 50 (33.3–50, n=9) | 50 (50–50, n=9) | level |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 33.3 (33.3–50, n=3) | 66.7 (50–66.7, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 100 (83.3–117, n=3) | 183 (183–200, n=3) | Salsa |
| lossy-wifi | RDP | 117 (83.3–133, n=3) | 183 (167–183, n=3) | Salsa |
| mobile | VNC | 217 (66.7–233, n=3) | 350 (300–433, n=3) | Salsa |
| mobile | RDP | 195 (83.3–250, n=3) | 267 (221–283, n=3) | Salsa |
| constrained | VNC | 83.3 (50–161, n=3) | 333 (333–439, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 467 (317–567, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 54 (51–62, n=9) | 62 (57–67, n=9) | Salsa |
| lan | RDP | 35 (34–35, n=9) | 74 (73–78, n=9) | Salsa |
| broadband | VNC | 63 (58–66, n=9) | 75 (67–81, n=9) | Salsa |
| broadband | RDP | 56 (48–58, n=9) | 91 (75–91, n=9) | Salsa |
| transcontinental | VNC | 122 (122–122, n=3) | 141 (141–141, n=3) | Salsa |
| transcontinental | RDP | 131 (131–131, n=3) | 148 (148–148, n=3) | Salsa |
| lossy-wifi | VNC | 78 (78–95, n=3) | 142 (125–158, n=3) | Salsa |
| lossy-wifi | RDP | 99 (98–99, n=3) | 213 (163–246, n=3) | Salsa |
| mobile | VNC | 124 (124–124, n=3) | 330 (230–347, n=3) | Salsa |
| mobile | RDP | 160 (160–160, n=3) | 284 (283–300, n=3) | Salsa |
| constrained | VNC | 165 (165–182, n=3) | 5840 (4173–7256, n=3) | Salsa |
| constrained | RDP | 207 (191–207, n=3) | 4106 (3005–5822, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 26.5 (26.4–28.2, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 25.2 (25.2–25.2, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.965 (0.965–0.983, n=3) | Salsa |
| constrained | RDP | 1 (1–1, n=3) | 0.927 (0.927–0.927, n=3) | Salsa |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.3 (48.2–48.4, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46 (46–46.1, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 50.1 (49.7–64.4, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 36.7 (36.7–36.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 838 (312–903, n=3) | – | – |
| lan | RDP | 226 (220–231, n=3) | – | – |
| constrained | VNC | 1333 (1200–1363, n=3) | – | – |
| constrained | RDP | 1050 (1006–1217, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 606 (605–656, n=3) | 3380 (3323–3411, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13212 (13156–13907, n=3) | 17523 (17296–17783, n=3) | Salsa |
| broadband | SSH | 13099 | 17979 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 27.7 (26.7–28, n=3) | 3994 (3949–4134, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 49.4 | 217 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 96.1 | 304 | Salsa |
| lan | VNC | 165 | 291 | Salsa |
| lan | RDP | 132 | 303 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.169 (0.16–0.179, n=6) | 0.428 (0.324–0.456, n=6) | Salsa |
| lan | VNC | 0.167 (0.15–0.193, n=6) | 0.249 (0.197–0.366, n=6) | Salsa |
| lan | RDP | 0.164 (0.137–0.183, n=6) | 0.207 (0.193–0.209, n=6) | Salsa |
| broadband | SSH | 0.159 (0.141–0.187, n=6) | 0.245 (0.241–0.249, n=6) | Salsa |
| broadband | VNC | 0.188 (0.16–0.364, n=6) | 0.201 (0.187–0.206, n=6) | Salsa |
| broadband | RDP | 0.158 (0.151–0.177, n=6) | 0.205 (0.192–0.215, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.26 (1.09–1.34, n=3) | 2.97 (2.77–3.64, n=3) | Salsa |
| lan | VNC | 2 (1.95–2.04, n=3) | 3.23 (3.08–3.51, n=3) | Salsa |
| lan | RDP | 1.93 (1.93–2.05, n=3) | 3.28 (3.27–3.38, n=3) | Salsa |
| broadband | SSH | 1.03 (0.96–1.05, n=3) | 2.19 (1.86–2.3, n=3) | Salsa |
| broadband | VNC | 1.96 (1.92–2, n=3) | 3.26 (3.06–3.83, n=3) | Salsa |
| broadband | RDP | 1.93 (1.93–1.98, n=3) | 3.23 (3.19–3.41, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 3.4 (3.3–3.45, n=3) | 34.8 (34.6–35.9, n=3) | Salsa |
| lan | VNC | 15 (15–15.1, n=3) | 29 (28.7–29, n=3) | Salsa |
| lan | RDP | 7.42 (7.31–7.44, n=3) | 17.7 (17.6–18.3, n=3) | Salsa |
| broadband | SSH | 3.33 (3.32–3.37, n=3) | 33.4 (33–33.6, n=3) | Salsa |
| broadband | VNC | 15.5 (15.3–15.6, n=3) | 28.3 (28.2–28.4, n=3) | Salsa |
| broadband | RDP | 7.22 (7.21–7.42, n=3) | 17.8 (17.6–17.9, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 31.1 (31–32.2, n=3) | 60.3 (58.9–62.1, n=3) | Salsa |
| lan | RDP | 27.2 (26.7–28.4, n=3) | 60.6 (59.9–63.3, n=3) | Salsa |
| broadband | VNC | 31.4 (31.3–31.5, n=3) | 60.6 (60.5–61.1, n=3) | Salsa |
| broadband | RDP | 26.6 (26.4–27.6, n=3) | 63.5 (62.5–64.3, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 54.2 (52.5–57.4, n=3) | 91.2 (90.5–93.5, n=3) | Salsa |
| lan | RDP | 21.8 (21.8–21.9, n=3) | 81 (80.5–81.1, n=3) | Salsa |
| broadband | VNC | 58.3 (57.5–58.5, n=3) | 90.2 (89.7–91.2, n=3) | Salsa |
| broadband | RDP | 21.2 (21.1–21.7, n=3) | 79 (78.5–79.2, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 8.46 (5.39–8.94, n=3) | 8.9 (8.45–9.21, n=3) | level |
| lan | VNC | 6.72 (5.42–7.05, n=3) | 9.98 (9.59–10.3, n=3) | Salsa |
| lan | RDP | 8.02 (6.41–8.35, n=3) | 11.2 (10.2–11.8, n=3) | Salsa |
| broadband | SSH | 7.47 (5.8–7.95, n=3) | 9.2 (9.05–9.58, n=3) | Salsa |
| broadband | VNC | 6.69 (5.37–6.78, n=3) | 10.9 (10.2–10.9, n=3) | Salsa |
| broadband | RDP | 8.05 (6.75–8.15, n=3) | 11.8 (10.4–12, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 76.3 (73.1–77.2, n=3) | 78.6 (78.3–79.1, n=3) | Salsa |
| lan | RDP | 46.2 (46.1–46.4, n=3) | 67.3 (65.9–67.8, n=3) | Salsa |
| broadband | VNC | 77.8 (77.1–80.2, n=3) | 81 (78.7–83.8, n=3) | level |
| broadband | RDP | 46.3 (45.7–46.6, n=3) | 66.6 (65.6–68, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.53 (6.26–7.3, n=3) | 8.17 (8.16–8.34, n=3) | Salsa |
| lan | VNC | 5.15 (4.99–5.51, n=3) | 8.1 (8.1–12.2, n=3) | Salsa |
| lan | RDP | 5.04 (5.04–5.62, n=3) | 8.62 (8.15–8.74, n=3) | Salsa |
| broadband | SSH | 7.12 (6.55–7.26, n=3) | 8.14 (8.1–8.27, n=3) | Salsa |
| broadband | VNC | 5.13 (5.01–5.4, n=3) | 8.21 (8.11–8.22, n=3) | Salsa |
| broadband | RDP | 5.22 (5.2–5.6, n=3) | 8.61 (8.6–8.69, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 6.1 (5.66–6.13, n=3) | 8.53 (8.47–8.78, n=3) | Salsa |
| lan | RDP | 6.36 (6–6.38, n=3) | 9.2 (9.04–9.48, n=3) | Salsa |
| broadband | VNC | 5.89 (5.66–6.28, n=3) | 8.95 (8.75–9.13, n=3) | Salsa |
| broadband | RDP | 6.04 (6.03–6.37, n=3) | 9.28 (9.25–10.3, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 903 ms, 838 ms, 312 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 220 ms, 231 ms, 226 ms |
| constrained | VNC | Salsa | 3 of 3 | 1333 ms, 1200 ms, 1363 ms |
| constrained | VNC | Guacamole | 0 of 3 | never (26.4 dB after 15 s), never (28.2 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Guacamole | 0 of 3 | never (25.2 dB after 15 s), never (25.2 dB after 15 s), never (25.2 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 1006 ms, 1050 ms, 1217 ms |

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
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (WebTransport not offered or failed), v, av01.0.05M.08 (1) |
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (WebTransport not offered or failed), v, av01.0.05M.08 (1) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 605 ms | yes | no |
| VNC | 5 s | Salsa | 606 ms | yes | no |
| VNC | 5 s | Salsa | 656 ms | yes | no |
| VNC | 20 s | Salsa | 13907 ms | yes | no |
| VNC | 20 s | Salsa | 13156 ms | yes | no |
| VNC | 20 s | Salsa | 13212 ms | yes | no |
| VNC | 5 s | Guacamole | 3323 ms | yes | no |
| VNC | 5 s | Guacamole | 3380 ms | yes | no |
| VNC | 5 s | Guacamole | 3411 ms | yes | no |
| VNC | 20 s | Guacamole | 17296 ms | no | no |
| VNC | 20 s | Guacamole | 17523 ms | no | no |
| VNC | 20 s | Guacamole | 17783 ms | no | no |
| SSH | 20 s | Guacamole | 17979 ms | no | no |
| SSH | 20 s | Salsa | 13099 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.07 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 14 ms at the median (-2–43, n=40).

## The machine while it ran

20.9 % of its CPU busy on average (42.9 % at p90, the run's own browser and both products included); the 1-minute load 1.2 on average, 3.44 at most, sampled every 5 s (n=1002). The run took 83.6 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
