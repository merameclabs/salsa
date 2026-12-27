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
- **The pictures are read from DevTools' screencast,** which gives at most about 60 frames a
  second and has a cost of its own: the same for both products.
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
Run `2026-12-26T16:29:03Z`: Salsa `salsa 0.2.0` at `cb8aaebf667e`; Guacamole (nix mode: guacamole-client 1.6.0, guacamole-server 1.6.0-unstable-2026-08-16, guacd-freerdp 3.30.0, java 21.0.12.1+1, nginx 1.30.6, tomcat 9.0.120, guacd Guacamole proxy daemon (guacd) version 1.6.1); chromium 156.0.8078.4, headless; 7 cores, aarch64, Linux 7.0.0-38-generic.

## In short

Each cell is Salsa / Guacamole, the medians, the leader's in bold. The last column counts who leads over every profile and protocol the indicator was measured on.

| Indicator | Profile | SSH | VNC | RDP | Over all profiles |
|---|---|---|---|---|---|
| First picture, web client cached, ms | broadband | **160** / 256 | **156** / 203 | **330** / 381 | Salsa 15, level 2, Guacamole 1 |
| First picture, empty cache, ms | mobile | **2922** / 7893 | **3216** / 9505 | **3155** / 8116 | Salsa 6, level 0, Guacamole 0 |
| Key to picture, ms | broadband | 36.6 / 35.3 | **45.1** / 60.5 | **48.1** / 62.2 | Salsa 15, level 3, Guacamole 0 |
| Bandwidth down, idle, kbit/s | broadband | **0.805** / 3.56 | **0.875** / 1.86 | **0.917** / 1.96 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, typing, kbit/s | broadband | **26.1** / 33.6 | **33.3** / 42.5 | **33.3** / 35.2 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, scrolling text, kbit/s | broadband | **54.3** / 195 | **247** / 1791 | **195** / 915 | Salsa 6, level 0, Guacamole 0 |
| Bandwidth down, a window dragged, kbit/s | broadband | – | **189** / 896 | **269** / 545 | Salsa 3, level 0, Guacamole 1 |
| Bandwidth down, video in a window, kbit/s | broadband | – | **1946** / 15247 | **1636** / 12022 | Salsa 4, level 0, Guacamole 0 |
| Motion: distinct frames shown, fps | broadband | – | 30 / 30 | 25 / 25 | Salsa 6, level 6, Guacamole 0 |
| Motion: age of the frame shown, less the target's own delay, ms | broadband | – | **34** / 42 | **42** / 67 | Salsa 12, level 0, Guacamole 0 |
| Settled picture against the target's, PSNR, dB | constrained | – | **60.7** / 49 | **60.7** / 52.7 | Salsa 4, level 0, Guacamole 0 |
| Time to sharp (45 dB) after motion stops, ms | constrained | – | **333** / 7147 | 1149 / **329** | Salsa 1, level 0, Guacamole 1 |
| Back after a 5 s outage, ms | broadband | – | **779** / 3368 | – | Salsa 1, level 0, Guacamole 0 |
| Back after a 20 s outage, ms | broadband | **13607** / 18004 | **12792** / 17506 | – | Salsa 2, level 0, Guacamole 0 |
| Server: memory, one session open, MB | lan | **74.6** / 276 | **128** / 323 | **91.8** / 473 | Salsa 3, level 0, Guacamole 0 |
| Server CPU, video in a window, % of a core | broadband | – | **24** / 37 | **29.8** / 37.3 | Salsa 4, level 0, Guacamole 0 |
| Browser CPU, video in a window, % of a core | broadband | – | **32.3** / 41.1 | **27.5** / 35.5 | Salsa 4, level 0, Guacamole 0 |
| Web client's code as sent (JS, WASM, CSS), kB | lan | **298** / 1398 | **274** / 1398 | **274** / 1398 | Salsa 6, level 0, Guacamole 0 |
| Server: start to first HTTPS 200, ms | lan | **34.9** / 1185 |  |  | Salsa 1, level 0, Guacamole 0 |
| Server: installed size, MB | lan | **228** / 1726 |  |  | Salsa 1, level 0, Guacamole 0 |

**Salsa leads 188, level 20, Guacamole leads 15, of 223 rows.**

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

