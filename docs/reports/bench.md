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
Run `2026-12-27T22:48:19Z`: Salsa `salsa 0.2.0` at `3f7ade860eb3`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **198** / 294 | **186** / 225 | **378** / 2678 | Salsa 17, level 1, Guacamole 0 |
| First picture, empty cache, ms | mobile | **3623** / 6556 | **3034** / 9203 | **3694** / 10672 | Salsa 5, level 0, Guacamole 1 |
| Key to picture, ms | broadband | **9.77** / 35.6 | **40** / 56.7 | **39.3** / 55.2 | Salsa 17, level 1, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.805** / 3.61 | **0.944** / 1.88 | **1.08** / 1.93 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.3** / 32.7 | **35.4** / 42.4 | **28.1** / 35.3 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **53.9** / 125 | **275** / 1621 | **94** / 931 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **176** / 660 | 444 / 452 | Salsa 3, level 1, Guacamole 0 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **2019** / 15240 | **648** / 12011 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **49** / 66 | **37** / 75 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.8 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1296 / **1087** | **1784** / 2534 | Salsa 1, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **706** / 3556 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13650** / 17593 | **12766** / 17384 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **92.4** / 310 | **159** / 297 | **129** / 312 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **32** / 66.1 | **16.4** / 60.4 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **43.5** / 61.2 | **34** / 46.8 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **299** / 1398 | **276** / 1398 | **277** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **20** / 2643 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 205, level 16, Guacamole leads 2, of 223 rows.**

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

