# Design: transport and SWP

How a browser's session reaches a Salsa node: the wire protocol (SWP), its two transports
(WebTransport and WSS), the handshake that opens a session, and how a session resumes.
[The architecture](../PLAN.md) says where this sits; `crates/salsa-proto/README.md` is the
protocol's reference. [§6](#6-designed-not-built) lists what this design names and the code doesn't have.

## 1. Channels

SWP (the Salsa Wire Protocol) is binary and multiplexed. One connection carries a session's
channels:

| # | Channel | Direction | Delivery | Carries |
|---|---|---|---|---|
| 0 | control | ↔ | reliable | The handshake, opening and closing attachments, layout, resume |
| 1 | input | client→server | Keys, buttons and the wheel reliable. Pointer motion on datagrams over WebTransport, newest wins | A desktop's keyboard and pointer. Every pointer event has a sequence number, and a motion datagram counts only if it is newer than the last one and its buttons are the ones held |
| 2 | feedback | client→server | reliable | When frames arrived and were presented, how long they were held, the tab's visibility, loss. Drives the pacing of acknowledgements to an RDP host and the rate of the gateway's video |
| 3 | terminal | ↔ | reliable | A terminal's diffs one way, its keys and acknowledgements the other ([`terminal.md`](terminal.md)) |
| 4 | cursor | server→client | reliable; position is paced and only the newest goes | The pointer's shape and place, and an agent's actions for a watcher |
| 6 | clipboard | ↔ | reliable | Text, and for RDP HTML and images |
| 7 | audio | server→client | Datagrams of 1000 bytes or less over WebTransport; reliable over WSS | A desktop's sound: AAC as the host sent it, or Opus in 20 ms frames |
| 16 | display | server→client | reliable, ordered | A desktop's drawing commands, relayed from the host (passthrough) |
| 17 | video | server→client | Reliable and ordered, except a shared stream's top temporal layer, which goes on a QUIC stream of its own and is dropped for a viewer who falls behind | The gateway's own video (V), and stills |

Channels 5 and 8 to 15 are reserved. A terminal's files don't travel on SWP: the page uploads
and downloads them over HTTPS (`/api/v1/live-sessions/{id}/file`), and the node moves them over
SFTP.

**Framing:** `varint channel | u8 flags | varint len | payload`. The one flag marks a message
that continues in the next frame. A frame's payload is at most 65,536 bytes and a message at
most 16 MiB.

**Two implementations, one set of vectors.** `salsa-proto` is the Rust crate. The browser speaks
SWP in TypeScript (`web/packages/client/src/swp/`). Both are held to the same golden vectors
(`testdata/swp/vectors.json`). Messages are tag-length-value, and a reader skips a tag it doesn't
know, so a newer end can talk to an older one. The client's `Hello` names the protocol versions
it speaks and what it can take (exact pixels over the video, for one).

## 2. WebTransport

The edge serves WebTransport over HTTP/3 (quinn), on the same port number as HTTPS, over UDP.

**Reliability:**
- The client connects with `requireUnreliable: true` and, where the browser reports it, checks
  that `reliability` is `"supports-unreliable"`. Without that, a browser may fall back to
  WebTransport over HTTP/2, which the edge doesn't serve. The edge serves the app over HTTP/2 (so
  that a browser's tabs share one connection) but offers no extended CONNECT, so neither a
  WebSocket nor a WebTransport session rides it. A WebSocket takes an HTTP/1.1 connection of its
  own.
- When WebTransport can't connect, the session uses WSS (§3).
- In Safari and other WebKit browsers the client uses WSS alone
  ([`browser-matrix.md`](browser-matrix.md) says why). `?transport=webtransport` forces a try.

**Datagrams:** payloads are 1000 bytes or less, because Safari's limit is 1024. A small shim
writes them with `createWritable()` where the browser has it, and `.writable` elsewhere.

