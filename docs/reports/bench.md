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
  time from the video's removal until the page's picture is within 45 dB PSNR of the target's
  framebuffer and stays so. A try that never gets there within the wait (6 s; 15 s on a link of
  2 Mbit/s or less) has no time: the table of tries says how close it came.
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
- **The pictures are read from DevTools' screencast,** which gives at most about 60 frames a
  second and has a cost of its own: the same for both products.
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
Run `2026-12-25T07:49:47Z`: Salsa `salsa 0.2.0` at `092b6057efea`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **177** / 252 | **174** / 202 | **339** / 377 | Salsa 15, level 2, Guacamole 1 |
| First picture, empty cache, ms | mobile | **7384** / 8429 | **6790** / 7726 | **6887** / 7822 | Salsa 4, level 1, Guacamole 1 |
| Key to picture, ms | broadband | 37 / **34.4** | **47.8** / 59.3 | **46.2** / 59 | Salsa 14, level 3, Guacamole 1 |
| Bandwidth down, idle, kbit/s | broadband | **0.991** / 3.56 | **0.813** / 1.85 | **0.829** / 1.91 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **27.3** / 34.4 | **33.9** / 40.9 | 33.8 / 34.6 | Salsa 5, level 1, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.8** / 195 | **246** / 1784 | **235** / 904 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **291** / 559 | 404 / **304** | Salsa 2, level 0, Guacamole 2 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1909** / 15246 | **1624** / 12060 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 41 / **39** | **49** / 72 | Salsa 11, level 0, Guacamole 1 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.8 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1364 / **316** | **941** / 4745 | Salsa 1, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **760** / 3642 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13214** / 17829 | **11791** / 17540 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **65.7** / 274 | **122** / 288 | **84.7** / 467 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **23.7** / 35.8 | **29.6** / 36.1 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **31.8** / 39.7 | **27** / 35 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **1110** / 1398 | **917** / 1398 | **917** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **27.9** / 1194 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **228** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 181, level 22, Guacamole leads 20, of 223 rows.**

## Side by side

The same scene in both products, recorded one after the other on the same link and put side by side at its true speed, Salsa on the left: the connection opened from the home page, a line typed, text scrolling, a window dragged, a video played, and stillness. Each animation links to the whole video.

**`lan`**

