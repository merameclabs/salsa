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
Run `2026-12-27T07:20:12Z`: Salsa `salsa 0.2.0` at `59274b7ddcb8`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 2 cores, x86_64, Linux 7.0.0-1018-aws.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **270** / 301 | 266 / **245** | **469** / 2692 | Salsa 15, level 1, Guacamole 2 |
| First picture, empty cache, ms | mobile | **3105** / 10652 | **3082** / 8804 | **3384** / 11968 | Salsa 4, level 0, Guacamole 2 |
| Key to picture, ms | broadband | **36.1** / 39.6 | **43.1** / 54.3 | **41.7** / 57 | Salsa 16, level 2, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.809** / 3.54 | **0.719** / 1.88 | **0.919** / 1.88 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | 28.7 / **27.6** | **36** / 43.2 | 35.4 / 35.8 | Salsa 4, level 1, Guacamole 1 |
| Bandwidth down, scrolling text, kbit/s | broadband | **55** / 123 | **252** / 1629 | **223** / 931 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **196** / 657 | **278** / 445 | Salsa 3, level 0, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1977** / 14979 | **1647** / 12081 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 29.5 | 25 / 25 | Salsa 7, level 5, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **52** / 82 | **74** / 86 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.8 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1576 / **1324** | **3075** / 4913 | Salsa 1, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **738** / 3464 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13034** / 18137 | **13074** / 17664 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **98.9** / 271 | **172** / 256 | **136** / 268 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **38.4** / 78.4 | **36.7** / 65.9 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **53.3** / 62.1 | **42.1** / 46.9 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **299** / 1398 | **298** / 1398 | **276** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **27.7** / 3777 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 201, level 14, Guacamole leads 8, of 223 rows.**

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

