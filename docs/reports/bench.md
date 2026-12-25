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
Run `2026-12-25T19:18:25Z`: Salsa `salsa 0.2.0` at `122b1f62dd04`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **179** / 258 | **158** / 198 | **324** / 378 | Salsa 16, level 0, Guacamole 2 |
| First picture, empty cache, ms | mobile | **3918** / 7804 | **3195** / 8424 | **3318** / 9021 | Salsa 5, level 1, Guacamole 0 |
| Key to picture, ms | broadband | 34 / 35.6 | **45.4** / 57.9 | **48.2** / 61.6 | Salsa 14, level 3, Guacamole 1 |
| Bandwidth down, idle, kbit/s | broadband | **0.992** / 3.65 | **0.76** / 1.9 | **0.829** / 1.85 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **27.8** / 34.4 | **33.9** / 40.9 | 33.9 / 34.1 | Salsa 5, level 1, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.8** / 195 | **252** / 1783 | **206** / 927 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **167** / 584 | **241** / 537 | Salsa 3, level 0, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **2112** / 15252 | **1616** / 12012 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 49 / **35** | **49** / 62 | Salsa 11, level 0, Guacamole 1 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.8 | **60.7** / 51.8 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 526 / **322** | 973 / **330** | Salsa 0, level 0, Guacamole 2 |
| Back after a 5 s outage, ms | broadband | – | **846** / 3528 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13206** / 17844 | **11792** / 17592 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **73.4** / 262 | **126** / 258 | **91.5** / 344 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **24.5** / 36.1 | **28.8** / 36.4 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **32.4** / 40.3 | **27** / 34.2 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **301** / 1398 | **269** / 1398 | **269** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **26.9** / 1259 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **228** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 185, level 18, Guacamole leads 20, of 223 rows.**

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

