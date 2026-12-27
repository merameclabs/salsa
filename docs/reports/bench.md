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
Run `2026-12-27T05:44:07Z`: Salsa `salsa 0.2.0` at `5b9ed60fca57`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **158** / 252 | **145** / 200 | **322** / 386 | Salsa 15, level 1, Guacamole 2 |
| First picture, empty cache, ms | mobile | **3515** / 9611 | **3208** / 7192 | **3166** / 9560 | Salsa 6, level 0, Guacamole 0 |
| Key to picture, ms | broadband | 33.8 / 34.1 | **45.6** / 56.9 | **46.5** / 62.2 | Salsa 14, level 4, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.782** / 3.69 | **0.812** / 1.86 | **1.02** / 1.93 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **26.3** / 34 | **34.2** / 41.5 | **33.6** / 34.9 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.3** / 195 | **255** / 1783 | **212** / 909 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **193** / 902 | **260** / 539 | Salsa 4, level 0, Guacamole 0 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1956** / 15226 | **1611** / 12062 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **37** / 47 | **56** / 61 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.8 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | **925** / 1578 | **1536** / 1889 | Salsa 2, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **770** / 3509 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13598** / 17865 | **12773** / 17552 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **74.7** / 268 | **131** / 307 | **97.8** / 467 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **21.2** / 36.8 | **23.1** / 36.3 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **30.7** / 40.1 | **26.6** / 34.2 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **299** / 1398 | **276** / 1398 | **276** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **32.5** / 1282 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **229** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 198, level 21, Guacamole leads 4, of 223 rows.**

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

