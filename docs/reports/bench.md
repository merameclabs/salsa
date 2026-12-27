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
Run `2026-12-27T01:15:02Z`: Salsa `salsa 0.2.0` at `e6fdec91d2dc`; Guacamole (docker mode: guacd guacamole/guacd:1.6.0@sha256:8974eaa9ba32f713daf311e7cc8cd7e4cdfba1edea39eed75524e78ef4b08f4f, guacamole guacamole/guacamole:1.6.0@sha256:f344085e618bb05e22b964b0208dbd06d3468275bac70206f93805245e067b40, nginx 1.30.6); chromium 158.0.8127.88 (chrome), headless; 2 cores, x86_64, Linux 7.0.0-1020-azure.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | 587 / **465** | 464 / **412** | **865** / 2970 | Salsa 11, level 0, Guacamole 7 |
| First picture, empty cache, ms | mobile | **3632** / 9012 | **3502** / 6475 | **3494** / 15053 | Salsa 4, level 1, Guacamole 1 |
| Key to picture, ms | broadband | 36.6 / **34.5** | **45.4** / 62.9 | **48** / 62.7 | Salsa 17, level 0, Guacamole 1 |
| Bandwidth down, idle, kbit/s | broadband | **0.767** / 3.59 | **0.995** / 1.93 | **0.823** / 1.92 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **27.1** / 32.5 | **33.2** / 42.2 | **33.4** / 35.3 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **49.3** / 99.3 | **281** / 1201 | **256** / 905 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **200** / 531 | **163** / 396 | Salsa 3, level 0, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1527** / 8715 | **1382** / 8598 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 18 / **19** | **18** / 16.5 | Salsa 10, level 0, Guacamole 2 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 338 / **181** | 292 / 305 | Salsa 5, level 2, Guacamole 5 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 28.2 | **60.7** / 51.8 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | – | 1027 / **415** | Salsa 0, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **1926** / 4718 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **14290** / 18112 | **12997** / 17672 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **94.5** / 265 | **160** / 250 | **128** / 261 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **80.4** / 86.4 | **89.9** / 95.6 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | 87.9 / **71.4** | 72.1 / **62.8** | Salsa 0, level 1, Guacamole 3 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **298** / 1398 | **295** / 1398 | **274** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **46.1** / 6586 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **221** / 924 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 187, level 10, Guacamole leads 25, of 222 rows.**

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

