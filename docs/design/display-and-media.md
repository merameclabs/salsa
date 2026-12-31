# Design: display and media pipeline

How a desktop's picture gets from an RDP or VNC server to a browser, an agent and a recording,
and why it is built this way. This page is for someone evaluating the design or changing the
code. It belongs with the [architecture](../PLAN.md); the wire format is in
[`crates/salsa-proto/README.md`](../../crates/salsa-proto/README.md), and the settings an
operator has are in the guides.

Section numbers are stable: the code's comments cite them (`display-and-media.md §7.2`).

## The pipeline at a glance

```
target ── RDP / VNC ──▶ adapter ── display stream, checked ──▶ edge (the session's hub)
                                                                 │
                 ┌───────────────────────────────────────────────┤
                 ▼                                               ▼
           salsa frame  (decodes once, holds the picture)   passthrough viewer
                 │                                          (the target's own codecs,
                 ├─▶ salsa encode ── AV1 ──▶ V viewers        drawn in the browser)
                 ├─▶ stills (JPEG), exact parts (lossless)
                 ├─▶ an agent's observations
                 └─▶ the recording's checkpoints and audit track
```

- **The adapter** speaks the target's protocol and decodes nothing. It translates what the
  target draws into one protocol-neutral display stream (§1), checks every command, and hands it
  to the edge. One adapter per session, in a sandbox.
- **`salsa frame`** decodes that stream once per session into the picture. Everything that needs
  pixels takes them from it. It has no credentials and no network.
- **`salsa encode`** turns the picture into video. It is a separate process so that the encoder
  never sees the target's bytes.
- **Each viewer gets its own egress**, so a slow link, a hidden tab or a late joiner is that
  viewer's problem and never resets the target's stream for the others:

| Egress | What crosses the link | Who gets it |
|---|---|---|
| **passthrough** | The target's own codecs as the target sent them, checked and repacked, drawn by WebAssembly and WebGL2 in the page | The person who opened an rdp desktop, on a near link |
| **V** | Salsa's video: AV1, with a still screen's pixels sent exact over it (§7.2) | Everyone else with a video decoder: a vnc desktop's opener, every watcher, an opener on a far or weak link |
| **rects** | Lossless rectangles of a vnc desktop | A browser that decodes none of the server's video; `?egress=rects` |
| **stills** | JPEG snapshots, at most two a second | A joiner until its key frame comes, a watcher that fell behind, a browser with no `VideoDecoder` |

**The video codec.** Every build Salsa ships encodes a desktop's video as **AV1**, with libaom's
real-time encoder (§7.2). H.264 reaches a browser in two other ways only:

- **An RDP host's own H.264 is passed through** where the host sends it: the host encoded it,
  Salsa checks it and rewrites its SPS (§4), and the browser decodes it.
- **A GPU's hardware encoder**, where an operator sets `[gpu] backend = "nvenc"`, makes H.264
  for people's desktops whose browser decodes it (§7.2). It is off unless configured.

Salsa's own software H.264 (OpenH264: an encoder for V, and a decoder for a host's AVC in
`salsa frame`) is a cargo feature, `h264`, off by default and in no shipped build
([development.md](../development.md), "The video codec"; §7.2 says why).

