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
Run `2026-12-26T22:29:31Z`: Salsa `salsa 0.2.0` at `9ec94baa2585`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 2 cores, x86_64, Linux 7.0.0-1018-aws.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | 291 / 294 | 304 / **274** | **498** / 2716 | Salsa 13, level 2, Guacamole 3 |
| First picture, empty cache, ms | mobile | **3111** / 7084 | **3280** / 10174 | **3613** / 11306 | Salsa 4, level 2, Guacamole 0 |
| Key to picture, ms | broadband | **32.6** / 37.7 | **44.1** / 57.9 | **44.7** / 58.1 | Salsa 16, level 2, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.826** / 3.61 | **0.902** / 1.91 | **0.85** / 1.95 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **28.3** / 31.6 | **34.3** / 42.7 | **33.3** / 35.2 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.6** / 122 | **259** / 1613 | **193** / 928 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **189** / 652 | **250** / 449 | Salsa 3, level 0, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1916** / 14813 | **1600** / 12031 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 29.5 | 25 / 25 | Salsa 7, level 5, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **61** / 85 | **78** / 99 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.6 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1120 / **325** | **830** / 4236 | Salsa 1, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **1960** / 3504 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13121** / 17868 | **13120** / 17543 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **96.8** / 293 | **169** / 278 | **131** / 294 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **49.8** / 79 | **58.4** / 67.5 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **60.1** / 65.3 | 51.6 / 51.3 | Salsa 3, level 1, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **298** / 1398 | **274** / 1398 | **274** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **25.6** / 3493 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 193, level 20, Guacamole leads 10, of 223 rows.**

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

