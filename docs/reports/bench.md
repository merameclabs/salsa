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
  open; its CPU over each piece of work, as a share of one core; the time from its processes'
  start to its first HTTPS 200; and what it takes on disk (Salsa: its binary and the shared
  libraries it loads; Guacamole: guacd with its libraries, Tomcat, a Java runtime and the web
  application, or in docker mode Apache's two images).
- **Browser:** the CPU of every browser process over the typing and the video, as a share of one
  core, and the page's JavaScript heap at their end.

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
Run `2026-12-23T19:33:55Z`: Salsa `salsa 0.2.0` at `b6f4c2f33e50`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | 269 / **250** | 303 / **203** | 1730 / **380** | Salsa 3, level 0, Guacamole 15 |
| First picture, empty cache, ms | mobile | 9704 / 9496 | **9133** / 9995 | 10759 / 11240 | Salsa 2, level 2, Guacamole 2 |
| Key to picture, ms | broadband | 81.7 / **39** | **50.3** / 64.5 | 94.5 / **60.7** | Salsa 9, level 5, Guacamole 4 |
| Bandwidth down, idle, kbit/s | broadband | **0.85** / 3.63 | **0.806** / 1.92 | **0.706** / 2.15 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **28.2** / 32.9 | **35.6** / 41.6 | **23.8** / 34.3 | Salsa 5, level 1, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.5** / 171 | **602** / 1764 | **129** / 922 | Salsa 5, level 0, Guacamole 1 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **192** / 557 | 960 / **333** | Salsa 1, level 0, Guacamole 3 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **2112** / 15113 | **1878** / 12030 | Salsa 3, level 0, Guacamole 1 |
| Motion: distinct frames shown, fps | broadband | – | 29.1 / 29.9 | 24.9 / 24.8 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | 274 / **148** | 190 / **136** | Salsa 6, level 0, Guacamole 6 |
| Settled picture against the target's, PSNR, dB | constrained | – | 20.5 / **56.5** | **60.7** / 52.4 | Salsa 2, level 0, Guacamole 1 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | **75.7** / 6970 | 82 / **28.2** | Salsa 3, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | 2669 / 2559 | **2080** / 3119 | – | Salsa 1, level 1, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **12885** / 17646 | **13411** / 17327 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **66.9** / 261 | **81** / 256 | **86.6** / 331 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **17.8** / 36.5 | **16.8** / 33.6 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **36.7** / 47.6 | 52.4 / **35.5** | Salsa 2, level 0, Guacamole 2 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **1378** / 1398 | **1378** / 1398 | **1378** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **23.2** / 1524 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **234** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 133, level 20, Guacamole leads 70, of 223 rows.**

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

- First picture, web client cached, VNC, `lan`: Guacamole 105 against Salsa 158 ms
- First picture, web client cached, RDP, `lan`: Guacamole 304 against Salsa 1609 ms
- First picture, web client cached, SSH, `broadband`: Guacamole 250 against Salsa 269 ms
- First picture, web client cached, VNC, `broadband`: Guacamole 203 against Salsa 303 ms
- First picture, web client cached, RDP, `broadband`: Guacamole 380 against Salsa 1730 ms
- First picture, web client cached, SSH, `transcontinental`: Guacamole 669 against Salsa 1128 ms
- First picture, web client cached, VNC, `transcontinental`: Guacamole 782 against Salsa 1074 ms
- First picture, web client cached, RDP, `transcontinental`: Guacamole 1193 against Salsa 2737 ms
- First picture, web client cached, VNC, `lossy-wifi`: Guacamole 383 against Salsa 511 ms
- First picture, web client cached, RDP, `lossy-wifi`: Guacamole 795 against Salsa 2019 ms
- First picture, web client cached, SSH, `mobile`: Guacamole 998 against Salsa 1428 ms
- First picture, web client cached, VNC, `mobile`: Guacamole 1085 against Salsa 1573 ms
- First picture, web client cached, RDP, `mobile`: Guacamole 1250 against Salsa 3508 ms
- First picture, web client cached, SSH, `constrained`: Guacamole 1176 against Salsa 1612 ms
- First picture, web client cached, RDP, `constrained`: Guacamole 1919 against Salsa 3814 ms
- First picture, empty cache, VNC, `lan`: Guacamole 168 against Salsa 208 ms
- First picture, empty cache, RDP, `lan`: Guacamole 370 against Salsa 1630 ms
- Web client's code, uncompressed, SSH, `lan`: Guacamole 1393 against Salsa 1582 kB
- Web client's code, uncompressed, VNC, `lan`: Guacamole 1393 against Salsa 1659 kB
- Web client's code, uncompressed, RDP, `lan`: Guacamole 1393 against Salsa 1659 kB
- Web client's code, uncompressed, SSH, `mobile`: Guacamole 1393 against Salsa 1582 kB
- Web client's code, uncompressed, VNC, `mobile`: Guacamole 1393 against Salsa 1659 kB
- Web client's code, uncompressed, RDP, `mobile`: Guacamole 1393 against Salsa 1659 kB
- Key to picture, SSH, `lan`: Guacamole 15.1 against Salsa 65 ms
- Key to picture, SSH, `broadband`: Guacamole 39 against Salsa 81.7 ms
- Key to picture, RDP, `broadband`: Guacamole 60.7 against Salsa 94.5 ms
- Key to picture, RDP, `lossy-wifi`: Guacamole 75.4 against Salsa 83 ms
- Bandwidth down, scrolling text, VNC, `lan`: Guacamole 1712 against Salsa 4019 kbit/s
- Bandwidth up, scrolling text, VNC, `lan`: Guacamole 61.9 against Salsa 80.6 kbit/s
- Bandwidth down, a window dragged, VNC, `lan`: Guacamole 674 against Salsa 1676 kbit/s
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 328 against Salsa 1015 kbit/s
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 333 against Salsa 960 kbit/s
- Bandwidth up, a window dragged, VNC, `lan`: Guacamole 54.8 against Salsa 73.1 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 41.4 against Salsa 58.8 kbit/s
- Bandwidth up, a window dragged, RDP, `broadband`: Guacamole 38 against Salsa 45.9 kbit/s
- Bandwidth down, video in a window, VNC, `lan`: Guacamole 15024 against Salsa 37174 kbit/s
- Bandwidth up, video in a window, VNC, `lan`: Guacamole 142 against Salsa 226 kbit/s
- Motion: longest freeze, VNC, `broadband`: Guacamole 66.7 against Salsa 75 ms
- Motion: longest freeze, RDP, `broadband`: Guacamole 58.3 against Salsa 75 ms
- Motion: longest freeze, RDP, `lossy-wifi`: Guacamole 250 against Salsa 400 ms
- Motion: longest freeze, RDP, `mobile`: Guacamole 467 against Salsa 2367 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `lan`: Guacamole 144 against Salsa 174 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `broadband`: Guacamole 148 against Salsa 274 ms
- Motion: age of the frame shown, less the target's own delay, RDP, `broadband`: Guacamole 136 against Salsa 190 ms
- Motion: age of the frame shown, less the target's own delay, VNC, `transcontinental`: Guacamole 139 against Salsa 151 ms
- Motion: age of the frame shown, less the target's own delay, RDP, `mobile`: Guacamole 403 against Salsa 1511 ms
- Motion: age of the frame shown, less the target's own delay, RDP, `constrained`: Guacamole 1128 against Salsa 5629 ms
- Settled picture against the target's, PSNR, VNC, `constrained`: Guacamole 56.5 against Salsa 20.5 dB
- Settled picture against the target's, SSIM, VNC, `constrained`: Guacamole 1 against Salsa 0.629
- Settled picture: pixels exactly the target's, VNC, `constrained`: Guacamole 100 against Salsa 6.71 %
- Time to sharp (45 dB) after motion stops, RDP, `constrained`: Guacamole 28.2 against Salsa 82 ms
- Server CPU, idle session, VNC, `lan`: Guacamole 0.397 against Salsa 0.599 % of a core
- Server CPU, idle session, RDP, `lan`: Guacamole 0.249 against Salsa 0.497 % of a core
- Server CPU, idle session, SSH, `broadband`: Guacamole 0.299 against Salsa 0.399 % of a core
- Server CPU, idle session, VNC, `broadband`: Guacamole 0.199 against Salsa 0.746 % of a core
- Server CPU, idle session, RDP, `broadband`: Guacamole 0.1 against Salsa 0.743 % of a core
- Server CPU, typing, SSH, `broadband`: Guacamole 1.25 against Salsa 1.41 % of a core
- Server CPU, typing, VNC, `broadband`: Guacamole 1.49 against Salsa 3.16 % of a core
- Server CPU, typing, RDP, `broadband`: Guacamole 1.74 against Salsa 2.14 % of a core
- Server CPU, a window dragged, RDP, `lan`: Guacamole 10.3 against Salsa 11.2 % of a core
- Server CPU, a window dragged, VNC, `broadband`: Guacamole 8.5 against Salsa 10.5 % of a core
- Server CPU, a window dragged, RDP, `broadband`: Guacamole 9.88 against Salsa 11.4 % of a core
- Browser CPU, typing, SSH, `lan`: Guacamole 15.8 against Salsa 50.1 % of a core
- Browser CPU, typing, VNC, `lan`: Guacamole 15.4 against Salsa 16.6 % of a core
- Browser CPU, typing, RDP, `lan`: Guacamole 16.1 against Salsa 23.6 % of a core
- Browser CPU, typing, SSH, `broadband`: Guacamole 13.9 against Salsa 49 % of a core
- Browser CPU, typing, VNC, `broadband`: Guacamole 15.1 against Salsa 21 % of a core
- Browser CPU, typing, RDP, `broadband`: Guacamole 15.5 against Salsa 26.6 % of a core
- Browser CPU, video in a window, RDP, `lan`: Guacamole 35 against Salsa 43.5 % of a core
- Browser CPU, video in a window, RDP, `broadband`: Guacamole 35.5 against Salsa 52.4 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 126 (121–138, n=5) | 185 (171–226, n=5) | Salsa |
| lan | VNC | 158 (145–163, n=5) | 105 (91.9–116, n=5) | Guacamole |
| lan | RDP | 1609 (1572–1947, n=5) | 304 (269–328, n=5) | Guacamole |
| broadband | SSH | 269 (261–282, n=5) | 250 (242–277, n=5) | Guacamole |
| broadband | VNC | 303 (282–309, n=5) | 203 (181–213, n=5) | Guacamole |
| broadband | RDP | 1730 (1720–1735, n=5) | 380 (373–400, n=5) | Guacamole |
| transcontinental | SSH | 1128 (1113–1135, n=5) | 669 (662–688, n=5) | Guacamole |
| transcontinental | VNC | 1074 (1061–1154, n=5) | 782 (775–792, n=5) | Guacamole |
| transcontinental | RDP | 2737 (2614–3199, n=5) | 1193 (1150–1677, n=5) | Guacamole |
| lossy-wifi | SSH | 501 (419–617, n=5) | 710 (343–1371, n=5) | Salsa |
| lossy-wifi | VNC | 511 (465–616, n=5) | 383 (305–1332, n=5) | Guacamole |
| lossy-wifi | RDP | 2019 (1962–2156, n=5) | 795 (513–1131, n=5) | Guacamole |
| mobile | SSH | 1428 (1212–2522, n=5) | 998 (973–1256, n=5) | Guacamole |
| mobile | VNC | 1573 (1157–2178, n=5) | 1085 (1021–1194, n=5) | Guacamole |
| mobile | RDP | 3508 (2570–4234, n=5) | 1250 (1213–1380, n=5) | Guacamole |
| constrained | SSH | 1612 (1602–1748, n=5) | 1176 (1168–1314, n=5) | Guacamole |
| constrained | VNC | 1683 (1674–1699, n=5) | 1861 (1843–1904, n=5) | Salsa |
| constrained | RDP | 3814 (3800–3936, n=5) | 1919 (1798–2320, n=5) | Guacamole |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 184 (181–199, n=3) | 265 (263–278, n=3) | Salsa |
| lan | VNC | 208 (205–223, n=3) | 168 (155–170, n=3) | Guacamole |
| lan | RDP | 1630 (1625–19638, n=3) | 370 (362–383, n=3) | Guacamole |
| mobile | SSH | 9704 (8559–10033, n=3) | 9496 (8182–10501, n=3) | level |
| mobile | VNC | 9133 (8857–9498, n=3) | 9995 (9489–10578, n=3) | Salsa |
| mobile | RDP | 10759 (9184–10899, n=3) | 11240 (10433–11522, n=3) | level |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1256 (1244–1260, n=3) | 2197 (2196–2215, n=3) | Salsa |
| lan | VNC | 1721 (1721–1723, n=3) | 2186 (1603–2187, n=3) | Salsa |
| lan | RDP | 1740 (1739–1745, n=3) | 2200 (2200–2203, n=3) | Salsa |
| mobile | SSH | 1656 (1654–1657, n=3) | 2025 (1984–2243, n=3) | Salsa |
| mobile | VNC | 1685 (1670–1688, n=3) | 2299 (2169–2306, n=3) | Salsa |
| mobile | RDP | 1780 (1749–1780, n=3) | 2312 (2310–2315, n=3) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 25 (25–25, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 31 (31–31, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 31 (31–31, n=3) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 25 (25–25, n=3) | 30 (30–31, n=3) | Salsa |
| mobile | VNC | 31 (31–31, n=3) | 32 (31–34, n=3) | level |
| mobile | RDP | 31 (31–31, n=3) | 34 (33–34, n=3) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1378 (1378–1378, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 1378 (1378–1378, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 1378 (1378–1378, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 1378 (1378–1378, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | VNC | 1378 (1378–1378, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | RDP | 1378 (1378–1378, n=3) | 1398 (1398–1398, n=3) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1582 (1582–1582, n=3) | 1393 (1393–1393, n=3) | Guacamole |
| lan | VNC | 1659 (1659–1659, n=3) | 1393 (1393–1393, n=3) | Guacamole |
| lan | RDP | 1659 (1659–1659, n=3) | 1393 (1393–1393, n=3) | Guacamole |
| mobile | SSH | 1582 (1582–1582, n=3) | 1393 (1393–1393, n=3) | Guacamole |
| mobile | VNC | 1659 (1659–1659, n=3) | 1393 (1393–1393, n=3) | Guacamole |
| mobile | RDP | 1659 (1659–1659, n=3) | 1393 (1393–1393, n=3) | Guacamole |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 65 (57.7–425, n=20) | 15.1 (6.67–26.3, n=20) | Guacamole |
| lan | VNC | 22.9 (18.9–32.1, n=20) | 36.1 (31.7–44.7, n=20) | Salsa |
| lan | RDP | 34.3 (23–38.8, n=20) | 38.4 (29.1–46.8, n=20) | Salsa |
| broadband | SSH | 81.7 (76.1–510, n=20) | 39 (30.7–53.1, n=20) | Guacamole |
| broadband | VNC | 50.3 (43.5–55.6, n=20) | 64.5 (54.3–72.6, n=20) | Salsa |
| broadband | RDP | 94.5 (64.9–152, n=20) | 60.7 (48.9–70.4, n=20) | Guacamole |
| transcontinental | SSH | 39 (33.5–57, n=20) | 142 (137–154, n=20) | Salsa |
| transcontinental | VNC | 147 (140–154, n=20) | 155 (150–164, n=20) | level |
| transcontinental | RDP | 147 (144–155, n=20) | 154 (151–161, n=20) | level |
| lossy-wifi | SSH | 42.7 (35.4–49.3, n=20) | 55.5 (44–66.1, n=20) | Salsa |
| lossy-wifi | VNC | 63.4 (59–76.1, n=20) | 74.2 (69.4–84.2, n=20) | Salsa |
| lossy-wifi | RDP | 83 (72–96.7, n=20) | 75.4 (70.6–82.4, n=20) | Guacamole |
| mobile | SSH | 40.9 (35.8–51.6, n=20) | 178 (156–195, n=20) | Salsa |
| mobile | VNC | 179 (166–198, n=20) | 203 (179–248, n=20) | Salsa |
| mobile | RDP | 220 (192–245, n=20) | 231 (171–397, n=20) | level |
| constrained | SSH | 45 (35.5–62.9, n=20) | 273 (259–279, n=20) | Salsa |
| constrained | VNC | 280 (272–292, n=20) | 286 (278–290, n=20) | level |
| constrained | RDP | 296 (284–341, n=20) | 287 (281–297, n=20) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.808 (0.669–0.947, n=2) | 3.65 (3.61–3.69, n=2) | Salsa |
| lan | VNC | 0.902 (0.677–1.13, n=2) | 1.85 (1.74–1.95, n=2) | Salsa |
| lan | RDP | 1.11 (0.955–1.27, n=2) | 1.84 (1.79–1.88, n=2) | Salsa |
| broadband | SSH | 0.85 (0.616–1.08, n=2) | 3.63 (3.56–3.7, n=2) | Salsa |
| broadband | VNC | 0.806 (0.676–0.937, n=2) | 1.92 (1.9–1.93, n=2) | Salsa |
| broadband | RDP | 0.706 (0.69–0.721, n=2) | 2.15 (2.09–2.21, n=2) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.28–1.45, n=2) | 4.27 (4.23–4.31, n=2) | Salsa |
| lan | VNC | 1.46 (1.28–1.63, n=2) | 2.9 (2.81–2.99, n=2) | Salsa |
| lan | RDP | 1.44 (1.36–1.52, n=2) | 2.93 (2.89–2.97, n=2) | Salsa |
| broadband | SSH | 1.38 (1.22–1.54, n=2) | 4.25 (4.23–4.26, n=2) | Salsa |
| broadband | VNC | 1.36 (1.28–1.44, n=2) | 2.96 (2.94–2.98, n=2) | Salsa |
| broadband | RDP | 1.32 (1.28–1.36, n=2) | 3.06 (3.02–3.1, n=2) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.9 (14.9–14.9, n=2) | 33.8 (33.8–33.8, n=2) | Salsa |
| lan | VNC | 43.5 (43.4–43.7, n=2) | 41.7 (40.9–42.5, n=2) | level |
| lan | RDP | 28.4 (28.4–28.5, n=2) | 35.4 (35.1–35.7, n=2) | Salsa |
| broadband | SSH | 28.2 (28.1–28.3, n=2) | 32.9 (32.5–33.4, n=2) | Salsa |
| broadband | VNC | 35.6 (34.9–36.2, n=2) | 41.6 (40.6–42.6, n=2) | Salsa |
| broadband | RDP | 23.8 (23.7–23.9, n=2) | 34.3 (33.9–34.7, n=2) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 18.9 (17.6–20.2, n=2) | 27.2 (26.8–27.5, n=2) | Salsa |
| lan | VNC | 23.6 (23.5–23.6, n=2) | 28.6 (27.2–30, n=2) | Salsa |
| lan | RDP | 24 (23.6–24.4, n=2) | 27.6 (27.6–27.7, n=2) | Salsa |
| broadband | SSH | 23 (22.9–23.2, n=2) | 27.2 (27.2–27.3, n=2) | Salsa |
| broadband | VNC | 22.9 (22.5–23.3, n=2) | 28.3 (27.6–29, n=2) | Salsa |
| broadband | RDP | 20.5 (20.2–20.7, n=2) | 27.2 (27.2–27.3, n=2) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54 (54–54, n=2) | 175 (172–179, n=2) | Salsa |
| lan | VNC | 4019 (3994–4045, n=2) | 1712 (1667–1757, n=2) | Guacamole |
| lan | RDP | 142 (141–142, n=2) | 925 (922–927, n=2) | Salsa |
| broadband | SSH | 54.5 (54.2–54.9, n=2) | 171 (171–171, n=2) | Salsa |
| broadband | VNC | 602 (597–608, n=2) | 1764 (1746–1783, n=2) | Salsa |
| broadband | RDP | 129 (127–131, n=2) | 922 (921–922, n=2) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.1 (15.4–16.7, n=2) | 41 (40–41.9, n=2) | Salsa |
| lan | VNC | 80.6 (80.3–80.9, n=2) | 61.9 (60.7–63, n=2) | Guacamole |
| lan | RDP | 22.9 (22.3–23.5, n=2) | 35.8 (35.4–36.2, n=2) | Salsa |
| broadband | SSH | 15.2 (14.7–15.6, n=2) | 41.1 (40.8–41.5, n=2) | Salsa |
| broadband | VNC | 12.6 (12.4–12.8, n=2) | 62.7 (62.1–63.2, n=2) | Salsa |
| broadband | RDP | 20.6 (20.5–20.8, n=2) | 36.4 (35.2–37.5, n=2) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1676 (1674–1677, n=2) | 674 (633–714, n=2) | Guacamole |
| lan | RDP | 1015 (1006–1025, n=2) | 328 (302–355, n=2) | Guacamole |
| broadband | VNC | 192 (186–198, n=2) | 557 (545–570, n=2) | Salsa |
| broadband | RDP | 960 (887–1033, n=2) | 333 (265–401, n=2) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 73.1 (73.1–73.1, n=2) | 54.8 (52.1–57.5, n=2) | Guacamole |
| lan | RDP | 58.8 (58.3–59.3, n=2) | 41.4 (40.1–42.8, n=2) | Guacamole |
| broadband | VNC | 41.6 (40.1–43.1, n=2) | 46.1 (44.6–47.7, n=2) | Salsa |
| broadband | RDP | 45.9 (43.6–48.2, n=2) | 38 (33.3–42.8, n=2) | Guacamole |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 37174 (37168–37180, n=2) | 15024 (14902–15145, n=2) | Guacamole |
| lan | RDP | 1840 (1838–1842, n=2) | 12086 (12063–12110, n=2) | Salsa |
| broadband | VNC | 2112 (2107–2117, n=2) | 15113 (14995–15230, n=2) | Salsa |
| broadband | RDP | 1878 (1829–1928, n=2) | 12030 (12008–12051, n=2) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 226 (226–227, n=2) | 142 (139–146, n=2) | Guacamole |
| lan | RDP | 46.2 (45.8–46.7, n=2) | 112 (112–112, n=2) | Salsa |
| broadband | VNC | 24.2 (23.3–25.1, n=2) | 173 (170–176, n=2) | Salsa |
| broadband | RDP | 26.2 (25.6–26.8, n=2) | 148 (148–149, n=2) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=2) | 29.7 (29.5–29.9, n=2) | level |
| lan | RDP | 24.7 (24.7–24.7, n=2) | 24.9 (24.8–25, n=2) | level |
| broadband | VNC | 29.1 (28.1–30.1, n=2) | 29.9 (29.8–30, n=2) | level |
| broadband | RDP | 24.9 (24.8–24.9, n=2) | 24.8 (24.8–24.8, n=2) | level |
| transcontinental | VNC | 30.1 | 29.9 | level |
| transcontinental | RDP | 24.7 | 24.7 | level |
| lossy-wifi | VNC | 29.7 | 6.79 | Salsa |
| lossy-wifi | RDP | 17.7 | 10.1 | Salsa |
| mobile | VNC | 13.7 | 6.54 | Salsa |
| mobile | RDP | 10.8 | 7.26 | Salsa |
| constrained | VNC | 14.5 | 3.48 | Salsa |
| constrained | RDP | 9.62 | 3.48 | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=2) | 66.7 (66.7–66.7, n=2) | Salsa |
| lan | RDP | 50 (50–50, n=2) | 66.7 (66.7–66.7, n=2) | Salsa |
| broadband | VNC | 75 (33.3–117, n=2) | 66.7 (50–83.3, n=2) | Guacamole |
| broadband | RDP | 75 (66.7–83.3, n=2) | 58.3 (50–66.7, n=2) | Guacamole |
| transcontinental | VNC | 50 | 50 | level |
| transcontinental | RDP | 50 | 50 | level |
| lossy-wifi | VNC | 100 | 450 | Salsa |
| lossy-wifi | RDP | 400 | 250 | Guacamole |
| mobile | VNC | 233 | 417 | Salsa |
| mobile | RDP | 2367 | 467 | Guacamole |
| constrained | VNC | 483 | 867 | Salsa |
| constrained | RDP | 433 | 767 | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 174 (93–254, n=2) | 144 (57–231, n=2) | Guacamole |
| lan | RDP | 84 (74–94, n=2) | 110 (101–119, n=2) | Salsa |
| broadband | VNC | 274 (92–455, n=2) | 148 (126–169, n=2) | Guacamole |
| broadband | RDP | 190 (132–248, n=2) | 136 (106–166, n=2) | Guacamole |
| transcontinental | VNC | 151 | 139 | Guacamole |
| transcontinental | RDP | 145 | 210 | Salsa |
| lossy-wifi | VNC | 109 | 320 | Salsa |
| lossy-wifi | RDP | 218 | 274 | Salsa |
| mobile | VNC | 349 | 544 | Salsa |
| mobile | RDP | 1511 | 403 | Guacamole |
| constrained | VNC | 194 | 1477 | Salsa |
| constrained | RDP | 5629 | 1128 | Guacamole |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | – | 26.9 | – |
| lan | RDP | 60.7 | 26.8 | Salsa |
| constrained | VNC | 20.5 | 56.5 | Guacamole |
| constrained | RDP | 60.7 | 52.4 | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | – | 0.977 | – |
| lan | RDP | 1 | 0.975 | level |
| constrained | VNC | 0.629 | 1 | Guacamole |
| constrained | RDP | 1 | 1 | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | – | 51.4 | – |
| lan | RDP | 100 | 47 | Salsa |
| constrained | VNC | 6.71 | 100 | Guacamole |
| constrained | RDP | 100 | 94.6 | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 50.1 | 94.2 (86.6–102, n=2) | Salsa |
| lan | RDP | 38.7 (32.6–44.8, n=2) | 55.9 (53.4–58.5, n=2) | Salsa |
| constrained | VNC | 75.7 (75.1–76.2, n=2) | 6970 (36.1–13904, n=2) | Salsa |
| constrained | RDP | 82 (69–95.1, n=2) | 28.2 (27.9–28.5, n=2) | Guacamole |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | SSH | 2669 | 2559 | level |
| broadband | VNC | 2080 | 3119 | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | SSH | 12885 | 17646 | Salsa |
| broadband | VNC | 13411 | 17327 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 23.2 (21.4–39.1, n=3) | 1524 (1359–2964, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 234 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 31.4 | 218 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 66.9 | 261 | Salsa |
| lan | VNC | 81 | 256 | Salsa |
| lan | RDP | 86.6 | 331 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.349 (0.299–0.399, n=2) | 0.449 (0.299–0.598, n=2) | Salsa |
| lan | VNC | 0.599 (0.499–0.698, n=2) | 0.397 (0.299–0.496, n=2) | Guacamole |
| lan | RDP | 0.497 (0.497–0.498, n=2) | 0.249 (0.1–0.399, n=2) | Guacamole |
| broadband | SSH | 0.399 (0.399–0.399, n=2) | 0.299 (0.299–0.299, n=2) | Guacamole |
| broadband | VNC | 0.746 (0.697–0.796, n=2) | 0.199 (0.199–0.199, n=2) | Guacamole |
| broadband | RDP | 0.743 (0.694–0.792, n=2) | 0.1 (0.1–0.1, n=2) | Guacamole |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.08 (0.995–1.16, n=2) | 1.99 (1.99–1.99, n=2) | Salsa |
| lan | VNC | 1.58 (1.33–1.83, n=2) | 1.83 (1.66–1.99, n=2) | Salsa |
| lan | RDP | 1.83 (1.66–1.99, n=2) | 2.16 (1.99–2.32, n=2) | Salsa |
| broadband | SSH | 1.41 (1.33–1.5, n=2) | 1.25 (1.16–1.33, n=2) | Guacamole |
| broadband | VNC | 3.16 (2.99–3.32, n=2) | 1.49 (1.33–1.66, n=2) | Guacamole |
| broadband | RDP | 2.14 (2.14–2.14, n=2) | 1.74 (1.66–1.83, n=2) | Guacamole |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.82 (1.82–1.83, n=2) | 7.97 (7.81–8.13, n=2) | Salsa |
| lan | VNC | 7.79 (7.79–7.79, n=2) | 12.8 (12.4–13.3, n=2) | Salsa |
| lan | RDP | 4.81 (4.65–4.97, n=2) | 7.31 (7.14–7.47, n=2) | Salsa |
| broadband | SSH | 2.08 (1.99–2.16, n=2) | 6.55 (6.47–6.63, n=2) | Salsa |
| broadband | VNC | 9.6 (8.46–10.7, n=2) | 10.8 (10.3–11.3, n=2) | Salsa |
| broadband | RDP | 4.81 (4.65–4.97, n=2) | 6.76 (6.64–6.87, n=2) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 7.14 (6.81–7.46, n=2) | 12.7 (12.1–13.3, n=2) | Salsa |
| lan | RDP | 11.2 (11.1–11.3, n=2) | 10.3 (9.79–10.8, n=2) | Guacamole |
| broadband | VNC | 10.5 (9.62–11.3, n=2) | 8.5 (8.29–8.71, n=2) | Guacamole |
| broadband | RDP | 11.4 (10.8–12.1, n=2) | 9.88 (8.49–11.3, n=2) | Guacamole |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 21.6 (21.1–22, n=2) | 39.2 (38–40.3, n=2) | Salsa |
| lan | RDP | 15.4 (15.3–15.4, n=2) | 36 (35.9–36.2, n=2) | Salsa |
| broadband | VNC | 17.8 (15.1–20.4, n=2) | 36.5 (35.9–37.1, n=2) | Salsa |
| broadband | RDP | 16.8 (16.1–17.6, n=2) | 33.6 (33.5–33.7, n=2) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 50.1 (49.8–50.5, n=2) | 15.8 (15.3–16.3, n=2) | Guacamole |
| lan | VNC | 16.6 (14.4–18.8, n=2) | 15.4 (14.9–15.9, n=2) | Guacamole |
| lan | RDP | 23.6 (23.6–23.6, n=2) | 16.1 (15.4–16.8, n=2) | Guacamole |
| broadband | SSH | 49 (48–50, n=2) | 13.9 (12.3–15.6, n=2) | Guacamole |
| broadband | VNC | 21 (19.3–22.8, n=2) | 15.1 (13.9–16.2, n=2) | Guacamole |
| broadband | RDP | 26.6 (26–27.1, n=2) | 15.5 (15.4–15.6, n=2) | Guacamole |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 38.6 (37.9–39.4, n=2) | 51.8 (48.4–55.2, n=2) | Salsa |
| lan | RDP | 43.5 (42.7–44.3, n=2) | 35 (34.9–35, n=2) | Guacamole |
| broadband | VNC | 36.7 (30.5–42.8, n=2) | 47.6 (47.3–47.8, n=2) | Salsa |
| broadband | RDP | 52.4 (49.7–55.1, n=2) | 35.5 (35–36, n=2) | Guacamole |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 7.46 (6.89–8.04, n=2) | 10.1 (8.34–11.8, n=2) | Salsa |
| lan | VNC | 5.16 (4.84–5.48, n=2) | 10.3 (8.01–12.6, n=2) | Salsa |
| lan | RDP | 5.27 (4.91–5.62, n=2) | 10.5 (8.09–12.8, n=2) | Salsa |
| broadband | SSH | 9.09 (8.97–9.21, n=2) | 10.1 (8.31–11.9, n=2) | Salsa |
| broadband | VNC | 5.69 (4.88–6.5, n=2) | 10.1 (7.94–12.2, n=2) | Salsa |
| broadband | RDP | 5.26 (4.92–5.6, n=2) | 10.5 (8.15–12.9, n=2) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.51 (5.46–5.56, n=2) | 8.83 (8.79–8.87, n=2) | Salsa |
| lan | RDP | 5.89 (5.84–5.93, n=2) | 9.39 (9.05–9.72, n=2) | Salsa |
| broadband | VNC | 5.45 (5.21–5.68, n=2) | 8.84 (8.2–9.48, n=2) | Salsa |
| broadband | RDP | 5.52 (5.38–5.66, n=2) | 9.95 (9.76–10.1, n=2) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

Not measured in this run.

## Sessions that failed

| Profile | Protocol | Product | During | The product's word for it |
|---|---|---|---|---|
| lan | VNC | Salsa | settled picture | target_protocol: the VNC server broke the protocol: a Tight JPEG of 1000 × 6 in 24487 bytes |
| lan | VNC | Salsa | time to sharp | target_protocol: the VNC server broke the protocol: a Tight JPEG of 480 × 3 in 9381 bytes |

## How Salsa's sessions travelled

| Profile | Protocol | Transport (why), egress, video codec (sessions) |
|---|---|---|
| lan | SSH | webtransport, –, – (8) |
| lan | VNC | webtransport, passthrough, avc1.42c020 (8) |
| lan | RDP | webtransport, passthrough, – (8) |
| broadband | SSH | webtransport, –, – (8) |
| broadband | VNC | webtransport, v, avc1.42c020 (8) |
| broadband | RDP | webtransport, passthrough, – (7) |
| transcontinental | SSH | webtransport, –, – (6) |
| transcontinental | VNC | webtransport, v, avc1.42c020 (6) |
| transcontinental | RDP | webtransport, passthrough, – (6) |
| lossy-wifi | SSH | webtransport, –, – (6) |
| lossy-wifi | VNC | webtransport, v, avc1.42c020 (6) |
| lossy-wifi | RDP | webtransport, passthrough, – (5); webtransport, v, avc1.42c020 (1) |
| mobile | SSH | wss, –, – (6) |
| mobile | VNC | wss, v, avc1.42c01e+avc1.42c020 (1); wss, v, avc1.42c020 (5) |
| mobile | RDP | wss, passthrough, – (5); wss, v, avc1.42c020 (1) |
| constrained | SSH | wss, –, – (6) |
| constrained | VNC | wss, v, avc1.42c01e+avc1.42c020 (1); wss, v, avc1.42c020 (5) |
| constrained | RDP | wss, passthrough, – (5); wss, v, avc1.42c01e+avc1.42c020 (1) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| SSH | 5 s | Salsa | 2669 ms | yes | no |
| SSH | 20 s | Salsa | 12885 ms | yes | no |
| SSH | 5 s | Guacamole | 2559 ms | yes | no |
| SSH | 20 s | Guacamole | 17646 ms | no | no |
| VNC | 5 s | Guacamole | 3119 ms | yes | no |
| VNC | 20 s | Guacamole | 17327 ms | no | no |
| VNC | 5 s | Salsa | 2080 ms | yes | no |
| VNC | 20 s | Salsa | 13411 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.06 ms | – | – | 0 % | yes |
| `broadband` | 20.2 ms | 50002 kbit/s | 19999 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 20003 kbit/s | 9999 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.6 ms | 19999 kbit/s | 9999 kbit/s | 2.6 % | yes |
| `mobile` | 164 ms | 5002 kbit/s | 1001 kbit/s | 1.6 % | yes |
| `constrained` | 250 ms | 1001 kbit/s | 512 kbit/s | 0 % | yes |

The motion scene's own display delay wasn't measured in this run.

## The machine while it ran

35.1 % of its CPU busy on average (95.5 % at p90, the run's own browser and both products included); the 1-minute load 3.82 on average, 14.1 at most, sampled every 5 s (n=1049). The run took 87.6 min.
<!-- bench:end -->