- First picture, web client cached, RDP, `lan`: Guacamole 269 against Salsa 291 ms
- First picture, web client cached, SSH, `lossy-wifi`: Guacamole 368 against Salsa 497 ms
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 55.9 against Salsa 65.4 kbit/s
- Server CPU, scrolling text, RDP, `broadband`: Guacamole 6.61 against Salsa 8.04 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 132 (110–141, n=5) | 190 (173–30288, n=5) | Salsa |
| lan | VNC | 80 (67.3–91.3, n=5) | 99.5 (95.4–107, n=5) | Salsa |
| lan | RDP | 291 (275–292, n=5) | 269 (253–277, n=5) | Guacamole |
| broadband | SSH | 158 (155–166, n=5) | 252 (211–262, n=5) | Salsa |
| broadband | VNC | 145 (137–156, n=5) | 200 (181–205, n=5) | Salsa |
| broadband | RDP | 322 (310–334, n=5) | 386 (375–479, n=5) | Salsa |
| transcontinental | SSH | 458 (451–471, n=5) | 683 (673–690, n=5) | Salsa |
| transcontinental | VNC | 442 (436–455, n=5) | 788 (779–811, n=5) | Salsa |
| transcontinental | RDP | 631 (628–645, n=5) | 1010 (995–1017, n=5) | Salsa |
| lossy-wifi | SSH | 497 (250–3310, n=5) | 368 (333–646, n=5) | Guacamole |
| lossy-wifi | VNC | 317 (260–1549, n=5) | 324 (312–438, n=5) | level |
| lossy-wifi | RDP | 446 (439–1889, n=5) | 524 (516–1112, n=5) | Salsa |
| mobile | SSH | 776 (607–957, n=5) | 858 (806–883, n=5) | Salsa |
| mobile | VNC | 758 (571–1013, n=5) | 1096 (1079–1303, n=5) | Salsa |
| mobile | RDP | 962 (821–1141, n=5) | 1294 (1206–1593, n=5) | Salsa |
| constrained | SSH | 1099 (841–1111, n=5) | 1211 (1191–1218, n=5) | Salsa |
| constrained | VNC | 1416 (1400–1654, n=5) | 1876 (1852–1985, n=5) | Salsa |
| constrained | RDP | 1478 (1457–1492, n=5) | 1802 (1785–1826, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 158 (154–180, n=3) | 254 (243–256, n=3) | Salsa |
| lan | VNC | 137 (135–151, n=3) | 170 (160–170, n=3) | Salsa |
| lan | RDP | 316 (306–326, n=3) | 366 (347–368, n=3) | Salsa |
| mobile | SSH | 3515 (3483–3547, n=2) | 9611 (9058–10164, n=2) | Salsa |
| mobile | VNC | 3208 (3082–3335, n=2) | 7192 (5450–8933, n=2) | Salsa |
| mobile | RDP | 3166 (3086–3246, n=2) | 9560 (8193–10928, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 366 (363–367, n=3) | 2197 (2196–2197, n=3) | Salsa |
| lan | VNC | 434 (434–438, n=3) | 2185 (1985–2186, n=3) | Salsa |
| lan | RDP | 471 (471–473, n=3) | 2201 (2200–2201, n=3) | Salsa |
| mobile | SSH | 378 (370–386, n=2) | 2236 (2235–2236, n=2) | Salsa |
| mobile | VNC | 418 (397–440, n=2) | 2029 (1958–2100, n=2) | Salsa |
| mobile | RDP | 459 (448–471, n=2) | 2302 (2299–2305, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 17 (17–17, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 17 (17–17, n=2) | 31.5 (31–32, n=2) | Salsa |
| mobile | VNC | 23 (23–23, n=2) | 30.5 (30–31, n=2) | Salsa |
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
| lan | SSH | 1171 (1171–1171, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1097 (1097–1097, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1097 (1097–1097, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1171 (1171–1171, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1097 (1097–1097, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1097 (1097–1097, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 13.5 (6.84–19.5, n=20) | 18.6 (11.4–29.2, n=20) | Salsa |
| lan | VNC | 26.4 (20–30.2, n=20) | 40.6 (32.5–51.6, n=20) | Salsa |
| lan | RDP | 24.7 (17.1–32.1, n=20) | 36.7 (31.2–45.9, n=20) | Salsa |
| broadband | SSH | 33.8 (29.6–46.4, n=20) | 34.1 (28.1–40.6, n=20) | level |
| broadband | VNC | 45.6 (39.4–52.6, n=20) | 56.9 (50.8–69.9, n=20) | Salsa |
| broadband | RDP | 46.5 (40–51.9, n=20) | 62.2 (53.4–67, n=20) | Salsa |
| transcontinental | SSH | 14.7 (9.04–18.8, n=20) | 139 (131–146, n=20) | Salsa |
| transcontinental | VNC | 149 (142–157, n=10) | 161 (158–175, n=10) | Salsa |
| transcontinental | RDP | 152 (143–168, n=10) | 159 (153–170, n=10) | level |
| lossy-wifi | SSH | 11.2 (6.77–18.9, n=20) | 57.4 (49.4–63.3, n=20) | Salsa |
| lossy-wifi | VNC | 72.2 (63.1–317, n=10) | 80.1 (72.1–84.5, n=10) | Salsa |
| lossy-wifi | RDP | 72.3 (66.6–121, n=10) | 84.4 (77.5–93.3, n=10) | Salsa |
| mobile | SSH | 10.7 (7.16–18.8, n=20) | 175 (151–202, n=20) | Salsa |
| mobile | VNC | 190 (177–289, n=10) | 198 (175–229, n=10) | level |
| mobile | RDP | 178 (156–198, n=10) | 190 (171–220, n=10) | Salsa |
| constrained | SSH | 9.76 (4.37–16, n=20) | 268 (261–274, n=20) | Salsa |
| constrained | VNC | 282 (273–287, n=10) | 292 (288–299, n=10) | Salsa |
| constrained | RDP | 283 (276–289, n=10) | 293 (287–297, n=10) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.782 (0.616–0.858, n=6) | 3.67 (3.56–3.71, n=6) | Salsa |
| lan | VNC | 0.839 (0.623–0.937, n=6) | 1.87 (1.73–1.92, n=6) | Salsa |
| lan | RDP | 0.879 (0.692–0.955, n=6) | 1.93 (1.75–2.04, n=6) | Salsa |
| broadband | SSH | 0.782 (0.615–0.858, n=6) | 3.69 (3.54–3.76, n=6) | Salsa |
| broadband | VNC | 0.812 (0.676–0.937, n=6) | 1.86 (1.75–1.88, n=6) | Salsa |
| broadband | RDP | 1.02 (0.692–1.15, n=6) | 1.93 (1.79–2.04, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.34 (1.22–1.41, n=6) | 4.25 (4.24–4.32, n=6) | Salsa |
| lan | VNC | 1.43 (1.23–1.47, n=6) | 2.94 (2.86–2.98, n=6) | Salsa |
| lan | RDP | 1.4 (1.28–1.4, n=6) | 3 (2.82–3.03, n=6) | Salsa |
| broadband | SSH | 1.37 (1.22–1.42, n=6) | 4.28 (4.16–4.37, n=6) | Salsa |
| broadband | VNC | 1.38 (1.28–1.47, n=6) | 2.95 (2.87–2.95, n=6) | Salsa |
| broadband | RDP | 1.43 (1.28–1.69, n=6) | 2.99 (2.87–3.02, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.7 (14.6–14.8, n=3) | 34.5 (33.3–35, n=3) | Salsa |
| lan | VNC | 34.2 (34–34.2, n=3) | 42.1 (42–42.3, n=3) | Salsa |
| lan | RDP | 28.1 (26.6–28.2, n=3) | 35.6 (34.7–36.1, n=3) | Salsa |
| broadband | SSH | 26.3 (25.3–26.7, n=3) | 34 (31.1–34.2, n=3) | Salsa |
| broadband | VNC | 34.2 (33.6–34.3, n=3) | 41.5 (41.1–41.6, n=3) | Salsa |
| broadband | RDP | 33.6 (33.5–33.6, n=3) | 34.9 (34.4–35.4, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.4 (15.3–16.3, n=3) | 26.4 (26.3–26.6, n=3) | Salsa |
| lan | VNC | 20.5 (20–20.6, n=3) | 26.6 (26.1–26.6, n=3) | Salsa |
| lan | RDP | 23.9 (23.8–23.9, n=3) | 26.3 (26–27.4, n=3) | Salsa |
| broadband | SSH | 22.4 (21.7–22.5, n=3) | 26.5 (26.5–26.5, n=3) | Salsa |
| broadband | VNC | 20.3 (20.3–20.6, n=3) | 26.5 (26–26.6, n=3) | Salsa |
| broadband | RDP | 20.4 (19.9–20.4, n=3) | 26.4 (26.1–26.6, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54.2 (54–54.4, n=3) | 182 (181–182, n=3) | Salsa |
| lan | VNC | 257 (212–262, n=3) | 1777 (1777–1791, n=3) | Salsa |
| lan | RDP | 108 (107–110, n=3) | 916 (903–916, n=3) | Salsa |
| broadband | SSH | 54.3 (54.1–54.4, n=3) | 195 (195–195, n=3) | Salsa |
| broadband | VNC | 255 (240–268, n=3) | 1783 (1783–1784, n=3) | Salsa |
| broadband | RDP | 212 (176–213, n=3) | 909 (905–920, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.4 (15.3–15.6, n=3) | 42.5 (42.2–42.9, n=3) | Salsa |
| lan | VNC | 12.8 (12.4–12.8, n=3) | 63.4 (63.2–63.5, n=3) | Salsa |
| lan | RDP | 21.3 (21.2–21.6, n=3) | 36.1 (35.5–36.2, n=3) | Salsa |
| broadband | SSH | 15 (14.8–15.1, n=3) | 42.5 (42.3–43.7, n=3) | Salsa |
| broadband | VNC | 12.6 (12.3–12.7, n=3) | 63.6 (63.3–63.8, n=3) | Salsa |
| broadband | RDP | 12.2 (12.1–12.5, n=3) | 35.7 (35.3–36.2, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 196 (194–197, n=3) | 904 (902–905, n=3) | Salsa |
| lan | RDP | 508 (459–517, n=3) | 556 (547–565, n=3) | Salsa |
| broadband | VNC | 193 (192–202, n=3) | 902 (902–909, n=3) | Salsa |
| broadband | RDP | 260 (246–282, n=3) | 539 (528–544, n=3) | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 62.3 (62.1–62.5, n=3) | 67.5 (67.2–67.5, n=3) | Salsa |
| lan | RDP | 65.4 (65.4–66.5, n=3) | 55.9 (55.1–56.6, n=3) | Guacamole |
| broadband | VNC | 59.1 (58.8–59.3, n=3) | 68.2 (66.7–69.2, n=3) | Salsa |
| broadband | RDP | 53.5 (52.6–54.2, n=3) | 55.7 (55.2–55.8, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 2008 (1947–2087, n=3) | 15225 (15220–15232, n=3) | Salsa |
| lan | RDP | 651 (646–651, n=3) | 12043 (12028–12088, n=3) | Salsa |
| broadband | VNC | 1956 (1951–2012, n=3) | 15226 (15202–15267, n=3) | Salsa |
| broadband | RDP | 1611 (1565–1652, n=3) | 12062 (12043–12129, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.5 (24–25, n=3) | 139 (138–139, n=3) | Salsa |
| lan | RDP | 33.7 (33.7–34.3, n=3) | 113 (112–115, n=3) | Salsa |
| broadband | VNC | 24.8 (24.2–24.8, n=3) | 169 (169–173, n=3) | Salsa |
| broadband | RDP | 20.3 (20–20.7, n=3) | 162 (162–168, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29.5–30.5, n=9) | level |
| lan | RDP | 25 (24.5–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (24.5–25.5, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (29.5–30, n=3) | level |
| transcontinental | RDP | 25 (24.5–25, n=3) | 24.5 (24.5–25, n=3) | level |
| lossy-wifi | VNC | 27 (26.5–28, n=3) | 9.5 (7.5–11, n=3) | Salsa |
| lossy-wifi | RDP | 22 (21–23, n=3) | 9 (8.5–10.5, n=3) | Salsa |
| mobile | VNC | 25.5 (22.5–29.5, n=3) | 4.5 (4.5–5, n=3) | Salsa |
| mobile | RDP | 23 (21–24.5, n=3) | 5 (4.5–5.5, n=3) | Salsa |
| constrained | VNC | 17 (14–22.5, n=3) | 2 (2–2, n=3) | Salsa |
| constrained | RDP | 15 (12–22, n=3) | 2 (2–2.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–50, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| transcontinental | RDP | 50 (50–66.7, n=3) | 50 (50–83.3, n=3) | level |
| lossy-wifi | VNC | 83.3 (83.3–100, n=3) | 200 (150–200, n=3) | Salsa |
| lossy-wifi | RDP | 100 (100–183, n=3) | 217 (167–433, n=3) | Salsa |
| mobile | VNC | 217 (66.7–250, n=3) | 367 (300–483, n=3) | Salsa |
| mobile | RDP | 233 (83.3–233, n=3) | 250 (233–283, n=3) | Salsa |
| constrained | VNC | 217 (117–447, n=3) | 550 (517–550, n=3) | Salsa |
| constrained | RDP | 133 (100–417, n=3) | 500 (483–550, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (28–36, n=9) | 41 (32–51, n=9) | Salsa |
| lan | RDP | 24 (23–29, n=9) | 54 (53–55, n=9) | Salsa |
| broadband | VNC | 37 (34–38, n=9) | 47 (46–51, n=9) | Salsa |
| broadband | RDP | 56 (56–58, n=9) | 61 (61–67, n=9) | Salsa |
| transcontinental | VNC | 89 (89–90, n=3) | 112 (112–112, n=3) | Salsa |
| transcontinental | RDP | 100 (100–100, n=3) | 139 (123–139, n=3) | Salsa |
| lossy-wifi | VNC | 51 (51–51, n=3) | 194 (144–226, n=3) | Salsa |
| lossy-wifi | RDP | 71 (71–72, n=3) | 173 (172–189, n=3) | Salsa |
| mobile | VNC | 105 (105–106, n=3) | 1126 (610–1593, n=3) | Salsa |
| mobile | RDP | 123 (123–124, n=3) | 341 (291–556, n=3) | Salsa |
| constrained | VNC | 162 (162–177, n=3) | 6270 (4388–8204, n=3) | Salsa |
| constrained | RDP | 186 (169–202, n=3) | 6021 (4238–7720, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 27 (26.9–27, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.8 (31.3–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (0.983–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.8 (48.7–48.8, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.5 (46.1–46.5, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (85.6–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 191 (189–769, n=3) | – | – |
| lan | RDP | 40.1 (35–151, n=3) | – | – |
| constrained | VNC | 925 (913–1177, n=3) | 1578 (1341–1815, n=2) | Salsa |
| constrained | RDP | 1536 (1382–1895, n=3) | 1889 (1580–2198, n=2) | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 770 (708–819, n=3) | 3509 (3210–3711, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 12773 (12733–14420, n=3) | 17552 (17359–17704, n=3) | Salsa |
| broadband | SSH | 13598 | 17865 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 32.5 (22.4–37, n=3) | 1282 (1173–1320, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 229 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 40.1 | 220 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 74.7 | 268 | Salsa |
| lan | VNC | 131 | 307 | Salsa |
| lan | RDP | 97.8 | 467 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.253 (0.192–0.267, n=6) | 0.657 (0.557–0.679, n=6) | Salsa |
| lan | VNC | 0.298 (0.246–0.319, n=6) | 0.392 (0.318–0.415, n=6) | Salsa |
| lan | RDP | 0.275 (0.239–0.298, n=6) | 0.4 (0.328–0.408, n=6) | Salsa |
| broadband | SSH | 0.256 (0.221–0.26, n=6) | 0.426 (0.376–0.466, n=6) | Salsa |
| broadband | VNC | 0.325 (0.199–0.352, n=6) | 0.34 (0.305–0.358, n=6) | level |
| broadband | RDP | 0.284 (0.237–0.297, n=6) | 0.342 (0.318–0.347, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.56 (1.51–1.67, n=3) | 3.42 (3–3.65, n=3) | Salsa |
| lan | VNC | 2.45 (2.07–2.48, n=3) | 3.22 (2.8–3.67, n=3) | Salsa |
| lan | RDP | 2.35 (2.01–2.48, n=3) | 2.94 (2.77–2.95, n=3) | Salsa |
| broadband | SSH | 1.89 (1.78–2.16, n=3) | 1.96 (1.75–2.05, n=3) | level |
| broadband | VNC | 2.4 (2.33–2.45, n=3) | 2.45 (2.3–2.75, n=3) | level |
| broadband | RDP | 2.26 (2.19–2.37, n=3) | 2.49 (2.23–2.95, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.54 (1.49–1.55, n=3) | 6.6 (6.29–6.98, n=3) | Salsa |
| lan | VNC | 8.99 (8.56–9.31, n=3) | 9.71 (9.64–10.6, n=3) | Salsa |
| lan | RDP | 4.17 (4.13–4.26, n=3) | 6.6 (6.54–6.72, n=3) | Salsa |
| broadband | SSH | 1.46 (1.45–1.46, n=3) | 5.77 (5.73–5.8, n=3) | Salsa |
| broadband | VNC | 9.58 (9.56–9.73, n=3) | 9.88 (9.8–10, n=3) | Salsa |
| broadband | RDP | 8.04 (7.87–8.15, n=3) | 6.61 (6.27–6.71, n=3) | Guacamole |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 13.1 (12.7–13.4, n=3) | 13.4 (12.6–13.8, n=3) | level |
| lan | RDP | 11.2 (11.1–11.4, n=3) | 18.4 (18.3–19.1, n=3) | Salsa |
| broadband | VNC | 13.3 (13.2–13.6, n=3) | 13.4 (13.1–13.9, n=3) | level |
| broadband | RDP | 17.4 (16.5–17.6, n=3) | 18.1 (15.8–18.2, n=3) | level |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 21 (20.7–21.6, n=3) | 37.7 (36.5–37.8, n=3) | Salsa |
| lan | RDP | 12.1 (12.1–12.2, n=3) | 38 (37.7–38, n=3) | Salsa |
| broadband | VNC | 21.2 (20.8–21.3, n=3) | 36.8 (35.2–36.9, n=3) | Salsa |
| broadband | RDP | 23.1 (23–23.2, n=3) | 36.3 (35.8–36.7, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 8.01 (7.98–8.6, n=3) | 9.77 (9.25–10.9, n=3) | Salsa |
| lan | VNC | 7.93 (6.94–8.5, n=3) | 11.1 (10.2–11.2, n=3) | Salsa |
| lan | RDP | 8.51 (7.21–8.97, n=3) | 10.9 (10.8–11.3, n=3) | Salsa |
| broadband | SSH | 9.13 (8.9–11, n=3) | 11.1 (10.9–11.3, n=3) | Salsa |
| broadband | VNC | 8.11 (7.82–8.66, n=3) | 11.4 (10.4–13.5, n=3) | Salsa |
| broadband | RDP | 9.31 (8.51–9.41, n=3) | 11.1 (10.1–12.6, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30.7 (30.7–30.8, n=3) | 38.4 (38.3–39.4, n=3) | Salsa |
| lan | RDP | 23 (22.9–23.2, n=3) | 33.5 (33.1–34, n=3) | Salsa |
| broadband | VNC | 30.7 (30.3–30.9, n=3) | 40.1 (39.9–40.5, n=3) | Salsa |
| broadband | RDP | 26.6 (26.6–27, n=3) | 34.2 (34.1–34.4, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.07 (5.8–6.16, n=3) | 7.96 (7.9–8.19, n=3) | Salsa |
| lan | VNC | 4.63 (4.63–4.72, n=3) | 11.7 (7.81–11.8, n=3) | Salsa |
| lan | RDP | 4.68 (4.67–4.74, n=3) | 7.93 (7.93–7.96, n=3) | Salsa |
| broadband | SSH | 6.19 (5.76–6.31, n=3) | 11.7 (7.8–11.7, n=3) | Salsa |
| broadband | VNC | 4.71 (4.62–6.2, n=3) | 11.8 (8.13–11.8, n=3) | Salsa |
| broadband | RDP | 4.65 (4.65–4.72, n=3) | 7.97 (7.94–8.1, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.73 (5.22–5.74, n=3) | 8.93 (8.03–8.96, n=3) | Salsa |
| lan | RDP | 5.86 (5.85–5.99, n=3) | 9.74 (9.7–9.8, n=3) | Salsa |
| broadband | VNC | 5.63 (5.21–5.73, n=3) | 9.05 (8.96–9.12, n=3) | Salsa |
| broadband | RDP | 5.77 (5.23–5.77, n=3) | 9.86 (9.73–10.2, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 769 ms, 189 ms, 191 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (27 dB after 6 s), never (27 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 40 ms, 151 ms, 35 ms |
| constrained | VNC | Salsa | 3 of 3 | 925 ms, 1177 ms, 913 ms |
| constrained | VNC | Guacamole | 2 of 3 | 1815 ms, 1341 ms, never (31.3 dB after 15 s) |
| constrained | RDP | Guacamole | 2 of 3 | 2198 ms, never (32 dB after 15 s), 1580 ms |
| constrained | RDP | Salsa | 3 of 3 | 1895 ms, 1382 ms, 1536 ms |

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
| lossy-wifi | SSH | webtransport (won the race), –, – (1); wss (the app remembered a lost race: WSS alone), –, – (4) |
| lossy-wifi | VNC | wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (5) |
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
| VNC | 5 s | Salsa | 770 ms | yes | no |
| VNC | 5 s | Salsa | 819 ms | yes | no |
| VNC | 5 s | Salsa | 708 ms | yes | no |
| VNC | 20 s | Salsa | 14420 ms | yes | no |
| VNC | 20 s | Salsa | 12733 ms | yes | no |
| VNC | 20 s | Salsa | 12773 ms | yes | no |
| VNC | 5 s | Guacamole | 3210 ms | yes | no |
| VNC | 5 s | Guacamole | 3509 ms | yes | no |
| VNC | 5 s | Guacamole | 3711 ms | yes | no |
| VNC | 20 s | Guacamole | 17359 ms | no | no |
| VNC | 20 s | Guacamole | 17552 ms | no | no |
| VNC | 20 s | Guacamole | 17704 ms | no | no |
| SSH | 20 s | Guacamole | 17865 ms | no | no |
| SSH | 20 s | Salsa | 13598 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.18 ms | – | – | 0 % | yes |
| `broadband` | 20.3 ms | 49996 kbit/s | 20002 kbit/s | 0 % | yes |
| `transcontinental` | 121 ms | 20002 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.7 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 44.5 ms at the median (31–71, n=40).

## The machine while it ran

8.6 % of its CPU busy on average (15.3 % at p90, the run's own browser and both products included); the 1-minute load 0.74 on average, 2.25 at most, sampled every 5 s (n=876). The run took 73.1 min.
<!-- bench:end -->
