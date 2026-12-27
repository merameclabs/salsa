# Design: transport and SWP

Part of Salsa's design (`../PLAN.md` §6, D5).

## 1. Channels

| Channel | Direction | Delivery | Notes |
|---|---|---|---|
| control | ↔ | reliable | Handshake, caps, layout, stats, resume |
| input | client→server | Keys and buttons reliable; motion on datagrams, latest wins | Every button event carries x, y and seq. Motion older than the last button is dropped. Events are coalesced over IPC. Human input is MACed end to end in Phase 2 (`security.md`) |
| feedback | client→server | reliable | Decode backlog, submit times and arrival times. Drives ack shaping and V rate control |
| display/{output} | server→client | reliable, ordered | Passthrough SWP commands |
| video/{rung} | server→client | Reliable, ordered per frame-group. Droppable temporal layers on per-frame QUIC streams | V |
| stills | server→client | reliable, latest wins | |
| cursor | server→client | reliable, latest wins | |
| audio | ↔ | Datagrams ≤ 1000 B on WebTransport; reliable on WSS | AAC passthrough, or Opus 20 ms + RED |
| terminal | ↔ | reliable | Diffs paced by backpressure (`terminal.md`) |
| clipboard, file/{id} | ↔ | reliable; uploads gated by the app | Chrome has no WebTransport `sendOrder`, and WebSocketStream is Chrome-only |

**Framing:** `varint channel | u8 flags | varint len | payload`.

**Reference implementation:** `salsa-proto`, a Rust crate. The browser speaks SWP in TypeScript
(`web/packages/client/src/swp/`), held to the crate by shared golden vectors. It is
TLV-extensible and capability-negotiated.

**IPC versioning:** IPC between processes is versioned, so new edges work with old adapters. A
CVE policy can still force-cycle old ones (`security.md` §11).

## 2. WebTransport

**Reliability:**
- Connect with `requireUnreliable: true` and assert `reliability === "supports-unreliable"`.
  Without it, Safari 26.4 silently falls back to WebTransport over HTTP/2, which the edge doesn't
  serve: it serves the app over HTTP/2 (ALPN `h2`, so that a browser's tabs share one
  connection), but offers no extended CONNECT (RFC 8441), so a WebSocket or a WebTransport
  session never rides it (a WebSocket takes an HTTP/1.1 connection of its own).
- Otherwise use WSS.
- No browser other than Safari supports WebTransport over HTTP/2 today. The edge will add H2 only
  once browsers ship it; that is a Phase 2+ item.

**Datagrams:**
- A writer shim uses `createWritable()` on Safari and `.writable` on Chrome.
- Payloads stay at 1000 bytes or less, because Safari hard-codes 1024.

**Self-signed homelab:** `serverCertificateHashes`.
- **Support:** Chrome 100+ (requires ECDSA), Firefox 125+, Safari 26.4 (requires
  `allowPooling: false`).
- **Certificates:** valid for 14 days or less, auto-rotated, with hashes delivered in the ticket
  response.

**quinn tuning:**
- `send_window` = rate × (SRTT + 10 ms). It counts both in-flight and unsent bytes, so smaller
  values cap throughput. Drop decisions are based on **unsent** bytes. It is sized every 250 ms
  while the connection sends; one that sent no more than its heartbeat in two looks running is
  left alone until it is handed a bulk or frame stream's bytes, and looked at every 2 s for its
  round trip.
