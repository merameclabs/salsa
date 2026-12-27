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
Run `2026-12-27T18:41:40Z`: Salsa `salsa 0.2.0` at `537061ad402a`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **159** / 251 | **144** / 208 | **328** / 385 | Salsa 17, level 1, Guacamole 0 |
| First picture, empty cache, ms | mobile | **4398** / 9463 | **2831** / 8318 | **3129** / 10785 | Salsa 6, level 0, Guacamole 0 |
| Key to picture, ms | broadband | 37.9 / **32** | **53.8** / 62.4 | **44.6** / 60.8 | Salsa 17, level 0, Guacamole 1 |
| Bandwidth down, idle, kbit/s | broadband | **0.862** / 3.63 | **0.935** / 1.96 | **0.862** / 1.92 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **24.3** / 32.8 | **33.7** / 41.8 | **27.7** / 34.9 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.2** / 195 | **252** / 1783 | **96.6** / 925 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **183** / 902 | **456** / 533 | Salsa 4, level 0, Guacamole 0 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **2012** / 15239 | **645** / 12093 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **39** / 45 | **37** / 67 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 31.3 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | **1240** / 1454 | **1460** / 1574 | Salsa 2, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **720** / 3458 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13190** / 17546 | **12803** / 17530 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **76** / 271 | **132** / 318 | **98** / 470 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **22.7** / 36.6 | **12.3** / 37.5 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **27.5** / 40.3 | **24.7** / 35.1 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **299** / 1398 | **276** / 1398 | **276** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **33.3** / 1218 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **229** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 209, level 12, Guacamole leads 2, of 223 rows.**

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