- First picture, web client cached, VNC, `lan`: Guacamole 106 against Salsa 112 ms
- First picture, web client cached, RDP, `lan`: Guacamole 265 against Salsa 298 ms
- Key to picture, SSH, `lan`: Guacamole 11.1 against Salsa 12.4 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 509 against Salsa 1877 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 46.4 against Salsa 81.8 kbit/s
- Bandwidth up, a window dragged, VNC, `broadband`: Guacamole 46.2 against Salsa 59.3 kbit/s
- Bandwidth up, a window dragged, RDP, `broadband`: Guacamole 48.4 against Salsa 53.1 kbit/s
- Motion: age of the frame shown, less the target's own delay, VNC, `broadband`: Guacamole 35 against Salsa 49 ms
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 322 against Salsa 526 ms
- Time to sharp (45 dB) after motion stops, RDP, `constrained`: Guacamole 330 against Salsa 973 ms
- Server CPU, idle session, RDP, `lan`: Guacamole 0.358 against Salsa 0.389 % of a core
- Server CPU, idle session, SSH, `broadband`: Guacamole 0.344 against Salsa 0.377 % of a core
- Server CPU, idle session, RDP, `broadband`: Guacamole 0.447 against Salsa 0.562 % of a core
- Server CPU, scrolling text, RDP, `broadband`: Guacamole 6.79 against Salsa 8.55 % of a core
- Server CPU, a window dragged, RDP, `lan`: Guacamole 17.1 against Salsa 20.2 % of a core
- Server CPU, a window dragged, VNC, `broadband`: Guacamole 10.2 against Salsa 14.6 % of a core
- Server CPU, a window dragged, RDP, `broadband`: Guacamole 18.5 against Salsa 27.3 % of a core
- Browser CPU, typing, SSH, `lan`: Guacamole 14.5 against Salsa 15.4 % of a core
- Browser CPU, typing, SSH, `broadband`: Guacamole 15.1 against Salsa 16.5 % of a core
- Browser CPU, typing, RDP, `broadband`: Guacamole 18.2 against Salsa 20 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 127 (116–130, n=5) | 194 (182–30245, n=5) | Salsa |
| lan | VNC | 112 (105–127, n=5) | 106 (87.3–110, n=5) | Guacamole |
| lan | RDP | 298 (297–308, n=5) | 265 (263–273, n=5) | Guacamole |
| broadband | SSH | 179 (177–199, n=5) | 258 (257–262, n=5) | Salsa |
| broadband | VNC | 158 (156–180, n=5) | 198 (176–201, n=5) | Salsa |
| broadband | RDP | 324 (318–342, n=5) | 378 (371–392, n=5) | Salsa |
| transcontinental | SSH | 480 (473–502, n=5) | 683 (657–695, n=5) | Salsa |
| transcontinental | VNC | 457 (455–471, n=5) | 794 (792–805, n=5) | Salsa |
| transcontinental | RDP | 646 (633–656, n=5) | 1008 (987–1025, n=5) | Salsa |
| lossy-wifi | SSH | 295 (262–582, n=5) | 364 (348–414, n=5) | Salsa |
| lossy-wifi | VNC | 300 (255–329, n=5) | 326 (298–360, n=5) | Salsa |
| lossy-wifi | RDP | 467 (455–791, n=5) | 524 (512–572, n=5) | Salsa |
| mobile | SSH | 781 (753–808, n=5) | 870 (862–911, n=5) | Salsa |
| mobile | VNC | 765 (711–925, n=5) | 1077 (1046–1234, n=5) | Salsa |
| mobile | RDP | 957 (879–1693, n=5) | 1282 (1209–1476, n=5) | Salsa |
| constrained | SSH | 873 (859–1104, n=5) | 1228 (1214–1236, n=5) | Salsa |
| constrained | VNC | 1528 (1523–1537, n=5) | 1877 (1863–1889, n=5) | Salsa |
| constrained | RDP | 1355 (1352–1607, n=5) | 1808 (1779–2029, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 165 (151–171, n=3) | 267 (265–269, n=3) | Salsa |
| lan | VNC | 169 (155–187, n=3) | 167 (164–206, n=3) | level |
| lan | RDP | 335 (330–335, n=3) | 361 (358–368, n=3) | Salsa |
| mobile | SSH | 3918 (3497–4339, n=2) | 7804 (6931–8677, n=2) | Salsa |
| mobile | VNC | 3195 (3127–3263, n=2) | 8424 (6689–10159, n=2) | Salsa |
| mobile | RDP | 3318 (3309–3327, n=2) | 9021 (8317–9725, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 367 (366–368, n=3) | 2196 (2196–2197, n=3) | Salsa |
| lan | VNC | 358 (357–362, n=3) | 2186 (1912–2261, n=3) | Salsa |
| lan | RDP | 475 (473–478, n=3) | 2201 (2200–2225, n=3) | Salsa |
| mobile | SSH | 384 (376–393, n=2) | 2058 (1847–2269, n=2) | Salsa |
| mobile | VNC | 396 (390–402, n=2) | 2313 (2305–2321, n=2) | Salsa |
| mobile | RDP | 401 (397–404, n=2) | 2306 (2288–2325, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 24 (24–24, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 24 (24–24, n=3) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 31 (30–32, n=2) | Salsa |
| mobile | VNC | 23.5 (23–24, n=2) | 34 (34–34, n=2) | Salsa |
| mobile | RDP | 24 (24–24, n=2) | 31.5 (29–34, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 301 (301–301, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 269 (269–269, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 269 (269–269, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 301 (301–301, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 269 (269–269, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 269 (269–269, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1176 (1176–1176, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1069 (1069–1069, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1069 (1069–1069, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1176 (1176–1176, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1069 (1069–1069, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1069 (1069–1069, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 12.4 (8.1–21.6, n=20) | 11.1 (8.23–21, n=20) | Guacamole |
| lan | VNC | 24.2 (16.2–32.4, n=20) | 41.3 (30.7–48.3, n=20) | Salsa |
| lan | RDP | 26.1 (16.6–29.7, n=20) | 36.9 (33.3–40.6, n=20) | Salsa |
| broadband | SSH | 34 (28.7–39.6, n=20) | 35.6 (29.7–41.4, n=20) | level |
| broadband | VNC | 45.4 (39.2–51.6, n=20) | 57.9 (51.5–71.3, n=20) | Salsa |
| broadband | RDP | 48.2 (40.7–55.8, n=20) | 61.6 (53.1–68.6, n=20) | Salsa |
| transcontinental | SSH | 10.9 (4.24–17.4, n=20) | 139 (133–149, n=20) | Salsa |
| transcontinental | VNC | 155 (146–158, n=10) | 168 (162–173, n=10) | Salsa |
| transcontinental | RDP | 152 (145–161, n=10) | 166 (158–169, n=10) | Salsa |
| lossy-wifi | SSH | 10.2 (4.58–18.2, n=20) | 60.1 (51.3–78.9, n=20) | Salsa |
| lossy-wifi | VNC | 67.8 (64.4–76.3, n=10) | 84.6 (67.3–95.6, n=10) | Salsa |
| lossy-wifi | RDP | 68.4 (58.1–79.1, n=10) | 79.3 (74.4–87.2, n=10) | Salsa |
| mobile | SSH | 10.8 (6.08–16.8, n=20) | 166 (145–207, n=20) | Salsa |
| mobile | VNC | 177 (162–201, n=10) | 195 (190–224, n=10) | Salsa |
| mobile | RDP | 186 (166–205, n=10) | 213 (174–228, n=10) | Salsa |
| constrained | SSH | 15.7 (6.27–18.6, n=20) | 270 (265–285, n=20) | Salsa |
| constrained | VNC | 280 (273–284, n=10) | 292 (283–295, n=10) | level |
| constrained | RDP | 282 (273–289, n=10) | 290 (283–299, n=10) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.992 (0.676–1.07, n=3) | 3.24 (3.06–3.6, n=3) | Salsa |
| lan | VNC | 0.813 (0.624–1.18, n=3) | 2.16 (1.79–2.18, n=3) | Salsa |
| lan | RDP | 0.829 (0.692–1.09, n=3) | 1.93 (1.74–2.31, n=3) | Salsa |
| broadband | SSH | 0.992 (0.677–1.07, n=3) | 3.65 (3.56–3.8, n=3) | Salsa |
| broadband | VNC | 0.76 (0.729–1.13, n=3) | 1.9 (1.84–2.3, n=3) | Salsa |
| broadband | RDP | 0.829 (0.692–1.33, n=3) | 1.85 (1.85–1.88, n=3) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.5 (1.28–1.53, n=3) | 4.32 (4.23–4.37, n=3) | Salsa |
| lan | VNC | 1.37 (1.23–1.69, n=3) | 3 (2.94–3.13, n=3) | Salsa |
| lan | RDP | 1.37 (1.28–1.58, n=3) | 2.95 (2.81–3.13, n=3) | Salsa |
| broadband | SSH | 1.5 (1.28–1.53, n=3) | 4.31 (4.22–4.32, n=3) | Salsa |
| broadband | VNC | 1.34 (1.31–1.63, n=3) | 3 (2.94–3.08, n=3) | Salsa |
| broadband | RDP | 1.37 (1.28–1.64, n=3) | 2.92 (2.9–2.94, n=3) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.8 | 35.1 | Salsa |
| lan | VNC | 33.8 | 42.8 | Salsa |
| lan | RDP | 28.1 | 35.8 | Salsa |
| broadband | SSH | 27.8 | 34.4 | Salsa |
| broadband | VNC | 33.9 | 40.9 | Salsa |
| broadband | RDP | 33.9 | 34.1 | level |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 | 26.8 | Salsa |
| lan | VNC | 21 | 26.8 | Salsa |
| lan | RDP | 22.7 | 26.8 | Salsa |
| broadband | SSH | 22.3 | 26.9 | Salsa |
| broadband | VNC | 21 | 26.7 | Salsa |
| broadband | RDP | 21.1 | 26.5 | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54.1 | 182 | Salsa |
| lan | VNC | 259 | 1769 | Salsa |
| lan | RDP | 222 | 910 | Salsa |
| broadband | SSH | 54.8 | 195 | Salsa |
| broadband | VNC | 252 | 1783 | Salsa |
| broadband | RDP | 206 | 927 | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.4 | 42.2 | Salsa |
| lan | VNC | 12.3 | 63.7 | Salsa |
| lan | RDP | 23.5 | 35.6 | Salsa |
| broadband | SSH | 15.6 | 42.2 | Salsa |
| broadband | VNC | 12.2 | 63.3 | Salsa |
| broadband | RDP | 12.2 | 36.1 | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 143 | 818 | Salsa |
| lan | RDP | 1877 | 509 | Guacamole |
| broadband | VNC | 167 | 584 | Salsa |
| broadband | RDP | 241 | 537 | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 44.4 | 60.7 | Salsa |
| lan | RDP | 81.8 | 46.4 | Guacamole |
| broadband | VNC | 59.3 | 46.2 | Guacamole |
| broadband | RDP | 53.1 | 48.4 | Guacamole |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 2001 | 15228 | Salsa |
| lan | RDP | 1845 | 12018 | Salsa |
| broadband | VNC | 2112 | 15252 | Salsa |
| broadband | RDP | 1616 | 12012 | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.5 | 144 | Salsa |
| lan | RDP | 48.1 | 111 | Salsa |
| broadband | VNC | 25 | 171 | Salsa |
| broadband | RDP | 20 | 163 | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| lan | RDP | 25 (24.5–25, n=3) | 24.5 (24.5–25, n=3) | level |
| broadband | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| broadband | RDP | 25 (24.5–25, n=3) | 25 (24.5–25.5, n=3) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (25–25, n=3) | level |
| lossy-wifi | VNC | 26 (18–27.5, n=3) | 6 (5.5–6, n=3) | Salsa |
| lossy-wifi | RDP | 23.5 (22.5–25.5, n=3) | 9 (7.5–9.5, n=3) | Salsa |
| mobile | VNC | 30 (22–30, n=3) | 5.5 (3–5.5, n=3) | Salsa |
| mobile | RDP | 20.5 (20–24, n=3) | 4.5 (4–5, n=3) | Salsa |
| constrained | VNC | 29 (27.5–29.5, n=3) | 4.5 (3–4.5, n=3) | Salsa |
| constrained | RDP | 13 (12–24, n=3) | 2.5 (2–6.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| lan | RDP | 50 (50–50, n=3) | 66.7 (50–66.7, n=3) | Salsa |
| broadband | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| broadband | RDP | 50 (50–50, n=3) | 50 (50–50, n=3) | level |
| transcontinental | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–50, n=3) | level |
| lossy-wifi | VNC | 100 (100–370, n=3) | 309 (300–517, n=3) | Salsa |
| lossy-wifi | RDP | 100 (100–117, n=3) | 217 (167–267, n=3) | Salsa |
| mobile | VNC | 66.7 (50–233, n=3) | 300 (283–400, n=3) | Salsa |
| mobile | RDP | 183 (122–183, n=3) | 333 (233–350, n=3) | Salsa |
| constrained | VNC | 100 (66.7–117, n=3) | 317 (283–933, n=3) | Salsa |
| constrained | RDP | 250 (66.7–417, n=3) | 550 (250–683, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 40 (40–40, n=3) | 43 (27–43, n=3) | Salsa |
| lan | RDP | 31 (30–31, n=3) | 48 (48–48, n=3) | Salsa |
| broadband | VNC | 49 (48–49, n=3) | 35 (35–35, n=3) | Guacamole |
| broadband | RDP | 49 (49–49, n=3) | 62 (62–62, n=3) | Salsa |
| transcontinental | VNC | 90 (90–90, n=3) | 123 (122–123, n=3) | Salsa |
| transcontinental | RDP | 93 (93–108, n=3) | 127 (127–127, n=3) | Salsa |
| lossy-wifi | VNC | 44 (44–44, n=3) | 468 (367–551, n=3) | Salsa |
| lossy-wifi | RDP | 76 (76–77, n=3) | 210 (193–210, n=3) | Salsa |
| mobile | VNC | 115 (98–115, n=3) | 1069 (635–1901, n=3) | Salsa |
| mobile | RDP | 126 (126–127, n=3) | 445 (295–445, n=3) | Salsa |
| constrained | VNC | 157 (157–174, n=3) | 1949 (750–2566, n=3) | Salsa |
| constrained | RDP | 174 (173–190, n=3) | 4499 (3183–5433, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.8 (51.4–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 51.8 (51.6–51.8, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.977 (0.977–0.977, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (1–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (1–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 51.2 (51.1–51.2, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 45.4 (45.4–45.4, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (100–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.9 (94.9–94.9, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 323 (311–329, n=3) | – | – |
| lan | RDP | 320 (309–322, n=3) | – | – |
| constrained | VNC | 526 (310–733, n=3) | 322 (315–328, n=3) | Guacamole |
| constrained | RDP | 973 (946–1598, n=3) | 330 (322–330, n=3) | Guacamole |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 846 (758–1616, n=3) | 3528 (3139–3785, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 11792 (11762–13117, n=3) | 17592 (17308–17665, n=3) | Salsa |
| broadband | SSH | 13206 | 17844 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 26.9 (26.5–29.2, n=3) | 1259 (1225–1341, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 228 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 32.7 | 217 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 73.4 | 262 | Salsa |
| lan | VNC | 126 | 258 | Salsa |
| lan | RDP | 91.5 | 344 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.288 (0.284–0.361, n=3) | 0.564 (0.49–0.59, n=3) | Salsa |
| lan | VNC | 0.342 (0.34–0.346, n=3) | 0.384 (0.371–0.443, n=3) | Salsa |
| lan | RDP | 0.389 (0.385–0.395, n=3) | 0.358 (0.337–0.368, n=3) | Guacamole |
| broadband | SSH | 0.377 (0.366–0.385, n=3) | 0.344 (0.344–0.474, n=3) | Guacamole |
| broadband | VNC | 0.396 (0.393–0.406, n=3) | 0.432 (0.424–0.554, n=3) | Salsa |
| broadband | RDP | 0.562 (0.554–0.643, n=3) | 0.447 (0.418–0.467, n=3) | Guacamole |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.07 | 2.5 | Salsa |
| lan | VNC | 1.62 | 2.09 | Salsa |
| lan | RDP | 1.58 | 2.16 | Salsa |
| broadband | SSH | 1.38 | 1.51 | Salsa |
| broadband | VNC | 1.75 | 1.81 | level |
| broadband | RDP | 1.79 | 1.94 | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.71 | 7.8 | Salsa |
| lan | VNC | 10 | 10.8 | Salsa |
| lan | RDP | 4.53 | 6.9 | Salsa |
| broadband | SSH | 1.67 | 6.24 | Salsa |
| broadband | VNC | 9.85 | 10 | level |
| broadband | RDP | 8.55 | 6.79 | Guacamole |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 11.8 | 13 | Salsa |
| lan | RDP | 20.2 | 17.1 | Guacamole |
| broadband | VNC | 14.6 | 10.2 | Guacamole |
| broadband | RDP | 27.3 | 18.5 | Guacamole |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.2 | 37.5 | Salsa |
| lan | RDP | 16.4 | 36.9 | Salsa |
| broadband | VNC | 24.5 | 36.1 | Salsa |
| broadband | RDP | 28.8 | 36.4 | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.4 | 14.5 | Guacamole |
| lan | VNC | 16 | 16.8 | Salsa |
| lan | RDP | 15.1 | 16.2 | Salsa |
| broadband | SSH | 16.5 | 15.1 | Guacamole |
| broadband | VNC | 19.4 | 18.8 | level |
| broadband | RDP | 20 | 18.2 | Guacamole |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 32 | 40.5 | Salsa |
| lan | RDP | 30.5 | 33.9 | Salsa |
| broadband | VNC | 32.4 | 40.3 | Salsa |
| broadband | RDP | 27 | 34.2 | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 5.42 | 8.41 | Salsa |
| lan | VNC | 4.79 | 7.98 | Salsa |
| lan | RDP | 4.87 | 8.19 | Salsa |
| broadband | SSH | 5.21 | 8.3 | Salsa |
| broadband | VNC | 4.78 | 7.9 | Salsa |
| broadband | RDP | 4.83 | 8.05 | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.52 | 8.54 | Salsa |
| lan | RDP | 5.71 | 9.89 | Salsa |
| broadband | VNC | 5.76 | 8.08 | Salsa |
| broadband | RDP | 5.76 | 9.66 | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 323 ms, 311 ms, 329 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 322 ms, 309 ms, 320 ms |
| constrained | VNC | Salsa | 3 of 3 | 733 ms, 526 ms, 310 ms |
| constrained | VNC | Guacamole | 3 of 3 | 328 ms, 322 ms, 315 ms |
| constrained | RDP | Guacamole | 3 of 3 | 330 ms, 322 ms, 330 ms |
| constrained | RDP | Salsa | 3 of 3 | 1598 ms, 946 ms, 973 ms |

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
| lossy-wifi | SSH | webtransport (won the race), –, – (4); wss (the app remembered a lost race: WSS alone), –, – (1) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 846 ms | yes | no |
| VNC | 5 s | Salsa | 758 ms | yes | no |
| VNC | 5 s | Salsa | 1616 ms | yes | no |
| VNC | 20 s | Salsa | 13117 ms | yes | no |
| VNC | 20 s | Salsa | 11762 ms | yes | no |
| VNC | 20 s | Salsa | 11792 ms | yes | no |
| VNC | 5 s | Guacamole | 3139 ms | yes | no |
| VNC | 5 s | Guacamole | 3528 ms | yes | no |
| VNC | 5 s | Guacamole | 3785 ms | yes | no |
| VNC | 20 s | Guacamole | 17308 ms | no | no |
| VNC | 20 s | Guacamole | 17592 ms | no | no |
| VNC | 20 s | Guacamole | 17665 ms | no | no |
| SSH | 20 s | Guacamole | 17844 ms | no | no |
| SSH | 20 s | Salsa | 13206 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.08 ms | – | – | 0 % | yes |
| `broadband` | 20.3 ms | 50002 kbit/s | 20002 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 20002 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.6 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 45 ms at the median (33–139, n=24).

## The machine while it ran

8 % of its CPU busy on average (13 % at p90, the run's own browser and both products included); the 1-minute load 0.61 on average, 1.71 at most, sampled every 5 s (n=673). The run took 56.2 min.
<!-- bench:end -->