- First picture, web client cached, SSH, `lan`: Guacamole 440 against Salsa 492 ms
- First picture, web client cached, VNC, `lan`: Guacamole 408 against Salsa 434 ms
- First picture, web client cached, SSH, `broadband`: Guacamole 465 against Salsa 587 ms
- First picture, web client cached, VNC, `broadband`: Guacamole 412 against Salsa 464 ms
- First picture, web client cached, SSH, `transcontinental`: Guacamole 788 against Salsa 845 ms
- First picture, web client cached, SSH, `lossy-wifi`: Guacamole 492 against Salsa 571 ms
- First picture, web client cached, VNC, `lossy-wifi`: Guacamole 557 against Salsa 600 ms
- First picture, empty cache, VNC, `lan`: Guacamole 1023 against Salsa 1122 ms
- Key to picture, SSH, `broadband`: Guacamole 34.5 against Salsa 36.6 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 377 against Salsa 1979 kbit/s
- Bandwidth up, a window dragged, VNC, `lan`: Guacamole 56.4 against Salsa 63.7 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 49 against Salsa 153 kbit/s
- Bandwidth up, video in a window, RDP, `lan`: Guacamole 78.6 against Salsa 97.3 kbit/s
- Motion: distinct frames shown, VNC, `lan`: Guacamole 19.5 against Salsa 17 fps
- Motion: distinct frames shown, VNC, `broadband`: Guacamole 19 against Salsa 18 fps
- Motion: age of the frame shown, less the target's own delay, VNC, `lan`: Guacamole 192 against Salsa 266 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `broadband`: Guacamole 181 against Salsa 338 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `transcontinental`: Guacamole 251 against Salsa 413 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `lossy-wifi`: Guacamole 185 against Salsa 494 ms
- Motion: age of the frame shown, less the target's own delay, RDP, `lossy-wifi`: Guacamole 266 against Salsa 342 ms
- Time to sharp (45 dB) after motion stops, RDP, `constrained`: Guacamole 415 against Salsa 1027 ms
- Server CPU, a window dragged, RDP, `broadband`: Guacamole 62.6 against Salsa 69 % of a core
- Browser CPU, video in a window, VNC, `lan`: Guacamole 72 against Salsa 86.8 % of a core
- Browser CPU, video in a window, VNC, `broadband`: Guacamole 71.4 against Salsa 87.9 % of a core
- Browser CPU, video in a window, RDP, `broadband`: Guacamole 62.8 against Salsa 72.1 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 492 (420–585, n=5) | 440 (435–30558, n=5) | Guacamole |
| lan | VNC | 434 (388–482, n=5) | 408 (346–493, n=5) | Guacamole |
| lan | RDP | 738 (679–760, n=5) | 2838 (2825–2849, n=5) | Salsa |
| broadband | SSH | 587 (460–873, n=5) | 465 (387–478, n=5) | Guacamole |
| broadband | VNC | 464 (398–719, n=5) | 412 (395–459, n=5) | Guacamole |
| broadband | RDP | 865 (682–1017, n=5) | 2970 (2816–3071, n=5) | Salsa |
| transcontinental | SSH | 845 (764–890, n=5) | 788 (770–793, n=5) | Guacamole |
| transcontinental | VNC | 795 (751–860, n=5) | 845 (825–852, n=5) | Salsa |
| transcontinental | RDP | 1076 (971–1165, n=5) | 3401 (3391–3449, n=5) | Salsa |
| lossy-wifi | SSH | 571 (541–651, n=5) | 492 (485–1550, n=5) | Guacamole |
| lossy-wifi | VNC | 600 (486–645, n=5) | 557 (474–638, n=5) | Guacamole |
| lossy-wifi | RDP | 1091 (815–1323, n=5) | 3003 (2966–3157, n=5) | Salsa |
| mobile | SSH | 885 (848–1044, n=5) | 963 (936–1170, n=5) | Salsa |
| mobile | VNC | 971 (863–1042, n=5) | 1137 (1112–1271, n=5) | Salsa |
| mobile | RDP | 1272 (1187–2429, n=5) | 3741 (3653–4258, n=5) | Salsa |
| constrained | SSH | 1133 (1117–1544, n=5) | 1289 (1273–1327, n=5) | Salsa |
| constrained | VNC | 1651 (1475–1946, n=5) | 1875 (1839–2097, n=5) | Salsa |
| constrained | RDP | 1824 (1765–2054, n=5) | 4458 (4396–4538, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1102 (946–1216, n=3) | 1075 (959–1079, n=3) | level |
| lan | VNC | 1122 (1079–1391, n=3) | 1023 (852–1056, n=3) | Guacamole |
| lan | RDP | 1485 (1379–1578, n=3) | 3482 (3397–3754, n=3) | Salsa |
| mobile | SSH | 3632 (3109–4154, n=2) | 9012 (6318–11706, n=2) | Salsa |
| mobile | VNC | 3502 (3419–3585, n=2) | 6475 (6468–6483, n=2) | Salsa |
| mobile | RDP | 3494 (3239–3748, n=2) | 15053 (14047–16059, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 362 (361–364, n=3) | 2189 (2184–2211, n=3) | Salsa |
| lan | VNC | 380 (362–403, n=3) | 2248 (2238–2250, n=3) | Salsa |
| lan | RDP | 475 (475–477, n=3) | 2209 (2196–2247, n=3) | Salsa |
| mobile | SSH | 371 (371–371, n=2) | 2253 (2252–2253, n=2) | Salsa |
| mobile | VNC | 386 (385–387, n=2) | 2287 (2286–2288, n=2) | Salsa |
| mobile | RDP | 414 (404–425, n=2) | 2269 (2253–2285, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (18–18, n=3) | 35 (35–35, n=3) | Salsa |
| lan | VNC | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| lan | RDP | 21 (21–21, n=3) | 35 (35–35, n=3) | Salsa |
| mobile | SSH | 18 (18–18, n=2) | 34 (34–34, n=2) | Salsa |
| mobile | VNC | 20.5 (20–21, n=2) | 35 (35–35, n=2) | Salsa |
| mobile | RDP | 21 (21–21, n=2) | 35 (35–35, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 298 (298–319, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 295 (276–300, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 274 (274–274, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 299 (299–299, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 274 (274–274, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 274 (274–274, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1169 (1169–1169, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1076 (1076–1076, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1076 (1076–1076, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1169 (1169–1169, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1076 (1076–1076, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1076 (1076–1076, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 19.2 (11.2–23.3, n=20) | 22 (14.1–33.7, n=20) | Salsa |
| lan | VNC | 23.1 (19.1–32.1, n=20) | 42.6 (35.9–64.8, n=20) | Salsa |
| lan | RDP | 25.8 (18.8–31, n=20) | 42.8 (34.9–49.3, n=20) | Salsa |
| broadband | SSH | 36.6 (30.4–53.2, n=20) | 34.5 (30.1–48.7, n=20) | Guacamole |
| broadband | VNC | 45.4 (41.4–52.1, n=20) | 62.9 (53–68.2, n=20) | Salsa |
| broadband | RDP | 48 (39.5–53.7, n=20) | 62.7 (53.2–73.3, n=20) | Salsa |
| transcontinental | SSH | 13.2 (6.24–20.5, n=20) | 139 (130–144, n=20) | Salsa |
| transcontinental | VNC | 146 (141–152, n=10) | 159 (153–167, n=10) | Salsa |
| transcontinental | RDP | 153 (146–155, n=10) | 166 (155–170, n=10) | Salsa |
| lossy-wifi | SSH | 13.3 (7.17–21.2, n=20) | 58.4 (51.3–77.7, n=20) | Salsa |
| lossy-wifi | VNC | 67.9 (59.9–77.6, n=10) | 80 (72.5–89.2, n=10) | Salsa |
| lossy-wifi | RDP | 70.7 (64.6–78.5, n=10) | 78.5 (73.2–87.3, n=10) | Salsa |
| mobile | SSH | 11.7 (7.15–21.3, n=20) | 171 (157–193, n=20) | Salsa |
| mobile | VNC | 174 (152–203, n=10) | 192 (177–212, n=10) | Salsa |
| mobile | RDP | 178 (166–190, n=10) | 199 (182–225, n=10) | Salsa |
| constrained | SSH | 11.5 (6.04–18.3, n=20) | 265 (258–280, n=20) | Salsa |
| constrained | VNC | 275 (270–284, n=10) | 291 (286–305, n=10) | Salsa |
| constrained | RDP | 275 (270–282, n=10) | 294 (285–296, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.764 (0.624–0.858, n=6) | 3.57 (3.02–3.63, n=6) | Salsa |
| lan | VNC | 0.902 (0.676–1.18, n=6) | 1.88 (1.69–2.13, n=6) | Salsa |
| lan | RDP | 0.823 (0.64–1.18, n=6) | 1.89 (1.78–2, n=6) | Salsa |
| broadband | SSH | 0.767 (0.668–1.23, n=6) | 3.59 (3.49–3.68, n=6) | Salsa |
| broadband | VNC | 0.995 (0.624–1.16, n=6) | 1.93 (1.73–1.98, n=6) | Salsa |
| broadband | RDP | 0.823 (0.639–1.06, n=6) | 1.92 (1.78–1.92, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.34 (1.23–1.47, n=6) | 4.25 (4.21–4.27, n=6) | Salsa |
| lan | VNC | 1.46 (1.28–1.69, n=6) | 2.95 (2.81–3.04, n=6) | Salsa |
| lan | RDP | 1.36 (1.23–1.67, n=6) | 2.98 (2.86–3.07, n=6) | Salsa |
| broadband | SSH | 1.35 (1.28–1.63, n=6) | 4.24 (4.17–4.3, n=6) | Salsa |
| broadband | VNC | 1.49 (1.23–1.67, n=6) | 3 (2.8–3.02, n=6) | Salsa |
| broadband | RDP | 1.36 (1.23–1.63, n=6) | 2.95 (2.85–2.96, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15 (14.5–15.1, n=3) | 30.4 (30.2–30.6, n=3) | Salsa |
| lan | VNC | 33.2 (32.6–33.2, n=3) | 41.7 (41.7–41.8, n=3) | Salsa |
| lan | RDP | 28.1 (28–28.2, n=3) | 35.4 (34.4–36, n=3) | Salsa |
| broadband | SSH | 27.1 (27–27.6, n=3) | 32.5 (31.7–33.2, n=3) | Salsa |
| broadband | VNC | 33.2 (33.2–33.5, n=3) | 42.2 (42.1–42.4, n=3) | Salsa |
| broadband | RDP | 33.4 (33.3–33.7, n=3) | 35.3 (35.3–35.6, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.8 (15.3–15.8, n=3) | 26.5 (26.3–26.6, n=3) | Salsa |
| lan | VNC | 20.6 (20.6–20.6, n=3) | 26.4 (26.2–26.7, n=3) | Salsa |
| lan | RDP | 23 (22.2–23.7, n=3) | 26.6 (26.5–27.1, n=3) | Salsa |
| broadband | SSH | 22.3 (22.2–22.3, n=3) | 27.2 (26.8–27.2, n=3) | Salsa |
| broadband | VNC | 20.5 (20.4–20.7, n=3) | 26.4 (26.2–26.9, n=3) | Salsa |
| broadband | RDP | 20 (19.7–20, n=3) | 26.5 (26.1–26.6, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 51.1 (48–51.3, n=3) | 86.1 (84.4–95.2, n=3) | Salsa |
| lan | VNC | 239 (209–247, n=3) | 1197 (1120–1214, n=3) | Salsa |
| lan | RDP | 145 (144–234, n=3) | 912 (908–921, n=3) | Salsa |
| broadband | SSH | 49.3 (48.7–49.8, n=2) | 99.3 (84.9–109, n=3) | Salsa |
| broadband | VNC | 281 (248–299, n=3) | 1201 (1178–1212, n=3) | Salsa |
| broadband | RDP | 256 (246–268, n=3) | 905 (839–910, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18 (17.3–20.5, n=3) | 34.4 (33.3–35.1, n=3) | Salsa |
| lan | VNC | 12.7 (12.7–12.7, n=3) | 44.2 (41.7–44.4, n=3) | Salsa |
| lan | RDP | 34.1 (32.9–37.2, n=3) | 35.3 (35.2–35.3, n=3) | level |
| broadband | SSH | 17 (15.7–18.3, n=2) | 32.9 (32.4–36, n=3) | Salsa |
| broadband | VNC | 12.7 (12.5–12.7, n=3) | 43.5 (43.1–43.9, n=3) | Salsa |
| broadband | RDP | 12.8 (12.7–12.9, n=3) | 34.8 (33.8–35.8, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 202 (186–210, n=3) | 525 (517–536, n=3) | Salsa |
| lan | RDP | 1979 (1913–2008, n=3) | 377 (338–396, n=3) | Guacamole |
| broadband | VNC | 200 (187–212, n=2) | 531 (517–542, n=3) | Salsa |
| broadband | RDP | 163 | 396 (358–403, n=3) | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 63.7 (63.1–64.7, n=3) | 56.4 (55.6–57.2, n=3) | Guacamole |
| lan | RDP | 153 (150–155, n=3) | 49 (44.7–51.1, n=3) | Guacamole |
| broadband | VNC | 55.6 (54.4–56.9, n=2) | 55.9 (55.2–57.3, n=3) | level |
| broadband | RDP | 41.1 | 50.6 (46.7–50.9, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1699 (1652–1730, n=3) | 8784 (7424–9710, n=3) | Salsa |
| lan | RDP | 1913 (1901–2016, n=3) | 7761 (6975–8325, n=3) | Salsa |
| broadband | VNC | 1527 (1512–1720, n=3) | 8715 (8485–9328, n=3) | Salsa |
| broadband | RDP | 1382 (1361–1416, n=3) | 8598 (6687–9237, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 26.3 (24.7–26.8, n=3) | 91.6 (76–94.5, n=3) | Salsa |
| lan | RDP | 97.3 (94.8–102, n=3) | 78.6 (67.4–80.1, n=3) | Guacamole |
| broadband | VNC | 20.2 (19.9–21.6, n=3) | 74.1 (73.7–80.5, n=3) | Salsa |
| broadband | RDP | 18.1 (17.3–18.2, n=3) | 74 (61.2–79.1, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 17 (16.5–20.5, n=9) | 19.5 (18.5–21.5, n=9) | Guacamole |
| lan | RDP | 25 (24–25, n=9) | 16.2 (15–18, n=10) | Salsa |
| broadband | VNC | 18 (16–18.5, n=9) | 19 (18–20.5, n=9) | Guacamole |
| broadband | RDP | 18 (16.5–19.5, n=9) | 16.5 (15.5–20.5, n=9) | Salsa |
| transcontinental | VNC | 19 (17.5–20, n=3) | 17 (15–17.5, n=3) | Salsa |
| transcontinental | RDP | 17.5 (14–17.5, n=3) | 14 (13.5–15, n=3) | Salsa |
| lossy-wifi | VNC | 15 (14–16, n=3) | 9.5 (8–11, n=3) | Salsa |
| lossy-wifi | RDP | 16 (13.5–16.5, n=3) | 8 (6.5–10.5, n=3) | Salsa |
| mobile | VNC | 18.5 (14–19.5, n=3) | 5 (4.5–5, n=3) | Salsa |
| mobile | RDP | 14 (14–20, n=3) | 5 (5–6, n=3) | Salsa |
| constrained | VNC | 22 (16.5–22.5, n=3) | 4.5 (4–5, n=3) | Salsa |
| constrained | RDP | 17.5 (17–20.5, n=3) | 2 (2–5.5, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (83.3–133, n=9) | 117 (100–133, n=9) | Salsa |
| lan | RDP | 66.7 (50–83.3, n=9) | 125 (117–183, n=10) | Salsa |
| broadband | VNC | 117 (100–150, n=9) | 117 (100–130, n=9) | level |
| broadband | RDP | 100 (83.3–117, n=9) | 117 (100–133, n=9) | Salsa |
| transcontinental | VNC | 117 (117–183, n=3) | 183 (133–250, n=3) | Salsa |
| transcontinental | RDP | 117 (100–167, n=3) | 133 (100–133, n=3) | Salsa |
| lossy-wifi | VNC | 178 (133–200, n=3) | 233 (150–233, n=3) | Salsa |
| lossy-wifi | RDP | 183 (117–183, n=3) | 217 (167–283, n=3) | Salsa |
| mobile | VNC | 100 (100–250, n=3) | 373 (300–517, n=3) | Salsa |
| mobile | RDP | 117 (83.3–217, n=3) | 317 (312–467, n=3) | Salsa |
| constrained | VNC | 100 (83.3–167, n=3) | 350 (250–667, n=3) | Salsa |
| constrained | RDP | 150 (133–450, n=3) | 600 (383–750, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 266 (240–280, n=9) | 192 (167–209, n=9) | Guacamole |
| lan | RDP | 83 (75–99, n=9) | 278 (244–508, n=10) | Salsa |
| broadband | VNC | 338 (276–453, n=9) | 181 (179–221, n=9) | Guacamole |
| broadband | RDP | 292 (288–309, n=9) | 305 (261–316, n=9) | level |
| transcontinental | VNC | 413 (311–496, n=3) | 251 (235–268, n=3) | Guacamole |
| transcontinental | RDP | 378 (362–427, n=3) | 366 (350–441, n=3) | level |
| lossy-wifi | VNC | 494 (312–510, n=3) | 185 (185–251, n=3) | Guacamole |
| lossy-wifi | RDP | 342 (320–359, n=3) | 266 (216–283, n=3) | Guacamole |
| mobile | VNC | 330 (279–479, n=3) | 407 (341–541, n=3) | Salsa |
| mobile | RDP | 322 (321–456, n=3) | 494 (494–511, n=3) | Salsa |
| constrained | VNC | 425 (391–521, n=3) | 874 (624–3174, n=3) | Salsa |
| constrained | RDP | 361 (311–379, n=3) | 6246 (4246–6263, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.7 (26.6–26.7, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.9, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 28.2 (26.5–28.2, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 51.8 (51.8–51.8, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.964 (0.961–0.965, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.983 (0.965–0.983, n=3) | Salsa |
| constrained | RDP | 1 (1–1, n=3) | 1 (1–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 41.6 (41.1–41.6, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 45.7 (45.4–45.8, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 64.8 (50.1–64.8, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.9 (94.9–94.9, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 374 (371–378, n=3) | – | – |
| lan | RDP | 381 (377–383, n=3) | – | – |
| constrained | VNC | 496 (419–1175, n=3) | – | – |
| constrained | RDP | 1027 (439–2700, n=3) | 415 (404–416, n=3) | Guacamole |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 1926 (790–3334, n=3) | 4718 (4655–5551, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 12997 (12974–13088, n=3) | 17672 (17589–17975, n=3) | Salsa |
| broadband | SSH | 14290 | 18112 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 46.1 (43.5–50.7, n=3) | 6586 (6569–7716, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 221 | 924 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 50.6 | 199 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 94.5 | 265 | Salsa |
| lan | VNC | 160 | 250 | Salsa |
| lan | RDP | 128 | 261 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.218 (0.184–0.291, n=6) | 0.455 (0.391–0.474, n=6) | Salsa |
| lan | VNC | 0.243 (0.203–0.292, n=6) | 0.304 (0.252–0.313, n=6) | Salsa |
| lan | RDP | 0.242 (0.214–0.399, n=6) | 0.235 (0.224–0.329, n=6) | level |
| broadband | SSH | 0.229 (0.191–0.39, n=6) | 0.341 (0.331–0.365, n=6) | Salsa |
| broadband | VNC | 0.274 (0.266–0.335, n=6) | 0.277 (0.244–0.288, n=6) | level |
| broadband | RDP | 0.245 (0.21–0.268, n=6) | 0.263 (0.252–0.293, n=6) | Salsa |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.51 (1.43–1.53, n=3) | 4.79 (3.57–6.33, n=3) | Salsa |
| lan | VNC | 2.47 (2.42–2.68, n=3) | 5 (4.46–5.31, n=3) | Salsa |
| lan | RDP | 2.5 (1.97–2.54, n=3) | 4.26 (3.84–4.5, n=3) | Salsa |
| broadband | SSH | 1.81 (1.64–1.9, n=3) | 2.59 (2.48–2.6, n=3) | Salsa |
| broadband | VNC | 2.64 (2.5–2.81, n=3) | 4.37 (4.02–4.48, n=3) | Salsa |
| broadband | RDP | 2.56 (2.47–2.58, n=3) | 4.12 (4–4.29, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 4.3 (3.95–4.39, n=3) | 38.4 (36.9–39.7, n=3) | Salsa |
| lan | VNC | 20.7 (20.3–25.4, n=3) | 26.6 (25.2–26.9, n=3) | Salsa |
| lan | RDP | 10.2 (9.8–11.6, n=3) | 20.2 (19.1–21.5, n=3) | Salsa |
| broadband | SSH | 4.31 (4.3–4.32, n=2) | 42 (36.4–46.8, n=3) | Salsa |
| broadband | VNC | 20.4 (19.9–20.9, n=3) | 24.5 (24.4–24.8, n=3) | Salsa |
| broadband | RDP | 20.1 (20–20.3, n=3) | 21 (20.9–27.8, n=3) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 55.6 (55.6–55.8, n=3) | 61.8 (60.8–62.1, n=3) | Salsa |
| lan | RDP | 51.1 (49.7–52.9, n=3) | 64 (60–69.4, n=3) | Salsa |
| broadband | VNC | 54.4 (53.7–55.2, n=2) | 57.8 (57.2–58.1, n=3) | Salsa |
| broadband | RDP | 69 | 62.6 (60.9–64.4, n=3) | Guacamole |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 80.7 (79–81.7, n=3) | 89.1 (85.1–91.4, n=3) | Salsa |
| lan | RDP | 47 (44.5–48.7, n=3) | 92.8 (91.9–95.5, n=3) | Salsa |
| broadband | VNC | 80.4 (79.5–81.3, n=3) | 86.4 (84.4–88.7, n=3) | Salsa |
| broadband | RDP | 89.9 (88.7–90.6, n=3) | 95.6 (91.9–98.9, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 11.1 (8.6–12.1, n=3) | 11.8 (11.3–12.1, n=3) | Salsa |
| lan | VNC | 7.75 (7.11–9.56, n=3) | 14.7 (12.5–14.9, n=3) | Salsa |
| lan | RDP | 9.32 (7.94–9.38, n=3) | 14.4 (12.9–14.5, n=3) | Salsa |
| broadband | SSH | 11.5 (10.3–12.2, n=3) | 12.7 (12.5–13.7, n=3) | Salsa |
| broadband | VNC | 9.48 (7.25–10.1, n=3) | 15.1 (15.1–16, n=3) | Salsa |
| broadband | RDP | 9.64 (9.55–9.74, n=3) | 13.8 (13.4–14.6, n=3) | Salsa |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 86.8 (86.4–89.1, n=3) | 72 (71.2–73.9, n=3) | Guacamole |
| lan | RDP | 63.8 (57.9–65.4, n=3) | 64 (59.2–65.4, n=3) | level |
| broadband | VNC | 87.9 (86.8–89.3, n=3) | 71.4 (71.2–73.1, n=3) | Guacamole |
| broadband | RDP | 72.1 (72.1–74.7, n=3) | 62.8 (62.4–67.3, n=3) | Guacamole |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 5.89 (5.46–6.69, n=3) | 8.47 (8.29–8.47, n=3) | Salsa |
| lan | VNC | 5.01 (4.99–5.01, n=3) | 8.64 (8.12–8.65, n=3) | Salsa |
| lan | RDP | 5.09 (5.06–5.1, n=3) | 8.27 (8.15–8.27, n=3) | Salsa |
| broadband | SSH | 6.33 (5.82–6.47, n=3) | 8.1 (8.09–8.22, n=3) | Salsa |
| broadband | VNC | 5 (4.96–5.01, n=3) | 8.68 (8.19–8.68, n=3) | Salsa |
| broadband | RDP | 5.06 (5.06–5.07, n=3) | 8.25 (8.14–8.31, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.43 (5.43–5.56, n=3) | 8.55 (8.43–8.87, n=3) | Salsa |
| lan | RDP | 5.99 (5.82–6.01, n=3) | 8.78 (8.48–9.11, n=3) | Salsa |
| broadband | VNC | 5.54 (5.53–6.33, n=3) | 9.24 (9.01–9.29, n=3) | Salsa |
| broadband | RDP | 6.43 (5.58–6.45, n=3) | 9.19 (8.7–11.1, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 371 ms, 378 ms, 374 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.7 dB after 6 s), never (26.6 dB after 6 s), never (26.7 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 381 ms, 377 ms, 383 ms |
| constrained | VNC | Salsa | 3 of 3 | 496 ms, 1175 ms, 419 ms |
| constrained | VNC | Guacamole | 0 of 3 | never (28.2 dB after 15 s), never (28.2 dB after 15 s), never (26.5 dB after 15 s) |
| constrained | RDP | Guacamole | 3 of 3 | 415 ms, 404 ms, 416 ms |
| constrained | RDP | Salsa | 3 of 3 | 2700 ms, 1027 ms, 439 ms |

## Sessions that failed

| Profile | Protocol | Product | During | The product's word for it |
|---|---|---|---|---|
| broadband | SSH | Salsa | scroll | closed |
| broadband | VNC | Salsa | drag | the rig: the drag: stroke 5 of 6 moved the window 20 px across, not 120 (it is at 165,149 281,207 177,155 269,201 185,159 205,169 165,149) |
| broadband | RDP | Salsa | drag | the rig: the drag: stroke 5 of 6 moved the window 32 px across, not 120 (it is at 165,149 265,199 181,157 277,205 173,153 205,169 165,149) |
| broadband | RDP | Salsa | drag | the rig: the drag: stroke 5 of 6 moved the window 32 px across, not 120 (it is at 165,149 261,197 169,151 285,209 177,155 209,171 165,149) |

## How Salsa's sessions travelled

| Profile | Protocol | Transport (why), egress, video codec (sessions) |
|---|---|---|
| lan | SSH | webtransport (won the race), –, – (8) |
| lan | VNC | webtransport (won the race), v, av01.0.05M.08 (8) |
| lan | RDP | webtransport (won the race), passthrough, – (8) |
| broadband | SSH | webtransport (won the race), –, – (7) |
| broadband | VNC | webtransport (won the race), v, av01.0.05M.08 (8) |
| broadband | RDP | webtransport (won the race), v, av01.0.05M.08 (7) |
| transcontinental | SSH | webtransport (won the race), –, – (5) |
| transcontinental | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| transcontinental | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | SSH | webtransport (won the race), –, – (5) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.01M.08+av01.0.05M.08 (1) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.01M.08+av01.0.05M.08 (1); webtransport (won the race), v, av01.0.05M.08 (4) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 790 ms | yes | no |
| VNC | 5 s | Salsa | 1926 ms | yes | no |
| VNC | 5 s | Salsa | 3334 ms | yes | no |
| VNC | 20 s | Salsa | 12997 ms | yes | no |
| VNC | 20 s | Salsa | 12974 ms | yes | no |
| VNC | 20 s | Salsa | 13088 ms | yes | no |
| VNC | 5 s | Guacamole | 4718 ms | yes | no |
| VNC | 5 s | Guacamole | 5551 ms | yes | no |
| VNC | 5 s | Guacamole | 4655 ms | yes | no |
| VNC | 20 s | Guacamole | 17589 ms | no | no |
| VNC | 20 s | Guacamole | 17672 ms | no | no |
| VNC | 20 s | Guacamole | 17975 ms | no | no |
| SSH | 20 s | Guacamole | 18112 ms | no | no |
| SSH | 20 s | Salsa | 14290 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.09 ms | – | – | 0 % | yes |
| `broadband` | 20.1 ms | 49996 kbit/s | 19996 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 19996 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.2 ms | 20002 kbit/s | 10004 kbit/s | 2.83 % | yes |
| `mobile` | 163 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: -31.5 ms at the median (-280–39, n=40).

## The machine while it ran

44.5 % of its CPU busy on average (97.5 % at p90, the run's own browser and both products included); the 1-minute load 2.66 on average, 7.71 at most, sampled every 5 s (n=1237). The run took 103 min.

## Notes from the run

- salsa: some processes' PSS couldn't be read; their RSS was counted
- guacamole: some processes' PSS couldn't be read; their RSS was counted
<!-- bench:end -->