[![Salsa and Guacamole side by side on a VNC desktop, lan profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lan.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lan.webm)

![The same at a few instants, lan profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lan-sheet.png)

**`broadband`**

[![Salsa and Guacamole side by side on a VNC desktop, broadband profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-broadband.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-broadband.webm)

![The same at a few instants, broadband profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-broadband-sheet.png)

**`transcontinental`**

[![Salsa and Guacamole side by side on a VNC desktop, transcontinental profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-transcontinental.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-transcontinental.webm)

![The same at a few instants, transcontinental profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-transcontinental-sheet.png)

**`lossy-wifi`**

[![Salsa and Guacamole side by side on a VNC desktop, lossy-wifi profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lossy-wifi.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lossy-wifi.webm)

![The same at a few instants, lossy-wifi profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-lossy-wifi-sheet.png)

**`mobile`**

[![Salsa and Guacamole side by side on a VNC desktop, mobile profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-mobile.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-mobile.webm)

![The same at a few instants, mobile profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-mobile-sheet.png)

**`constrained`**

[![Salsa and Guacamole side by side on a VNC desktop, constrained profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-constrained.webp)](https://github.com/merameclabs/salsa/raw/bench-media/vnc-constrained.webm)

![The same at a few instants, constrained profile](https://github.com/merameclabs/salsa/raw/bench-media/vnc-constrained-sheet.png)

## Where Guacamole leads

- First picture, web client cached, RDP, `lan`: Guacamole 269 against Salsa 302 ms
- First picture, empty cache, VNC, `lan`: Guacamole 158 against Salsa 167 ms
- Key to picture, SSH, `broadband`: Guacamole 34.4 against Salsa 37 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 304 against Salsa 1068 kbit/s
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 304 against Salsa 404 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 42.1 against Salsa 61.5 kbit/s
- Bandwidth up, a window dragged, VNC, `broadband`: Guacamole 47 against Salsa 58.5 kbit/s
- Bandwidth up, a window dragged, RDP, `broadband`: Guacamole 41.2 against Salsa 53.5 kbit/s
- Motion: age of the frame shown, less the target's own delay, VNC, `broadband`: Guacamole 39 against Salsa 41 ms
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 316 against Salsa 1364 ms
- Server CPU, idle session, VNC, `lan`: Guacamole 0.52 against Salsa 0.696 % of a core
- Server CPU, idle session, RDP, `lan`: Guacamole 0.511 against Salsa 0.729 % of a core
- Server CPU, idle session, SSH, `broadband`: Guacamole 0.463 against Salsa 0.658 % of a core
- Server CPU, idle session, VNC, `broadband`: Guacamole 0.394 against Salsa 0.699 % of a core
- Server CPU, idle session, RDP, `broadband`: Guacamole 0.385 against Salsa 0.721 % of a core
- Server CPU, scrolling text, RDP, `broadband`: Guacamole 6.63 against Salsa 8.78 % of a core
- Server CPU, a window dragged, RDP, `lan`: Guacamole 10.3 against Salsa 10.9 % of a core
- Server CPU, a window dragged, VNC, `broadband`: Guacamole 9.42 against Salsa 14.3 % of a core
- Server CPU, a window dragged, RDP, `broadband`: Guacamole 8.58 against Salsa 25.8 % of a core
- Browser CPU, typing, VNC, `broadband`: Guacamole 18.8 against Salsa 19.8 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 116 (112–137, n=5) | 177 (168–189, n=5) | Salsa |
| lan | VNC | 111 (105–126, n=5) | 106 (87.1–114, n=5) | level |
| lan | RDP | 302 (297–329, n=5) | 269 (262–285, n=5) | Guacamole |
| broadband | SSH | 177 (163–183, n=5) | 252 (244–260, n=5) | Salsa |
| broadband | VNC | 174 (167–193, n=5) | 202 (181–209, n=5) | Salsa |
| broadband | RDP | 339 (329–359, n=5) | 377 (375–385, n=5) | Salsa |
| transcontinental | SSH | 473 (468–503, n=5) | 673 (670–683, n=5) | Salsa |
| transcontinental | VNC | 471 (467–493, n=5) | 788 (787–795, n=5) | Salsa |
| transcontinental | RDP | 662 (646–673, n=5) | 1001 (991–1011, n=5) | Salsa |
| lossy-wifi | SSH | 275 (260–378, n=5) | 350 (350–996, n=5) | Salsa |
| lossy-wifi | VNC | 320 (304–721, n=5) | 317 (301–618, n=5) | level |
| lossy-wifi | RDP | 504 (452–791, n=5) | 542 (514–1607, n=5) | Salsa |
| mobile | SSH | 774 (716–1001, n=5) | 844 (788–901, n=5) | Salsa |
| mobile | VNC | 926 (875–2111, n=5) | 1118 (1027–1279, n=5) | Salsa |
| mobile | RDP | 1088 (1055–1155, n=5) | 1284 (1243–1356, n=5) | Salsa |
| constrained | SSH | 1088 (861–1115, n=5) | 1210 (1206–1236, n=5) | Salsa |
| constrained | VNC | 1538 (1523–1544, n=5) | 1889 (1884–1905, n=5) | Salsa |
| constrained | RDP | 1372 (1364–1377, n=5) | 1828 (1807–2294, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 149 (140–155, n=3) | 252 (250–262, n=3) | Salsa |
| lan | VNC | 167 (163–182, n=3) | 158 (158–172, n=3) | Guacamole |
| lan | RDP | 345 (326–358, n=3) | 352 (350–355, n=3) | level |
| mobile | SSH | 7384 (6635–8133, n=2) | 8429 (8387–8472, n=2) | Salsa |
| mobile | VNC | 6790 (5033–8546, n=2) | 7726 (5945–9506, n=2) | Salsa |
| mobile | RDP | 6887 (5684–8090, n=2) | 7822 (7324–8320, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1266 (1265–1272, n=3) | 2197 (2196–2221, n=3) | Salsa |
| lan | VNC | 1149 (1132–1151, n=3) | 2191 (2186–2191, n=3) | Salsa |
| lan | RDP | 1265 (1265–1297, n=3) | 2201 (2200–2201, n=3) | Salsa |
| mobile | SSH | 1309 (1299–1319, n=2) | 2121 (1985–2257, n=2) | Salsa |
| mobile | VNC | 1214 (1205–1224, n=2) | 2080 (2024–2136, n=2) | Salsa |
| mobile | RDP | 1205 (1205–1205, n=2) | 2216 (2116–2315, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 24 (24–24, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 24 (24–24, n=3) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 31 (30–32, n=2) | Salsa |
| mobile | VNC | 24 (24–24, n=2) | 28 (26–30, n=2) | Salsa |
| mobile | RDP | 24 (24–24, n=2) | 29 (26–32, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1110 (1110–1110, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 917 (917–917, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 917 (917–917, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 1110 (1110–1110, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 917 (917–917, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 917 (917–917, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1176 (1176–1176, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1068 (1068–1068, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1068 (1068–1068, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1176 (1176–1176, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1068 (1068–1068, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1068 (1068–1068, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (9.31–20.7, n=20) | 18.3 (10.1–29.1, n=20) | Salsa |
| lan | VNC | 29.2 (22.1–32.3, n=20) | 41.7 (27.6–51.7, n=20) | Salsa |
| lan | RDP | 23.6 (17.6–32.7, n=20) | 40.2 (29.3–44.3, n=20) | Salsa |
| broadband | SSH | 37 (31.6–42.5, n=20) | 34.4 (29.8–42, n=20) | Guacamole |
| broadband | VNC | 47.8 (42–51.2, n=20) | 59.3 (52.6–67.2, n=20) | Salsa |
| broadband | RDP | 46.2 (39.4–52.7, n=20) | 59 (51.9–68.8, n=20) | Salsa |
| transcontinental | SSH | 12.7 (3.54–17.2, n=20) | 137 (129–144, n=20) | Salsa |
| transcontinental | VNC | 149 (142–160, n=10) | 166 (157–170, n=10) | Salsa |
| transcontinental | RDP | 154 (148–159, n=10) | 160 (157–170, n=10) | level |
| lossy-wifi | SSH | 12.5 (8.97–16.6, n=20) | 60.7 (51.1–77.2, n=20) | Salsa |
| lossy-wifi | VNC | 63.2 (59–69.1, n=10) | 78.6 (72.8–81.2, n=10) | Salsa |
| lossy-wifi | RDP | 64.5 (59.1–70.3, n=10) | 78.4 (72.4–85.2, n=10) | Salsa |
| mobile | SSH | 11.4 (4.73–17, n=20) | 175 (145–198, n=20) | Salsa |
| mobile | VNC | 182 (157–205, n=10) | 199 (168–219, n=10) | Salsa |
| mobile | RDP | 190 (155–200, n=10) | 189 (180–208, n=10) | level |
| constrained | SSH | 11.1 (4.89–16.5, n=20) | 268 (259–277, n=20) | Salsa |
| constrained | VNC | 285 (281–289, n=10) | 293 (286–303, n=10) | level |
| constrained | RDP | 282 (278–293, n=10) | 296 (293–306, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.991 (0.624–1.18, n=3) | 3.69 (3.67–3.79, n=3) | Salsa |
| lan | VNC | 0.866 (0.856–1.13, n=3) | 2.12 (1.85–2.17, n=3) | Salsa |
| lan | RDP | 1.13 (0.693–1.14, n=3) | 1.93 (1.84–2.08, n=3) | Salsa |
| broadband | SSH | 0.991 (0.624–1.07, n=3) | 3.56 (3.5–3.76, n=3) | Salsa |
| broadband | VNC | 0.813 (0.676–1.13, n=3) | 1.85 (1.8–1.87, n=3) | Salsa |
| broadband | RDP | 0.829 (0.692–1.14, n=3) | 1.91 (1.9–2.35, n=3) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.5 (1.23–1.64, n=3) | 4.31 (4.24–4.37, n=3) | Salsa |
| lan | VNC | 1.42 (1.29–1.63, n=3) | 3.03 (2.92–3.08, n=3) | Salsa |
| lan | RDP | 1.5 (1.28–1.63, n=3) | 2.94 (2.88–3.1, n=3) | Salsa |
| broadband | SSH | 1.5 (1.23–1.53, n=3) | 4.23 (4.17–4.43, n=3) | Salsa |
| broadband | VNC | 1.37 (1.28–1.63, n=3) | 2.94 (2.92–2.94, n=3) | Salsa |
| broadband | RDP | 1.37 (1.28–1.7, n=3) | 2.95 (2.94–3.13, n=3) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.3 | 34.2 | Salsa |
| lan | VNC | 33.8 | 42.5 | Salsa |
| lan | RDP | 28.6 | 35.5 | Salsa |
| broadband | SSH | 27.3 | 34.4 | Salsa |
| broadband | VNC | 33.9 | 40.9 | Salsa |
| broadband | RDP | 33.8 | 34.6 | level |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.5 | 26.6 | Salsa |
| lan | VNC | 20.9 | 26.7 | Salsa |
| lan | RDP | 23.3 | 26.7 | Salsa |
| broadband | SSH | 22.6 | 26.7 | Salsa |
| broadband | VNC | 20.9 | 26.8 | Salsa |
| broadband | RDP | 20.9 | 27.7 | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54 | 182 | Salsa |
| lan | VNC | 281 | 1776 | Salsa |
| lan | RDP | 140 | 915 | Salsa |
| broadband | SSH | 54.8 | 195 | Salsa |
| broadband | VNC | 246 | 1784 | Salsa |
| broadband | RDP | 235 | 904 | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.1 | 42.5 | Salsa |
| lan | VNC | 12.4 | 63.7 | Salsa |
| lan | RDP | 22.5 | 36.1 | Salsa |
| broadband | SSH | 15.5 | 43.1 | Salsa |
| broadband | VNC | 12.5 | 63.1 | Salsa |
| broadband | RDP | 12.5 | 35.6 | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 264 | 761 | Salsa |
| lan | RDP | 1068 | 304 | Guacamole |
| broadband | VNC | 291 | 559 | Salsa |
| broadband | RDP | 404 | 304 | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 46.7 | 60.5 | Salsa |
| lan | RDP | 61.5 | 42.1 | Guacamole |
| broadband | VNC | 58.5 | 47 | Guacamole |
| broadband | RDP | 53.5 | 41.2 | Guacamole |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 2054 | 15197 | Salsa |
| lan | RDP | 1861 | 12048 | Salsa |
| broadband | VNC | 1909 | 15246 | Salsa |
| broadband | RDP | 1624 | 12060 | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 25.3 | 147 | Salsa |
| lan | RDP | 47.3 | 118 | Salsa |
| broadband | VNC | 24.4 | 173 | Salsa |
| broadband | RDP | 20.1 | 163 | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=3) | 29.5 (29.5–30, n=3) | level |
| lan | RDP | 25 (24.5–25, n=3) | 25 (25–25, n=3) | level |
| broadband | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| broadband | RDP | 25 (24.5–25, n=3) | 25 (24.5–25, n=3) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (24.5–25, n=3) | 25 (24.5–25, n=3) | level |
| lossy-wifi | VNC | 27.5 (27–30, n=3) | 7 (5.5–8, n=3) | Salsa |
| lossy-wifi | RDP | 22.5 (22–23.5, n=3) | 9.5 (6.5–10, n=3) | Salsa |
| mobile | VNC | 29.5 (25–30, n=3) | 5 (4–6, n=3) | Salsa |
| mobile | RDP | 22 (17.5–24.5, n=3) | 5.5 (3–6, n=3) | Salsa |
| constrained | VNC | 21.5 (5.5–29, n=3) | 4 (4–4, n=3) | Salsa |
| constrained | RDP | 15 (14.5–23, n=3) | 2 (2–6, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–66.7, n=3) | Salsa |
| lan | RDP | 50 (50–50, n=3) | 66.7 (66.7–66.7, n=3) | Salsa |
| broadband | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| broadband | RDP | 50 (50–50, n=3) | 66.7 (50–66.7, n=3) | Salsa |
| transcontinental | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 66.7 (66.7–66.7, n=3) | Salsa |
| lossy-wifi | VNC | 83.3 (83.3–100, n=3) | 333 (233–450, n=3) | Salsa |
| lossy-wifi | RDP | 117 (110–133, n=3) | 200 (167–250, n=3) | Salsa |
| mobile | VNC | 50 (50–167, n=3) | 350 (283–433, n=3) | Salsa |
| mobile | RDP | 217 (83.3–250, n=3) | 417 (251–483, n=3) | Salsa |
| constrained | VNC | 200 (82.9–650, n=3) | 544 (417–700, n=3) | Salsa |
| constrained | RDP | 100 (73.6–150, n=3) | 517 (450–767, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 27 (26–27, n=3) | 29 (29–29, n=3) | Salsa |
| lan | RDP | 36 (35–36, n=3) | 45 (45–45, n=3) | Salsa |
| broadband | VNC | 41 (41–42, n=3) | 39 (39–39, n=3) | Guacamole |
| broadband | RDP | 49 (48–49, n=3) | 72 (57–73, n=3) | Salsa |
| transcontinental | VNC | 95 (95–95, n=3) | 114 (114–115, n=3) | Salsa |
| transcontinental | RDP | 91 (91–91, n=3) | 134 (134–134, n=3) | Salsa |
| lossy-wifi | VNC | 49 (49–65, n=3) | 252 (202–520, n=3) | Salsa |
| lossy-wifi | RDP | 58 (58–58, n=3) | 188 (155–371, n=3) | Salsa |
| mobile | VNC | 111 (111–112, n=3) | 439 (373–823, n=3) | Salsa |
| mobile | RDP | 126 (126–126, n=3) | 1920 (720–2370, n=3) | Salsa |
| constrained | VNC | 160 (144–309, n=3) | 949 (816–2931, n=3) | Salsa |
| constrained | RDP | 198 (166–199, n=3) | 4853 (3585–5636, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.8 (31.3–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.977, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.975–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (0.983–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 50.8 (50.8–51.1, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.5 (46.2–46.5, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (85.6–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 335 (316–336, n=3) | – | – |
| lan | RDP | 337 (310–337, n=3) | – | – |
| constrained | VNC | 1364 (939–1409, n=3) | 316 (316–316, n=2) | Guacamole |
| constrained | RDP | 941 (917–1142, n=3) | 4745 (317–9174, n=2) | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 760 (697–1908, n=3) | 3642 (3315–3724, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 11791 (11722–13115, n=3) | 17540 (17257–17702, n=3) | Salsa |
| broadband | SSH | 13214 | 17829 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 27.9 (14.5–31.5, n=3) | 1194 (1157–1215, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 228 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 25.4 | 222 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 65.7 | 274 | Salsa |
| lan | VNC | 122 | 288 | Salsa |
| lan | RDP | 84.7 | 467 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.636 (0.613–0.647, n=3) | 1 (0.969–1.04, n=3) | Salsa |
| lan | VNC | 0.696 (0.661–0.716, n=3) | 0.52 (0.491–0.549, n=3) | Guacamole |
| lan | RDP | 0.729 (0.72–0.754, n=3) | 0.511 (0.474–0.53, n=3) | Guacamole |
| broadband | SSH | 0.658 (0.5–0.711, n=3) | 0.463 (0.463–0.486, n=3) | Guacamole |
| broadband | VNC | 0.699 (0.632–0.708, n=3) | 0.394 (0.383–0.422, n=3) | Guacamole |
| broadband | RDP | 0.721 (0.675–0.723, n=3) | 0.385 (0.384–0.389, n=3) | Guacamole |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.44 | 3.28 | Salsa |
| lan | VNC | 1.79 | 2.55 | Salsa |
| lan | RDP | 2.1 | 2.47 | Salsa |
| broadband | SSH | 1.44 | 1.66 | Salsa |
| broadband | VNC | 1.74 | 1.85 | Salsa |
| broadband | RDP | 1.86 | 2.03 | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.59 | 7.26 | Salsa |
| lan | VNC | 9.87 | 10.6 | Salsa |
| lan | RDP | 4.33 | 6.89 | Salsa |
| broadband | SSH | 1.49 | 5.84 | Salsa |
| broadband | VNC | 9.58 | 9.85 | level |
| broadband | RDP | 8.78 | 6.63 | Guacamole |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 12.6 | 12.3 | level |
| lan | RDP | 10.9 | 10.3 | Guacamole |
| broadband | VNC | 14.3 | 9.42 | Guacamole |
| broadband | RDP | 25.8 | 8.58 | Guacamole |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.4 | 38 | Salsa |
| lan | RDP | 16.6 | 38.3 | Salsa |
| broadband | VNC | 23.7 | 35.8 | Salsa |
| broadband | RDP | 29.6 | 36.1 | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 19.7 | 19.6 | level |
| lan | VNC | 18.4 | 18.8 | level |
| lan | RDP | 19.7 | 19.1 | level |
| broadband | SSH | 20.1 | 19.8 | level |
| broadband | VNC | 19.8 | 18.8 | Guacamole |
| broadband | RDP | 19.3 | 19.3 | level |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 31.3 | 38.7 | Salsa |
| lan | RDP | 29.4 | 34.4 | Salsa |
| broadband | VNC | 31.8 | 39.7 | Salsa |
| broadband | RDP | 27 | 35 | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 5.3 | 8.22 | Salsa |
| lan | VNC | 4.82 | 8.43 | Salsa |
| lan | RDP | 4.86 | 8.76 | Salsa |
| broadband | SSH | 5.22 | 8.17 | Salsa |
| broadband | VNC | 4.81 | 7.9 | Salsa |
| broadband | RDP | 4.83 | 8.05 | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.59 | 9.66 | Salsa |
| lan | RDP | 5.69 | 9.55 | Salsa |
| broadband | VNC | 5.23 | 9.21 | Salsa |
| broadband | RDP | 5.21 | 9.39 | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 336 ms, 316 ms, 335 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 337 ms, 310 ms, 337 ms |
| constrained | VNC | Salsa | 3 of 3 | 939 ms, 1364 ms, 1409 ms |
| constrained | VNC | Guacamole | 2 of 3 | 316 ms, 316 ms, never (31.3 dB after 15 s) |
| constrained | RDP | Guacamole | 2 of 3 | 317 ms, never (32 dB after 15 s), 9174 ms |
| constrained | RDP | Salsa | 3 of 3 | 941 ms, 917 ms, 1142 ms |

## Sessions that failed

None: every session lived through its work.

## How Salsa's sessions travelled

| Profile | Protocol | Transport (why), egress, video codec (sessions) |
|---|---|---|
| lan | SSH | webtransport (won the race), –, – (6) |
| lan | VNC | webtransport (won the race), v, av01.0.05M.08 (6) |
| lan | RDP | webtransport (won the race), passthrough, – (6) |
| broadband | SSH | webtransport (won the race), –, – (6) |
| broadband | VNC | webtransport (won the race), v, av01.0.05M.08 (6) |
| broadband | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| transcontinental | SSH | webtransport (won the race), –, – (5) |
| transcontinental | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| transcontinental | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | SSH | webtransport (won the race), –, – (5) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| mobile | SSH | webtransport (won the race), –, – (2); wss (the app remembered a lost race: WSS alone), –, – (3) |
| mobile | VNC | wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (5) |
| mobile | RDP | wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (5) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 1908 ms | yes | no |
| VNC | 5 s | Salsa | 760 ms | yes | no |
| VNC | 5 s | Salsa | 697 ms | yes | no |
| VNC | 20 s | Salsa | 13115 ms | yes | no |
| VNC | 20 s | Salsa | 11722 ms | yes | no |
| VNC | 20 s | Salsa | 11791 ms | yes | no |
| VNC | 5 s | Guacamole | 3315 ms | yes | no |
| VNC | 5 s | Guacamole | 3642 ms | yes | no |
| VNC | 5 s | Guacamole | 3724 ms | yes | no |
| VNC | 20 s | Guacamole | 17257 ms | no | no |
| VNC | 20 s | Guacamole | 17540 ms | no | no |
| VNC | 20 s | Guacamole | 17702 ms | no | no |
| SSH | 20 s | Guacamole | 17829 ms | no | no |
| SSH | 20 s | Salsa | 13214 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.26 ms | – | – | 0 % | yes |
| `broadband` | 20.5 ms | 50002 kbit/s | 20002 kbit/s | 0 % | yes |
| `transcontinental` | 121 ms | 20002 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.7 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1006 kbit/s | 1.33 % | yes |
| `constrained` | 251 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 44.5 ms at the median (33–62, n=24).

## The machine while it ran

7.7 % of its CPU busy on average (12.8 % at p90, the run's own browser and both products included); the 1-minute load 0.64 on average, 1.92 at most, sampled every 5 s (n=676). The run took 56.5 min.
<!-- bench:end -->