- First picture, empty cache, VNC, `lan`: Guacamole 355 against Salsa 424 ms
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 1087 against Salsa 1296 ms

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 162 (141–173, n=5) | 30273 (233–30312, n=5) | Salsa |
| lan | VNC | 137 (121–149, n=5) | 140 (135–154, n=5) | level |
| lan | RDP | 302 (293–331, n=5) | 2576 (2572–2582, n=5) | Salsa |
| broadband | SSH | 198 (168–212, n=5) | 294 (259–300, n=5) | Salsa |
| broadband | VNC | 186 (183–206, n=5) | 225 (219–233, n=5) | Salsa |
| broadband | RDP | 378 (358–382, n=5) | 2678 (2669–2685, n=5) | Salsa |
| transcontinental | SSH | 492 (475–507, n=5) | 692 (684–709, n=5) | Salsa |
| transcontinental | VNC | 480 (478–499, n=5) | 784 (781–800, n=5) | Salsa |
| transcontinental | RDP | 666 (659–678, n=5) | 3285 (3280–3289, n=5) | Salsa |
| lossy-wifi | SSH | 269 (255–407, n=5) | 388 (382–568, n=5) | Salsa |
| lossy-wifi | VNC | 315 (264–833, n=5) | 382 (356–489, n=5) | Salsa |
| lossy-wifi | RDP | 456 (446–822, n=5) | 2915 (2798–3636, n=5) | Salsa |
| mobile | SSH | 648 (576–901, n=5) | 865 (811–892, n=5) | Salsa |
| mobile | VNC | 629 (606–652, n=5) | 1101 (1085–1228, n=5) | Salsa |
| mobile | RDP | 823 (791–1026, n=5) | 3548 (3455–4267, n=5) | Salsa |
| constrained | SSH | 882 (873–896, n=5) | 1205 (1203–1211, n=5) | Salsa |
| constrained | VNC | 1424 (1418–1442, n=5) | 1859 (1833–1866, n=5) | Salsa |
| constrained | RDP | 1543 (1526–1557, n=5) | 4286 (4284–4293, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 386 (374–408, n=3) | 452 (440–471, n=3) | Salsa |
| lan | VNC | 424 (424–456, n=3) | 355 (354–355, n=3) | Guacamole |
| lan | RDP | 573 (569–581, n=3) | 2785 (2751–2792, n=3) | Salsa |
| mobile | SSH | 3623 (3497–3749, n=2) | 6556 (5835–7276, n=2) | Salsa |
| mobile | VNC | 3034 (2430–3637, n=2) | 9203 (7139–11267, n=2) | Salsa |
| mobile | RDP | 3694 (3527–3861, n=2) | 10672 (8236–13109, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 364 (359–364, n=3) | 2182 (2181–2195, n=3) | Salsa |
| lan | VNC | 450 (449–454, n=3) | 2182 (2182–2205, n=3) | Salsa |
| lan | RDP | 377 (377–474, n=3) | 2187 (2186–2188, n=3) | Salsa |
| mobile | SSH | 376 (376–376, n=2) | 1959 (1808–2111, n=2) | Salsa |
| mobile | VNC | 406 (393–420, n=2) | 2111 (2093–2130, n=2) | Salsa |
| mobile | RDP | 463 (455–470, n=2) | 2295 (2290–2300, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 31 (31–31, n=2) | Salsa |
| mobile | VNC | 22.5 (22–23, n=2) | 30.5 (30–31, n=2) | Salsa |
| mobile | RDP | 23 (23–23, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 299 (299–299, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 276 (276–276, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 277 (277–323, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 299 (299–299, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1171 (1171–1171, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1093 (1093–1093, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1093 (1093–1093, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1171 (1171–1171, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1093 (1093–1093, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1093 (1093–1093, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 12.9 (5.94–19.4, n=20) | 14.4 (7.16–24.9, n=20) | Salsa |
| lan | VNC | 24.7 (19.5–29.5, n=20) | 37.1 (29.2–43.8, n=20) | Salsa |
| lan | RDP | 21 (16.9–25.4, n=20) | 34 (28.9–43.4, n=20) | Salsa |
| broadband | SSH | 9.77 (3.87–18.1, n=20) | 35.6 (28.9–43.3, n=20) | Salsa |
| broadband | VNC | 40 (36–47.5, n=20) | 56.7 (48.7–62.8, n=20) | Salsa |
| broadband | RDP | 39.3 (34.8–48.6, n=20) | 55.2 (49–63.3, n=20) | Salsa |
| transcontinental | SSH | 11.7 (5.47–19.2, n=20) | 133 (126–141, n=20) | Salsa |
| transcontinental | VNC | 141 (138–151, n=10) | 156 (148–162, n=10) | Salsa |
| transcontinental | RDP | 145 (137–151, n=10) | 160 (153–167, n=10) | Salsa |
| lossy-wifi | SSH | 10.6 (4.78–18, n=20) | 51.9 (46.9–60.7, n=20) | Salsa |
| lossy-wifi | VNC | 65.8 (59.9–70.4, n=10) | 74.3 (68.5–86.1, n=10) | Salsa |
| lossy-wifi | RDP | 67.8 (57.5–71.8, n=10) | 74.4 (69.4–83.1, n=10) | Salsa |
| mobile | SSH | 10.2 (3.47–13.9, n=20) | 171 (149–279, n=20) | Salsa |
| mobile | VNC | 168 (153–188, n=10) | 187 (169–206, n=10) | Salsa |
| mobile | RDP | 180 (169–209, n=10) | 187 (162–206, n=10) | level |
| constrained | SSH | 11.1 (6.72–18.9, n=20) | 263 (257–270, n=20) | Salsa |
| constrained | VNC | 273 (268–281, n=10) | 288 (282–295, n=10) | Salsa |
| constrained | RDP | 275 (268–279, n=10) | 285 (279–292, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.753 (0.669–0.76, n=6) | 3.54 (3.28–3.63, n=6) | Salsa |
| lan | VNC | 0.813 (0.676–0.885, n=6) | 1.8 (1.68–2.04, n=6) | Salsa |
| lan | RDP | 0.891 (0.692–1.09, n=6) | 1.82 (1.73–1.97, n=6) | Salsa |
| broadband | SSH | 0.805 (0.669–0.885, n=6) | 3.61 (3.49–3.68, n=6) | Salsa |
| broadband | VNC | 0.944 (0.676–1.07, n=6) | 1.88 (1.78–1.92, n=6) | Salsa |
| broadband | RDP | 1.08 (0.692–1.14, n=6) | 1.93 (1.73–1.98, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.31 (1.28–1.33, n=6) | 4.24 (4.16–4.3, n=6) | Salsa |
| lan | VNC | 1.41 (1.28–1.42, n=6) | 2.91 (2.8–3.12, n=6) | Salsa |
| lan | RDP | 1.41 (1.28–1.58, n=6) | 2.93 (2.86–3.01, n=6) | Salsa |
| broadband | SSH | 1.35 (1.28–1.36, n=6) | 4.26 (4.17–4.3, n=6) | Salsa |
| broadband | VNC | 1.39 (1.28–1.48, n=6) | 2.93 (2.85–2.94, n=6) | Salsa |
| broadband | RDP | 1.54 (1.28–1.63, n=6) | 2.94 (2.88–3.01, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (14.9–15.7, n=3) | 33 (32.9–33.1, n=3) | Salsa |
| lan | VNC | 35.4 (35–36.2, n=3) | 42.6 (42.3–42.8, n=3) | Salsa |
| lan | RDP | 27.6 (27.6–28.4, n=3) | 35.6 (35.6–35.8, n=3) | Salsa |
| broadband | SSH | 15.3 (14.8–15.3, n=3) | 32.7 (32.2–33.1, n=3) | Salsa |
| broadband | VNC | 35.4 (34.8–35.5, n=3) | 42.4 (42.1–42.9, n=3) | Salsa |
| broadband | RDP | 28.1 (28–28.1, n=3) | 35.3 (35.2–36.3, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.3 (16.1–16.6, n=3) | 27 (26.7–27.7, n=3) | Salsa |
| lan | VNC | 21.4 (21–22, n=3) | 27.3 (26.6–27.5, n=3) | Salsa |
| lan | RDP | 22.6 (22.3–22.8, n=3) | 26.7 (26.6–27.4, n=3) | Salsa |
| broadband | SSH | 15.8 (15.6–16.3, n=3) | 27.5 (26.7–28.1, n=3) | Salsa |
| broadband | VNC | 21.8 (21.4–21.8, n=3) | 27.3 (26.5–27.4, n=3) | Salsa |
| broadband | RDP | 22.3 (22.2–22.5, n=3) | 27.1 (26.5–27.2, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.2 (53.1–53.9, n=3) | 121 (121–121, n=3) | Salsa |
| lan | VNC | 271 (267–276, n=3) | 1612 (1605–1612, n=3) | Salsa |
| lan | RDP | 105 (105–107, n=3) | 933 (929–937, n=3) | Salsa |
| broadband | SSH | 53.9 (53.7–54.3, n=3) | 125 (125–125, n=3) | Salsa |
| broadband | VNC | 275 (260–284, n=3) | 1621 (1613–1636, n=3) | Salsa |
| broadband | RDP | 94 (93.9–94.2, n=3) | 931 (928–933, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.4 (15.1–15.6, n=3) | 40.8 (40.8–41, n=3) | Salsa |
| lan | VNC | 12.6 (12.4–12.9, n=3) | 58.4 (57.6–58.8, n=3) | Salsa |
| lan | RDP | 21.9 (21.8–22.3, n=3) | 35.7 (35–36, n=3) | Salsa |
| broadband | SSH | 15.2 (15.2–15.4, n=3) | 40.7 (40.6–41.1, n=3) | Salsa |
| broadband | VNC | 12.6 (12.2–12.8, n=3) | 57.6 (57.5–58.3, n=3) | Salsa |
| broadband | RDP | 20.8 (20.8–21, n=3) | 35.5 (34.9–35.9, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 177 (176–177, n=3) | 664 (662–667, n=3) | Salsa |
| lan | RDP | 433 (422–462, n=3) | 460 (448–460, n=3) | Salsa |
| broadband | VNC | 176 (174–178, n=3) | 660 (658–663, n=3) | Salsa |
| broadband | RDP | 444 (442–472, n=3) | 452 (450–454, n=3) | level |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 45.9 (45.8–46.1, n=3) | 67.6 (67.5–68.5, n=3) | Salsa |
| lan | RDP | 54.5 (54–55.9, n=3) | 55 (54.7–55.4, n=3) | level |
| broadband | VNC | 45.4 (45.4–46, n=3) | 66.6 (66.5–67.2, n=3) | Salsa |
| broadband | RDP | 41.3 (40.8–42, n=3) | 54 (53.8–54.2, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 2035 (1968–2142, n=3) | 15215 (15203–15219, n=3) | Salsa |
| lan | RDP | 658 (657–658, n=3) | 12116 (12108–12141, n=3) | Salsa |
| broadband | VNC | 2019 (1956–2141, n=3) | 15240 (15223–15286, n=3) | Salsa |
| broadband | RDP | 648 (641–651, n=3) | 12011 (11980–12077, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.9 (24.2–25.6, n=3) | 182 (180–186, n=3) | Salsa |
| lan | RDP | 35.1 (35–35.6, n=3) | 149 (146–151, n=3) | Salsa |
| broadband | VNC | 24.6 (24.2–25.4, n=3) | 166 (165–167, n=3) | Salsa |
| broadband | RDP | 20.8 (20.4–20.9, n=3) | 151 (149–152, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29.5–30, n=9) | level |
| lan | RDP | 25 (24.5–25, n=9) | 25 (25–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (25–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 29.5 (29.5–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (25–25, n=3) | level |
| lossy-wifi | VNC | 29 (27–29, n=3) | 9 (7.5–9.5, n=3) | Salsa |
| lossy-wifi | RDP | 24.5 (24–25, n=3) | 8.5 (7.5–9.5, n=3) | Salsa |
| mobile | VNC | 26 (15.5–29, n=3) | 5 (4–5.5, n=3) | Salsa |
| mobile | RDP | 24.5 (19–25, n=3) | 4.5 (4.5–5, n=3) | Salsa |
| constrained | VNC | 29 (26.5–29.5, n=3) | 2 (2–2.5, n=3) | Salsa |
| constrained | RDP | 25 (23–25.5, n=3) | 2 (2–2, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–66.7, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 33.3 (33.3–50, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 50 (33.3–50, n=3) | 50 (50–66.7, n=3) | Salsa |
| transcontinental | RDP | 50 (50–66.7, n=3) | 50 (50–50, n=3) | level |
| lossy-wifi | VNC | 117 (100–117, n=3) | 200 (183–233, n=3) | Salsa |
| lossy-wifi | RDP | 117 (83.3–133, n=3) | 233 (167–267, n=3) | Salsa |
| mobile | VNC | 200 (66.7–800, n=3) | 367 (283–400, n=3) | Salsa |
| mobile | RDP | 66.7 (66.7–267, n=3) | 300 (283–317, n=3) | Salsa |
| constrained | VNC | 100 (83.3–133, n=3) | 517 (500–633, n=3) | Salsa |
| constrained | RDP | 117 (83.3–117, n=3) | 517 (517–590, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 36 (31–37, n=9) | 48 (46–59, n=9) | Salsa |
| lan | RDP | 34 (26–36, n=9) | 58 (52–70, n=9) | Salsa |
| broadband | VNC | 49 (43–50, n=9) | 66 (55–67, n=9) | Salsa |
| broadband | RDP | 37 (36–46, n=9) | 75 (71–76, n=9) | Salsa |
| transcontinental | VNC | 105 (105–105, n=3) | 117 (116–117, n=3) | Salsa |
| transcontinental | RDP | 102 (102–103, n=3) | 136 (136–136, n=3) | Salsa |
| lossy-wifi | VNC | 64 (48–64, n=3) | 159 (159–176, n=3) | Salsa |
| lossy-wifi | RDP | 74 (74–74, n=3) | 206 (189–222, n=3) | Salsa |
| mobile | VNC | 123 (106–123, n=3) | 528 (445–1027, n=3) | Salsa |
| mobile | RDP | 132 (132–132, n=3) | 618 (453–1253, n=3) | Salsa |
| constrained | VNC | 171 (170–187, n=3) | 6253 (3903–8120, n=3) | Salsa |
| constrained | RDP | 194 (177–194, n=3) | 6233 (4567–8067, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.8 (56.8–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (52.7–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (1–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (1–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.5 (48.5–48.5, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46 (45.9–46, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (100–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (94.7–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 248 (225–379, n=3) | – | – |
| lan | RDP | 179 (166–180, n=3) | – | – |
| constrained | VNC | 1296 (1085–1977, n=3) | 1087 (1053–1678, n=3) | Guacamole |
| constrained | RDP | 1784 (1524–2386, n=3) | 2534 (1903–10730, n=3) | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 706 (689–1954, n=3) | 3556 (3080–3816, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 12766 (12656–13637, n=3) | 17384 (17271–17556, n=3) | Salsa |
| broadband | SSH | 13650 | 17593 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 20 (19.6–21.1, n=3) | 2643 (2609–2790, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 50.6 | 243 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 92.4 | 310 | Salsa |
| lan | VNC | 159 | 297 | Salsa |
| lan | RDP | 129 | 312 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.144 (0.119–0.146, n=6) | 0.328 (0.278–0.347, n=6) | Salsa |
| lan | VNC | 0.145 (0.118–0.171, n=6) | 0.205 (0.182–0.337, n=6) | Salsa |
| lan | RDP | 0.143 (0.128–0.169, n=6) | 0.194 (0.185–0.202, n=6) | Salsa |
| broadband | SSH | 0.125 (0.111–0.129, n=6) | 0.219 (0.171–0.267, n=6) | Salsa |
| broadband | VNC | 0.154 (0.137–0.161, n=6) | 0.151 (0.108–0.166, n=6) | level |
| broadband | RDP | 0.144 (0.123–0.176, n=6) | 0.161 (0.146–0.174, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.02 (0.957–1.09, n=3) | 2.21 (1.85–3.06, n=3) | Salsa |
| lan | VNC | 1.49 (1.35–1.79, n=3) | 2.67 (2.54–2.73, n=3) | Salsa |
| lan | RDP | 1.96 (1.91–2.01, n=3) | 2.79 (2.38–2.91, n=3) | Salsa |
| broadband | SSH | 0.788 (0.721–0.801, n=3) | 1.49 (1.39–1.92, n=3) | Salsa |
| broadband | VNC | 1.59 (1.56–1.64, n=3) | 2.47 (2.31–2.51, n=3) | Salsa |
| broadband | RDP | 1.24 (1.2–1.33, n=3) | 2.29 (2.24–2.6, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 2.73 (2.66–2.8, n=3) | 18.9 (17.2–19.8, n=3) | Salsa |
| lan | VNC | 11.9 (11.3–12.5, n=3) | 21.2 (20.7–21.4, n=3) | Salsa |
| lan | RDP | 6.15 (6.03–6.25, n=3) | 12.9 (12.6–13, n=3) | Salsa |
| broadband | SSH | 2.62 (2.59–2.65, n=3) | 19.1 (18.6–19.1, n=3) | Salsa |
| broadband | VNC | 12.4 (12.1–12.5, n=3) | 19.8 (19.1–20.2, n=3) | Salsa |
| broadband | RDP | 5.75 (5.34–5.88, n=3) | 12 (11.9–12.3, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 23.3 (21.5–23.7, n=3) | 36.6 (35.8–37.6, n=3) | Salsa |
| lan | RDP | 16 (15.9–16.9, n=3) | 37.4 (37.2–38.4, n=3) | Salsa |
| broadband | VNC | 22.2 (22–22.8, n=3) | 36.3 (35.2–37.3, n=3) | Salsa |
| broadband | RDP | 15 (14.3–15.8, n=3) | 34.4 (34.1–35.8, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 31.7 (31.4–32.9, n=3) | 69.8 (68.7–73.2, n=3) | Salsa |
| lan | RDP | 17.7 (17.5–17.8, n=3) | 63 (62.3–64.2, n=3) | Salsa |
| broadband | VNC | 32 (31.5–33.1, n=3) | 66.1 (65.1–66.6, n=3) | Salsa |
| broadband | RDP | 16.4 (14.7–16.5, n=3) | 60.4 (57.9–61, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 5.69 (4.67–6.42, n=3) | 6.49 (6.47–7.04, n=3) | Salsa |
| lan | VNC | 4.13 (4.1–5.56, n=3) | 7.72 (7.06–7.95, n=3) | Salsa |
| lan | RDP | 6.83 (5.87–7.76, n=3) | 10.4 (7.36–10.6, n=3) | Salsa |
| broadband | SSH | 4.51 (4.06–4.85, n=3) | 6.55 (5.53–8.09, n=3) | Salsa |
| broadband | VNC | 5.16 (4.3–5.32, n=3) | 8.2 (7.63–8.37, n=3) | Salsa |
| broadband | RDP | 5.01 (4.3–5.17, n=3) | 8.54 (7.19–10.1, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 44.3 (41.7–44.3, n=3) | 62.5 (60.6–64.4, n=3) | Salsa |
| lan | RDP | 37 (37–37.2, n=3) | 48.1 (46.6–49.7, n=3) | Salsa |
| broadband | VNC | 43.5 (43.4–45.7, n=3) | 61.2 (59.7–61.5, n=3) | Salsa |
| broadband | RDP | 34 (31.5–34.4, n=3) | 46.8 (45.3–47.1, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.23 (5.45–6.38, n=3) | 8.14 (8.1–8.25, n=3) | Salsa |
| lan | VNC | 4.91 (4.89–5, n=3) | 12.2 (8.02–12.4, n=3) | Salsa |
| lan | RDP | 4.92 (4.92–5.08, n=3) | 8.55 (8.35–8.58, n=3) | Salsa |
| broadband | SSH | 6.4 (5.78–6.95, n=3) | 8.12 (8.09–11.9, n=3) | Salsa |
| broadband | VNC | 4.87 (4.86–4.99, n=3) | 8.23 (8.03–12.1, n=3) | Salsa |
| broadband | RDP | 4.93 (4.92–5.08, n=3) | 8.59 (8.15–8.74, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.81 (5.8–5.94, n=3) | 9.83 (8.36–9.86, n=3) | Salsa |
| lan | RDP | 6 (5.99–6.22, n=3) | 9.2 (8.5–9.21, n=3) | Salsa |
| broadband | VNC | 5.82 (5.8–5.97, n=3) | 8.9 (8.35–9.76, n=3) | Salsa |
| broadband | RDP | 6 (5.98–6.18, n=3) | 9.18 (9–9.23, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 248 ms, 225 ms, 379 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 180 ms, 179 ms, 166 ms |
| constrained | VNC | Salsa | 3 of 3 | 1296 ms, 1085 ms, 1977 ms |
| constrained | VNC | Guacamole | 3 of 3 | 1053 ms, 1087 ms, 1678 ms |
| constrained | RDP | Guacamole | 3 of 3 | 2534 ms, 10730 ms, 1903 ms |
| constrained | RDP | Salsa | 3 of 3 | 2386 ms, 1524 ms, 1784 ms |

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
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (WebTransport not offered or failed), v, av01.0.05M.08 (1) |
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
| VNC | 5 s | Salsa | 1954 ms | yes | no |
| VNC | 5 s | Salsa | 689 ms | yes | no |
| VNC | 5 s | Salsa | 706 ms | yes | no |
| VNC | 20 s | Salsa | 13637 ms | yes | no |
| VNC | 20 s | Salsa | 12656 ms | yes | no |
| VNC | 20 s | Salsa | 12766 ms | yes | no |
| VNC | 5 s | Guacamole | 3080 ms | yes | no |
| VNC | 5 s | Guacamole | 3556 ms | yes | no |
| VNC | 5 s | Guacamole | 3816 ms | yes | no |
| VNC | 20 s | Guacamole | 17271 ms | no | no |
| VNC | 20 s | Guacamole | 17384 ms | no | no |
| VNC | 20 s | Guacamole | 17556 ms | no | no |
| SSH | 20 s | Guacamole | 17593 ms | no | no |
| SSH | 20 s | Salsa | 13650 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.04 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 9998 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 10004 kbit/s | 2.83 % | yes |
| `mobile` | 163 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 50.5 ms at the median (34–66, n=40).

## The machine while it ran

15.2 % of its CPU busy on average (34.6 % at p90, the run's own browser and both products included); the 1-minute load 0.93 on average, 2.48 at most, sampled every 5 s (n=937). The run took 78.2 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
