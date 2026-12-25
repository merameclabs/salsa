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
Run `2026-12-24T16:47:58Z`: Salsa `salsa 0.2.0` at `83bab6605662`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **178** / 259 | **166** / 204 | **348** / 382 | Salsa 14, level 1, Guacamole 3 |
| First picture, empty cache, ms | mobile | **7545** / 8288 | **5856** / 9067 | **6843** / 7380 | Salsa 5, level 1, Guacamole 0 |
| Key to picture, ms | broadband | 35.3 / 36.2 | **53.2** / 63.8 | **54.6** / 61 | Salsa 12, level 5, Guacamole 1 |
| Bandwidth down, idle, kbit/s | broadband | **0.799** / 3.68 | 5.17 / **1.74** | 5.58 / **1.97** | Salsa 4, level 0, Guacamole 2 |
| Bandwidth down, typing, kbit/s | broadband | **27.9** / 34.1 | 50.8 / **40.9** | 49.9 / **34.5** | Salsa 3, level 0, Guacamole 3 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.5** / 194 | **223** / 1790 | **225** / 914 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **279** / 563 | 358 / **290** | Salsa 2, level 0, Guacamole 2 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1868** / 15261 | **1673** / 12010 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 24.5 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **40** / 57 | **53** / 58 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.8 | **60.7** / 32 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1628 / **321** | **6813** / 10120 | Salsa 1, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **757** / 3397 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13221** / 17494 | **11712** / 17451 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **66.7** / 268 | **129** / 265 | **84.3** / 366 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **23.6** / 36.7 | **29.6** / 36.7 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **30.9** / 41 | **27.6** / 34.7 | Salsa 3, level 0, Guacamole 1 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **1109** / 1398 | **916** / 1398 | **916** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **18.9** / 1323 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **228** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 171, level 21, Guacamole leads 31, of 223 rows.**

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

