# Design: display and media pipeline

Part of Salsa's design (`../PLAN.md` §5–§6).

This document covers the mechanics behind four decisions:
- D1, the protocol-aware relay;
- D2, decode once and choose an egress per viewer;
- D4, the media path;
- D6, the ack rules.

Thresholds come from the PLAN glossary.

---

## 1. SWP display model

The adapter translates every source protocol into one protocol-neutral command stream. It
validates each command before forwarding it.

### 1.1 Commands

**Resets:**

| Command | Produced by | Effect |
|---|---|---|
| `Layout{monitors}` | Translated from RDP ResetGraphics | Caches, codec state and contexts all **survive** |
| `Epoch{reason}` | The gateway, at connection start and at each CapsConfirm after a re-advertise (an in-channel GFX reset at V10.3–V10.7, where the host resets: no Windows Server does, §7.3's findings on Windows), and after an ARC reconnect | Resets **everything**: surfaces, caches, codec contexts, Progressive state, H.264 |

**Surfaces:**
- `CreateSurface`, `DeleteSurface`;
- `MapSurfaceToOutput`;
- `MapSurfaceToScaledOutput`. At V10.7 the adapter either models it or advertises
  `SCALEDMAP_DISABLE`.

**Drawing and caches:**
- `SolidFill`;
- `SurfaceToSurface`;
- `SurfaceToCache`, `CacheToSurface`, `EvictCache`.

**Codec payloads:**
- `Codec{surface, codec, codecContextId, dest, regions[], payload}`;
- `DeleteEncodingContext{codecContextId}`.

**Frames and cursor:**
- `FrameBegin{id, source_ts}`, `FrameEnd{id}`;
- `CursorShape`, `CursorPosition`, `CursorVisibility`. Watchers receive the cursor position,
  rate-limited.

**Codecs carried:**

| Source | Codecs |
|---|---|
| RDP | ClearCodec, Planar, Progressive (per-tile decoder state), Alpha, Uncompressed, AVC420, AVC444/AVC444v2 (LC 0/1/2) |
| VNC | zstd-raw, JPEG (Tight passthrough), CopyRect (as `SurfaceToSurface`) |
| V | AV1; H.264 from a GPU's NVENC, or a server built with the `h264` feature (on its own `video/*` channels) |

### 1.2 Rules

- **Late join and resume beyond the replay bound:**
  - passthrough viewers are keyed on `Epoch`;
  - in `full`/`strict`, these viewers are served from `salsa-frame`, via V or stills, and need no
    `Epoch`.
- **Semantic misses force an `Epoch`.** Examples: an unfilled cache slot, an unknown surface, or
  an unknown codec context. justrdp does the same.
- **Compression:**
  - payloads that aren't entropy-coded (ClearCodec, Planar, Uncompressed) use **streaming zstd per
    viewer**, reset at each `Epoch`. This keeps the cross-frame redundancy ZGFX had, which matters
    for T6;
  - H.264 and Progressive (RLGR) payloads are never recompressed.

> **Built** (`crates/salsa-proto/README.md` §6b, `Packed`): a viewer that asks
> (`pack: zstd`, which the browser always does) gets ClearCodec, Planar, Uncompressed, Alpha **and
> Progressive** payloads as one zstd stream per attachment (level 3, 256 KiB window), flushed at
> each message; a new attachment, not an `Epoch`, starts it again. Progressive is packed too:
> Windows' Progressive tiles packed to 75–80 % in the hosts' fixtures (the wallpaper's passes
> repeat), ClearCodec to 11–30 %. Packed, Windows Server 2025's drag fixture is 48 % of what the
> browser got before, and under what Windows sent.
>
> **A dragged window's stream** (xrdp, the benchmark's RDP desktop on a LAN) was 2.4 Mbit/s so,
> four times what a gateway that sends images sent. Captured where the edge packs it, five
> seconds of the drag were 17,400 Planar tiles in 113 frames, 17 Mbit/s before packing: xrdp
> draws the 64 × 64 tiles of the box around where the window was and where it is, laid from
> the box's own corner, 150 a frame. Three things, each measured on that capture:
> - **Three tiles in four draw pixels the screen has** (12 of the 17 Mbit/s): the terminal's
>   black, the wallpaper beside it. The adapter drops a tile that decodes to what its rect
>   shows (`gfx.rs`, `Shown`: the pixels that Planar and Uncompressed payloads drew and nothing
>   has drawn over since, a decode of 3 µs a tile and a comparison). No payload's hash finds
>   them: the box moves, so no tile is at the rect it was at the frame before. What is dropped
>   reaches neither the recording, nor `salsa frame`, nor the page. The tiles left pack to
>   799 kbit/s.
> - **A `Packed` for each tile was a fifth of that:** the message's own bytes and a block of
>   the zstd stream, 20 of every 110. A client that says it unpacks them (`Hello.packed_many`)
>   gets a batch's payloads that stand together in one `Packed` (its `count`; each message
>   after its length): 660 kbit/s.
> - **A window that comes back to where it was a second ago draws what it drew there,** and
>   256 KiB of stream is half a second of those tiles. Such a client's stream has a 2 MiB
>   window: 394 kbit/s, and less of the edge's time than before (0.7 ms of zstd a second from
>   5.9; the page's decoder keeps 2 MiB where it kept 256 KiB).
>
> **The browser's side of it** is in the codecs' WebAssembly and the two workers. xrdp draws a
> screen as 64 × 64 Planar tiles: 260 `Packed` messages for 1280 × 800, 94 kB that unpack to
> 296 kB, and the first frame of every open. The display worker took 22–28 ms from that frame's
> `FrameBegin` to its present, most of it unpacking: its JavaScript zstd decoder moved its
> 256 KiB window at each message, and ran as code the browser hadn't compiled yet. Now:
> - the stream is unpacked by `salsa-codecs`'s `unpack.rs`, a zstd decoder for these frames
>   alone (a window descriptor, no dictionary; every length checked, a block and a message held
>   to their sizes), which keeps the window in front of what it writes and moves it once per
>   window written (`unpack.ts`);
> - Planar's run-length planes of R, G and B, which is what a desktop's pixels come as, are
>   decoded by `codec.rs`'s `planar_rle`: each line straight to its place in its plane, added to
>   the line above a run at a time, and the planes to pixels in one pass. It gives what IronRDP's
>   decoder gives (a test spoils payloads and compares the two, and `salsa frame`'s), and any
>   other Planar stream is still IronRDP's. A megapixel takes 1.9 ms in V8 once warm, from 3.9;
> - the net worker posts the display messages one read of the link gave as one message
>   (`net/worker.ts`), so a screen of tiles is one task for the display worker, not 266;
> - and while a passthrough desktop's `Open` waits for the target's sign-in, the display worker
>   warms the unpacker and the Planar decoder on a canned stream of six tiles (`warm.ts`: 16 ms of
>   its thread, in turns of 2, from 50 ms after the `Open`, over as soon as the attachment
>   begins), so the first frame finds them compiled.
>
> The same frame takes 11–15 ms (16–22 without the warm-up), and a drag over passthrough costs the
> browser 36 % of a core where it cost 45 (the bench's RDP drag on a LAN; scroll and typing,
> which send few tiles, are as they were).

- **Validation:** before forwarding, the gateway checks:
  - every rect lies within its surface;
  - sizes stay within the pixel budget;
  - the codec is allowed by policy and caps;
  - H.264 SPS/PPS/slice headers parse and stay within the advertised profile and level.

  In `strict`, nothing target-encoded is forwarded; the edge also validates V headers.

---

## 2. RDP adapter and GFX relay

### 2.1 Connection

- **Transport security:** X.224/TLS with server-certificate validation or pinning, or Kerberos
  mutual auth, **before** any credential leaves the gateway.
- **Then:** CredSSP (credential modes are in `security.md`), licensing, MCS and DRDYNVC.

> **Built** (xrdp hosts). A host without NLA (xrdp) is a target's opt-in, `auth = "tls"`, never a
> fallback: its X.224 request asks for TLS alone (an NLA target's for NLA alone, so neither takes
> the other's), the certificate must match the pin, and only then does the account go to the host,
> in the Client Info PDU with `INFO_AUTOLOGON`, for the host's own logon. The password enters
> IronRDP's config after the pin was checked and is zeroized once that PDU went (or the open ended).
> Its logon is always `delegate`. The host's refusal says nothing on the wire: xrdp (0.9 and 0.10)
> draws its "Connection Log" window ("login failed for user …") and waits. So such a target's
> `Opened` is held by the edge, its display stream going to `salsa frame` alone, until its picture
> tells: `salsa frame` finds xrdp's log window by how its toolkit draws it (at 10, 10, its edges'
> lines, its title bar: never by its colours, which are xrdp.ini's) and says `XrdpLog`, and the open
> fails `auth_failed`, with no session audited. A picture that can't be xrdp's own opens it at
> once (`Desktop`: xrdp's screen, with its log window or without, whole or drawn in part, is one
> colour along the screen's top two rows and left two columns, and this picture isn't: a wallpaper,
> a panel, a window at the edge); so does a picture more than a plain screen (`Drawn`: under
> 95% of its whole tiles alike, where xrdp's own while it logs on is plain) with no refusal for 1 s,
> which is the wait of a desktop whose edges are one colour, and 20 s whatever came. Then the
> stream kept goes to the viewers: all of it, or, when the picture that opened it stands on one
> frame, the epoch's structure and the stream from that frame on. xrdp's own screen while it logs
> on is a whole screen that the desktop's frame redraws (a third of the kept bytes, and half of
> what the opener decoded before it showed the desktop). `salsa frame`, which decodes the
> stream, says so (`Whole`) when the frame wrote every pixel of the one surface with draws that
> read nothing (fills, uncompressed and planar rects, Progressive tiles sent from their own
> bytes: no upgrade, no difference), left no tile's coefficients from before it, and nothing
> before it in the epoch left more than pixels and tiles behind (no cache slot, no ClearCodec,
> H.264 or RemoteFX context); a Progressive stream with no CONTEXT block gets the surface's
> band layout again in a message that draws nothing (`crates/salsa-frame/src/standing.rs`). The
> edge takes the earlier frames' messages out by their type, and reads none. A lean tls target
> opens full,
> as a legacy host's does: only `salsa frame` tells the refusal.
> `salsa rdp probe` ends `auth_failed` when its picture is that window.
- **GFX DVC:** reassembled and ZGFX-decompressed at the gateway. ZGFX keeps about 2.5 MB of
  history for the life of the channel.

### 2.2 Caps

- **Profiles:** the plan's Text and Video profiles (PLAN §5.2), chosen at launch from host
  readiness data, client DPR, workload and class.
- **Text:** V10.2+ with `AVC_DISABLED`. It never offers V10.1, whose capset has no flags field, so
  SMALL_CACHE and AVC_DISABLED would be lost. Agents also get `SMALL_CACHE`.
- **Video:** V10.x with AVC allowed.
- **Never sent:** CacheImportOffer. Persistent caches are off.
- **Mid-session profile change:** only through a budgeted `Epoch`, and only if Windows accepts
  changed flags on a re-advertise (open question 1).

> **Findings on real hosts** (the interop matrix: `docs/reports/m2-interop.json`).
> - **The caps Windows confirms:** Server 2016 stops at 10.2 (its ceiling), 2019 and 2022 at 10.6,
>   and 2025 at 10.7. 2019 and 2022 map their surfaces with `MapSurfaceToScaledOutput` at the
>   surface's own size; Salsa forwards that as a plain map, and refuses a map that scales.
> - **Open question 1, changed flags:** a re-advertise asked as Video from a Text session
>   (`salsa rdp probe --epoch --epoch-profile video`) is confirmed without `AVC_DISABLED` by Server
>   2019, 2022 and 2025 and GNOME Remote Desktop, so a host takes changed flags. But Windows doesn't reset after it
>   (below), so a mid-session profile change on Windows waits until Salsa reconnects by ARC.

### 2.3 Autodetect

- `connectionType = AUTODETECT`.
- The gateway answers both connect-time and continuous autodetect PDUs locally.
- **RTT and bandwidth answers** depend on whether there is a passthrough primary:
  - **with one:** RTT answers are delayed by the primary's smoothed RTT, and bandwidth comes from
    non-app-limited samples of the primary's link, with active probing and a floor;
  - **without one** (strict, primary on V, primary hidden): RTT is the target leg's, and bandwidth
    is min(target-leg capacity, k × the top rung's rate). A weak viewer therefore never degrades
    the source for recordings, agents or other viewers.

> **Built.** A person's session connects with `AUTODETECT`, and an agent's with `LAN`,
> whose performance flags Windows would otherwise ignore. The adapter takes the continuous
> requests from IronRDP, which would answer them from the target leg (`rdp/autodetect.rs`), and
> answers them from the link the edge tells it (`ToAdapter::Link`, `hub_link.rs`):
> - **an RTT answer** waits the link's RTT, in order;
> - **a bandwidth answer** reports the bytes the target sent in its window over the longer of
>   two times: the target leg's, and the time the link takes to carry the display stream they
>   became. The bound is in display-stream bytes, channel 16 before packing, which is what the
>   edge's rate counts. The target's bytes come ZGFX-compressed, so the two differ;
> - **with a visible passthrough primary:** its smoothed taken-to-`Received` time, and its
>   link's capacity, at least 150 kbit/s. The capacity is the delivery rate while frames queue,
>   and otherwise the most the link has delivered, so a still screen never lowers it. No probing
>   is done: until frames queue, the capacity is only what was delivered;
> - **otherwise:** the target leg's RTT, and k = 2 × the native rung's rate, with no
>   bound while no native rung runs.
>
> The edge tells the adapter when the RTT moves 5 ms or the bound 10%. Connect-time requests come
> before there is any link, and IronRDP's connector answers them from the target leg. The
> target's Network Characteristics Result is in the adapter's dev stats (`autodetect.result`),
> and the link it was told is in `video.link`. FreeRDP's shadow server sends no autodetect
> request, so Windows' side shows only on a real Windows host.

### 2.4 DISP (display control)

- `DesktopScaleFactor` = DPR × 100, within 100–500. It is needed for HiDPI.
- `DeviceScaleFactor` is 100, 140 or 180.
- Width is even, within 200–8192.
- Monitors are adjacent and non-overlapping.
- At most one change is in flight, with a timeout on the wait for ResetGraphics.
- Commit when the resize ends.

> **As built: display size and HiDPI.**
> - **The request:** the page asks for its panel's device pixels, floored, with `Open.scale` (and
>   `Resize.scale`) = 100 × desktop pixels per CSS pixel. Above 3840 × 2160 of area, V's own limit,
>   both sides shrink by one factor and the picture is scaled on the client (§8.5).
> - **Only the page that opened an rdp session resizes it,** 250 ms after its panel stops changing.
>   Viewers and agents' desktops keep their size.
> - **The answer is the next `ResetGraphics`,** or 5 s. Windows resizes in-channel; FreeRDP-based
>   servers reactivate, then send `ResetGraphics`; xrdp reactivates (a Deactivate All, then its
>   Demand Active at the new size), closes the graphics channel and opens it again, which
>   advertises anew. A layout the host didn't honour isn't sent again until a new size is asked
>   for: xrdp over a desktop that refuses a size answers with a reactivation at the desktop's
>   own, which the session takes.
> - **A reactivation is driven as a connect is:** after the server's Demand Active the client's
>   Confirm Active, Synchronize, Control Cooperate, Request Control and Font List go in one
>   flight, without waiting for the server. xrdp says nothing more until it has them (Windows and
>   FreeRDP's servers send their own Synchronize first).
> - **One monitor.** Multi-monitor stays Phase 2's (§9).

### 2.5 Licensing and identity

- CAL blobs are persisted per (tenant, user or device), keyed on a **stable hardware ID**.
- `clientName` carries a session code of 15 characters or less, so the target can correlate.

### 2.6 Redirection

- Followed only to the ticket's allow-set.
- Kerberos needs the target FQDN to build the SPN. An IP-only redirect would force NTLM, which is
  off, so the gateway fails closed.

> **Built** (`crates/salsa-adapter/src/rdp/redirect.rs`). The allow-set is the
> target's session hosts (`--session-host HOST[:PORT]=SHA256`, `target_rdp_session_hosts`): each a
> DNS name with its own certificate pin. A broker's redirect is followed once, by its `TargetFQDN`
> alone, to a listed host: the adapter asks the dialer for it by name (`DialRequest::SessionHost`),
> which dials it only when the target's row lists it; the host's certificate must match its pin;
> the connection carries the broker's load-balancing information as its routing token and the
> session's id in the Client Cluster Data (`REDIRECTED_SESSIONID_FIELD_VALID`), and a broker
> target's first connection says `REDIRECTION_SUPPORTED` (version 4). The login is copied before
> the broker's CredSSP for the host's (a Kerberos login's SPN becomes `TERMSRV/<host>`), and
> dropped, zeroized, once the session opens or fails. No FQDN, a host not listed, a wrong pin and
> a second redirect fail closed. `clientName` (§2.5) is the session's code, the first 15
> characters of its id. CAL persistence is separate work.

### 2.7 Legacy (non-GFX) hosts

For example, xrdp 0.9 on Ubuntu 24.04:
- advertise no orders and no bitmap caches;
- decode Interleaved RLE (≤ 24 bpp, bottom-up), Planar, RemoteFX and NSCodec in `salsa-frame`;
- run the session as `full` with V egress.

> **Built** (Legacy RDP hosts, `crates/salsa-adapter/src/rdp/legacy.rs`). The adapter advertised
> IronRDP's connector's sets with no bitmap configuration: 32 bpp, no orders, no bitmap caches, no
> surface commands and no bitmap codecs (RemoteFX and NSCodec, below, added two codecs). A Bitmap Update that comes before the graphics pipeline
> opened makes the session a legacy host's: the edge hears `Legacy`, then `Opened`. The fast path's
> drawing updates are taken out, reassembled, before IronRDP would decode them; each bitmap goes
> as SWP's `bitmap` codec (10: the bitmap's header and data, rows bottom to top), clipped to the
> desktop, in a layout epoch of one surface, an SWP frame per fast-path PDU, and a bitmap equal to
> the last at its rect is dropped (FreeRDP's shadow server repaints the whole screen each frame).
> `salsa frame` decodes Interleaved RLE (15 to 24 bpp), RDP 6.0 planar (32) and uncompressed
> bitmaps. A legacy host takes no acks: the adapter stops reading it while its frames are more than
> 11 ahead of `salsa frame`'s and the recorder's, and TCP holds it back. The hub serves every viewer
> V, the opener too, and never returns it to passthrough; a lean target's session ends
> `target_unsupported`, its message `legacy` (SWP §7a), and the page tells the person to make the
> target full. A host that draws with what Salsa doesn't advertise ends it `target_unsupported`
> too, its message `drawing`: neither is told the NLA a refused sign-in needs. The test host is `salsa-dev testenv rdp --codec legacy` (the shadow
> server with `-gfx -rfx -nsc`).
>
> **Built** (RemoteFX and NSCodec). The adapter advertises the RemoteFX (RLGR3) and NSCodec bitmap
> codecs, which IronRDP's connector sends with Surface Commands and Frame Acknowledge; a lean
> session (`OpenRdp.lean`), which has no `salsa frame`, advertises none of them. A legacy
> host's Set and Stream Surface Bits of either are relayed as SWP's `remotefx` (11: the RemoteFX
> message, parsed by the adapter, not decoded) and `nscodec` (12: the bitmap's size and its stream,
> rows bottom to top as FreeRDP's client draws them), clipped to the desktop. A frame marker's end
> is acknowledged once `salsa frame` and the recorder have the SWP frame it closes. A GFX host may
> send RemoteFX inside the pipeline (`RDPGFX_CODECID_CAVIDEO`) to a client that advertises its
> bitmap codec: the adapter relays it as `remotefx` too, after telling the edge `Legacy` once, mid
> session, and the hub serves the opener V from there and never returns it to passthrough. A lean
> session advertised no RemoteFX, so such a host sends it what passthrough serves (FreeRDP's shadow
> server, Planar or Progressive); RemoteFX sent to it unasked ends it `target_unsupported`. `salsa frame` decodes RemoteFX with
> ironrdp-graphics' tile decoder, each tile where its region and the rect cover it, and NSCodec with
> its own decoder (`crates/salsa-frame/src/nscodec.rs`, FreeRDP's arithmetic). The test hosts
> are `testenv rdp --codec legacy-rfx`, `legacy-nsc` and `cavideo`; `progressive` now turns the
> shadow server's GFX RemoteFX off, or it would send CAVIDEO in Progressive's place. FreeRDP's
> shadow server sends NSCodec only to a client whose multifragment size is at least 0x3F0000, and
> IronRDP's connector echoes the server's own (`(tiles + 1) × 16 KiB`): a desktop of at least 252
> 64-pixel tiles gets NSCodec, a smaller one Bitmap Updates.
>
> **Built** (xrdp hosts). The slow path's Bitmap Updates (xrdp 0.9 sends every bitmap there) come
> out of the io channel's Update PDUs as the fast path's do. `salsa rdp probe` draws a legacy host's
> bitmaps, reports them (`legacy` in its report: frames and bitmaps by kind), and stores that the
> host is legacy (store version 45, `rdp_legacy`, for the address probed; a probe whose pipeline
> opened stores that it isn't). A lean target whose host is stored as legacy opens full; a lean
> open that meets one stores it too, and the page says that the next open is full (Reopen). Not a
> promotion in place: the open fails once, with the reason, rather than holding the adapter's
> stream while `salsa frame` starts. xrdp offers no NLA: a target signs in to it with `auth =
> "tls"` (§2.1). On real hosts, Ubuntu 24.04's xrdp 0.9.24 is a legacy host (slow-path planar),
> and xrdp 0.10.7 opens the graphics pipeline (planar and RemoteFX progressive): both open in the
> app, a person's session and an agent's.

### 2.8 Off

Multitransport (UDP) and bulk compression on the target leg.

### 2.9 Host readiness check

- **`DWMFRAMEINTERVAL`.** Without it, the host is capped at 30 fps.
- **`AVC444ModePreferred` and the WDDM-driver GPO.** Required for hardware AVC, together with
  their CPU cost on the RDSH host.
- **GFX caps confirmed**, including Server 2016's ceiling, measured in S1.
- **The codec histogram.**

---

## 3. GFX acks and source rate

**Ack rules (Windows interop):**
- exactly one FrameAcknowledge per frame, in order;
- `totalFramesDecoded` zeroed at each `Epoch`, and never ahead of the frames the server has sent.
  Otherwise Windows disconnects with `ERRINFO_GRAPHICSSUBSYSTEMFAILED`;
- frames that arrive between an advertise and its confirm are not acked;
- `queueDepth` is an honest **byte** count, and 0 means unavailable;
- `SUSPEND_FRAME_ACKNOWLEDGEMENT` (`0xFFFFFFFF`) is **never** sent. It turns flow control off.

**Who paces the acks:**

| Situation | Ack pacing |
|---|---|
| A visible passthrough primary exists | The **primary's egress**: ack while the egress queue plus the client-reported decode backlog is below target. `salsa-frame` consumes asynchronously from a bounded ring (≤ 1 s) and never gates acks |
| No *visible* passthrough primary in `full`/`strict` (agents, `strict`, everyone on V, primary hidden) | **`salsa-frame`'s decode completion**, plus the egress queues of the V viewers |
| `lean` with its primary hidden (≤ 60 s) | The gateway acks while it buffers within the replay bound, then **pauses** acks so the source waits and nothing is lost. When the primary returns, the buffer is fast-forwarded and acks resume. After 60 s: SuppressOutput, then an `Epoch` on return. As built, this row changed (§8.4): nothing is buffered, the hidden primary paces by what it decodes, and its return needs no `Epoch` |
| Agent session with no viewers | An ack floor of about 2 fps. Full rate during act→settle windows, and whenever `recording: full_rate` applies (the default when PAM policy requires continuous recording). `recording: paced` is allowed only for agent sessions with no viewers |

> **Built**: `[recording] agent_rate = "paced" | "full_rate"`, `full_rate` by default
> under `fail_closed`. The floor acks one frame every 500 ms ([`agent-surface.md`](agent-surface.md)
> §6 says when it lifts); on FreeRDP's shadow server, under a 20 Hz animation, the host then draws
> about 3 frames a second against about 20 at full rate (`desktop.ack-floor.rdp`).
>
> **On VNC** there are no acks, but a server draws only what it is asked for, so the floor is on the
> requests: the hub says when it begins and lifts (`ToAdapter::Paced`), and while it holds, the adapter's
> next incremental request waits until 500 ms after the last update. A still screen's request is with
> its server all the while, so the first change comes at once. When the floor lifts, a request that waited
> goes at once, with a non-incremental one for a single pixel behind it: a server owes that one an answer
> though nothing changed, and its update carries whatever did. A request sent less than 300 ms before
> gets that pixel behind it too, since its answer may be on its way. The adapter then says `CaughtUp`, and a
> call waits for the frame it names, at most 300 ms, before it looks: an act before its drain, an
> observe before its settle or its picture, a plain `observe` too. So a call's picture is the one full
> rate would have shown it, for one round trip to the server, and only when the server drew
> something in the last half second. An act waits 100 ms more when what came then lies outside the
> places that animate: it begins on a quiet screen, and how old that change is can't be known
> (`desktop.ack-floor.vnc`).

**Overload and failure:**
- **Ring overflow:** `salsa-frame` detaches. V viewers freeze behind a banner, and agents receive
  `paused`. It re-attaches at the next budgeted `Epoch`.

> **Built** (detaching-salsa-frame, `hub_restart.rs`; the ring itself isn't, and the edge's relay
> stands in for it): a `salsa frame` a second behind a visible passthrough primary (its oldest
> relayed `FrameEnd` not composed for 1 s) is detached, where the session's display may restart:
> its display stops as a failed one's does, and a new pair waits for the next `Epoch` the forced
> `Epoch`s' rules allow (one in 10 minutes, 5% of the hour's bytes, at an idle moment) or the
> host's own; once no visible passthrough primary drives (it left, its page is hidden, or it is on
> V), at once, as a crash restart's is: the budget spares only that primary's picture. A detach isn't a failure (no restart counted). Meanwhile the primary alone paces
> the acks, V and stills pages keep their last picture under a `picture` notice's line ("The
> picture is paused while the server catches up"), and an agent's observations wait. On a host
> that was never asked for an `Epoch` (no `salsa rdp probe --epoch`), `salsa frame` paces the acks
> again instead (`both`); on every Windows Server the `Epoch` is an ARC reconnect's (§7.3). Detaching under the frame budget's pressure isn't built yet.
- **`salsa-frame` crash:** the adapter takes over pacing on egress and restarts `salsa-frame` at
  the next `Epoch`.

> **Built:** `salsa frame` or `salsa encode` that dies or breaks, or
> the GPU broker that encodes the session, has the edge kill the other one and start a new pair
> (the broker's encoder if it takes the session, else its own `salsa encode`), then ask the
> adapter for an `Epoch`: a VNC desktop's refresh (a full update request), an rdp host's
> in-channel reset where its target's probe found one. Until the new `salsa frame` runs from that
> `Epoch`, the frames it never takes count as composed for the acks, and the frame queue's hold
> is lifted; V viewers keep their picture and get the new encoder's `VideoConfig` and key frame,
> numbered on. More than 3 failures in 60 s, a pair that doesn't start, or a host that makes no
> `Epoch` (never asked by `salsa rdp probe --epoch`, or refusing one) end the session
> `display_failed` as before. On a host that doesn't reset in-channel (every Windows Server) the
> `Epoch` is an ARC reconnect's (§7.3), and the session goes on.
- **cgroup:** `cpu.max` has a period of 10–20 ms, with `cpu.max.burst` covering at least one 4K
  repaint.

**Admission:**
- **At launch:** placement picks a node with frame budget. If none has any, the session launches
  as `lean`, if policy allows, or the launch returns `retry_after`.
- **On promotion:** a joiner gets stills until budget frees up.
- **Running sessions under pressure:** rungs are degraded first (fps, then resolution), then the
  lowest-priority `salsa-frame` instances (non-agent, non-strict) are detached.

**QoE frame acks:** they report the primary's decode and render times while it is on
passthrough. Otherwise they report `salsa-frame`'s.

> **Built** (RDP QoE frame acks; `crates/salsa-adapter/src/rdp/gfx.rs`, `hub_primary.rs`). Each
> `FrameAcknowledge` is followed by its frame's `RDPGFX_QOE_FRAME_ACKNOWLEDGE_PDU` when the
> confirmed version is 10 or later (all a session advertises), so a frame never acked (between a
> re-advertise and its confirm) has none. `timeDiffSE` is the adapter's own time from the
> frame's `StartFrame` to its `EndFrame`, and `timeDiffEDR` the edge's `FramesDone.render_ms`:
> - **the primary's**, while it paces the acks (`primary`, `both`, `replay`): the time from its
>   newest presented frame's `Received`, less `held_ms`, to its `Presented`. That is the frame's
>   `FrameEnd` reaching the page to its present: the page holds the `Received` back to send it
>   with the `Presented`, so the link's delay cancels, and no feedback field was needed;
> - **`salsa frame`'s** otherwise, and before the primary's first present: the time from the
>   hub's relay of the newest `FrameEnd` a `Done` covers to that `Done`.
>
> Passthrough acks go ahead of the presents (D6), so a QoE ack carries the newest time measured,
> not its own frame's. The dev stats show them: the adapter's `gfx.qoe`, the edge's
> `video.primary.render_ms` and `video.frame_render_ms`.

**W** (Windows' unacknowledged-frame window) is measured per build in S1. The interop matrix
(`docs/reports/m2-interop.json`): 11 frames on Windows Server 2016, 2019, 2022 and 2025, with and
without the AVC GPO, after which the host waits for the acks; GNOME Remote Desktop waits at 6.

---

## 4. Video hygiene: H.264 (passthrough) and AV1 (V)

Two kinds of video reach a browser's WebCodecs decoder. An RDP host's own AVC goes over
passthrough: the host encoded it, and the rules for it below (the SPS rewrite, the codec string,
the IDR check) are about a stream Salsa didn't make. V is Salsa's own, and is AV1 (§7.2). The
decoder configuration is the same for both.

**Decoder configuration:**
- `optimizeForLatency: true` is **mandatory**. Firefox's VideoToolbox and WMF paths, and Android
  MediaCodec, only enter low-latency mode with it.
- Capabilities are probed with `hardwareAcceleration: "prefer-hardware"` and the real dimensions.
  Otherwise Chrome reports software support for any size.

**SPS rewrite (gateway, a host's H.264):**
- Set `max_dec_frame_buffering = max_num_ref_frames`.
- POC type 2: inject `max_num_reorder_frames = 0` unconditionally.
- POC types 0 and 1: inject it only after monotonic POC has been observed.
- Skip streams that already signal it (gnome-remote-desktop does).
- Keep the rewritten SPS **byte-identical** across repeats. Chromium flushes on any change.

**Colour:** tag primaries 1, transfer 13 (sRGB), matrix 1 (BT.709) and full range, and also set
`VideoDecoderConfig.colorSpace`. WebKit's handling is probed in S2.

**Codec string:** derived from the SPS.

**V's AV1:**
- A V stream is a sequence of temporal units, one per picture, each sent whole as one access
  unit, in the low-overhead format (every OBU has its size).
- A key frame's temporal unit starts with the sequence header, so a decoder can start at any key
  frame with no out-of-band configuration.
- No frame is reordered and none is hidden: the encoder has no lookahead and makes no alternate
  reference frames, so each temporal unit decodes to one picture, shown at once. This is what "no
  B-frames" is to H.264.
- The colour is signalled in the sequence header and in `VideoConfig.color`: BT.709 at full range
  from `salsa encode`, BT.601 at limited range from the GPU broker's software stand-in (§7.2).
- The codec string is `av01.0.LLM.08`: Main profile, the level the picture's size takes, the main
  tier, 8 bits. `av01.0.05M.08` at 1280 × 800, `av01.0.08M.08` at 1920 × 1080, `av01.0.12M.08` at
  3840 × 2160.
- A temporal layer's unit says its layer in its OBU headers; `salsa encode` also names it to the
  edge, which drops by that (§7.2).

**Checks:**
- The gateway verifies that the first frame of a host's H.264 after an `Epoch` is an IDR. If it
  isn't, it falls back to ARC.
- A decoder-lag probe at startup checks one frame out per frame in, and a watchdog runs after
  that.

> **As built: the Video profile.**
> - **Who gets Video:** a person's rdp session opened over passthrough whose host allows AVC
>   (§7.3, "Classes per target") and whose browser decodes H.264 (`Open.video`). A `lean` session
>   takes it in any build, where its host's probe also asked for an `Epoch` as Video (§7.3): the
>   gateway relays the host's H.264 to the browser's own decoder and decodes none of it. A `full`
>   session takes it only on a server with an H.264 decoder for `salsa frame`: a build with the
>   cargo feature `h264`, and `[rdp] h264_decoder = "openh264"`. No build Salsa ships has the
>   feature: there a `full` rdp session takes the Text profile, and the key is refused at config
>   load.
> - **"Byte-identical across repeats" means a pure function of the SPS.** An encoder may give
>   each IDR a new SPS id (OpenH264 does), so repeats differ in their ids, and the rewrite adds
>   nothing that changes between them. POC types 0 and 1 get `max_num_reorder_frames = max_num_ref_frames`; injecting 0 once
>   monotonic POC is observed isn't built yet (the interop matrix met POC type 2
>   alone).
> - **The IDR check covers each surface's first H.264 frame,** and so every `Epoch`'s. A host that
>   fails it is reconnected by ARC (§7.3), once before its next IDR; failing again, the session
>   ends (`target_protocol`).
> - **`salsa-frame` decodes a host's H.264 with OpenH264 built from source,** in a build with the
>   `h264` feature and behind the operator's `h264_decoder`, with FreeRDP's integer BT.709
>   full-range conversion. A build without the feature has no H.264 decoder: a lean Video
>   session can't be promoted for a joiner (refused `lean_session`), since `salsa frame` couldn't
>   draw it; `salsa rdp probe --profile video` still reports whether the host allows AVC and
>   counts its H.264 views, and draws none of them; and replaying or exporting a recording of a
>   `full` Video session needs a build with the feature. libavcodec and hardware decoders come
>   with the GPU work.
> - **The browser loses its picture** (V in `full`) when a decoder fails or gives no picture within
>   a second. It reports the lag; a lagging decoder's fallback, with S2, isn't decided yet.

---

## 5. AVC444

- **One decoder:** one `VideoDecoder` per surface receives both views in stream order. Outputs are
  paired by timestamp.
- **Phases 1–2:** both browsers and `salsa-frame` output the **main view only**. It is a valid
  box-filtered 4:2:0 picture.
- **Full-colour recombination is Phase 3, opt-in.** It needs:
  - an LC state machine applied in stream order: LC=1 replicates chroma, and LC=2 writes only
    the odd positions;
  - the FreeRDP reconstruction, `4·U420 − neighbours`, clipped conditionally;
  - per-region validity;
  - in browsers, `prefer-software` decode. On GPU-backed frames `copyTo` is synchronous without
    SAB, and Firefox returns RGB only.

  V and MP4 are 4:2:0 regardless.

---

## 6. VNC

**RFB client:**
- **Auth:** VNC auth, VeNCrypt with X.509, Apple ARD DH, and username/password variants.
- **Encodings:** Tight, ZRLE, Raw, CopyRect, ExtendedDesktopSize and the Cursor pseudo-encodings.
- **Not targeted:** KasmVNC's H.264 mode.

**Gateway inflate:** the gateway inflates zlib (Tight's four streams and ZRLE). A passthrough
primary on a LAN gets self-contained rects. Every other viewer gets V.

**Whether a desktop still answers** (`crates/salsa-session/src/hub_alive.rs`): a VNC server owes no
answer while nothing changes, so an agent's desktop whose X server or VNC server has stopped looks
like a calm one for as long as its connection holds. Each of an agent's looks asks: the edge sends
`ToAdapter::Alive`, the adapter requests one pixel, not incremental, which a server must answer, and
the next update of any kind is the answer (`FromAdapter::Alive`). One question waits at a time. A look
within 10 s of the last answer goes on at once; a later one waits up to 3 s, and is taken after the
answer. Without one the observation says for how long (`silent_ms`) and shows the last picture; a
sleeping run's check asks on until 10 s and then counts as failed. An RDP host has nothing that it must
answer and that proves its picture (frame acks, Suppress Output and Refresh Rect promise none;
autodetect is the host's own question, and proves the connection), so nothing is asked there and
nothing is said.

> **Built** (Tight's JPEG; `crates/salsa-adapter/src/vnc/tight.rs`, `crates/salsa-edge/src/hub_link.rs`,
> `web/packages/client/src/display/jpeg.ts`):
> - **The rects** are zstd-raw, and Tight's JPEG as the server made it: SWP's `jpeg` codec (13),
>   whose header the adapter checks (SOI, then SOF0–SOF2 of 8 bits and 1 or 3 components, its
>   size the rect's) before it passes it on. `salsa frame` decodes it (`jpeg-decoder`) for V, the
>   recording's picture, stills and agents' observations; the page decodes it in its display
>   worker (`createImageBitmap`), holding the messages after it until it is drawn, in order.
> - **The primary:** a vnc `Open` asks for V by default: the gateway's AV1 is a fraction of
>   Tight's JPEG's bytes on a LAN too (measured against Apache Guacamole on a LAN, Tight's JPEG
>   was 2.3 times its bytes on a scroll, a drag and a video), and a still screen comes exact over
>   it (§7.2, "Exact"). A host that asks for passthrough (`?egress=passthrough`) gets what
>   follows. It is served V,
>   and returns to passthrough at a forced `Epoch` (the adapter's refresh) as a `full` rdp
>   primary does, but only once its V link is a LAN's: the native rung's least access-unit
>   round trip is at most 5 ms (`LAN_TRIP`). There it follows an rdp primary's rules (away lapses
>   to V, the deficit rule); there is no separate leave-the-LAN rule, since the smoothed RTT
>   counts each frame's transfer and a LAN carrying video would read as a WAN. Its single-surface
>   frames are received and presented as passthrough's are, and the page calls the egress
>   passthrough. A resume can't continue a single-surface stream: it is served V, and returns at
>   the next forced `Epoch`.
> - **JPEG is asked for** (`ToAdapter::Jpeg`: a SetEncodings with quality level 8, −24) while
>   that primary is on passthrough, visible, and no rects viewer is attached; the lossless list
>   otherwise, sent before a rects viewer's `AddViewer`. Once a session has asked, it takes a
>   JPEG rect for the rest of it (a server may send one composed before it read the lossless
>   SetEncodings); before its first ask, and always for an agent's session, a JPEG rect is
>   `target_protocol`. The dev stats say `tight.jpeg` (the JPEG rects) and `video.jpeg` (asked for),
>   and the page's `desktopStats().jpeg` counts those it decoded.

**Pacing:** FramebufferUpdateRequest is paced by bytes in flight against the browser link's
bandwidth-delay product. ContinuousUpdates/Fence is used where supported (TigerVNC/TurboVNC).

> **Built** (VNC pacing; `crates/salsa-adapter/src/vnc/mod.rs`, `crates/salsa-edge/src/hub_link.rs`):
> - **The link** is the opener's, over V, which is what crosses it: the native rung's rate control
>   (§7.2) counts the bytes sent and not yet received (`VideoReceived`), and its window is the
>   link's incoming rate over its least round trip and two frame intervals. While more is in
>   flight, for 2 s after the link showed a queue, the edge tells the adapter
>   (`ToAdapter::LinkFull`) and the adapter sends no request: exactly while the edge also holds
>   the encoder, so a picture that would be dropped is never asked of the server. A link that
>   shows no queue has no window: nothing waits. The dev stats' `pacing.link_holds` counts the
>   holds.
> - **Not paced by a link:** an agent's session (no link), a watcher's link (it holds nobody's
>   desktop), and a rects viewer's, which sends no receipts: its queue at the edge holds the
>   requests at 64 KiB, as before.
> - **ContinuousUpdates and Fence:** a person's session asks for both. With a server that has
>   them it enables continuous updates where its next incremental request would go, and the
>   server's updates come as the screen changes, with no request between them. A hold (the
>   link, a congested viewer, the recorder), a refresh and a new size's full update each end
>   them first; the server's EndOfContinuousUpdates says nothing more comes unasked, and then
>   the hold holds and the `Epoch` and the full request go as with any server. The server's
>   fence requests are answered once the updates before them are translated (BlockBefore): by
>   them TigerVNC times the target's leg, and slows to what the gateway reads. A server that
>   ends them unasked is paced by requests from then on, as one without them (x11vnc) is.

**Keyboard and resize:**
- keysyms come from `KeyboardEvent.key`;
- QEMU Extended Key Event is used only **after QEMU confirms** the pseudo-encoding;
- the LED-state pseudo-encoding (−261) keeps lock keys in sync;
- ExtendedDesktopSize is used for resize;
- under Shift, a server that names LibVNCServer (its ServerIdentity rect; x11vnc is built on it) is
  sent a Tab as ISO_Left_Tab, since it lifts Shift for a Tab; every other server gets the shifted Tab
  that RFC 6143 (7.5.4) asks for. A shortcut's letter goes as its capital to every server;
- x11vnc needs `-add_keysyms` for Unicode typing, which the readiness check covers.

**Agents:** lossless encodings only.

**Proxmox:** VMs use the API `vncwebsocket` ticket flow. LXC containers use `termproxy`, which
leads to the terminal path.

- **The target** is a WebSocket target whose URL is the guest's `vncwebsocket` with no query
  (`wss://HOST:8006/api2/json/nodes/NODE/qemu|lxc/VMID/vncwebsocket`), and whose `Authorization`
  header's vault secret is an API token. The URL is the whole marker
  (`salsa_ipc::ws::ProxmoxConsole`): the inventory, the edge and the adapter read it alike, and
  nothing else of a WebSocket target changes (its dial, its pin, its headers from the vault).
- **The kind picks the flow:** a vnc target is a VM's `vncproxy` (RFB inside the WebSocket, the
  VNC password the ticket's); an ssh target is `termproxy` (a container's console, or a VM's
  serial port), whose bytes feed the terminal engine in place of an SSH channel. That terminal
  has no SSH: no certificate, no exit status, no file transfer, and no agent's exec session. A
  container's `vncproxy` is vncterm's, whose VeNCrypt Plain sign-in without TLS the RFB client
  doesn't speak: refused.
- **Per open, by the adapter over the session's dialer** (never the page): `GET status/current`
  (a guest that isn't running fails with that as its reason, since Proxmox gives it a ticket and
  then only ends the stream; a 403 goes on), `POST vncproxy|termproxy`, then the WebSocket with
  `port` and `vncticket`. Each is a connection of its own: the dialer dials its binding's pinned
  address as often as the adapter asks.
- **Failures** carry a word the page is told (`proxmox_not_running`, `proxmox_refused`,
  `proxmox_token`: SWP §7a) and Proxmox's own words for the log and an agent.

---

## 7. `salsa-frame`, V and stills

### 7.1 `salsa-frame`

**Process:**
- One per `full`/`strict` session: re-exec'd, with its own uid, seccomp, and a cgroup with
  `cpu.max` and `memory.max`.
- **No credentials and no network.**
- Input is the adapter's validated SWP, over sealed memfds.

**Decoders:** pinned, pure-Rust codecs (ClearCodec, Planar, Progressive, RLE, RFX, NSCodec).

**H.264, needed only for a `full` session's Video profile or legacy AVC:**
- libavcodec in the sandbox, with the operator accepting the patent terms, or a hardware decoder;
- Cisco's OpenH264 binary only if it passes T8 on AVC444v2 (some versions produced artifacts);
- otherwise the session is forced onto the Text profile.

> **As built.** OpenH264 compiled from source, only in a build with the cargo feature `h264` and
> under `[rdp] h264_decoder = "openh264"` (§4). A build without the feature, which is every build
> Salsa ships, has no H.264 decoder, and its `full` rdp sessions take the Text profile.

**Memory:**
- Progressive tiles are allocated **lazily**, and their coefficients are freed after the final
  pass. FreeRDP's up-front allocation is about 35 MB per 1080p surface, 88 MB at 2880×1800 and
  136 MB at 4K. `salsa frame` keeps a tile's coefficients and signs (about 36 KB) only until
  its final pass (a whole-quality tile never holds them), and keeps its 24 KB sub-band reference, which a
  difference tile reads: about 12 MB for a 1080p surface whose every tile has taken data, against
  31 MB before (`vendor/ironrdp-graphics/SALSA.md`).
- The GFX cache mirror is 16 MB with SMALL_CACHE and 100 MB without it.
- Budgets are in T5f.

**Outputs:**
- tile hashes (64×64) for change detection;
- frames for agent observations;
- raw damaged frames for encoders;
- stills;
- checkpoints.

### 7.2 V encoders

**Placement:** never inside `salsa-frame`. That keeps `strict`'s guarantee, and keeps hostile
input away from encoder state.
- **GPU encode broker:** one per GPU and per tenant, using MIG slices where available.
  - Surfaces stay resident on the GPU and are updated from damage rects.
  - Colour conversion happens on the GPU.
  - Frame geometry is fixed by the broker.
  - Per-session memfds are sealed.
  - Surfaces are zeroed on reassignment.
  - The broker parses only its own fixed-format IPC.
- **`salsa-encode`:** a software encoder process, one per session. AV1, with libaom's real-time
  encoder and its screen-content tools.

**Encoder settings:**
- AV1 Main, 8 bit (software); H.264 High with CABAC (NVENC); no reordered frames, infinite GOP;
- low-delay CBR with a 1–2-frame VBV, and a key-frame size cap;
- a low-QP refinement pass once content goes static;
- no refinement where the access unit already shows each changed block within 48 dB (an MSE
  of 1);
- the encoder is given only what changed: the stream's reference (what its last reference access
  unit decodes to, which is the encoder's own reconstruction of it) outside the 16 × 16 blocks
  that changed since refinement last settled them, so an unchanged noisy area (a dithered
  wallpaper) isn't coded again in every access unit at the rate control's low QP
  (`salsa-encode`'s `shown.rs`); at any picture size, since no decoder runs beside the encoder;
- text nobody is typing at goes at most 15 times a second on the opener's stream, and nothing
  else is paced: `salsa encode` tells text from a video's frames by the brightness steps between
  neighbouring pixels of what changed (`salsa-encode`'s `look.rs`: text is edges close together,
  a video small steps nearly everywhere), so a video keeps the frame rate the desktop draws;
- font smoothing turned off for V-first and `strict` sessions, which reduces 4:2:0 fringes.

> **As built: the encoder.**
> - **libaom 3.15.3,** compiled from source by the `libaom-sys` crate (0.18.1; CMake, and nasm
>   on x86_64) into the `salsa` binary. The workspace forbids `unsafe`, so the calls into libaom
>   are in `vendor/salsa-aom`, outside it, which gives `salsa encode` a safe encoder
>   (`vendor/salsa-aom/SALSA.md`).
> - **Its settings** (`salsa-encode`'s `av1.rs`): real-time usage at `cpu-used` 10, screen-content
>   tuning with the palette tool on and intra block copy off, no lookahead, no dropped frames, key
>   frames only when asked. One thread for a small picture, two from 250,000 pixels, four from
>   2.5 million: for a key frame, and for any picture that codes more than 640,000 pixels. A
>   picture that codes less is coded on one thread (below). The native rung is one layer; the
>   watch rung three temporal layers (L1T3).
> - **The stream:** §4's. The codec string is `av01.0.LLM.08`, the level from the picture's size.
>   The colour is BT.709 at full range.
> - **One codec a session:** the server's first choice among those its opener's browser decodes
>   (`Open.video`: `av1`, `vp9`, `h264`; without the field, `h264` alone, an older client). A
>   server makes `av1`. A viewer that would get V and can't decode the session's codec gets
>   `rects` (lossless), or `stills` of an rdp desktop or on a live view; an rdp `Open` that asks
>   for `v` with no codec the server makes is refused `egress_unsupported` (the web client asks
>   for passthrough on rdp in desktop mode).
> - **H.264 is a cargo feature, off by default:** `cargo build -p salsa --features h264` compiles
>   OpenH264 from source (the `openh264` crate, vendored for three settings:
>   `vendor/openh264/SALSA.md`) as a second encoder in `salsa encode` and the broker's stand-in,
>   and as `salsa frame`'s H.264 decoder (§4). Such a server makes `h264` for an opener that
>   doesn't decode `av1`. `just release`, the container image, the quick-start bundle and the CI
>   release build without it.
> - **Not built:** a VP9 encoder (libvpx), for browsers that decode no AV1 (Safari on a device
>   with no hardware AV1 decoder: §8.1). The wire and the web client's probe have `vp9` already.

> **Exact: a still screen's own pixels over the video** (`salsa-edge`'s `hub_exact.rs`,
> `salsa-frame`'s `exact.rs`, the page's display worker).
> - **Why:** a video's picture of a still screen is as sharp as its codec makes it, and that is
>   not the screen. AV1 here is 4:2:0: colour at half the resolution, so thin strokes of
>   saturated colour (red or blue text on black) stay soft at any quantizer. A screen of such
>   text measured 26 dB against the target's framebuffer once settled, 11% of its pixels exact;
>   the same screen through a gateway that sends lossless images measured 52 dB and 99.9%.
> - **What the encoder says:** each access unit of a one-layer AV1 stream names what it codes
>   (`FromEncode::Frame`'s `coded`, SWP's `VideoFrame.coded`): the blocks libaom was told to
>   code and each one's neighbours, as rects, since the decoder's loop filters reach from a
>   coded block's edge into the skipped one beside it. Everywhere else it decodes to what the
>   access unit before it does, to within a level in under 1% of the samples (deblocking at a
>   few block edges; a test decodes both and compares them). And a rung
>   says when its picture is out and has nothing left to sharpen (`FromEncode::Settled`,
>   which the dev stats show).
> - **What the page does:** it draws only what a frame codes, so what its canvas shows elsewhere
>   stays; and it draws an `Exact` part, a PNG, over the video's picture at its place, after
>   every frame that came before it and before every one that came after.
> - **What the hub does:** it keeps what the native rung's viewer doesn't show exactly (what
>   was coded since it last did; everything after a key frame), and asks `salsa frame` for
>   those parts of its picture (`ToFrame::Exact`) as soon as they have been left alone for
>   700 ms (250 ms where an access unit coded 256 × 256 pixels or more in all, whatever the
>   sizes of its rects: a window uncovered, a page turned, a key frame), whatever the rest of
>   the screen does: a cursor's blink is no
>   exact part of its own, and the text beside a blinking cursor comes exact all the same. (A refinement's access
>   units don't count: the screen didn't change.) `salsa frame` answers with PNGs of the rows
>   of 64 × 64 tiles they touch, leaving out a tile of more than 1,024 colours: a
>   photograph's, which a PNG doesn't shrink and the video shows as well as a person sees. A
>   part that touches what an access unit coded since the ask is not sent, and stays stale.
>   A part of at most 256 colours is a PNG with a palette, at 1, 2, 4 or 8 bits a pixel, which
>   text is: a 512 × 64 part of small type is 7 kB so, and was 11 kB as RGB.
> - **As zstd frames, to a client that draws them** (`Hello.exact_zstd`, `Exact.zstd`; the page
>   does): a part is then a rectangle of tiles' pixels as one zstd frame, what the display
>   stream's `zstd-raw` payload is, up to 2 MiB of them. The parts of an answer are the fewest
>   rectangles of tiles that hold what is asked for: each the one that holds the most of it
>   yet, of plain tiles, at least half of them asked for (the box around a ragged ask, where
>   the box is mostly it; a tile that is still changing is asked for by none and may be in
>   one). A part of more than twice what the ask's budget has left is not sent but asked for
>   again, until the ask is sure the screen has stopped (a pace says so, or half a second
>   has passed with no picture of it): what is asked for by mistake, a video's frame of few
>   colours in a gap of its pictures on a link that queues, was one part of 60 kB in front
>   of the video on a 1 Mbit/s link, and the gap that made was taken for its end again. A page's lines
>   are the same glyphs again lines apart: a PNG's deflate looks back 32 kB, a few rows of one
>   run of tiles, and zstd over the whole part (its window is 1 MiB). What a 480 × 360 window
>   uncovered on a page of small coloured type, with the ring of blocks its video coded around
>   it, was 239 kB as PNGs of runs of tiles, two seconds of a 1 Mbit/s link; it is 70 kB as
>   one PNG and 20 kB as one zstd frame (that page's lines repeat every eight; where none
>   does, about what the PNG is). And no tile the viewer has exact already is in an answer
>   (`ToFrame::Exact`'s `have`): what is stale is rects as the access units named them, one
>   over another, and a part sent for one covered much of the next.
> - **What changed last comes first, and sooner after a pace:** what the last access units
>   coded is asked for by itself, before the rest of what is stale, and so is what the budget
>   left of it, until none is left; and whatever else moves or plays meanwhile (but a drag),
>   at half the link then. A screen that had been changing at a pace (a video: 128 × 128 pixels
>   or more, less than 250 ms apart, as `salsa frame` composed it) and then didn't has stopped
>   after twice the time between its last two changes and 30 ms, 100 ms at least, where the
>   link shows no queue: it is asked for then, not a quarter of a second on, and it is no
>   moving screen from then. On a link that queues a video's pictures come as the link lets
>   them, and the quarter of a second stands. For a second after such a stop its parts take
>   the link whole, whatever the video's last half second weighed, and the ask's budget is
>   half a second of the link, not a tenth. A video's
>   access units name its window and the blocks around it a little differently each time: a
>   wide change over what a wide change coded a moment ago is that place coded again, so the
>   whole of it has been left alone when its last picture has. And what little is stale besides what changed
>   last (no more than three times it, as the tiles they touch: the ring a video's access
>   units coded around its window) is asked for with it, not a quarter of a second after.
> - **What is drawn again as it was is no change:** `salsa frame` trims each frame's damage to
>   the 64 × 64 tiles whose hash changed (it hashes them anyway), a rect for each run of them.
>   A window that closes makes the desktop under it draw itself again, most of it as it was:
>   the stream coded all of that (a 480 × 360 window's end was an access unit of 625,000
>   pixels), and the viewer's exact pixels there were the video's again, to be sent once more.
> - **At what rate:** each ask has a budget of 100 ms of the link's rate, and the next waits
>   that long, so that an access unit never queues long behind one. The rate is the most of
>   one and a half times the rate control's target and nine tenths of what the link was seen
>   to deliver while it queued (`RateControl::delivered`): on a 1 Mbit/s link the target sat
>   at 0.4–0.5 Mbit/s once an open's first second had cut it, and a still screen sends nothing
>   that would grow it back. No part is asked for while the video's own access units take a
>   quarter of that rate or more (something plays) And while the screen moves at all (64 kbit/s
>   of new content or more: a drag, a scroll), none is asked for: a window dragged about
>   uncovers the same places again and again, a scroll's video codes a ring of blocks around
>   what scrolls in every access unit, and a part for each of those was a third more bytes
>   than a drag's video and half as many again as a scroll's.
> - **No refinement first:** the encoder is told that its viewer takes the parts
>   (`ToEncode::Exact`), and then refines nothing by itself. Refined first, a screen of text
>   took two or three seconds of a 1 Mbit/s link (about 110 kB), and the parts then covered
>   every byte of it: it was exact five or six seconds after it stopped changing, and with a
>   cursor blinking beside it (each blink started the refinement afresh) often not at all.
>   Now the parts start 700 ms after the change and a screen of text (about 200 kB) is exact
>   in about three seconds there. Once nothing more is to be asked for, the hub says what the
>   viewer has exact and the encoder refines the rest (`ToEncode::Sharpen`): a photograph's
>   tiles. Where something keeps changing (the cursor), it says so 2 s after the change. The
>   cost: until its parts come, a still screen shows the quantizer its last content was coded
>   at, not a refinement's; and a photograph begins to sharpen 700 ms after it stops changing,
>   not 100 ms.
> - **A small change goes as it is** (`salsa-frame`'s `direct.rs`): a key's glyph, a caret that
>   moved, a tooltip. Left to the video it was two pictures of one change, an access unit and,
>   700 ms on, the exact part over it: a person typing was sent half as many bytes again as
>   through a gateway that sends lossless images, and read soft letters meanwhile. While the
>   viewer takes exact parts (`ToFrame::Direct`), `salsa frame` sends such a frame's own rects
>   as PNGs at the frame's end (`FromFrame::Direct`, before its `Done`), the hub passes them
>   on at once, and `salsa encode` is told with the picture that it needn't code them
>   (`FrameToEncode::Quiet`). Small: at most 8 rects of 128 × 128 pixels together and 4 kB of
>   PNG. Of a still screen: the last frame that went to the video ended 150 ms ago or more,
>   and no picture waits for the encoder. And not a run of them: 8 such frames within half a
>   second, or 8 kB of them within one, are something that plays (a spinner), and the video's.
>   A caret's blink is neither, and goes as it is too: two parts of a hundred bytes in 1.2 s,
>   where it was two access units, their refinement, and the page's receipts of them.
>   - **The encoder's reference doesn't show such a change**, and a viewer draws what an
>     access unit says it codes: so the encoder keeps those blocks (quiet ones, `shown.rs`),
>     and an access unit whose coded parts would cover one codes it too (the change is then
>     the video's there, and comes exact again as anything the video codes does). A key
>     frame codes everything, and a viewer that no longer takes parts has them coded at once.
>   - **Order:** the page draws parts and frames as they come. An access unit made of an older
>     picture than a part, which codes over it, reaches the hub after the part (the encoder
>     was coding as the frame ended): the hub knows each part's display frame and each access
>     unit's, and asks for that place again at once.
> - **Who gets it:** the one viewer on the native rung, over V, whose client says it takes them
>   (`Hello.exact`), while its page is visible and the stream's picture is the surface's size.
>   Watchers (the layered watch rung, whose encoder isn't told what to code), NVENC's and an
>   `h264` build's H.264 streams, and the recording get the video alone.

> **Why AV1: measurements.** Encoders were compared on synthetic desktop scenes at 1280 × 800,
> at real-time settings, against OpenH264 (Constrained Baseline, as Salsa configured it).
>
> | | libaom AV1 | OpenH264 |
> |---|---|---|
> | Bits for the same PSNR: text (typing, scrolling a terminal or a document) | 9–13% | 100% |
> | Bits for the same PSNR: window drags, video | about 50% | 100% |
> | A scroll at a fixed 500 kbit/s | 51.7 dB | 31.9 dB |
> | A key frame at 1280 × 800, one core | about 30 ms (20 on two threads, 16 on four) | 13 ms |
> | Later access units | 1–3 ms | |
> | `salsa encode` resident, 1280 × 800 native | 62 MB | 46 MB |
>
> **libaom's speed follows the picture's kind** (`vendor/salsa-aom`'s `Encoder::speed`): 10 for
> a key frame, 9 for every other picture. From speed 10 libaom's real-time encoder ends its
> search of a block's modes at the first that its model says needs no residual, and codes the
> block with none (`nonrd_aggressive_skip`, which nothing but the speed sets): a moving
> picture's superblock was then shown as the picture before had it where two of its blocks had
> swapped black and white, in about one access unit in a hundred of a video with a clock in it
> (a test's 240 pictures: two; the benchmark's motion scene: 2 to 27 of 181). At speed 9 a
> scroll's access unit costs what it did (3.3 kB and 5.7 ms against 3.2 kB and 5.5 ms, on a
> 1024 × 768 desktop at 800 kbit/s), but a key frame is three times the bytes in twice the time
> (136 kB against 41 kB at QP 25: the screen-content settings of speed 10 are what make it
> small), so key frames stay at 10. Two things follow from speed 9: libaom codes nothing for a
> refinement under about 12 QPs finer than a coarse picture (the model's least step, 9
> before), and it takes a picture's skipped blocks out of the active map it keeps, so the map
> is given again before every picture.
> | 1080p, native and watch | 178 MB | 155 MB |
> | 4K, native and watch | 422 MB | 231 MB |
>
> **libaom's threads follow what a picture codes** (`salsa-encode`'s `inter_threads`,
> `vendor/salsa-aom`'s `Encoder::set_threads`). libaom readies every one of its threads for
> every picture, whatever the picture has to code, and a desktop's pictures code little: a
> dragged window's about 90,000 pixels of a 1280 × 800 screen (the blocks its damage touches).
> On two threads a typed key's access unit took 1.0 ms of a core where one thread takes 0.5,
> a dragged window's 3.0 ms for 2.4, a scrolled terminal's 5.2 ms for 4.4, and was made
> 0.2 ms sooner at most. So a picture that isn't a key frame and codes at most 640,000 pixels
> is coded on one thread: `salsa encode` took 12.7 % of a core while a window was dragged in
> a VNC desktop, and takes 8.2 %. A key frame (30 ms on one thread, 20 on two) and a picture
> that codes more keep the picture's threads; libaom takes the change from one picture to the
> next with no key frame.
>
> **What a picture costs beside its coding** (measured on the benchmark's drag, a picture of
> 38 rects and 40,000 pixels thirty times a second):
> - `salsa encode` reads the rows its damage crosses from the memfd once, whole (a read's own
>   cost is that of copying a few kB, and a row of 1280 pixels is 5 kB): read a rect at a time,
>   the rows two rects share were read twice. And it rounds each sample without `round`, which x86-64
>   before SSE4.1 has no instruction for: a call into libm for every sample there.
> - `salsa frame` hashes the tiles the damage touches with four hashers side by side (0.6 µs a
>   tile, 2.3 µs with one), and writes the rows the damage crosses into the memfd whole: 560
>   rows, 2.9 MB and 0.36 ms a picture, the largest thing it does for one.
> - The adapter's writer and its recorder take what came in a moment together (1 ms and 2 ms)
>   while a frame is being drawn, and aren't woken by each message: an RDP host that sends a
>   tile a PDU sends 3,700 a second. The two threads took 2.2 % of a core between them while a
>   window was dragged, and take 1.2 %.
>
> - **Decode:** 0.7–2.2 ms a frame in Chromium's software decoder. Chromium and Firefox decode
>   AV1, VP9 and VP8; Playwright's Firefox build has no H.264. Safari decodes AV1 only where the
>   device has a hardware AV1 decoder.
> - **The build:** libaom adds about 6.4 MB to the `salsa` binary and about 68 s to a clean build.
> - **Passed over as the first codec:** VP9 with libvpx, which every current browser decodes,
>   and which is less efficient on screen content than AV1 with its palette tool: it is the
>   planned fallback. VP8 has no screen-content tools. SVT-AV1 and rav1e have no real-time
>   screen-content mode comparable to libaom's at these latencies.

**Rungs:**
- **`native`:** a primary on V always gets its **own** encoder.
- **`watch`:** shared, up to 1080p and 30 fps, with L1T2/L1T3 temporal layers. Layers are dropped
  per viewer at egress, and droppable layers ride per-frame QUIC streams on WebTransport.

**Joins:**
- at most one join key frame per rung every 2 s;
- the joiner sees an immediate still from `salsa-frame` while it waits;
- intra refresh can't serve joins, because a WebCodecs decoder starts only at a key frame.

> **As built: the watch rungs.**
> - **Two rungs in one `salsa encode`:** `native` (the opener's own, 3840 × 2160 box, every
>   picture, one layer) and `watch` (1920 × 1080 box by whole factors, at most 30 access units a
>   second, 15 at `half_rate`). Frame numbers count both rungs.
> - **L1T3:** three temporal layers on `salsa encode`'s watch rung, by libaom's SVC settings
>   (NVENC's stays at two until a GPU shows its third). Each access unit's layer, and whether any
>   later one refers to it, are named by `salsa encode` (`FromEncode::Frame`'s `layer` and
>   `droppable`): the edge parses no access unit to drop one. The top layer is droppable. A
>   watcher queued 128 KiB misses the middle layer too, and every upper-layer access unit after
>   it until the base layer's next, which refers to none of them; only a base-layer one at
>   256 KiB makes it `behind`. An AV1 decoder misses nothing it refers to, and decodes what is
>   left as the whole stream. (An H.264 stream, NVENC's or an `h264` build's, writes its
>   droppable layer with `nal_ref_idc` 0, and its decoder takes the gaps in `frame_num`, which
>   the SPS allows.)
> - **Drops before the queue:** a watcher's droppable access units are skipped while its queue
>   is at 64 KiB or more; any other skipped access unit makes it `behind` until it drains, then it
>   rejoins with a still and a key frame. No watcher holds the watch rung. Per-frame QUIC streams
>   came later (below), and so did a watcher's drops from its own link.
> - **The 2 s rule spares a rung let go:** a rung that no slot received since its last key frame
>   (every slot on it left or went `away`) asks its next one at once, since nobody else has its
>   stream (watchers, one after another, expect the hold to lift with a key frame).
>   Joins can then come faster than the stills' pace (one request per 500 ms), so a joiner owed
>   a masking still while the pace holds the next request back gets the kept one at once, at
>   most about 500 ms old. (But for an agent's live view after a person's hand-back,
>   which gets none asked for by then, and waits for the next.)
> - **The budget's units:** a rung costs max(1, ⌈w · h · fps / (640 · 360 · 30)⌉) for its
>   picture; the edge keeps `[budget] desktops` and `encode_units` for its own node until the node
>   agent. Watch rungs step down (`full`, `half_rate`, `off`) before anything is
>   refused, and a native rung is never degraded.

**Rate control:**
- delay-based;
- on WebTransport, driven by server-side QUIC RTT and queue signals;
- on WSS, driven by client-reported arrival-time gradients, because delayed ACKs distort server
  RTT;
- under constraint: drop encoder input first, then fps, then resolution.

> **As built: V's rate control** (`crates/salsa-edge/src/hub_rate.rs`).
> - **One signal on both transports:** the page sends `VideoReceived{frame, at_us}` (SWP feedback
>   type 6) as each access unit arrives, with the time on its own clock. The edge's rate control
>   reads the native rung's slot's: each arrival less when the hub queued the access unit (the
>   clocks' offset taken away by the least of 10 s) is its delay. Arrival times on the page's
>   clock are the design's WSS signal, free of delayed TCP acks and of the way back, and they
>   serve WebTransport as well, so the two are paced alike. Over WebTransport quinn's own signals
>   check them (below).
> - **The controller:** a smoothed queue delay over 40 ms and growing cuts the target to 0.85 ×
>   the rate that arrived over the last 500 ms (at most once per 300 ms), or to 0.85 × what the
>   link showed it carries when that is more (an access unit that waited `q` in the queue crossed
>   with everything sent the viewer in the `w` ≤ 500 ms before it, exact parts too, so the link
>   carried those bytes in `w + q`: after a still screen the arriving rate is a trickle, and a
>   key frame or an uncovered window would cut a 1 Mbit/s link's target to the least); under 15 ms it grows 25%
>   a second, to at most 1.5 × that rate × the encoder's pace (30 over the pictures a second the
>   edge sent, 1 to 2: with no input `salsa encode` sends 15 a second of text, so half its target);
>   150 kbit/s to 16 Mbit/s. `salsa encode` hears it as
>   `ToEncode::Rate` when it moved 5%, takes at most the bitrate rule's (8 Mbit/s per 1080p of picture, from 1 to 16), and retargets as it goes,
>   with no key frame (libaom's `aom_codec_enc_config_set`; NVENC's reconfigure).
> - **Encoder input dropped first:** for 2 s after an overuse the bytes in flight (sent, not yet
>   received) stay within the arriving rate × (the least round trip + 66 ms; the least of 10 s,
>   kept while the smoothed queue delay is over 40 ms, since no round trip measures the path's
>   own until the queue drains), and the hub holds
>   the native rung while they don't, as it does over 64 KiB of its own queue. The hold ends
>   when they drain or the 2 s pass, the hub waking for the second. The delays lag a bloated
>   buffer by the queue they measure; the bytes in flight don't.
> - **Then fewer pictures, then a smaller one** (`salsa-encode`'s `constraint.rs`): `salsa encode` steps the native rung, since only it knows
>   what the edge's rate buys the picture (its CBR's QP). While the rate is under the bitrate rule's
>   for the full picture, the content access units' QP over the last 3 s (weighed by the pixels
>   each coded, the first at least 2.7 s old, at least 8 of them) at 44 or more takes the next
>   step: every picture, then at most 15 a second (text's pace already), then 15 of a picture
>   fitted into half the full one's box (a quarter of the pixels; a new stream, its `Config` and
>   a key frame, which the edge and the page take as a resize's; the bitrate rule, and so the
>   constraint, stay the full picture's). Each step waits 3 s. Back one step when the window's
>   QP plus the model's cost of it (6 × log2 of the pictures a second gained, 12 for the
>   pixels) is at most 40; a step back taken down again within 6 s doubles the next one's wait,
>   to 24 s. A rate at the rule or over it, or none, is every picture of the full picture at
>   once. A still screen is shown whole: a halved picture goes back to the whole one 400 ms
>   after the last content access unit of more than 128 × 128 pixels (a typed key and a
>   cursor's blink are none), keeping its pictures a second. A still screen gave the window
>   nothing to judge, so text shown at half its size stayed so for as long as nothing moved
>   (17.9 dB against the target's screen on a 1 Mbit/s link, where the whole picture comes
>   exact). Passed over: a step at 10 a second: `desktop.cbr.links`'s page,
>   back every 2 s, then saw under its 8 a second, and half the pixels gain twice what a third
>   fewer pictures do. The encoder is still made for 30 a second. The steps' numbers
>   were measured with OpenH264, before AV1: on the CBR's test desktop
>   (dense text over a noisy wallpaper, 1024 × 768) scrolling at 300 kbit/s the QP was 51 at 30
>   and 15 a second (a scroll further apart costs more), and 42.8 halved; at 2.5 Mbit/s the full
>   picture came back, a step at a time. The stats: `video.encode.rungs.native.constraint`.
> - **WebTransport's own signals** (`hub_rate.rs`'s `QuicPath`): a busy main thread
>   stamps arrivals late with no queue on the link. Over WebTransport the edge reads quinn's
>   smoothed RTT, congestion window and congestion events every 250 ms (where it sizes the send
>   window), and an overuse counts only when the path shows it too: the RTT over its least of
>   10 s by a quarter of the smoothed queue delay, or a congestion event within 1 s; or when the
>   smoothed queue delay has been over 40 ms for 1 s (a page that reads slower than the stream
>   queues it in its own receive buffer, which QUIC acks as it comes; a stall's seeming queue
>   drains within a few hundred ms of its end, and the arrivals' spread can't tell the two
>   apart). One it doesn't show is the page's clock: no cut (`video.rungs.native.rate.page_late`),
>   but the window still holds what is in flight over the link's rate, as on WSS: a stall's late
>   arrivals come all at once and empty it at once, and a slow reader's queue at open stays as
>   short as on WSS (without the hold it grew for the second before the queue
>   counted, ~9 s at 300 kbit/s, and took ~26 s to drain). A watcher's link reads its own the same way. WSS has
>   no such check.
> - **Per-frame QUIC streams** (WebTransport only): over
>   WebTransport a watcher's droppable access unit, sent while its queue is under 64 KiB, goes on
>   a unidirectional stream of its own (`ConnEvent::Droppable`, `swp.rs`'s `frame_writer`), below
>   channel 17's stream in priority, as a `VideoFrame` whose `after` names the frame channel 17's
>   stream carried to the slot last. The connection resets it, with what QUIC hadn't sent of it,
>   once another channel-17 message for the slot comes or it has waited the watch rung's frame
>   interval; its bytes leave the queue then, or when QUIC took them all. So a droppable access
>   unit the link can't carry in time no longer delays the reference one behind it. The client
>   decodes it right after the frame it names or drops it, so order needs nothing between the two
>   streams. WSS keeps one stream: its droppable access units go in order, dropped only before the
>   queue. Passed over: a datagram per access unit (1,000 bytes at most: a frame is many, and
>   their loss isn't the edge's to decide), and a frame stream for every access unit (a reference
>   one can't be dropped, so it would gain nothing and lose channel 17's order).
> - **A watcher's drops from its link** (`hub_rate.rs`'s `WatchLink`): each watcher's `VideoReceived`s feed a rate control of its own,
>   whose target is what its link has shown it carries, weighed against the watch rung's rates by
>   layer over the last second. An overuse takes its top layer away (more, if the cut target
>   covers fewer) when the link spread the access units' arrivals out 5% or more over their
>   sending (a page's stall, or a path's passing delay, makes them late, not spread, and costs
>   nothing), and counts again only once the queue it measured has drained; one more layer
>   comes back once the target covers it, 2 s after the last step down, a step that doesn't hold
>   2 s doubling that wait to at most 16 s. The base delay is each layer's own, since the base
>   layer's large access units would always look queued behind the top layer's. A watcher's link
>   never lowers the shared rung's bitrate, which stays the frame budget's: one slow watcher
>   would lower every other's picture. The edge's queue (64 KiB and on) still drops for a page
>   that sends no `VideoReceived`, or a link that falls faster than this follows.
> - **A viewer that shows its pictures late** (`VideoLate`, SWP §6e; `salsa_ipc::encode::pace`):
>   the rate control above reads when an access unit arrived, which says nothing of a page whose
>   decoder can't keep up (AV1 decoded in software on a machine with two busy cores). The
>   display worker compares each frame's arrival (the net worker's stamp) with when it drew it;
>   once every frame for 200 ms was drawn 50 ms or more after it arrived, the page says so, and
>   again each 200 ms while it lasts. Each one the edge counts (the native rung's slot's, its
>   page visible, 150 ms or more after the last) widens the least time between the rung's access
>   units by a quarter, from 33.3 ms to 100 at most, and `salsa encode` narrows it back by a
>   tenth a second until it is gone. Every access unit is still the newest picture, so what the
>   page can't show is never made, sent or decoded, where it was shown in order, each older than
>   the last. A stall of a moment costs nothing: what queued is drawn at once after it. Measured
>   on the benchmark's video with the whole benchmark held to 0.45 of a core over two (a cgroup
>   quota: the machine it was built on has cores to spare): the page drew frames a median 25 to
>   60 ms after they arrived, and the pace moved between 37 and 59 ms. What it doesn't see: a
>   compositor that shows fewer frames than the worker draws, and anything before the page (the
>   picture's way through `salsa frame` and `salsa encode` was 60 to 80 ms at the median there,
>   and the transport's queue under 10).
> - **The encoder's CBR** (`salsa-encode`'s `cbr.rs`):
>   `salsa encode` picks every access unit's QP and libaom codes it at that quantizer
>   (`AV1E_SET_QUANTIZER_ONE_PASS`, live, no key frame); libaom's own rate control is not used.
>   The CBR holds the stream to the edge's rate while that is under the bitrate rule's, and to the
>   rule's rate otherwise. QPs are counted on H.264's scale, 0 to 51, on which the quantizer's
>   step doubles every 6, and mapped to the nearest of libaom's 64 quantizers (`av1.rs`), so the
>   models, the constraint's thresholds and the stats read the same whatever the codec. The VBV
>   is two intervals at the rate: a content access unit targets an interval less half of what is
>   queued on such a link (with a credit of an interval, so the stream makes its rate on
>   average), and a key frame a quarter second of it, coded again over 1.5 times that. Each
>   kind's bytes come from a model learnt from the last ones: `k × pixels × 2^(-QP/6)`, a content
>   access unit's pixels the damage's, the first after a refinement costed as a key frame; a
>   content QP falls at most 3 a frame. libaom's bytes fall far less with the QP on text than the
>   model says (a 1280 × 800 desktop's key frame: 57 kB at QP 25, 42 at 38, 27 at 50), so the
>   first guesses are a middling QP's and the model learns from the first key frame. Dropping the
>   encoder's input stays the window's, above: it reads the real link, where the edge's rate is
>   an estimate under it.
> - **Refinement of a still screen:** a refinement waits for the queue to drain. libaom codes
>   nothing for a small QP step: a picture coded again a few QPs finer is skipped whole (what the
>   coarser quantizer left is under the finer one's threshold), and only from about 9 QPs finer
>   is it coded. A step that long of a whole picture is more than a slow link's refinement may
>   take (a 1024 × 768 desktop's from QP 26 to 18: 89 kB). So a one-layer stream is sharpened a
>   band at a time: each refinement codes as many of the changed 16 × 16 blocks as 100 ms of the
>   link pays for, straight at the finest QP (12 at the rule's rate, 18 under it), and libaom is
>   told through its active map to code those blocks and skip the rest; a band coded is settled.
>   An access unit for new content likewise codes only the blocks that changed. A layered stream
>   (the watch rung) uses no active map, since which blocks an access unit must code depends on
>   which earlier one it refers to: its refinements are the whole picture's, 9 to 18 QPs finer
>   at a time, with a model of the form `k × pixels × (2^(-QP/6) - 2^(-shown/6))`.
> - **A drag is coded a step coarser, and what is dropped is refined:** while the controller
>   holds a pointer button down (`ToEncode::Pressed`, which the edge sends when that changes),
>   a picture that moves (its fourth access unit with new content in a row, each within 200 ms
>   of the one before, and on) is coded one refinement step over the finest QP (QP 24 where a
>   still screen's change is 12), never finer. A dragged window's text was coded near lossless
>   30 times a second, which nobody reads while it moves: at the coarser step its access units
>   are about half the bytes. One step and no less, because of libaom's threshold above: a
>   picture coded four QPs over was never refined back. When the button comes up the picture is
>   refined as any that stopped is: blocks that already decode within 48 dB need nothing (text
>   does, at either QP), and the rest are coded at the finest QP, 100 ms after the drag's last
>   access unit, in one refinement where the rule's rate holds (a viewer that takes exact parts
>   gets those instead, as after any motion). Nothing else is coded coarser: text scrolling and
>   a video have no button held, a click's change is the first of its run, and a link whose
>   CBR picks a coarser QP keeps it. And while a button is held, the hub asks for no exact
>   parts until the screen has been left alone for a second: an RDP desktop's dragged window
>   comes in bursts, and each pause was long enough for the whole window's place to be asked
>   for, made and sent as PNGs (150 to 300 kbit/s beside the video's 180). A controller whose
>   connection goes takes its button with it.
> - **A moving screen is asked for no exact parts,** and it moves while it changed by
>   128 × 128 pixels or more twice within 250 ms: as an access unit coded it, or as `salsa
>   frame` composed it, which it does for every frame whatever the link let the video send
>   (on a 1 Mbit/s link a part of 25 kB is a quarter of a second, the access units behind it
>   came four a second, and by their bytes alone that was a still screen). A spinner or a
>   clock, however often it ticks, is no moving screen: the text beside it comes exact.
> - **In a build with the `h264` feature,** an H.264 stream keeps the scheme OpenH264 was given:
>   its own rate control picks the QPs at the bitrate rule's rate, and under it the CBR does
>   (OpenH264's key frames stop at QP 40, and a frame's QP moves at most 4 from the last, which
>   can't hold an access unit to a slow link), keeping the encoder until a key frame's new one;
>   a still picture is refined whole, one to four QPs at a time, which OpenH264 codes.
> - **WSS's delivery** follows the same rate (`transport.md` §3): chunks of the native rung's target × 2 ms, the socket's unsent bytes at
>   × 5 ms, and channels 0–15 ahead of the video.

**Measurement:** presentation can be measured in the field only where MediaStreamTrackGenerator
(Chrome, main thread) or VideoTrackGenerator (Safari 18+, workers) feeds a `<video>` with rVFC.
Firefox can't measure it.

> **As built: the GPU encode broker.**
> - **One broker per GPU** (`salsa broker`), started by the supervisor when the config has
>   `[gpu]`, encoding people's desktops (`Spawn.gpu`) up to `[gpu] sessions`; agents' desktops,
>   the overflow, a missing GPU or driver, and every desktop after the broker dies keep their own
>   `salsa encode`.
> - **The codec:** NVENC makes H.264 (NVENC's AV1 is future work), so with `[gpu] backend =
>   "nvenc"` the broker takes a person's desktop only when its opener's browser decodes H.264
>   (`Open.video`); any other keeps its own `salsa encode`, which makes AV1. The software
>   stand-in (`--dev` only) makes what `salsa encode` would, AV1 with libaom, as BT.601 at
>   limited range, which is NVENC's colour. Each attached session is served as `salsa encode` serves one, from the same
>   `Stream` logic (a backend seam in `salsa-encode`), on a thread of its own.
> - **Surfaces:** fixed classes (1280 × 800 to 3840 × 2400, landscape and portrait), the rung's
>   picture in NVENC's ABGR layout (`salsa frame`'s RGBA bytes), in device memory, registered with
>   the rung's NVENC session; a free list of at most 4 per class; zeroed whenever taken from a free
>   list. Updates copy each damaged rect's rows from the sealed memfd (`pread`; the mean of each
>   block on a scaled rung, on the CPU). The device memory comes from `cuMemAlloc`: NVENC refuses
>   to register `cuMemAllocAsync`'s pools, which cudarc uses where the device has them (the L4).
> - **The colour:** NVENC converts ABGR on the GPU as BT.601 at limited range; the broker's VUI
>   says matrix 6 and limited range, and V's `VideoConfig` gains `color` (`bt601-limited`), which
>   the page's decoders honour. A kernel of Salsa's own for BT.709 at full range would need
>   `unsafe` to launch (not built yet, and only if a cost shows). The L4 confirmed it: `salsa gpu
>   check`'s patches decode within 0.9 of their source as BT.601 at limited range. (`salsa gpu
>   check` decodes NVENC's H.264 only in a build with the `h264` feature. Without it, its
>   `colour` check reports the VUI and says the picture was not decoded, and its `layers` check
>   doesn't decode the base layer. The stand-in's AV1 is decoded in every build.)
> - **NVENC's settings:** H.264 High, CABAC, the preset (`p1` by default, S9's), ultra-low-latency
>   tuning, no B-frames, an infinite GOP, CBR at the bitrate rule's rate with a one-frame VBV and the
>   QP floor, the SPS and PPS before each IDR, one slice, no AUD or SEI; two temporal layers on the
>   watch rung where the GPU has temporal SVC. A level change reconfigures the bitrate with an IDR;
>   the QP floor's rebuild makes a new session.
> - **No `unsafe` in Salsa's crates:** NVENC through a vendored `moq-nvenc` with six safe entry
>   points (`vendor/moq-nvenc/SALSA.md`), cudarc for the CUDA driver; both load the driver at run
>   time.
> - **The sandbox:** the adapter's profile, plus, for NVENC, read on the directories that hold the
>   driver's libraries (the targets' directories of a `driver_dir` of symlinks: on Ubuntu, all of
>   `/usr/lib/x86_64-linux-gnu`) and the three glibc stubs they name, read, write and device
>   ioctls on the NVIDIA device nodes, `/proc/driver/nvidia` and the
>   broker's own `/proc/self/maps`; `connect`, and a `clone` that starts a process, return ENOSYS;
>   and `socket` is `AF_UNIX` only, with `bind` and `listen` allowed, for the abstract socket the
>   driver listens on in the broker's own network namespace.
> - **The budget:** a broker session takes a `[budget] desktops` place; its rungs count no
>   `encode_units`.
> - **Not in it:** `salsa frame`'s H.264 decoder on the GPU (NVDEC) or with libavcodec; one
>   broker per tenant on MIG slices (Phase 2); several GPUs per server, and the broker's
>   measured capacity in the frame budget (the node agent's). A broker that dies is started
>   again with the display processes (§3, "Built").

### 7.3 Transitions

> **Built: the stream's config ahead of its first picture** (`salsa-encode`'s `stream.rs`,
> `salsa-edge`'s `hub_video.rs`). `salsa encode` makes its encoder at the session's `Geometry`,
> before the target has drawn anything, and that encoder's first (dropped) access unit names
> the stream's codec. So its `Config` goes then, not with the first access unit, and the hub
> passes the `VideoConfig` on at once to an opener that waits for its first key frame (none to a
> slot that is owed a still, or while a sign-in is undecided: a page takes no video of a
> session it hasn't heard opened). The page makes its decoder and gives its canvas the
> stream's size while the target draws and the key frame is encoded; the key frame then goes
> alone. Measured on a LAN, a page's first picture was on its screen 35 to 40 ms after its
> worker drew it, the canvas's first size among what that waited for.
>
> **Built: a vnc desktop's canvas at the size it had last time** (the client's
> `surface-memory.ts`, `desktop-session.ts`, the display worker's `size`). A canvas that
> changes size is laid out, painted and committed by the page's thread before anything drawn
> on it shows: the browser's headless compositor took 50 to 70 ms from the size's change to the
> first frame that showed a picture on it, however early that picture was drawn (one drawn
> 12 ms after the `VideoConfig` showed no sooner than one drawn 25 ms after it). A vnc
> desktop's size is its server's, which the page learns at the `VideoConfig`. So the page
> remembers the size each target's desktop had (`salsa.surfaces` in its `localStorage`: the
> last 32 targets, each a width and a height, written when a surface comes), and at `open()`
> the 2D canvas and its CSS box take the remembered one, while the page's thread is making the
> session's view anyway. A picture then shows two frames after it is drawn, as any later one
> does. A desktop whose size changed since costs what having none did: the canvas takes the
> true size at the `VideoConfig`, as before. An rdp desktop's size is the page's own request,
> and a joined session's has no target to remember it by: neither is remembered.
>
> **Built: a passthrough desktop's canvas at the size its open asks for** (`desktop-session.ts`'s
> `postOpen`, the view's `sizeAhead`, the display worker's `size` with `gl`). An rdp desktop's
> pictures come on the WebGL canvas, which was shown and sized at the first layout: with the
> first picture, since the open is held until the host has drawn. The page showed a frame or
> more of an empty box, and the picture 45 to 55 ms after it was drawn. The size is the page's
> own request, so the WebGL canvas is shown at it as the `Open` is posted, a host's sign-in
> ahead of the picture. A host that gives another size, or an egress that draws on the 2D
> canvas, costs what it did.
>
> **Built: a vnc desktop's first picture as its target sent it** (`salsa-edge`'s
> `hub_first.rs`, SWP's `Screen`, `salsa-codecs`' `screen`, the display worker). The opener's
> first picture was its stream's key frame: of the first frame the adapter translated,
> `salsa frame` composed it and wrote it to the picture memfd (5.5 ms for a 1280 × 800 desktop
> on the reference machine), `salsa encode` took and converted it (4.4 ms) and encoded the key
> frame (17.6 ms), and the page decoded and drew it (9 ms): 37 ms from the adapter's frame to
> the page's draw, all of it processors' time, and several times that on a slow machine. The
> hub now keeps the session's first frame as it passes to `salsa frame` (its zstd-raw tiles,
> read for their places and never for their pixels), and once the frame is whole sends them
> to the opener as one `Screen` on channel 17, ahead of the stream's `VideoConfig` where the
> encoder hasn't said it yet (its `Config` came 10 to 18 ms after the frame was whole). The display
> worker's WASM makes the surface of them (each tile one zstd frame, which states its size:
> 5 to 7 ms for that desktop) and puts it on the canvas; the key frame follows and is drawn
> over it. A `Screen` is 67 kB for that desktop where its key frame is 16 kB, so it goes only
> where bytes cost nothing:
> - **To** the opener of a person's vnc session, over V, whose page says it takes one
>   (`Hello.screen`) and whose link was a LAN's at its `Open` (`LAN_HANDSHAKE`: a round trip of
>   12 ms or less, measured as an rdp opener's near link is, below). On a link with a round trip to pay for, 51 kB more is a flight more, which
>   costs what the encoder's time does or more; there the key frame is the first picture.
> - **Of** the session's first epoch's first frame, when it is zstd-raw tiles alone on its one
>   surface, their areas the surface's, in at most 256 KiB and 4,096 tiles (more would
>   stand in the opener's queue past the backpressure mark when the key frame came). A frame with a copy,
>   a JPEG or a payload in parts, one that covers less, or one after a second `Epoch`, is not
>   sent: the key frame is the first picture, as before.
> - **When:** the moment the frame is whole, whether the stream's `VideoConfig` has gone or
>   not (a `Screen` says its surface's size, and the page needs no decoder for it), and never
>   once the key frame went, nor while a sign-in is undecided.
> - **The page** draws it only before the stream's first frame, on a page that is seen, once
>   the WASM codecs are loaded (one that comes before them waits for them, or for the first
>   frame); anything else, and tiles that are not exactly the surface's pixels, draw nothing
>   and break no rule. It counts as the session's first picture (`ready`)
>   and in `desktopStats().screens`, not in `frames`; no `Presented` or `VideoReceived` answers
>   it.
>
> **Built: V from the open on a link that isn't near** (`salsa-edge`'s `hub.rs`, `far_link`).
> Passthrough relays the host's stream as the host makes it. Over a long round trip a link that
> can't carry it queues it, and the deficit rule below takes 3 s to see that: measured beside
> Apache Guacamole on a 5 Mbit/s link with 150 ms of round trip, the picture shown was 1.5 s old
> and froze for 2.4 s; on 1 Mbit/s with 250 ms it was 5.6 s old. So a `full` rdp session's opener
> that asks for passthrough is served V when its link isn't near, and returns to passthrough (the
> V → passthrough rules below) only once its V link is a LAN's (`LAN_TRIP`, as a vnc opener's
> that asked for passthrough).
> - **A near link, at the open:** the connection came from the gateway's own machine, or a round
>   trip the gateway measured on it took 33 ms or less (`NEAR_TRIP`, a frame's interval at 30
>   frames a second): its TLS handshake's on WSS (from the `ClientHello`'s arrival to the
>   handshake's end, `accept_tls`), quinn's smoothed round trip of its path on WebTransport. (A
>   LAN's, for a vnc opener's `Screen` above, is the same measure within 12 ms,
>   `LAN_HANDSHAKE`, or a `Challenge` answered within it where the `Challenge` followed its
>   `Hello`. A client that asks for its `Challenge` ahead of `Hello` sends `Hello`, `Proof` and
>   `Open` in one flight, and answers the `Challenge` when it has its ticket: no round trip of
>   SWP's own is left to time.) A link nothing was measured on (a WSS connection whose TLS
>   another ended) is taken for none.
> - **Why a frame's interval:** the pacer acks the host's frames by the page's `Received`s
>   (§3). With the round trip inside a frame's interval, each frame is answered for before the
>   host's next is due, and the host is held to the link frame by frame; past it, frames are
>   under way that nothing has answered for.
> - **What the bound was 12 ms for, and why it moved:** V was the lighter choice on any link
>   that wasn't a LAN's while passthrough cost what it did. Since the adapter drops a tile that
>   draws what its rect shows and a batch's payloads go in one `Packed`, it isn't: on a link of
>   20 ms and 50 Mbit/s, the same build serving an rdp desktop each way (xrdp, 1280 × 800; V
>   first, passthrough second), text scrolling was 216 and 98 kbit/s down and 7.9 % and 4.8 % of
>   a core for the gateway; a 480 × 360 video in a window 1,626 and 637 kbit/s, 26 % and 11 %,
>   and 32 % and 23 % of a core for the browser; a window dragged 251 and 500 kbit/s, 19 % and
>   11 %; the motion's picture 51 and 42 ms old, a key's picture 47 and 45 ms. A dragged window
>   is the one workload whose bytes passthrough doubles (the host sends what it uncovers
>   exact, where V sends it soft and sharpens it after), and they are within what Apache
>   Guacamole sends for it (540).
> - **A near link that is narrow** keeps what a near link has: on 20 ms and 2 Mbit/s the same
>   motion was 25 frames a second and 38 ms old over passthrough, a key's picture 41 ms. Its
>   first picture is the host's first frame, about 100 kB, which that link carries in 0.4 s
>   (682 ms to the first picture, where 50 Mbit/s took 339). A host whose stream the link
>   can't carry (a film across the whole screen) goes to V by the deficit rule.
> - **Not:** a `lean` session (it has no `salsa frame` to make a video from), an opener whose
>   browser decodes none of the server's video, and a near link, where the host's own codecs
>   are exact always and cost the gateway half of what its encoder does.
> - **A tls target's held `Opened`** (§2, the sign-in a host's picture tells): no rung starts
>   until the open goes on. A page takes no video of a session it hasn't heard opened, and over
>   WSS it ended the connection on the first access unit.

- **Passthrough → V:**
  - **Triggers:**
    - a bandwidth deficit that lasts ≥ 3 s **after** ack shaping;
    - a client-mode change;
    - the tab being hidden for more than 60 s.
  - **What happens:**
    - V starts with a key frame from the current state;
    - the adapter keeps logging the primary's passthrough commands in its replay buffer
      (min(1 MB, 30 s)).
- **V → passthrough:**
  - **Within the replay bound:** the client fast-forward-decodes the log and switches **without an
    `Epoch`**.
  - **Otherwise:** at the next natural `Epoch`, or a budgeted forced one. A natural `Epoch` is one
    caused by the server, a lease hand-over or a profile change. A forced one is scheduled at an
    idle moment. Both stay within the byte and time budget in PLAN §5.1.
- **Hysteresis:** the link must be healthy for 30 s.
- **After an `Epoch`:** the client holds the last composite until the repaint covers the output.
- **Lease hand-over** (agent→human or human→human) is a V→passthrough transition.

> **As built: the return to passthrough.**
> - **Who returns:** only a `full` session's opener whose page asked for passthrough, at an
>   `Epoch`. Watchers stay on V, as PLAN §5.1 says.
> - **No fast-forward return yet.** A lapsed primary's buffer is dropped. The fast-forward
>   return comes later, with the degraded-link transition and the primary's own encoder.
> - **Forced `Epoch`s and idle:** a forced one waits for a moment with no input for 1 s, or 10 s at
>   most.
> - **The 5% rule spares the first forced `Epoch` of an hour.** Without that, a quiet session, whose
>   hour holds less than 20 repaints, could never come back. The time rule still allows one per
>   10 minutes.
> - **`salsa-frame` trails a visible passthrough primary by up to 1 s.** Past that it paces the acks
>   again, instead of detaching. Detaching under pressure comes later, with the frame
>   budget.
> - **Revisiting:** the budget can be revisited with S1's and S2's workday traces, once they are
>   taken (open question 4).

> **Findings on real hosts: `Epoch`s on Windows.**
> - **Windows doesn't reset in-channel on a re-advertise,** at any version tested. Server 2016
>   doesn't answer one. Server 2019, 2022 and 2025 confirm it (in 48–236 ms) and send no
>   `ResetGraphics`, then go on drawing as if both sides had reset their codec state: ClearCodec's
>   V-bar storage no longer matches, and the session draws wrongly or ends (`display`).
> - **GNOME Remote Desktop resets in-channel only when asked as Video** (`AVC420`/`AVC444` flags on).
>   Asked as Text, the profile a forced `Epoch` re-advertises in a Text session, it refuses the
>   client's confirm on the reactivation and ends the session (`protocol`). The patched
>   shadow server resets for either. So `"in-channel"` would end GNOME's Text sessions (the
>   default profile) at their first forced `Epoch`; its probe prints `epoch: no answer`.
> - **So forced `Epoch`s are off by default** (`[rdp] epochs = "off"`): the hub never re-advertises,
>   and a `full` primary sent to V comes back to passthrough only at an `Epoch` the host makes
>   itself (a new capabilities confirm, then a `ResetGraphics`), or stays on V. No Windows Server
>   makes one: a Display Control resize changes the layout and starts no `Epoch`, so on Windows the
>   primary stays on V for the rest of the session. An admin turns
>   `"in-channel"` on for hosts whose `salsa rdp probe --epoch` prints `epoch: reset in-channel`.
> - **The way back on Windows** is an ARC reconnect (below).

> **Built: ARC reconnects.** A target whose
> `salsa rdp probe --epoch` found that a re-advertise asked as the session's profile doesn't reset
> in-channel (every Windows Server; the plain shadow server) makes its `Epoch`s by
> ARC (`RdpEpochs::Reconnect`, `OpenRdp.reconnect`): everything that waited for an in-channel
> reset (a returning primary's forced `Epoch`, a lean session's promotion for a joiner, a lean
> primary's own `Epoch`s and its Video profile by `full`'s rule, a display restart, a detached
> `salsa frame`) takes it there too. At a `NewEpoch` the adapter ends its connection as a client's
> disconnect does (the controller's keys released, a Disconnect Provider Ultimatum), dials again
> through the dialer (a redirected session, its session host), connects with the pin checked again
> and the session's login, which it keeps for this (the one exception to holding no credential, zeroized at the
> session's end), and puts the host's Auto-Reconnect Cookie (its latest Save Session Info's) in the
> Client Info PDU, the verifier its HMAC over 32 zeros (TLS's client random). The new connection's
> graphics pipeline is a re-opened one: its confirm starts the `Epoch` (`reset`) and answers the
> `NewEpoch`, which the hub waits 30 s for (a re-advertise's 10). The edge's events wait for the
> new connection; the controller's input meanwhile is dropped. A Video session keeps its login too,
> for the non-IDR fallback. A host that gave no cookie is reconnected by the login alone (the
> shadow server gives none); a reconnect that fails ends the session with its code. The dev stats:
> `gfx.reconnects`, `video.epochs.mode` `reconnect`. A target never probed with `--epoch` is still
> `off`.

> **Classes per target, from stored readiness data.** `salsa rdp probe` stores what it found
> of a target's host (for the address probed): whether a Video probe found AVC allowed and H.264
> sent, and whether an `--epoch` re-advertise reset in-channel, asked as Text and as Video. A
> person's session reads it at its open: Video for a `full` passthrough opener whose browser decodes
> H.264, on a server with a decoder (`[rdp] h264_decoder`, in a build with the `h264` feature: §4),
> when the host allows AVC and either sent H.264 or the client's `Open.scale` is 200 or
> more (PLAN §5.2's DPR); forced `Epoch`s when the host reset as the session's profile. A target's
> class (`full` or `lean`) is a setting of its own. `[rdp] class`, `profile` and `epochs` are gone.

> **Promotion for a joiner, and demotion.** A lean session admits a joiner
> when its host makes an `Epoch` when asked, in-channel or by ARC (its target's stored readiness,
> as for forced `Epoch`s), no `NewEpoch` of the session was refused, and `salsa frame` can draw its
> stream: a Video session on a server with no H.264 decoder (§4) admits none, refused `lean_session`. The first joiner takes a place in the frame budget (none
> left: the join is refused `at_capacity`), and the supervisor starts the session's display
> processes (`SpawnDisplay`); the hub then asks the adapter for an `Epoch`, and `salsa frame` gets
> the display stream from it. The joiner is a V viewer as any, owed a still of `salsa frame`'s first
> picture when that comes before its key frame. The opener stays on passthrough with a lean
> primary's rules (replay bound, no lapse), its acks also held to `salsa frame` once it trails by a
> second. 10 s after the last joiner left (the hold-down), the joiners' slots go and the display
> processes stop (`KillDisplay`), with no `Epoch`. A host never asked for an `Epoch`, or that refused
> one, keeps refusing joins, saying why. Not built: stills for a joiner while the budget has none.

> **Lean instead of `at_capacity`.** The policy is the server's, `[budget]
> lean_launch` (default true), not each target's: it is admission, which the budget's table
> holds. With no place left on any node, a person's rdp open served passthrough whose sessions
> don't need `salsa frame` (not a `tls` target's, nor a host stored as legacy) opens lean: its
> adapter alone, no place taken. It is promoted for a joiner as a lean target's session is, taking
> a place if one has freed, else the join is refused `at_capacity`. Its dev stats'
> `promotion.launched` is `at_capacity`. An agent's open, a V or vnc one, and any with
> `lean_launch = false` are refused as before (`retry_after` being the agent's `rate_limited`).

> **A lean primary back at an `Epoch` of its own.** Where its host
> makes an `Epoch` (as for a joiner's promotion: in-channel, or by ARC), a lean primary whose page lost its picture
> (`Lost`), or whose resume can't continue, starts its passthrough stream again at an `Epoch` the
> hub asks the adapter for: a new replay buffer and pacer, the `Epoch` as message 1 (the page counts
> from the first `Epoch` after its `Lost` too), and nothing of the stream to the page before it,
> whose frames are acked as they come. Detached past the replay bound, such a primary lapses as a
> `full` one does: its buffer goes, and the target stays suppressed until the resume. A refused or
> unanswered `NewEpoch` ends the session `display_lost`; elsewhere a lost picture still ends it so,
> and a resume that can't continue is refused `lean_session`, where its host was never asked for an
> `Epoch`; where it doesn't reset, the `Epoch` is an ARC reconnect's. A lean session
> takes the Video profile by `full`'s rule, but that it needs no decoder on the server (the browser
> decodes the host's H.264, and the gateway none of it), where its host's probe also asked for an `Epoch` as Video: back from away (its
> page closed its H.264 decoders), its stream goes on, numbered as before, from an `Epoch` it asks
> for. A promoted lean session's opener takes the same way back.

> **A `full` primary to V on a weak link, and back.** The deficit
> after ack shaping is the share of the last 3 s its link held the acks: a frame the transport took
> overdue (its `Received` later than `min_rtt` and two frame intervals), or the link over its window
> (below), while the host has a frame the pacer hasn't let go; a decode backlog isn't the link's.
> Shaping holds the host until each frame arrives, so a link far short of the host's stream is clear for a
> moment at each `Received`: a deficit that must last 3 s without a break never does. Short for 80%
> of 3 s, while the primary is attached, visible and pacing, it goes to V as a lapsed one does (its
> buffer dropped, the native rung from a still and a key frame). Its link is then healthy while V's
> rate control shows no queue and its target is at or over the display stream's demand (the host's
> channel-16 bits a second over the last 5 s): a link that carries V but not the host's stream would
> fall short again. 30 s of that and the opener returns at the next `Epoch`, natural or forced
> within its budget where its host resets in-channel. The hub looks at the link at each event and,
> while it isn't healthy, every second: a still screen sends nothing, and the rate control's hold
> and the demand's window end by time alone. The dev stats: `video.primary.short_ms`,
> `video.degraded` (`count`, `last_ms` in `video.epochs`' times, `demand_kbps`, and while on V for
> its link `since_ms`, `healthy_ms` and `health`).
> Not built yet: the fast-forward return within the replay bound.
>
> **A page that answers late isn't a short link, where the transport can say so.** The window is
> the delivery rate × `min_rtt`, and on a loopback, or after a tiny frame that found the link empty,
> that is less than one message (6 to 350 bytes in recorded runs): any frame on its way then reads as
> a link over its window. On a busy machine a frame is on its way most of the time, so a viewer that
> got all 50 frames a second read as short for 93% of 3 s. The two transports differ here
> (`Transport::holds`):
> - **WebTransport:** a link over its window is short only while QUIC shows something held on it:
>   quinn's smoothed RTT is over its least by half a frame interval (at least 8 ms), or it had a
>   congestion event within 1 s. The browser's network process acknowledges packets however busy
>   the page is, and the edge has QUIC in its own process, so it can read this.
> - **WSS:** the transport says nothing. TCP is in the kernel, whose word (the bytes the other end
>   hasn't acknowledged) takes a call that safe Rust doesn't have, and Salsa's code has no `unsafe`.
>   What safe code can see of the socket doesn't tell the two apart: the bytes it hasn't sent were 0
>   to 2% of the time above zero on links that carried 9 to 37 of a host's 50 frames a second, where
>   the host waits for its acks; and a ping is answered where `Received` is, by the page's net worker.
>
> On both, a frame of the last 2 s that crossed at twice what the link delivers, from the hub's
> reading it to its `Received`, shows that the link carries the stream (`Primary::carries`), and the
> window doesn't count. A page's lateness makes that time longer, never shorter, so a short link has
> no such frame. In a simulation of 288 short links and pages up to 0, 30 and 56 ms late it missed
> the same 0, 2 and 1 of them as the verdict without it.
>
> A frame overdue counts on both, whoever holds it: V serves a page that far behind better. Passed
> over: the verdict without the window, which missed 179 of 288 simulated short links, some at 10 of
> the host's 50 frames a second; and room for a frame or two in it, which either isn't enough on a
> busy machine or misses short links too.
>
> Live, TigerVNC's JPEG of a video (50 updates a second, about 10 Mbit/s) to the probe for up to
> 20 s, over netem links, with the probe's process stopped part of the time, or on 2 CPUs with busy
> processes; the machine's load 3 to 10 on 7 CPUs. The most the link was short of any 3 s (at 80% it
> goes to V):
>
> | | WebTransport | WSS |
> |---|---|---|
> | Links of 1, 3, 7, 9 and 12 Mbit/s, and of 5 with 10 ms each way | V within 5 s | V within 3 s |
> | A link of 20 Mbit/s | 69% | 72% |
> | A page that keeps up, idle | 0% | 0% |
> | The same on 2 CPUs with 4 busy processes, and with 10 | 0% | 0% |
> | Stopped 50 ms of every 100 | 0% | 6% |
> | Stopped 300 ms of every 600 | 42% | 41% |
>
> The log line of such a move says what the link was short by (`overdue_ms`, `untaken_ms`,
> `window_ms`), with the round trips and the window: `window_ms` alone, with a window of a few bytes,
> is a page that kept up.

> **A lease hand-over is V → passthrough.** On an agent's
> rdp desktop, the person who holds the lease is its full primary, as a person's opener is: over V
> on the native rung, and back to passthrough at an `Epoch` if their page asked for it. A page in
> desktop mode asks for passthrough when it joins, as an rdp `Open` does; the gateway serves every
> joiner V, and only a holder returns. A take-over (agent → person, or person → person) moves the
> new holder from the watch rung to the native one, from a still and a key frame; once that is
> sent, the hand-over's `Epoch` is forced where the target's stored readiness says its host resets
> in-channel as Text (an agent's profile), at an idle moment. It is a natural
> `Epoch` in §7.3's sense: the forced `Epoch`s' time and bytes rules don't hold it back, so a second
> take-over within ten minutes comes to passthrough too; it counts as forced for the rules after it.
> The one who held the lease before, or who hands it back, is a watcher again: a passthrough slot
> goes to V at once (`continue_over_v`), on the watch rung. The holder's own returns (back from
> away, or from a weak link) are under the budget as an opener's are, and a holder on passthrough
> resumes within the replay bound as one does, its role the lease's. Where the host doesn't reset
> in-channel (every Windows Server), the hand-over's `Epoch` is an ARC reconnect's. A vnc agent desktop's
> holder stays on the watch rung, as before.

### 7.4 Stills

JPEG/WebP snapshots from `salsa-frame` at ≤ 2 fps, for thumbnails, dashboards, the lite viewer
without WebCodecs, and join masking. They replace a separate thumbnail encoder.

> **As built: stills.**
> - **JPEG only:** no pure-Rust crate encodes lossy WebP. `salsa frame` makes a baseline JPEG
>   (4:2:0, quality 75, with its own pure-Rust encoder, inside its sandbox) of the whole picture
>   fitted into 1280 × 720, at most 2 MiB, at most one in flight and two a second, and only when
>   the picture changed. (Two more cases, on an unchanged picture: one for an agent's
>   live view after a person's hand-back, and one for a slot owed a masking still that the kept
>   one can't serve.)
> - **On channel 17, not 5:** a `Still` (video type 3) rides the video channel's own WebTransport
>   stream, in order with the frames around it; channels 0–15 share the main stream, where a large
>   JPEG would hold up control and cursor messages. A still ends the client's video stream until
>   the next `VideoConfig`.
> - **Who gets them:** a joiner while it waits for its key frame (`join`), a watcher rejoining
>   after falling behind (`behind`), a `?egress=stills` watcher (`stills`), and a watch rung's
>   watchers while the frame budget has it off (`budget`). (An agent's live view too,
>   as a joiner, also at a person's hand-back, or as a `stills` slot where the browser has no
>   `VideoDecoder`; none while a person holds the lease.)

### 7.5 Checkpoints and audit track (recording side)

- **Display checkpoints:** zstd-compressed surface snapshots, deduplicated by tile hash. Used for
  visual seek and thumbnails. They are **not** decoder restart points.
- **Audit track:** for `full`/`strict` sessions, by policy. A low-fps video stream (2–5 fps) with a
  key frame every 60 s, encoded from `salsa-frame`. It gives auditors seekable MP4.
- **Forensic replay** uses the raw source recording, decoded from the last `Epoch` in a sandboxed
  batch worker. That is slow seek by design.

> **Display checkpoints: built, on by default.** `[recording] checkpoints`
> asks each full desktop's `salsa frame` for them (`ToFrame::Checkpoints`, `salsa_frame::checkpoint`):
> on a 1 s grid, a checkpoint when the picture changed and 5 s passed since the last; a key (every
> tile) at the first, at a new size and at least each minute, else a delta of the tiles whose phase
> 43 hash changed since the last. Each distinct tile (same hash, same pixels) is one zstd blob of its
> RGBA, named by every tile that is it; a checkpoint over a record is split into parts. The edge
> records each part as a `checkpoint` record (kind 37, `salsa_rec::checkpoint`). The edge's
> `recording_checkpoint` serves the records that draw the newest at or before a time (its key's and
> each delta's after it), and the forensic player draws one at once on a seek, over the desktop,
> until the records from the `Epoch` before the target have drawn the exact picture; the app's seek
> bar shows one under the pointer. The player's display worker reads and draws each, off the page's
> thread, with the zstd decoder it has for the display stream: the page carries none. The edge keeps what it verified of a recording (`records.rs`'s
> `Indexed`), so a seek's records request verifies only what a live recording added and reads only
> the segments it sends. Measured on a 7-core arm64 VM (debug build): a VNC terminal desktop, 19
> checkpoints in 100 s, 280 KB (2 keys), 0.5 ms each (p95 2.2 ms) to make.

> **The audit track: built, off by default.** `[recording] audit_track =
> true` asks each full desktop's `salsa frame` for the track (`ToFrame::Audit`). It samples its own
> picture on a half-second grid with the encoder `salsa replay` uses (AV1, `salsa encode`'s libaom,
> a quarter of the bitrate rule), sending a picture only when it changed and a key frame each
> minute, fitted into 1920 × 1080; the edge records each sample as an `audit` record (kind 36), so it is sealed, chained
> and anchored with the raw stream. `recording_video` and `salsa recording export --format mp4`
> mux the track at once when it is whole (sized within 5 s of the first `FrameEnd`, once; no gap
> over 70 s; no lost records; not stopped), and replay the raw stream otherwise. Lean sessions have
> no `salsa frame` and record none.
> - **Its codec:** the MP4's sample entry is `av01` with an `av1C`, and its brand `av01`. The
>   track's size record names the codec in a fifth byte (1 is AV1); a record of four bytes is
>   H.264's, as every recording made before AV1 has it. Such a track, `avc1` in the MP4, still
>   exports and plays: muxing decodes nothing.
> - **Its cost, measured while the track was H.264, with OpenH264** (S7, a 7-core arm64 VM, 1080p office content with a V viewer): salsa frame's CPU 1.6 % of
>   a core (0.1 % without), its PSS plus memfd 48.8 MB (about 20 MB without), the track 86 kbit/s
>   (`office_audit`). On a Progressive session the same encoder took salsa frame from 52 MB to 81 MB,
>   past T5f's 60 MB: an OpenH264 encoder at 1080p is about 30 MB wherever it runs, and libaom's
>   holds more (§7.2's measurements). So the policy
>   is off by default; making it small enough to be on (a smaller box, or the encoder in `salsa
>   encode`, whose PSS has room for one) is open.

---

## 8. Browser renderer

### 8.1 Client modes

| Mode | Needs | Gets |
|---|---|---|
| desktop | WebGL2, WebCodecs, WASM | passthrough or V |
| basic | WebCodecs with an AV1 decoder; WebGL2 or Canvas2D | V only. Canvas2D `drawImage(VideoFrame)` is capped at 1080p30 without a GPU. VDI admins can be pointed at the temporary `EnableUnsafeSwiftShader` policy |
| lite | JS only: no WASM, no workers | V via WebCodecs on the main thread, or stills via `createImageBitmap`. For MCP Apps iframes and embeds |

> **As built.** The lite mode is the MCP Apps live view: one HTML
> file with its script and styles inline, over WSS only (`/swp/live`, `client_mode` `lite`), V
> decoded by a `VideoDecoder` on the iframe's main thread, and stills (`stills` egress) where
> `VideoDecoder` is missing.

> **V needs an AV1 decoder.** The web client probes `VideoDecoder.isConfigSupported` for AV1
> (`av01`), VP9 and H.264, and names what it decodes in `Open.video` (§7.2). Chromium and Firefox
> decode AV1 in software and in hardware. Safari decodes AV1 only where the device has a hardware
> AV1 decoder: Apple's M3 and later, iPhone 15 Pro and later. A VP9 fallback is planned and not
> built; the server makes no VP9 yet. Until it is, a browser without AV1 gets `rects` for a vnc
> desktop (lossless, more bytes on a busy screen) and passthrough for an rdp one in desktop mode;
> as a watcher of an rdp desktop it gets stills. A server built with the `h264` feature serves
> such an opener H.264.

### 8.2 Threads

- **Main thread:** UI and input (`pointerrawupdate` where it works).
- **Net worker:** transport and SWP.
- **Display worker:**
  - WebCodecs, WASM codecs and the compositor;
  - CSP `connect-src 'none'`;
  - receives its WASM as a compiled `WebAssembly.Module` by postMessage;
  - decodes Progressive tiles across a small worker pool, passing transferables, since there is no
    SharedArrayBuffer.

### 8.3 Presenters

- **Default:** a worker OffscreenCanvas with one blit per completed `FrameEnd`.
- **Safari:** blits at FrameEnd without rAF gating. rAF in a WebKit worker is a free-running timer.
- **Software WebGL:** passthrough is composed with WebGL2, except in a browser that renders WebGL
  in software (SwiftShader, llvmpipe, WARP: a VM or a remote desktop with no GPU, a headless
  browser). There every GL pass is CPU work in the browser's GPU process and each present copies
  the whole canvas, so a 2D compositor draws it instead: the same surfaces, cache and output as
  bytes in the display worker, the same whole-pixel operations (its output equals `salsa frame`'s
  byte for byte, as the WebGL2 one's does), and one `putImageData` of what changed at each
  `FrameEnd`. The display worker chooses at its start, before the canvas has a context: the 2D
  one when the renderer's name (`WEBGL_debug_renderer_info`, or `RENDERER` where that is hidden)
  is a software rasterizer's, or when the browser gives no WebGL2 context with
  `failIfMajorPerformanceCaveat`; the WebGL2 one otherwise, and always on a GPU. Desktop mode
  still needs WebGL2 itself. `salsa.compose` (`gl` or `2d`) in the page's `localStorage` names
  one whatever the browser's WebGL is, for tests and for comparing the two on one machine.
- **V, drawn in software:** a decoded frame's coded rects are drawn with `drawImage` from a
  `VideoFrame` that is their box alone (`visibleRect` over the same pixels; `video.ts`,
  `codedBox`), where that is under half the picture. A browser with no GPU converts all of the
  frame it is handed to RGB before it draws any of it: for a 480 × 360 video in a window on a
  1280 × 800 desktop that was a megapixel thirty times a second, and most of the display
  worker's time (a Chrome trace: 135 of its 160 ms a second inside the draw). With the box the
  worker takes 4.4 % of a core for that video where it took 12.0 %.
- **Chrome/Windows candidate (S2):** the worker composites and calls `transferToImageBitmap()`.
  The main thread draws onto a `desynchronized` 2D canvas. `desynchronized` has no effect on an
  OffscreenCanvas in any engine.

### 8.4 Lifecycle

**Hidden tab:**
- hidden viewers **never** shape acks;
- the client keeps its decoders open for up to 60 s;
- the gateway buffers within the replay bound. In `lean` it then pauses acks, so the source waits
  (§3). In `full` the source keeps flowing for `salsa-frame`;
- on return within the window, the client fast-forwards. In `full`, if the bound was exceeded,
  the viewer goes to V and returns to passthrough at the next `Epoch`.

> **As built.** A hidden page keeps receiving and decoding for its
> 60 s grace, and presents nothing. The gateway doesn't buffer it. Hidden viewers still never pace
> a `full` session's acks; a `lean` session's hidden primary paces by what it decodes. The reason:
> the replay bound holds about 0.2 s of a busy 1080p desktop, so buffering would send nearly every
> `full` primary that switched tabs to V until the next `Epoch`. Past the grace the page goes
> *away*, as below. Its passthrough state is WebAssembly and WebGL, which Chromium doesn't
> reclaim, so a `lean` session repaints into it after SuppressOutput, with no `Epoch`. The M2 interop
> matrix left this as it is: it had no workday traces, and none are taken yet.

**Hidden longer than 60 s:**
- the client closes its decoders, which pre-empts Chromium's 90 s reclamation;
- `full` sessions move that viewer to V on return;
- `lean` sessions send SuppressOutput, and the gateway emits an `Epoch` on return.

**Other events:**
- `QuotaExceededError` ("codec reclaimed") is handled like the long-hidden case.
- iOS suspension is treated as a resync, not a resume.
- WebGL context loss is handled, and Safari is polled with `isContextLost()` because it lacks the
  event.

### 8.5 Budgets

- **WebGL contexts:** one per tab. Chromium force-loses the oldest after 16, or after 4 off the
  main thread. Multi-session dashboards use stills on 2D canvases.
- **Memory:** budgeted per device class, including Progressive state, on which iOS is
  conservative.
- **Pixels:** remote resolution is capped by the codec's level limits (H.264's Level 5.2 is
  4096×2304; V's AV1 pictures are fitted into 3840 × 2160, §7.2) and by host encode cost. Anything larger is scaled on the client.

---

## 9. Cursor, resize, multi-monitor

**Cursor:**
- Rendered with CSS `cursor: url()` and `image-set` for HiDPI.
- The compositor draws it instead for shapes larger than 32×32 DIP, XOR cursors, and pointer
  lock.
- V and stills viewers get the cursor shape and position over the cursor channel.

> **The drawn cursor's choice.** The page draws it, not the display worker: an overlay over the
> desktop's canvas on the main thread, moved with the pointer's own events, as the watched
> pointer is. An XOR cursor's inverted pixels (SWP's transparent white) are white on a
> second canvas blended `mix-blend-mode: difference`, so the browser's compositor inverts the
> desktop's pixels under them, whichever presenter drew those. Drawing it in the worker would
> need a present for every motion in each of three presenters, and a message to the worker for
> each, for a cursor no closer to the pointer. A viewer's page, which draws no cursor of its own,
> shows the default arrow for a shape CSS can't show.

**Resize:** via DISP (§2.4). From a new size to its first picture the page still shows the picture before,
in its box, and a click goes to the pixel seen under it; one aimed at a place a smaller desktop no
longer has isn't sent.

**Multi-monitor:**
- Phase 2: one spanning canvas.
- Phase 3: Window Management API multi-window with WebGPU, which shares one device across windows.

---

## 10. Audio

**Output:**
- **AAC-LC passthrough** to `AudioDecoder` where Windows offers it (Server 2025 lossy DVC; to be verified
  on a real host).
- **Otherwise Opus** in 20 ms frames with RED redundancy, in datagrams of 1000 bytes or less.
- **`strict`:** Opus only.

**Playback and timing:**
- An AudioWorklet runs an adaptive jitter buffer, deeper on WSS.
- Wave Confirm PDUs are timed from the browser's real playout (`outputLatency`).

**Microphone (Phase 2):** `getUserMedia` → `AudioEncoder` (Opus) → AUDIN.