- First picture, web client cached, VNC, `lan`: Guacamole 236 against Salsa 276 ms
- First picture, web client cached, VNC, `broadband`: Guacamole 274 against Salsa 304 ms
- First picture, web client cached, VNC, `lossy-wifi`: Guacamole 402 against Salsa 431 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 449 against Salsa 2404 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.9 against Salsa 121 kbit/s
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 325 against Salsa 1120 ms
- Server CPU, idle session, RDP, `broadband`: Guacamole 0.193 against Salsa 0.208 % of a core
- Server CPU, a window dragged, RDP, `lan`: Guacamole 31.2 against Salsa 33 % of a core
- Server CPU, a window dragged, RDP, `broadband`: Guacamole 32.6 against Salsa 50.6 % of a core
- Browser CPU, typing, RDP, `lan`: Guacamole 18.2 against Salsa 19.6 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 274 (259–296, n=5) | 292 (271–30386, n=5) | Salsa |
| lan | VNC | 276 (266–288, n=5) | 236 (212–282, n=5) | Guacamole |
| lan | RDP | 462 (440–37036, n=5) | 2626 (2618–2636, n=5) | Salsa |
| broadband | SSH | 291 (276–309, n=5) | 294 (278–317, n=5) | level |
| broadband | VNC | 304 (269–327, n=5) | 274 (269–282, n=5) | Guacamole |
| broadband | RDP | 498 (480–517, n=5) | 2716 (2706–2750, n=5) | Salsa |
| transcontinental | SSH | 544 (536–559, n=5) | 694 (691–706, n=5) | Salsa |
| transcontinental | VNC | 582 (544–696, n=5) | 795 (788–796, n=5) | Salsa |
| transcontinental | RDP | 786 (756–797, n=5) | 3297 (3293–3309, n=5) | Salsa |
| lossy-wifi | SSH | 357 (336–467, n=5) | 364 (358–681, n=5) | level |
| lossy-wifi | VNC | 431 (390–799, n=5) | 402 (392–694, n=5) | Guacamole |
| lossy-wifi | RDP | 598 (563–850, n=5) | 2921 (2827–3119, n=5) | Salsa |
| mobile | SSH | 689 (670–997, n=5) | 886 (862–891, n=5) | Salsa |
| mobile | VNC | 755 (706–915, n=5) | 1120 (1072–1283, n=5) | Salsa |
| mobile | RDP | 911 (870–1036, n=5) | 3530 (3468–4356, n=5) | Salsa |
| constrained | SSH | 934 (928–1177, n=5) | 1211 (1206–1220, n=5) | Salsa |
| constrained | VNC | 1325 (1319–1329, n=5) | 1853 (1842–1872, n=5) | Salsa |
| constrained | RDP | 1512 (1476–1769, n=5) | 4092 (4086–4100, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 703 (655–770, n=3) | 684 (603–705, n=3) | level |
| lan | VNC | 601 (518–684, n=3) | 590 (557–608, n=3) | level |
| lan | RDP | 803 (779–839, n=3) | 3037 (3001–3043, n=3) | Salsa |
| mobile | SSH | 3111 (2529–3694, n=2) | 7084 (4915–9253, n=2) | Salsa |
| mobile | VNC | 3280 (3030–3530, n=2) | 10174 (8715–11632, n=2) | Salsa |
| mobile | RDP | 3613 (3543–3683, n=2) | 11306 (8603–14009, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 360 (359–362, n=3) | 2183 (2182–2185, n=3) | Salsa |
| lan | VNC | 369 (364–382, n=3) | 2185 (2185–2224, n=3) | Salsa |
| lan | RDP | 476 (473–476, n=3) | 2216 (2199–2216, n=3) | Salsa |
| mobile | SSH | 374 (372–375, n=2) | 1863 (1767–1959, n=2) | Salsa |
| mobile | VNC | 399 (397–401, n=2) | 1968 (1749–2187, n=2) | Salsa |
| mobile | RDP | 406 (405–406, n=2) | 2177 (2063–2292, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 17.5 (17–18, n=2) | 31 (31–31, n=2) | Salsa |
| mobile | VNC | 21 (21–21, n=2) | 30.5 (30–31, n=2) | Salsa |
| mobile | RDP | 21 (21–21, n=2) | 33 (31–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 298 (298–319, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 274 (274–275, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 274 (274–294, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 298 (298–298, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 274 (274–274, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 274 (274–274, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1167 (1167–1167, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1075 (1075–1075, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1075 (1075–1075, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1167 (1167–1167, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1075 (1075–1075, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1075 (1075–1075, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 17.9 (7.07–24.5, n=20) | 19.7 (11.3–34.9, n=20) | Salsa |
| lan | VNC | 24.5 (20.3–28.1, n=20) | 43.4 (31.7–55, n=20) | Salsa |
| lan | RDP | 24.3 (16.3–30.3, n=20) | 37.7 (29.3–42.4, n=20) | Salsa |
| broadband | SSH | 32.6 (28.4–44.2, n=20) | 37.7 (27.1–53.4, n=20) | Salsa |
| broadband | VNC | 44.1 (35.9–50.7, n=20) | 57.9 (49.8–65.6, n=20) | Salsa |
| broadband | RDP | 44.7 (37.7–50.9, n=20) | 58.1 (52.1–67, n=20) | Salsa |
| transcontinental | SSH | 14.7 (7.49–24, n=20) | 135 (130–142, n=20) | Salsa |
| transcontinental | VNC | 146 (140–151, n=10) | 155 (150–163, n=10) | Salsa |
| transcontinental | RDP | 147 (141–151, n=10) | 157 (152–163, n=10) | Salsa |
| lossy-wifi | SSH | 14.9 (6.6–19.9, n=20) | 54.1 (48.6–63, n=20) | Salsa |
| lossy-wifi | VNC | 60 (57.1–65, n=10) | 81.4 (67.4–96.4, n=10) | Salsa |
| lossy-wifi | RDP | 62.8 (58.1–74.7, n=10) | 76.1 (71.5–83.1, n=10) | Salsa |
| mobile | SSH | 9.46 (6.38–18, n=20) | 177 (153–192, n=20) | Salsa |
| mobile | VNC | 178 (170–345, n=10) | 183 (166–204, n=10) | level |
| mobile | RDP | 175 (165–197, n=10) | 193 (170–210, n=10) | Salsa |
| constrained | SSH | 13.4 (7.93–18.9, n=20) | 264 (256–272, n=20) | Salsa |
| constrained | VNC | 276 (269–279, n=10) | 290 (282–300, n=10) | Salsa |
| constrained | RDP | 274 (266–280, n=10) | 282 (278–289, n=10) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.616–0.813, n=6) | 3.61 (3.49–3.68, n=6) | Salsa |
| lan | VNC | 1.02 (0.624–1.13, n=6) | 1.87 (1.74–1.87, n=6) | Salsa |
| lan | RDP | 0.918 (0.692–1.2, n=6) | 1.85 (1.73–1.97, n=6) | Salsa |
| broadband | SSH | 0.826 (0.669–0.944, n=6) | 3.61 (3.49–3.73, n=6) | Salsa |
| broadband | VNC | 0.902 (0.624–1.13, n=6) | 1.91 (1.78–1.97, n=6) | Salsa |
| broadband | RDP | 0.85 (0.692–1.37, n=6) | 1.95 (1.79–1.97, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.22–1.37, n=6) | 4.26 (4.16–4.3, n=6) | Salsa |
| lan | VNC | 1.49 (1.23–1.63, n=6) | 2.94 (2.88–2.94, n=6) | Salsa |
| lan | RDP | 1.46 (1.28–1.63, n=6) | 2.93 (2.85–3.01, n=6) | Salsa |
| broadband | SSH | 1.43 (1.28–1.56, n=6) | 4.29 (4.16–4.35, n=6) | Salsa |
| broadband | VNC | 1.46 (1.23–1.63, n=6) | 2.93 (2.85–3.01, n=6) | Salsa |
| broadband | RDP | 1.39 (1.28–1.63, n=6) | 2.98 (2.86–3.01, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (15–15, n=3) | 29.9 (29–30.9, n=3) | Salsa |
| lan | VNC | 33.2 (33.2–33.2, n=3) | 42.4 (41.7–42.6, n=3) | Salsa |
| lan | RDP | 27.9 (27.3–28.6, n=3) | 35.8 (35.4–35.8, n=3) | Salsa |
| broadband | SSH | 28.3 (27.4–28.9, n=3) | 31.6 (30.8–31.9, n=3) | Salsa |
| broadband | VNC | 34.3 (34.1–34.6, n=3) | 42.7 (42.3–42.8, n=3) | Salsa |
| broadband | RDP | 33.3 (33.2–33.9, n=3) | 35.2 (34.9–36, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.8 (15.7–16, n=3) | 27 (26.7–27.1, n=3) | Salsa |
| lan | VNC | 20.6 (20.6–20.6, n=3) | 26.8 (26.7–26.9, n=3) | Salsa |
| lan | RDP | 22.3 (21.9–22.5, n=3) | 26.7 (26.5–26.9, n=3) | Salsa |
| broadband | SSH | 23.2 (22.4–23.4, n=3) | 26.8 (26.4–28, n=3) | Salsa |
| broadband | VNC | 21.4 (21.2–21.5, n=3) | 27.2 (26.7–27.3, n=3) | Salsa |
| broadband | RDP | 20.9 (19.7–20.9, n=3) | 26.6 (26.2–27, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54 (54–54.4, n=3) | 120 (112–121, n=3) | Salsa |
| lan | VNC | 257 (255–264, n=3) | 1628 (1621–1630, n=3) | Salsa |
| lan | RDP | 139 (138–141, n=3) | 930 (926–932, n=3) | Salsa |
| broadband | SSH | 54.6 (54.3–54.8, n=3) | 122 (122–125, n=3) | Salsa |
| broadband | VNC | 259 (249–271, n=3) | 1613 (1605–1613, n=3) | Salsa |
| broadband | RDP | 193 (189–204, n=3) | 928 (926–928, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.7 (15.5–15.8, n=3) | 40.4 (40.3–41.3, n=3) | Salsa |
| lan | VNC | 12.4 (12.3–12.8, n=3) | 58.5 (58.3–58.8, n=3) | Salsa |
| lan | RDP | 25.6 (24.1–26.5, n=3) | 35.6 (35.5–36, n=3) | Salsa |
| broadband | SSH | 15.5 (15.3–15.6, n=3) | 41.7 (40.8–41.8, n=3) | Salsa |
| broadband | VNC | 12.4 (12.2–12.7, n=3) | 57.7 (57.5–58.1, n=3) | Salsa |
| broadband | RDP | 12.6 (12.5–12.7, n=3) | 36.1 (35.6–36.2, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 188 (181–190, n=3) | 659 (655–660, n=3) | Salsa |
| lan | RDP | 2404 (2328–2468, n=3) | 449 (442–467, n=3) | Guacamole |
| broadband | VNC | 189 (189–194, n=3) | 652 (651–652, n=3) | Salsa |
| broadband | RDP | 250 (241–264, n=3) | 449 (442–455, n=3) | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 62.4 (62.1–62.9, n=3) | 67.3 (67.3–68, n=3) | Salsa |
| lan | RDP | 121 (119–127, n=3) | 54.9 (54.5–55.9, n=3) | Guacamole |
| broadband | VNC | 56.6 (56.5–57.1, n=3) | 67 (66.7–67.3, n=3) | Salsa |
| broadband | RDP | 52 (51.9–52.3, n=3) | 54.3 (53.6–54.4, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1946 (1924–2029, n=3) | 15048 (14802–15147, n=3) | Salsa |
| lan | RDP | 1888 (1877–1897, n=3) | 12066 (12036–12080, n=3) | Salsa |
| broadband | VNC | 1916 (1904–1987, n=3) | 14813 (14666–15016, n=3) | Salsa |
| broadband | RDP | 1600 (1500–1612, n=3) | 12031 (11948–12038, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.9 (24.7–25.1, n=3) | 168 (164–172, n=3) | Salsa |
| lan | RDP | 62.1 (61.9–62.3, n=3) | 142 (141–144, n=3) | Salsa |
| broadband | VNC | 24.7 (24.7–24.9, n=3) | 152 (151–157, n=3) | Salsa |
| broadband | RDP | 20.8 (20.1–20.8, n=3) | 113 (112–113, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 29.5 (29–30, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (25–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 29.5 (29–30, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| transcontinental | VNC | 30 (29.5–30.5, n=3) | 27 (26.5–27, n=3) | Salsa |
| transcontinental | RDP | 25 (25–25, n=3) | 25 (24.5–25.5, n=3) | level |
| lossy-wifi | VNC | 27 (27–27.5, n=3) | 8.5 (7.5–9, n=3) | Salsa |
| lossy-wifi | RDP | 22.5 (22–24.5, n=3) | 8 (7–10, n=3) | Salsa |
| mobile | VNC | 23 (22–25.5, n=3) | 5 (4.5–5, n=3) | Salsa |
| mobile | RDP | 21.5 (20–24.5, n=3) | 4.5 (4.5–4.5, n=3) | Salsa |
| constrained | VNC | 28.5 (26–30, n=3) | 3.5 (2.5–5, n=3) | Salsa |
| constrained | RDP | 25 (23–25, n=3) | 2.5 (2–4.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 50 (33.3–50, n=9) | 50 (50–66.7, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | VNC | 50 (33.3–66.7, n=9) | 50 (50–66.7, n=9) | level |
| broadband | RDP | 50 (50–66.7, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| transcontinental | VNC | 50 (33.3–50, n=3) | 66.7 (66.7–66.7, n=3) | Salsa |
| transcontinental | RDP | 66.7 (50–66.7, n=3) | 66.7 (66.7–66.7, n=3) | level |
| lossy-wifi | VNC | 117 (100–117, n=3) | 233 (183–233, n=3) | Salsa |
| lossy-wifi | RDP | 100 (100–167, n=3) | 300 (200–300, n=3) | Salsa |
| mobile | VNC | 267 (83.3–283, n=3) | 350 (267–433, n=3) | Salsa |
| mobile | RDP | 250 (83.3–267, n=3) | 367 (300–400, n=3) | Salsa |
| constrained | VNC | 133 (100–150, n=3) | 417 (350–750, n=3) | Salsa |
| constrained | RDP | 117 (83.3–133, n=3) | 517 (483–733, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 47 (45–56, n=9) | 80 (79–86, n=9) | Salsa |
| lan | RDP | 30 (27–53, n=9) | 79 (78–81, n=9) | Salsa |
| broadband | VNC | 61 (59–70, n=9) | 85 (82–99, n=9) | Salsa |
| broadband | RDP | 78 (76–87, n=9) | 99 (92–101, n=9) | Salsa |
| transcontinental | VNC | 112 (112–112, n=3) | 158 (151–158, n=3) | Salsa |
| transcontinental | RDP | 124 (124–124, n=3) | 170 (156–170, n=3) | Salsa |
| lossy-wifi | VNC | 59 (59–60, n=3) | 177 (160–244, n=3) | Salsa |
| lossy-wifi | RDP | 90 (89–90, n=3) | 273 (173–273, n=3) | Salsa |
| mobile | VNC | 126 (110–127, n=3) | 770 (754–954, n=3) | Salsa |
| mobile | RDP | 147 (147–161, n=3) | 526 (510–1011, n=3) | Salsa |
| constrained | VNC | 188 (172–204, n=3) | 762 (646–2362, n=3) | Salsa |
| constrained | RDP | 204 (204–204, n=3) | 5067 (3268–5734, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 27 (27–27.1, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.6 (50.1–56.6, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.975–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.975–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (1–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.6 (48.1–48.6, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46 (45.8–46.1, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (99.7–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 333 (327–358, n=3) | – | – |
| lan | RDP | 334 (333–337, n=3) | – | – |
| constrained | VNC | 1120 (884–1470, n=3) | 325 (319–13497, n=3) | Guacamole |
| constrained | RDP | 830 (816–881, n=3) | 4236 (320–8152, n=2) | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 1960 (592–3943, n=3) | 3504 (3351–3688, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13120 (12952–13181, n=3) | 17543 (17313–17811, n=3) | Salsa |
| broadband | SSH | 13121 | 17868 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 25.6 (22.1–25.9, n=3) | 3493 (3459–3631, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 53 | 242 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 96.8 | 293 | Salsa |
| lan | VNC | 169 | 278 | Salsa |
| lan | RDP | 131 | 294 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.184 (0.175–0.189, n=6) | 0.346 (0.302–0.423, n=6) | Salsa |
| lan | VNC | 0.182 (0.149–0.241, n=6) | 0.203 (0.18–0.234, n=6) | Salsa |
| lan | RDP | 0.198 (0.166–0.204, n=6) | 0.194 (0.172–0.213, n=6) | level |
| broadband | SSH | 0.195 (0.178–0.2, n=6) | 0.252 (0.238–0.263, n=6) | Salsa |
| broadband | VNC | 0.167 (0.149–0.175, n=6) | 0.184 (0.144–0.192, n=6) | Salsa |
| broadband | RDP | 0.208 (0.19–0.22, n=6) | 0.193 (0.175–0.21, n=6) | Guacamole |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.99 (0.88–1.01, n=3) | 2.97 (1.82–3.03, n=3) | Salsa |
| lan | VNC | 1.18 (1.16–1.26, n=3) | 2.6 (1.98–2.97, n=3) | Salsa |
| lan | RDP | 1.59 (1.51–1.61, n=3) | 2.25 (2.23–2.59, n=3) | Salsa |
| broadband | SSH | 1.21 (1.02–1.22, n=3) | 1.44 (1.1–1.89, n=3) | Salsa |
| broadband | VNC | 1.27 (1.27–1.36, n=3) | 2.19 (2–2.29, n=3) | Salsa |
| broadband | RDP | 1.73 (1.51–1.75, n=3) | 2.58 (2.32–2.78, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 2.25 (2.1–2.26, n=3) | 25.6 (24.8–26.2, n=3) | Salsa |
| lan | VNC | 10.9 (10.8–11.3, n=3) | 20.7 (19.6–20.7, n=3) | Salsa |
| lan | RDP | 5.21 (5.06–5.49, n=3) | 11.6 (11.6–12, n=3) | Salsa |
| broadband | SSH | 2.31 (1.97–2.44, n=3) | 23.3 (23.1–24.6, n=3) | Salsa |
| broadband | VNC | 11.2 (11.1–12.8, n=3) | 19.7 (19.5–20, n=3) | Salsa |
| broadband | RDP | 11.6 (10.5–11.9, n=3) | 12.7 (11.8–12.9, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 26.3 (26.2–27.1, n=3) | 31.6 (30.7–33.5, n=3) | Salsa |
| lan | RDP | 33 (32.6–34, n=3) | 31.2 (30–31.3, n=3) | Guacamole |
| broadband | VNC | 29 (28–29.6, n=3) | 34.6 (33.9–34.6, n=3) | Salsa |
| broadband | RDP | 50.6 (47.3–50.6, n=3) | 32.6 (31.4–32.8, n=3) | Guacamole |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 43.6 (43.6–47.2, n=3) | 80.5 (80.2–80.6, n=3) | Salsa |
| lan | RDP | 23.2 (23.2–23.7, n=3) | 66.6 (66.5–68.5, n=3) | Salsa |
| broadband | VNC | 49.8 (49.1–50, n=3) | 79 (78.3–79.4, n=3) | Salsa |
| broadband | RDP | 58.4 (57.8–58.8, n=3) | 67.5 (67.2–68.9, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 19.6 (18.6–20.7, n=3) | 19.9 (19.6–20.2, n=3) | level |
| lan | VNC | 17.1 (16–18.1, n=3) | 18.8 (18.5–19.2, n=3) | Salsa |
| lan | RDP | 19.6 (18.6–20, n=3) | 18.2 (18.2–19.7, n=3) | Guacamole |
| broadband | SSH | 21 (18.8–21.2, n=3) | 21.4 (17.6–22.5, n=3) | level |
| broadband | VNC | 18.2 (17.8–18.3, n=3) | 19.7 (17.2–20, n=3) | Salsa |
| broadband | RDP | 19.8 (18.7–20.2, n=3) | 19.9 (17.9–21, n=3) | level |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 52.8 (51.8–54.4, n=3) | 62.2 (61.6–62.8, n=3) | Salsa |
| lan | RDP | 37.1 (36.8–38, n=3) | 48 (47.8–50.6, n=3) | Salsa |
| broadband | VNC | 60.1 (59.8–61.1, n=3) | 65.3 (64.8–65.5, n=3) | Salsa |
| broadband | RDP | 51.6 (51.3–52, n=3) | 51.3 (49.7–53.3, n=3) | level |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.2 (6.18–6.53, n=3) | 8.14 (8.08–8.27, n=3) | Salsa |
| lan | VNC | 4.97 (4.97–5.04, n=3) | 8.36 (8.13–8.4, n=3) | Salsa |
| lan | RDP | 5.03 (5.01–5.08, n=3) | 8.24 (8.12–8.96, n=3) | Salsa |
| broadband | SSH | 6.21 (6.2–6.29, n=3) | 8.24 (8.09–11.8, n=3) | Salsa |
| broadband | VNC | 4.98 (4.96–5.03, n=3) | 8.52 (8.32–8.67, n=3) | Salsa |
| broadband | RDP | 5.06 (5.04–5.07, n=3) | 8.24 (8.12–8.99, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.6 (5.59–5.65, n=3) | 8.78 (8.35–9.14, n=3) | Salsa |
| lan | RDP | 5.83 (5.81–5.87, n=3) | 9.4 (8.77–10.1, n=3) | Salsa |
| broadband | VNC | 5.6 (5.59–5.68, n=3) | 8.43 (8.41–8.91, n=3) | Salsa |
| broadband | RDP | 5.6 (5.58–6.09, n=3) | 9.34 (9.27–10, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 358 ms, 327 ms, 333 ms |
| lan | VNC | Guacamole | 0 of 3 | never (27 dB after 6 s), never (27 dB after 6 s), never (27.1 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 337 ms, 333 ms, 334 ms |
| constrained | VNC | Salsa | 3 of 3 | 1470 ms, 1120 ms, 884 ms |
| constrained | VNC | Guacamole | 3 of 3 | 325 ms, 13497 ms, 319 ms |
| constrained | RDP | Guacamole | 2 of 3 | 320 ms, never (32 dB after 15 s), 8152 ms |
| constrained | RDP | Salsa | 3 of 3 | 881 ms, 830 ms, 816 ms |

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
| broadband | RDP | webtransport (won the race), v, av01.0.05M.08 (7) |
| transcontinental | SSH | webtransport (won the race), –, – (5) |
| transcontinental | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| transcontinental | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | SSH | webtransport (won the race), –, – (4); wss (the app remembered a lost race: WSS alone), –, – (1) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (1); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (4) |
| lossy-wifi | RDP | wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (5) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 1960 ms | yes | no |
| VNC | 5 s | Salsa | 592 ms | yes | no |
| VNC | 5 s | Salsa | 3943 ms | yes | no |
| VNC | 20 s | Salsa | 12952 ms | yes | no |
| VNC | 20 s | Salsa | 13181 ms | yes | no |
| VNC | 20 s | Salsa | 13120 ms | yes | no |
| VNC | 5 s | Guacamole | 3351 ms | yes | no |
| VNC | 5 s | Guacamole | 3504 ms | yes | no |
| VNC | 5 s | Guacamole | 3688 ms | yes | no |
| VNC | 20 s | Guacamole | 17313 ms | no | no |
| VNC | 20 s | Guacamole | 17543 ms | no | no |
| VNC | 20 s | Guacamole | 17811 ms | no | no |
| SSH | 20 s | Guacamole | 17868 ms | no | no |
| SSH | 20 s | Salsa | 13121 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.08 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 10004 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 29 ms at the median (14–47, n=40).

## The machine while it ran

28.7 % of its CPU busy on average (64.4 % at p90, the run's own browser and both products included); the 1-minute load 1.22 on average, 3.5 at most, sampled every 5 s (n=1091). The run took 91.1 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
