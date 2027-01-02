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
Run `2027-01-02T10:59:55Z`: Salsa `salsa 0.2.0` at `94f3f60f8831`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 4 cores, x86_64, Linux 7.0.0-1018-aws.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **169** / 278 | **175** / 220 | **343** / 2681 | Salsa 18, level 0, Guacamole 0 |
| First picture, empty cache, ms | mobile | **2799** / 8968 | **3142** / 8385 | **2833** / 11359 | Salsa 5, level 0, Guacamole 1 |
| Key to picture, ms | broadband | **12.7** / 38.3 | **45.1** / 61.4 | **44.1** / 58.8 | Salsa 17, level 1, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.832** / 3.6 | **0.786** / 1.89 | **1.16** / 1.9 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **15.1** / 32.6 | **36** / 42 | **28.8** / 35.8 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.5** / 127 | **262** / 1703 | **94.9** / 930 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **178** / 663 | 474 / **457** | Salsa 2, level 1, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **3529** / 9521 | **862** / 7787 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 50 / 50 | **46** / 70 | Salsa 10, level 2, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 31.2 | **60.7** / 26.5 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1660 / **1224** | – | Salsa 0, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **799** / 3176 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13279** / 18182 | **13259** / 17550 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **100** / 337 | **167** / 322 | **137** / 335 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **38.2** / 60.5 | **14.5** / 51.2 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **51.4** / 56.9 | **33.9** / 44 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **332** / 1398 | **310** / 1398 | **330** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **19.8** / 2644 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **226** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 204, level 15, Guacamole leads 3, of 222 rows.**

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