**Session classes.** A target is `full` or `lean`. A `full` session has `salsa frame` and
`salsa encode`, and serves every egress. A `lean` session (rdp only, a person's) is its adapter
alone: the opener gets passthrough, and the display processes start only when someone joins
(§7.3). An agent's desktop is always `full`.

**What is designed and not built** is listed once, at [the end](#designed-not-built).

---

## 1. SWP display model

SWP is Salsa's wire protocol. Its display stream is a command stream that both RDP's graphics
pipeline and VNC translate into, so the hub, `salsa frame`, the recorder and the browser each
have one thing to read.

### 1.1 Commands

| Group | Commands |
|---|---|
| Resets | `Epoch{reason}`: everything starts again (surfaces, caches, codec contexts). `Layout{monitors}`: the desktop's size changed (RDP's ResetGraphics); caches and codec state survive |
| Surfaces | `CreateSurface`, `DeleteSurface`, `MapSurfaceToOutput` |
| Drawing and caches | `SolidFill`, `SurfaceToSurface`, `SurfaceToCache`, `CacheToSurface`, `EvictCache` |
| Codec payloads | `Codec{surface, codec, x, y, width, height, payload}`; `CodecPart`, the first bytes of the next `Codec`'s payload; `Packed`, messages compressed together for a client that asked |
| Frames | `FrameBegin{id, source_ts}`, `FrameEnd{id}` |
| Cursor | `CursorShape`, `CursorPosition`, and `Act`, what a watched agent just did (on their own channel) |

**Codecs carried:**

| Source | Codecs |
|---|---|
| RDP graphics pipeline | ClearCodec, Planar, Progressive, Alpha, Uncompressed, AVC420, AVC444 and AVC444v2, RemoteFX |
| RDP without the graphics pipeline (§2.7) | bitmaps (Interleaved RLE, planar, uncompressed), RemoteFX, NSCodec |
| VNC | zstd-raw, JPEG (Tight's, as the server made it), CopyRect as `SurfaceToSurface` |
| V (its own channel) | AV1 |

### 1.2 Rules

- **An `Epoch` is the one place a stream can be joined.** A passthrough viewer can start only at
  one, since the target's codecs keep state. In a `full` session nobody needs one to join: a
  joiner is served from `salsa frame`'s picture, as V or stills. This is why decoding once on the
  server is worth its cost.
- **Everything is checked before it is forwarded or recorded:** every rect lies within its
  surface, sizes stay within the pixel budget, the codec is one the session's capabilities
  allow, and an H.264 payload's structure, regions and SPS are within limits. The adapter does
  not decode: `salsa frame` checks a stateful payload by decoding it.
- **Payloads that are not entropy-coded are packed.** A viewer that asks (the browser always
  does) gets ClearCodec, Planar, Uncompressed, Alpha and Progressive payloads as one zstd stream
  per attachment, which keeps the redundancy between frames that RDP's own bulk compression
  had. H.264 is never recompressed.
- **A repaint that changes nothing is dropped.** The adapter remembers what Planar and
  Uncompressed payloads drew on each surface, and drops a tile that decodes to what its place
  already shows. xrdp redraws the whole box around a dragged window as 64 × 64 tiles; three in
  four of them repaint pixels the screen has.

Together, on xrdp with a window dragged on a LAN, these take the stream from 17 Mbit/s as the
host draws it to 394 kbit/s.

**In the browser**, the stream is unpacked and the stateless codecs decoded by `salsa-codecs`
compiled to WebAssembly, warmed while an `Open` waits for the target's sign-in, so the first
frame finds them compiled.

---

## 2. RDP adapter and GFX relay

The adapter uses IronRDP for the connection and has its own processor for the graphics
pipeline's channel (`crates/salsa-adapter/src/rdp/gfx.rs`): it reassembles and decompresses the
channel (ZGFX), checks and translates each command, and relays codec payloads as they are.

### 2.1 Connection

- **The pin is the trust**, as an SSH host key is: the SHA-256 of the host's certificate. TLS
  must present the pinned certificate before any credential leaves the gateway.
- **NLA** (CredSSP, with Kerberos or NTLM) is the default. The X.224 request asks for NLA alone,
  so a host can't talk the gateway down.
- **A host without NLA** (xrdp) is a target's opt-in, `auth = "tls"`, never a fallback: the
  request asks for TLS alone, the pin is checked, and only then does the account go to the host
  for its own logon. xrdp says nothing on the wire when it refuses a sign-in: it draws a
  "Connection Log" window and waits. So such a session's `Opened` is held until `salsa frame`
  has seen the picture, and an open that shows xrdp's log window fails `auth_failed`.

### 2.2 Caps

Two profiles of graphics capabilities:

- **Text:** versions 10.7 down to 10.2 with `AVC_DISABLED`. Never 10.1 or earlier, whose
  capability set has no flags. The host draws with ClearCodec, Planar and Progressive. An
  agent's session also sets `SMALL_CACHE`.
- **Video:** the same versions with AVC allowed, for a host that sends H.264 (§4 says which
  sessions take it).

`CacheImportOffer` is never sent: there is no persistent cache.

**What hosts confirm:** Windows Server 2016 stops at 10.2, 2019 and 2022 at 10.6, 2025 at 10.7.
Server 2019 and 2022 map surfaces with `MapSurfaceToScaledOutput` at the surface's own size,
which Salsa forwards as a plain map; a map that scales is refused.

A target's profile comes from stored readiness data (§2.9), not from a server-wide setting.

### 2.3 Autodetect

A person's session connects with connection type `AUTODETECT`, and the adapter answers the
host's continuous RTT and bandwidth requests from **the viewer's link**, not the target leg's,
so the host adapts to the link that matters (`rdp/autodetect.rs`, `hub_link.rs`):

- **With a visible passthrough primary:** an RTT answer waits the primary's smoothed round trip,
  and a bandwidth answer reports the link's capacity (at least 150 kbit/s). The capacity is the
  delivery rate while frames queue, and otherwise the most the link has delivered, so a still
  screen never lowers it.
- **Otherwise:** the target leg's RTT, and twice the native rung's rate (no bound while no rung
  runs). A weak watcher therefore never degrades the source for the recording, agents or other
  viewers.

An agent's session connects as `LAN`: under `AUTODETECT` Windows ignores the client's
performance flags, which an agent's session relies on (no wallpaper, no animations).

### 2.4 DISP (display control)

- **The request:** the page asks for its panel's device pixels, with a scale of 100 × desktop
  pixels per CSS pixel (100–500), which is what makes HiDPI sharp. Above 3840 × 2160 of area,
  V's limit, both sides shrink by one factor and the picture is scaled in the page.
- **Only the page that opened an rdp session resizes it**, 250 ms after its panel stops
  changing. Viewers and agents' desktops keep their size.
- **One change in flight.** The answer is the host's next `ResetGraphics`, or 5 s. The newest
  wanted size wins and the sizes between are never sent. Windows resizes in-channel; FreeRDP's
  servers and xrdp reactivate first.
- **One monitor.**

### 2.5 Licensing and identity

`clientName` carries the first 15 characters of the session's id, so the host's own logs can be
matched to Salsa's audit log.

### 2.6 Redirection

A Remote Desktop Services broker's redirect is followed once, and only to one of the target's
listed session hosts (`--session-host HOST[:PORT]=SHA256`), each a DNS name with its own
certificate pin. The dialer dials the host only when the target's row lists it. No FQDN in the
redirect, a host not listed, a wrong pin or a second redirect fails closed
(`rdp/redirect.rs`).

### 2.7 Legacy (non-GFX) hosts

Some hosts draw without the graphics pipeline: xrdp 0.9 (Ubuntu 24.04's), for one. The adapter
relays their bitmap updates, RemoteFX and NSCodec as display-stream codecs of their own,
`salsa frame` decodes them, and **every viewer of such a session gets V**, the opener too. It
never returns to passthrough.

- A legacy host takes no frame acks: the adapter stops reading it while it is more than 11
  frames ahead of `salsa frame` and the recorder, and TCP holds the host back.
- A `lean` target whose host turns out to be legacy ends `target_unsupported`, the fact is
  stored, and the next open is `full`. `salsa rdp probe` learns and stores the same.
- xrdp 0.10 opens the graphics pipeline (Planar and RemoteFX Progressive) and is not a legacy
  host.

### 2.8 Off

Multitransport (UDP) and bulk compression on the target leg are never offered.

### 2.9 Host readiness check

`salsa rdp probe NAME` connects as a session would, watches the host's graphics for a few
seconds, and writes a report. It stores, for the address probed:

- whether the host allows AVC under the Video profile, and whether it sent H.264;
- whether a re-advertised capability set made the host reset in-channel (`--epoch`), asked as
  Text and as Video;
- whether the host is a legacy one (§2.7).

A session reads this at its open. What no probe asked counts as no: a target never probed gets
the Text profile and no forced `Epoch`. The report also gives the capability version confirmed,
the codecs seen, the frame rate (a Windows host without `DWMFRAMEINTERVAL` set stops at 30
frames a second) and, with `--window`, how many unacknowledged frames the host sends.

---

## 3. GFX acks and source rate

An RDP host sends frames only while the client acknowledges them. Salsa uses that as its flow
control towards the source: whoever the picture is for paces the acks, so the host draws no
faster than that consumer can take.

**Ack rules** (what Windows needs):

- exactly one FrameAcknowledge per frame, in order;
- `totalFramesDecoded` starts again at each `Epoch` and is never ahead of what the host sent;
- frames that end between a re-advertise and its confirm are not acked;
- `queueDepth` is an honest byte count;
- `SUSPEND_FRAME_ACKNOWLEDGEMENT` is never sent: it would turn flow control off.

Windows Server 2016 to 2025 send 11 frames unacknowledged and then wait; GNOME Remote Desktop
waits at 6.

**Who paces the acks:**

| Situation | Ack pacing |
|---|---|
| A visible passthrough primary | The **primary's link and page**: ack while the egress queue plus the client-reported decode backlog is below target. `salsa frame` follows behind and doesn't gate acks unless it trails by a second |
| No visible passthrough primary in a `full` session (everyone on V, the primary hidden, an agent's desktop with a watcher) | **`salsa frame`'s decode completion** |
| A `lean` session whose primary is hidden | The hidden page still decodes, and paces by what it decodes |
| An agent's desktop that no one watches, under `[recording] agent_rate = "paced"` | **The ack floor:** one frame every 500 ms. Full rate while any of the agent's calls is in progress and while anyone watches |

The ack floor means a screen that animates by itself (a clock, a video) costs the host, the
adapter, `salsa frame` and the recording two frames a second, not thirty. `agent_rate` is
`full_rate` by default where `[recording] mode` is `fail_closed`, which wants a continuous
recording.

**On VNC** there are no acks, but a server draws only what it is asked for, so the floor is on
the update requests: the next one waits until 500 ms after the last update. When the floor
lifts the adapter asks at once and a call waits for the answer (at most 300 ms), so the picture
an agent's call sees is the one full rate would have shown.

**Overload and failure:**

- **`salsa frame` falls behind.** A `salsa frame` a second behind a visible passthrough primary
  is detached: the primary alone paces the acks, V and stills viewers keep their last picture
  under a notice ("The picture is paused while the server catches up"), and an agent's
  observations wait. A new pair of display processes starts at the next `Epoch`. On a host that
  can't be asked for an `Epoch`, `salsa frame` paces the acks again instead.
- **A display process dies.** If `salsa frame`, `salsa encode` or the GPU broker dies, the edge
  kills the other and starts a new pair, then asks the adapter for an `Epoch` (a VNC refresh; on
  RDP an in-channel reset or an ARC reconnect, §7.3). V viewers keep their picture and get a new
  key frame. More than 3 failures in 60 s, or a host that makes no `Epoch`, ends the session
  `display_failed`.

**Admission:**

- A `full` desktop takes a place in the frame budget (`[budget] desktops`), and each V rung
  takes encode units (`encode_units`: one unit is 640 × 360 at 30 frames a second).
- With no place left, a person's rdp desktop that would be served passthrough opens `lean`
  instead of being refused (`[budget] lean_launch`, on by default): its adapter alone, taking no
  place. Everything else is refused `at_capacity`.
- Under pressure, watch rungs step down (full rate, half rate, off: their watchers then get
  stills) before anything is refused. A native rung is never degraded.

**QoE frame acks** follow each ack on version 10 and later. They report the decode and render
time of whichever screen paces the acks: the primary's while it is on passthrough, otherwise
`salsa frame`'s.

---

## 4. Video hygiene: H.264 (passthrough) and AV1 (V)

Two kinds of video reach a browser's WebCodecs decoder. An RDP host's own AVC goes over
passthrough: the host encoded it, and the rules here are about a stream Salsa didn't make. V is
Salsa's own, and is AV1 (§7.2).

**Decoder configuration** (both): `optimizeForLatency: true`, without which several decoders
buffer frames; and the acceleration is probed with `prefer-hardware` at the real size, falling
back to `no-preference`.

**A host's H.264:**

- **SPS rewrite.** The gateway rewrites each SPS so that decoders output every frame at once
  (`max_num_reorder_frames = 0` for POC type 2, `max_dec_frame_buffering = max_num_ref_frames`),
  and tags the colour as BT.709, full range. The rewrite is a pure function of the SPS, so
  repeats stay identical and Chromium doesn't flush. A stream that already signals it is left
  alone.
- **The codec string** is derived from the SPS.
- **Each surface's first H.264 frame must be an IDR** with its SPS and PPS. A host that fails
  this is reconnected once (§7.3); failing again ends the session `target_protocol`.
- **The browser** runs one `VideoDecoder` per surface, with a watchdog: a decoder that fails, or
  gives no picture within a second, loses the picture, and a `full` session's viewer goes to V.

**Who gets the Video profile.** A person's rdp session over passthrough, whose host allows AVC
(§2.9) and whose browser decodes H.264, when it is a `lean` session, its probe asked for an
`Epoch` as Video, and the host sent H.264 to that probe or the page's scale is 200% or more:
the gateway relays the host's H.264 and decodes none of it. A `full` session needs `salsa frame` to decode the stream
too, which only a build with the `h264` cargo feature (and `[rdp] h264_decoder = "openh264"`)
can; in a shipped build a `full` rdp session takes the Text profile, and the key is refused when
the config loads. Such a build also can't promote a `lean` Video session for a joiner (refused
`lean_session`), nor replay a recording of a `full` Video session made by a build that has the
feature.

**V's AV1:**

- One temporal unit per picture, sent whole, in the low-overhead format. A key frame starts with
  the sequence header, so a decoder can start at any key frame with no out-of-band
  configuration.
- Nothing is reordered or hidden: no lookahead, no alternate reference frames. Each unit decodes
  to one picture, shown at once.
- The codec string is `av01.0.LLM.08`: Main profile, 8 bits, the level the picture's size
  takes (`av01.0.08M.08` at 1920 × 1080). The colour is BT.709 at full range.

---

## 5. AVC444

AVC444 sends each frame as two 4:2:0 views that together make a 4:4:4 picture. One decoder per
surface takes both views in stream order. Both the browser and `salsa frame` draw **the main
view only**, which is a valid 4:2:0 picture of the frame; the auxiliary view is decoded and
dropped. V and exported MP4 are 4:2:0 regardless.

---

## 6. VNC

**The RFB client** (`crates/salsa-adapter/src/vnc/`):

- **Sign-in:** VNC authentication, Apple's (ARD), and VeNCrypt with X.509 TLS; RFB 3.3, 3.7 and
  3.8.
- **Encodings:** Tight, ZRLE, Raw, CopyRect, ExtendedDesktopSize and the cursor
  pseudo-encodings. An agent's session asks for lossless encodings only.
- **The gateway inflates** zlib (Tight's four streams and ZRLE's), so what leaves the adapter is
  self-contained rects.

**What a viewer gets.** A vnc desktop's opener is served V by default, and a still screen comes
exact over it (§7.2): measured on a LAN, Tight's JPEG was 2.3 times V's bytes on a scroll, a
drag and a video. A passthrough primary gets the server's own rects, Tight's JPEG among them:
that is `?egress=passthrough`, served only once the link's round trip is 5 ms or less. JPEG is
asked of the server only while such a primary is visible, and never in an agent's session.

**Pacing.** The opener's link, as V's rate control measures it (§7.2), holds the adapter's
update requests: while more is in flight than the link carries, the adapter asks the server for
nothing, so a picture that would be dropped is never drawn. With a server that has
ContinuousUpdates and Fence (TigerVNC), updates come as the screen changes and the server's
fence requests are answered once the updates before them are translated, which is how such a
server paces itself to what the gateway reads. An agent's session and a watcher's link pace
nobody.

**Whether a desktop still answers.** A VNC server owes no answer while nothing changes, so an
agent's desktop whose X server has stopped looks like a calm one. Each of an agent's looks asks:
the adapter requests one pixel, not incremental, which a server must answer. A look within 10 s
of the last answer goes on at once; a later one waits up to 3 s. Without an answer the
observation says for how long the desktop has been silent (`silent_ms`) and shows the last
picture. RDP has no request that a host must answer with its picture, so nothing is asked there.

**Keyboard and resize:**

- keysyms come from `KeyboardEvent.key`; QEMU's Extended Key Event is used only after the server
  confirms it; the LED-state pseudo-encoding keeps the lock keys in step;
- under Shift, a server built on LibVNCServer (x11vnc) is sent Tab as `ISO_Left_Tab`, since it
  lifts Shift for a Tab; every other server gets the shifted Tab the RFB specification asks for;
- a person's session resizes the desktop with ExtendedDesktopSize.

**Proxmox.** A Proxmox VE guest's console is a WebSocket target: a vnc target is a VM's
`vncproxy` (RFB inside the WebSocket), and an ssh target is `termproxy`, which feeds the terminal
engine and has no SSH, so no file transfer and no exec. The adapter requests the ticket and
opens the WebSocket itself, over the session's dialer, with an API token from the vault that the
page never sees ([Salsa in a homelab](../homelab.md#proxmox-consoles)).

---

## 7. `salsa-frame`, V and stills

### 7.1 `salsa-frame`

One `salsa frame` process per `full` session, sandboxed as the adapter is (user and network
namespaces, Landlock, seccomp, a cgroup with `memory.max`), with **no credentials and no
network**. It reads the display stream the adapter checked, and decodes it with pinned Rust
decoders: ClearCodec, Planar, Progressive, bitmaps, RemoteFX, NSCodec, Tight's JPEG. It has an
H.264 decoder only in a build with the `h264` feature (§4).

**What it gives:**

- the picture, offered to `salsa encode` through a sealed memfd, with the damage of each frame;
- 64 × 64 tile hashes, which say what really changed;
- an agent's observations;
- stills (§7.4), exact parts (§7.2), and the recording's checkpoints and audit track (§7.5).

### 7.2 V encoders

The encoder is never inside `salsa frame`: hostile input stays away from encoder state.
**`salsa encode`** is one process per session, encoding AV1 in software. Salsa's own H.264
encoder (OpenH264) is behind the `h264` cargo feature, which no shipped build has: H.264 is not
royalty-free, and whoever distributes an encoder built from source answers for its patent
licences.

**The encoder:**

- **libaom**, compiled from source into the `salsa` binary. The workspace forbids `unsafe`, so
  the calls into libaom are in `vendor/salsa-aom`, which gives the rest a safe encoder.
- **Settings** (`salsa-encode`'s `av1.rs`): real-time usage, screen-content tuning with the
  palette tool, no lookahead, no dropped frames, key frames only when asked, and one to four
  threads by the picture's size.
- **It is given only what changed**: the 16 × 16 blocks whose pixels changed, so an unchanged
  noisy area (a dithered wallpaper) isn't coded again in every picture.
- **Text nobody is typing at goes at most 15 times a second.** `salsa encode` tells text from
  video by the brightness steps between neighbouring pixels of what changed, so a video keeps
  the frame rate the desktop draws.
- **One codec per session:** the server's first choice among those the opener's browser decodes
  (`Open.video`). A shipped server makes `av1`. A viewer that can't decode the session's codec
  gets rects (vnc) or stills (rdp).

**Exact: a still screen's own pixels over the video.** A video's picture of a still screen is as
sharp as its codec makes it, and that is not the screen. AV1 here is 4:2:0, colour at half
resolution, so thin strokes of saturated colour stay soft at any quantizer: a screen of
coloured text measured 26 dB against the target's framebuffer once settled; a gateway that
sends lossless images measures 52 dB. So Salsa sends the screen itself once it stops:

- Each access unit names the rects it codes. The page draws only those, so what its canvas
  shows elsewhere stays.
- The hub tracks which parts of the viewer's picture aren't exact, and asks `salsa frame` for
  them once they have been left alone for 700 ms (250 ms after a large change such as a window
  uncovered). `salsa frame` answers with the pixels of the 64 × 64 tiles they touch, as zstd
  frames (PNGs for a client that doesn't take those), leaving out photographic tiles (more than
  1,024 colours), which the video shows as well as a person sees. The page draws a part over
  the video, in order with the frames around it.
- Each ask is budgeted at 100 ms of the link's rate. None is made while the screen moves (a
  drag, a scroll, a video playing): the video is the right tool for motion.
- **A small change goes as it is.** A typed glyph, a caret, a tooltip (at most 8 rects of
  128 × 128 pixels together, and 4 kB) on a still screen is sent as exact pixels at once, and
  the encoder is told it needn't code it. A person typing reads sharp letters immediately.
- The encoder doesn't refine what the exact parts will cover; it sharpens only what they leave
  out.

The one viewer on the native rung gets exact parts, while its page is visible. Watchers and the
recording get the video alone.

**Why AV1: measurements.** Encoders were compared on synthetic desktop scenes at 1280 × 800, at
real-time settings, against OpenH264 (Constrained Baseline):

| | libaom AV1 | OpenH264 |
|---|---|---|
| Bits for the same PSNR: text (typing, scrolling a terminal or a document) | 9–13% | 100% |
| Bits for the same PSNR: window drags, video | about 50% | 100% |
| A scroll at a fixed 500 kbit/s | 51.7 dB | 31.9 dB |
| A key frame at 1280 × 800, one core | about 30 ms | 13 ms |
| `salsa encode` resident, 1280 × 800 | 62 MB | 46 MB |
| The same at 1080p, native and watch rungs | 178 MB | 155 MB |

After a key frame an access unit takes 1–3 ms to encode, and 0.7–2.2 ms to decode in Chromium's
software decoder. VP9 is less efficient on screen content than AV1 with its palette tool, VP8 has
no screen-content tools, and SVT-AV1 and rav1e have no real-time screen-content mode comparable
to libaom's at these latencies.

**Rungs.** One `salsa encode` makes two streams:

- **`native`:** the primary's own. Every picture, one layer, up to 3840 × 2160.
- **`watch`:** shared by the watchers. Fitted into 1920 × 1080, at most 30 pictures a second,
  three temporal layers (L1T3). The edge drops upper layers per watcher without parsing
  anything: `salsa encode` names each access unit's layer. Over WebTransport a droppable access
  unit rides a QUIC stream of its own, which is reset if the link can't carry it in time, so it
  never delays the reference frame behind it.

A watcher's link is measured by itself and takes layers away from that watcher alone; it never
lowers the shared rung's bitrate. A watcher that falls behind rejoins with a still and a key
frame.

**Joins.** At most one join key frame per rung every 2 s, and the joiner sees an immediate still
while it waits. (Intra refresh can't serve joins: a WebCodecs decoder starts only at a key
frame.)

**Rate control** (`crates/salsa-edge/src/hub_rate.rs`):

- **One signal on both transports.** The page reports when each access unit arrived, on its own
  clock (`VideoReceived`). The arrival less the send time, with the clocks' offset taken away,
  is the queue delay. Over WebTransport, QUIC's own RTT and congestion events must agree before
  an overuse counts, since a busy page stamps arrivals late with no queue on the link.
- **The controller.** A smoothed queue delay over 40 ms and growing cuts the target to 0.85 ×
  the rate that arrived; under 15 ms it grows 25% a second. The range is 150 kbit/s to
  16 Mbit/s, and at most 8 Mbit/s per 1080p of picture.
- **Under constraint: drop encoder input first, then fps, then resolution.** After an overuse
  the hub holds the encoder while more bytes are in flight than the link's window, so a picture
  that would queue is never made. If the quantizer stays coarse, `salsa encode` steps to 15
  pictures a second, then to a picture of a quarter of the pixels, and steps back as the link
  recovers. A still screen always goes back to the full picture.
- **The encoder's CBR** (`salsa-encode`'s `cbr.rs`) picks every access unit's quantizer itself
  from a model of bytes per pixel, with a buffer of two frame intervals. libaom's own rate
  control is not used.
- **A drag is coded a step coarser** while a pointer button is held and the picture moves, at
  about half the bytes, and refined when the button comes up.
- **A viewer that shows its pictures late** (a decoder that can't keep up) says so
  (`VideoLate`), and the encoder widens the time between pictures, from 33 ms to at most 100.
  What the page can't show is never made.

**The GPU encode broker** (`salsa broker`). With `[gpu]` configured, one broker per GPU encodes
people's desktops, up to `[gpu] sessions`; agents' desktops, the overflow and every desktop
after a broker dies keep their own `salsa encode`. NVENC makes H.264 (High, CABAC, no B-frames,
CBR), so the broker takes a desktop only when its opener's browser decodes H.264; any other
keeps `salsa encode` and AV1. The broker runs in the adapter's sandbox plus access to the
driver's libraries and device nodes, and its surfaces are zeroed before they serve another
session.

### 7.3 Transitions

**The first picture** is made to come early. `salsa encode` says its stream's configuration
before the target has drawn anything, so the page makes its decoder and sizes its canvas while
the key frame is encoded. A vnc opener on a LAN (a round trip of 12 ms or less at its open)
gets the target's first frame as the target sent it (`Screen`), ahead of the key frame.

**Which egress an rdp opener starts on.** Passthrough relays the host's stream as the host makes
it, and over a long round trip a link that can't carry it queues it for seconds before anything
can react. So a `full` rdp session's opener is served **passthrough on a near link and V on any
other**. Near is a round trip of 33 ms or less (a frame's interval at 30 frames a second),
measured on the connection's handshake, or a connection from the gateway's own machine: inside
a frame's interval each frame is acknowledged before the host's next is due, so the host is held
to the link frame by frame. On a near link passthrough is always exact and costs the gateway
about half of what encoding does. A `lean` session has no `salsa frame` to make video from, and
is always passthrough.

**Passthrough → V:**

- **A weak link.** A primary whose link held the acks back for 80% of 3 s goes to V. Over
  WebTransport, QUIC must show something held on the link too, so a page that merely answers
  late isn't taken for a short link.
- **Away.** A page hidden for more than 60 s closes its decoders (§8.4) and returns on V.
- V starts from a still and a key frame of the current picture.

**V → passthrough:**

- **Only at an `Epoch`**, and only for a `full` session's primary whose page asked for
  passthrough. Watchers stay on V.
- After a weak link, the link must first be healthy for 30 s. An opener served V for a far link
  returns only once its V link is a LAN's (a round trip of 5 ms or less).
- A forced `Epoch` waits for an idle moment (no input for 1 s, or 10 s at most), and is
  budgeted: one in 10 minutes, and 5% of the hour's bytes.
- After an `Epoch` the page holds its last picture until the repaint covers the output.

**How an `Epoch` is made** depends on the host, and `salsa rdp probe --epoch` finds out which:

| Host | A re-advertised capability set | So an `Epoch` is |
|---|---|---|
| Windows Server 2016–2025 | Confirmed (2016: no answer), but the host does not reset | An **ARC reconnect** |
| GNOME Remote Desktop | Resets in-channel when asked as Video; ends the session when asked as Text | In-channel for Video sessions only |
| VNC | (not applicable) | A full update request |
| A host never probed | (unknown) | Never forced: only the host's own |

**ARC reconnects.** The adapter ends its connection as a client's disconnect does, dials again,
checks the pin again, and signs in with the session's login and the host's Auto-Reconnect
Cookie. The new connection's graphics pipeline starts the `Epoch`. The adapter keeps the login
for this, zeroized at the session's end. The hub waits 30 s for it; input meanwhile is dropped.

**Promotion and demotion of a `lean` session.** A `lean` session admits a joiner when its host
makes an `Epoch` when asked. The first joiner takes a place in the frame budget (none left: the
join is refused `at_capacity`), the supervisor starts the display processes, the hub asks for an
`Epoch`, and `salsa frame` takes the stream from it. The joiner is a V viewer as any other; the
opener stays on passthrough. Ten seconds after the last joiner leaves, the display processes
stop. A host that makes no `Epoch` refuses joins and says why.

**A lease hand-over is V → passthrough.** On an agent's rdp desktop, the person who takes the
lease becomes its primary: from the watch rung to the native one, and to passthrough at an
`Epoch` if their page asked for it. That `Epoch` is not held back by the budget. Whoever held
the lease before is a watcher again, on V at once.

**Resume.** The adapter keeps the primary's passthrough stream in a replay buffer (1 MB or
30 s, whichever is less). A page that reconnects within it continues without an `Epoch`.

### 7.4 Stills

`salsa frame` makes a baseline JPEG (4:2:0, quality 75, its own Rust encoder, inside its
sandbox) of the whole picture fitted into 1280 × 720: at most one in flight and two a second,
and only when the picture changed. A still rides the video channel, in order with the frames
around it, so a large JPEG never holds up control and cursor messages.

Who gets them: a joiner while it waits for its key frame, a watcher rejoining after falling
behind, a `?egress=stills` watcher, a watch rung's watchers while the frame budget has the rung
off, and the MCP Apps live view where the browser has no `VideoDecoder`.

### 7.5 Checkpoints and audit track (recording side)

A desktop's recording is the display stream itself: exact, compact, and replayed by decoding
from the last `Epoch`. Two additions make it quick to use.

- **Display checkpoints** (`[recording] checkpoints`, on by default): zstd-compressed snapshots
  of the picture, deduplicated by tile hash. A checkpoint is taken when the picture changed and
  5 s have passed; a key (every tile) at the first, at a new size and at least each minute, else
  the tiles that changed. The player draws one at once on a seek, until the exact replay
  catches up, and the seek bar shows one under the pointer.
- **The audit track** (`[recording] audit_track`, off by default): a low-rate AV1 video of the
  picture, two samples a second at most and only when it changed, a key frame each minute,
  fitted into 1920 × 1080. It is sealed, chained and anchored with the raw stream.
  `salsa recording export --format mp4` muxes it directly when it is whole, and replays the raw
  stream otherwise. It is off by default because a 1080p encoder inside `salsa frame` takes
  tens of megabytes per session. `lean` sessions have no `salsa frame` and record none.

---

## 8. Browser renderer

### 8.1 Client modes

- **Desktop mode** needs WebAssembly and WebGL2. It can draw every egress: passthrough with the
  WASM codecs, V with WebCodecs.
- **Without them**, the page asks for V, or for rects if it decodes none of the server's video.
- **Lite** is the MCP Apps live view: one HTML file with its script inline, over WSS only, V
  decoded on the iframe's main thread, stills where `VideoDecoder` is missing.

**V needs an AV1 decoder.** The page probes `VideoDecoder.isConfigSupported` for AV1, VP9 and
H.264 and names what it decodes in `Open.video`. Chromium and Firefox decode AV1 in software and
hardware. Safari decodes AV1 only on a device with a hardware AV1 decoder (Apple's M3 and later,
iPhone 15 Pro and later). A browser without AV1 gets rects for a vnc desktop (lossless, more
bytes on a busy screen), passthrough for an rdp one in desktop mode, and stills as a watcher of
an rdp desktop. [`browser-matrix.md`](browser-matrix.md) has the per-browser table.

### 8.2 Threads

- **Main thread:** UI and input.
- **Net worker:** the transport and SWP.
- **Display worker:** WebCodecs, the WASM codecs and the compositor, drawing on an
  OffscreenCanvas. It gets its WASM compiled, by `postMessage`, and decodes Progressive tiles
  across a small pool of workers with transferables (no SharedArrayBuffer is needed, so the page
  needs no cross-origin isolation).

### 8.3 Presenters

- **One present per completed `FrameEnd`.** A burst after a stall shows only its last frame:
  every operation is applied, in order, and only the presents are skipped.
- **Software WebGL.** In a browser that renders WebGL in software (SwiftShader, llvmpipe: a VM
  with no GPU, a remote desktop, a headless browser) every GL pass is CPU work and each present
  copies the whole canvas. There a 2D compositor draws passthrough instead: the same surfaces
  and cache as bytes in the worker, the same output byte for byte, and one `putImageData` of
  what changed. The worker chooses at its start from the renderer's name.
- **V drawn in software.** A browser with no GPU converts the whole frame to RGB before drawing
  any of it. So the worker draws only the box of what a frame coded, where that is under half
  the picture.

### 8.4 Lifecycle

- **Hidden:** a hidden page keeps receiving and decoding for 60 s and presents nothing. It
  never paces a `full` session's acks. Shown again, it draws the current picture at once.
- **Away:** hidden for the whole 60 s. The page closes its video decoders, ahead of Chromium's
  own reclamation of a background tab's codecs at 90 s, and the gateway stops its stream. On
  return a `full` session's viewer is on V; a `lean` session's host was told to suppress output
  and repaints.
- **A lost picture:** a reclaimed decoder (`QuotaExceededError`), a lost WebGL context, or an
  H.264 decoder that fails. The page tells the gateway (`Lost`), which serves V or makes an
  `Epoch`.

### 8.5 Budgets

- **Pixels:** a desktop is at most 3840 × 2160 of area, V's limit. A larger panel is scaled in
  the page (§2.4).

---

## 9. Cursor, resize, multi-monitor

**Cursor.** The host's cursor shape is shown with CSS `cursor: url()`, with `image-set` at
HiDPI so the shape keeps its size on the desktop. A shape CSS can't show is drawn by the page
instead, on an overlay over the desktop's canvas: one larger than 32 CSS pixels, or an XOR
cursor, whose inverting pixels are drawn with `mix-blend-mode: difference` so the browser's
compositor inverts what is under them. The overlay moves with the pointer's own events, on the
main thread, so the cursor is as close to the hand as the browser's own. A watcher's page shows
the controller's pointer from the cursor channel.

**Resize** is DISP's on rdp (§2.4) and ExtendedDesktopSize's on vnc (§6). From a new size to its
first picture the page still shows the picture before, in its box, and a click goes to the pixel
seen under it.

**Multi-monitor:** not built. A desktop is one monitor.

---

## 10. Audio

A person's rdp session has the host's sound (`crates/salsa-adapter/src/rdp/sound.rs`). An
agent's session has none, and neither has VNC.

- **Opus by default.** The adapter takes the host's PCM, resamples it to 48 kHz, and encodes
  20 ms Opus frames (libopus, 96 kbit/s).
- **AAC passthrough** where the host offers AAC-LC and the browser plays it (Windows Server
  2025 does): each access unit is relayed as the host sent it, with nothing decoded or encoded.
- **On the wire:** over WebTransport each frame is a datagram, carrying the frame before it as
  well (one redundant frame) while it fits in 1,000 bytes, so one lost datagram is rebuilt from the next.
  Over WSS frames go on the WebSocket.
- **In the page:** the net worker decodes with WebCodecs and an AudioWorklet plays through an
  adaptive jitter buffer: a floor of 40 ms over WebTransport and 80 ms over WSS, at most 250 ms.
- **Timing:** the host's Wave Confirm is timed from when the frame is heard, as far as the page
  reports its playout delay, so the host keeps sound and picture in step.
- **Recorded:** each frame goes into the session's recording.

---

## Designed, not built

The design covers more than the code. None of the following exists today:

- **A `strict` session class**: V only, so that no target-encoded bitstream reaches a browser.
- **A VP9 encoder** for browsers that decode no AV1. The wire and the page's probe have `vp9`
  already; the server makes none.
- **AV1 from NVENC**, a GPU H.264 decoder for `salsa frame`, one broker per tenant, and several
  GPUs per server.
- **Full-colour AVC444** (recombining the auxiliary view).
- **Multi-monitor**, on one spanning canvas or in several windows.
- **Microphone input**, and audio on VNC.
- **RDP licensing persistence** (client access licences kept across sessions).
- **A fast-forward return to passthrough** within the replay buffer, with no `Epoch`: today a
  primary sent to V returns only at an `Epoch`, and on a host never probed with `--epoch` it
  stays on V for the rest of the session.
- **Detaching `salsa frame` under frame-budget pressure**, and stills for a joiner while the
  budget has no place.
- **Turning the audit track on by default**, which needs its encoder to cost less memory.