**The certificate.** WebTransport doesn't use the certificate HTTPS serves. The edge makes its
own for QUIC: ECDSA P-256, valid 13 days, replaced after 7, held in memory. The ticket response
gives the page its SHA-256, and the page pins it (`serverCertificateHashes`, with
`allowPooling: false`). This is so on every deployment, whatever certificate HTTPS has, which is
why a server with a self-signed certificate needs nothing more for WebTransport.

**quinn tuning** (`crates/salsa-edge/src/quic.rs`):
- **Send window.** `send_window` is sized to about one round trip and 10 ms of what the link
  carries (the congestion window × (SRTT + 10 ms) / SRTT, between 64 KiB and 16 MiB), every
  250 ms while the connection sends. A connection that sent no more than its heartbeat in two
  looks is left alone until it has a frame to send, and looked at every 2 s. The window counts
  bytes in flight and bytes not sent yet, so a smaller one would cap throughput.
- **The first round trip** is taken to be 100 ms until one is measured (quinn's own is 333 ms).
  The handshake's retransmission timer is three times it, and only that timer resends the edge's
  first flight when the link loses it (`INITIAL_RTT`).
- **HTTP/3 SETTINGS go with the handshake flight** (0.5-RTT), written once the browser's
  ClientHello is whole. A session is ready two round trips after its first packet.
- **Stateless-reset, token and connection-ID keys** are derived from a secret in the state
  directory, so they survive a restart of the edge.
- **Heartbeat:** the application sends one a second, and three missed close the connection.

**Congestion control:** Cubic with pacing, from an initial window of 32,000 bytes (quinn's own
is 12,000). A desktop's first picture is larger than ten packets, and an opener on a long link
otherwise waits a round trip or more for the rest of it. On a slow link with a short queue the
larger start costs one overrun (`INITIAL_WINDOW` has what was measured).

## 3. WSS

A WebSocket over TLS carries the same SWP frames, for networks that drop UDP and for WebKit.

- **Scheduler** (`crates/salsa-edge/src/wss.rs`): channels 0 to 15 (control, input, feedback,
  terminal, cursor, clipboard, audio) go first, in the order they were sent, as on
  WebTransport's main stream. Display and video share what is left by deficit round robin. An
  attachment's display and video go before the message that ends it.
- **Rate scaling:**
  - a chunk is about the rate × 2 ms, between 1 and 16 KB;
  - `TCP_NOTSENT_LOWAT` is about the rate × 5 ms, 4 KB at least, set on the connection's socket
    as the rate moves;
  - the rate is the opener's video stream's target, or the capacity of a passthrough opener's
    link. With neither (a terminal, a watcher) it is 16 Mbit/s: 4 KB chunks and 10 KB unsent.
- **Congestion control** is the kernel's, as it is configured for TCP.
- **Video rate control**, on both transports, follows the arrival times the page reports on the
  feedback channel: a queue delay over 40 ms that is growing lowers the rate. On WebTransport
  quinn's round trip and its congestion events are checked against it.
- **Which transport.** The client starts WebTransport first and WSS 250 ms later, and uses the
  first that is ready. Salsa's app remembers, for an hour, an edge whose WebTransport didn't
  carry the last connection it raced from this browser, and meanwhile offers that edge's
  sessions WSS at once: on a network that drops UDP, the 250 ms are paid once an hour, not by
  every connection. A race WebTransport wins forgets the edge.
- **A lost race is checked.** One lost packet of WebTransport's handshake loses a race too, where
  UDP gets through. An hour of WSS alone is then the worse transport for that link. So as the app
  remembers a loss, the page dials the edge's WebTransport once more by itself, pinned to the
  ticket's hash, and one that connects within 3 s forgets the loss just written. It sends
  nothing and is closed as it connects. Where UDP is dropped it never connects and the loss
  stands (`web/app/src/workspace/transport-memory.ts`).
- **Connected ahead of the ticket.** A session's connection is made while its launch and ticket
  are asked for, where the app knows how the ticket's connection will be made: WSS alone to an
  edge whose WebTransport is remembered lost, else the race, with WebTransport pinned to the
  hash the edge's last ticket gave this browser. Nothing is sent on it before the ticket comes,
  and it carries the ticket only if the ticket names the same URL and the same hash. Otherwise it
  is closed unused, as it is after 2 s with no ticket. A browser's first session at an edge
  knows no hash, and connects once it has its ticket.
- **No switching mid-session.** A session stays on the transport it opened on. A resume (§5) may
  use the other.

## 4. Handshake and tickets

1. **The ticket.** The page asks the API to launch a session. The answer is a ticket: PASETO
   v4.public, signed by the node, single use (its id is spent in the store, on every node at
   once), valid for 60 s or less, and bound to the session or the target and to the page's key.
   - A page that sends its public key with the launch gets the ticket in the answer.
   - Otherwise it gets a one-time code, good for 30 s, and redeems it with a POST
     (`POST /api/v1/tickets`).
   - The ticket is never put in a URL. The page sends it in the first message, `Hello`; a
     connection that sends anything else first is closed.
   - Ticket signing keys are each node's own, held in its memory, replaced every hour. Their
     public halves are in the store, where every node of the instance reads them, so any node
     takes a ticket another signed.
2. **Proof of possession.** The edge sends a nonce of its own making, 32 random bytes. The client
   signs the nonce, the ticket's hash, the edge's id and the transport with the key the ticket is
   bound to (ECDSA P-256). In a browser that key is a non-extractable WebCrypto key, made for the
   page and kept only in its memory. A client may ask for the nonce ahead of its `Hello`
   (`?challenge=early`): the `Hello`, the proof and the attachment then go in one flight, a round
   trip sooner. A stolen ticket is of no use without the key.
3. **What the client says of itself.** `Hello` names the client's mode and what it can take.
   The `Open` that follows names the video codecs it decodes, its size and its scale.

Agents and programs don't use tickets. They call the API with a token:
[`security.md`](security.md) §5.

## 5. Resume

A page whose connection dropped, or whose edge restarted, resumes its session.

- **A resume is a new launch.** The page asks for a new ticket, which checks its rights in the
  store again, and proves the same key: a session's place is bound to the key that opened it.
- **When the store is away,** a node keeps its sessions under the outage model
  ([`reliability-and-scale.md`](reliability-and-scale.md) §2), and refuses launches, joins and
  resumes once what it knows of the store is older than `[outage] stale_after_s` (5 minutes).
- **In a cluster,** a resume that reaches another node is carried to the session's node over the
  relay.

**What is replayed:**
- a desktop on passthrough: what the viewer missed, from a buffer of at most 1 MiB or 30 s.
  Anything older needs the host to repaint (an `Epoch`), or the viewer goes on with video;
- a desktop on video: nothing. It resumes with a key frame;
- a terminal: nothing. It resumes from the last diff the client acknowledged, or from a whole
  screen when that one is gone.

**Many resumes at once**, as after an edge restart, go through a token bucket for the node
(`[resync]`: 50 a second and 50 MB a second). It counts bytes as well as events, so key frames
are included.

**A restart of the edge** (`SIGHUP`, or a crash): the supervisor starts a new edge, which adopts
the sessions' adapters. The old edge closes its viewers' connections with a code that tells them
to resume at once, and they do, on the new one.

## 6. Designed, not built

None of this is in the code:

- **A message authentication code on a person's input, from the browser to the adapter.** The
  edge relays input and could alter it ([`security.md`](security.md) §6).
- **Channels for more than one screen or video stream.** There is one display channel and one
  video channel; a shared stream and an opener's own both use channel 17.
- **A file channel on SWP.** Files go over HTTPS.
- **A microphone.** Audio is one way.
- **WebTransport over HTTP/2,** and WebTransport by default in WebKit.
- **Other congestion control** (BBR) on QUIC, and any choice of it on TCP.
- **Edges and adapters of different builds working together.** The processes of a node are one
  binary, and their IPC versions must match exactly. A restarted edge adopts the adapters of the
  same build.
- **Proof of possession by DPoP or mutual TLS on a session's connection,** and device-bound
  session credentials (DBSC).
