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
Run `2026-12-23T22:36:00Z`: Salsa `salsa 0.2.0` at `81948d2ab90b`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | 264 / 259 | 296 / **206** | 1728 / **378** | Salsa 1, level 1, Guacamole 16 |
| First picture, empty cache, ms | mobile | **7968** / 8550 | **7607** / 8196 | **8671** / 10073 | Salsa 4, level 0, Guacamole 2 |
| Key to picture, ms | broadband | 82.5 / **38** | **46.8** / 53.7 | **49.1** / 56 | Salsa 13, level 3, Guacamole 2 |
| Bandwidth down, idle, kbit/s | broadband | **0.907** / 3.65 | **0.939** / 1.96 | **1.14** / 1.94 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **27.8** / 34.5 | **32.2** / 42.4 | **28.5** / 34.8 | Salsa 5, level 1, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.6** / 194 | **356** / 1772 | **128** / 917 | Salsa 5, level 0, Guacamole 1 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **207** / 561 | 853 / **295** | Salsa 1, level 0, Guacamole 3 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **2336** / 15242 | **1829** / 12072 | Salsa 3, level 0, Guacamole 1 |
| Motion: distinct frames shown, fps | broadband | – | 28 / **30** | 24.8 / 25 | Salsa 5, level 5, Guacamole 2 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **37.5** / 57 | **45.5** / 64.5 | Salsa 11, level 0, Guacamole 1 |
| Settled picture against the target's, PSNR, dB | constrained | – | 27.1 / **31.3** | 27.3 / **52.7** | Salsa 1, level 0, Guacamole 2 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | – | – | Salsa 0, level 0, Guacamole 0 |
| Back after a 5 s outage, ms | broadband | – | **982** / 3384 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13211** / 17448 | **11733** / 17446 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **65.1** / 262 | **81.6** / 257 | **93** / 342 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **24.4** / 35.8 | **14.9** / 34 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **31.9** / 42.1 | 41.4 / **33.9** | Salsa 2, level 0, Guacamole 2 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **1379** / 1398 | **1379** / 1398 | 1379 / 1398 | Salsa 2, level 4, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **20.5** / 1319 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **227** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 132, level 23, Guacamole leads 63, of 218 rows.**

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

