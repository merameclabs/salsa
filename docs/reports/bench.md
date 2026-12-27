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
Run `2026-12-27T04:23:52Z`: Salsa `salsa 0.2.0` at `6a447145186d`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 2 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | 301 / 307 | 292 / 281 | **528** / 2730 | Salsa 13, level 4, Guacamole 1 |
| First picture, empty cache, ms | mobile | **2515** / 4774 | **2795** / 9284 | **3216** / 10311 | Salsa 4, level 0, Guacamole 2 |
| Key to picture, ms | broadband | 34.5 / 34.5 | **40.4** / 58.1 | **44.9** / 56.6 | Salsa 16, level 2, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.757** / 3.59 | **0.902** / 1.84 | **0.918** / 1.94 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **28.1** / 33 | **34.5** / 42.4 | **34.7** / 35.4 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **53.2** / 119 | **259** / 1439 | **221** / 916 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **211** / 646 | **262** / 458 | Salsa 3, level 0, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1899** / 14659 | **1567** / 12018 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 29 | 25 / 25 | Salsa 7, level 5, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **72** / 95 | **86** / 93 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 56.6 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | 1833 / **334** | **2401** / 4181 | Salsa 1, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **1959** / 3903 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13895** / 17738 | **13112** / 17569 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **94.3** / 276 | **165** / 261 | **127** / 274 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **43.7** / 72.4 | **46.8** / 64.9 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | 75 / **68.8** | 67.1 / **55.7** | Salsa 2, level 0, Guacamole 2 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **299** / 1398 | **276** / 1398 | **321** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **28.7** / 3668 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 198, level 17, Guacamole leads 8, of 223 rows.**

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