- First picture, web client cached, VNC, `lan`: Guacamole 98.6 against Salsa 105 ms
- Bandwidth down, a window dragged, RDP, `lan`: Guacamole 550 against Salsa 2429 kbit/s
- Bandwidth up, a window dragged, RDP, `lan`: Guacamole 55.5 against Salsa 96.1 kbit/s
- Time to sharp (45 dB) after motion stops, RDP, `constrained`: Guacamole 329 against Salsa 1149 ms
- Server CPU, idle session, RDP, `lan`: Guacamole 0.454 against Salsa 0.497 % of a core
- Server CPU, idle session, VNC, `broadband`: Guacamole 0.428 against Salsa 0.567 % of a core
- Server CPU, idle session, RDP, `broadband`: Guacamole 0.422 against Salsa 0.536 % of a core
- Server CPU, scrolling text, RDP, `broadband`: Guacamole 6.99 against Salsa 8.72 % of a core
- Server CPU, a window dragged, VNC, `lan`: Guacamole 13.8 against Salsa 15.8 % of a core
- Server CPU, a window dragged, RDP, `lan`: Guacamole 18.6 against Salsa 24.8 % of a core
- Server CPU, a window dragged, VNC, `broadband`: Guacamole 13.5 against Salsa 15.6 % of a core
- Server CPU, a window dragged, RDP, `broadband`: Guacamole 18.4 against Salsa 28.5 % of a core
- Browser CPU, typing, SSH, `lan`: Guacamole 21.8 against Salsa 22.7 % of a core
- Browser CPU, typing, RDP, `lan`: Guacamole 21.1 against Salsa 22.6 % of a core
- Browser CPU, typing, SSH, `broadband`: Guacamole 21 against Salsa 23.9 % of a core

## Every row

The median, then (p10–p90, n). A row with one sample has no spread.

