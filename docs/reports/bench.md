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
Run `2026-12-31T17:56:50Z`: Salsa `salsa 0.2.0` at `eb7157670668`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **197** / 320 | **229** / 256 | **402** / 2722 | Salsa 17, level 1, Guacamole 0 |
| First picture, empty cache, ms | mobile | **2752** / 9301 | **2842** / 9445 | **3247** / 12732 | Salsa 5, level 1, Guacamole 0 |
| Key to picture, ms | broadband | **13.9** / 33.8 | **43.8** / 59.8 | **46.2** / 59.9 | Salsa 17, level 1, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.779** / 3.62 | **0.902** / 1.91 | **0.919** / 1.85 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.2** / 32.6 | **34.4** / 42.3 | **27.3** / 35.4 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.3** / 126 | **269** / 1589 | **93.2** / 932 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **173** / 659 | 468 / 447 | Salsa 2, level 1, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3533** / 9520 | **853** / 7803 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **63** / 69 | **51** / 82 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 25.2 | **60.7** / 25.8 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | – | – | Salsa 0, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **667** / 3394 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13409** / 18020 | **13278** / 17546 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **95.2** / 324 | **162** / 308 | **133** / 322 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **61.3** / 87.2 | **21.1** / 75.9 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **76.6** / 83.8 | **48.2** / 69.7 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **317** / 1398 | **314** / 1398 | **294** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **30.7** / 3546 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 206, level 13, Guacamole leads 2, of 221 rows.**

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

- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 456 against Salsa 488 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.8 against Salsa 65.4 kbit/s

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 179 (174–187, n=5) | 30333 (240–30350, n=5) | Salsa |
| lan | VNC | 177 (161–188, n=5) | 179 (170–188, n=5) | level |
| lan | RDP | 376 (362–420, n=5) | 2633 (2621–2646, n=5) | Salsa |
| broadband | SSH | 197 (192–208, n=5) | 320 (296–324, n=5) | Salsa |
| broadband | VNC | 229 (224–234, n=5) | 256 (253–262, n=5) | Salsa |
| broadband | RDP | 402 (395–408, n=5) | 2722 (2716–2738, n=5) | Salsa |
| transcontinental | SSH | 487 (482–492, n=5) | 721 (710–725, n=5) | Salsa |
| transcontinental | VNC | 514 (506–516, n=5) | 806 (799–811, n=5) | Salsa |
| transcontinental | RDP | 691 (689–708, n=5) | 3314 (3304–3326, n=5) | Salsa |
| lossy-wifi | SSH | 264 (256–271, n=5) | 415 (403–429, n=5) | Salsa |
| lossy-wifi | VNC | 295 (274–387, n=5) | 409 (388–504, n=5) | Salsa |
| lossy-wifi | RDP | 482 (470–517, n=5) | 2929 (2856–3072, n=5) | Salsa |
| mobile | SSH | 634 (615–791, n=5) | 904 (885–935, n=5) | Salsa |
| mobile | VNC | 664 (612–704, n=5) | 1144 (1051–1258, n=5) | Salsa |
| mobile | RDP | 851 (800–1347, n=5) | 3564 (3536–3959, n=5) | Salsa |
| constrained | SSH | 885 (875–893, n=5) | 1239 (1230–1248, n=5) | Salsa |
| constrained | VNC | 1467 (1426–1470, n=5) | 1852 (1846–1868, n=5) | Salsa |
| constrained | RDP | 1618 (1578–1636, n=5) | 4291 (4105–4298, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 511 (507–520, n=3) | 593 (566–598, n=3) | Salsa |
| lan | VNC | 475 (467–495, n=3) | 463 (406–477, n=3) | level |
| lan | RDP | 679 (666–731, n=3) | 2924 (2921–2933, n=3) | Salsa |
| mobile | SSH | 2752 (2713–2792, n=2) | 9301 (6777–11825, n=2) | Salsa |
| mobile | VNC | 2842 (2801–2884, n=2) | 9445 (9320–9570, n=2) | Salsa |
| mobile | RDP | 3247 (3095–3398, n=2) | 12732 (11584–13880, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 382 (381–384, n=3) | 2182 (2181–2183, n=3) | Salsa |
| lan | VNC | 462 (457–462, n=3) | 2191 (2182–2243, n=3) | Salsa |
| lan | RDP | 495 (393–496, n=3) | 2242 (2212–2244, n=3) | Salsa |
| mobile | SSH | 394 (391–397, n=2) | 2112 (1988–2236, n=2) | Salsa |
| mobile | VNC | 404 (403–406, n=2) | 2090 (1878–2302, n=2) | Salsa |
| mobile | RDP | 444 (407–482, n=2) | 2256 (2219–2292, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | VNC | 22.5 (22–23, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | RDP | 22.5 (22–23, n=2) | 34.5 (34–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 317 (317–338, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 314 (294–314, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 294 (294–295, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 317 (317–317, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 294 (294–294, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 294 (294–294, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1221 (1221–1221, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1155 (1155–1155, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1155 (1155–1155, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1221 (1221–1221, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1155 (1155–1155, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1155 (1155–1155, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16 (12.5–22.2, n=20) | 21.3 (17.1–33.1, n=20) | Salsa |
| lan | VNC | 26.4 (20.2–31.2, n=20) | 42.7 (34.7–49.8, n=20) | Salsa |
| lan | RDP | 22.9 (18–28.3, n=20) | 39.8 (33.1–46.9, n=20) | Salsa |
| broadband | SSH | 13.9 (7.05–18.5, n=20) | 33.8 (29.1–48.9, n=20) | Salsa |
| broadband | VNC | 43.8 (37.6–50.4, n=20) | 59.8 (50.7–71.7, n=20) | Salsa |
| broadband | RDP | 46.2 (40.7–51, n=20) | 59.9 (53.6–66.9, n=20) | Salsa |
| transcontinental | SSH | 13.7 (6.06–16.7, n=20) | 138 (129–144, n=20) | Salsa |
| transcontinental | VNC | 146 (140–149, n=10) | 157 (155–164, n=10) | Salsa |
| transcontinental | RDP | 145 (141–152, n=10) | 160 (152–167, n=10) | Salsa |
| lossy-wifi | SSH | 15.6 (5.74–21.8, n=20) | 58.9 (50.9–65.8, n=20) | Salsa |
| lossy-wifi | VNC | 71.1 (63.1–75.5, n=10) | 81.8 (71–115, n=10) | Salsa |
| lossy-wifi | RDP | 71.4 (66.3–204, n=10) | 82.7 (75.3–87.1, n=10) | Salsa |
| mobile | SSH | 11.7 (5.84–18.5, n=20) | 173 (151–197, n=20) | Salsa |
| mobile | VNC | 180 (164–369, n=10) | 180 (165–353, n=10) | level |
| mobile | RDP | 170 (163–192, n=10) | 192 (184–201, n=10) | Salsa |
| constrained | SSH | 14.6 (5.87–17.2, n=20) | 266 (262–279, n=20) | Salsa |
| constrained | VNC | 275 (267–280, n=10) | 289 (286–295, n=10) | Salsa |
| constrained | RDP | 273 (269–282, n=10) | 291 (284–296, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.757 (0.669–0.805, n=6) | 3.59 (3.48–3.68, n=6) | Salsa |
| lan | VNC | 0.98 (0.676–1.08, n=6) | 1.88 (1.81–1.92, n=6) | Salsa |
| lan | RDP | 1.04 (0.64–1.14, n=6) | 1.96 (1.82–2.05, n=6) | Salsa |
| broadband | SSH | 0.779 (0.669–0.938, n=6) | 3.62 (3.54–3.68, n=6) | Salsa |
| broadband | VNC | 0.902 (0.624–1.18, n=6) | 1.91 (1.73–2.02, n=6) | Salsa |
| broadband | RDP | 0.919 (0.64–1.2, n=6) | 1.85 (1.73–1.9, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.32 (1.28–1.36, n=6) | 4.24 (4.16–4.3, n=6) | Salsa |
| lan | VNC | 1.41 (1.28–1.58, n=6) | 2.94 (2.89–2.99, n=6) | Salsa |
| lan | RDP | 1.5 (1.23–1.63, n=6) | 3 (2.89–3.02, n=6) | Salsa |
| broadband | SSH | 1.34 (1.28–1.39, n=6) | 4.26 (4.22–4.3, n=6) | Salsa |
| broadband | VNC | 1.46 (1.23–1.69, n=6) | 2.95 (2.85–2.99, n=6) | Salsa |
| broadband | RDP | 1.46 (1.23–1.69, n=6) | 2.9 (2.8–3.02, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.1 (14.5–15.1, n=3) | 32.6 (32.5–33, n=3) | Salsa |
| lan | VNC | 34.4 (34.4–35, n=3) | 42 (42–42.3, n=3) | Salsa |
| lan | RDP | 27.3 (27.1–27.3, n=3) | 35.5 (35.1–35.8, n=3) | Salsa |
| broadband | SSH | 15.2 (14.8–15.2, n=3) | 32.6 (32.4–32.7, n=3) | Salsa |
| broadband | VNC | 34.4 (34.4–34.4, n=3) | 42.3 (42.1–42.8, n=3) | Salsa |
| broadband | RDP | 27.3 (27.1–27.3, n=3) | 35.4 (35.4–35.5, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.4–15.6, n=3) | 26.9 (26.8–26.9, n=3) | Salsa |
| lan | VNC | 20.6 (20.6–21, n=3) | 26.8 (26.7–26.9, n=3) | Salsa |
| lan | RDP | 21.8 (21.5–21.9, n=3) | 26.6 (26.5–27, n=3) | Salsa |
| broadband | SSH | 15.7 (15.5–15.7, n=3) | 26.7 (26.6–26.9, n=3) | Salsa |
| broadband | VNC | 20.5 (20.2–20.6, n=3) | 26.7 (26.4–26.7, n=3) | Salsa |
| broadband | RDP | 21.6 (21.6–21.8, n=3) | 26.6 (26.5–26.8, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.7 (53.3–53.7, n=3) | 120 (120–121, n=3) | Salsa |
| lan | VNC | 250 (241–315, n=3) | 1589 (1581–1589, n=3) | Salsa |
| lan | RDP | 106 (105–106, n=3) | 928 (922–933, n=3) | Salsa |
| broadband | SSH | 54.3 (53.8–54.4, n=3) | 126 (125–130, n=3) | Salsa |
| broadband | VNC | 269 (268–292, n=3) | 1589 (1583–1597, n=3) | Salsa |
| broadband | RDP | 93.2 (92.5–93.4, n=3) | 932 (931–937, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.1–15.8, n=3) | 40.5 (40.4–40.7, n=3) | Salsa |
| lan | VNC | 12.4 (12.4–12.9, n=3) | 56.9 (56.8–57.1, n=3) | Salsa |
| lan | RDP | 27.1 (26.7–27.2, n=3) | 36.1 (36–36.3, n=3) | Salsa |
| broadband | SSH | 15.3 (14.8–15.6, n=3) | 40.9 (40.8–41.1, n=3) | Salsa |
| broadband | VNC | 12.4 (12.2–12.8, n=3) | 56.6 (56.5–56.9, n=3) | Salsa |
| broadband | RDP | 20.8 (20.8–21.3, n=3) | 36.1 (36–36.2, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 177 (176–179, n=3) | 667 (663–667, n=3) | Salsa |
| lan | RDP | 488 (452–489, n=3) | 456 (453–466, n=3) | Guacamole |
| broadband | VNC | 173 (171–179, n=3) | 659 (657–660, n=3) | Salsa |
| broadband | RDP | 468 (427–471, n=3) | 447 (447–459, n=3) | level |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 46 (45.6–46, n=3) | 67.4 (66.9–67.7, n=3) | Salsa |
| lan | RDP | 65.4 (64.6–66.5, n=3) | 54.8 (54.7–55.1, n=3) | Guacamole |
| broadband | VNC | 45.6 (45.4–45.8, n=3) | 67.3 (67.3–67.7, n=3) | Salsa |
| broadband | RDP | 44.3 (42.9–44.9, n=3) | 54.2 (53.6–54.4, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3608 (3570–3610, n=3) | 9508 (9505–9523, n=3) | Salsa |
| lan | RDP | 884 (863–884, n=3) | 7787 (7782–7810, n=3) | Salsa |
| broadband | VNC | 3533 (3531–3604, n=3) | 9520 (9477–9564, n=3) | Salsa |
| broadband | RDP | 853 (850–854, n=3) | 7803 (7797–7806, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.6 (39.4–40.1, n=3) | 115 (114–119, n=3) | Salsa |
| lan | RDP | 34.5 (34.4–35.1, n=3) | 98.1 (96.5–102, n=3) | Salsa |
| broadband | VNC | 39.8 (39.5–39.9, n=3) | 102 (101–103, n=3) | Salsa |
| broadband | RDP | 21.3 (21.2–21.3, n=3) | 86.5 (83.9–86.8, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (30–30.5, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (25–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (30–30.5, n=3) | level |
| transcontinental | RDP | 25 (24.5–25, n=3) | 25 (24.5–25.5, n=3) | level |
| lossy-wifi | VNC | 28 (24.5–28, n=3) | 12.5 (10–12.5, n=3) | Salsa |
| lossy-wifi | RDP | 24 (22.5–24.5, n=3) | 11.5 (9.5–13.5, n=3) | Salsa |
| mobile | VNC | 30 (28.5–30, n=3) | 7 (5.5–7, n=3) | Salsa |
| mobile | RDP | 24.5 (23.5–25, n=3) | 7 (6–7.5, n=3) | Salsa |
| constrained | VNC | 28.5 (21.5–30, n=3) | 3.5 (3–5, n=3) | Salsa |
| constrained | RDP | 24.5 (24.5–25.5, n=3) | 3.5 (3–8, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–50, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–50, n=9) | level |
| broadband | VNC | 50 (33.3–50, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 33.3 (33.3–50, n=3) | 50 (50–66.7, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 100 (100–250, n=3) | 167 (133–217, n=3) | Salsa |
| lossy-wifi | RDP | 133 (133–133, n=3) | 174 (167–217, n=3) | Salsa |
| mobile | VNC | 66.7 (66.7–217, n=3) | 367 (217–393, n=3) | Salsa |
| mobile | RDP | 77.2 (66.7–250, n=3) | 300 (217–333, n=3) | Salsa |
| constrained | VNC | 83.3 (50–317, n=3) | 383 (333–550, n=3) | Salsa |
| constrained | RDP | 100 (66.7–133, n=3) | 541 (333–550, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 59 (52–62, n=9) | 65 (56–74, n=9) | Salsa |
| lan | RDP | 42 (40–45, n=9) | 68 (68–80, n=9) | Salsa |
| broadband | VNC | 63 (63–64, n=9) | 69 (68–77, n=9) | Salsa |
| broadband | RDP | 51 (43–53, n=9) | 82 (81–83, n=9) | Salsa |
| transcontinental | VNC | 122 (122–122, n=3) | 138 (122–138, n=3) | Salsa |
| transcontinental | RDP | 123 (123–123, n=3) | 150 (149–150, n=3) | Salsa |
| lossy-wifi | VNC | 82 (65–82, n=3) | 136 (136–169, n=3) | Salsa |
| lossy-wifi | RDP | 108 (108–108, n=3) | 197 (181–248, n=3) | Salsa |
| mobile | VNC | 141 (125–141, n=3) | 251 (234–401, n=3) | Salsa |
| mobile | RDP | 143 (142–158, n=3) | 269 (252–386, n=3) | Salsa |
| constrained | VNC | 187 (171–271, n=3) | 6001 (4051–7201, n=3) | Salsa |
| constrained | RDP | 218 (202–219, n=3) | 4097 (3696–5830, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 25.2 (25.2–26.4, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 25.8 (25.8–27, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.93 (0.93–0.947, n=3) | Salsa |
| constrained | RDP | 1 (1–1, n=3) | 0.943 (0.943–0.958, n=3) | Salsa |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.8 (48.7–48.8, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.7 (46.5–46.7, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 41.4 (41–55.7, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 37.9 (37.9–49.5, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 317 (309–864, n=3) | – | – |
| lan | RDP | 224 (219–225, n=3) | – | – |
| constrained | VNC | 987 (980–1437, n=3) | – | – |
| constrained | RDP | 1614 (1195–1707, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 667 (591–705, n=3) | 3394 (3339–3425, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13278 (13255–14268, n=3) | 17546 (17248–17699, n=3) | Salsa |
| broadband | SSH | 13409 | 18020 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 30.7 (28.8–31.8, n=3) | 3546 (3440–3587, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 49 | 248 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 95.2 | 324 | Salsa |
| lan | VNC | 162 | 308 | Salsa |
| lan | RDP | 133 | 322 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.183 (0.173–0.203, n=6) | 0.432 (0.407–0.443, n=6) | Salsa |
| lan | VNC | 0.196 (0.175–0.208, n=6) | 0.281 (0.201–0.322, n=6) | Salsa |
| lan | RDP | 0.188 (0.17–0.191, n=6) | 0.231 (0.202–0.245, n=6) | Salsa |
| broadband | SSH | 0.162 (0.157–0.17, n=6) | 0.28 (0.273–0.299, n=6) | Salsa |
| broadband | VNC | 0.194 (0.174–0.197, n=6) | 0.234 (0.193–0.323, n=6) | Salsa |
| broadband | RDP | 0.183 (0.155–0.23, n=6) | 0.208 (0.191–0.222, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.5 (1.47–1.57, n=3) | 3.36 (3.1–3.83, n=3) | Salsa |
| lan | VNC | 2.2 (2.11–2.25, n=3) | 3.9 (3.37–3.97, n=3) | Salsa |
| lan | RDP | 2.39 (2.37–2.42, n=3) | 3.66 (3.62–3.7, n=3) | Salsa |
| broadband | SSH | 1.33 (1.3–1.34, n=3) | 1.94 (1.93–1.96, n=3) | Salsa |
| broadband | VNC | 2.2 (2.12–2.21, n=3) | 3.43 (3.29–3.83, n=3) | Salsa |
| broadband | RDP | 2.42 (2.38–2.45, n=3) | 3.54 (3.52–3.56, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 3.72 (3.68–3.83, n=3) | 28.8 (27.7–29.9, n=3) | Salsa |
| lan | VNC | 19.2 (18.3–19.6, n=3) | 31.5 (29.8–32.4, n=3) | Salsa |
| lan | RDP | 8.45 (8.28–8.52, n=3) | 18.8 (18.5–18.8, n=3) | Salsa |
| broadband | SSH | 3.6 (3.56–3.71, n=3) | 26.6 (26.5–27.6, n=3) | Salsa |
| broadband | VNC | 19 (18.9–19.1, n=3) | 30 (29.9–30.6, n=3) | Salsa |
| broadband | RDP | 8.2 (8.2–8.27, n=3) | 19 (18.9–19.1, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 35.9 (35.4–36.2, n=3) | 54.4 (54–54.7, n=3) | Salsa |
| lan | RDP | 24.6 (24.6–25.4, n=3) | 53 (52.8–53.4, n=3) | Salsa |
| broadband | VNC | 35.4 (34.9–35.5, n=3) | 53.4 (53.1–53.6, n=3) | Salsa |
| broadband | RDP | 25.1 (23.8–25.6, n=3) | 53.5 (51.5–53.5, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 59 (56.5–59.4, n=3) | 91.2 (88.3–91.2, n=3) | Salsa |
| lan | RDP | 21.8 (21.7–22, n=3) | 75.9 (75.8–76.3, n=3) | Salsa |
| broadband | VNC | 61.3 (60.7–61.7, n=3) | 87.2 (87.1–89.2, n=3) | Salsa |
| broadband | RDP | 21.1 (21–21.2, n=3) | 75.9 (75.4–76.2, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 8.05 (6.63–8.88, n=3) | 10.3 (9.96–10.3, n=3) | Salsa |
| lan | VNC | 7.52 (6.42–7.89, n=3) | 10.7 (10.6–11.1, n=3) | Salsa |
| lan | RDP | 9.17 (7.42–9.34, n=3) | 13.1 (11.1–13.2, n=3) | Salsa |
| broadband | SSH | 8.1 (6.69–8.21, n=3) | 10.5 (10.3–10.9, n=3) | Salsa |
| broadband | VNC | 7.7 (6.28–7.9, n=3) | 10.6 (10.4–11.2, n=3) | Salsa |
| broadband | RDP | 9.22 (7.53–9.23, n=3) | 12.7 (11.1–13, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 73.6 (73.5–74.4, n=3) | 81.2 (80.8–84.6, n=3) | Salsa |
| lan | RDP | 49.3 (49.1–50, n=3) | 67.6 (67.3–69.6, n=3) | Salsa |
| broadband | VNC | 76.6 (76.4–77.1, n=3) | 83.8 (83–85.2, n=3) | Salsa |
| broadband | RDP | 48.2 (48.2–48.3, n=3) | 69.7 (69.3–70.1, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.82 (6.17–7.35, n=3) | 8.16 (8.14–8.37, n=3) | Salsa |
| lan | VNC | 5.21 (5.04–5.46, n=3) | 12.1 (8.57–12.1, n=3) | Salsa |
| lan | RDP | 5.25 (5.24–5.57, n=3) | 8.56 (8.41–8.96, n=3) | Salsa |
| broadband | SSH | 6.93 (6.31–6.95, n=3) | 8.09 (8.09–8.24, n=3) | Salsa |
| broadband | VNC | 5.05 (5.03–5.58, n=3) | 12.3 (8.05–12.3, n=3) | Salsa |
| broadband | RDP | 5.09 (5.09–5.69, n=3) | 8.55 (8.15–8.58, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.92 (5.75–6.13, n=3) | 8.54 (8.49–9.89, n=3) | Salsa |
| lan | RDP | 6.3 (6.27–6.52, n=3) | 10 (9.25–10.2, n=3) | Salsa |
| broadband | VNC | 5.75 (5.74–6.14, n=3) | 8.76 (8.51–9.13, n=3) | Salsa |
| broadband | RDP | 6.12 (6.11–6.64, n=3) | 9.17 (8.73–10.2, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 317 ms, 864 ms, 309 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 219 ms, 225 ms, 224 ms |
| constrained | VNC | Salsa | 3 of 3 | 980 ms, 1437 ms, 987 ms |
| constrained | VNC | Guacamole | 0 of 3 | never (25.2 dB after 15 s), never (25.2 dB after 15 s), never (26.4 dB after 15 s) |
| constrained | RDP | Guacamole | 0 of 3 | never (25.8 dB after 15 s), never (27 dB after 15 s), never (25.8 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 1195 ms, 1707 ms, 1614 ms |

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
| VNC | 5 s | Salsa | 705 ms | yes | no |
| VNC | 5 s | Salsa | 591 ms | yes | no |
| VNC | 5 s | Salsa | 667 ms | yes | no |
| VNC | 20 s | Salsa | 14268 ms | yes | no |
| VNC | 20 s | Salsa | 13278 ms | yes | no |
| VNC | 20 s | Salsa | 13255 ms | yes | no |
| VNC | 5 s | Guacamole | 3339 ms | yes | no |
| VNC | 5 s | Guacamole | 3425 ms | yes | no |
| VNC | 5 s | Guacamole | 3394 ms | yes | no |
| VNC | 20 s | Guacamole | 17248 ms | no | no |
| VNC | 20 s | Guacamole | 17546 ms | no | no |
| VNC | 20 s | Guacamole | 17699 ms | no | no |
| SSH | 20 s | Guacamole | 18020 ms | no | no |
| SSH | 20 s | Salsa | 13409 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.06 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 163 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 13.5 ms at the median (3–56, n=40).

## The machine while it ran

20.5 % of its CPU busy on average (42.5 % at p90, the run's own browser and both products included); the 1-minute load 1.31 on average, 3.44 at most, sampled every 5 s (n=1005). The run took 83.8 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
