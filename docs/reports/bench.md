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
Run `2026-12-28T01:52:57Z`: Salsa `salsa 0.2.0` at `a35a07cc56bc`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **207** / 315 | **217** / 244 | **407** / 2753 | Salsa 18, level 0, Guacamole 0 |
| First picture, empty cache, ms | mobile | **3358** / 9569 | **3155** / 8502 | **2930** / 12600 | Salsa 5, level 0, Guacamole 1 |
| Key to picture, ms | broadband | **9.02** / 33.3 | **43.4** / 57.1 | **42.9** / 59.5 | Salsa 18, level 0, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.806** / 3.64 | **0.876** / 1.88 | **0.919** / 1.91 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.1** / 32.6 | **34.4** / 42.5 | **27.3** / 35.6 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **53.7** / 121 | **254** / 1597 | **93.6** / 937 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **178** / 657 | 484 / **454** | Salsa 2, level 0, Guacamole 2 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3592** / 9514 | **853** / 7803 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **52** / 71 | **46** / 76 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 31.3 | **60.7** / 32 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | **1415** / 7901 | 1169 / 1149 | Salsa 1, level 1, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **669** / 3229 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13330** / 17766 | **13236** / 17535 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **94.9** / 277 | **162** / 262 | **132** / 277 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **49.8** / 78.3 | **17.8** / 65.8 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | 70.8 / 71.5 | **42.4** / 58.3 | Salsa 2, level 2, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **299** / 1398 | **276** / 1398 | **276** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **22.3** / 3295 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 204, level 15, Guacamole leads 4, of 223 rows.**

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