- First picture, web client cached, VNC, `lan`: Guacamole 97.2 against Salsa 110 ms
- First picture, web client cached, RDP, `lan`: Guacamole 269 against Salsa 306 ms
- First picture, web client cached, VNC, `lossy-wifi`: Guacamole 312 against Salsa 341 ms
- Key to picture, SSH, `lan`: Guacamole 15.5 against Salsa 16.6 ms
- Bandwidth down, idle, VNC, `broadband`: Guacamole 1.74 against Salsa 5.17 kbit/s
- Bandwidth down, idle, RDP, `broadband`: Guacamole 1.97 against Salsa 5.58 kbit/s
- Bandwidth down, typing, VNC, `lan`: Guacamole 43 against Salsa 50.2 kbit/s
- Bandwidth down, typing, VNC, `broadband`: Guacamole 40.9 against Salsa 50.8 kbit/s
- Bandwidth down, typing, RDP, `broadband`: Guacamole 34.5 against Salsa 49.9 kbit/s
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 299 against Salsa 1051 kbit/s
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 290 against Salsa 358 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 41.1 against Salsa 60.8 kbit/s
- Bandwidth up, a window dragged, VNC, `broadband`: Guacamole 46.2 against Salsa 58.1 kbit/s
- Bandwidth up, a window dragged, RDP, `broadband`: Guacamole 37 against Salsa 47 kbit/s
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 321 against Salsa 1628 ms
- Server CPU, idle session, VNC, `lan`: Guacamole 0.663 against Salsa 0.828 % of a core
- Server CPU, idle session, RDP, `lan`: Guacamole 0.332 against Salsa 0.829 % of a core
- Server CPU, idle session, SSH, `broadband`: Guacamole 0.497 against Salsa 0.663 % of a core
- Server CPU, idle session, VNC, `broadband`: Guacamole 0.166 against Salsa 0.992 % of a core
- Server CPU, idle session, RDP, `broadband`: Guacamole 0.331 against Salsa 0.993 % of a core
- Server CPU, typing, VNC, `lan`: Guacamole 2.39 against Salsa 3.79 % of a core
- Server CPU, typing, VNC, `broadband`: Guacamole 1.59 against Salsa 3.78 % of a core
- Server CPU, typing, RDP, `broadband`: Guacamole 2.39 against Salsa 3.98 % of a core
- Server CPU, scrolling text, RDP, `broadband`: Guacamole 6.57 against Salsa 8.16 % of a core
- Server CPU, a window dragged, VNC, `lan`: Guacamole 11.8 against Salsa 12.9 % of a core
- Server CPU, a window dragged, VNC, `broadband`: Guacamole 8.95 against Salsa 14.1 % of a core
- Server CPU, a window dragged, RDP, `broadband`: Guacamole 10.7 against Salsa 18.7 % of a core
- Browser CPU, typing, VNC, `lan`: Guacamole 18.5 against Salsa 20.9 % of a core
- Browser CPU, typing, RDP, `lan`: Guacamole 18.5 against Salsa 23.5 % of a core
- Browser CPU, typing, VNC, `broadband`: Guacamole 19.5 against Salsa 20.9 % of a core
- Browser CPU, video in a window, RDP, `lan`: Guacamole 34.9 against Salsa 41.7 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 115 (108–132, n=5) | 187 (176–202, n=5) | Salsa |
| lan | VNC | 110 (98.6–112, n=5) | 97.2 (95.4–106, n=5) | Guacamole |
| lan | RDP | 306 (295–323, n=5) | 269 (261–285, n=5) | Guacamole |
| broadband | SSH | 178 (171–183, n=5) | 259 (254–264, n=5) | Salsa |
| broadband | VNC | 166 (163–181, n=5) | 204 (198–209, n=5) | Salsa |
| broadband | RDP | 348 (334–351, n=5) | 382 (371–388, n=5) | Salsa |
| transcontinental | SSH | 480 (476–487, n=5) | 685 (673–685, n=5) | Salsa |
| transcontinental | VNC | 470 (465–606, n=5) | 789 (779–809, n=5) | Salsa |
| transcontinental | RDP | 663 (648–666, n=5) | 1005 (990–1023, n=5) | Salsa |
| lossy-wifi | SSH | 279 (258–586, n=5) | 350 (341–413, n=5) | Salsa |
| lossy-wifi | VNC | 341 (264–544, n=5) | 312 (308–339, n=5) | Guacamole |
| lossy-wifi | RDP | 502 (430–791, n=5) | 522 (518–1614, n=5) | level |
| mobile | SSH | 782 (765–930, n=5) | 872 (853–917, n=5) | Salsa |
| mobile | VNC | 776 (705–988, n=5) | 1110 (1095–1189, n=5) | Salsa |
| mobile | RDP | 938 (904–1032, n=5) | 1261 (1198–1323, n=5) | Salsa |
| constrained | SSH | 864 (856–1093, n=5) | 1227 (1211–1240, n=5) | Salsa |
| constrained | VNC | 1340 (1321–1450, n=5) | 1867 (1832–1878, n=5) | Salsa |
| constrained | RDP | 1373 (1356–1392, n=5) | 1818 (1795–1827, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 151 (144–180, n=3) | 258 (246–260, n=3) | Salsa |
| lan | VNC | 165 (154–169, n=3) | 170 (168–182, n=3) | level |
| lan | RDP | 326 (325–341, n=3) | 363 (349–415, n=3) | Salsa |
| mobile | SSH | 7545 (5359–9731, n=2) | 8288 (6226–10349, n=2) | Salsa |
| mobile | VNC | 5856 (5025–6688, n=2) | 9067 (7588–10546, n=2) | Salsa |
| mobile | RDP | 6843 (5648–8039, n=2) | 7380 (6302–8458, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1265 (1264–1266, n=3) | 2196 (2196–2199, n=3) | Salsa |
| lan | VNC | 1143 (1142–1143, n=3) | 2185 (1601–2190, n=3) | Salsa |
| lan | RDP | 1257 (1257–1258, n=3) | 2201 (2201–2256, n=3) | Salsa |
| mobile | SSH | 1308 (1295–1320, n=2) | 2010 (1776–2244, n=2) | Salsa |
| mobile | VNC | 1193 (1191–1196, n=2) | 2315 (2306–2324, n=2) | Salsa |
| mobile | RDP | 1202 (1200–1204, n=2) | 2108 (2044–2173, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 24 (24–24, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 24 (24–24, n=3) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 28.5 (25–32, n=2) | Salsa |
| mobile | VNC | 24 (24–24, n=2) | 34 (34–34, n=2) | Salsa |
| mobile | RDP | 24 (24–24, n=2) | 28 (26–30, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1109 (1109–1109, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 916 (916–916, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 916 (916–916, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 1109 (1109–1109, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 916 (916–916, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 916 (916–916, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1175 (1175–1175, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1061 (1061–1061, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1061 (1061–1061, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1175 (1175–1175, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1061 (1061–1061, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1061 (1061–1061, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.6 (7.64–18.6, n=20) | 15.5 (10.3–33.1, n=20) | Guacamole |
| lan | VNC | 29.5 (24–33.1, n=20) | 39.5 (32.6–50.1, n=20) | Salsa |
| lan | RDP | 33.7 (23.8–37.8, n=20) | 37.5 (31.4–46.8, n=20) | Salsa |
| broadband | SSH | 35.3 (27.6–43.4, n=20) | 36.2 (29–41.2, n=20) | level |
| broadband | VNC | 53.2 (41.4–57.3, n=20) | 63.8 (49.7–72.3, n=20) | Salsa |
| broadband | RDP | 54.6 (43.7–59.3, n=20) | 61 (54.2–73.3, n=20) | Salsa |
| transcontinental | SSH | 13.1 (4.54–19.6, n=20) | 140 (134–145, n=20) | Salsa |
| transcontinental | VNC | 158 (144–163, n=10) | 168 (155–175, n=10) | Salsa |
| transcontinental | RDP | 156 (150–161, n=10) | 166 (154–171, n=10) | Salsa |
| lossy-wifi | SSH | 11.4 (4.99–18.6, n=20) | 60.4 (47.6–69.9, n=20) | Salsa |
| lossy-wifi | VNC | 71 (60.4–86.7, n=10) | 85.2 (78.2–102, n=10) | Salsa |
| lossy-wifi | RDP | 71 (65–87.5, n=10) | 83.3 (75.6–95.5, n=10) | Salsa |
| mobile | SSH | 10.7 (5.52–18.2, n=20) | 170 (148–200, n=20) | Salsa |
| mobile | VNC | 193 (169–216, n=10) | 188 (171–221, n=10) | level |
| mobile | RDP | 193 (171–204, n=10) | 188 (175–201, n=10) | level |
| constrained | SSH | 14.9 (6.74–19.7, n=20) | 267 (260–276, n=20) | Salsa |
| constrained | VNC | 286 (277–294, n=10) | 296 (291–301, n=10) | level |
| constrained | RDP | 282 (276–286, n=10) | 292 (286–301, n=10) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.712 | 3.9 | Salsa |
| lan | VNC | 0.85 | 1.74 | Salsa |
| lan | RDP | 1.39 | 1.95 | Salsa |
| broadband | SSH | 0.799 | 3.68 | Salsa |
| broadband | VNC | 5.17 | 1.74 | Guacamole |
| broadband | RDP | 5.58 | 1.97 | Guacamole |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.32 | 4.56 | Salsa |
| lan | VNC | 1.46 | 2.82 | Salsa |
| lan | RDP | 1.81 | 2.99 | Salsa |
| broadband | SSH | 1.4 | 4.26 | Salsa |
| broadband | VNC | 1.56 | 2.81 | Salsa |
| broadband | RDP | 1.77 | 2.95 | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.1 | 35.4 | Salsa |
| lan | VNC | 50.2 | 43 | Guacamole |
| lan | RDP | 27.7 | 34.9 | Salsa |
| broadband | SSH | 27.9 | 34.1 | Salsa |
| broadband | VNC | 50.8 | 40.9 | Guacamole |
| broadband | RDP | 49.9 | 34.5 | Guacamole |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.2 | 26.9 | Salsa |
| lan | VNC | 23 | 26.8 | Salsa |
| lan | RDP | 22.3 | 26.4 | Salsa |
| broadband | SSH | 22.6 | 26.7 | Salsa |
| broadband | VNC | 23.6 | 26.5 | Salsa |
| broadband | RDP | 22.5 | 26.7 | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54.1 | 194 | Salsa |
| lan | VNC | 250 | 1776 | Salsa |
| lan | RDP | 139 | 903 | Salsa |
| broadband | SSH | 54.5 | 194 | Salsa |
| broadband | VNC | 223 | 1790 | Salsa |
| broadband | RDP | 225 | 914 | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.7 | 42.2 | Salsa |
| lan | VNC | 12.4 | 63.4 | Salsa |
| lan | RDP | 21.6 | 35.5 | Salsa |
| broadband | SSH | 15.3 | 41.9 | Salsa |
| broadband | VNC | 12.4 | 64.2 | Salsa |
| broadband | RDP | 12 | 35.1 | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 246 | 763 | Salsa |
| lan | RDP | 1051 | 299 | Guacamole |
| broadband | VNC | 279 | 563 | Salsa |
| broadband | RDP | 358 | 290 | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 49.2 | 60.2 | Salsa |
| lan | RDP | 60.8 | 41.1 | Guacamole |
| broadband | VNC | 58.1 | 46.2 | Guacamole |
| broadband | RDP | 47 | 37 | Guacamole |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 2003 | 15266 | Salsa |
| lan | RDP | 1846 | 12093 | Salsa |
| broadband | VNC | 1868 | 15261 | Salsa |
| broadband | RDP | 1673 | 12010 | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.5 | 133 | Salsa |
| lan | RDP | 46 | 108 | Salsa |
| broadband | VNC | 24.5 | 171 | Salsa |
| broadband | RDP | 20.6 | 162 | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| lan | RDP | 25 (24.5–25, n=3) | 25 (24.5–25, n=3) | level |
| broadband | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| broadband | RDP | 25 (24.5–25, n=3) | 24.5 (24.5–25.5, n=3) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (25–25, n=3) | level |
| lossy-wifi | VNC | 28.5 (26–29.5, n=3) | 8 (7–9.5, n=3) | Salsa |
| lossy-wifi | RDP | 22.5 (21–25, n=3) | 9.5 (7–10, n=3) | Salsa |
| mobile | VNC | 14.5 (14.5–15, n=3) | 4 (2.5–4, n=3) | Salsa |
| mobile | RDP | 24.5 (24.5–25, n=3) | 4.5 (4–5, n=3) | Salsa |
| constrained | VNC | 29 (29–30, n=3) | 3 (2.5–3.5, n=3) | Salsa |
| constrained | RDP | 15.5 (12.5–23.5, n=3) | 2.5 (2–5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| lan | RDP | 50 (50–50, n=3) | 50 (50–50, n=3) | level |
| broadband | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| broadband | RDP | 50 (50–50, n=3) | 66.7 (66.7–66.7, n=3) | Salsa |
| transcontinental | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 83.3 (66.7–100, n=3) | 233 (217–317, n=3) | Salsa |
| lossy-wifi | RDP | 117 (66.7–133, n=3) | 167 (150–217, n=3) | Salsa |
| mobile | VNC | 100 (83.3–100, n=3) | 550 (317–650, n=3) | Salsa |
| mobile | RDP | 66.7 (66.7–66.7, n=3) | 433 (317–467, n=3) | Salsa |
| constrained | VNC | 83.3 (50–117, n=3) | 587 (400–796, n=3) | Salsa |
| constrained | RDP | 117 (100–417, n=3) | 517 (467–800, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24 (24–24, n=3) | 27 (27–43, n=3) | Salsa |
| lan | RDP | 38 (37–38, n=3) | 53 (53–53, n=3) | Salsa |
| broadband | VNC | 40 (40–40, n=3) | 57 (57–57, n=3) | Salsa |
| broadband | RDP | 53 (53–53, n=3) | 58 (58–58, n=3) | Salsa |
| transcontinental | VNC | 98 (98–98, n=3) | 109 (108–109, n=3) | Salsa |
| transcontinental | RDP | 105 (90–106, n=3) | 130 (130–130, n=3) | Salsa |
| lossy-wifi | VNC | 57 (57–57, n=3) | 208 (190–224, n=3) | Salsa |
| lossy-wifi | RDP | 59 (58–74, n=3) | 202 (169–218, n=3) | Salsa |
| mobile | VNC | 111 (111–112, n=3) | 1475 (1124–1608, n=3) | Salsa |
| mobile | RDP | 128 (112–128, n=3) | 587 (320–604, n=3) | Salsa |
| constrained | VNC | 159 (159–159, n=3) | 1184 (1001–1218, n=3) | Salsa |
| constrained | RDP | 178 (161–178, n=3) | 5046 (3196–5813, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.8 (56.8–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 32 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.977, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (1–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 0.985 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 51.2 (51.2–51.2, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.5 (46.5–46.5, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (100–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 83 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 332 (325–332, n=3) | – | – |
| lan | RDP | 338 (330–342, n=3) | – | – |
| constrained | VNC | 1628 (1173–2074, n=3) | 321 (320–10156, n=3) | Guacamole |
| constrained | RDP | 6813 (4702–6867, n=3) | 10120 | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 757 (649–765, n=3) | 3397 (3179–3651, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 11712 (11698–12693, n=3) | 17451 (17254–17705, n=3) | Salsa |
| broadband | SSH | 13221 | 17494 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 18.9 (18.9–28.4, n=3) | 1323 (1287–1325, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 228 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 28.7 | 233 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 66.7 | 268 | Salsa |
| lan | VNC | 129 | 265 | Salsa |
| lan | RDP | 84.3 | 366 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.332 | 0.332 | level |
| lan | VNC | 0.828 | 0.663 | Guacamole |
| lan | RDP | 0.829 | 0.332 | Guacamole |
| broadband | SSH | 0.663 | 0.497 | Guacamole |
| broadband | VNC | 0.992 | 0.166 | Guacamole |
| broadband | RDP | 0.993 | 0.331 | Guacamole |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.996 | 2.39 | Salsa |
| lan | VNC | 3.79 | 2.39 | Guacamole |
| lan | RDP | 1.39 | 2.19 | Salsa |
| broadband | SSH | 1.59 | 2.39 | Salsa |
| broadband | VNC | 3.78 | 1.59 | Guacamole |
| broadband | RDP | 3.98 | 2.39 | Guacamole |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.79 | 8.17 | Salsa |
| lan | VNC | 9.55 | 10.8 | Salsa |
| lan | RDP | 4.18 | 7.17 | Salsa |
| broadband | SSH | 1.59 | 6.97 | Salsa |
| broadband | VNC | 9.56 | 10.2 | Salsa |
| broadband | RDP | 8.16 | 6.57 | Guacamole |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 12.9 | 11.8 | Guacamole |
| lan | RDP | 10.1 | 10.1 | level |
| broadband | VNC | 14.1 | 8.95 | Guacamole |
| broadband | RDP | 18.7 | 10.7 | Guacamole |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.4 | 38.2 | Salsa |
| lan | RDP | 15.6 | 38.9 | Salsa |
| broadband | VNC | 23.6 | 36.7 | Salsa |
| broadband | RDP | 29.6 | 36.7 | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.9 | 15.1 | level |
| lan | VNC | 20.9 | 18.5 | Guacamole |
| lan | RDP | 23.5 | 18.5 | Guacamole |
| broadband | SSH | 16.1 | 18.7 | Salsa |
| broadband | VNC | 20.9 | 19.5 | Guacamole |
| broadband | RDP | 21.3 | 20.9 | level |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 31.1 | 40.2 | Salsa |
| lan | RDP | 41.7 | 34.9 | Guacamole |
| broadband | VNC | 30.9 | 41 | Salsa |
| broadband | RDP | 27.6 | 34.7 | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.5 | 11.9 | Salsa |
| lan | VNC | 6.23 | 12.2 | Salsa |
| lan | RDP | 4.67 | 13.2 | Salsa |
| broadband | SSH | 6.19 | 12.3 | Salsa |
| broadband | VNC | 4.67 | 12.7 | Salsa |
| broadband | RDP | 4.7 | 8.15 | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.27 | 8.68 | Salsa |
| lan | RDP | 5.48 | 9.44 | Salsa |
| broadband | VNC | 5.64 | 8.57 | Salsa |
| broadband | RDP | 5.82 | 9.39 | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 325 ms, 332 ms, 332 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 338 ms, 330 ms, 342 ms |
| constrained | VNC | Salsa | 3 of 3 | 1173 ms, 2074 ms, 1628 ms |
| constrained | VNC | Guacamole | 3 of 3 | 320 ms, 321 ms, 10156 ms |
| constrained | RDP | Guacamole | 1 of 3 | never (32 dB after 15 s), never (32 dB after 15 s), 10120 ms |
| constrained | RDP | Salsa | 3 of 3 | 4702 ms, 6813 ms, 6867 ms |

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
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.01M.08+av01.0.05M.08 (1); webtransport (won the race), v, av01.0.05M.08 (4) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 649 ms | yes | no |
| VNC | 5 s | Salsa | 765 ms | yes | no |
| VNC | 5 s | Salsa | 757 ms | yes | no |
| VNC | 20 s | Salsa | 12693 ms | yes | no |
| VNC | 20 s | Salsa | 11698 ms | yes | no |
| VNC | 20 s | Salsa | 11712 ms | yes | no |
| VNC | 5 s | Guacamole | 3179 ms | yes | no |
| VNC | 5 s | Guacamole | 3397 ms | yes | no |
| VNC | 5 s | Guacamole | 3651 ms | yes | no |
| VNC | 20 s | Guacamole | 17254 ms | no | no |
| VNC | 20 s | Guacamole | 17451 ms | no | no |
| VNC | 20 s | Guacamole | 17705 ms | no | no |
| SSH | 20 s | Guacamole | 17494 ms | no | no |
| SSH | 20 s | Salsa | 13221 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.09 ms | – | – | 0 % | yes |
| `broadband` | 20.3 ms | 50002 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 20002 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.6 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 46 ms at the median (27–67, n=24).

## The machine while it ran

8 % of its CPU busy on average (12.4 % at p90, the run's own browser and both products included); the 1-minute load 0.7 on average, 2.85 at most, sampled every 5 s (n=621). The run took 51.9 min.
<!-- bench:end -->