- First picture, web client cached, VNC, `lan`: Guacamole 90.1 against Salsa 163 ms
- First picture, web client cached, RDP, `lan`: Guacamole 267 against Salsa 1565 ms
- First picture, web client cached, VNC, `broadband`: Guacamole 206 against Salsa 296 ms
- First picture, web client cached, RDP, `broadband`: Guacamole 378 against Salsa 1728 ms
- First picture, web client cached, SSH, `transcontinental`: Guacamole 672 against Salsa 1129 ms
- First picture, web client cached, VNC, `transcontinental`: Guacamole 781 against Salsa 1082 ms
- First picture, web client cached, RDP, `transcontinental`: Guacamole 1000 against Salsa 2471 ms
- First picture, web client cached, SSH, `lossy-wifi`: Guacamole 348 against Salsa 482 ms
- First picture, web client cached, VNC, `lossy-wifi`: Guacamole 303 against Salsa 543 ms
- First picture, web client cached, RDP, `lossy-wifi`: Guacamole 520 against Salsa 2010 ms
- First picture, web client cached, SSH, `mobile`: Guacamole 851 against Salsa 1625 ms
- First picture, web client cached, VNC, `mobile`: Guacamole 1088 against Salsa 1698 ms
- First picture, web client cached, RDP, `mobile`: Guacamole 1250 against Salsa 3059 ms
- First picture, web client cached, SSH, `constrained`: Guacamole 1189 against Salsa 2344 ms
- First picture, web client cached, VNC, `constrained`: Guacamole 1861 against Salsa 2127 ms
- First picture, web client cached, RDP, `constrained`: Guacamole 1752 against Salsa 4219 ms
- First picture, empty cache, VNC, `lan`: Guacamole 166 against Salsa 205 ms
- First picture, empty cache, RDP, `lan`: Guacamole 369 against Salsa 4625 ms
- Web client's code, uncompressed, SSH, `lan`: Guacamole 1393 against Salsa 1584 kB
- Web client's code, uncompressed, VNC, `lan`: Guacamole 1393 against Salsa 1661 kB
- Web client's code, uncompressed, RDP, `lan`: Guacamole 1393 against Salsa 1661 kB
- Web client's code, uncompressed, SSH, `mobile`: Guacamole 1393 against Salsa 1584 kB
- Web client's code, uncompressed, VNC, `mobile`: Guacamole 1393 against Salsa 1661 kB
- Web client's code, uncompressed, RDP, `mobile`: Guacamole 1393 against Salsa 1661 kB
- Key to picture, SSH, `lan`: Guacamole 15.3 against Salsa 61.8 ms
- Key to picture, SSH, `broadband`: Guacamole 38 against Salsa 82.5 ms
- Bandwidth down, scrolling text, VNC, `lan`: Guacamole 1776 against Salsa 4090 kbit/s
- Bandwidth up, scrolling text, VNC, `lan`: Guacamole 63.3 against Salsa 79.4 kbit/s
- Bandwidth down, a window dragged, VNC, `lan`: Guacamole 761 against Salsa 1619 kbit/s
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 286 against Salsa 1068 kbit/s
- Bandwidth down, a window dragged, RDP, `broadband`: Guacamole 295 against Salsa 853 kbit/s
- Bandwidth up, a window dragged, VNC, `lan`: Guacamole 59.9 against Salsa 70.9 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 40.1 against Salsa 59.2 kbit/s
- Bandwidth up, a window dragged, RDP, `broadband`: Guacamole 38.7 against Salsa 45 kbit/s
- Bandwidth down, video in a window, VNC, `lan`: Guacamole 15237 against Salsa 37166 kbit/s
- Bandwidth up, video in a window, VNC, `lan`: Guacamole 143 against Salsa 227 kbit/s
- Motion: distinct frames shown, VNC, `broadband`: Guacamole 30 against Salsa 28 fps
- Motion: distinct frames shown, VNC, `transcontinental`: Guacamole 30 against Salsa 28 fps
- Motion: longest freeze, VNC, `broadband`: Guacamole 50 against Salsa 83.3 ms
- Motion: longest freeze, VNC, `transcontinental`: Guacamole 50 against Salsa 133 ms
- Motion: longest freeze, RDP, `lossy-wifi`: Guacamole 200 against Salsa 904 ms
- Motion: age of the frame shown, less the target's own delay, RDP, `mobile`: Guacamole 742 against Salsa 4601 ms
- Settled picture against the target's, PSNR, VNC, `constrained`: Guacamole 31.3 against Salsa 27.1 dB
- Settled picture against the target's, PSNR, RDP, `constrained`: Guacamole 52.7 against Salsa 27.3 dB
- Settled picture against the target's, SSIM, VNC, `constrained`: Guacamole 0.983 against Salsa 0.953
- Settled picture against the target's, SSIM, RDP, `constrained`: Guacamole 1 against Salsa 0.964
- Settled picture: pixels exactly the target's, VNC, `constrained`: Guacamole 85.6 against Salsa 12.4 %
- Settled picture: pixels exactly the target's, RDP, `constrained`: Guacamole 94.7 against Salsa 22.7 %
- Server CPU, idle session, RDP, `lan`: Guacamole 0.249 against Salsa 0.373 % of a core
- Server CPU, idle session, SSH, `broadband`: Guacamole 0.125 against Salsa 0.311 % of a core
- Server CPU, idle session, VNC, `broadband`: Guacamole 0.187 against Salsa 0.684 % of a core
- Server CPU, idle session, RDP, `broadband`: Guacamole 0.249 against Salsa 0.623 % of a core
- Server CPU, typing, VNC, `lan`: Guacamole 1.99 against Salsa 2.19 % of a core
- Server CPU, typing, VNC, `broadband`: Guacamole 1.89 against Salsa 2.79 % of a core
- Server CPU, a window dragged, RDP, `lan`: Guacamole 9.55 against Salsa 11.5 % of a core
- Server CPU, a window dragged, VNC, `broadband`: Guacamole 8.75 against Salsa 11.8 % of a core
- Browser CPU, typing, SSH, `lan`: Guacamole 13.9 against Salsa 46.8 % of a core
- Browser CPU, typing, RDP, `lan`: Guacamole 14.9 against Salsa 22.7 % of a core
- Browser CPU, typing, SSH, `broadband`: Guacamole 14 against Salsa 49.3 % of a core
- Browser CPU, typing, VNC, `broadband`: Guacamole 15.4 against Salsa 18.8 % of a core
- Browser CPU, typing, RDP, `broadband`: Guacamole 15.2 against Salsa 22.5 % of a core
- Browser CPU, video in a window, RDP, `lan`: Guacamole 33.4 against Salsa 42.2 % of a core
- Browser CPU, video in a window, RDP, `broadband`: Guacamole 33.9 against Salsa 41.4 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 126 (117–129, n=5) | 183 (179–193, n=5) | Salsa |
| lan | VNC | 163 (151–188, n=5) | 90.1 (83.4–99.4, n=5) | Guacamole |
| lan | RDP | 1565 (1550–1570, n=5) | 267 (255–282, n=5) | Guacamole |
| broadband | SSH | 264 (261–283, n=5) | 259 (246–266, n=5) | level |
| broadband | VNC | 296 (282–307, n=5) | 206 (186–209, n=5) | Guacamole |
| broadband | RDP | 1728 (1710–1730, n=5) | 378 (370–385, n=5) | Guacamole |
| transcontinental | SSH | 1129 (949–1136, n=5) | 672 (654–681, n=5) | Guacamole |
| transcontinental | VNC | 1082 (1073–1197, n=5) | 781 (775–792, n=5) | Guacamole |
| transcontinental | RDP | 2471 (2465–2505, n=5) | 1000 (974–1012, n=5) | Guacamole |
| lossy-wifi | SSH | 482 (442–733, n=5) | 348 (324–648, n=5) | Guacamole |
| lossy-wifi | VNC | 543 (492–1803, n=5) | 303 (296–324, n=5) | Guacamole |
| lossy-wifi | RDP | 2010 (1747–2242, n=5) | 520 (501–569, n=5) | Guacamole |
| mobile | SSH | 1625 (1566–1827, n=5) | 851 (835–895, n=5) | Guacamole |
| mobile | VNC | 1698 (1650–2177, n=5) | 1088 (1075–1231, n=5) | Guacamole |
| mobile | RDP | 3059 (2976–4003, n=5) | 1250 (1197–1319, n=5) | Guacamole |
| constrained | SSH | 2344 (2109–2359, n=5) | 1189 (1181–1196, n=5) | Guacamole |
| constrained | VNC | 2127 (2116–2142, n=5) | 1861 (1854–1875, n=5) | Guacamole |
| constrained | RDP | 4219 (4196–4253, n=5) | 1752 (1749–1802, n=5) | Guacamole |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 171 (162–178, n=3) | 267 (257–270, n=3) | Salsa |
| lan | VNC | 205 (174–212, n=3) | 166 (157–174, n=3) | Guacamole |
| lan | RDP | 4625 (1592–7657, n=2) | 369 (368–372, n=3) | Guacamole |
| mobile | SSH | 7968 (5722–10215, n=2) | 8550 (6981–10119, n=2) | Salsa |
| mobile | VNC | 7607 (6481–8734, n=2) | 8196 (6162–10230, n=2) | Salsa |
| mobile | RDP | 8671 (7705–9636, n=2) | 10073 (8857–11289, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1617 (1604–1617, n=3) | 2196 (2195–2196, n=3) | Salsa |
| lan | VNC | 1714 (1626–1716, n=3) | 2187 (2186–2190, n=3) | Salsa |
| lan | RDP | 1742 (1741–1743, n=2) | 2201 (2201–2201, n=3) | Salsa |
| mobile | SSH | 1657 (1650–1664, n=2) | 2241 (2237–2244, n=2) | Salsa |
| mobile | VNC | 1709 (1706–1712, n=2) | 2240 (2196–2284, n=2) | Salsa |
| mobile | RDP | 1755 (1746–1765, n=2) | 2082 (1844–2319, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 25 (25–25, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 31 (31–31, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 31 (31–31, n=2) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 25 (25–25, n=2) | 32 (32–32, n=2) | Salsa |
| mobile | VNC | 31 (31–31, n=2) | 32.5 (31–34, n=2) | level |
| mobile | RDP | 31 (31–31, n=2) | 30 (26–34, n=2) | level |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1379 (1379–1379, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 1379 (1379–1379, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 1379 (1379–1379, n=2) | 1398 (1398–1398, n=3) | level |
| mobile | SSH | 1379 (1379–1379, n=2) | 1398 (1398–1398, n=2) | level |
| mobile | VNC | 1379 (1379–1379, n=2) | 1398 (1398–1398, n=2) | level |
| mobile | RDP | 1379 (1379–1379, n=2) | 1398 (1398–1398, n=2) | level |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1584 (1584–1584, n=3) | 1393 (1393–1393, n=3) | Guacamole |
| lan | VNC | 1661 (1661–1661, n=3) | 1393 (1393–1393, n=3) | Guacamole |
| lan | RDP | 1661 (1661–1661, n=2) | 1393 (1393–1393, n=3) | Guacamole |
| mobile | SSH | 1584 (1584–1584, n=2) | 1393 (1393–1393, n=2) | Guacamole |
| mobile | VNC | 1661 (1661–1661, n=2) | 1393 (1393–1393, n=2) | Guacamole |
| mobile | RDP | 1661 (1661–1661, n=2) | 1393 (1393–1393, n=2) | Guacamole |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 61.8 (55.9–67.3, n=20) | 15.3 (5.22–25.9, n=20) | Guacamole |
| lan | VNC | 24.8 (19.5–29.2, n=20) | 38.5 (32.2–43.7, n=20) | Salsa |
| lan | RDP | 30.2 (21.9–36.2, n=20) | 34.4 (27.9–42, n=20) | Salsa |
| broadband | SSH | 82.5 (79.2–551, n=20) | 38 (27.2–43.7, n=20) | Guacamole |
| broadband | VNC | 46.8 (40.4–51.8, n=20) | 53.7 (49.3–63.2, n=20) | Salsa |
| broadband | RDP | 49.1 (42.4–56.5, n=20) | 56 (51.1–64.1, n=20) | Salsa |
| transcontinental | SSH | 44.8 (35.6–59.2, n=20) | 135 (127–142, n=20) | Salsa |
| transcontinental | VNC | 149 (144–153, n=10) | 158 (149–165, n=10) | Salsa |
| transcontinental | RDP | 151 (145–154, n=10) | 160 (150–163, n=10) | Salsa |
| lossy-wifi | SSH | 44 (36.6–48.8, n=20) | 57.2 (52–111, n=20) | Salsa |
| lossy-wifi | VNC | 65.2 (59.3–76.3, n=10) | 78.9 (68.7–88.1, n=10) | Salsa |
| lossy-wifi | RDP | 72.9 (65.4–76.4, n=10) | 72.9 (68.5–86.3, n=10) | level |
| mobile | SSH | 45 (35.4–58.3, n=20) | 166 (149–213, n=20) | Salsa |
| mobile | VNC | 172 (165–186, n=10) | 190 (173–217, n=10) | Salsa |
| mobile | RDP | 183 (175–212, n=10) | 204 (179–224, n=10) | Salsa |
| constrained | SSH | 43.1 (37.2–50, n=20) | 265 (260–273, n=20) | Salsa |
| constrained | VNC | 281 (273–287, n=10) | 287 (281–297, n=10) | level |
| constrained | RDP | 280 (276–285, n=10) | 288 (281–295, n=10) | level |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.803 | 3.67 | Salsa |
| lan | VNC | 0.792 | 1.92 | Salsa |
| lan | RDP | 1.27 | 2.06 | Salsa |
| broadband | SSH | 0.907 (0.616–1.2, n=2) | 3.65 (3.6–3.7, n=2) | Salsa |
| broadband | VNC | 0.939 (0.623–1.25, n=2) | 1.96 (1.63–2.29, n=2) | Salsa |
| broadband | RDP | 1.14 (0.772–1.51, n=2) | 1.94 (1.79–2.09, n=2) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.34 | 4.29 | Salsa |
| lan | VNC | 1.4 | 2.94 | Salsa |
| lan | RDP | 1.73 | 2.94 | Salsa |
| broadband | SSH | 1.42 (1.22–1.61, n=2) | 4.34 (4.29–4.39, n=2) | Salsa |
| broadband | VNC | 1.48 (1.23–1.73, n=2) | 2.94 (2.78–3.11, n=2) | Salsa |
| broadband | RDP | 1.56 (1.36–1.76, n=2) | 2.99 (2.94–3.05, n=2) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.5 | 35.2 | Salsa |
| lan | VNC | 43.3 | 42.4 | level |
| lan | RDP | 28.9 | 35.2 | Salsa |
| broadband | SSH | 27.8 (27.4–28.2, n=2) | 34.5 (33.8–35.3, n=2) | Salsa |
| broadband | VNC | 32.2 (32–32.4, n=2) | 42.4 (42.3–42.5, n=2) | Salsa |
| broadband | RDP | 28.5 (28–29, n=2) | 34.8 (34.1–35.4, n=2) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 21 | 26.8 | Salsa |
| lan | VNC | 23 | 26.5 | Salsa |
| lan | RDP | 22.7 | 26.6 | Salsa |
| broadband | SSH | 22.8 (22.6–23, n=2) | 26.6 (26.6–26.6, n=2) | Salsa |
| broadband | VNC | 22.2 (22.1–22.3, n=2) | 27.4 (27–27.7, n=2) | Salsa |
| broadband | RDP | 22.4 (22.3–22.4, n=2) | 26.2 (26.1–26.3, n=2) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 53.9 | 194 | Salsa |
| lan | VNC | 4090 | 1776 | Guacamole |
| lan | RDP | 138 | 915 | Salsa |
| broadband | SSH | 54.6 (54.4–54.7, n=2) | 194 (194–195, n=2) | Salsa |
| broadband | VNC | 356 (346–366, n=2) | 1772 (1768–1775, n=2) | Salsa |
| broadband | RDP | 128 (128–128, n=2) | 917 (916–917, n=2) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.1 | 42.1 | Salsa |
| lan | VNC | 79.4 | 63.3 | Guacamole |
| lan | RDP | 22.4 | 35.7 | Salsa |
| broadband | SSH | 15.4 (15.1–15.6, n=2) | 41.9 (41.8–42.1, n=2) | Salsa |
| broadband | VNC | 12.4 (12.3–12.6, n=2) | 63.1 (63.1–63.1, n=2) | Salsa |
| broadband | RDP | 20.6 (20.5–20.7, n=2) | 35.9 (35.6–36.3, n=2) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1619 | 761 | Guacamole |
| lan | RDP | 1068 | 286 | Guacamole |
| broadband | VNC | 207 (206–207, n=2) | 561 (558–564, n=2) | Salsa |
| broadband | RDP | 853 (842–864, n=2) | 295 (282–307, n=2) | Guacamole |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 70.9 | 59.9 | Guacamole |
| lan | RDP | 59.2 | 40.1 | Guacamole |
| broadband | VNC | 43.4 (43–43.8, n=2) | 47.1 (46.4–47.8, n=2) | Salsa |
| broadband | RDP | 45 (44.9–45.1, n=2) | 38.7 (36.2–41.2, n=2) | Guacamole |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 37166 | 15237 | Guacamole |
| lan | RDP | 1845 | 12015 | Salsa |
| broadband | VNC | 2336 (2326–2346, n=2) | 15242 (15232–15253, n=2) | Salsa |
| broadband | RDP | 1829 (1827–1831, n=2) | 12072 (12033–12110, n=2) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 227 | 143 | Guacamole |
| lan | RDP | 45.8 | 108 | Salsa |
| broadband | VNC | 26 (25.9–26.1, n=2) | 174 (173–174, n=2) | Salsa |
| broadband | RDP | 21.3 (21.2–21.4, n=2) | 165 (163–168, n=2) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| lan | RDP | 25 (24.5–25, n=3) | 25 (24.5–25, n=3) | level |
| broadband | VNC | 28 (26–30, n=6) | 30 (30–30, n=6) | Guacamole |
| broadband | RDP | 24.8 (24.5–25, n=6) | 25 (24.5–25, n=6) | level |
| transcontinental | VNC | 28 (26.5–29, n=3) | 30 (30–30, n=3) | Guacamole |
| transcontinental | RDP | 25 (24.5–25, n=3) | 25 (24.5–25, n=3) | level |
| lossy-wifi | VNC | 27.5 (27.5–28, n=3) | 6.5 (6–9.5, n=3) | Salsa |
| lossy-wifi | RDP | 9.5 (8.5–23.5, n=3) | 9.5 (9.5–9.5, n=3) | level |
| mobile | VNC | 11 (11–13, n=3) | 4.5 (4.5–5, n=3) | Salsa |
| mobile | RDP | 10 (3.5–13, n=3) | 5 (4–5.5, n=3) | Salsa |
| constrained | VNC | 30 (29.5–30, n=3) | 4 (3.5–4.5, n=3) | Salsa |
| constrained | RDP | 8.5 (0–13, n=3) | 2 (2–6, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| lan | RDP | 50 (50–50, n=3) | 50 (50–50, n=3) | level |
| broadband | VNC | 83.3 (33.3–100, n=6) | 50 (50–50, n=6) | Guacamole |
| broadband | RDP | 50 (50–50, n=6) | 50 (50–66.7, n=6) | level |
| transcontinental | VNC | 133 (100–133, n=3) | 50 (50–50, n=3) | Guacamole |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–66.7, n=3) | level |
| lossy-wifi | VNC | 83.3 (83.3–100, n=3) | 267 (217–367, n=3) | Salsa |
| lossy-wifi | RDP | 904 (133–1296, n=3) | 200 (167–200, n=3) | Guacamole |
| mobile | VNC | 283 (267–333, n=3) | 400 (283–550, n=3) | Salsa |
| mobile | RDP | 217 (117–1442, n=3) | 411 (317–500, n=3) | Salsa |
| constrained | VNC | 83.3 (66.7–100, n=3) | 483 (317–800, n=3) | Salsa |
| constrained | RDP | 450 (117–2000, n=3) | 483 (250–517, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 25 (25–25, n=3) | 31 (31–31, n=3) | Salsa |
| lan | RDP | 33 (33–33, n=3) | 56 (56–56, n=3) | Salsa |
| broadband | VNC | 37.5 (34–42, n=6) | 57 (55–59, n=6) | Salsa |
| broadband | RDP | 45.5 (45–47, n=6) | 64.5 (54–69, n=6) | Salsa |
| transcontinental | VNC | 86 (86–86, n=3) | 119 (119–119, n=3) | Salsa |
| transcontinental | RDP | 99 (99–99, n=3) | 124 (124–124, n=3) | Salsa |
| lossy-wifi | VNC | 53 (53–53, n=3) | 205 (204–387, n=3) | Salsa |
| lossy-wifi | RDP | 82 (65–865, n=3) | 201 (200–201, n=3) | Salsa |
| mobile | VNC | 116 (116–116, n=3) | 615 (432–1417, n=3) | Salsa |
| mobile | RDP | 4601 (3518–5168, n=3) | 742 (674–2275, n=3) | Guacamole |
| constrained | VNC | 174 (158–175, n=3) | 1036 (585–1185, n=3) | Salsa |
| constrained | RDP | 3184 (2817–3550, n=2) | 4991 (3208–5625, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | – | 26.9 (26.9–27, n=3) | – |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 27.1 (27–27.2, n=3) | 31.3 (31.3–56.8, n=3) | Guacamole |
| constrained | RDP | 27.3 (27.2–27.3, n=3) | 52.7 (32–52.7, n=3) | Guacamole |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | – | 0.976 (0.976–0.976, n=3) | – |
| lan | RDP | 1 (1–1, n=3) | 0.975 (0.975–0.975, n=3) | Salsa |
| constrained | VNC | 0.953 (0.952–0.954, n=3) | 0.983 (0.983–1, n=3) | Guacamole |
| constrained | RDP | 0.964 (0.962–0.965, n=3) | 1 (0.985–1, n=3) | Guacamole |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | – | 51.1 (51.1–51.2, n=3) | – |
| lan | RDP | 100 (100–100, n=3) | 46.4 (46.4–46.4, n=3) | Salsa |
| constrained | VNC | 12.4 (12–12.6, n=3) | 85.6 (85.4–100, n=3) | Guacamole |
| constrained | RDP | 22.7 (21.9–24.5, n=3) | 94.7 (83–94.7, n=3) | Guacamole |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | – | – | – |
| lan | RDP | 314 (313–334, n=3) | – | – |
| constrained | VNC | – | 13341 | – |
| constrained | RDP | – | 5340 (309–10371, n=2) | – |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 982 (394–2000, n=3) | 3384 (3263–3659, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 11733 (11684–13088, n=3) | 17446 (17272–17662, n=3) | Salsa |
| broadband | SSH | 13211 | 17448 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 20.5 (18.6–24.3, n=3) | 1319 (1290–1333, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 227 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 28.2 | 216 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 65.1 | 262 | Salsa |
| lan | VNC | 81.6 | 257 | Salsa |
| lan | RDP | 93 | 342 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.499 | 0.747 | Salsa |
| lan | VNC | 0.497 | 0.499 | level |
| lan | RDP | 0.373 | 0.249 | Guacamole |
| broadband | SSH | 0.311 (0.249–0.374, n=2) | 0.125 (0.125–0.125, n=2) | Guacamole |
| broadband | VNC | 0.684 (0.622–0.746, n=2) | 0.187 (0.125–0.249, n=2) | Guacamole |
| broadband | RDP | 0.623 (0.623–0.623, n=2) | 0.249 (0.249–0.249, n=2) | Guacamole |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.797 | 1.79 | Salsa |
| lan | VNC | 2.19 | 1.99 | Guacamole |
| lan | RDP | 1.59 | 2.19 | Salsa |
| broadband | SSH | 1.29 (1.2–1.4, n=2) | 1.4 (1.2–1.59, n=2) | Salsa |
| broadband | VNC | 2.79 (2.59–2.99, n=2) | 1.89 (1.59–2.19, n=2) | Guacamole |
| broadband | RDP | 1.49 (1.39–1.59, n=2) | 1.59 (1.39–1.79, n=2) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.79 | 7.57 | Salsa |
| lan | VNC | 6.97 | 11.4 | Salsa |
| lan | RDP | 4.18 | 6.78 | Salsa |
| broadband | SSH | 1.79 (1.79–1.79, n=2) | 6.38 (6.17–6.58, n=2) | Salsa |
| broadband | VNC | 9.95 (9.95–9.95, n=2) | 10.5 (10.2–10.8, n=2) | level |
| broadband | RDP | 4.28 (4.18–4.38, n=2) | 6.77 (6.57–6.97, n=2) | Salsa |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 6.57 | 11.6 | Salsa |
| lan | RDP | 11.5 | 9.55 | Guacamole |
| broadband | VNC | 11.8 (11.7–11.9, n=2) | 8.75 (8.56–8.94, n=2) | Guacamole |
| broadband | RDP | 9.06 (8.56–9.56, n=2) | 9.06 (8.76–9.36, n=2) | level |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 21.3 | 37.9 | Salsa |
| lan | RDP | 15.1 | 35.5 | Salsa |
| broadband | VNC | 24.4 (24.1–24.7, n=2) | 35.8 (35.6–36, n=2) | Salsa |
| broadband | RDP | 14.9 (14.9–14.9, n=2) | 34 (33.9–34.1, n=2) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 46.8 | 13.9 | Guacamole |
| lan | VNC | 15.9 | 15.7 | level |
| lan | RDP | 22.7 | 14.9 | Guacamole |
| broadband | SSH | 49.3 (49–49.6, n=2) | 14 (13.9–14.1, n=2) | Guacamole |
| broadband | VNC | 18.8 (18.7–18.9, n=2) | 15.4 (14.5–16.3, n=2) | Guacamole |
| broadband | RDP | 22.5 (22.5–22.5, n=2) | 15.2 (14.9–15.5, n=2) | Guacamole |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 35.9 | 41.2 | Salsa |
| lan | RDP | 42.2 | 33.4 | Guacamole |
| broadband | VNC | 31.9 (31.6–32.2, n=2) | 42.1 (41.5–42.7, n=2) | Salsa |
| broadband | RDP | 41.4 (41.4–41.5, n=2) | 33.9 (33.7–34.1, n=2) | Guacamole |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 7.03 | 7.82 | Salsa |
| lan | VNC | 5.61 | 7.96 | Salsa |
| lan | RDP | 4.82 | 13.1 | Salsa |
| broadband | SSH | 8.84 (8.48–9.19, n=2) | 11.8 (11.7–11.8, n=2) | Salsa |
| broadband | VNC | 5.09 (4.7–5.48, n=2) | 10.1 (8.06–12.2, n=2) | Salsa |
| broadband | RDP | 5.27 (4.83–5.71, n=2) | 10.5 (8.23–12.8, n=2) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.91 | 9.91 | Salsa |
| lan | RDP | 6.01 | 8.7 | Salsa |
| broadband | VNC | 5.42 (5.28–5.57, n=2) | 8.71 (8.7–8.71, n=2) | Salsa |
| broadband | RDP | 5.54 (5.54–5.54, n=2) | 9.83 (9.53–10.1, n=2) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | – | the session failed in each of 3: see the sessions that failed |
| lan | VNC | Guacamole | 0 of 3 | never (27 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 314 ms, 334 ms, 313 ms |
| constrained | VNC | Guacamole | 1 of 3 | never (31.3 dB after 15 s), 13341 ms, never (31.3 dB after 15 s) |
| constrained | VNC | Salsa | 0 of 3 | never (27.2 dB after 15 s), never (27.1 dB after 15 s), never (27 dB after 15 s) |
| constrained | RDP | Salsa | 0 of 3 | never (27.3 dB after 15 s), never (27.3 dB after 15 s), never (27.2 dB after 15 s) |
| constrained | RDP | Guacamole | 2 of 3 | never (32 dB after 15 s), 10371 ms, 309 ms |

## Sessions that failed

| Profile | Protocol | Product | During | The product's word for it |
|---|---|---|---|---|
| lan | VNC | Salsa | time to sharp | target_protocol: the VNC server broke the protocol: a Tight JPEG of 480 × 3 in 9381 bytes |
| lan | VNC | Salsa | time to sharp | target_protocol: the VNC server broke the protocol: a Tight JPEG of 480 × 3 in 9381 bytes |
| lan | VNC | Salsa | time to sharp | target_protocol: the VNC server broke the protocol: a Tight JPEG of 480 × 3 in 9381 bytes |
| lan | RDP | Salsa | a cold open | no picture of the session |

## How Salsa's sessions travelled

| Profile | Protocol | Transport (why), egress, video codec (sessions) |
|---|---|---|
| lan | SSH | webtransport (won the race), –, – (6) |
| lan | VNC | webtransport (won the race), passthrough, av01.0.05M.08 (5) |
| lan | RDP | webtransport (won the race), passthrough, – (6) |
| broadband | SSH | webtransport (won the race), –, – (7) |
| broadband | VNC | webtransport (won the race), v, av01.0.05M.08 (7) |
| broadband | RDP | webtransport (won the race), passthrough, – (6) |
| transcontinental | SSH | webtransport (won the race), –, – (5) |
| transcontinental | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| transcontinental | RDP | webtransport (won the race), passthrough, – (5) |
| lossy-wifi | SSH | webtransport (won the race), –, – (4); wss (the app remembered a lost race: WSS alone), –, – (1) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| lossy-wifi | RDP | webtransport (won the race), passthrough, – (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| mobile | SSH | webtransport (won the race), –, – (5) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| mobile | RDP | webtransport (won the race), passthrough, – (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), passthrough, – (4); webtransport (won the race), v, av01.0.05M.08 (1) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Guacamole | 3263 ms | yes | no |
| VNC | 5 s | Guacamole | 3384 ms | yes | no |
| VNC | 5 s | Guacamole | 3659 ms | yes | no |
| VNC | 20 s | Guacamole | 17272 ms | no | no |
| VNC | 20 s | Guacamole | 17446 ms | no | no |
| VNC | 20 s | Guacamole | 17662 ms | no | no |
| VNC | 5 s | Salsa | 2000 ms | yes | no |
| VNC | 5 s | Salsa | 394 ms | yes | no |
| VNC | 5 s | Salsa | 982 ms | yes | no |
| VNC | 20 s | Salsa | 13088 ms | yes | no |
| VNC | 20 s | Salsa | 11684 ms | yes | no |
| VNC | 20 s | Salsa | 11733 ms | yes | no |
| SSH | 20 s | Salsa | 13211 ms | yes | no |
| SSH | 20 s | Guacamole | 17448 ms | no | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.09 ms | – | – | 0 % | yes |
| `broadband` | 20.3 ms | 50002 kbit/s | 20002 kbit/s | 0 % | yes |
| `transcontinental` | 120 ms | 20002 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.5 ms | 19996 kbit/s | 10004 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 250 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 46 ms at the median (28–87, n=28).

## The machine while it ran

10.4 % of its CPU busy on average (16.5 % at p90, the run's own browser and both products included); the 1-minute load 0.77 on average, 3.16 at most, sampled every 5 s (n=844). The run took 70.5 min.
<!-- bench:end -->
