# Salsa beside Apache Guacamole: the benchmark

`bench/` puts Salsa and [Apache Guacamole](https://guacamole.apache.org/) 1.6.0 side by side on
one machine: the same three targets (an SSH shell, a VNC desktop, an RDP desktop), the same
browser, and between the browser and the two products a network link that is shaped with real
packets. It is made so that anyone can run it again and get the numbers for themselves.

The published numbers ([docs/reports/bench.md](../docs/reports/bench.md), and the summary in
the [README](../README.md#salsa-and-guacamole-measured)) are one run of this tool on a GitHub
runner, with every sample in [`results/latest.json`](results/latest.json). If you doubt them, run
it again: this page is how.

## Run it yourself

**What you need.** A Linux machine (x86_64 or aarch64) with [Nix](https://nixos.org/download/)
and flakes turned on, unprivileged user namespaces, about four cores, and no root. Nothing else:
the bench dev shell (`nix develop .#bench`) is the default dev shell and the programs only the
benchmark runs (Guacamole, the RDP stand-in, the desktops; "The programs and their licences",
below). Ubuntu 23.10 and later restrict unprivileged user namespaces with AppArmor:
`sysctl kernel.apparmor_restrict_unprivileged_userns` says 1 where they do, and the link's
namespaces can't be made there until it is 0, or with the sudo mode below.

```sh
git clone https://github.com/merameclabs/salsa && cd salsa
nix develop -c just release                        # Salsa's release binary, from this checkout
nix develop .#bench -c bench/run up                # both products, the targets, the link: about 5 s
nix develop .#bench -c bench/run smoke --profile lan      # all six sessions reach a real picture
nix develop .#bench -c bench/run link --verify     # what each profile of the link really delivers
nix develop .#bench -c bench/run measure --quick --out my-quick.json   # two profiles: about 10 min
nix develop .#bench -c bench/run measure --out my-results.json         # the whole matrix: 1 to 1.5 h
nix develop .#bench -c bench/run report my-results.json   # your run, as the published page's tables
nix develop .#bench -c bench/run video --out DIR   # the side-by-side clips: motion, typing, opening
nix develop .#bench -c bench/run down              # stops all of it
```

- **Start with `smoke`.** It opens SSH, VNC and RDP in each product behind the link and exits 1
  unless all six come to a real picture. If it fails, nothing after it means anything.
- **`measure` writes one results file,** with every sample, both products' versions, the browser,
  the machine, and how busy the machine was. `report FILE` prints it as the tables of
  [docs/reports/bench.md](../docs/reports/bench.md), which says what each indicator is, so your
  page and the published one read alike.
- **To run what was published,** use Apache's own Docker images and Google Chrome, as the
  workflow does (`.github/workflows/bench.yml`). That needs Docker and sudo:
  `bench/run up --guacamole docker`, then `--browser-channel chrome` on `smoke`, `measure` and
  `video`. Without Docker, `up` runs nixpkgs' build of Guacamole, which differs a little
  ("Guacamole", below).
- **Expect your numbers to differ in size.** The published run's machine was a 4-core x86_64
  runner; times and CPU shares move with the machine, and each results file names its own. A run
  whose machine was the limit says so ("A run whose machine was its limit", below).
- **One command for one number.**
  `bench/run measure --quick --indicators first --protocols rdp --profiles mobile` is one
  indicator on one protocol and one profile, in a minute or two.

The published page is written by the same tool: `bench/run report --readme` puts
`bench/results/latest.json` between the `<!-- bench:begin -->` and `<!-- bench:end -->` marks of
`docs/reports/bench.md` and `README.md`, and the check `bench.report` fails when either differs
from that file. The workflow runs when Salsa's code changes on `main`, weekly, and on request,
and publishes the results file and the two pages together.

## The commands

| Command | What it does |
|---|---|
| `up [--guacamole nix\|docker] [--netns unshare\|sudo] [--state DIR] [--salsa BIN]` | Starts the link's namespaces, the targets, Salsa with its identity provider, and Guacamole; writes `DIR/state.json` (mode 0600: it holds the bench's passwords) and prints it without them |
| `status` | The state, and whether each thing it started still runs (exit 1 when one doesn't) |
| `down` | Stops everything `up` started: each service's process group, then any process that still carries the bench's mark in its environment. Says `NOT ALL DOWN` and exits 1 if anything is left. Logs and recordings stay in the state directory |
| `link PROFILE` | Puts a profile of `profiles.toml` on the link, live: open sessions stay open |
| `link --verify [PROFILE…]` | Measures what each profile delivers (every profile by default) and holds it to the profile; exit 1 when one is outside |
| `bytes` | The link's byte and packet counters now, each way |
| `smoke [--profile NAME] [--only PRODUCT:PROTOCOL] [--browser-channel NAME \| --browser-executable PATH]` | Opens SSH, VNC and RDP in each product in a headless browser behind the link, and prints a JSON summary; exit 1 unless every session passed |
| `measure [--quick] [--profiles a,b] [--protocols ssh,vnc,rdp] [--indicators PARTS] [--products salsa] [--out FILE]` | Takes the measures (below) and writes one results file: `STATE/measure/TIME/results.json` unless `--out` names it. Prints each part's time as it goes. `--indicators` keeps only the named parts of the run (`servers`, `link`, `first`, `cold`, `input`, `workloads`, `motion`, `clarity`, `outages`): `measure --quick --indicators first --protocols rdp --profiles mobile` is one indicator on one protocol and profile, in a minute or two |
| `video [--profiles a,b] [--protocols vnc] [--clips motion,typing,open] [--more] [--out DIR]` | Records short clips of the same thing in each product and makes each pair one side-by-side video (below) |
| `report [RESULTS] [--readme]` | Prints a results file as the docs page's tables. `--readme` rewrites the block between `<!-- bench:begin -->` and `<!-- bench:end -->` in `docs/reports/bench.md` and in `README.md`, from `bench/results/latest.json` (or the file named) |
| `scene vnc\|rdp type\|scroll\|text\|video\|video-over\|video-stop` | Puts a scene on a desktop: a terminal with a shell, with text scrolling at a line every 20 ms, or with a screen of small type; or the motion scene, a 480 × 360 video whose frames carry their time, for a program and for a person (`motion.py`), in the terminal's place, over what is there (`video-over`: the terminal stays the active window under it), or gone again (`video-stop`) |
| `exec [--browser] [--root] -- CMD…` | Runs a command in the products' namespace, or the browser's: `bench/run exec -- curl -k https://10.77.0.1:18443/healthz` |

The state directory is `.bench/state` at the repository's top unless `--state` names another.
`SALSA_SLOT=N` moves every port 100 × N up and the state to `.bench/state-slotN`, as it does for
the repository's other tools.

## What runs where

```
 the products' namespace                                 the browser's namespace
┌───────────────────────────────────────────────┐       ┌───────────────────────────┐
│ sshd            127.0.0.1:18401               │       │                           │
│ Xvnc + Xfce     127.0.0.1:18402  (VNC)        │       │  headless Chromium        │
│ xrdp            127.0.0.1:18403  (RDP)        │       │  (bench/rig.mjs)          │
│  └ Xvnc + Xfce  127.0.0.1:18404               │       │                           │
│                                               │       │  localhost = 10.77.0.1    │
│ Salsa           10.77.0.1:18443  TCP and UDP ─┼─veth──┼─                          │
│  └ Dex (OIDC)   10.77.0.1:18445               │ pair  │                           │
│ nginx (TLS, h2) 10.77.0.1:18444 ──────────────┼─      │                           │
│  └ Tomcat 9     127.0.0.1:18480  Guacamole    │       │                           │
│     └ guacd     127.0.0.1:18422               │       │                           │
│                              salsab0 10.77.0.1│       │10.77.0.2 salsab1          │
└───────────────────────────────────────────────┘       └───────────────────────────┘
        down: netem + tbf on salsab0's egress     up: netem + tbf on salsab1's egress
```

Both products are on one side of the link and reach the targets on loopback, so nothing between
a product and a target is shaped. The browser is on the other side and reaches both products
over the same pair of devices. Salsa is `https://localhost:18443` and Guacamole
`https://localhost:18444/guacamole/` to the browser, which resolves `localhost` to the link's
far end (Chromium's `--host-resolver-rules`).

## The shaped link

**Real packets, end to end.** The link is a veth pair between two network namespaces. The
browser's TCP connections and Salsa's QUIC (WebTransport) end in the products' own sockets:
nothing relays them, so a lost packet is recovered by the two ends' own TCP or QUIC, and a full
buffer is felt by the product's own congestion control. (A user-space forwarder such as `pasta`
or `slirp4netns` would end each TCP connection itself and open another to the product, and what
was measured across the link would then be the forwarder's TCP, not the product's. That is why
the products are in a namespace too, rather than on the host with only the browser inside one.)

**Shaping.** A qdisc shapes a device's egress only, so each direction has its own, on its own end
of the pair. A shaped direction is

```
tc qdisc replace dev DEV root handle 1: netem delay 75ms 20ms loss random 1% rate 10gbit limit 100000
tc qdisc replace dev DEV parent 1:1 handle 10: tbf rate 5000kbit burst 3028 limit 62500
```

- **netem** has the delay (half the profile's round trip each way), the jitter and the loss.
  Each direction drops its own packets at random, so a round trip loses about twice the
  profile's share. With jitter netem is also given a rate that no packet ever waits for
  (10 Gbit/s): it then never sends a packet before the one ahead of it, where on its own it would
  reorder them. So jitter here delays packets and never reorders them, and it raises the median
  round trip a little (mobile's 150 ms measures about 165).
- **tbf**, under it, is the bottleneck: a token bucket at the profile's rate, whose buffer is
  counted in bytes, as a real link's is. It holds `queue_ms` of the rate (100 ms by default) and
  at least eight full frames; the bucket itself is 4 ms of the rate and at least two frames. A
  packet that finds the buffer full is dropped. (netem's own `rate` counts its queue in packets,
  which drops a burst of small packets, keystrokes and acknowledgements, long before the same
  bytes in large ones.)
- **Segmentation offload is off** on both ends of the pair (`ethtool -K … tso off gso off gro
  off`), so what is delayed, dropped and paced is a packet of the link's 1500-byte MTU, not a
  64 kB bundle.
- `replace` changes a live qdisc in place: `bench/run link PROFILE` during a session changes its
  link under it. The `lan` profile removes both qdiscs.

**The profiles** are `profiles.toml`, which says what each key means:

| Profile | Round trip | Jitter | Loss, each way | Down | Up |
|---|---|---|---|---|---|
| `lan` | – | – | – | – | – |
| `broadband` | 20 ms | – | – | 50 Mbit/s | 20 Mbit/s |
| `transcontinental` | 120 ms | – | – | 20 Mbit/s | 10 Mbit/s |
| `lossy-wifi` | 40 ms | 4 ms | 2 % | 20 Mbit/s | 10 Mbit/s |
| `mobile` | 150 ms | 20 ms | 1 % | 5 Mbit/s | 1 Mbit/s |
| `constrained` | 250 ms | – | – | 1 Mbit/s | 512 kbit/s |

**Verified, not assumed.** `bench/run link --verify` puts each profile on the link and measures
it with UDP datagrams across it (`linkprobe.py`), so that no transport's own recovery hides the
link: 600 echoes for the round trip (their median) and the loss, then a 3 s flood each way at
1.5 times the profile's rate, the far end counting what arrives. A profile passes when the round
trip is within 15 % + 3 ms over its own, each rate within 8 % (less the loss), and the loss
within four standard errors of the expected share (`link.py`, `verdict`). It prints every
measurement as JSON. On the machine this was built on, all six pass:

| Profile | Round trip | Down | Up | Echoes lost |
|---|---|---|---|---|
| `lan` | 0.08 ms | – | – | 0 % |
| `broadband` | 20.2 ms | 50 002 kbit/s | 19 994 kbit/s | 0 % |
| `transcontinental` | 120.3 ms | 19 999 kbit/s | 9 999 kbit/s | 0 % |
| `lossy-wifi` | 40.9 ms | 19 999 kbit/s | 9 981 kbit/s | 3.6 % (3.96 expected) |
| `mobile` | 164.8 ms | 4 997 kbit/s | 997 kbit/s | 2.7 % (1.99 expected) |
| `constrained` | 250.2 ms | 1 001 kbit/s | 512 kbit/s | 0 % |

**Counting bytes.** The browser's end of the pair counts every byte the browser received and
sent, on the browser's side of the shaping: a packet the link dropped is in neither. `bench/run
bytes` prints the counters (`down_bytes`, `up_bytes`, and packets), and the rig reads them itself
around a piece of work (`rig.mjs`, `linkCounters`). They are Ethernet frames: each packet's IP
bytes and 14 of header. They count the whole browser, so one product is measured at a time.

**Two ways to make the namespaces,** one topology:

- `--netns unshare` (the default): no root. `unshare --user --map-root-user --net` makes the
  products' namespace, and a second one inside it for the browser. Each namespace has a holder
  process as its root (for `tc`) and one as this user (for everything else); `bench/run` enters
  them with `nsenter`. Everything the bench starts is inside, and nothing listens on the host.
- `--netns sudo` (the default with `--guacamole docker`): the same pair, made with `sudo ip`:
  its products' end in the host's namespace, the browser's in a named namespace `salsa-bench`.
  For a CI runner, where Docker's containers are on the host's network. The addresses, the
  devices and the shaping are the same. The published run uses it.

## The targets

Both products open the same three, on loopback.

- **SSH:** an unprivileged OpenSSH `sshd` (`ssh/sshd_config`) that logs in as the user who runs
  the bench. Every session is `ssh/session.sh`: bash with no profile, the prompt `bench$`, and a
  home of its own, so both products draw the same terminal on any machine.
- **VNC:** TigerVNC's `Xvnc` at 1280 × 800, 24 bits, with Xfce on it: its window manager
  (compositing off), desktop and panel, and an `xfce4-terminal` window in the middle. Its size is
  fixed (`-AcceptSetDesktopSize=0`).
- **RDP:** [xrdp](https://www.xrdp.org/) 0.10 in front of a second, identical Xvnc desktop
  (xrdp's `libvnc` backend), with no session manager: every connection goes straight to that one
  desktop. **It is a Linux stand-in, not Windows.** What that means for the numbers:
  - xrdp has TLS and no NLA, so neither product does a CredSSP handshake, and no Windows logon
    runs: an open here is quicker than against Windows, for both.
  - Both products negotiate the graphics pipeline with it (RDPEGFX 10.7 with Salsa, as xrdp's
    log says for each connection). nixpkgs builds xrdp with no H.264 encoder, so it never sends
    AVC; a Windows host sends none either unless it is set up to.
  - xrdp checks no account without its session manager. It listens on loopback, inside the
    bench's namespace.
  - **A session's size follows its page.** Salsa asks an RDP host for the size its session is
    shown at, and again when that changes. xrdp answers a change by reactivating the session
    and closing and reopening the graphics channel, which Salsa follows (a resize takes about
    300 ms, 250 of them the page's own wait for the resize to end). Where the desktop behind
    xrdp refuses a size, xrdp sets the session to the desktop's own, and Salsa takes it. The
    rig still opens every session at the size it is measured at, so that no measure has a
    resize in it ("The browser rig", below).
  - FreeRDP's shadow server, which Salsa's own tests use, was tried and left: on an idle desktop
    it sent a full frame 30 times a second (9.8 MB in 4 s, by `salsa rdp probe`), which would
    have been most of every byte count.

One resolution for everything: the desktops, Guacamole's RDP connection and the browser's
viewport are all 1280 × 800 (`settings.toml`, `[screen]`).

## Salsa

The release build of this checkout (`just release`; `--salsa` names another binary), run as an
operator runs it:

```
salsa serve --listen 10.77.0.1:18443 --public-url https://localhost:18443 --state-dir … --config salsa.toml
```

- `salsa.toml` names the identity provider (`[oidc]`) and allows targets on loopback (`[dialer]
  allow_loopback`), and nothing else. So everything else is Salsa's default: TLS with the
  certificate it makes for itself, WebTransport (HTTP/3 over QUIC) on the same port's UDP, its
  own choice of transport, codec and egress for each session, and every session recorded.
- The identity provider is [Dex](https://dexidp.io/) with one person, `alice@example.test`
  (password `password`), who has the role `bench`. The browser signs in through it as a person
  does.
- The targets are added with Salsa's CLI, as the operator's guide has it: `bench-ssh` (the host
  key pinned; Salsa logs in with a certificate from its own CA, which the sshd trusts),
  `bench-vnc` (the password in Salsa's vault) and `bench-rdp` (`--auth tls`, the certificate
  pinned).

`bench/run smoke` records which transport each of Salsa's sessions took (`webtransport` or
`wss`), the egress its desktop came by (`v`, `rects`, `passthrough`, `stills`: the element's own
`details`), and the codec of any video stream Salsa encoded for it, read from Salsa's own log
(`video_streams`). Nothing in the rig names a codec.

## Guacamole

Guacamole 1.6.0, deployed as its manual says: `guacd`, the web application on Tomcat 9, and nginx
in front, terminating TLS with HTTP/2 and proxying as the manual's "Proxying Guacamole" does
(buffering off, the WebSocket upgrade passed on). Its sign-in is the manual's file
authentication: `user-mapping.xml`, one user (`bench`, a random password), the three connections.
No database and no extension.

Two modes, which get the same generated files (`configs.py`; `test_configs.py` holds them to
it):

| | `--guacamole nix` | `--guacamole docker` |
|---|---|---|
| For | A machine without Docker | A CI runner; the published numbers |
| guacd | nixpkgs' `guacamole-server` `1.6.0-unstable-2026-08-16`, a commit of Apache's repository after 1.6.0 that calls itself 1.6.1, built with FreeRDP 3.30.0 | Apache's `guacamole/guacd:1.6.0` (FreeRDP 2) |
| Web application | Apache's `guacamole-1.6.0.war` on nixpkgs' Tomcat 9 and OpenJDK 21 | Apache's `guacamole/guacamole:1.6.0` |
| nginx | nixpkgs' 1.30 | the same |
| Network | In the bench's namespace | The host's (`--network host`), so guacd reaches the targets on loopback and every address in the files is the same |
| Link | `--netns unshare` or `sudo` | `--netns sudo` |

`up` records the versions it ran in the state (`guacamole.versions`: the packages' in nix mode,
the images' digests in docker mode).

- **nix mode's guacd isn't 1.6.0 exactly.** nixpkgs packages a later commit, and lists it for
  x86 only; the bench shell builds it on aarch64 too, unchanged. With nixpkgs' current FreeRDP
  (3.32) it ends every RDP connection at an assertion: guacd sets up FreeRDP's GDI before it
  connects, which FreeRDP stopped allowing in 3.31. So the bench shell builds it with FreeRDP
  3.30.0 (`flake.nix`). Docker mode is Apache's own build, and the one the published numbers
  come from.
- **Docker mode is kept thin:** two `docker run` lines (`configs.py`, `docker_runs`), Apache's
  images each by its digest, around the files nix mode runs on.

## What is made the same, and what isn't

Every choice made for a like-for-like picture is in `settings.toml`, and nowhere else:

- **One screen size:** 1280 × 800 for the desktops, Guacamole's RDP connection (`width`,
  `height`, `dpi` 96) and the browser's viewport.
- **RDP wallpaper and themes:** Salsa asks an RDP host for both; Guacamole's defaults turn both
  off. Guacamole's connection asks for them (`enable-wallpaper`, `enable-theming`). The stand-in
  draws the same desktop either way; a Windows host would not.
- **Recording:** Salsa records every session. Each of Guacamole's connections names a
  `recording-path`, so it records every session too.

Everything else is each product's default. What stays different, because it is each product's
way:

- **The SSH login:** Salsa logs in with a certificate from its CA, Guacamole with a private key
  of its own (an unprivileged sshd can't check a password). Both pin the host's key (Guacamole's
  `host-key`).
- **The RDP certificate:** Salsa pins it. Guacamole checks a certificate against the machine's
  authorities or not at all, so its connection has `ignore-cert`.
- **Where the session is drawn:** Guacamole's session is its whole page. Salsa's is inside its
  app, which has a sidebar and a title bar around it. The rig makes Salsa's page larger by
  exactly that much, so that both sessions are 1280 × 800 page pixels (below).
- **The certificates of the products themselves:** both are of their own making (Salsa's own,
  and a self-signed one for nginx). The browser is told to trust each by its public key
  (Chromium's `--ignore-certificate-errors-spki-list`), both alike; Salsa's WebTransport is
  trusted by the certificate's hash besides, which Salsa's app does by itself for a certificate
  of its own.

## The browser rig

`rig.mjs` is the browser's side, for `smoke.mjs`, `measure.mjs` and `video.mjs`: Playwright's
Chromium from `web/node_modules`, headless, in the browser's namespace.

- **Signed in to both** (`signIn`): Salsa through Dex's form, Guacamole through its own.
- **The certificates are trusted, not waved through** (`launchArgs`). A browser told to ignore a
  certificate's errors (Playwright's `ignoreHTTPSErrors`) keeps nothing of that site in its HTTP
  cache, so every open downloads the product's web client again: on the `mobile` profile that
  made an open about 1 MB and 5 to 16 s in both products, against tens of kB and 1 to 3 s with
  the cache a person's browser has.
- **`open(context, cfg, product, protocol)`** opens a connection as a person does: the product's
  home page in a page of its own, then a click on the connection. It returns the page, its
  screencast, the session's region in the page, the time from the click to the first picture
  (`frames.mjs`, `firstPicture`), and the link's bytes over the open.
- **One remote pixel is one page pixel, in both** (`pageSizes`, `oneToOne`). Guacamole's pages
  are 1280 × 800. Salsa's are larger by what its app puts around a session (measured at sign-in:
  1368 × 888 with this build), so that its session's box is 1280 × 800 as it opens, and its RDP
  desktop asks the host for the same 1280 × 800 that Guacamole's does, from its first connection.
  No full screen is used: it would put a resize of the session into what is measured.
  So Salsa's pictures have its app around the session and Guacamole's don't; times and changes
  are read in the session's region alone.
- **Pictures** are DevTools' screencast of the page (`Screencast`: JPEG, every frame, each with
  its time), read by `frames.mjs`, which knows nothing of either product: how much of a region
  changed, when a first picture or a key's picture arrived, and whether a region shows a real
  picture. The screencast costs the browser CPU, and more for the larger page, so it is stopped
  for the one piece of work whose browser CPU is recorded and whose pictures nothing reads: the
  typing.
- **A real picture, not "connected"** (`frames.mjs`, `realPicture`): a terminal must show its
  prompt's glyphs on its background; a desktop must have at least 5 % of its region off its
  commonest colour and at least 12 colours, which a black or one-colour screen has not.
- **The clipboard is granted** (`newContext`: `clipboard-read` and `clipboard-write`), to
  both products' pages, as a person who uses the clipboard grants it once. A headless browser
  refuses it otherwise, and a product that then says so draws its notice over the picture the
  clarity measures compare.
- **A drag is one press, and the window must move** (`measure.mjs`, `dragging` and
  `dragged`). The terminal's title bar is pressed once, dragged 120 px right and 60 down and
  back, over and over, and let go at the end. The pointer moves every 33 ms by the clock, not
  33 ms after the page took the last move, so a page that takes a pointer event more slowly isn't
  moved fewer times. How many pictures of the moving window the page showed a second is kept
  beside the rows (`outcomes.drags`), so that a drag's CPU and bytes can be read per picture. The
  bench asks the target's own screen where the window is (`xdotool`) before the first stroke and
  as each ends: a stroke that didn't take the window at least half its way fails the try, for
  either product, and its rows are struck.
- **What the browser can do** (`capabilities`) is recorded with every run: WebTransport, and for
  H.264, VP8, VP9, AV1 and H.265 whether WebCodecs says it decodes them, with a hardware decoder
  or not, and whether one picture encoded by the browser's own encoder really decodes.
- **Another browser:** `--browser-channel chrome` (a Playwright channel: Google Chrome, where it
  is installed) or `--browser-executable PATH`. Playwright's Chromium is the default.

## The measures

`bench/run measure` does the same work in each product, one product at a time, the two taking
turns at going first. [docs/reports/bench.md](../docs/reports/bench.md) says what each indicator
is and how it is read; this is how much of each a run takes (`configs.py`, `measure_plan`):

| | The whole matrix | `--quick` |
|---|---|---|
| Profiles | all six | `lan`, `mobile` |
| First picture, cached | 5 opens, every profile, after one uncounted on the first | 2 |
| First picture, empty cache | 3 on `lan`, 2 on `mobile` | 1, on `lan` |
| Key to picture | 20 keys; 10 on a desktop where the link is slower than `broadband` | 5 |
| Bandwidth, the servers' CPU, the browser's | three sessions each, on `lan` and `broadband`: in each, idle 10 s twice and the others 5 s (video 6 s) once | idle, typing and video alone, 4 s and 3 s, once, on `lan` |
| Motion | 6 s, every profile, read two seconds at a time | 4 s |
| Settled picture, time to sharp | three times, on `lan` and `constrained` | once, on `lan` |
| Outages | a desktop's: 5 s and 20 s, three times each; an SSH shell's 20 s once; on `broadband` | a desktop's 5 s, once, on `lan` |
| The servers' start | 3 | 1 |

The published run of the whole matrix took 84 minutes on a 4-core GitHub runner; `--quick`
takes about 10. Every workload row (bandwidth, the servers' CPU, the browser's) has three
samples or more, from three sessions, so the rule that decides every other row decides it too
("Who leads a row", below). Where the matrix trims, it trims what says least: a desktop's key on
a slow link is the link's round trip in both products, and an SSH session's outage is its
desktop's (the same transport), so it is run once, for whether the same shell is there
afterwards.

- **Time to sharp is counted from the motion's real end, against the target's screen at each
  moment** (`measure.mjs`, `sharpness`; `run`, `stop_group` and `terminal_active`). The video
  must have shown in the page (a frame of it made after the scene began) before its 3 s are
  counted; a try where it never does has no time, and a note. The stamp is when the video's
  window was told to go. From then the page is watched to the end of the wait, every 40 ms until
  it has been sharp three times running and every second after that, and each of the page's
  pictures is compared with the target's own framebuffer taken with it, not with one reference:
  sharp is 45 dB or more. The time is that of the first picture from which every later one is
  sharp (`frames.mjs`, `sharpFrom`), and the settled picture is the one at the end of the wait.
  The terminal is kept the active window under the video, so that the desktop's dock doesn't
  slide in and out as the video goes and change the target's screen under the measure.
- **CPU is each thread's run time,** not `/proc/PID/stat`'s ticks: `bench/run`'s `snapshot`
  reads `/proc/PID/task/TID/schedstat` (nanoseconds the scheduler gave the thread) for every
  thread of a tree, and `configs.cpu_between` sums what each grew by between two snapshots. A
  thread that started in between counts whole; threads that ended in between took their run
  time with them, so theirs is what the tree's ticks grew by beyond the ticks of the threads
  still there. The same code reads Salsa's tree, Guacamole's three (in docker mode the
  containers' first processes and what is under them, as the host sees them) and the browser's,
  over the same window. Where a thread's `schedstat` can't be read, the tree's ticks (a
  hundredth of a second each) are used, and the results' notes say which tree's.
- **What only the bench's side can do** (put a profile on the link, start a scene, read the
  servers' CPU and memory from `/proc`, dump a desktop's framebuffer with `xwd`) the browser's
  side asks `bench/run` for, over its stdout and stdin (`measure.mjs`, `control`).
- **The link is put on again before each product's turn,** and netem's loss and jitter are
  seeded by the turn (`link.py`, `SEEDS`): both products' third open meets the same losses in
  the same order, and the fourth meets others. (One seed for every turn would lose the same
  packet of every open.)
- **Salsa's memory of WebTransport is cleared when the profile changes,** and after the
  outages. Its app remembers for an hour a network where WebTransport lost the race to WSS, and
  offers WSS alone meanwhile; a profile is another network, on which a person's browser would
  have learned nothing yet. Within a profile the memory is the product's own. Each session's
  transport is recorded with why it was that one.
- **A session that ends under its work** is listed in the results (`outcomes.failures`) with
  the product's own reason, that step has no number, and the next step gets a new session.
- **The servers' numbers** are each product's whole process tree: Salsa's (not its identity
  provider), and guacd, Tomcat and nginx together. In docker mode they are read from the
  containers' processes as the host sees them, and the sizes from the images.
- **The results file** (`schema` 1) names Salsa's commit and version, Guacamole's versions (the
  images' digests in docker mode), the browser, the machine, each profile as `link --verify`
  measured it, each session's transport, egress and video codec, every sample (`samples`), and a
  row for each indicator, protocol and profile (`rows`: `{id, protocol, profile, unit, better,
  salsa: {median, p10, p90, n}, guacamole: {…}}`). `report.py` refuses a file whose rows aren't
  those of its samples.

**Who leads a row** is one rule (`report.py`, `lead`): a lead counts when the medians differ by
more than 5 % of the larger, or when both have at least three samples and their p10 to p90
spreads don't overlap. Otherwise the row is level. The check `bench.report` fails when the
block in `docs/reports/bench.md` or in `README.md` isn't what `bench/results/latest.json`
renders.

**A run whose machine was its limit** is one rule too (`report.py`, `saturated`): 90 % or more of
the CPU busy at the 90th percentile of the samples taken every 5 s. `report.py machine FILE` says
which it was (exit 3 when it was the limit), the page of such a run says so, and the workflow
keeps its results as artifacts and publishes none of them.

## The videos

`bench/run video` records short clips of both products doing the same thing, one after the other
on the same link (put on afresh for each, with the same seed), and `compose.py` makes each pair
one video with ffmpeg: Salsa on the left, Guacamole on the right, each cut to the same part of
its session's box, a header with both products' versions and the link, and under each product a
line that is read from that product's own pictures in that clip.

Each clip shows one thing, so that what differs is what the eye is on:

| Clip | What it shows | The line under each product |
|---|---|---|
| `motion` | A desktop with the motion scene in a window: `motion.py`'s moving bands, a stopwatch in big digits that counts from the scene's start, and a block that crosses the window every second and a half. Shown at one remote pixel to a video pixel, 12 s | The scene's frames the page showed in the last second, and how old the frame on the page is: each frame's time code (`frames.mjs`, `readCode`) against the picture's time. The header has the stopwatch as it stands on the desktop itself |
| `typing` | An SSH terminal's first rows, with a line typed at a key every 110 ms | The median time from a key to the picture that shows it, so far (`frames.mjs`, `typedLatencies`) |
| `open` | The connection clicked in the product's home page, the whole session box, 5 s | A stopwatch from the click, which stops at the first picture (`frames.mjs`, `firstPicture`) |

- **The clips say their own numbers, not the tables'.** A line under a product is that one
  recording's reading, taken as the measures take theirs; the tables' numbers are medians of
  many. The age of a motion frame here has the target's own display delay in it (the measures
  take it off), the same for both products.
- **The motion scene is the measures' own**: the same window, the same bands, 30 frames a second.
  Two halves that show different stopwatches show two products that are differently far behind,
  and the one that is behind is the one whose stopwatch is behind the header's.
- **A clip is a clock, not a script that waits** (`video.mjs`, `CLIPS`): each key and each scene
  comes at its time whether or not the product has caught up. The two recordings are aligned at
  the clip's zero: the click, the first key, or the stopwatch's start.
- **The timing is the page's own.** Every picture DevTools' screencast gave is kept with its
  time and shown until the next one: a stall is as long in the video as it was in the page.
  Nothing is sped up and nothing is dropped.
- **Three files a clip:** `CLIP-PROTOCOL-PROFILE.webm` (VP9, 1280 wide, 30 frames a second),
  `….webp` (an animation 900 pixels wide and under 4 MB, for a page to show inline: 20 frames a
  second where that fits, so that a smooth picture and a halting one are told apart) and
  `…-sheet.png` (both products at the same few instants). No H.264 anywhere. `media.json` lists
  them, with what each clip's lines came to (`said`) and what carried Salsa's session.
- **Which** (`compose.py`, `PLAN` and `MORE`): the motion clip on a VNC desktop on every profile,
  the typing clip on the three profiles with a long round trip, and an RDP desktop opened on
  `broadband` and `mobile`; with `--more`, the motion clip on an RDP desktop on the three slowest
  links, typing on `lan`, and VNC and SSH opened too. `--profiles`, `--protocols` and `--clips`
  keep only the clips named.

The docs show them from the branch `bench-media`, which the workflow
(`.github/workflows/bench.yml`) writes: `report.py`'s `MEDIA`.

## What `smoke` prints

One JSON object: the browser and its capabilities, each product's page size, the link's profile
and bytes, and `sessions`, six of them:

```json
{"product": "salsa", "protocol": "vnc", "target": "bench-vnc", "ok": true,
 "connected": true, "settled": true, "first_picture_ms": 1769,
 "transport": "webtransport", "egress": "v",
 "video_streams": [{"rung": "native", "width": 1280, "height": 800, "codec": "av01.0.05M.08", "bitrate": 3950617}],
 "display": {"width": 1280, "height": 800, "scale": 100},
 "region": {"x": 72, "y": 72, "width": 1280, "height": 800}, "frame": {"width": 1368, "height": 888},
 "picture": {"points": 256000, "content": 0.447, "colours": 111}, "real_picture": true, "one_to_one": true,
 "open_bytes": {"down": 61551, "up": 11498, "seconds": 4.3},
 "screenshot": "…/shots/TIME-mobile/salsa-vnc.png", "seconds": 7.9}
```

`ok` is `connected` (the product said so), `settled` (the picture stopped changing),
`real_picture` and `one_to_one`. A screenshot of each page, the run's config and the summary are
kept in the state directory's `shots/TIME-PROFILE/`. `first_picture_ms` here is one open with no
warm-up: a sign that the rig works, not a measure.

## The files

- `run`: the tool. `configs.py`: every port, path, configuration file and script, as text.
  `settings.toml`: the like-for-like choices. `link.py`, `profiles.toml`: the profiles and their
  tc commands. `linkprobe.py`: the link's self-test.
- `rig.mjs`, `frames.mjs`, `smoke.mjs`, `measure.mjs`, `video.mjs`, `control.mjs`: the browser's
  side. `motion.py`: the motion scene's frames. `compose.py`: the videos' plan, their timing, what each
  clip's pictures say, and ffmpeg's arguments.
- `report.py`: the results as tables, and the check. `results/latest.json`: the run the docs show.
- `test_configs.py`, `test_link.py`, `test_report.py`, `test_compose.py`, `test_run.py` (the check `bench.unit`) and
  `frames.test.mjs`, `rig.test.mjs` (`bench.frames`): the tests of everything that needs no
  namespace, server or browser. `checks/bench/gate.sh` runs them, and `bench.report`; `just gate
  --only bench.unit` runs one.

## The programs and their licences

The bench dev shell adds these to the default one. They are run as programs by the benchmark, and
nothing of them is linked into Salsa or shipped with it.

| Program | What for | Licence |
|---|---|---|
| Apache Guacamole (`guacamole-server`, `guacamole-client`) | The product compared | Apache-2.0 |
| Apache Tomcat 9 | Guacamole's web application | Apache-2.0 |
| OpenJDK 21 | Tomcat | GPL-2.0 with the Classpath exception |
| nginx | TLS in front of Guacamole | BSD-2-Clause |
| FreeRDP 3.30.0 | guacd's RDP | Apache-2.0 |
| xrdp | The RDP stand-in | Apache-2.0 |
| Xfce (`xfwm4`, `xfdesktop`, `xfce4-panel`, `xfce4-terminal`, `xfconf`, `garcon`) | The desktops | GPL-2.0-or-later, LGPL-2.0-or-later |
| ethtool | Segmentation offload off on the link | GPL-2.0 |

And from the default shell: TigerVNC (GPL-2.0-or-later), OpenSSH (BSD), iproute2's `ip` and `tc`
(GPL-2.0), util-linux's `unshare` and `nsenter` (GPL-2.0 and others), Dex (Apache-2.0), OpenSSL
(Apache-2.0), Playwright (Apache-2.0) and its Chromium (BSD-3-Clause). Docker mode runs Apache's
and nginx's own images. Google Chrome, when a run names it, is the runner's own copy, under
Google's terms.