- First picture, empty cache, VNC, `lan`: Guacamole 383 against Salsa 436 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 456 against Salsa 506 kbit/s
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 454 against Salsa 484 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 55.4 against Salsa 65.1 kbit/s

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 180 (168–192, n=5) | 30299 (30295–30334, n=5) | Salsa |
| lan | VNC | 147 (142–153, n=5) | 169 (150–184, n=5) | Salsa |
| lan | RDP | 350 (332–377, n=5) | 2627 (2607–2838, n=5) | Salsa |
| broadband | SSH | 207 (192–211, n=5) | 315 (279–324, n=5) | Salsa |
| broadband | VNC | 217 (209–230, n=5) | 244 (242–247, n=5) | Salsa |
| broadband | RDP | 407 (389–608, n=5) | 2753 (2702–2862, n=5) | Salsa |
| transcontinental | SSH | 506 (489–510, n=5) | 712 (707–714, n=5) | Salsa |
| transcontinental | VNC | 524 (504–528, n=5) | 801 (792–805, n=5) | Salsa |
| transcontinental | RDP | 725 (707–1079, n=5) | 3319 (3256–3525, n=5) | Salsa |
| lossy-wifi | SSH | 268 (255–569, n=5) | 406 (365–415, n=5) | Salsa |
| lossy-wifi | VNC | 283 (265–361, n=5) | 418 (373–991, n=5) | Salsa |
| lossy-wifi | RDP | 537 (497–731, n=5) | 2861 (2827–3999, n=5) | Salsa |
| mobile | SSH | 649 (634–720, n=5) | 906 (850–913, n=5) | Salsa |
| mobile | VNC | 682 (666–690, n=5) | 1123 (1081–1242, n=5) | Salsa |
| mobile | RDP | 866 (841–1030, n=5) | 3586 (3543–4647, n=5) | Salsa |
| constrained | SSH | 911 (886–923, n=5) | 1234 (1231–1241, n=5) | Salsa |
| constrained | VNC | 1439 (1423–1480, n=5) | 1845 (1835–1857, n=5) | Salsa |
| constrained | RDP | 1621 (1613–1680, n=5) | 4183 (4097–4392, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 437 (408–437, n=3) | 491 (444–494, n=3) | Salsa |
| lan | VNC | 436 (408–443, n=3) | 383 (359–393, n=3) | Guacamole |
| lan | RDP | 632 (611–642, n=3) | 2887 (2858–3034, n=3) | Salsa |
| mobile | SSH | 3358 (3128–3589, n=2) | 9569 (7362–11777, n=2) | Salsa |
| mobile | VNC | 3155 (3059–3250, n=2) | 8502 (5792–11211, n=2) | Salsa |
| mobile | RDP | 2930 (2892–2969, n=2) | 12600 (11686–13515, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 361 (360–365, n=3) | 2181 (2181–2184, n=3) | Salsa |
| lan | VNC | 449 (366–450, n=3) | 2182 (2181–2203, n=3) | Salsa |
| lan | RDP | 470 (469–476, n=3) | 2189 (2189–2190, n=3) | Salsa |
| mobile | SSH | 383 (376–391, n=2) | 2140 (2051–2228, n=2) | Salsa |
| mobile | VNC | 414 (410–418, n=2) | 2255 (2246–2263, n=2) | Salsa |
| mobile | RDP | 428 (408–449, n=2) | 2313 (2301–2325, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 33 (32–34, n=2) | Salsa |
| mobile | VNC | 23 (23–23, n=2) | 32 (32–32, n=2) | Salsa |
| mobile | RDP | 23 (23–23, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 299 (299–299, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 276 (276–301, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 276 (276–322, n=3) | 1398 (1398–1398, n=3) | Salsa |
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
| lan | SSH | 16.1 (10.3–19.8, n=20) | 17.7 (8.38–32.8, n=20) | Salsa |
| lan | VNC | 22.9 (17.3–29.9, n=20) | 37.5 (33.7–48.1, n=20) | Salsa |
| lan | RDP | 24.3 (19.6–29.5, n=20) | 35.6 (30.1–46.6, n=20) | Salsa |
| broadband | SSH | 9.02 (4.59–18.6, n=20) | 33.3 (25.8–43.8, n=20) | Salsa |
| broadband | VNC | 43.4 (37.6–48.5, n=20) | 57.1 (52.7–63.4, n=20) | Salsa |
| broadband | RDP | 42.9 (37–49.5, n=20) | 59.5 (50.7–63, n=20) | Salsa |
| transcontinental | SSH | 13.7 (3.55–18, n=20) | 133 (128–143, n=20) | Salsa |
| transcontinental | VNC | 144 (139–150, n=10) | 155 (152–160, n=10) | Salsa |
| transcontinental | RDP | 141 (137–148, n=10) | 159 (154–169, n=10) | Salsa |
| lossy-wifi | SSH | 12.8 (4.71–17.7, n=20) | 56.2 (46.9–73.5, n=20) | Salsa |
| lossy-wifi | VNC | 67.5 (61.9–72.8, n=10) | 76 (68.4–82.5, n=10) | Salsa |
| lossy-wifi | RDP | 64.8 (60.7–71.3, n=10) | 84 (66.3–95.2, n=10) | Salsa |
| mobile | SSH | 11.5 (4.26–18.6, n=20) | 158 (136–196, n=20) | Salsa |
| mobile | VNC | 174 (153–193, n=10) | 194 (179–211, n=10) | Salsa |
| mobile | RDP | 170 (138–208, n=10) | 187 (159–214, n=10) | Salsa |
| constrained | SSH | 12.9 (4.52–18.9, n=20) | 269 (260–276, n=20) | Salsa |
| constrained | VNC | 270 (268–279, n=10) | 281 (280–287, n=10) | Salsa |
| constrained | RDP | 273 (270–280, n=10) | 289 (285–294, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.669–0.813, n=6) | 3.58 (3.54–3.64, n=6) | Salsa |
| lan | VNC | 0.837 (0.676–0.936, n=6) | 1.85 (1.78–1.92, n=6) | Salsa |
| lan | RDP | 1.02 (0.692–1.09, n=6) | 1.8 (1.78–1.87, n=6) | Salsa |
| broadband | SSH | 0.806 (0.721–0.885, n=6) | 3.64 (3.5–3.68, n=6) | Salsa |
| broadband | VNC | 0.876 (0.676–1.08, n=6) | 1.88 (1.8–2.07, n=6) | Salsa |
| broadband | RDP | 0.919 (0.692–1.14, n=6) | 1.91 (1.78–2.17, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.28–1.37, n=6) | 4.24 (4.22–4.3, n=6) | Salsa |
| lan | VNC | 1.33 (1.28–1.42, n=6) | 2.93 (2.85–2.96, n=6) | Salsa |
| lan | RDP | 1.51 (1.28–1.58, n=6) | 2.92 (2.88–2.97, n=6) | Salsa |
| broadband | SSH | 1.35 (1.28–1.42, n=6) | 4.26 (4.17–4.3, n=6) | Salsa |
| broadband | VNC | 1.38 (1.28–1.58, n=6) | 2.96 (2.86–3.04, n=6) | Salsa |
| broadband | RDP | 1.46 (1.28–1.63, n=6) | 3 (2.85–3.1, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (14.9–15.6, n=3) | 32.8 (31.9–32.9, n=3) | Salsa |
| lan | VNC | 34.8 (34.8–35.4, n=3) | 42.5 (42.1–42.6, n=3) | Salsa |
| lan | RDP | 27.9 (27.7–28.2, n=3) | 35.7 (35–35.8, n=3) | Salsa |
| broadband | SSH | 15.1 (14.7–15.3, n=3) | 32.6 (32.1–33.3, n=3) | Salsa |
| broadband | VNC | 34.4 (34.4–34.5, n=3) | 42.5 (41.8–42.5, n=3) | Salsa |
| broadband | RDP | 27.3 (27.1–27.3, n=3) | 35.6 (35.4–35.7, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.1 (15.8–16.2, n=3) | 26.9 (26.8–26.9, n=3) | Salsa |
| lan | VNC | 21.5 (21.5–21.5, n=3) | 26.7 (26.4–26.7, n=3) | Salsa |
| lan | RDP | 22.5 (22.3–22.6, n=3) | 26.6 (26.3–26.7, n=3) | Salsa |
| broadband | SSH | 15.7 (15.5–15.7, n=3) | 26.9 (26.4–27, n=3) | Salsa |
| broadband | VNC | 21.3 (21.2–21.4, n=3) | 26.4 (26.2–26.6, n=3) | Salsa |
| broadband | RDP | 21.6 (21.6–22.4, n=3) | 26.5 (26.3–26.6, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.5 (53.3–53.5, n=3) | 120 (116–121, n=3) | Salsa |
| lan | VNC | 282 (237–296, n=3) | 1574 (1573–1582, n=3) | Salsa |
| lan | RDP | 105 (105–106, n=3) | 924 (916–927, n=3) | Salsa |
| broadband | SSH | 53.7 (53.6–53.7, n=2) | 121 (121–121, n=3) | Salsa |
| broadband | VNC | 254 (253–268, n=3) | 1597 (1583–1598, n=3) | Salsa |
| broadband | RDP | 93.6 (92.6–94, n=3) | 937 (933–939, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.4–15.6, n=3) | 40.2 (40.1–40.4, n=3) | Salsa |
| lan | VNC | 12.3 (12.3–12.7, n=3) | 56.2 (56.1–57.6, n=3) | Salsa |
| lan | RDP | 22.3 (21.5–22.5, n=3) | 35.5 (35.4–35.7, n=3) | Salsa |
| broadband | SSH | 15.1 (15–15.2, n=2) | 41.1 (41–41.1, n=3) | Salsa |
| broadband | VNC | 12.6 (12.4–12.9, n=3) | 56.9 (56.1–57.2, n=3) | Salsa |
| broadband | RDP | 20.9 (20.7–21.1, n=3) | 36.2 (35.1–46, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 173 (173–175, n=3) | 659 (658–662, n=3) | Salsa |
| lan | RDP | 506 (488–530, n=3) | 456 (450–460, n=3) | Guacamole |
| broadband | VNC | 178 (173–179, n=3) | 657 (655–659, n=3) | Salsa |
| broadband | RDP | 484 (460–513, n=3) | 454 (446–463, n=3) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 45.9 (45.6–45.9, n=3) | 67.1 (66.9–67.3, n=3) | Salsa |
| lan | RDP | 65.1 (63.8–66.1, n=3) | 55.4 (54.3–55.5, n=3) | Guacamole |
| broadband | VNC | 45.6 (45.4–45.7, n=3) | 67 (66.9–67.5, n=3) | Salsa |
| broadband | RDP | 44.5 (44–44.9, n=3) | 54.2 (54.1–54.5, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3541 (3538–3604, n=3) | 9507 (9485–9523, n=3) | Salsa |
| lan | RDP | 865 (859–869, n=3) | 7787 (7779–7806, n=3) | Salsa |
| broadband | VNC | 3592 (3551–3594, n=3) | 9514 (9491–9536, n=3) | Salsa |
| broadband | RDP | 853 (846–857, n=3) | 7803 (7790–7811, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 39.7 (39.4–39.7, n=3) | 127 (123–129, n=3) | Salsa |
| lan | RDP | 34.5 (34.4–34.8, n=3) | 103 (102–103, n=3) | Salsa |
| broadband | VNC | 39.7 (39.5–39.7, n=3) | 110 (107–111, n=3) | Salsa |
| broadband | RDP | 21 (20.9–21, n=3) | 92.1 (90–93.1, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29.5–30, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (24.5–25.5, n=9) | level |
| transcontinental | VNC | 30 (29.5–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (25–25, n=3) | level |
| lossy-wifi | VNC | 28 (23.5–29, n=3) | 13 (9.5–13, n=3) | Salsa |
| lossy-wifi | RDP | 24 (21–24.5, n=3) | 11.5 (8.5–11.5, n=3) | Salsa |
| mobile | VNC | 26 (14–30, n=3) | 6.5 (6–6.5, n=3) | Salsa |
| mobile | RDP | 24.5 (19–25, n=3) | 6 (6–7.5, n=3) | Salsa |
| constrained | VNC | 30 (30–30, n=3) | 4 (3–4.5, n=3) | Salsa |
| constrained | RDP | 25 (24.5–25, n=3) | 3.5 (3–6.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–50, n=9) | 50 (50–66.7, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 33.3 (33.3–50, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 50 (50–50, n=3) | 50 (50–50, n=3) | level |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 117 (100–150, n=3) | 210 (133–217, n=3) | Salsa |
| lossy-wifi | RDP | 117 (83.3–183, n=3) | 200 (150–221, n=3) | Salsa |
| mobile | VNC | 233 (66.7–500, n=3) | 300 (283–317, n=3) | Salsa |
| mobile | RDP | 83.3 (83.3–300, n=3) | 233 (200–433, n=3) | Salsa |
| constrained | VNC | 66.7 (66.7–83.3, n=3) | 333 (333–917, n=3) | Salsa |
| constrained | RDP | 83.3 (83.3–100, n=3) | 433 (333–633, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 42 (30–59, n=9) | 54 (48–64, n=9) | Salsa |
| lan | RDP | 42 (37–44, n=9) | 69 (63–77, n=9) | Salsa |
| broadband | VNC | 52 (48–54, n=9) | 71 (66–75, n=9) | Salsa |
| broadband | RDP | 46 (39–50, n=9) | 76 (75–85, n=9) | Salsa |
| transcontinental | VNC | 117 (116–117, n=3) | 127 (123–127, n=3) | Salsa |
| transcontinental | RDP | 124 (124–124, n=3) | 146 (131–146, n=3) | Salsa |
| lossy-wifi | VNC | 71 (71–71, n=3) | 151 (134–202, n=3) | Salsa |
| lossy-wifi | RDP | 99 (83–99, n=3) | 185 (168–301, n=3) | Salsa |
| mobile | VNC | 130 (130–213, n=3) | 473 (256–556, n=3) | Salsa |
| mobile | RDP | 148 (148–148, n=3) | 305 (289–506, n=3) | Salsa |
| constrained | VNC | 184 (167–200, n=3) | 5803 (3836–7219, n=3) | Salsa |
| constrained | RDP | 211 (211–211, n=3) | 4895 (3795–5979, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 31.3 (31.2–53.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 32 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.975–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.983 (0.982–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 0.985 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.2 (48.2–48.2, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.2 (45.9–46.2, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 85.6 (85.3–99.9, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 83 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 274 (269–287, n=3) | – | – |
| lan | RDP | 213 (197–216, n=3) | – | – |
| constrained | VNC | 1415 (1284–1567, n=3) | 7901 | Salsa |
| constrained | RDP | 1169 (949–1648, n=3) | 1149 | level |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 669 (617–699, n=3) | 3229 (3204–3273, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13236 (13214–14371, n=3) | 17535 (17272–17716, n=3) | Salsa |
| broadband | SSH | 13330 | 17766 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 22.3 (20.6–24.6, n=3) | 3295 (3292–3318, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 50.8 | 209 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 94.9 | 277 | Salsa |
| lan | VNC | 162 | 262 | Salsa |
| lan | RDP | 132 | 277 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.152 (0.148–0.167, n=6) | 0.354 (0.34–0.468, n=6) | Salsa |
| lan | VNC | 0.178 (0.158–0.202, n=6) | 0.268 (0.251–0.31, n=6) | Salsa |
| lan | RDP | 0.153 (0.129–0.161, n=6) | 0.282 (0.221–0.397, n=6) | Salsa |
| broadband | SSH | 0.148 (0.14–0.156, n=6) | 0.282 (0.274–0.312, n=6) | Salsa |
| broadband | VNC | 0.177 (0.153–0.216, n=6) | 0.247 (0.233–0.257, n=6) | Salsa |
| broadband | RDP | 0.163 (0.145–0.179, n=6) | 0.268 (0.233–0.269, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.2 (1.18–1.23, n=3) | 2.65 (2.53–3.57, n=3) | Salsa |
| lan | VNC | 1.99 (1.94–2.08, n=3) | 3.52 (3.06–4.41, n=3) | Salsa |
| lan | RDP | 1.83 (1.71–1.87, n=3) | 3.16 (2.96–3.16, n=3) | Salsa |
| broadband | SSH | 1.1 (1.09–1.14, n=3) | 1.81 (1.8–1.82, n=3) | Salsa |
| broadband | VNC | 1.84 (1.79–1.96, n=3) | 2.92 (2.88–3.13, n=3) | Salsa |
| broadband | RDP | 2.07 (2.04–2.19, n=3) | 3.07 (3.07–3.21, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 3.08 (2.94–3.09, n=3) | 28.3 (28.3–29.9, n=3) | Salsa |
| lan | VNC | 14.7 (14.7–15.6, n=3) | 27.6 (27.2–28.9, n=3) | Salsa |
| lan | RDP | 6.73 (6.73–6.92, n=3) | 15.6 (15–16, n=3) | Salsa |
| broadband | SSH | 3.23 (3.14–3.33, n=2) | 27.1 (26.9–27.1, n=3) | Salsa |
| broadband | VNC | 15.3 (14.7–15.3, n=3) | 25.7 (25.5–25.8, n=3) | Salsa |
| broadband | RDP | 7.02 (6.78–7.16, n=3) | 15.7 (15.4–16.6, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 28.3 (28.2–30.7, n=3) | 53.9 (53–55.4, n=3) | Salsa |
| lan | RDP | 20.1 (20.1–21.1, n=3) | 53.2 (50.6–54.6, n=3) | Salsa |
| broadband | VNC | 29.1 (27.7–29.4, n=3) | 55.2 (51.1–55.5, n=3) | Salsa |
| broadband | RDP | 21.8 (20.3–22.1, n=3) | 54 (51.8–55.2, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 47.6 (44.3–49.7, n=3) | 79.1 (74.1–81.1, n=3) | Salsa |
| lan | RDP | 17.3 (17–17.6, n=3) | 64 (63.3–67, n=3) | Salsa |
| broadband | VNC | 49.8 (49.5–51.5, n=3) | 78.3 (76.4–80.3, n=3) | Salsa |
| broadband | RDP | 17.8 (16.6–18.1, n=3) | 65.8 (65.4–69.3, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.44 (5.39–6.67, n=3) | 8.01 (7.48–8.45, n=3) | Salsa |
| lan | VNC | 6.9 (5.37–7.03, n=3) | 10.4 (10.1–10.5, n=3) | Salsa |
| lan | RDP | 7.28 (5.54–7.3, n=3) | 11.3 (9.35–11.7, n=3) | Salsa |
| broadband | SSH | 6.93 (5.76–7.16, n=3) | 8.32 (8.25–8.58, n=3) | Salsa |
| broadband | VNC | 6.35 (5.09–6.7, n=3) | 9.55 (9.53–9.67, n=3) | Salsa |
| broadband | RDP | 7.83 (6.4–8.45, n=3) | 11.4 (9.96–11.4, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 71 (67.4–72.7, n=3) | 71.7 (68–75.1, n=3) | level |
| lan | RDP | 41.2 (40.5–41.8, n=3) | 55.3 (52.4–57, n=3) | Salsa |
| broadband | VNC | 70.8 (69.7–72.4, n=3) | 71.5 (71.4–72.8, n=3) | level |
| broadband | RDP | 42.4 (39.1–42.9, n=3) | 58.3 (56.3–61, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.26 (5.46–7.01, n=3) | 8.14 (8.09–8.22, n=3) | Salsa |
| lan | VNC | 4.89 (4.88–5, n=3) | 12 (8.1–12.3, n=3) | Salsa |
| lan | RDP | 4.96 (4.93–5.08, n=3) | 8.53 (8.15–8.61, n=3) | Salsa |
| broadband | SSH | 6.42 (5.66–6.55, n=3) | 8.1 (8.09–8.25, n=3) | Salsa |
| broadband | VNC | 4.89 (4.89–4.98, n=3) | 8.12 (8.1–12.3, n=3) | Salsa |
| broadband | RDP | 4.94 (4.93–5.09, n=3) | 8.58 (8.15–8.6, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.85 (5.83–5.96, n=3) | 8.53 (8.32–9.79, n=3) | Salsa |
| lan | RDP | 6.06 (6.02–6.22, n=3) | 9.99 (9.63–10.4, n=3) | Salsa |
| broadband | VNC | 5.84 (5.84–5.97, n=3) | 8.93 (8.44–10, n=3) | Salsa |
| broadband | RDP | 6.06 (6.01–6.22, n=3) | 9.47 (9.24–9.78, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 287 ms, 269 ms, 274 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 213 ms, 197 ms, 216 ms |
| constrained | VNC | Salsa | 3 of 3 | 1415 ms, 1284 ms, 1567 ms |
| constrained | VNC | Guacamole | 1 of 3 | never (31.3 dB after 15 s), never (31.2 dB after 15 s), 7901 ms |
| constrained | RDP | Guacamole | 1 of 3 | 1149 ms, never (32 dB after 15 s), never (32 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 1169 ms, 1648 ms, 949 ms |

## Sessions that failed

| Profile | Protocol | Product | During | The product's word for it |
|---|---|---|---|---|
| broadband | SSH | Salsa | scroll | closed |

## How Salsa's sessions travelled

| Profile | Protocol | Transport (why), egress, video codec (sessions) |
|---|---|---|
| lan | SSH | webtransport (won the race), –, – (8) |
| lan | VNC | webtransport (won the race), v, av01.0.05M.08 (8) |
| lan | RDP | webtransport (won the race), passthrough, – (8) |
| broadband | SSH | webtransport (won the race), –, – (7) |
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
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 699 ms | yes | no |
| VNC | 5 s | Salsa | 617 ms | yes | no |
| VNC | 5 s | Salsa | 669 ms | yes | no |
| VNC | 20 s | Salsa | 14371 ms | yes | no |
| VNC | 20 s | Salsa | 13236 ms | yes | no |
| VNC | 20 s | Salsa | 13214 ms | yes | no |
| VNC | 5 s | Guacamole | 3229 ms | yes | no |
| VNC | 5 s | Guacamole | 3273 ms | yes | no |
| VNC | 5 s | Guacamole | 3204 ms | yes | no |
| VNC | 20 s | Guacamole | 17272 ms | no | no |
| VNC | 20 s | Guacamole | 17535 ms | no | no |
| VNC | 20 s | Guacamole | 17716 ms | no | no |
| SSH | 20 s | Guacamole | 17766 ms | no | no |
| SSH | 20 s | Salsa | 13330 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.08 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 9998 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 163 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 23.5 ms at the median (6–78, n=40).

## The machine while it ran

18.8 % of its CPU busy on average (39.9 % at p90, the run's own browser and both products included); the 1-minute load 1.19 on average, 3.46 at most, sampled every 5 s (n=978). The run took 81.6 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