- Key to picture, SSH, `broadband`: Guacamole 32 against Salsa 37.9 ms
- Server CPU, typing, SSH, `broadband`: Guacamole 2.48 against Salsa 2.58 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 117 (111–136, n=5) | 182 (180–30250, n=5) | Salsa |
| lan | VNC | 91 (86.6–95.2, n=5) | 97.8 (70.5–107, n=5) | Salsa |
| lan | RDP | 263 (251–275, n=5) | 270 (254–279, n=5) | level |
| broadband | SSH | 159 (156–165, n=5) | 251 (246–256, n=5) | Salsa |
| broadband | VNC | 144 (135–153, n=5) | 208 (202–213, n=5) | Salsa |
| broadband | RDP | 328 (325–337, n=5) | 385 (382–394, n=5) | Salsa |
| transcontinental | SSH | 461 (450–468, n=5) | 688 (685–697, n=5) | Salsa |
| transcontinental | VNC | 438 (435–453, n=5) | 796 (795–809, n=5) | Salsa |
| transcontinental | RDP | 642 (630–644, n=5) | 1014 (997–1019, n=5) | Salsa |
| lossy-wifi | SSH | 231 (226–535, n=5) | 414 (346–1428, n=5) | Salsa |
| lossy-wifi | VNC | 233 (212–824, n=5) | 333 (303–371, n=5) | Salsa |
| lossy-wifi | RDP | 404 (385–486, n=5) | 524 (512–859, n=5) | Salsa |
| mobile | SSH | 582 (570–619, n=5) | 884 (863–897, n=5) | Salsa |
| mobile | VNC | 610 (552–686, n=5) | 1124 (1097–1187, n=5) | Salsa |
| mobile | RDP | 792 (755–993, n=5) | 1281 (1203–1472, n=5) | Salsa |
| constrained | SSH | 857 (848–870, n=5) | 1234 (1225–1250, n=5) | Salsa |
| constrained | VNC | 1424 (1415–1438, n=5) | 1876 (1833–1888, n=5) | Salsa |
| constrained | RDP | 1481 (1477–1507, n=5) | 1822 (1807–1835, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 146 (141–162, n=3) | 264 (251–265, n=3) | Salsa |
| lan | VNC | 138 (121–146, n=3) | 168 (164–175, n=3) | Salsa |
| lan | RDP | 300 (296–305, n=3) | 358 (342–362, n=3) | Salsa |
| mobile | SSH | 4398 (3739–5058, n=2) | 9463 (8759–10166, n=2) | Salsa |
| mobile | VNC | 2831 (2596–3066, n=2) | 8318 (6793–9843, n=2) | Salsa |
| mobile | RDP | 3129 (2979–3278, n=2) | 10785 (8760–12810, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 366 (363–367, n=3) | 2196 (2196–2198, n=3) | Salsa |
| lan | VNC | 436 (435–439, n=3) | 2191 (2185–2192, n=3) | Salsa |
| lan | RDP | 374 (374–476, n=3) | 2202 (2202–2214, n=3) | Salsa |
| mobile | SSH | 391 (376–406, n=2) | 2160 (2062–2258, n=2) | Salsa |
| mobile | VNC | 397 (372–422, n=2) | 2310 (2287–2333, n=2) | Salsa |
| mobile | RDP | 453 (444–461, n=2) | 2304 (2296–2312, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 17 (17–17, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 17 (17–17, n=2) | 31.5 (31–32, n=2) | Salsa |
| mobile | VNC | 22.5 (22–23, n=2) | 34 (34–34, n=2) | Salsa |
| mobile | RDP | 23 (23–23, n=2) | 34 (34–34, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 299 (299–299, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 276 (276–276, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 276 (276–276, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 299 (299–299, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1172 (1172–1172, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1099 (1099–1099, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1099 (1099–1099, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1172 (1172–1172, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1099 (1099–1099, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1099 (1099–1099, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14 (8.52–22.3, n=20) | 16.3 (9.46–37, n=20) | Salsa |
| lan | VNC | 24.2 (20.1–33.4, n=20) | 40.1 (33.9–47.5, n=20) | Salsa |
| lan | RDP | 26.7 (20.3–32, n=20) | 44.8 (34.2–53.7, n=20) | Salsa |
| broadband | SSH | 37.9 (32–45.4, n=20) | 32 (29–41.3, n=20) | Guacamole |
| broadband | VNC | 53.8 (48.5–59.2, n=20) | 62.4 (51.3–72.3, n=20) | Salsa |
| broadband | RDP | 44.6 (38.1–55, n=20) | 60.8 (53.4–71.9, n=20) | Salsa |
| transcontinental | SSH | 12.3 (6.17–22.2, n=20) | 141 (132–150, n=20) | Salsa |
| transcontinental | VNC | 153 (148–162, n=10) | 170 (158–176, n=10) | Salsa |
| transcontinental | RDP | 152 (146–158, n=10) | 172 (164–181, n=10) | Salsa |
| lossy-wifi | SSH | 12.1 (8.02–22.1, n=20) | 59.1 (49.5–91.5, n=20) | Salsa |
| lossy-wifi | VNC | 68.3 (56.2–78, n=10) | 82.7 (72.8–142, n=10) | Salsa |
| lossy-wifi | RDP | 68.1 (59.1–87.9, n=10) | 83.3 (75.3–96.9, n=10) | Salsa |
| mobile | SSH | 15.6 (6.8–20.2, n=20) | 172 (143–201, n=20) | Salsa |
| mobile | VNC | 181 (162–200, n=10) | 191 (166–208, n=10) | Salsa |
| mobile | RDP | 182 (174–358, n=10) | 197 (168–207, n=10) | Salsa |
| constrained | SSH | 10.3 (4.85–18.1, n=20) | 271 (264–278, n=20) | Salsa |
| constrained | VNC | 287 (284–291, n=10) | 302 (294–313, n=10) | Salsa |
| constrained | RDP | 281 (276–291, n=10) | 302 (295–307, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.615–0.813, n=6) | 3.62 (3.49–3.7, n=6) | Salsa |
| lan | VNC | 0.901 (0.676–1.07, n=6) | 1.94 (1.85–2.04, n=6) | Salsa |
| lan | RDP | 0.891 (0.692–1.09, n=6) | 1.87 (1.68–1.93, n=6) | Salsa |
| broadband | SSH | 0.862 (0.616–0.962, n=6) | 3.63 (3.3–3.69, n=6) | Salsa |
| broadband | VNC | 0.935 (0.676–1.05, n=6) | 1.96 (1.79–2.08, n=6) | Salsa |
| broadband | RDP | 0.862 (0.639–0.954, n=6) | 1.92 (1.8–1.99, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.22–1.37, n=6) | 4.24 (4.19–4.32, n=6) | Salsa |
| lan | VNC | 1.43 (1.28–1.48, n=6) | 2.96 (2.89–2.98, n=6) | Salsa |
| lan | RDP | 1.4 (1.28–1.47, n=6) | 2.93 (2.81–3.03, n=6) | Salsa |
| broadband | SSH | 1.42 (1.22–1.47, n=6) | 4.28 (4.18–4.31, n=6) | Salsa |
| broadband | VNC | 1.41 (1.28–1.48, n=6) | 3.01 (2.91–3.08, n=6) | Salsa |
| broadband | RDP | 1.42 (1.23–1.45, n=6) | 2.98 (2.87–3.03, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.7 (14.3–15.3, n=3) | 33.4 (33.4–34.6, n=3) | Salsa |
| lan | VNC | 34.2 (33.5–34.7, n=3) | 41.9 (41.2–42, n=3) | Salsa |
| lan | RDP | 27.5 (27.1–28.2, n=3) | 35.4 (34.4–35.7, n=3) | Salsa |
| broadband | SSH | 24.3 (24.2–24.9, n=3) | 32.8 (32–32.9, n=3) | Salsa |
| broadband | VNC | 33.7 (33.5–34.2, n=3) | 41.8 (41.6–42.1, n=3) | Salsa |
| broadband | RDP | 27.7 (27.3–27.7, n=3) | 34.9 (34.4–34.9, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.3 (15.6–16.6, n=3) | 26.3 (26–26.5, n=3) | Salsa |
| lan | VNC | 20.5 (20.1–20.7, n=3) | 26.2 (25.7–27, n=3) | Salsa |
| lan | RDP | 24.1 (23.9–25.2, n=3) | 26.2 (25.9–26.2, n=3) | Salsa |
| broadband | SSH | 22.2 (22–22.5, n=3) | 26.5 (26.3–26.7, n=3) | Salsa |
| broadband | VNC | 20.2 (19.8–20.6, n=3) | 25.6 (25.5–26.5, n=3) | Salsa |
| broadband | RDP | 22.2 (22.2–22.5, n=3) | 25.4 (25.4–26.1, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54 (53.9–54.4, n=3) | 182 (181–182, n=3) | Salsa |
| lan | VNC | 250 (237–261, n=3) | 1777 (1777–1777, n=3) | Salsa |
| lan | RDP | 108 (107–114, n=3) | 918 (917–924, n=3) | Salsa |
| broadband | SSH | 54.2 (54.2–54.4, n=3) | 195 (195–195, n=3) | Salsa |
| broadband | VNC | 252 (244–260, n=3) | 1783 (1783–1791, n=3) | Salsa |
| broadband | RDP | 96.6 (95.8–101, n=3) | 925 (920–927, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.3 (15.2–15.5, n=3) | 43 (42.1–43.3, n=3) | Salsa |
| lan | VNC | 12.3 (12.3–12.5, n=3) | 63.7 (63.5–64.5, n=3) | Salsa |
| lan | RDP | 21.5 (21.3–21.6, n=3) | 36 (35.5–36.1, n=3) | Salsa |
| broadband | SSH | 15.1 (15.1–15.2, n=3) | 42.4 (42.1–42.6, n=3) | Salsa |
| broadband | VNC | 12.4 (12.2–12.6, n=3) | 63.5 (63.4–64.5, n=3) | Salsa |
| broadband | RDP | 20.8 (20.7–21.2, n=3) | 36.1 (35.3–36.2, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 178 (176–182, n=3) | 903 (901–907, n=3) | Salsa |
| lan | RDP | 456 (432–473, n=3) | 549 (546–562, n=3) | Salsa |
| broadband | VNC | 183 (182–183, n=3) | 902 (898–903, n=3) | Salsa |
| broadband | RDP | 456 (447–485, n=3) | 533 (529–560, n=3) | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 45.7 (45.4–46.1, n=3) | 67.7 (67.6–68.3, n=3) | Salsa |
| lan | RDP | 51.2 (50.5–51.4, n=3) | 55.4 (55.1–56.3, n=3) | Salsa |
| broadband | VNC | 46 (45.5–46.3, n=3) | 67.7 (66.8–70.8, n=3) | Salsa |
| broadband | RDP | 42 (41.8–42.2, n=3) | 55.2 (54.8–55.9, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1923 (1909–1965, n=3) | 15207 (15186–15229, n=3) | Salsa |
| lan | RDP | 655 (652–655, n=3) | 12064 (12006–12102, n=3) | Salsa |
| broadband | VNC | 2012 (1936–2048, n=3) | 15239 (15232–15270, n=3) | Salsa |
| broadband | RDP | 645 (635–645, n=3) | 12093 (12053–12137, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.1 (24–24.2, n=3) | 143 (140–143, n=3) | Salsa |
| lan | RDP | 34.3 (33.7–34.5, n=3) | 113 (111–118, n=3) | Salsa |
| broadband | VNC | 25.1 (25–25.4, n=3) | 168 (167–168, n=3) | Salsa |
| broadband | RDP | 20.7 (20.5–21.2, n=3) | 165 (163–167, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| lan | RDP | 25 (24.5–25, n=9) | 25 (25–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (25–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (29.5–30, n=3) | level |
| transcontinental | RDP | 24.5 (24.5–25, n=3) | 25 (24.5–25, n=3) | level |
| lossy-wifi | VNC | 29 (29–29.5, n=3) | 7.5 (7–9, n=3) | Salsa |
| lossy-wifi | RDP | 24 (23–24.5, n=3) | 9.5 (8.5–11, n=3) | Salsa |
| mobile | VNC | 24.5 (21.5–30, n=3) | 5 (3.5–5.5, n=3) | Salsa |
| mobile | RDP | 22.5 (22.5–25, n=3) | 4.5 (4.5–5, n=3) | Salsa |
| constrained | VNC | 30 (30–30, n=3) | 2 (2–2, n=3) | Salsa |
| constrained | RDP | 24.5 (23.5–25.5, n=3) | 2 (2–2.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 53.5 (50–66.7, n=9) | Salsa |
| transcontinental | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| transcontinental | RDP | 66.7 (66.7–83.3, n=3) | 66.7 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 100 (100–117, n=3) | 400 (300–417, n=3) | Salsa |
| lossy-wifi | RDP | 133 (50–167, n=3) | 183 (167–183, n=3) | Salsa |
| mobile | VNC | 217 (50–267, n=3) | 333 (283–533, n=3) | Salsa |
| mobile | RDP | 123 (66.7–233, n=3) | 367 (350–433, n=3) | Salsa |
| constrained | VNC | 83.3 (83.3–100, n=3) | 533 (533–633, n=3) | Salsa |
| constrained | RDP | 116 (66.7–117, n=3) | 500 (500–700, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (26–36, n=9) | 37 (34–37, n=9) | Salsa |
| lan | RDP | 31 (27–34, n=9) | 58 (55–60, n=9) | Salsa |
| broadband | VNC | 39 (35–44, n=9) | 45 (40–50, n=9) | Salsa |
| broadband | RDP | 37 (34–40, n=9) | 67 (59–73, n=9) | Salsa |
| transcontinental | VNC | 94 (94–94, n=3) | 111 (111–111, n=3) | Salsa |
| transcontinental | RDP | 95 (81–96, n=3) | 124 (124–124, n=3) | Salsa |
| lossy-wifi | VNC | 53 (53–53, n=3) | 274 (190–290, n=3) | Salsa |
| lossy-wifi | RDP | 52 (52–52, n=3) | 170 (169–203, n=3) | Salsa |
| mobile | VNC | 119 (103–119, n=3) | 767 (684–2084, n=3) | Salsa |
| mobile | RDP | 119 (119–119, n=3) | 1065 (698–1531, n=3) | Salsa |
| constrained | VNC | 167 (167–167, n=3) | 6286 (4386–8169, n=3) | Salsa |
| constrained | RDP | 183 (167–184, n=3) | 6518 (4284–8251, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.9 (26.8–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 31.3 (14.1–48, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.983 (0.824–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.6 (48.4–48.7, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.2 (45.9–46.2, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 85.6 (83.2–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 186 (182–189, n=3) | – | – |
| lan | RDP | 37.3 (35.2–150, n=3) | – | – |
| constrained | VNC | 1240 (1031–1348, n=3) | 1454 | Salsa |
| constrained | RDP | 1460 (874–1486, n=3) | 1574 (1565–1582, n=2) | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 720 (649–742, n=3) | 3458 (2997–3605, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 12803 (12764–14434, n=3) | 17530 (17210–17714, n=3) | Salsa |
| broadband | SSH | 13190 | 17546 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 33.3 (21.8–37, n=3) | 1218 (1182–1263, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 229 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 40.5 | 207 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 76 | 271 | Salsa |
| lan | VNC | 132 | 318 | Salsa |
| lan | RDP | 98 | 470 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.351 (0.266–0.409, n=6) | 0.752 (0.355–0.822, n=6) | Salsa |
| lan | VNC | 0.402 (0.33–0.437, n=6) | 0.534 (0.463–0.554, n=6) | Salsa |
| lan | RDP | 0.39 (0.348–0.435, n=6) | 0.485 (0.449–0.517, n=6) | Salsa |
| broadband | SSH | 0.34 (0.288–0.351, n=6) | 0.556 (0.51–0.582, n=6) | Salsa |
| broadband | VNC | 0.427 (0.384–0.474, n=6) | 0.435 (0.373–0.446, n=6) | level |
| broadband | RDP | 0.417 (0.372–0.51, n=6) | 0.451 (0.43–0.464, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.82 (1.36–2.07, n=3) | 4.04 (3.53–4.16, n=3) | Salsa |
| lan | VNC | 2.89 (2.79–2.94, n=3) | 4.55 (3.65–5.08, n=3) | Salsa |
| lan | RDP | 2.93 (2.72–2.97, n=3) | 3.59 (3.58–3.85, n=3) | Salsa |
| broadband | SSH | 2.58 (2.58–2.62, n=3) | 2.48 (2.41–2.5, n=3) | Guacamole |
| broadband | VNC | 2.9 (2.89–3.03, n=3) | 3.35 (3.18–3.42, n=3) | Salsa |
| broadband | RDP | 3.21 (3.2–3.21, n=3) | 3.72 (3.55–3.74, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.53 (1.51–1.65, n=3) | 6.28 (6.17–7.19, n=3) | Salsa |
| lan | VNC | 9.63 (9.57–9.75, n=3) | 10.2 (9.91–10.6, n=3) | Salsa |
| lan | RDP | 4.23 (4.22–4.36, n=3) | 7 (6.98–7.15, n=3) | Salsa |
| broadband | SSH | 1.48 (1.46–1.5, n=3) | 5.7 (5.67–5.8, n=3) | Salsa |
| broadband | VNC | 10 (9.8–10.2, n=3) | 9.99 (9.89–10.1, n=3) | level |
| broadband | RDP | 4.21 (4.12–4.43, n=3) | 6.83 (6.76–6.87, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 13.1 (13.1–13.3, n=3) | 14 (13.7–14.4, n=3) | Salsa |
| lan | RDP | 11.5 (11.4–11.6, n=3) | 19.5 (18.8–20.2, n=3) | Salsa |
| broadband | VNC | 13.4 (13.3–13.5, n=3) | 14.3 (13.6–14.4, n=3) | Salsa |
| broadband | RDP | 11.5 (11.5–11.8, n=3) | 18.3 (18.2–18.8, n=3) | Salsa |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 22.2 (21.9–22.6, n=3) | 37.9 (37.6–39.1, n=3) | Salsa |
| lan | RDP | 12.5 (12.4–12.7, n=3) | 39.3 (39.2–39.3, n=3) | Salsa |
| broadband | VNC | 22.7 (22.2–24, n=3) | 36.6 (36.2–37.6, n=3) | Salsa |
| broadband | RDP | 12.3 (12.3–12.5, n=3) | 37.5 (37.4–37.5, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 10.2 (7.79–10.3, n=3) | 12.8 (11.1–14.1, n=3) | Salsa |
| lan | VNC | 9.59 (9.34–9.95, n=3) | 14.3 (14.2–14.7, n=3) | Salsa |
| lan | RDP | 10.2 (10.2–11, n=3) | 13.9 (13.8–14.7, n=3) | Salsa |
| broadband | SSH | 13.3 (12.2–13.8, n=3) | 14.6 (14.5–15.5, n=3) | Salsa |
| broadband | VNC | 10.4 (10.2–11.2, n=3) | 15.4 (14.9–15.8, n=3) | Salsa |
| broadband | RDP | 11.8 (11–11.9, n=3) | 16.1 (16–16.5, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 26.5 (25.4–27.2, n=3) | 39.5 (39.5–39.5, n=3) | Salsa |
| lan | RDP | 24 (23.7–25.3, n=3) | 34.2 (34.2–34.8, n=3) | Salsa |
| broadband | VNC | 27.5 (26.1–28.9, n=3) | 40.3 (39.9–41.2, n=3) | Salsa |
| broadband | RDP | 24.7 (24.5–25.2, n=3) | 35.1 (34.9–35.5, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.53 (5.83–6.54, n=3) | 8.47 (7.95–11.8, n=3) | Salsa |
| lan | VNC | 4.64 (4.62–4.67, n=3) | 11.9 (8.42–12, n=3) | Salsa |
| lan | RDP | 4.68 (4.68–4.74, n=3) | 12 (8.13–12.2, n=3) | Salsa |
| broadband | SSH | 6.43 (5.59–6.44, n=3) | 11.9 (7.82–12, n=3) | Salsa |
| broadband | VNC | 4.63 (4.63–4.71, n=3) | 12.1 (8.18–12.3, n=3) | Salsa |
| broadband | RDP | 4.68 (4.65–4.81, n=3) | 7.95 (7.94–8.13, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.51 (5.49–5.57, n=3) | 9.08 (8.82–9.12, n=3) | Salsa |
| lan | RDP | 5.66 (5.63–5.77, n=3) | 9.71 (9.63–10, n=3) | Salsa |
| broadband | VNC | 5.49 (5.4–5.65, n=3) | 8.97 (8.24–9.09, n=3) | Salsa |
| broadband | RDP | 5.76 (5.64–5.86, n=3) | 8.83 (8.74–9.88, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 189 ms, 186 ms, 182 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 150 ms, 35 ms, 37 ms |
| constrained | VNC | Salsa | 3 of 3 | 1031 ms, 1348 ms, 1240 ms |
| constrained | VNC | Guacamole | 1 of 3 | never (31.3 dB after 15 s), 1454 ms, never (14.1 dB after 15 s) |
| constrained | RDP | Guacamole | 2 of 3 | never (32 dB after 15 s), 1565 ms, 1582 ms |
| constrained | RDP | Salsa | 3 of 3 | 1486 ms, 874 ms, 1460 ms |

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
| lossy-wifi | SSH | webtransport (won the race), –, – (4); wss (the app remembered a lost race: WSS alone), –, – (1) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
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
| VNC | 5 s | Salsa | 649 ms | yes | no |
| VNC | 5 s | Salsa | 720 ms | yes | no |
| VNC | 5 s | Salsa | 742 ms | yes | no |
| VNC | 20 s | Salsa | 14434 ms | yes | no |
| VNC | 20 s | Salsa | 12764 ms | yes | no |
| VNC | 20 s | Salsa | 12803 ms | yes | no |
| VNC | 5 s | Guacamole | 2997 ms | yes | no |
| VNC | 5 s | Guacamole | 3458 ms | yes | no |
| VNC | 5 s | Guacamole | 3605 ms | yes | no |
| VNC | 20 s | Guacamole | 17210 ms | no | no |
| VNC | 20 s | Guacamole | 17530 ms | no | no |
| VNC | 20 s | Guacamole | 17714 ms | no | no |
| SSH | 20 s | Guacamole | 17546 ms | no | no |
| SSH | 20 s | Salsa | 13190 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.28 ms | – | – | 0 % | yes |
| `broadband` | 20.6 ms | 50002 kbit/s | 20002 kbit/s | 0 % | yes |
| `transcontinental` | 121 ms | 20002 kbit/s | 9998 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.8 ms | 19996 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 251 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 42.5 ms at the median (26–133, n=40).

## The machine while it ran

7.2 % of its CPU busy on average (14 % at p90, the run's own browser and both products included); the 1-minute load 0.54 on average, 1.51 at most, sampled every 5 s (n=862). The run took 71.9 min.
<!-- bench:end -->