- First picture, web client cached, VNC, `lossy-wifi`: Guacamole 400 against Salsa 498 ms
- First picture, empty cache, SSH, `lan`: Guacamole 631 against Salsa 718 ms
- First picture, empty cache, VNC, `lan`: Guacamole 575 against Salsa 652 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 446 against Salsa 2306 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 54.9 against Salsa 87.6 kbit/s
- Time to sharp (45 dB) after motion stops, VNC, `constrained`: Guacamole 334 against Salsa 1833 ms
- Browser CPU, video in a window, VNC, `broadband`: Guacamole 68.8 against Salsa 75 % of a core
- Browser CPU, video in a window, RDP, `broadband`: Guacamole 55.7 against Salsa 67.1 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 334 (274–390, n=5) | 15325 (259–30413, n=4) | Salsa |
| lan | VNC | 229 (210–287, n=5) | 245 (237–266, n=5) | Salsa |
| lan | RDP | 461 (458–533, n=5) | 2638 (2619–2658, n=5) | Salsa |
| broadband | SSH | 301 (262–344, n=5) | 307 (301–440, n=5) | level |
| broadband | VNC | 292 (282–328, n=5) | 281 (266–296, n=5) | level |
| broadband | RDP | 528 (501–632, n=5) | 2730 (2609–2736, n=5) | Salsa |
| transcontinental | SSH | 588 (581–669, n=5) | 703 (702–715, n=5) | Salsa |
| transcontinental | VNC | 592 (539–599, n=5) | 803 (791–805, n=5) | Salsa |
| transcontinental | RDP | 799 (784–885, n=5) | 3304 (3294–3315, n=5) | Salsa |
| lossy-wifi | SSH | 404 (357–443, n=5) | 416 (376–434, n=5) | level |
| lossy-wifi | VNC | 498 (376–717, n=5) | 400 (382–447, n=5) | Guacamole |
| lossy-wifi | RDP | 912 (696–1023, n=5) | 2859 (2848–3038, n=5) | Salsa |
| mobile | SSH | 926 (860–1047, n=5) | 891 (876–910, n=5) | level |
| mobile | VNC | 849 (823–1003, n=5) | 1095 (1069–1178, n=5) | Salsa |
| mobile | RDP | 1134 (976–1633, n=5) | 3558 (3505–3729, n=5) | Salsa |
| constrained | SSH | 994 (962–1020, n=5) | 1231 (1223–1234, n=5) | Salsa |
| constrained | VNC | 1327 (1310–1341, n=5) | 1873 (1818–1878, n=5) | Salsa |
| constrained | RDP | 1579 (1502–1756, n=5) | 4106 (4098–4324, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 718 (717–760, n=3) | 631 (593–638, n=3) | Guacamole |
| lan | VNC | 652 (597–697, n=3) | 575 (569–626, n=3) | Guacamole |
| lan | RDP | 888 (864–937, n=3) | 2993 (2940–3051, n=3) | Salsa |
| mobile | SSH | 2515 (2489–2541, n=2) | 4774 (4750–4798, n=2) | Salsa |
| mobile | VNC | 2795 (2498–3093, n=2) | 9284 (9251–9317, n=2) | Salsa |
| mobile | RDP | 3216 (3078–3354, n=2) | 10311 (8953–11670, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 362 (362–365, n=3) | 2185 (2181–2186, n=3) | Salsa |
| lan | VNC | 433 (432–437, n=3) | 2247 (2191–2266, n=3) | Salsa |
| lan | RDP | 480 (478–483, n=3) | 2200 (2190–2231, n=3) | Salsa |
| mobile | SSH | 371 (371–371, n=2) | 1862 (1792–1932, n=2) | Salsa |
| mobile | VNC | 386 (375–396, n=2) | 1883 (1821–1944, n=2) | Salsa |
| mobile | RDP | 407 (406–408, n=2) | 2300 (2282–2318, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 31 (31–31, n=2) | Salsa |
| mobile | VNC | 21 (21–21, n=2) | 31 (31–31, n=2) | Salsa |
| mobile | RDP | 21 (21–21, n=2) | 34.5 (34–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 299 (299–315, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 276 (276–302, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 321 (276–323, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 299 (299–299, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 276 (276–276, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1170 (1170–1170, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1083 (1083–1083, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1083 (1083–1083, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1170 (1170–1170, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1083 (1083–1083, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1083 (1083–1083, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 11.7 (8.43–20.1, n=20) | 18.9 (11.1–43.4, n=20) | Salsa |
| lan | VNC | 23.8 (17.8–31.4, n=20) | 40.1 (28.9–47.5, n=20) | Salsa |
| lan | RDP | 27.2 (21.8–30.7, n=20) | 38.1 (33.3–43.9, n=20) | Salsa |
| broadband | SSH | 34.5 (28.5–38.9, n=20) | 34.5 (29.5–48.4, n=20) | level |
| broadband | VNC | 40.4 (36–49.3, n=20) | 58.1 (50.5–63.7, n=20) | Salsa |
| broadband | RDP | 44.9 (39.6–48.9, n=20) | 56.6 (49.8–67.2, n=20) | Salsa |
| transcontinental | SSH | 11.4 (6.42–19.6, n=20) | 137 (132–151, n=20) | Salsa |
| transcontinental | VNC | 146 (142–149, n=10) | 156 (149–161, n=10) | Salsa |
| transcontinental | RDP | 143 (138–150, n=10) | 160 (154–163, n=10) | Salsa |
| lossy-wifi | SSH | 15.1 (6.36–19.3, n=20) | 56.1 (51.8–61.2, n=20) | Salsa |
| lossy-wifi | VNC | 59.9 (55.4–69.7, n=10) | 72.9 (65.9–81.5, n=10) | Salsa |
| lossy-wifi | RDP | 65.2 (62.2–73.1, n=10) | 75.2 (70.8–85, n=10) | Salsa |
| mobile | SSH | 11.3 (5.92–17.7, n=20) | 178 (150–200, n=20) | Salsa |
| mobile | VNC | 166 (155–182, n=10) | 195 (178–216, n=10) | Salsa |
| mobile | RDP | 186 (152–209, n=10) | 192 (173–203, n=10) | level |
| constrained | SSH | 12.7 (5.62–21.9, n=20) | 263 (259–273, n=20) | Salsa |
| constrained | VNC | 273 (270–280, n=10) | 289 (281–295, n=10) | Salsa |
| constrained | RDP | 270 (266–275, n=10) | 289 (281–293, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.757 (0.721–0.805, n=6) | 3.64 (3.55–3.68, n=6) | Salsa |
| lan | VNC | 0.902 (0.676–1.18, n=6) | 1.84 (1.78–1.87, n=6) | Salsa |
| lan | RDP | 0.918 (0.692–1.09, n=6) | 1.88 (1.73–2.06, n=6) | Salsa |
| broadband | SSH | 0.757 (0.669–0.805, n=6) | 3.59 (3.49–3.68, n=6) | Salsa |
| broadband | VNC | 0.902 (0.676–1.07, n=6) | 1.84 (1.73–1.98, n=6) | Salsa |
| broadband | RDP | 0.918 (0.692–1.14, n=6) | 1.94 (1.73–1.97, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.33 (1.31–1.36, n=6) | 4.26 (4.22–4.3, n=6) | Salsa |
| lan | VNC | 1.46 (1.28–1.69, n=6) | 2.96 (2.88–2.98, n=6) | Salsa |
| lan | RDP | 1.46 (1.28–1.58, n=6) | 3 (2.85–3.02, n=6) | Salsa |
| broadband | SSH | 1.32 (1.28–1.42, n=6) | 4.22 (4.17–4.3, n=6) | Salsa |
| broadband | VNC | 1.46 (1.28–1.58, n=6) | 2.94 (2.8–3.02, n=6) | Salsa |
| broadband | RDP | 1.46 (1.28–1.63, n=6) | 2.96 (2.8–3, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.1 (14.5–15.2, n=3) | 32.3 (31.5–32.3, n=3) | Salsa |
| lan | VNC | 34.4 (34.4–34.4, n=3) | 41.9 (41.9–42.7, n=3) | Salsa |
| lan | RDP | 27.4 (27.3–27.6, n=3) | 35.2 (34.9–35.4, n=3) | Salsa |
| broadband | SSH | 28.1 (27.5–28.1, n=3) | 33 (32.4–33.1, n=3) | Salsa |
| broadband | VNC | 34.5 (34.4–35, n=3) | 42.4 (42.1–42.8, n=3) | Salsa |
| broadband | RDP | 34.7 (34.5–34.8, n=3) | 35.4 (34.9–35.6, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.6 (15.2–15.7, n=3) | 26.7 (26.6–27, n=3) | Salsa |
| lan | VNC | 20.5 (20.5–20.6, n=3) | 26.8 (26.4–26.9, n=3) | Salsa |
| lan | RDP | 21.9 (21.9–22, n=3) | 26.4 (26.3–26.5, n=3) | Salsa |
| broadband | SSH | 22.7 (22.4–22.8, n=3) | 26.7 (26.3–26.8, n=3) | Salsa |
| broadband | VNC | 20.6 (20.2–20.7, n=3) | 26.6 (26.6–26.7, n=3) | Salsa |
| broadband | RDP | 20.1 (19.8–20.1, n=3) | 26.4 (26.3–26.4, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 52.5 (52.2–52.7, n=3) | 113 (112–113, n=3) | Salsa |
| lan | VNC | 286 (244–287, n=3) | 1485 (1464–1493, n=3) | Salsa |
| lan | RDP | 136 (136–137, n=3) | 924 (921–928, n=3) | Salsa |
| broadband | SSH | 53.2 (53.1–53.6, n=3) | 119 (118–119, n=3) | Salsa |
| broadband | VNC | 259 (242–274, n=3) | 1439 (1425–1440, n=3) | Salsa |
| broadband | RDP | 221 (209–239, n=3) | 916 (915–926, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.9 (15.8–16.3, n=3) | 38.4 (38.1–38.6, n=3) | Salsa |
| lan | VNC | 12.5 (12.2–13, n=3) | 54.4 (54–54.5, n=3) | Salsa |
| lan | RDP | 24.1 (23.9–25, n=3) | 35.4 (35.4–35.5, n=3) | Salsa |
| broadband | SSH | 15.4 (15.4–15.5, n=3) | 39 (38.8–39.3, n=3) | Salsa |
| broadband | VNC | 12.3 (12.3–12.6, n=3) | 52.4 (52.1–52.9, n=3) | Salsa |
| broadband | RDP | 12.8 (12.4–12.8, n=3) | 36.1 (36.1–36.6, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 196 (193–196, n=3) | 658 (656–663, n=3) | Salsa |
| lan | RDP | 2306 (2303–2337, n=3) | 446 (444–452, n=3) | Guacamole |
| broadband | VNC | 211 (197–217, n=3) | 646 (645–651, n=3) | Salsa |
| broadband | RDP | 262 (250–286, n=3) | 458 (446–459, n=3) | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 63.6 (62.9–64.9, n=3) | 67.8 (67.6–67.9, n=3) | Salsa |
| lan | RDP | 87.6 (85.9–89.5, n=3) | 54.9 (54.4–55.2, n=3) | Guacamole |
| broadband | VNC | 56.8 (56.6–57.1, n=3) | 66.9 (66.4–67.1, n=3) | Salsa |
| broadband | RDP | 52.5 (50.6–52.6, n=3) | 55.2 (55.1–55.3, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 2038 (1941–2063, n=3) | 14971 (14653–15019, n=3) | Salsa |
| lan | RDP | 1852 (1848–1856, n=3) | 12109 (11983–12136, n=3) | Salsa |
| broadband | VNC | 1899 (1860–2070, n=3) | 14659 (13911–14754, n=3) | Salsa |
| broadband | RDP | 1567 (1553–1725, n=3) | 12018 (11981–12042, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 25.6 (25.5–25.7, n=3) | 173 (169–187, n=3) | Salsa |
| lan | RDP | 42.2 (41–42.3, n=3) | 136 (132–140, n=3) | Salsa |
| broadband | VNC | 24.7 (24.2–25.5, n=3) | 161 (139–162, n=3) | Salsa |
| broadband | RDP | 20.3 (20.2–21.5, n=3) | 110 (110–119, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (29.5–30, n=9) | 29 (28.5–30, n=9) | level |
| lan | RDP | 25 (25–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (29.5–30, n=9) | 29 (26–29.5, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (24.5–25, n=9) | level |
| transcontinental | VNC | 29.5 (28.5–30, n=3) | 25.5 (24.5–27, n=3) | Salsa |
| transcontinental | RDP | 24.5 (24.5–25.5, n=3) | 24.5 (24–25, n=3) | level |
| lossy-wifi | VNC | 26 (23.5–26.5, n=3) | 8.5 (6–9, n=3) | Salsa |
| lossy-wifi | RDP | 23 (22.5–23.5, n=3) | 8 (8–9.5, n=3) | Salsa |
| mobile | VNC | 25 (18–26, n=3) | 4.5 (4.5–5, n=3) | Salsa |
| mobile | RDP | 20.5 (19.5–22, n=3) | 4.5 (3–6.5, n=3) | Salsa |
| constrained | VNC | 29 (28–30, n=3) | 2 (2–2.5, n=3) | Salsa |
| constrained | RDP | 22.5 (21–26.5, n=3) | 2 (2–4.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 50 (33.3–66.7, n=9) | 66.7 (50–83.3, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | VNC | 50 (50–50, n=9) | 66.7 (50–83.3, n=9) | Salsa |
| broadband | RDP | 66.7 (50–66.7, n=9) | 66.7 (50–66.7, n=9) | level |
| transcontinental | VNC | 66.7 (66.7–100, n=3) | 83.3 (50–83.3, n=3) | Salsa |
| transcontinental | RDP | 66.7 (50–83.3, n=3) | 66.7 (66.7–66.7, n=3) | level |
| lossy-wifi | VNC | 117 (100–150, n=3) | 200 (167–300, n=3) | Salsa |
| lossy-wifi | RDP | 100 (100–133, n=3) | 183 (167–267, n=3) | Salsa |
| mobile | VNC | 183 (83.3–450, n=3) | 283 (250–350, n=3) | Salsa |
| mobile | RDP | 250 (183–250, n=3) | 433 (350–617, n=3) | Salsa |
| constrained | VNC | 117 (100–117, n=3) | 533 (517–650, n=3) | Salsa |
| constrained | RDP | 133 (83.3–383, n=3) | 533 (485–783, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 40 (35–47, n=9) | 82 (72–89, n=9) | Salsa |
| lan | RDP | 37 (33–49, n=9) | 80 (79–82, n=9) | Salsa |
| broadband | VNC | 72 (52–73, n=9) | 95 (93–108, n=9) | Salsa |
| broadband | RDP | 86 (70–92, n=9) | 93 (92–108, n=9) | Salsa |
| transcontinental | VNC | 119 (119–119, n=3) | 166 (166–167, n=3) | Salsa |
| transcontinental | RDP | 140 (140–141, n=3) | 176 (162–177, n=3) | Salsa |
| lossy-wifi | VNC | 68 (68–68, n=3) | 192 (174–391, n=3) | Salsa |
| lossy-wifi | RDP | 109 (93–109, n=3) | 264 (214–430, n=3) | Salsa |
| mobile | VNC | 119 (102–119, n=3) | 598 (498–898, n=3) | Salsa |
| mobile | RDP | 142 (141–158, n=3) | 1261 (944–3778, n=3) | Salsa |
| constrained | VNC | 178 (178–194, n=3) | 5282 (3382–7149, n=3) | Salsa |
| constrained | RDP | 191 (191–191, n=3) | 5335 (3534–6533, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–27, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 56.6 (31.4–56.6, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (32–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.975 (0.974–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 1 (0.983–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (0.985–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 47.4 (47.1–48.6, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.7 (46.7–46.7, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 100 (85.6–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (83–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 326 (325–331, n=3) | – | – |
| lan | RDP | 326 (326–331, n=3) | – | – |
| constrained | VNC | 1833 (349–3014, n=3) | 334 (331–337, n=2) | Guacamole |
| constrained | RDP | 2401 (331–2406, n=3) | 4181 (322–8039, n=2) | Salsa |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 1959 (610–1973, n=3) | 3903 (3334–3965, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 13112 (13104–14114, n=3) | 17569 (17319–17776, n=3) | Salsa |
| broadband | SSH | 13895 | 17738 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 28.7 (27.3–29.3, n=3) | 3668 (3492–3716, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 51 | 219 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 94.3 | 276 | Salsa |
| lan | VNC | 165 | 261 | Salsa |
| lan | RDP | 127 | 274 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.14 (0.131–0.147, n=6) | 0.375 (0.3–0.428, n=6) | Salsa |
| lan | VNC | 0.153 (0.126–0.164, n=6) | 0.194 (0.14–0.226, n=6) | Salsa |
| lan | RDP | 0.146 (0.127–0.155, n=6) | 0.207 (0.178–0.224, n=6) | Salsa |
| broadband | SSH | 0.145 (0.141–0.146, n=6) | 0.253 (0.24–0.26, n=6) | Salsa |
| broadband | VNC | 0.178 (0.165–0.191, n=6) | 0.246 (0.227–0.304, n=6) | Salsa |
| broadband | RDP | 0.176 (0.171–0.195, n=6) | 0.245 (0.219–0.268, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.2 (1.07–1.23, n=3) | 2.26 (2.21–3.12, n=3) | Salsa |
| lan | VNC | 1.78 (1.76–1.97, n=3) | 2.9 (2.41–3.67, n=3) | Salsa |
| lan | RDP | 1.94 (1.53–2.02, n=3) | 2.63 (2.58–2.68, n=3) | Salsa |
| broadband | SSH | 1.66 (1.5–1.72, n=3) | 1.8 (1.53–1.95, n=3) | Salsa |
| broadband | VNC | 2.04 (2.04–2.09, n=3) | 2.93 (2.87–3, n=3) | Salsa |
| broadband | RDP | 2.27 (2.2–2.34, n=3) | 3.05 (2.97–3.19, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 2.96 (2.94–3.07, n=3) | 22.2 (20.7–22.5, n=3) | Salsa |
| lan | VNC | 12.7 (12.6–13.5, n=3) | 19.4 (18–19.4, n=3) | Salsa |
| lan | RDP | 6.04 (6.03–6.12, n=3) | 12.1 (11.8–12.4, n=3) | Salsa |
| broadband | SSH | 3 (2.62–3.08, n=3) | 20.3 (20–20.7, n=3) | Salsa |
| broadband | VNC | 13.3 (12.9–13.8, n=3) | 18.9 (18.7–19, n=3) | Salsa |
| broadband | RDP | 11.6 (11.4–11.9, n=3) | 13 (12.6–13.2, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 27.3 (27–28.6, n=3) | 34.7 (34.6–36.1, n=3) | Salsa |
| lan | RDP | 21.9 (21.7–22.5, n=3) | 34.4 (32.6–34.7, n=3) | Salsa |
| broadband | VNC | 30.1 (29.2–30.6, n=3) | 36.3 (36–38.7, n=3) | Salsa |
| broadband | RDP | 38.4 (36.8–38.7, n=3) | 37.7 (36.6–39.6, n=3) | level |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 32.7 (32.1–35.6, n=3) | 71.1 (70.2–73.1, n=3) | Salsa |
| lan | RDP | 17.3 (17.2–17.3, n=3) | 62.1 (61.3–62.7, n=3) | Salsa |
| broadband | VNC | 43.7 (42.4–44.1, n=3) | 72.4 (71–74.7, n=3) | Salsa |
| broadband | RDP | 46.8 (46.3–47, n=3) | 64.9 (62.3–68.4, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 5.76 (5.67–6.55, n=3) | 7.17 (6.93–7.77, n=3) | Salsa |
| lan | VNC | 6.04 (5.32–6.04, n=3) | 9.12 (8.09–9.74, n=3) | Salsa |
| lan | RDP | 6.24 (6.21–7.4, n=3) | 8.65 (8.55–8.82, n=3) | Salsa |
| broadband | SSH | 7.6 (6.68–7.78, n=3) | 7.42 (6.78–8.26, n=3) | level |
| broadband | VNC | 6.62 (5.42–6.71, n=3) | 11.2 (10.4–11.3, n=3) | Salsa |
| broadband | RDP | 8.27 (7.54–8.29, n=3) | 10.4 (10–10.7, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.8 (59.4–63.9, n=3) | 64.2 (62.9–64.4, n=3) | Salsa |
| lan | RDP | 38 (37.8–38.3, n=3) | 49.4 (48.1–49.5, n=3) | Salsa |
| broadband | VNC | 75 (70.5–75.3, n=3) | 68.8 (68.6–72.5, n=3) | Guacamole |
| broadband | RDP | 67.1 (66.4–68.5, n=3) | 55.7 (53.4–58.6, n=3) | Guacamole |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 6.32 (5.43–6.34, n=3) | 8.14 (8.13–8.27, n=3) | Salsa |
| lan | VNC | 4.96 (4.94–5.01, n=3) | 8.31 (8.09–8.38, n=3) | Salsa |
| lan | RDP | 5.03 (5.03–5.11, n=3) | 8.12 (8.12–8.28, n=3) | Salsa |
| broadband | SSH | 6.37 (6.23–7.04, n=3) | 8.1 (8.09–8.15, n=3) | Salsa |
| broadband | VNC | 4.96 (4.95–5.01, n=3) | 8.4 (8.11–8.63, n=3) | Salsa |
| broadband | RDP | 5.09 (5.05–5.1, n=3) | 8.27 (8.25–8.89, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.51 (5.48–5.54, n=3) | 8.83 (8.51–9.02, n=3) | Salsa |
| lan | RDP | 5.86 (5.82–5.91, n=3) | 8.54 (8.47–9.44, n=3) | Salsa |
| broadband | VNC | 5.5 (5.49–5.57, n=3) | 8.63 (8.37–8.66, n=3) | Salsa |
| broadband | RDP | 5.61 (5.5–5.64, n=3) | 9.42 (8.81–9.6, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 326 ms, 331 ms, 325 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (27 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.9 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 331 ms, 326 ms, 326 ms |
| constrained | VNC | Salsa | 3 of 3 | 3014 ms, 349 ms, 1833 ms |
| constrained | VNC | Guacamole | 2 of 3 | 337 ms, 331 ms, never (31.4 dB after 15 s) |
| constrained | RDP | Guacamole | 2 of 3 | never (32 dB after 15 s), 8039 ms, 322 ms |
| constrained | RDP | Salsa | 3 of 3 | 331 ms, 2401 ms, 2406 ms |

## Sessions that failed

| Profile | Protocol | Product | During | The product's word for it |
|---|---|---|---|---|
| lan | SSH | Guacamole | an open | Disconnected You have been disconnected. HomeReconnectLogout |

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
| mobile | SSH | webtransport (won the race), –, – (4); wss (the app remembered a lost race: WSS alone), –, – (1) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (2); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (3) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.01M.08+av01.0.05M.08 (1); webtransport (won the race), v, av01.0.05M.08 (4) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 1959 ms | yes | no |
| VNC | 5 s | Salsa | 1973 ms | yes | no |
| VNC | 5 s | Salsa | 610 ms | yes | no |
| VNC | 20 s | Salsa | 14114 ms | yes | no |
| VNC | 20 s | Salsa | 13104 ms | yes | no |
| VNC | 20 s | Salsa | 13112 ms | yes | no |
| VNC | 5 s | Guacamole | 3334 ms | yes | no |
| VNC | 5 s | Guacamole | 3965 ms | yes | no |
| VNC | 5 s | Guacamole | 3903 ms | yes | no |
| VNC | 20 s | Guacamole | 17319 ms | no | no |
| VNC | 20 s | Guacamole | 17569 ms | no | no |
| VNC | 20 s | Guacamole | 17776 ms | no | no |
| SSH | 20 s | Guacamole | 17738 ms | no | no |
| SSH | 20 s | Salsa | 13895 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.03 ms | – | – | 0 % | yes |
| `broadband` | 20 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.1 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 5005 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 39.5 ms at the median (21–86, n=40).

## The machine while it ran

29.6 % of its CPU busy on average (68.2 % at p90, the run's own browser and both products included); the 1-minute load 1.45 on average, 3.81 at most, sampled every 5 s (n=1105). The run took 92.3 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