- First picture, empty cache, VNC, `lan`: Guacamole 324 against Salsa 362 ms
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 457 against Salsa 474 kbit/s
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 1224 against Salsa 1660 ms

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 143 (136–147, n=5) | 30258 (185–30290, n=5) | Salsa |
| lan | VNC | 133 (120–143, n=5) | 144 (120–149, n=5) | Salsa |
| lan | RDP | 300 (291–313, n=5) | 2582 (2571–2587, n=5) | Salsa |
| broadband | SSH | 169 (158–176, n=5) | 278 (239–291, n=5) | Salsa |
| broadband | VNC | 175 (173–188, n=5) | 220 (212–229, n=5) | Salsa |
| broadband | RDP | 343 (333–347, n=5) | 2681 (2674–2689, n=5) | Salsa |
| transcontinental | SSH | 466 (462–481, n=5) | 683 (680–691, n=5) | Salsa |
| transcontinental | VNC | 467 (463–476, n=5) | 791 (787–794, n=5) | Salsa |
| transcontinental | RDP | 640 (639–650, n=5) | 3276 (3270–3290, n=5) | Salsa |
| lossy-wifi | SSH | 256 (241–564, n=5) | 380 (367–551, n=5) | Salsa |
| lossy-wifi | VNC | 250 (242–609, n=5) | 390 (324–688, n=5) | Salsa |
| lossy-wifi | RDP | 446 (407–524, n=5) | 2824 (2813–3223, n=5) | Salsa |
| mobile | SSH | 619 (609–933, n=5) | 864 (847–902, n=5) | Salsa |
| mobile | VNC | 646 (603–792, n=5) | 1100 (1070–1284, n=5) | Salsa |
| mobile | RDP | 817 (770–1303, n=5) | 3577 (3500–3889, n=5) | Salsa |
| constrained | SSH | 865 (854–867, n=5) | 1211 (1198–1216, n=5) | Salsa |
| constrained | VNC | 1435 (1427–1443, n=5) | 1838 (1810–1873, n=5) | Salsa |
| constrained | RDP | 1537 (1533–1735, n=5) | 4295 (4290–4306, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 319 (317–324, n=3) | 425 (410–452, n=3) | Salsa |
| lan | VNC | 362 (336–367, n=3) | 324 (319–332, n=3) | Guacamole |
| lan | RDP | 481 (467–491, n=3) | 2771 (2747–2780, n=3) | Salsa |
| mobile | SSH | 2799 (2520–3078, n=2) | 8968 (7925–10011, n=2) | Salsa |
| mobile | VNC | 3142 (2591–3692, n=2) | 8385 (5784–10986, n=2) | Salsa |
| mobile | RDP | 2833 (2556–3109, n=2) | 11359 (9678–13040, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 399 (385–399, n=3) | 2181 (2181–2183, n=3) | Salsa |
| lan | VNC | 490 (477–492, n=3) | 2246 (2243–2247, n=3) | Salsa |
| lan | RDP | 402 (399–403, n=3) | 2188 (2187–2189, n=3) | Salsa |
| mobile | SSH | 400 (399–400, n=2) | 2248 (2234–2262, n=2) | Salsa |
| mobile | VNC | 409 (407–410, n=2) | 2296 (2280–2311, n=2) | Salsa |
| mobile | RDP | 432 (426–437, n=2) | 2306 (2300–2311, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 20 (20–20, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 25 (25–25, n=3) | 35 (35–36, n=3) | Salsa |
| lan | RDP | 25 (25–25, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 33 (33–33, n=2) | Salsa |
| mobile | VNC | 22 (22–22, n=2) | 35 (35–35, n=2) | Salsa |
| mobile | RDP | 22 (22–22, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 332 (332–332, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 310 (310–360, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 330 (309–341, n=3) | 1398 (1398–1398, n=3) | Salsa |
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
| lan | SSH | 14 (10.8–21.2, n=20) | 19.5 (8.36–27.6, n=20) | Salsa |
| lan | VNC | 22.9 (18.3–30.1, n=20) | 38.3 (34.1–48.4, n=20) | Salsa |
| lan | RDP | 21 (17.4–31.3, n=20) | 36.9 (34–50.8, n=20) | Salsa |
| broadband | SSH | 12.7 (4.9–19.2, n=20) | 38.3 (28.3–46, n=20) | Salsa |
| broadband | VNC | 45.1 (38.1–48.9, n=20) | 61.4 (55.1–65.8, n=20) | Salsa |
| broadband | RDP | 44.1 (37.8–51.7, n=20) | 58.8 (50.3–61.8, n=20) | Salsa |
| transcontinental | SSH | 13.6 (6.64–18, n=20) | 136 (128–143, n=20) | Salsa |
| transcontinental | VNC | 144 (141–148, n=10) | 158 (154–165, n=10) | Salsa |
| transcontinental | RDP | 147 (141–151, n=10) | 156 (151–160, n=10) | Salsa |
| lossy-wifi | SSH | 12.9 (5.83–16.8, n=20) | 58.9 (51.8–99.6, n=20) | Salsa |
| lossy-wifi | VNC | 66.5 (60.1–72.8, n=10) | 75.3 (70.5–85.5, n=10) | Salsa |
| lossy-wifi | RDP | 67.7 (62–87.5, n=10) | 85.4 (78.4–88.8, n=10) | Salsa |
| mobile | SSH | 14.1 (6.31–18.5, n=20) | 175 (153–206, n=20) | Salsa |
| mobile | VNC | 175 (156–199, n=10) | 185 (168–208, n=10) | Salsa |
| mobile | RDP | 167 (150–186, n=10) | 188 (171–331, n=10) | Salsa |
| constrained | SSH | 13.8 (6.86–17.9, n=20) | 265 (259–271, n=20) | Salsa |
| constrained | VNC | 279 (274–281, n=10) | 285 (280–301, n=10) | level |
| constrained | RDP | 273 (270–279, n=10) | 289 (284–290, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.669–0.869, n=6) | 3.54 (3.04–3.67, n=6) | Salsa |
| lan | VNC | 0.786 (0.624–0.991, n=6) | 1.83 (1.68–1.88, n=6) | Salsa |
| lan | RDP | 0.918 (0.64–1.24, n=6) | 1.95 (1.74–2.15, n=6) | Salsa |
| broadband | SSH | 0.832 (0.616–0.938, n=6) | 3.6 (3.55–3.63, n=6) | Salsa |
| broadband | VNC | 0.786 (0.676–0.938, n=6) | 1.89 (1.84–1.93, n=6) | Salsa |
| broadband | RDP | 1.16 (0.693–1.2, n=6) | 1.9 (1.79–1.98, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.41 (1.27–1.42, n=6) | 4.26 (4.17–4.3, n=6) | Salsa |
| lan | VNC | 1.39 (1.23–1.44, n=6) | 2.94 (2.8–2.98, n=6) | Salsa |
| lan | RDP | 1.43 (1.23–1.5, n=6) | 2.98 (2.86–3.04, n=6) | Salsa |
| broadband | SSH | 1.4 (1.22–1.47, n=6) | 4.26 (4.22–4.3, n=6) | Salsa |
| broadband | VNC | 1.35 (1.28–1.39, n=6) | 2.93 (2.88–2.97, n=6) | Salsa |
| broadband | RDP | 1.46 (1.28–1.58, n=6) | 2.94 (2.89–3.02, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (14.6–15.6, n=3) | 32.8 (32.5–33.3, n=3) | Salsa |
| lan | VNC | 35.2 (34.5–35.2, n=3) | 42.4 (42.3–42.8, n=3) | Salsa |
| lan | RDP | 28 (27.2–28.5, n=3) | 35.6 (35.1–35.7, n=3) | Salsa |
| broadband | SSH | 15.1 (14.6–15.3, n=3) | 32.6 (32.4–32.9, n=3) | Salsa |
| broadband | VNC | 36 (34.4–36, n=3) | 42 (41.9–42.7, n=3) | Salsa |
| broadband | RDP | 28.8 (27.3–29.2, n=3) | 35.8 (35.8–36.2, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.4–16.5, n=3) | 26.9 (26.9–27, n=3) | Salsa |
| lan | VNC | 21.1 (20.7–21.1, n=3) | 26.7 (26.5–26.9, n=3) | Salsa |
| lan | RDP | 22.3 (22.3–22.3, n=3) | 26.4 (26.3–26.5, n=3) | Salsa |
| broadband | SSH | 15.9 (15.4–16, n=3) | 26.7 (26.5–26.8, n=3) | Salsa |
| broadband | VNC | 21.6 (20.5–21.6, n=3) | 26.8 (26.2–27.2, n=3) | Salsa |
| broadband | RDP | 22.7 (22.4–22.9, n=3) | 27.5 (27.4–27.6, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54.3 (54.3–54.3, n=3) | 127 (123–127, n=3) | Salsa |
| lan | VNC | 265 (249–277, n=3) | 1688 (1680–1694, n=3) | Salsa |
| lan | RDP | 106 (106–107, n=3) | 932 (929–934, n=3) | Salsa |
| broadband | SSH | 54.5 (54.5–55.2, n=3) | 127 (127–131, n=3) | Salsa |
| broadband | VNC | 262 (255–278, n=3) | 1703 (1687–1710, n=3) | Salsa |
| broadband | RDP | 94.9 (94–100, n=3) | 930 (921–936, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.5–15.5, n=3) | 42.6 (42.3–42.6, n=3) | Salsa |
| lan | VNC | 12.3 (12.1–12.7, n=3) | 60.2 (60–61.2, n=3) | Salsa |
| lan | RDP | 21.8 (20.8–22, n=3) | 35.8 (35.7–36.1, n=3) | Salsa |
| broadband | SSH | 15.3 (15.2–15.4, n=3) | 42.5 (42.2–42.7, n=3) | Salsa |
| broadband | VNC | 12.5 (12.3–12.8, n=3) | 60.6 (60–60.6, n=3) | Salsa |
| broadband | RDP | 20.9 (20.4–21.2, n=3) | 35.9 (35.3–36.2, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 178 (173–178, n=3) | 662 (660–681, n=3) | Salsa |
| lan | RDP | 443 (423–500, n=3) | 452 (451–455, n=3) | level |
| broadband | VNC | 178 (173–179, n=3) | 663 (658–664, n=3) | Salsa |
| broadband | RDP | 474 (466–484, n=3) | 457 (453–465, n=3) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 45.9 (45.8–46.2, n=3) | 67.9 (67–70.2, n=3) | Salsa |
| lan | RDP | 55.3 (53.9–56.4, n=3) | 54.7 (54.4–55, n=3) | level |
| broadband | VNC | 45.9 (45.6–46, n=3) | 66.9 (66.9–67.1, n=3) | Salsa |
| broadband | RDP | 41.4 (41.3–41.5, n=3) | 54.6 (54.1–55, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 3564 (3515–3616, n=3) | 9541 (9498–9571, n=3) | Salsa |
| lan | RDP | 877 (875–885, n=3) | 7807 (7794–7810, n=3) | Salsa |
| broadband | VNC | 3529 (3506–3580, n=3) | 9521 (9497–9548, n=3) | Salsa |
| broadband | RDP | 862 (857–873, n=3) | 7787 (7787–7805, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 40.3 (39.5–40.4, n=3) | 116 (116–121, n=3) | Salsa |
| lan | RDP | 34.5 (34.4–34.5, n=3) | 98 (97.5–102, n=3) | Salsa |
| broadband | VNC | 39.5 (39.4–40, n=3) | 114 (111–115, n=3) | Salsa |
| broadband | RDP | 20.9 (20.4–21.2, n=3) | 98.3 (94.5–98.4, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (25–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (25–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (24.5–25, n=3) | level |
| lossy-wifi | VNC | 27 (25–28.5, n=3) | 11.5 (10–13.5, n=3) | Salsa |
| lossy-wifi | RDP | 24 (22.5–24.5, n=3) | 11 (10–14, n=3) | Salsa |
| mobile | VNC | 29 (25.5–30, n=3) | 6.5 (6–6.5, n=3) | Salsa |
| mobile | RDP | 24.5 (22.5–25, n=3) | 6 (5–7, n=3) | Salsa |
| constrained | VNC | 30.5 (29–31.5, n=3) | 3.5 (3–3.5, n=3) | Salsa |
| constrained | RDP | 25 (24.5–25, n=3) | 4.5 (3.5–6.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| broadband | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–66.7, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 117 (117–150, n=3) | 167 (150–233, n=3) | Salsa |
| lossy-wifi | RDP | 117 (117–133, n=3) | 183 (117–183, n=3) | Salsa |
| mobile | VNC | 217 (50–217, n=3) | 250 (217–350, n=3) | Salsa |
| mobile | RDP | 83.3 (83.3–267, n=3) | 383 (300–400, n=3) | Salsa |
| constrained | VNC | 66.7 (33.3–83.3, n=3) | 350 (333–650, n=3) | Salsa |
| constrained | RDP | 83.3 (66.7–117, n=3) | 517 (317–567, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 46 (43–50, n=9) | 47 (31–58, n=9) | level |
| lan | RDP | 27 (26–39, n=9) | 56 (46–58, n=9) | Salsa |
| broadband | VNC | 50 (42–53, n=9) | 50 (45–64, n=9) | level |
| broadband | RDP | 46 (39–49, n=9) | 70 (68–71, n=9) | Salsa |
| transcontinental | VNC | 108 (108–108, n=3) | 111 (111–112, n=3) | Salsa |
| transcontinental | RDP | 109 (109–109, n=3) | 135 (135–135, n=3) | Salsa |
| lossy-wifi | VNC | 61 (61–61, n=3) | 136 (119–153, n=3) | Salsa |
| lossy-wifi | RDP | 85 (85–85, n=3) | 172 (156–189, n=3) | Salsa |
| mobile | VNC | 116 (116–132, n=3) | 482 (298–765, n=3) | Salsa |
| mobile | RDP | 149 (132–149, n=3) | 584 (268–1701, n=3) | Salsa |
| constrained | VNC | 190 (174–207, n=3) | 5766 (3832–7733, n=3) | Salsa |
| constrained | RDP | 207 (191–207, n=3) | 3505 (2188–5338, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 27 (26.9–27, n=3) | Salsa |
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
| lan | RDP | 100 (100–100, n=3) | 45.7 (45.7–45.8, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 85.3 (85.3–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 46.4 (46–58, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 839 (230–872, n=3) | – | – |
| lan | RDP | 192 (179–202, n=3) | – | – |
| constrained | VNC | 1660 (763–1786, n=3) | 1224 | Guacamole |
| constrained | RDP | 971 (957–1373, n=3) | – | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 799 (725–1880, n=3) | 3176 (3101–3243, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13259 (13238–13861, n=3) | 17550 (17235–17688, n=3) | Salsa |
| broadband | SSH | 13279 | 18182 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 19.8 (19.8–19.9, n=3) | 2644 (2578–2660, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 226 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 54.6 | 244 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 100 | 337 | Salsa |
| lan | VNC | 167 | 322 | Salsa |
| lan | RDP | 137 | 335 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.16 (0.145–0.164, n=6) | 0.352 (0.313–0.402, n=6) | Salsa |
| lan | VNC | 0.158 (0.154–0.162, n=6) | 0.262 (0.219–0.294, n=6) | Salsa |
| lan | RDP | 0.153 (0.132–0.168, n=6) | 0.236 (0.207–0.258, n=6) | Salsa |
| broadband | SSH | 0.156 (0.145–0.172, n=6) | 0.28 (0.272–0.288, n=6) | Salsa |
| broadband | VNC | 0.153 (0.145–0.164, n=6) | 0.216 (0.174–0.223, n=6) | Salsa |
| broadband | RDP | 0.155 (0.144–0.164, n=6) | 0.19 (0.16–0.196, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.28 (1.09–1.32, n=3) | 2.67 (1.95–3.47, n=3) | Salsa |
| lan | VNC | 1.79 (1.76–1.86, n=3) | 2.95 (2.81–3.12, n=3) | Salsa |
| lan | RDP | 2.03 (1.5–2.13, n=3) | 2.94 (2.84–2.98, n=3) | Salsa |
| broadband | SSH | 1.17 (0.952–1.19, n=3) | 1.57 (1.55–1.74, n=3) | Salsa |
| broadband | VNC | 1.37 (1.29–1.9, n=3) | 2.68 (2.5–2.77, n=3) | Salsa |
| broadband | RDP | 1.57 (1.37–1.76, n=3) | 2.3 (2.1–2.31, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 2.47 (2.31–2.82, n=3) | 19.1 (18.8–22.3, n=3) | Salsa |
| lan | VNC | 13.4 (12.6–14.1, n=3) | 22.6 (22.5–23.4, n=3) | Salsa |
| lan | RDP | 6.52 (4.72–6.75, n=3) | 13.6 (13.6–13.8, n=3) | Salsa |
| broadband | SSH | 2.69 (2.23–2.74, n=3) | 19.2 (18.9–19.3, n=3) | Salsa |
| broadband | VNC | 11.7 (11.2–14.6, n=3) | 21.2 (21–21.7, n=3) | Salsa |
| broadband | RDP | 5.67 (4.27–6.22, n=3) | 12.2 (11.5–12.5, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 22.6 (21.6–23.9, n=3) | 37 (36–37.8, n=3) | Salsa |
| lan | RDP | 16.2 (16.1–18.3, n=3) | 36.5 (36.4–37.6, n=3) | Salsa |
| broadband | VNC | 21.9 (20.7–27.2, n=3) | 35.4 (34.8–35.6, n=3) | Salsa |
| broadband | RDP | 16.7 (14.4–17.4, n=3) | 33.3 (32.6–34.9, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 38.7 (37.1–38.9, n=3) | 63.7 (62.4–63.8, n=3) | Salsa |
| lan | RDP | 14.2 (13.7–16.3, n=3) | 53.9 (53.2–54.3, n=3) | Salsa |
| broadband | VNC | 38.2 (36.7–39.6, n=3) | 60.5 (59.9–61.3, n=3) | Salsa |
| broadband | RDP | 14.5 (13.6–14.8, n=3) | 51.2 (50.8–51.9, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 7.04 (6.57–7.35, n=3) | 8.44 (8.05–9.81, n=3) | Salsa |
| lan | VNC | 6.02 (5.22–6.46, n=3) | 9.11 (8.53–9.24, n=3) | Salsa |
| lan | RDP | 6.96 (6.58–8.24, n=3) | 11.1 (9.39–11.4, n=3) | Salsa |
| broadband | SSH | 6.93 (5.23–7.08, n=3) | 9.01 (8.76–9.51, n=3) | Salsa |
| broadband | VNC | 4.63 (4.52–5.64, n=3) | 8.36 (7.69–8.43, n=3) | Salsa |
| broadband | RDP | 6.32 (6.07–7.21, n=3) | 8.75 (7.01–9.16, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 53.7 (52.8–55.2, n=3) | 58.5 (57.4–60.7, n=3) | Salsa |
| lan | RDP | 32.9 (31.7–38, n=3) | 48.6 (46.7–49.6, n=3) | Salsa |
| broadband | VNC | 51.4 (48–53.1, n=3) | 56.9 (56–56.9, n=3) | Salsa |
| broadband | RDP | 33.9 (32.1–34.8, n=3) | 44 (43.8–46.4, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.64 (6.28–7.42, n=3) | 8.12 (8.08–8.24, n=3) | Salsa |
| lan | VNC | 5.2 (5.17–5.6, n=3) | 12 (8.03–12.2, n=3) | Salsa |
| lan | RDP | 5.23 (5.21–5.77, n=3) | 8.38 (8.14–8.53, n=3) | Salsa |
| broadband | SSH | 6.94 (6.45–7.26, n=3) | 8.11 (8.09–8.11, n=3) | Salsa |
| broadband | VNC | 5.16 (5.15–5.74, n=3) | 12.2 (8.04–12.2, n=3) | Salsa |
| broadband | RDP | 5.49 (5.42–5.84, n=3) | 8.56 (8.28–8.57, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.87 (5.85–6.28, n=3) | 8.46 (8.44–9.59, n=3) | Salsa |
| lan | RDP | 6.66 (6.66–6.78, n=3) | 9.69 (9.45–10.2, n=3) | Salsa |
| broadband | VNC | 5.94 (5.83–6.29, n=3) | 10.1 (8.44–10.1, n=3) | Salsa |
| broadband | RDP | 6.41 (6.28–6.57, n=3) | 9.86 (9.76–10, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 872 ms, 839 ms, 230 ms |
| lan | VNC | Guacamole | 0 of 3 | never (27 dB after 6 s), never (27 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 192 ms, 202 ms, 179 ms |
| constrained | VNC | Salsa | 3 of 3 | 1786 ms, 763 ms, 1660 ms |
| constrained | VNC | Guacamole | 1 of 3 | never (31.2 dB after 15 s), 1224 ms, never (31.2 dB after 15 s) |
| constrained | RDP | Guacamole | 0 of 3 | never (28 dB after 15 s), never (26.5 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Salsa | 3 of 3 | 971 ms, 957 ms, 1373 ms |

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
| VNC | 5 s | Salsa | 1880 ms | yes | no |
| VNC | 5 s | Salsa | 725 ms | yes | no |
| VNC | 5 s | Salsa | 799 ms | yes | no |
| VNC | 20 s | Salsa | 13861 ms | yes | no |
| VNC | 20 s | Salsa | 13238 ms | yes | no |
| VNC | 20 s | Salsa | 13259 ms | yes | no |
| VNC | 5 s | Guacamole | 3101 ms | yes | no |
| VNC | 5 s | Guacamole | 3176 ms | yes | no |
| VNC | 5 s | Guacamole | 3243 ms | yes | no |
| VNC | 20 s | Guacamole | 17235 ms | no | no |
| VNC | 20 s | Guacamole | 17550 ms | no | no |
| VNC | 20 s | Guacamole | 17688 ms | no | no |
| SSH | 20 s | Guacamole | 18182 ms | no | no |
| SSH | 20 s | Salsa | 13279 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.2 ms | – | – | 0 % | yes |
| `broadband` | 20.2 ms | 50002 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 9998 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.3 ms | 20002 kbit/s | 10004 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 17.5 ms at the median (6–43, n=40).

## The machine while it ran

15.6 % of its CPU busy on average (34.8 % at p90, the run's own browser and both products included); the 1-minute load 0.92 on average, 3.81 at most, sampled every 5 s (n=945). The run took 78.8 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
