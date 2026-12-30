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
Run `2026-12-30T03:07:03Z`: Salsa `salsa 0.2.0` at `3a524083362a`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **222** / 332 | 253 / 262 | **429** / 2727 | Salsa 17, level 1, Guacamole 0 |
| First picture, empty cache, ms | mobile | **3843** / 8495 | **2893** / 8630 | **3222** / 11561 | Salsa 5, level 0, Guacamole 1 |
| Key to picture, ms | broadband | **12.3** / 37.3 | **42.8** / 58.7 | **43.6** / 58 | Salsa 18, level 0, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.763** / 3.59 | **0.762** / 2.05 | **1.06** / 1.85 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.1** / 33.2 | **34.9** / 42.2 | **27.4** / 35.7 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **53.7** / 120 | **263** / 1567 | **93.2** / 930 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **176** / 656 | 527 / **453** | Salsa 2, level 0, Guacamole 2 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3546** / 9520 | **883** / 7808 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **62** / 76 | **57** / 87 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 31.3 | **60.7** / 26.5 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | **1194** / 7942 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **598** / 3303 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13074** / 17956 | **13298** / 17475 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **94** / 323 | **166** / 312 | **132** / 326 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **56.8** / 88.9 | **20.9** / 78.3 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **77.3** / 79.2 | **44.4** / 65.5 | Salsa 3, level 1, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **299** / 1398 | **277** / 1398 | **276** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **24.6** / 4103 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 205, level 13, Guacamole leads 4, of 222 rows.**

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