**First picture, web client cached** (ms), lower is better (`first_picture.warm`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 114 (106–133, n=5) | 193 (189–30241, n=5) | Salsa |
| lan | VNC | 105 (103–114, n=5) | 98.6 (75.4–110, n=5) | Guacamole |
| lan | RDP | 274 (268–288, n=5) | 272 (268–284, n=5) | level |
| broadband | SSH | 160 (153–186, n=5) | 256 (251–261, n=5) | Salsa |
| broadband | VNC | 156 (153–161, n=5) | 203 (190–209, n=5) | Salsa |
| broadband | RDP | 330 (317–339, n=5) | 381 (370–382, n=5) | Salsa |
| transcontinental | SSH | 474 (464–487, n=5) | 684 (680–701, n=5) | Salsa |
| transcontinental | VNC | 464 (453–467, n=5) | 788 (787–803, n=5) | Salsa |
| transcontinental | RDP | 641 (632–648, n=5) | 1015 (1001–1019, n=5) | Salsa |
| lossy-wifi | SSH | 250 (231–369, n=5) | 402 (361–661, n=5) | Salsa |
| lossy-wifi | VNC | 346 (212–523, n=5) | 336 (302–614, n=5) | level |
| lossy-wifi | RDP | 421 (381–493, n=5) | 523 (520–820, n=5) | Salsa |
| mobile | SSH | 622 (581–1221, n=5) | 877 (827–896, n=5) | Salsa |
| mobile | VNC | 632 (561–1183, n=5) | 1126 (1096–1201, n=5) | Salsa |
| mobile | RDP | 801 (771–1084, n=5) | 1288 (1191–1350, n=5) | Salsa |
| constrained | SSH | 856 (844–869, n=5) | 1228 (1218–1238, n=5) | Salsa |
| constrained | VNC | 1516 (1502–1526, n=5) | 1881 (1858–1886, n=5) | Salsa |
| constrained | RDP | 1350 (1345–1364, n=5) | 1815 (1791–1826, n=5) | Salsa |

**First picture, empty cache** (ms), lower is better (`first_picture.cold`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 180 (145–183, n=3) | 248 (242–271, n=3) | Salsa |
| lan | VNC | 146 (144–148, n=3) | 162 (155–165, n=3) | Salsa |
| lan | RDP | 299 (299–312, n=3) | 352 (340–353, n=3) | Salsa |
| mobile | SSH | 2922 (2619–3224, n=2) | 7893 (5205–10581, n=2) | Salsa |
| mobile | VNC | 3216 (3163–3269, n=2) | 9505 (6829–12181, n=2) | Salsa |
| mobile | RDP | 3155 (3116–3195, n=2) | 8116 (5777–10455, n=2) | Salsa |

**Bytes to a first picture, empty cache** (kB), lower is better (`cold.transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 361 (361–365, n=3) | 2196 (2195–2196, n=3) | Salsa |
| lan | VNC | 371 (371–372, n=3) | 2186 (2186–2187, n=3) | Salsa |
| lan | RDP | 370 (370–475, n=3) | 2201 (2201–2201, n=3) | Salsa |
| mobile | SSH | 381 (368–393, n=2) | 2085 (1875–2295, n=2) | Salsa |
| mobile | VNC | 404 (397–410, n=2) | 2039 (1999–2079, n=2) | Salsa |
| mobile | RDP | 412 (405–419, n=2) | 2259 (2207–2310, n=2) | Salsa |

**Requests to a first picture, empty cache**, lower is better (`cold.requests`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 17 (17–17, n=3) | 34 (34–34, n=3) | Salsa |
| lan | VNC | 23 (23–23, n=3) | 34 (34–34, n=3) | Salsa |
| lan | RDP | 23 (23–23, n=3) | 34 (34–34, n=3) | Salsa |
| mobile | SSH | 17 (17–17, n=2) | 31 (30–32, n=2) | Salsa |
| mobile | VNC | 23 (23–23, n=2) | 29 (28–30, n=2) | Salsa |
| mobile | RDP | 22.5 (22–23, n=2) | 32 (30–34, n=2) | Salsa |

**Web client's code as sent (JS, WASM, CSS)** (kB), lower is better (`client.code_transfer_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 298 (298–298, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | VNC | 274 (274–274, n=3) | 1398 (1398–1398, n=3) | Salsa |
| lan | RDP | 274 (274–274, n=3) | 1398 (1398–1398, n=3) | Salsa |
| mobile | SSH | 298 (298–298, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | VNC | 274 (274–274, n=2) | 1398 (1398–1398, n=2) | Salsa |
| mobile | RDP | 274 (274–274, n=2) | 1398 (1398–1398, n=2) | Salsa |

**Web client's code, uncompressed** (kB), lower is better (`client.code_uncompressed_kb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1167 (1167–1167, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | VNC | 1087 (1087–1087, n=3) | 1393 (1393–1393, n=3) | Salsa |
| lan | RDP | 1087 (1087–1087, n=3) | 1393 (1393–1393, n=3) | Salsa |
| mobile | SSH | 1167 (1167–1167, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | VNC | 1087 (1087–1087, n=2) | 1393 (1393–1393, n=2) | Salsa |
| mobile | RDP | 1087 (1087–1087, n=2) | 1393 (1393–1393, n=2) | Salsa |

**Key to picture** (ms), lower is better (`input.latency`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16.2 (8.88–23, n=20) | 18.2 (15.2–31.7, n=20) | Salsa |
| lan | VNC | 29.6 (21.4–38.8, n=20) | 40.2 (32.1–49.6, n=20) | Salsa |
| lan | RDP | 26.6 (17.7–30.8, n=20) | 39.1 (29.7–51.5, n=20) | Salsa |
| broadband | SSH | 36.6 (31.4–44.4, n=20) | 35.3 (29.2–43.5, n=20) | level |
| broadband | VNC | 45.1 (39.2–53.3, n=20) | 60.5 (52.3–72.2, n=20) | Salsa |
| broadband | RDP | 48.1 (38.9–55.9, n=20) | 62.2 (49.2–72.6, n=20) | Salsa |
| transcontinental | SSH | 14.3 (5.05–19.2, n=20) | 138 (133–149, n=20) | Salsa |
| transcontinental | VNC | 148 (144–157, n=10) | 164 (159–168, n=10) | Salsa |
| transcontinental | RDP | 155 (150–160, n=10) | 164 (159–179, n=10) | Salsa |
| lossy-wifi | SSH | 9.34 (4.26–16.1, n=20) | 61.5 (50–115, n=20) | Salsa |
| lossy-wifi | VNC | 69.9 (62.7–78.7, n=10) | 83.1 (81–85.4, n=10) | Salsa |
| lossy-wifi | RDP | 76.1 (69.1–123, n=10) | 84.7 (79.3–94.3, n=10) | Salsa |
| mobile | SSH | 10.9 (6.07–18.4, n=20) | 180 (147–198, n=20) | Salsa |
| mobile | VNC | 189 (156–202, n=10) | 193 (180–211, n=10) | level |
| mobile | RDP | 176 (157–189, n=10) | 195 (180–221, n=10) | Salsa |
| constrained | SSH | 10.2 (4.71–19.9, n=20) | 269 (261–280, n=20) | Salsa |
| constrained | VNC | 284 (278–292, n=10) | 298 (286–304, n=10) | level |
| constrained | RDP | 285 (279–286, n=10) | 299 (291–304, n=10) | Salsa |

**Bandwidth down, idle** (kbit/s), lower is better (`bandwidth.idle.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.805 (0.668–0.813, n=6) | 3.69 (3.57–3.71, n=6) | Salsa |
| lan | VNC | 0.875 (0.623–1.07, n=6) | 1.98 (1.79–2.04, n=6) | Salsa |
| lan | RDP | 0.918 (0.692–1.14, n=6) | 1.96 (1.85–1.99, n=6) | Salsa |
| broadband | SSH | 0.805 (0.668–0.813, n=6) | 3.56 (3.35–3.69, n=6) | Salsa |
| broadband | VNC | 0.875 (0.623–1.13, n=6) | 1.86 (1.68–1.99, n=6) | Salsa |
| broadband | RDP | 0.917 (0.639–1.18, n=6) | 1.96 (1.9–2.06, n=6) | Salsa |

**Bandwidth up, idle** (kbit/s), lower is better (`bandwidth.idle.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.36 (1.28–1.42, n=6) | 4.29 (4.24–4.32, n=6) | Salsa |
| lan | VNC | 1.43 (1.23–1.58, n=6) | 3 (2.87–3.03, n=6) | Salsa |
| lan | RDP | 1.46 (1.28–1.63, n=6) | 2.98 (2.89–3.02, n=6) | Salsa |
| broadband | SSH | 1.41 (1.28–1.42, n=6) | 4.26 (4.22–4.32, n=6) | Salsa |
| broadband | VNC | 1.43 (1.23–1.63, n=6) | 2.95 (2.8–3.02, n=6) | Salsa |
| broadband | RDP | 1.46 (1.23–1.67, n=6) | 3.01 (2.98–3.05, n=6) | Salsa |

**Bandwidth down, typing** (kbit/s), lower is better (`bandwidth.typing.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 14.8 (14.5–15.4, n=3) | 35.4 (35.1–35.6, n=3) | Salsa |
| lan | VNC | 33.2 (33.2–33.4, n=3) | 42.5 (42.3–43.1, n=3) | Salsa |
| lan | RDP | 28.3 (27.7–28.4, n=3) | 35.4 (35.1–36, n=3) | Salsa |
| broadband | SSH | 26.1 (25.5–26.8, n=3) | 33.6 (32.8–34.8, n=3) | Salsa |
| broadband | VNC | 33.3 (33.2–33.6, n=3) | 42.5 (41.9–42.6, n=3) | Salsa |
| broadband | RDP | 33.3 (33.2–33.7, n=3) | 35.2 (34.1–35.4, n=3) | Salsa |

**Bandwidth up, typing** (kbit/s), lower is better (`bandwidth.typing.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 16 (15.7–16.6, n=3) | 26.5 (26.4–26.6, n=3) | Salsa |
| lan | VNC | 20.6 (20.5–20.8, n=3) | 26.8 (26.5–27, n=3) | Salsa |
| lan | RDP | 23.3 (23.2–23.4, n=3) | 26.9 (26.6–27.3, n=3) | Salsa |
| broadband | SSH | 22.5 (22.2–22.7, n=3) | 26.9 (26.7–26.9, n=3) | Salsa |
| broadband | VNC | 20.6 (20.6–21.4, n=3) | 26.7 (26.7–27.6, n=3) | Salsa |
| broadband | RDP | 20.6 (20.6–20.6, n=3) | 26.5 (26.3–26.7, n=3) | Salsa |

**Bandwidth down, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 54.2 (54.1–54.4, n=3) | 182 (182–182, n=3) | Salsa |
| lan | VNC | 256 (252–276, n=3) | 1784 (1776–1784, n=3) | Salsa |
| lan | RDP | 140 (138–221, n=3) | 915 (909–919, n=3) | Salsa |
| broadband | SSH | 54.3 (54.3–54.4, n=3) | 195 (194–195, n=3) | Salsa |
| broadband | VNC | 247 (213–268, n=3) | 1791 (1790–1791, n=3) | Salsa |
| broadband | RDP | 195 (181–211, n=3) | 915 (913–922, n=3) | Salsa |

**Bandwidth up, scrolling text** (kbit/s), lower is better (`bandwidth.scroll.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 15.2 (15.2–15.3, n=3) | 42.5 (42.5–43.1, n=3) | Salsa |
| lan | VNC | 12.6 (12.1–12.7, n=3) | 63.8 (63.3–64.9, n=3) | Salsa |
| lan | RDP | 23.3 (23.1–23.3, n=3) | 35.9 (35.6–36.4, n=3) | Salsa |
| broadband | SSH | 15.1 (15–15.2, n=3) | 42.3 (42.2–43.9, n=3) | Salsa |
| broadband | VNC | 12.5 (12.1–12.7, n=3) | 63.6 (63.6–63.9, n=3) | Salsa |
| broadband | RDP | 12.4 (12.4–12.5, n=3) | 35.3 (35.1–36.5, n=3) | Salsa |

**Bandwidth down, a window dragged** (kbit/s), lower is better (`bandwidth.drag.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 189 (188–190, n=3) | 901 (900–915, n=3) | Salsa |
| lan | RDP | 2429 (2388–2429, n=3) | 550 (543–552, n=3) | Guacamole |
| broadband | VNC | 189 (188–192, n=3) | 896 (894–903, n=3) | Salsa |
| broadband | RDP | 269 (267–269, n=3) | 545 (531–549, n=3) | Salsa |

**Bandwidth up, a window dragged** (kbit/s), lower is better (`bandwidth.drag.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 61.9 (61.6–62, n=3) | 68 (66.8–68.6, n=3) | Salsa |
| lan | RDP | 96.1 (95.5–96.8, n=3) | 55.5 (55–56.4, n=3) | Guacamole |
| broadband | VNC | 58 (57.9–59.3, n=3) | 67 (66.2–67.6, n=3) | Salsa |
| broadband | RDP | 53.1 (52.9–53.5, n=3) | 55.4 (54.9–55.5, n=3) | Salsa |

**Bandwidth down, video in a window** (kbit/s), lower is better (`bandwidth.video.down`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 2026 (2006–2053, n=3) | 15207 (15200–15222, n=3) | Salsa |
| lan | RDP | 1847 (1834–1862, n=3) | 12013 (12009–12019, n=3) | Salsa |
| broadband | VNC | 1946 (1936–1978, n=3) | 15247 (15244–15265, n=3) | Salsa |
| broadband | RDP | 1636 (1604–1726, n=3) | 12022 (12010–12028, n=3) | Salsa |

**Bandwidth up, video in a window** (kbit/s), lower is better (`bandwidth.video.up`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 25 (24.6–25, n=3) | 142 (139–144, n=3) | Salsa |
| lan | RDP | 43.7 (42.6–44, n=3) | 113 (110–118, n=3) | Salsa |
| broadband | VNC | 24.2 (23.4–24.8, n=3) | 169 (167–170, n=3) | Salsa |
| broadband | RDP | 20.6 (20.1–20.6, n=3) | 163 (160–163, n=3) | Salsa |

**Motion: distinct frames shown** (fps), higher is better (`smooth.fps`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 30 (30–30, n=9) | 30 (29.5–30.5, n=9) | level |
| lan | RDP | 25 (24.5–25, n=9) | 25 (24.5–25, n=9) | level |
| broadband | VNC | 30 (30–30, n=9) | 30 (30–30, n=9) | level |
| broadband | RDP | 25 (24.5–25, n=9) | 25 (24.5–25, n=9) | level |
| transcontinental | VNC | 30 (30–30, n=3) | 30 (30–30, n=3) | level |
| transcontinental | RDP | 25 (25–25, n=3) | 24.5 (24.5–25.5, n=3) | level |
| lossy-wifi | VNC | 29 (28–29, n=3) | 8 (6.5–9.5, n=3) | Salsa |
| lossy-wifi | RDP | 24.5 (23.5–24.5, n=3) | 9.5 (9–11, n=3) | Salsa |
| mobile | VNC | 14.5 (14–15, n=3) | 4 (3.5–4.5, n=3) | Salsa |
| mobile | RDP | 21 (20–25, n=3) | 5 (4.5–5.5, n=3) | Salsa |
| constrained | VNC | 29.5 (27.5–29.5, n=3) | 4 (2.5–4.5, n=3) | Salsa |
| constrained | RDP | 25 (24–25, n=3) | 2 (1.5–2, n=3) | Salsa |

**Motion: longest freeze** (ms), lower is better (`smooth.freeze_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| lan | RDP | 50 (50–50, n=9) | 66.7 (50–66.7, n=9) | Salsa |
| broadband | VNC | 33.3 (33.3–33.3, n=9) | 50 (50–50, n=9) | Salsa |
| broadband | RDP | 50 (50–83.3, n=9) | 50 (50–66.7, n=9) | level |
| transcontinental | VNC | 33.3 (33.3–33.3, n=3) | 50 (50–50, n=3) | Salsa |
| transcontinental | RDP | 50 (50–50, n=3) | 50 (50–50, n=3) | level |
| lossy-wifi | VNC | 117 (117–117, n=3) | 250 (200–350, n=3) | Salsa |
| lossy-wifi | RDP | 100 (50–133, n=3) | 167 (133–217, n=3) | Salsa |
| mobile | VNC | 100 (100–150, n=3) | 400 (333–583, n=3) | Salsa |
| mobile | RDP | 233 (66.7–267, n=3) | 400 (300–467, n=3) | Salsa |
| constrained | VNC | 83.3 (66.7–150, n=3) | 483 (300–817, n=3) | Salsa |
| constrained | RDP | 117 (83.3–133, n=3) | 667 (650–700, n=3) | Salsa |

**Motion: age of the frame shown, less the target's own delay** (ms), lower is better (`smooth.lag_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 33 (12–34, n=9) | 40 (34–41, n=9) | Salsa |
| lan | RDP | 35 (33–36, n=9) | 52 (47–57, n=9) | Salsa |
| broadband | VNC | 34 (32–42, n=9) | 42 (41–52, n=9) | Salsa |
| broadband | RDP | 42 (41–49, n=9) | 67 (65–73, n=9) | Salsa |
| transcontinental | VNC | 96 (96–96, n=3) | 114 (113–114, n=3) | Salsa |
| transcontinental | RDP | 89 (89–89, n=3) | 124 (124–140, n=3) | Salsa |
| lossy-wifi | VNC | 52 (52–52, n=3) | 214 (181–280, n=3) | Salsa |
| lossy-wifi | RDP | 55 (55–71, n=3) | 161 (161–243, n=3) | Salsa |
| mobile | VNC | 119 (103–119, n=3) | 526 (443–1342, n=3) | Salsa |
| mobile | RDP | 127 (127–128, n=3) | 784 (401–1051, n=3) | Salsa |
| constrained | VNC | 163 (163–179, n=3) | 1044 (1010–1877, n=3) | Salsa |
| constrained | RDP | 185 (169–185, n=3) | 5542 (3542–7559, n=3) | Salsa |

**Settled picture against the target's, PSNR** (dB), higher is better (`clarity.psnr_db`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 60.7 (60.7–60.7, n=3) | 26.9 (26.9–26.9, n=3) | Salsa |
| lan | RDP | 60.7 (60.7–60.7, n=3) | 26.8 (26.8–26.8, n=3) | Salsa |
| constrained | VNC | 60.7 (60.7–60.7, n=3) | 49 (31.3–56.8, n=3) | Salsa |
| constrained | RDP | 60.7 (60.7–60.7, n=3) | 52.7 (52.7–52.7, n=3) | Salsa |

**Settled picture against the target's, SSIM**, higher is better (`clarity.ssim`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| lan | RDP | 1 (1–1, n=3) | 0.976 (0.976–0.976, n=3) | Salsa |
| constrained | VNC | 1 (1–1, n=3) | 0.999 (0.983–1, n=3) | level |
| constrained | RDP | 1 (1–1, n=3) | 1 (1–1, n=3) | level |

**Settled picture: pixels exactly the target's** (%), higher is better (`clarity.exact_pct`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 100 (100–100, n=3) | 48.7 (48.5–48.8, n=3) | Salsa |
| lan | RDP | 100 (100–100, n=3) | 46.1 (46.1–46.1, n=3) | Salsa |
| constrained | VNC | 100 (100–100, n=3) | 99.8 (85.6–100, n=3) | Salsa |
| constrained | RDP | 100 (100–100, n=3) | 94.7 (94.7–94.7, n=3) | Salsa |

**Time to sharp (45 dB) after motion stops** (ms), lower is better (`clarity.sharp_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 336 (328–339, n=3) | – | – |
| lan | RDP | 327 (313–335, n=3) | – | – |
| constrained | VNC | 333 (325–338, n=3) | 7147 (328–13967, n=2) | Salsa |
| constrained | RDP | 1149 (732–2743, n=3) | 329 (324–6995, n=3) | Guacamole |

**Back after a 5 s outage** (ms), lower is better (`resilience.recover_5s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 779 (772–1838, n=3) | 3368 (3200–3814, n=3) | Salsa |

**Back after a 20 s outage** (ms), lower is better (`resilience.recover_20s`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| broadband | VNC | 12792 (12745–13210, n=3) | 17506 (17241–17683, n=3) | Salsa |
| broadband | SSH | 13607 | 18004 | Salsa |

**Server: start to first HTTPS 200** (ms), lower is better (`server.start_ms`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 34.9 (33.8–35.4, n=3) | 1185 (1177–1188, n=3) | Salsa |

**Server: installed size** (MB), lower is better (`server.install_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 228 | 1726 | Salsa |

**Server: memory, idle** (MB), lower is better (`server.mem_idle_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | – | 40.8 | 217 | Salsa |

**Server: memory, one session open** (MB), lower is better (`server.mem_session_mb`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 74.6 | 276 | Salsa |
| lan | VNC | 128 | 323 | Salsa |
| lan | RDP | 91.8 | 473 | Salsa |

**Server CPU, idle session** (% of a core), lower is better (`server.cpu.idle`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 0.423 (0.375–0.475, n=6) | 0.893 (0.701–0.975, n=6) | Salsa |
| lan | VNC | 0.49 (0.433–0.549, n=6) | 0.599 (0.442–0.703, n=6) | Salsa |
| lan | RDP | 0.497 (0.417–0.539, n=6) | 0.454 (0.441–0.465, n=6) | Guacamole |
| broadband | SSH | 0.482 (0.458–0.503, n=6) | 0.524 (0.282–0.537, n=6) | Salsa |
| broadband | VNC | 0.567 (0.507–0.654, n=6) | 0.428 (0.377–0.612, n=6) | Guacamole |
| broadband | RDP | 0.536 (0.475–0.551, n=6) | 0.422 (0.399–0.462, n=6) | Guacamole |

**Server CPU, typing** (% of a core), lower is better (`server.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.56 (1.56–1.57, n=3) | 3.61 (3.01–3.99, n=3) | Salsa |
| lan | VNC | 1.84 (1.79–1.92, n=3) | 2.95 (2.22–3.02, n=3) | Salsa |
| lan | RDP | 2.09 (2–2.1, n=3) | 2.5 (2.44–2.62, n=3) | Salsa |
| broadband | SSH | 1.62 (1.51–1.67, n=3) | 1.78 (1.49–1.79, n=3) | Salsa |
| broadband | VNC | 1.77 (1.73–1.85, n=3) | 1.95 (1.9–2, n=3) | Salsa |
| broadband | RDP | 1.74 (1.72–1.83, n=3) | 2.07 (2.04–2.11, n=3) | Salsa |

**Server CPU, scrolling text** (% of a core), lower is better (`server.cpu.scroll`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 1.43 (1.4–1.45, n=3) | 6.32 (6–7.25, n=3) | Salsa |
| lan | VNC | 9.82 (9.78–9.87, n=3) | 10 (9.85–10.6, n=3) | level |
| lan | RDP | 4.36 (4.35–4.73, n=3) | 6.8 (6.75–7.04, n=3) | Salsa |
| broadband | SSH | 1.44 (1.42–1.48, n=3) | 5.9 (5.69–6.27, n=3) | Salsa |
| broadband | VNC | 9.92 (9.54–10.3, n=3) | 9.85 (9.82–9.97, n=3) | level |
| broadband | RDP | 8.72 (8.7–8.77, n=3) | 6.99 (6.74–7.09, n=3) | Guacamole |

**Server CPU, a window dragged** (% of a core), lower is better (`server.cpu.drag`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 15.8 (15.4–16, n=3) | 13.8 (13.6–14.1, n=3) | Guacamole |
| lan | RDP | 24.8 (24.4–24.9, n=3) | 18.6 (18.6–19.6, n=3) | Guacamole |
| broadband | VNC | 15.6 (15.6–16, n=3) | 13.5 (13.4–13.9, n=3) | Guacamole |
| broadband | RDP | 28.5 (28.4–28.5, n=3) | 18.4 (18.4–18.7, n=3) | Guacamole |

**Server CPU, video in a window** (% of a core), lower is better (`server.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 24.6 (24.4–24.6, n=3) | 38 (37.7–39, n=3) | Salsa |
| lan | RDP | 18.3 (18.1–18.4, n=3) | 39.8 (38.9–39.8, n=3) | Salsa |
| broadband | VNC | 24 (23.6–24.2, n=3) | 37 (35.9–37.4, n=3) | Salsa |
| broadband | RDP | 29.8 (29.5–29.8, n=3) | 37.3 (37.2–37.4, n=3) | Salsa |

**Browser CPU, typing** (% of a core), lower is better (`browser.cpu.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 22.7 (22.4–23.2, n=3) | 21.8 (20.3–21.8, n=3) | Guacamole |
| lan | VNC | 21.2 (20.8–21.9, n=3) | 20.8 (20.5–22.8, n=3) | level |
| lan | RDP | 22.6 (21–23, n=3) | 21.1 (21.1–21.9, n=3) | Guacamole |
| broadband | SSH | 23.9 (23.6–24.6, n=3) | 21 (17.5–23.1, n=3) | Guacamole |
| broadband | VNC | 22.8 (21–23, n=3) | 22.3 (21.7–22.6, n=3) | level |
| broadband | RDP | 21.7 (21.7–22, n=3) | 21.5 (21.1–23, n=3) | level |

**Browser CPU, video in a window** (% of a core), lower is better (`browser.cpu.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 32.7 (32.1–32.9, n=3) | 39.6 (39.6–40, n=3) | Salsa |
| lan | RDP | 25 (24.8–25.1, n=3) | 35 (34.2–35, n=3) | Salsa |
| broadband | VNC | 32.3 (32–32.5, n=3) | 41.1 (40.8–41.4, n=3) | Salsa |
| broadband | RDP | 27.5 (27.4–27.6, n=3) | 35.5 (35.2–35.7, n=3) | Salsa |

**Page's JS heap, typing** (MB), lower is better (`browser.heap_mb.typing`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | SSH | 5.89 (5.65–6, n=3) | 8.55 (7.94–8.56, n=3) | Salsa |
| lan | VNC | 4.67 (4.65–4.7, n=3) | 8 (7.92–8.41, n=3) | Salsa |
| lan | RDP | 4.71 (4.71–4.79, n=3) | 8.16 (8.14–8.59, n=3) | Salsa |
| broadband | SSH | 6 (5.57–6.15, n=3) | 11.9 (7.94–11.9, n=3) | Salsa |
| broadband | VNC | 4.71 (4.67–4.75, n=3) | 8.17 (7.89–8.17, n=3) | Salsa |
| broadband | RDP | 4.71 (4.71–4.77, n=3) | 8.3 (7.98–8.51, n=3) | Salsa |

**Page's JS heap, video in a window** (MB), lower is better (`browser.heap_mb.video`).

| Profile | Protocol | Salsa | Guacamole | Leads |
|---|---|---|---|---|
| lan | VNC | 5.27 (5.24–5.29, n=3) | 8.34 (8.24–9.61, n=3) | Salsa |
| lan | RDP | 5.98 (5.56–5.98, n=3) | 10.3 (9.61–10.5, n=3) | Salsa |
| broadband | VNC | 5.37 (5.28–5.78, n=3) | 9.1 (8.12–9.13, n=3) | Salsa |
| broadband | RDP | 5.25 (5.24–5.31, n=3) | 10 (8.18–10.3, n=3) | Salsa |

## Time to sharp, try by try

Sharp is 45 dB PSNR or better against the target's own framebuffer, and staying so.

| Profile | Protocol | Product | Sharp within the wait | Each try |
|---|---|---|---|---|
| lan | VNC | Salsa | 3 of 3 | 328 ms, 339 ms, 336 ms |
| lan | VNC | Guacamole | 0 of 3 | never (26.9 dB after 6 s), never (26.9 dB after 6 s), never (26.9 dB after 6 s) |
| lan | RDP | Guacamole | 0 of 3 | never (26.8 dB after 6 s), never (26.8 dB after 6 s), never (26.8 dB after 6 s) |
| lan | RDP | Salsa | 3 of 3 | 327 ms, 335 ms, 313 ms |
| constrained | VNC | Salsa | 3 of 3 | 338 ms, 333 ms, 325 ms |
| constrained | VNC | Guacamole | 2 of 3 | never (31.3 dB after 15 s), 328 ms, 13967 ms |
| constrained | RDP | Guacamole | 3 of 3 | 324 ms, 6995 ms, 329 ms |
| constrained | RDP | Salsa | 3 of 3 | 2743 ms, 732 ms, 1149 ms |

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
| lossy-wifi | SSH | webtransport (won the race), –, – (5) |
| lossy-wifi | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| lossy-wifi | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |
| mobile | SSH | webtransport (won the race), –, – (4); wss (the app remembered a lost race: WSS alone), –, – (1) |
| mobile | VNC | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| mobile | RDP | webtransport (won the race), v, av01.0.05M.08 (4); wss (the app remembered a lost race: WSS alone), v, av01.0.05M.08 (1) |
| constrained | SSH | webtransport (won the race), –, – (5) |
| constrained | VNC | webtransport (won the race), v, av01.0.05M.08 (5) |
| constrained | RDP | webtransport (won the race), v, av01.0.05M.08 (5) |

## Outages

| Protocol | Outage | Product | Back after | Same session | Person had to act |
|---|---|---|---|---|---|
| VNC | 5 s | Salsa | 1838 ms | yes | no |
| VNC | 5 s | Salsa | 772 ms | yes | no |
| VNC | 5 s | Salsa | 779 ms | yes | no |
| VNC | 20 s | Salsa | 13210 ms | yes | no |
| VNC | 20 s | Salsa | 12792 ms | yes | no |
| VNC | 20 s | Salsa | 12745 ms | yes | no |
| VNC | 5 s | Guacamole | 3200 ms | yes | no |
| VNC | 5 s | Guacamole | 3368 ms | yes | no |
| VNC | 5 s | Guacamole | 3814 ms | yes | no |
| VNC | 20 s | Guacamole | 17241 ms | no | no |
| VNC | 20 s | Guacamole | 17506 ms | no | no |
| VNC | 20 s | Guacamole | 17683 ms | no | no |
| SSH | 20 s | Guacamole | 18004 ms | no | no |
| SSH | 20 s | Salsa | 13607 ms | yes | no |

## The link, as measured

| Profile | Round trip | Down | Up | Echoes lost | Held |
|---|---|---|---|---|---|
| `lan` | 0.27 ms | – | – | 0 % | yes |
| `broadband` | 20.5 ms | 50002 kbit/s | 20002 kbit/s | 0 % | yes |
| `transcontinental` | 121 ms | 20002 kbit/s | 10004 kbit/s | 0 % | yes |
| `lossy-wifi` | 40.9 ms | 20002 kbit/s | 9998 kbit/s | 2.83 % | yes |
| `mobile` | 164 ms | 4999 kbit/s | 1000 kbit/s | 1.33 % | yes |
| `constrained` | 251 ms | 1000 kbit/s | 513 kbit/s | 0 % | yes |

The motion scene's own display delay, measured before each watch and taken off the frames' age: 42 ms at the median (26–62, n=40).

## The machine while it ran

6.5 % of its CPU busy on average (12.2 % at p90, the run's own browser and both products included); the 1-minute load 0.48 on average, 1.31 at most, sampled every 5 s (n=984). The run took 82.2 min.
<!-- bench:end -->