- First picture, web client cached, VNC, `broadband`: Guacamole 245 against Salsa 266 ms
- First picture, web client cached, VNC, `lossy-wifi`: Guacamole 383 against Salsa 450 ms
- First picture, empty cache, SSH, `lan`: Guacamole 543 against Salsa 643 ms
- First picture, empty cache, VNC, `lan`: Guacamole 551 against Salsa 585 ms
- Bandwidth down, typing, SSH, `broadband`: Guacamole 27.6 against Salsa 28.7 kbit/s
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 458 against Salsa 473 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 55 against Salsa 70.8 kbit/s
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 1324 against Salsa 1576 ms

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 315 (276–332, n=5) | 30387 (266–30420, n=5) | Salsa |
| lan | VNC | 213 (198–251, n=5) | 233 (215–271, n=5) | Salsa |
| lan | RDP | 469 (413–492, n=5) | 2637 (2610–2656, n=5) | Salsa |
| broadband | SSH | 270 (258–288, n=5) | 301 (276–304, n=5) | Salsa |
| broadband | VNC | 266 (247–270, n=5) | 245 (238–259, n=5) | Guacamole |
| broadband | RDP | 469 (441–505, n=5) | 2692 (2681–2704, n=5) | Salsa |
| transcontinental | SSH | 530 (525–652, n=5) | 686 (674–688, n=5) | Salsa |
| transcontinental | VNC | 550 (531–643, n=5) | 790 (780–795, n=5) | Salsa |
| transcontinental | RDP | 733 (711–845, n=5) | 3281 (3138–3286, n=5) | Salsa |
| lossy-wifi | SSH | 352 (326–851, n=5) | 355 (339–444, n=5) | level |
| lossy-wifi | VNC | 450 (337–1705, n=5) | 383 (356–485, n=5) | Guacamole |
| lossy-wifi | RDP | 541 (534–718, n=5) | 2845 (2806–3028, n=5) | Salsa |
| mobile | SSH | 815 (661–837, n=5) | 852 (841–886, n=5) | Salsa |
| mobile | VNC | 685 (665–904, n=5) | 1207 (1075–1251, n=5) | Salsa |
| mobile | RDP | 1159 (857–2045, n=5) | 3532 (3503–4169, n=5) | Salsa |
| constrained | SSH | 917 (902–920, n=5) | 1210 (1196–1220, n=5) | Salsa |
| constrained | VNC | 1470 (1436–1478, n=5) | 1865 (1859–1877, n=5) | Salsa |
| constrained | RDP | 1618 (1600–1634, n=5) | 4104 (4071–4298, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 643 (584–678, n=3) | 543 (537–547, n=3) | Guacamole |
| lan | VNC | 585 (546–656, n=3) | 551 (515–555, n=3) | Guacamole |
| lan | RDP | 818 (751–861, n=3) | 2988 (2880–3018, n=3) | Salsa |
| mobile | SSH | 3105 (3017–3194, n=2) | 10652 (10582–10723, n=2) | Salsa |
| mobile | VNC | 3082 (2527–3638, n=2) | 8804 (6144–11465, n=2) | Salsa |
| mobile | RDP | 3384 (3118–3649, n=2) | 11968 (10842–13094, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 362 (360–362, n=3) | 2185 (2184–2186, n=3) | Salsa |
| lan | VNC | 437 (434–453, n=3) | 2215 (2193–2249, n=3) | Salsa |
| lan | RDP | 471 (469–472, n=3) | 2192 (2192–2247, n=3) | Salsa |
| mobile | SSH | 374 (374–374, n=2) | 2234 (2231–2236, n=2) | Salsa |
| mobile | VNC | 407 (395–419, n=2) | 2233 (2173–2293, n=2) | Salsa |
| mobile | RDP | 452 (436–467, n=2) | 2289 (2282–2296, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 32.5 (32–33, n=2) | Salsa |
| mobile | VNC | 21 (21–21, n=2) | 33 (31–35, n=2) | Salsa |
| mobile | RDP | 21 (21–21, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 299 (299–299, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 298 (276–302, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 276 (276–276, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 299 (299–299, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1171 (1171–1171, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1084 (1084–1084, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1084 (1084–1084, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1171 (1171–1171, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1084 (1084–1084, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1084 (1084–1084, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.6 (9.48–22.4, n=20) | 16.4 (10.6–37.1, n=20) | level |
| lan | VNC | 22.8 (16.5–29.3, n=20) | 33.8 (28.7–42.2, n=20) | Salsa |
| lan | RDP | 22.6 (16.5–26.6, n=20) | 35.5 (27.5–40.8, n=20) | Salsa |
| broadband | SSH | 36.1 (28.8–41.6, n=20) | 39.6 (25.1–51.4, n=20) | Salsa |
| broadband | VNC | 43.1 (36.8–48.5, n=20) | 54.3 (46.5–64.5, n=20) | Salsa |
| broadband | RDP | 41.7 (36.5–48.6, n=20) | 57 (48.9–61.9, n=20) | Salsa |
| transcontinental | SSH | 14.8 (6.12–18.6, n=20) | 135 (129–142, n=20) | Salsa |
| transcontinental | VNC | 141 (137–145, n=10) | 155 (150–163, n=10) | Salsa |
| transcontinental | RDP | 143 (141–150, n=10) | 157 (147–166, n=10) | Salsa |
| lossy-wifi | SSH | 14.6 (9.18–18.3, n=20) | 52.9 (46.8–64.1, n=20) | Salsa |
| lossy-wifi | VNC | 68.7 (58.4–71.6, n=10) | 79.1 (70–93.9, n=10) | Salsa |
| lossy-wifi | RDP | 65.9 (55.8–253, n=10) | 74 (67.8–91.6, n=10) | Salsa |
| mobile | SSH | 15.6 (4.03–18.4, n=20) | 167 (147–185, n=20) | Salsa |
| mobile | VNC | 177 (151–188, n=10) | 191 (172–219, n=10) | Salsa |
| mobile | RDP | 168 (147–195, n=10) | 179 (161–208, n=10) | Salsa |
| constrained | SSH | 9.67 (5.21–18.3, n=20) | 264 (256–273, n=20) | Salsa |
| constrained | VNC | 275 (267–280, n=10) | 280 (278–291, n=10) | level |
| constrained | RDP | 276 (270–280, n=10) | 284 (280–288, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.669–0.813, n=6) | 3.54 (3.01–3.62, n=6) | Salsa |
| lan | VNC | 0.788 (0.676–0.9, n=6) | 1.92 (1.78–2.08, n=6) | Salsa |
| lan | RDP | 0.919 (0.692–1.2, n=6) | 1.89 (1.73–1.97, n=6) | Salsa |
| broadband | SSH | 0.809 (0.669–0.91, n=6) | 3.54 (3.54–3.63, n=6) | Salsa |
| broadband | VNC | 0.719 (0.623–0.813, n=6) | 1.88 (1.76–1.97, n=6) | Salsa |
| broadband | RDP | 0.919 (0.64–1.14, n=6) | 1.88 (1.78–1.97, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.28–1.37, n=6) | 4.23 (4.21–4.25, n=6) | Salsa |
| lan | VNC | 1.4 (1.28–1.51, n=6) | 2.98 (2.85–3.02, n=6) | Salsa |
| lan | RDP | 1.46 (1.28–1.66, n=6) | 2.97 (2.85–3.01, n=6) | Salsa |
| broadband | SSH | 1.36 (1.27–1.42, n=6) | 4.22 (4.22–4.25, n=6) | Salsa |
| broadband | VNC | 1.33 (1.23–1.42, n=6) | 2.93 (2.8–2.98, n=6) | Salsa |
| broadband | RDP | 1.46 (1.23–1.63, n=6) | 2.93 (2.87–2.99, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (14.5–15.8, n=3) | 28.9 (27.9–30.5, n=3) | Salsa |
| lan | VNC | 35.5 (34.7–36, n=3) | 42.8 (42.3–43.3, n=3) | Salsa |
| lan | RDP | 28 (27.7–28.2, n=3) | 35.7 (35.6–35.8, n=3) | Salsa |
| broadband | SSH | 28.7 (28.3–28.7, n=3) | 27.6 (27.6–27.6, n=3) | Guacamole |
| broadband | VNC | 36 (35.4–36.2, n=3) | 43.2 (42.7–43.7, n=3) | Salsa |
| broadband | RDP | 35.4 (35.4–35.9, n=3) | 35.8 (35.3–36, n=3) | level |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 (15.3–16.2, n=3) | 26.9 (26.8–27, n=3) | Salsa |
| lan | VNC | 21.7 (21.4–22, n=3) | 26.6 (26.6–26.7, n=3) | Salsa |
| lan | RDP | 22.6 (22.5–22.6, n=3) | 26.9 (26.7–27.8, n=3) | Salsa |
| broadband | SSH | 23.2 (23.1–23.3, n=3) | 28.2 (27.4–28.5, n=3) | Salsa |
| broadband | VNC | 21.7 (21.4–22.1, n=3) | 27.3 (27.1–27.7, n=3) | Salsa |
| broadband | RDP | 20.6 (20.6–20.9, n=3) | 27.3 (27–27.8, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54.1 (54–54.2, n=3) | 119 (116–121, n=3) | Salsa |
| lan | VNC | 256 (240–262, n=3) | 1643 (1636–1645, n=3) | Salsa |
| lan | RDP | 106 (105–106, n=3) | 929 (928–930, n=3) | Salsa |
| broadband | SSH | 55 (54.9–55.1, n=3) | 123 (122–123, n=3) | Salsa |
| broadband | VNC | 252 (238–255, n=3) | 1629 (1621–1636, n=3) | Salsa |
| broadband | RDP | 223 (191–261, n=3) | 931 (928–936, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.4–15.7, n=3) | 40.8 (39.4–41.2, n=3) | Salsa |
| lan | VNC | 12.3 (12.2–13.1, n=3) | 59 (58.8–59.4, n=3) | Salsa |
| lan | RDP | 21.5 (21–21.9, n=3) | 35.6 (35–35.6, n=3) | Salsa |
| broadband | SSH | 15.3 (15.2–15.6, n=3) | 41.9 (41.9–42.1, n=3) | Salsa |
| broadband | VNC | 12.5 (12.3–12.7, n=3) | 59.8 (58.3–60.1, n=3) | Salsa |
| broadband | RDP | 12.7 (12.3–12.8, n=3) | 35.2 (35.1–36.4, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 190 (187–190, n=3) | 659 (659–663, n=3) | Salsa |
| lan | RDP | 473 (459–538, n=3) | 458 (451–458, n=3) | Guacamole |
| broadband | VNC | 196 (194–200, n=3) | 657 (653–659, n=3) | Salsa |
| broadband | RDP | 278 (267–327, n=3) | 445 (433–455, n=3) | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 62.4 (61.4–62.7, n=3) | 68.1 (67–68.2, n=3) | Salsa |
| lan | RDP | 70.8 (69.4–71.2, n=3) | 55 (54.7–55.1, n=3) | Guacamole |
| broadband | VNC | 57.7 (56.6–57.7, n=3) | 66.7 (66.7–68.2, n=3) | Salsa |
| broadband | RDP | 53.4 (52.7–53.6, n=3) | 54.6 (53.4–54.9, n=3) | level |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1981 (1953–2033, n=3) | 15162 (14971–15218, n=3) | Salsa |
| lan | RDP | 660 (659–670, n=3) | 12109 (12094–12148, n=3) | Salsa |
| broadband | VNC | 1977 (1883–2045, n=3) | 14979 (14877–14983, n=3) | Salsa |
| broadband | RDP | 1647 (1625–1682, n=3) | 12081 (12014–12123, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.7 (23.9–25.3, n=3) | 185 (184–188, n=3) | Salsa |
| lan | RDP | 35.5 (35.5–36.4, n=3) | 144 (144–147, n=3) | Salsa |
| broadband | VNC | 24.8 (23.8–25.5, n=3) | 159 (153–160, n=3) | Salsa |
| broadband | RDP | 20.5 (20–20.8, n=3) | 115 (114–115, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29–30, n=9) | level |
| lan | RDP | 25 (24.5–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 29.5 (28.5–30, n=9) | level |
| broadband | RDP | 25 (25–25, n=9) | 25 (25–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 27 (26.5–28.5, n=3) | Salsa |
| transcontinental | RDP | 24.5 (24.5–25.5, n=3) | 25 (24.5–25.5, n=3) | level |
| lossy-wifi | VNC | 25.5 (22.5–27, n=3) | 8 (6–9, n=3) | Salsa |
| lossy-wifi | RDP | 23 (21.5–23, n=3) | 8.5 (5.5–10.5, n=3) | Salsa |
| mobile | VNC | 24 (24–29, n=3) | 4.5 (3.5–5.5, n=3) | Salsa |
| mobile | RDP | 22.5 (21–23.5, n=3) | 6 (5–6.5, n=3) | Salsa |
| constrained | VNC | 29.5 (23.5–30, n=3) | 2 (2–2, n=3) | Salsa |
| constrained | RDP | 24.5 (20.5–25, n=3) | 2 (2–2.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–66.7, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| lan | RDP | 50 (50–59.6, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | VNC | 50 (33.3–50, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | RDP | 66.7 (50–83.3, n=9) | 66.7 (50–66.7, n=9) | level |
| transcontinental | VNC | 50 (33.3–50, n=3) | 66.7 (66.7–100, n=3) | Salsa |
| transcontinental | RDP | 50 (50–66.7, n=3) | 66.7 (66.7–66.7, n=3) | Salsa |
| lossy-wifi | VNC | 133 (117–133, n=3) | 342 (167–400, n=3) | Salsa |
| lossy-wifi | RDP | 117 (117–133, n=3) | 217 (217–350, n=3) | Salsa |
| mobile | VNC | 217 (66.7–300, n=3) | 283 (250–433, n=3) | Salsa |
| mobile | RDP | 200 (167–204, n=3) | 333 (267–550, n=3) | Salsa |
| constrained | VNC | 117 (66.7–450, n=3) | 517 (500–550, n=3) | Salsa |
| constrained | RDP | 117 (117–483, n=3) | 517 (483–650, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 49 (43–56, n=9) | 71 (64–76, n=9) | Salsa |
| lan | RDP | 36 (27–38, n=9) | 74 (74–86, n=9) | Salsa |
| broadband | VNC | 52 (46–52, n=9) | 82 (72–98, n=9) | Salsa |
| broadband | RDP | 74 (64–77, n=9) | 86 (82–101, n=9) | Salsa |
| transcontinental | VNC | 103 (103–103, n=3) | 161 (160–161, n=3) | Salsa |
| transcontinental | RDP | 114 (114–114, n=3) | 160 (160–160, n=3) | Salsa |
| lossy-wifi | VNC | 60 (60–61, n=3) | 197 (164–380, n=3) | Salsa |
| lossy-wifi | RDP | 91 (91–108, n=3) | 198 (181–281, n=3) | Salsa |
| mobile | VNC | 134 (134–134, n=3) | 812 (412–1078, n=3) | Salsa |
| mobile | RDP | 140 (124–140, n=3) | 520 (286–553, n=3) | Salsa |
| constrained | VNC | 429 (162–446, n=3) | 6192 (4309–8108, n=3) | Salsa |
| constrained | RDP | 207 (191–207, n=3) | 6090 (4357–8257, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 27 (26.8–27, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 27 (26.9–27, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.8 (49.3–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.97–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (0.999–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.7 (46.5–48.7, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 45.7 (45.6–45.7, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (99.6–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 791 (350–806, n=3) | – | – |
| lan | RDP | 208 (198–218, n=3) | – | – |
| constrained | VNC | 1576 (1446–1593, n=3) | 1324 (1147–1697, n=3) | Guacamole |
| constrained | RDP | 3075 (2594–3862, n=3) | 4913 (1066–8759, n=2) | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 738 (661–2028, n=3) | 3464 (3259–3811, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13074 (12694–13212, n=3) | 17664 (17292–17797, n=3) | Salsa |
| broadband | SSH | 13034 | 18137 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 27.7 (23.3–28.5, n=3) | 3777 (3745–3865, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 51.4 | 213 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 98.9 | 271 | Salsa |
| lan | VNC | 172 | 256 | Salsa |
| lan | RDP | 136 | 268 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.14 (0.119–0.147, n=6) | 0.33 (0.287–0.48, n=6) | Salsa |
| lan | VNC | 0.099 (0.081–0.114, n=6) | 0.149 (0.147–0.168, n=6) | Salsa |
| lan | RDP | 0.085 (0.075–0.097, n=6) | 0.141 (0.116–0.144, n=6) | Salsa |
| broadband | SSH | 0.087 (0.084–0.098, n=6) | 0.15 (0.142–0.16, n=6) | Salsa |
| broadband | VNC | 0.089 (0.085–0.108, n=6) | 0.127 (0.113–0.128, n=6) | Salsa |
| broadband | RDP | 0.082 (0.077–0.094, n=6) | 0.127 (0.121–0.133, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.06 (0.669–1.11, n=3) | 2.11 (1.91–3.11, n=3) | Salsa |
| lan | VNC | 1.09 (1.09–1.11, n=3) | 1.9 (1.74–2.5, n=3) | Salsa |
| lan | RDP | 1.11 (1.1–1.12, n=3) | 1.83 (1.81–1.91, n=3) | Salsa |
| broadband | SSH | 0.864 (0.847–0.89, n=3) | 0.899 (0.895–0.917, n=3) | Salsa |
| broadband | VNC | 1.1 (1.06–1.11, n=3) | 1.93 (1.76–2.01, n=3) | Salsa |
| broadband | RDP | 1.08 (1.07–1.08, n=3) | 1.83 (1.82–1.85, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 2.3 (1.8–2.49, n=3) | 24.1 (23.2–26.1, n=3) | Salsa |
| lan | VNC | 10.3 (10.3–10.4, n=3) | 19.6 (19–20.5, n=3) | Salsa |
| lan | RDP | 4.16 (4.16–4.23, n=3) | 11.1 (11–11.2, n=3) | Salsa |
| broadband | SSH | 1.78 (1.77–1.83, n=3) | 22.3 (22.2–22.5, n=3) | Salsa |
| broadband | VNC | 10.4 (9.94–10.4, n=3) | 19.1 (18.9–19.3, n=3) | Salsa |
| broadband | RDP | 8.68 (8.51–9.04, n=3) | 11.1 (11–11.2, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 19.6 (19.6–19.7, n=3) | 30.3 (30–30.6, n=3) | Salsa |
| lan | RDP | 15 (14.7–15.1, n=3) | 28.9 (28.3–29.1, n=3) | Salsa |
| broadband | VNC | 24.1 (23.7–24.3, n=3) | 33.7 (33.2–34, n=3) | Salsa |
| broadband | RDP | 29.1 (28.4–29.3, n=3) | 29.4 (28.3–29.5, n=3) | level |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30.9 (30.3–32.2, n=3) | 78 (77.3–82.9, n=3) | Salsa |
| lan | RDP | 16.7 (16.7–16.8, n=3) | 66.2 (66.2–66.2, n=3) | Salsa |
| broadband | VNC | 38.4 (36.5–38.9, n=3) | 78.4 (76.2–78.5, n=3) | Salsa |
| broadband | RDP | 36.7 (36.5–37, n=3) | 65.9 (65.5–66.2, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.19 (4.48–6.59, n=3) | 7.09 (7.01–8.95, n=3) | Salsa |
| lan | VNC | 3.86 (3.25–3.9, n=3) | 6.29 (6.14–6.4, n=3) | Salsa |
| lan | RDP | 5.12 (4.18–5.23, n=3) | 7.31 (6.06–7.93, n=3) | Salsa |
| broadband | SSH | 5.08 (4.33–5.1, n=3) | 5.43 (5.43–6.17, n=3) | Salsa |
| broadband | VNC | 3.79 (3.32–4.02, n=3) | 5.95 (5.87–6.01, n=3) | Salsa |
| broadband | RDP | 5.07 (4.24–5.21, n=3) | 7.58 (5.73–7.6, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 48.5 (48.2–49.2, n=3) | 58.9 (58.7–59.5, n=3) | Salsa |
| lan | RDP | 30.8 (30.7–31.4, n=3) | 46.2 (45.3–46.4, n=3) | Salsa |
| broadband | VNC | 53.3 (52.9–54.9, n=3) | 62.1 (60.9–62.4, n=3) | Salsa |
| broadband | RDP | 42.1 (42–42.6, n=3) | 46.9 (46.4–46.9, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.32 (6.17–6.48, n=3) | 8.12 (8.11–8.24, n=3) | Salsa |
| lan | VNC | 4.92 (4.92–5.01, n=3) | 12.2 (8.03–12.3, n=3) | Salsa |
| lan | RDP | 4.95 (4.94–5.1, n=3) | 8.56 (8.14–8.79, n=3) | Salsa |
| broadband | SSH | 6.28 (5.45–6.47, n=3) | 11.9 (8.09–12, n=3) | Salsa |
| broadband | VNC | 4.92 (4.89–4.98, n=3) | 12.1 (8.66–12.2, n=3) | Salsa |
| broadband | RDP | 4.97 (4.97–5.08, n=3) | 8.56 (8.31–8.57, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 6.04 (5.53–6.05, n=3) | 9.02 (8.84–9.2, n=3) | Salsa |
| lan | RDP | 6.2 (5.84–6.22, n=3) | 9.54 (9.35–9.62, n=3) | Salsa |
| broadband | VNC | 6.05 (5.51–6.05, n=3) | 8.7 (8.39–8.71, n=3) | Salsa |
| broadband | RDP | 5.61 (5.49–6.11, n=3) | 9.53 (9.4–9.54, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 350 ms, 806 ms, 791 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (27 dB after 6 s), never (27 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (27 dB after 6 s), never (26.9 dB after 6 s), never (27 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 198 ms, 208 ms, 218 ms |
| constrained | VNC | Salsa | 3 of 3 | 1576 ms, 1446 ms, 1593 ms |
| constrained | VNC | Guacamole | 3 of 3 | 1324 ms, 1147 ms, 1697 ms |
| constrained | RDP | Guacamole | 2 of 3 | never (32 dB after 15 s), 1066 ms, 8759 ms |
| constrained | RDP | Salsa | 3 of 3 | 3862 ms, 2594 ms, 3075 ms |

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
| mobile | SSH | webtransport (won the race), –, – (4); wss (the app remembered a lost race: WSS alone), –, – (1) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (2); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (3) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.01M.08+av01.0.05M.08 (1); webtransport (won the race), v, av01.0.05M.08 (4) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 738 ms | yes | no |
| VNC | 5 s | Salsa | 2028 ms | yes | no |
| VNC | 5 s | Salsa | 661 ms | yes | no |
| VNC | 20 s | Salsa | 13074 ms | yes | no |
| VNC | 20 s | Salsa | 12694 ms | yes | no |
| VNC | 20 s | Salsa | 13212 ms | yes | no |
| VNC | 5 s | Guacamole | 3259 ms | yes | no |
| VNC | 5 s | Guacamole | 3464 ms | yes | no |
| VNC | 5 s | Guacamole | 3811 ms | yes | no |
| VNC | 20 s | Guacamole | 17292 ms | no | no |
| VNC | 20 s | Guacamole | 17664 ms | no | no |
| VNC | 20 s | Guacamole | 17797 ms | no | no |
| SSH | 20 s | Guacamole | 18137 ms | no | no |
| SSH | 20 s | Salsa | 13034 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.09 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.3 ms | 20002 kbit/s | 10004 kbit/s | 2.67 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 38 ms at the median (1–74, n=40).

## The machine while it ran

29.5 % of its CPU busy on average (66.4 % at p90, the run's own browser and both products included); the 1-minute load 1.23 on average, 3.49 at most, sampled every 5 s (n=995). The run took 83 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