- First picture, empty cache, VNC, `lan`: Guacamole 486 against Salsa 537 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 452 against Salsa 490 kbit/s
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 453 against Salsa 527 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.5 against Salsa 69.2 kbit/s

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 193 (175–218, n=5) | 30332 (291–30360, n=5) | Salsa |
| lan | VNC | 171 (166–182, n=5) | 195 (187–221, n=5) | Salsa |
| lan | RDP | 412 (381–417, n=5) | 2635 (2623–2641, n=5) | Salsa |
| broadband | SSH | 222 (209–246, n=5) | 332 (295–340, n=5) | Salsa |
| broadband | VNC | 253 (241–264, n=5) | 262 (255–271, n=5) | level |
| broadband | RDP | 429 (413–436, n=5) | 2727 (2722–2731, n=5) | Salsa |
| transcontinental | SSH | 513 (504–519, n=5) | 716 (712–727, n=5) | Salsa |
| transcontinental | VNC | 527 (520–558, n=5) | 801 (795–814, n=5) | Salsa |
| transcontinental | RDP | 729 (715–743, n=5) | 3324 (3321–3330, n=5) | Salsa |
| lossy-wifi | SSH | 289 (275–381, n=5) | 427 (367–538, n=5) | Salsa |
| lossy-wifi | VNC | 308 (298–383, n=5) | 435 (377–1546, n=5) | Salsa |
| lossy-wifi | RDP | 557 (512–1097, n=5) | 2966 (2865–3346, n=5) | Salsa |
| mobile | SSH | 648 (640–856, n=5) | 884 (867–896, n=5) | Salsa |
| mobile | VNC | 690 (661–1022, n=5) | 1125 (1093–1227, n=5) | Salsa |
| mobile | RDP | 876 (863–900, n=5) | 3559 (3556–4149, n=5) | Salsa |
| constrained | SSH | 899 (895–904, n=5) | 1236 (1234–1243, n=5) | Salsa |
| constrained | VNC | 1462 (1436–1494, n=5) | 1852 (1842–1967, n=5) | Salsa |
| constrained | RDP | 1653 (1641–1668, n=5) | 4117 (4113–4290, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 533 (500–534, n=3) | 560 (560–584, n=3) | Salsa |
| lan | VNC | 537 (504–556, n=3) | 486 (464–499, n=3) | Guacamole |
| lan | RDP | 725 (678–739, n=3) | 2937 (2903–2939, n=3) | Salsa |
| mobile | SSH | 3843 (3598–4088, n=2) | 8495 (5734–11255, n=2) | Salsa |
| mobile | VNC | 2893 (2645–3141, n=2) | 8630 (4896–12365, n=2) | Salsa |
| mobile | RDP | 3222 (3076–3369, n=2) | 11561 (10363–12759, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 361 (360–364, n=3) | 2181 (2180–2192, n=3) | Salsa |
| lan | VNC | 437 (435–453, n=3) | 2183 (2181–2198, n=3) | Salsa |
| lan | RDP | 472 (471–473, n=3) | 2245 (2191–2259, n=3) | Salsa |
| mobile | SSH | 382 (377–388, n=2) | 1966 (1803–2130, n=2) | Salsa |
| mobile | VNC | 408 (391–426, n=2) | 2162 (2034–2291, n=2) | Salsa |
| mobile | RDP | 445 (427–463, n=2) | 2319 (2314–2323, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 31.5 (31–32, n=2) | Salsa |
| mobile | VNC | 22 (22–22, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | RDP | 23 (23–23, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 299 (299–320, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 277 (276–296, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 276 (276–296, n=3) | 1398 (1398–1398, n=3) | Salsa |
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
| lan | SSH | 14.9 (7.35–21.2, n=20) | 17.1 (9.23–34.3, n=20) | Salsa |
| lan | VNC | 26.3 (17.7–30.6, n=20) | 36.8 (32.3–43, n=20) | Salsa |
| lan | RDP | 22.6 (17.9–27.8, n=20) | 39.9 (28.8–49, n=20) | Salsa |
| broadband | SSH | 12.3 (5.67–18.4, n=20) | 37.3 (29–47.9, n=20) | Salsa |
| broadband | VNC | 42.8 (38–47, n=20) | 58.7 (51.8–62.5, n=20) | Salsa |
| broadband | RDP | 43.6 (38.3–49.4, n=20) | 58 (49.1–62.9, n=20) | Salsa |
| transcontinental | SSH | 9.92 (5.2–18, n=20) | 138 (129–142, n=20) | Salsa |
| transcontinental | VNC | 140 (139–149, n=10) | 156 (151–161, n=10) | Salsa |
| transcontinental | RDP | 143 (136–151, n=10) | 159 (151–168, n=10) | Salsa |
| lossy-wifi | SSH | 10.7 (4.06–16, n=20) | 59.3 (45.6–76.5, n=20) | Salsa |
| lossy-wifi | VNC | 68.2 (59.5–73.5, n=10) | 84.4 (69.7–109, n=10) | Salsa |
| lossy-wifi | RDP | 70.1 (63.9–74.2, n=10) | 73.9 (70.1–78.6, n=10) | Salsa |
| mobile | SSH | 13.3 (5.44–17.5, n=20) | 169 (151–190, n=20) | Salsa |
| mobile | VNC | 164 (160–179, n=10) | 186 (162–302, n=10) | Salsa |
| mobile | RDP | 168 (149–203, n=10) | 193 (177–204, n=10) | Salsa |
| constrained | SSH | 12.5 (6.32–18.6, n=20) | 269 (257–271, n=20) | Salsa |
| constrained | VNC | 276 (270–279, n=10) | 287 (282–298, n=10) | Salsa |
| constrained | RDP | 277 (271–281, n=10) | 290 (284–295, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.669–0.813, n=6) | 3.58 (3.49–3.68, n=6) | Salsa |
| lan | VNC | 0.762 (0.676–0.866, n=6) | 1.9 (1.73–1.93, n=6) | Salsa |
| lan | RDP | 0.918 (0.639–1.41, n=6) | 1.84 (1.68–1.93, n=6) | Salsa |
| broadband | SSH | 0.763 (0.616–0.805, n=6) | 3.59 (3.49–3.68, n=6) | Salsa |
| broadband | VNC | 0.762 (0.624–1.18, n=6) | 2.05 (1.78–2.16, n=6) | Salsa |
| broadband | RDP | 1.06 (0.692–1.14, n=6) | 1.85 (1.73–1.92, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.28–1.42, n=6) | 4.23 (4.16–4.3, n=6) | Salsa |
| lan | VNC | 1.4 (1.28–1.47, n=6) | 2.93 (2.85–2.94, n=6) | Salsa |
| lan | RDP | 1.46 (1.23–1.71, n=6) | 2.94 (2.8–3.02, n=6) | Salsa |
| broadband | SSH | 1.34 (1.22–1.36, n=6) | 4.23 (4.16–4.3, n=6) | Salsa |
| broadband | VNC | 1.37 (1.23–1.69, n=6) | 3.02 (2.88–3.07, n=6) | Salsa |
| broadband | RDP | 1.5 (1.28–1.63, n=6) | 2.91 (2.8–2.93, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.1–15.6, n=3) | 32.9 (32.6–32.9, n=3) | Salsa |
| lan | VNC | 34.6 (34.4–35, n=3) | 42.4 (42.4–42.5, n=3) | Salsa |
| lan | RDP | 27.6 (27.4–27.8, n=3) | 35.5 (35.4–35.9, n=3) | Salsa |
| broadband | SSH | 15.1 (14.9–15.2, n=3) | 33.2 (32.6–33.2, n=3) | Salsa |
| broadband | VNC | 34.9 (34.5–35, n=3) | 42.2 (42.1–42.4, n=3) | Salsa |
| broadband | RDP | 27.4 (27.3–27.4, n=3) | 35.7 (35.4–35.8, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.3 (16.3–16.3, n=3) | 27.1 (27–27.2, n=3) | Salsa |
| lan | VNC | 21 (20.6–21.1, n=3) | 26.4 (26.4–26.6, n=3) | Salsa |
| lan | RDP | 22.4 (22.2–22.5, n=3) | 26.6 (26.6–26.7, n=3) | Salsa |
| broadband | SSH | 15.8 (15.5–15.9, n=3) | 27 (26.9–27.6, n=3) | Salsa |
| broadband | VNC | 21.4 (21.3–21.6, n=3) | 26.4 (26.3–26.5, n=3) | Salsa |
| broadband | RDP | 22.3 (22.2–22.6, n=3) | 27.1 (26.5–27.5, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.3 (53.2–53.5, n=3) | 115 (115–116, n=3) | Salsa |
| lan | VNC | 270 (265–275, n=3) | 1557 (1550–1566, n=3) | Salsa |
| lan | RDP | 105 (104–106, n=3) | 934 (932–935, n=3) | Salsa |
| broadband | SSH | 53.7 (53.6–54.6, n=3) | 120 (120–120, n=3) | Salsa |
| broadband | VNC | 263 (262–268, n=3) | 1567 (1560–1574, n=3) | Salsa |
| broadband | RDP | 93.2 (92.9–94, n=3) | 930 (927–935, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.6–15.7, n=3) | 40.2 (39.8–40.3, n=3) | Salsa |
| lan | VNC | 12.8 (12.4–12.8, n=3) | 56 (55.6–56.4, n=3) | Salsa |
| lan | RDP | 21.4 (21.4–22.6, n=3) | 35.4 (35.1–36.5, n=3) | Salsa |
| broadband | SSH | 15.4 (15.3–15.7, n=3) | 40.2 (40.1–40.2, n=3) | Salsa |
| broadband | VNC | 12.5 (12.5–12.7, n=3) | 55.8 (55.7–56.2, n=3) | Salsa |
| broadband | RDP | 20.9 (20.8–21.3, n=3) | 35.4 (35–36.2, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 178 (176–184, n=3) | 663 (660–664, n=3) | Salsa |
| lan | RDP | 490 (423–512, n=3) | 452 (451–465, n=3) | Guacamole |
| broadband | VNC | 176 (176–177, n=3) | 656 (654–658, n=3) | Salsa |
| broadband | RDP | 527 (463–531, n=3) | 453 (449–454, n=3) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 46 (45.8–46.1, n=3) | 67.3 (67.3–67.8, n=3) | Salsa |
| lan | RDP | 69.2 (68.3–70.5, n=3) | 54.5 (54.4–54.8, n=3) | Guacamole |
| broadband | VNC | 45.4 (45.2–45.6, n=3) | 67.1 (66.9–67.1, n=3) | Salsa |
| broadband | RDP | 49.5 (48.4–49.9, n=3) | 54.6 (53.9–54.9, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3574 (3556–3576, n=3) | 9516 (9481–9551, n=3) | Salsa |
| lan | RDP | 886 (880–909, n=3) | 7777 (7776–7777, n=3) | Salsa |
| broadband | VNC | 3546 (3535–3553, n=3) | 9520 (9483–9565, n=3) | Salsa |
| broadband | RDP | 883 (878–884, n=3) | 7808 (7784–7809, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.8 (39.7–40.1, n=3) | 129 (128–129, n=3) | Salsa |
| lan | RDP | 35.9 (35.7–36.8, n=3) | 108 (105–112, n=3) | Salsa |
| broadband | VNC | 39.9 (39.9–40.1, n=3) | 107 (104–107, n=3) | Salsa |
| broadband | RDP | 21.2 (21–21.3, n=3) | 90.5 (90–91.1, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (29.5–30, n=9) | 30 (30–30.5, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (29.5–30.5, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (29.5–30.5, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (24.5–25, n=3) | level |
| lossy-wifi | VNC | 27.5 (25–28.5, n=3) | 10 (9–13.5, n=3) | Salsa |
| lossy-wifi | RDP | 23.5 (23.5–25, n=3) | 10 (9.5–14.5, n=3) | Salsa |
| mobile | VNC | 25.5 (23.5–30, n=3) | 6.5 (6–8.5, n=3) | Salsa |
| mobile | RDP | 23.5 (22.5–25, n=3) | 7 (5–7.5, n=3) | Salsa |
| constrained | VNC | 29 (19.5–29.5, n=3) | 3 (3–3.5, n=3) | Salsa |
| constrained | RDP | 14.5 (13.5–21, n=3) | 3 (3–6.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 50 (33.3–66.7, n=9) | 50 (50–50, n=9) | level |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 33.3 (33.3–50, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 33.3 (33.3–50, n=3) | 50 (50–50, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 117 (100–217, n=3) | 217 (150–233, n=3) | Salsa |
| lossy-wifi | RDP | 133 (66.7–133, n=3) | 167 (150–267, n=3) | Salsa |
| mobile | VNC | 217 (66.7–250, n=3) | 283 (200–367, n=3) | Salsa |
| mobile | RDP | 233 (83.3–233, n=3) | 283 (283–332, n=3) | Salsa |
| constrained | VNC | 117 (66.7–717, n=3) | 333 (333–517, n=3) | Salsa |
| constrained | RDP | 100 (83.3–342, n=3) | 429 (383–546, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 52 (45–65, n=9) | 61 (52–66, n=9) | Salsa |
| lan | RDP | 42 (37–44, n=9) | 82 (71–84, n=9) | Salsa |
| broadband | VNC | 62 (59–73, n=9) | 76 (57–88, n=9) | Salsa |
| broadband | RDP | 57 (49–60, n=9) | 87 (76–95, n=9) | Salsa |
| transcontinental | VNC | 124 (124–124, n=3) | 131 (131–131, n=3) | Salsa |
| transcontinental | RDP | 128 (128–128, n=3) | 150 (150–150, n=3) | Salsa |
| lossy-wifi | VNC | 77 (77–78, n=3) | 153 (137–170, n=3) | Salsa |
| lossy-wifi | RDP | 92 (92–93, n=3) | 187 (170–220, n=3) | Salsa |
| mobile | VNC | 135 (134–135, n=3) | 362 (245–379, n=3) | Salsa |
| mobile | RDP | 143 (143–160, n=3) | 305 (273–339, n=3) | Salsa |
| constrained | VNC | 190 (173–590, n=3) | 5791 (4108–7758, n=3) | Salsa |
| constrained | RDP | 209 (192–225, n=3) | 5423 (3774–6073, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 31.3 (31.3–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 26.5 (25.4–26.5, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.983 (0.983–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 0.949 (0.934–0.949, n=3) | Salsa |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.6 (48.4–48.7, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 45.7 (45.7–46.1, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 85.6 (85.6–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 49.5 (37.9–49.5, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 312 (296–342, n=3) | – | – |
| lan | RDP | 228 (217–234, n=3) | – | – |
| constrained | VNC | 1194 (1177–1673, n=3) | 7942 | Salsa |
| constrained | RDP | 1508 (1494–2805, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 598 (597–652, n=3) | 3303 (3209–3476, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13298 (13129–13896, n=3) | 17475 (17319–17543, n=3) | Salsa |
| broadband | SSH | 13074 | 17956 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 24.6 (23.3–25.7, n=3) | 4103 (3858–4128, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 49.3 | 258 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 94 | 323 | Salsa |
| lan | VNC | 166 | 312 | Salsa |
| lan | RDP | 132 | 326 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.165 (0.146–0.261, n=6) | 0.366 (0.301–0.416, n=6) | Salsa |
| lan | VNC | 0.165 (0.156–0.2, n=6) | 0.222 (0.194–0.232, n=6) | Salsa |
| lan | RDP | 0.164 (0.141–0.182, n=6) | 0.199 (0.195–0.199, n=6) | Salsa |
| broadband | SSH | 0.155 (0.146–0.157, n=6) | 0.242 (0.229–0.278, n=6) | Salsa |
| broadband | VNC | 0.166 (0.154–0.171, n=6) | 0.195 (0.178–0.198, n=6) | Salsa |
| broadband | RDP | 0.16 (0.156–0.17, n=6) | 0.191 (0.181–0.225, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.993 (0.956–1.07, n=3) | 2.77 (2.59–3.4, n=3) | Salsa |
| lan | VNC | 1.9 (1.85–1.9, n=3) | 3.57 (3.41–3.65, n=3) | Salsa |
| lan | RDP | 1.81 (1.8–1.82, n=3) | 3.26 (3.22–3.28, n=3) | Salsa |
| broadband | SSH | 0.975 (0.957–0.976, n=3) | 1.83 (1.8–1.87, n=3) | Salsa |
| broadband | VNC | 1.9 (1.89–1.92, n=3) | 3.06 (3.04–3.24, n=3) | Salsa |
| broadband | RDP | 1.81 (1.78–1.81, n=3) | 3.23 (3.12–3.31, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 3.19 (3.07–3.29, n=3) | 33.6 (33.6–35.4, n=3) | Salsa |
| lan | VNC | 14.9 (14.8–15, n=3) | 29.6 (28.8–29.7, n=3) | Salsa |
| lan | RDP | 7.3 (7.23–7.38, n=3) | 17.6 (17.3–17.7, n=3) | Salsa |
| broadband | SSH | 3.15 (3.1–3.24, n=3) | 33.1 (32.9–33.2, n=3) | Salsa |
| broadband | VNC | 14.9 (14.8–14.9, n=3) | 27.7 (27.6–28.2, n=3) | Salsa |
| broadband | RDP | 7.12 (7.1–7.13, n=3) | 17.6 (17.4–17.8, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30.5 (30.3–30.8, n=3) | 60 (58.9–61, n=3) | Salsa |
| lan | RDP | 25 (24.8–25.2, n=3) | 60 (59.8–61.9, n=3) | Salsa |
| broadband | VNC | 30.2 (30.2–31.2, n=3) | 59.6 (59.3–59.9, n=3) | Salsa |
| broadband | RDP | 25.1 (24.8–25.6, n=3) | 62.2 (61–62.3, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 53.4 (52.8–56.4, n=3) | 91.5 (89.4–93.6, n=3) | Salsa |
| lan | RDP | 21.7 (21.6–22, n=3) | 79.8 (79.4–80.6, n=3) | Salsa |
| broadband | VNC | 56.8 (55.9–57.9, n=3) | 88.9 (88.7–89.7, n=3) | Salsa |
| broadband | RDP | 20.9 (20.6–21.1, n=3) | 78.3 (77.4–78.4, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.31 (5.04–6.55, n=3) | 8.48 (8.02–8.65, n=3) | Salsa |
| lan | VNC | 6.34 (5.09–6.47, n=3) | 9.57 (9.48–10, n=3) | Salsa |
| lan | RDP | 7.58 (6.03–7.83, n=3) | 11.5 (9.94–11.5, n=3) | Salsa |
| broadband | SSH | 6.88 (6.27–6.91, n=3) | 8.66 (8.48–8.82, n=3) | Salsa |
| broadband | VNC | 6.45 (5.24–6.58, n=3) | 10.5 (9.77–10.6, n=3) | Salsa |
| broadband | RDP | 7.77 (6.21–7.78, n=3) | 11.4 (10.1–11.7, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 76.2 (73.9–78.4, n=3) | 77.2 (76.1–77.4, n=3) | level |
| lan | RDP | 45.3 (44.9–45.7, n=3) | 64.3 (64–64.8, n=3) | Salsa |
| broadband | VNC | 77.3 (76.9–77.8, n=3) | 79.2 (77.8–81.4, n=3) | Salsa |
| broadband | RDP | 44.4 (44–44.9, n=3) | 65.5 (65.4–65.8, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.36 (5.58–6.39, n=3) | 8.16 (8.16–8.34, n=3) | Salsa |
| lan | VNC | 4.88 (4.86–5, n=3) | 12.2 (8.04–12.2, n=3) | Salsa |
| lan | RDP | 4.94 (4.94–5.09, n=3) | 8.54 (8.29–8.59, n=3) | Salsa |
| broadband | SSH | 6.3 (5.89–6.42, n=3) | 8.1 (8.1–8.28, n=3) | Salsa |
| broadband | VNC | 4.88 (4.87–4.99, n=3) | 8.14 (8.04–8.21, n=3) | Salsa |
| broadband | RDP | 4.95 (4.94–5.1, n=3) | 8.6 (8.19–8.65, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.85 (5.82–5.99, n=3) | 9.09 (8.51–9.18, n=3) | Salsa |
| lan | RDP | 6.07 (6.07–6.27, n=3) | 9.44 (8.54–10.2, n=3) | Salsa |
| broadband | VNC | 5.87 (5.86–5.96, n=3) | 9 (8.8–9.13, n=3) | Salsa |
| broadband | RDP | 6.07 (6.05–6.24, n=3) | 9.26 (8.5–10.2, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 342 ms, 296 ms, 312 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 217 ms, 234 ms, 228 ms |
| constrained | VNC | Salsa | 3 of 3 | 1177 ms, 1673 ms, 1194 ms |
| constrained | VNC | Guacamole | 1 of 3 | never (31.3 dB after 15 s), never (31.3 dB after 15 s), 7942 ms |
| constrained | RDP | Guacamole | 0 of 3 | never (26.5 dB after 15 s), never (26.5 dB after 15 s), never (25.4 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 2805 ms, 1494 ms, 1508 ms |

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
| constrained | RDP | webtransport (won the race), v, av01.0.01M.08+av01.0.05M.08 (1); webtransport (won the race), v, av01.0.05M.08 (4) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 598 ms | yes | no |
| VNC | 5 s | Salsa | 597 ms | yes | no |
| VNC | 5 s | Salsa | 652 ms | yes | no |
| VNC | 20 s | Salsa | 13896 ms | yes | no |
| VNC | 20 s | Salsa | 13129 ms | yes | no |
| VNC | 20 s | Salsa | 13298 ms | yes | no |
| VNC | 5 s | Guacamole | 3209 ms | yes | no |
| VNC | 5 s | Guacamole | 3476 ms | yes | no |
| VNC | 5 s | Guacamole | 3303 ms | yes | no |
| VNC | 20 s | Guacamole | 17319 ms | no | no |
| VNC | 20 s | Guacamole | 17475 ms | no | no |
| VNC | 20 s | Guacamole | 17543 ms | no | no |
| SSH | 20 s | Guacamole | 17956 ms | no | no |
| SSH | 20 s | Salsa | 13074 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.07 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 50002 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 163 ms | 4999 kbit/s | 1006 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 13 ms at the median (0–62, n=40).

## The machine while it ran

20.7 % of its CPU busy on average (43.3 % at p90, the run's own browser and both products included); the 1-minute load 1.26 on average, 3.01 at most, sampled every 5 s (n=1002). The run took 83.6 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