- The first round trip is taken to be 100 ms until one is measured (quinn's own is 333 ms): the
  handshake's retransmission timer is three times it, and only that timer sends the edge's first
  flight again when the link loses it (a browser's repeated Initial is acknowledged, no more). At
  quinn's own, such a handshake stood a second (`crates/salsa-edge/src/quic.rs`, `INITIAL_RTT`).
- The edge's HTTP/3 SETTINGS go with its handshake flight (0.5-RTT), written once the
  ClientHello is whole: a browser's ClientHello is two datagrams, and a stream opened on a
  connection that has read only the first waits until the handshake is over, a round trip later
  (`quic.rs`, `connection`). A session is ready two round trips after its first packet.
- Small datagram buffers.
- Stateless-reset and token keys are derived from a node secret, so they survive edge restarts.
- A 1 s application heartbeat.

**Congestion control:** Cubic with pacing, from an initial window of 32,000 bytes (quinn's own
is 12,000): a desktop's first picture is larger than ten packets, and an opener on a long link
otherwise waits a round trip or more for the rest of it. On a slow link with a short queue the
larger start costs one overrun (`crates/salsa-edge/src/quic.rs`, `INITIAL_WINDOW`, has what was
measured). BBRv3, with app-limited ProbeRTT exemptions, is
compared in S3. quinn's BBR is experimental BBRv1.

## 3. WSS

- **Scheduler:** strict priority plus weighted fair queueing across channels. Channels 0–15
  (control, input, feedback, terminal, cursor, clipboard, audio) go first, in their order, as on
  WebTransport's main stream; the bulk channels (16 up: display, video, files) share the rest by
  deficit round robin, display and video at four times a file's weight. An attachment's bulk
  messages go before what follows its end (its `Closed`). `crates/salsa-edge/src/wss.rs`.
- **Rate scaling:**
  - chunk ≈ rate × 2 ms, bounded to 1–16 KB;
  - `TCP_NOTSENT_LOWAT` ≈ rate × 5 ms, with a 4 KB minimum, set as the rate moves on a handle to
    the connection's own socket (a duplicate of its fd, kept from the accept loop).
  - The rate is the native rung's target (§7.2 of `display-and-media.md`), or a passthrough
    primary's link's capacity; with neither, 16 Mbit/s (4 KB chunks, 10 KB unsent).
- **Congestion control:** Cubic on the server's browser-facing sockets.
- **V rate control** uses arrival-time gradients reported by the client, because delayed ACKs
  inflate server-side RTT on single-segment frames.
- **Transport choice:** the client starts WebTransport first and WSS 250 ms later. Salsa's app
  remembers, for an hour, an edge whose WebTransport didn't carry the last connection it raced
  from this browser (it failed, or WSS was ready first), and meanwhile offers that edge's sessions
  no WebTransport, so WSS connects at once: on a network that drops UDP, the race's 250 ms are paid
  once an hour, not by every connection. A race WebTransport wins forgets the edge.
- **A lost race is checked.** One lost packet of WebTransport's handshake loses a race too, where
  UDP gets through: on a link that loses 2 % of its packets each way, about one open in six. An
  hour of WSS alone is then the worse transport for that very link, with no race to cover a lost
  SYN (a second, and three for two). So as the app remembers a loss, the page dials the edge's
  WebTransport once more by itself, pinned to the ticket's hashes, and one that connects within
  3 s forgets the loss just written. It sends nothing and is closed as it connects. Where UDP is
  dropped it never connects and the loss stands. WebKit, which the client never races, is never
  checked (`web/app/src/workspace/transport-memory.ts`).
- **Connected ahead of the ticket:** a session's connection is made while its launch and ticket
  are asked, where the app knows how the ticket's connection will be made: WSS alone to an edge
  whose WebTransport is remembered lost, else the race, with WebTransport pinned to the
  certificate hashes the edge's last ticket offered this browser. Nothing is sent on it before
  the ticket comes, and it carries the ticket only if the ticket names the same URL and the same
  hashes; otherwise it is closed unused and the ticket's own connection is made. A browser's
  first session at an edge knows no hash, and connects once it has its ticket.
- **Switching:** there is no proactive mid-session switching. The exception is planned
  maintenance, which uses server-initiated make-before-break (`reliability-and-scale.md` §1).

## 4. Handshake and tickets

1. **Ticket hand-off.**
   - The ticket is PASETO v4.public, single-use, valid for 60 s or less, and audience-bound to the
     edge and session.
   - It travels from control to the viewer by a defined hand-off: a one-time code redeemed by the
     viewer origin over POST. It is never put in a URL.
   - The viewer sends it in the **first frame**.
2. **Proof of possession.** The edge sends a nonce, and the client signs (nonce, ticket hash, edge
   id, transport) with its key. The nonce is the connection's own, made by the edge. A client may
   ask for it ahead of its `Hello` (`?challenge=early`): the edge then sends it as the connection
   stands, and the `Hello`, the proof and the attachment go in one flight, a round trip sooner.
   The proof is the same one, over the same input:
   - browsers use a non-extractable WebCrypto key, with DBSC for the control-plane session where
     available (Chrome 146+ on Windows);
   - API clients use DPoP or mTLS.
3. **Capabilities.** The client reports:
   - decoder probes (`prefer-hardware`, real dimensions);
   - its client mode, layout, DPR, keyboard and audio support;
   - whether it is cross-origin isolated.

## 5. Resume

**Proof and authorization:**
- Resume requires a fresh PoP signature.
- It is authorized **locally**, against the node agent's authorization lease and the signed
  revocation heartbeat, while the heartbeat is fresher than T (5 min). Control re-checks it
  asynchronously.
- Resuming from a **new network** requires a synchronous check with control.
- With several nodes, "control" is the store and a node's link to it, and a resume that reaches
  another node is carried to the session's node (`reliability-and-scale.md`, "Several nodes" and
  §2).

**What gets replayed:**
- passthrough viewers: a replay buffer of min(1 MB, 30 s) per viewer; anything older needs an
  `Epoch`, or V in `full`;
- V viewers: no buffer, because they resume with an IDR (rate-limited);
- terminals: no buffer, because they resume from the last diff sequence number the client acked.

**Resync storms** after an edge restart go through the node's resync token bucket. It counts
**bytes** as well as events, so V IDRs are included.
