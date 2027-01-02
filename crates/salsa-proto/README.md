# salsa-proto: the Salsa Wire Protocol (SWP)

This crate is the reference implementation of SWP, and this file is the protocol reference. The
browser's TypeScript port (`web/packages/client/src/swp/`) must behave identically. Both are held to the golden
vectors in [`testdata/swp/vectors.json`](../../testdata/swp/vectors.json). The crate does no I/O.

SWP version: **1**.

## 1. Varints

SWP integers are QUIC variable-length integers (RFC 9000 §16).

- The two high bits of the first byte give the encoded length, and the remaining bits, big-endian,
  give the value:

  | Prefix | Length | Usable bits | Range |
  |---|---|---|---|
  | `00` | 1 byte | 6 | 0 – 63 |
  | `01` | 2 bytes | 14 | 0 – 16,383 |
  | `10` | 4 bytes | 30 | 0 – 1,073,741,823 |
  | `11` | 8 bytes | 62 | 0 – 2⁶²−1 |

- Encoders always emit the shortest form.
- Decoders accept any valid form, including non-minimal ones (`40 25` decodes to 37).
- Input that ends inside a varint is `truncated`.
- The TypeScript port represents integers as JavaScript numbers. It decodes values up to
  2⁵³−1 (`Number.MAX_SAFE_INTEGER`) and reports larger ones as `invalid_value`. Few
  protocol values come close: channel ids, versions, nonces and timeouts are all small. The
  files messages (21–26), whose sizes others choose, allow no number over 2⁵³−1 in either port.

## 2. Frames

```
frame = channel: varint | flags: u8 | len: varint | payload: len bytes
```

- **Flags:** bit 0 is `MORE`: the message continues in the next frame on the same channel. Bits
  1–7 are reserved and must be 0. A frame with a reserved bit set is `reserved_flags`.
- **Size:** `len` is at most 65,536. A larger `len` is `frame_too_large`, reported before any
  payload is read.
- **Decode order:** channel, flags, `len`, payload. The first failure wins: a buffer that ends in
  any of them is `truncated`.
- **Reassembly:** a message is the concatenation of the payloads of consecutive frames on one
  channel, up to and including the first frame without `MORE`.
  - A reassembled message is at most 16 MiB (16,777,216 bytes). A channel may set a lower limit.
    Exceeding the limit is `message_too_large`, and the partial message is dropped.
  - Frames on different channels may interleave. Frames of one message on one channel arrive in
    order.
  - A frame with `MORE` and an empty payload is valid. A message may be empty: one frame with
    `len` 0.
- **Encoding:** a message longer than 65,536 bytes is split into full 65,536-byte frames with
  `MORE` set, and a final frame without it. A sender may split a message into smaller frames
  (the server's WSS chunks, §3): a receiver reassembles frames of any size alike.

## 3. WSS mapping

- One WebSocket **binary** message carries one or more whole frames.
- A frame never spans two WebSocket messages. A message that ends inside a frame is a protocol
  error.
- A WebSocket text message is a protocol error.
- **The server's order** is WebTransport's (§3a), on one connection: channels 0–15 go in the
  order they were sent, ahead of the channels from 16 up, which share what is left by weight
  (display and video four times another's), each in its own order. A message on a channel from 16
  up goes in frames of the link's rate × 2 ms (1,024 to 16,384 bytes of payload), each in a
  WebSocket message of its own, so a control, input or cursor message waits behind one of them,
  not a whole access unit. So, as over WebTransport, a channel-4 message can come before a
  channel-16 message sent before it, and a channel-17 message after a channel-16 `Epoch` sent
  after it. What an attachment's channels from 16 up carry all comes before its `Closed`, and
  before the next attachment's `Opened` (`crates/salsa-edge/src/wss.rs`).
- **The server's socket** holds at most the link's rate × 5 ms unsent, and at least 4,096 bytes
  (`TCP_NOTSENT_LOWAT`), so what the link can't take waits at the server, where it is still
  ordered. The rate is the native rung's (§6c) or a passthrough primary's link's; without either,
  16 Mbit/s's.

## 3a. WebTransport mapping

SWP runs over a WebTransport session (HTTP/3, at `https://HOST:PORT/swp`, on the UDP port of the
HTTPS port's number) as it runs over a WebSocket, with one difference: each channel from 16 up has
a stream of its own, so a desktop's display and video can't hold up the rest.

- **Frames are §2's,** unchanged. A stream carries frames back to back, in pieces of any size: a
  frame may straddle two reads. A stream that ends inside a frame is a protocol error (4000).
- **The main stream** is the first bidirectional stream the client opens, right after the session
  is ready. It carries the frames of channels 0–15, both ways, in the order a WebSocket would
  carry them. The client's first frame on it is `Hello`.
- **The early `Challenge`'s stream:** a session whose request asked for its `Challenge` ahead of
  `Hello` (`?challenge=early`, §7) gets it on a unidirectional stream of the server's, opened as
  the request is answered: one whole frame of channel 0, the `Challenge`, and the stream's end.
  The main stream is the client's to open, so the server can't say it there first. It is the main
  stream's first message by another way: a client takes it as such, takes one such stream a
  session, and refuses any other frame of a channel below 16 on a unidirectional stream.
- **Bulk streams:** each channel from 16 up (today `display/0`, 16, and `video/0`, 17) travels on
  a unidirectional stream of its own, which its sender opens at the channel's first frame. All of
  the channel's frames go on it, in order, and nothing else does, but for channel 17's frame
  streams. Only the server sends on such channels today.
- **Frame streams** (channel 17 only): a watcher's droppable access unit on the watch rung (§6c:
  not a key frame, and one no later access unit refers to: the top temporal layer, which the
  server's encoder names; in an H.264 stream, every VCL NAL unit has `nal_ref_idc` 0) goes on a unidirectional stream of
  its own, as one `VideoFrame` whose `after` names the frame channel 17's stream carried to the
  slot before it. The server gives frame streams a lower priority than channel 17's stream, and
  **resets** one (`RESET_STREAM`, code 0, with what it hadn't sent of it) that falls behind: once
  any other channel-17 message for the slot is ready, or once it has waited a frame interval of
  the watch rung (33 ms, or 66 ms at `half_rate`). Channel 17's own stream carries everything
  else: `VideoConfig`, `Still`, key and reference frames, and a WSS slot's droppable ones too (a
  WebSocket has one order). So a client:
  - takes any number of channel-17 streams, and reassembles each one's messages on their own: the
    frames of two of them never make one message;
  - drops what a reset stream brought of its message, which isn't a protocol error;
  - decodes a `VideoFrame` with `after` only right after the `VideoFrame` it names, in that
    attachment's stream; one that comes later (a newer frame went to the decoder) or earlier (the
    one it names hasn't come) is dropped, and breaks no video rule. It is non-reference, so no other
    frame needs it.
- **What each side refuses** (a protocol error, 4000):
  - a frame of a channel from 16 up on the main stream;
  - a frame of a channel below 16 on a unidirectional stream;
  - frames of two channels on one unidirectional stream;
  - a second unidirectional stream for a channel other than 17.
- **What is never read:** the server reads a client's main stream and its datagrams (below),
  and nothing else: no other stream a client opens. Flow control bounds what a client can make it
  hold. A client never reads a bidirectional stream the server opens, and the server opens none.
- **Datagrams**, both ways:
  - **The form:** a datagram is exactly one whole frame (§2), with flags 0, whose payload is one
    whole message: `channel | 0 | len | payload`, with nothing after it. The whole datagram, the
    frame's header included, is at most 1,000 bytes (Safari hard-codes 1,024, and the session's own
    header comes on top). `salsa_proto::frame::{encode_datagram, decode_datagram}` and
    `web/packages/client/src/swp/frame.ts`'s `encodeDatagram` and `decodeDatagram` hold the form.
  - **What each side sends:** the server, channel 7's `OpusFrame` or `AacFrame` alone (§6f); the client, channel
    1's `Pointer` alone, with `seq` and without `wheel`, `dx` or `dy`: pointer motion (§6b).
  - **Refused** (the receiver closes the connection with 4000, `bad datagram: …`): a datagram that
    isn't one whole frame, has a flag set, is over 1,000 bytes, is on any other channel, or holds
    any other message; a message that fails to decode; and at the server, a `Pointer` with a
    `wheel`, `dx` or `dy`, or without `seq`.
  - **Dropped, not refused:** a datagram for a channel that isn't open. Datagrams keep no order
    with the main stream, so one may come before its attachment's `Opened` or after its `Closed`.
  - **The server reads** a client's datagrams only while the session's hub has room for input, as
    it reads the main stream. Its datagram buffers are 65,536 bytes each way, and its receive
    buffer drops the oldest beyond that. With `?dev_latency_ms=N` each datagram it sends waits N
    ms, as its streams do.
  - **Over WSS** the same messages ride the WebSocket, reliable, as every other frame.
  - **The browser's writer** is `datagrams.createWritable()` where that exists (Safari), else
    `datagrams.writable` (Chromium), made once a session; its limit is the smaller of 1,000 and
    `datagrams.maxDatagramSize`.
- **Order between streams.** Within a stream, order holds. Between the main stream and a bulk
  stream it doesn't, so:
  - a client keeps a bulk stream's frames until the attachment's `Opened`, `Joined` or `Resumed`
    has come on the main stream. They aren't a protocol error;
  - when the attachment ends (`Closed`, or another connection resuming its viewer), the server
    finishes its bulk streams, and a client drops the bulk frames it reads after `Closed`.

  Between two bulk streams it doesn't hold either: a channel-17 message the server sent before a
  channel-16 `Epoch` can arrive after it (the return to passthrough). So a client drops
  channel 17 from each `Epoch` it reads until the next `VideoConfig`, and such a message isn't a
  protocol error.

  A terminal session uses the main stream alone, so it behaves exactly as over a WebSocket.
- **Priorities:** the server gives the main stream a higher priority than the bulk streams, so
  that what is queued for both leaves control, the cursor and the terminal first. A bulk stream
  that its client leaves unread never holds the main stream up: the server still reads the main
  stream and answers a `Ping` there.
- **Closing:** the codes and reasons are §7's table, carried by the session's close
  (`CLOSE_WEBTRANSPORT_SESSION`), with the reason cut to 123 bytes as on a WebSocket.
  - What the server wrote before a close arrives first: it finishes the main stream, waits until
    the peer has acknowledged it (500 ms at most), then closes the session. So
    `Error{ticket_refused}` still reaches a client before 4003.
  - A client that closes a session sends its code the same way. The server treats any close from
    a client as a WebSocket's: the viewer detaches, and its slot stays for a resume.
  - A connection that ends with no close (a timeout, a reset) is a lost connection, as a
    WebSocket that drops.
- **The session request** is an extended CONNECT with `:protocol webtransport` to `/swp`, with or
  without a query. It is refused with a status before any session exists: 421 for an `:authority`
  that isn't the public URL's (login mode), 404 for another path, 403 for a foreign `Origin` (in
  login mode the public origin is required), and 400 for a bad `dev_latency_ms` (`--dev`). It
  reads no cookie.
- **The certificate** QUIC serves is the edge's own: self-signed, ECDSA P-256, valid 13 days and
  an hour, made in memory and replaced once it is 7 days old. A browser pins it by its SHA-256
  (`serverCertificateHashes`), which the ticket response offers (§7).
- **Which transport** a connection uses is the client's choice (a live view's is WSS alone:
  §7). The page starts WebTransport
  first and WSS 250 ms later, and the first to connect carries the session; `Hello`, with the
  ticket, goes on the winner alone. Nothing switches transport in the middle of a connection,
  and a resume may come over the other one. (Salsa's app offers no WebTransport for an hour to an
  edge whose WebTransport lost its last race in that browser: its tickets come without the hashes.)
  A host that knows where its tickets go, and the hashes they will offer, may have the session
  connect while its ticket is asked (the library's `dialAhead`): nothing is sent on such a
  connection until its ticket has come and names the same URL and hashes; otherwise it is closed
  unused. Salsa's app does, with the hashes of the edge's last ticket in that browser.

## 4. Channels

| Id | Channel |
|---|---|
| 0 | control |
| 1 | input (a desktop's pointer and keys, §6b) |
| 2 | feedback (the client's `Presented`, `Received`, `Visibility`, `Lost`, `VideoReceived` and `VideoLate`; §6e) |
| 3 | terminal |
| 4 | cursor (the pointer's shape, §6b) |
| 5 | stills (reserved, unused: see below) |
| 6 | clipboard (a desktop's clipboard, text and the rich clipboard's HTML and PNG, §6d) |
| 7 | audio (a desktop's sound, server → client, §6f) |
| 8–15 | reserved |
| 16 and up | dynamic channels (display/{output}, video/{rung}, file/{id}). 16 is `display/0`, the display channel of output 0 (§6b); 17 is `video/0`, the gateway's video stream (§6c) |

- Channel 0 is open for the whole connection. A session's attachment (`Opened`, `Joined`,
  `Resumed`) opens its channels, and `Closed` closes them (§7a): channel 3 for a terminal
  session, and channels 1, 2, 4, 6, 7, 16 and 17 for a desktop session. A terminal session's
  attachment opens channel 2 too, for its page's `Visibility` alone (§6e; require_observer). A
  frame on one at any other time is a protocol error.
- **The main channel**: `Opened.channel`, `Joined.channel` and `Resumed.channel` give
  the session's main channel, 3 for a terminal session and 16 for a desktop session. A client
  treats 3 as a terminal and 16 as a desktop; any other value is a protocol error (4000). The
  codec puts no rule on the value.
- A frame on a channel that isn't open is a protocol error. The codec doesn't know which
  channels are open; the connection does.
- **Channel 5 is unused**. Stills ride channel 17 as `Still` (§6c) instead: over
  WebTransport channels 0–15 share the main stream (§3a), so a 100 KB JPEG there would hold up
  control, cursor messages and `Pong`, while 17 has a stream of its own, and a still sent on it
  stays in order with the video frames around it. The name stays reserved.

## 5. Messages

Every channel's messages share one layout:

```
message = msg_type: varint | field*
field   = tag: varint | len: varint | value: len bytes
```

Each channel numbers its own message types. The channel decides which registry decodes a message:
0 is control, 1 input, 2 feedback, 3 terminal, 4 cursor, 6 clipboard, 7 audio, 16 display and 17
video, and others may be added. A channel with no messages yet
reports every message as `unknown_message_type`.

**Field types:**

| Type | Value | Invalid when |
|---|---|---|
| *uint* | one varint that fills exactly `len` bytes | empty, the varint ends early, or bytes are left over: `invalid_value` |
| *uints* | zero or more concatenated varints that fill exactly `len` bytes | a varint ends early: `invalid_value` |
| *sint* | a signed integer as one *uint*, zigzag-encoded: n ≥ 0 as 2n, n < 0 as −2n − 1 (−3 is 5) | as *uint* |
| *string* | UTF-8 | not UTF-8: `invalid_utf8` |
| *strings* | zero or more strings, each a varint byte length followed by that many bytes of UTF-8, filling exactly `len` bytes | a length, or its varint, that runs past the end: `invalid_value`; bytes that aren't UTF-8: `invalid_utf8`. Elements are checked in order, and the first problem wins |
| *bytes* | raw bytes | never |
| *bool* | one byte, 0 or 1 | any other length or value: `invalid_value` |

**Rules:**
- Encoders write fields in ascending tag order and varints in their shortest form. The encoding
  of a message is therefore canonical.
- Decoders accept fields in any order and ignore unknown tags (including repeated unknown tags).
- A known tag that appears twice is `duplicate_field`.
- A required field that is absent is `missing_field`.
- A message type the receiver doesn't know is `unknown_message_type`. A connection ignores such
  messages.
- **Decode order:** the decoder makes one pass in wire order and reports the first problem it
  finds:
  1. the message type: an empty payload, or one that ends inside the varint, is `truncated`;
  2. an unknown message type is `unknown_message_type`;
  3. then field by field: a field whose tag, `len` or value runs past the end is `truncated`;
     for a known tag, a repeat is `duplicate_field`, and then the value is checked;
  4. finally, any absent required field is `missing_field`.

## 6. Control messages (channel 0)

| Type | Message | Direction | Fields (tag `name`: type) |
|---|---|---|---|
| 1 | `Hello` | client → server | 1 `versions`: uints, required, non-empty · 2 `client_mode`: string, required, one of `desktop`, `basic`, `lite` · 3 `user_agent`: string, optional, ≤ 256 bytes · 4 `ticket`: string, optional at decode, ≤ 4,096 bytes · 5 `video_received`: bool, optional, false when absent · 6 `exact`: bool, optional, false when absent · 7 `screen`: bool, optional, false when absent · 8 `packed_many`: bool, optional, false when absent · 9 `exact_zstd`: bool, optional, false when absent |
| 2 | `Welcome` | server → client | 1 `version`: uint · 2 `connection_id`: string · 3 `server_version`: string · 4 `heartbeat_ms`: uint (all required) |
| 3 | `Ping` | both ways | 1 `nonce`: uint, required |
| 4 | `Pong` | both ways | 1 `nonce`: uint, required |
| 5 | `Error` | both ways | 1 `code`: string, required · 2 `message`: string, optional |
| 6 | `Open` | client → server | 1 `target`: string, required · 2 `cols`: uint, optional at decode, 1–1000 · 3 `rows`: uint, optional at decode, 1–1000 · 4 `theme`: uints, optional · 5 `cell_px`: uints, optional · 6 `egress`: string, optional, `v`, `rects`, `passthrough` or `stills` · 7 `size`: uints, optional, exactly 2 · 8 `keyboard`: string, optional, a layout id · 9 `audio`: string, optional, `opus` or `aac` · 10 `scale`: uint, optional, 100–500 · 11 `pack`: string, optional, `zstd` (§6b, `Packed`) · 12 `video`: strings, optional, of `av1`, `vp9` and `h264` |
| 7 | `Opened` | server → client | 1 `session_id`: string · 2 `channel`: uint, the main channel · 3 `viewer_id`: string (all required) |
| 8 | `Close` | client → server | none |
| 9 | `Closed` | server → client | 1 `reason`: string, required, one of `exit`, `client_closed`, `adapter_failed`, `target_closed`, `signed_in_elsewhere` (an RDP host's), `recording_failed`, `display_failed`, `display_lost`, `revoked`, `access_revoked` (the access sweep), `target_removed` (the access sweep), `ended_by_admin` (Live sessions and the audit log), `store_lost` (the outage model), `node_lost`, `error` · 2 `exit_status`: uint, optional · 3 `exit_signal`: string, optional |
| 10 | `Join` | client → server | 1 `session_id`: string, required · 2 `egress`: string, optional, `v`, `rects`, `passthrough` or `stills` · 3 `audio`: string, optional, `opus` or `aac` · 4 `pack`: string, optional, `zstd` · 5 `video`: strings, optional, as `Open`'s |
| 11 | `Joined` | server → client | 1 `session_id`: string · 2 `channel`: uint · 3 `viewer_id`: string · 4 `role`: string, `controller` or `viewer` (all required) |
| 12 | `Resume` | client → server | 1 `session_id`: string · 2 `viewer_id`: string · 3 `last_seq`: uint, 0 if none (all three required) · 4 `egress`: string, optional, `v`, `rects`, `passthrough` or `stills` · 5 `display_seq`: uint, ≥ 1, optional (§7a) · 6 `audio`: string, optional, `opus` or `aac` · 7 `pack`: string, optional, `zstd` · 8 `video`: strings, optional, as `Open`'s |
| 13 | `Resumed` | server → client | 1 `session_id`: string · 2 `channel`: uint · 3 `role`: string, `controller` or `viewer` (all three required) · 4 `display_seq`: uint, ≥ 1, optional (§7a) |
| 14 | `Challenge` | server → client | 1 `nonce`: bytes, required, exactly 32 |
| 15 | `Proof` | client → server | 1 `signature`: bytes, required, exactly 64 |
| 16 | `AuthPrompt` | server → client | 1 `round`: uint, required, ≥ 1 · 2 `prompts`: strings, required, 1–8 entries, each ≤ 1,024 bytes · 3 `echo`: uints, required, one per prompt, each 0 or 1 · 4 `name`: string, optional, ≤ 256 bytes · 5 `instruction`: string, optional, ≤ 4,096 bytes |
| 17 | `AuthAnswer` | client → server | 1 `round`: uint, required, ≥ 1 · 2 `answers`: strings, required, 1–8 entries, each ≤ 1,024 bytes |
| 18 | `Lease` | server → client | 1 `state`: string, `agent`, `paused` or `person` · 2 `role`: string, `controller` or `viewer` (both required) · 3 `request`: string, optional, `captcha`, `2fa`, `login`, `approval` or `other` · 4 `reason`: string, optional, 1–500 bytes |
| 19 | `Watchers` | server → client | 1 `count`: uint, ≥ 1 · 2 `numbers`: uints, 1–64 entries, each ≥ 1, strictly increasing, at most `count` of them · 3 `names`: strings, as many as `numbers`, each 1–256 bytes · 4 `roles`: strings, as many as `numbers`, each `controller` or `viewer` · 5 `you`: uint, one of `numbers` (all required) |
| 20 | `Marks` | server → client | 1 `screen`: uints, exactly 2, width and height, each 1–8192 · 2 `ids`: uints, 0–16 entries, each ≥ 1, strictly increasing · 3 `kinds`: strings, as many as `ids`, each `point`, `box`, `circle` or `note` · 4 `rects`: uints, four per mark (x, y, width, height) · 5 `labels`: strings, as many as `ids`, each 0–256 bytes · 6 `texts`: strings, as many as `ids`, each 0–1,120 bytes (all required) |
| 21 | `FilesCopied` | server → client | 1 `offer`: string, 1–64 bytes · 2 `way`: string, 1–64 bytes · 3 `count`: uint, ≥ 1 · 4 `names`: strings, 1–3, each 1–1,024 bytes (these required) · 5 `bytes`: uint, optional |
| 22 | `FilesGone` | server → client | 1 `offer`: string, required, 1–64 bytes |
| 23 | `FilesWanted` | server → client | 1 `transfer`: string, 1–64 bytes · 2 `file`: uint · 3 `offset`: uint · 4 `until`: uint (all required) |
| 24 | `TransferChanged` | server → client | 1 `transfer`: string, 1–64 bytes · 2 `state`: string, 1–64 bytes · 3 `bytes`: uint (these required) · 4 `size`: uint, optional · 5 `code`: string, optional, 1–64 bytes |
| 25 | `FilesChanged` | server → client | none |
| 26 | `FileNotice` | server → client | 1 `name`: string, optional, 1–1,024 bytes · 2 `text`: string, required, 1–1,024 bytes |

- An empty `versions`, an unknown `client_mode`, a `user_agent` over 256 bytes and a `ticket`
  over 4,096 bytes are `invalid_value`.
- `Hello.ticket` is the ticket that authorizes the connection (§7). It is optional
  only to the codec: the server refuses a `Hello` without one.
- `Challenge.nonce` of any length but 32 bytes, and `Proof.signature` of any length but 64, are
  `invalid_value`.
- `Hello.video_received` says the client answers
  each `VideoFrame` of a V attachment with its `VideoReceived` (§6e). The native rung's
  rate control then holds what is in flight from the attachment's first access unit, before the
  link has shown its rate; a client that doesn't say so is never held waiting for one.
- `Hello.exact` says the client draws a `VideoFrame`'s `coded` parts alone, and takes `Exact`
  (§6c): the server may then send it a still screen's pixels as they are over the video. A
  client that doesn't say so is never sent an `Exact`, and draws every frame whole.
- `Hello.screen` says the client takes `Screen` (§6c): the server may then send it a desktop's
  first picture as the target sent it, ahead of the stream's key frame. A client that doesn't
  say so is never sent one.
- `Hello.exact_zstd` says the client draws an `Exact` whose `zstd` is set (§6c): the server may
  then send it a part as one zstd frame of its pixels, not a PNG. It says nothing without
  `exact`, and a client that doesn't say so is sent PNGs alone.
- `Hello.packed_many` says the client unpacks a `Packed` that carries several display messages
  (its `count`, §6b), from a stream whose window is up to 2 MiB. A client that doesn't say so
  is sent a message in each `Packed`, from a stream of at most 1 MiB.
- `Hello` tags 10–15 are reserved for later capability reports. Today they are unknown tags, so
  they are ignored.
- `Open` with `cols` or `rows` outside 1–1000, `Closed` with an unknown `reason`, and an
  unknown `role`, are `invalid_value`.
- **`Open.cols` and `Open.rows` are optional at decode**. The server needs both for a
  terminal target, and answers an `Open` of one without them with `Error{code:
  "missing_field"}`. A desktop target ignores `cols`, `rows`, `theme` and `cell_px`, and the
  browser sends only `target` for one.
- `Open.theme` and `Open.cell_px` are the browser's appearance, as in `Appearance`
  (§6a), so that the shell's startup queries see it. `theme` is exactly 19 values, each at most
  `0xFFFFFF`; `cell_px` is exactly 2 values, each 1–1024. Any other count or range is
  `invalid_value`. Without them the server uses the defaults in §6a.
- **`video`**, on `Open`, `Join` and `Resume`, names the codecs this viewer decodes the
  gateway's video with (WebCodecs): any of `av1`, `vp9` and `h264`, in that order, none twice
  (anything else is `invalid_value`); an empty list says it decodes none. Without the field the
  viewer is taken to decode `h264` alone: a client that decodes `av1` says so. A desktop
  session's V is made in one codec: the server's first choice
  among those its opener decodes (an agent's desktop's: the server's first choice). A viewer
  that would be served `v` and doesn't decode the session's codec is served in its place
  `rects`, or `stills` of an `rdp` desktop and on a live view; an `Open` of an `rdp` target
  that asks for `v` then is refused (`egress_unsupported`). A server makes `av1`; one built
  with its H.264 encoder makes `h264` too, for an opener that doesn't decode `av1`.
- **`egress`**, on `Open`, `Join` and `Resume`, chooses how a desktop session's
  picture reaches this viewer. Any value but `v`, `rects`, `passthrough` or `stills` is
  `invalid_value`. Without it the viewer gets `v`.
  - **`v`:** the gateway's video stream on channel 17 (§6c), and nothing on 16.
  - **`rects`:** the lossless display stream on channel 16 (§6b), and nothing on 17.
  - **`passthrough`**: the target's own display stream, decoded by the client, on
    channel 16 (§6b's layout epochs, with every codec), and nothing on 17: an `Open` of an `rdp`
    target only. It starts at the session's first `Epoch`, so the server serves `v` instead to a
    `Join` or `Resume` that asks for it (a live view's too), and to an `Open` of a `vnc` target.
    What a `Join` or `Resume` asked for counts all the same: a watcher of an agent's `rdp` session
    who takes it over returns to passthrough if it asked (the return to passthrough, §7a).
  - **`stills`**: JPEG `Still`s of the whole desktop on channel 17 (§6c), with reason
    `stills`, at most two a second and only when the picture changed (but for §7a's two
    cases), and no `VideoConfig` or `VideoFrame`: for a dashboard or a weak device. A `Join` or `Resume` only, of a `vnc` or `full`
    `rdp` session (or an agent's); an `Open` that asks for it gets `egress_unsupported` and starts
    nothing. A `lean` session refuses joins as before.
  - **The served egress may differ from the requested one;** the attachment still succeeds, and
    the client learns the egress from what arrives: a `VideoConfig` on 17 means `v`, an `Epoch`
    followed by a `Layout` on 16 means `passthrough`, and an `Epoch` followed by a
    `CreateSurface` means `rects`.
  - Cursor (4) and input (1) messages go to both. A terminal session ignores `egress`. The
    browser sends it on an `Open` of a `vnc` target, and on every `Join` and `Resume`; a
    `Resume` may change the slot's egress. `Hello.client_mode` doesn't choose it.
- **`Open.size`**: the desktop the client asks for, exactly 2 values, the width
  (200–8192, even) and the height (200–8192). Any other count or value is `invalid_value`. An
  `rdp` target asks its server for that size, and 1024 × 768 without one; terminal and `vnc`
  targets ignore it. The browser sends its desktop panel's size on an `Open` of an `rdp` target:
  in device pixels (its CSS size times the device pixel ratio, floored, at most
  3840 × 2160 pixels in all, at the panel's aspect), so that the desktop shows one device pixel a
  pixel.
- **`Open.scale`**: the desktop scale factor, in percent, 100–500 (else
  `invalid_value`), for an `rdp` desktop opened at `Open.size`, which is then in device pixels:
  the device pixels per CSS pixel the desktop shows at, times 100. The gateway connects with it as
  the core data's `desktopScaleFactor`, and its `deviceScaleFactor` (100, 140 or 180), so Windows
  draws its UI at that scale. Other kinds ignore it. The browser sends it on every `Open` of an
  `rdp` target (100 at a ratio of 1); an agent's session connects without one.
- **`Open.keyboard`**: the keyboard layout an `rdp` target connects with, one of eight
  ids: `us` (English (US)), `gb` (English (UK)), `de` (German), `fr` (French), `es` (Spanish),
  `it` (Italian), `se` (Swedish) and `jp` (Japanese, JIS). Any other value is `invalid_value`. The
  gateway connects with that layout's Windows keyboard layout, type and subtype (US: 0x0409, type
  4, subtype 0; Japanese: 0x0411, type 7, subtype 2); without the field, with US. The layout is
  fixed for the session, its resumes included. Terminal and `vnc` targets ignore it. The browser
  sends it on an `Open` of an `rdp` target in physical mode with a known layout (§6b).
- **`audio`**, on `Open`, `Join` and `Resume`: this viewer plays Opus (`opus`), or
  AAC-LC as well as Opus (`aac`, AAC passthrough); any other value is `invalid_value`. The
  attachment of an `rdp` session with it gets the session's sound on channel 7 (§6f); without it,
  none. A `Resume` replaces the slot's. Terminal and `vnc` sessions ignore it. The browser sends it
  on an `Open` of an `rdp` target and on every `Join` and `Resume` when it can play: it has
  `AudioDecoder`, which takes `{codec: 'opus', sampleRate: 48000, numberOfChannels: 2}`, and
  `AudioWorkletNode`; `aac` when its `AudioDecoder` also takes `{codec: 'mp4a.40.2', sampleRate:
  44100, numberOfChannels: 2, description: 12 10}`. **An `Open` with `aac`** makes the session take
  the host's AAC before its PCM, and pass it through as `AacFrame`s: a later viewer that asked for
  `opus` gets no `AacFrame` (it hears nothing while the host sends AAC).
- `viewer_id` is an opaque random token of at least 128 bits that names a viewer's slot in a
  session.
- **`AuthPrompt` and `AuthAnswer`** are keyboard-interactive login (§7b). A `round` of
  0, a `prompts` or `answers` with no entries or more than 8, an entry over 1,024 bytes, an `echo`
  value above 1, a `name` over 256 bytes and an `instruction` over 4,096 bytes are
  `invalid_value`. So is an `echo` whose count differs from `prompts`': the decoder checks that
  cross-field rule after `missing_field`. In vectors, a *strings* field is a JSON array of
  strings, and `echo` an array of 0s and 1s.
- Neither side ever logs `AuthAnswer.answers`: the Rust and TypeScript types print only their
  count.
- **`Lease`** goes only to the watchers of an agent's session (§7a): the session's
  input lease (`agent`: the agent acts; `paused`: no one does; `person`: one watcher drives) and
  this connection's role under it. It comes after `Joined` or `Resumed`, before any display,
  video, cursor or diff message, and again whenever one of its values changes for that slot
  (the rule below). Another `state` or `role` is `invalid_value`. `request` and `reason` are the agent's open request for a person
  (`request_human`), its kind and reason, while it has one; they come together or not at all. An
  unknown `request`, a `reason` of 0 or over 500 bytes, and one of the two without the other are
  `invalid_value` (that pair rule after `missing_field`). A slot gets a `Lease` after its `Joined`
  or `Resumed`, and then whenever one of its four values (state, role, request, reason) differs
  from the last `Lease` it got: a request made while the lease is already `paused`, or one that
  ends without a lease change, sends one too. A client shows the reason as text, never markup,
  as the agent's words, not the server's.
- **`Watchers`** lists the session's attached participants (§7a): each one's number in
  the session, name and role, with `you` the receiving one's number. Values outside the table's
  rules are `invalid_value`; the decoder checks the lists' lengths, `count` and `you` after
  `missing_field`. In vectors, `names` and `roles` are JSON arrays of strings and `numbers` an
  array of numbers. It carries no viewer id and no key.
- **`Marks`** goes only to the watchers of an agent's desktop session
  (§7a), live views too: every mark the agent's `annotate` draws over it now. It comes after the
  `Lease` of a `Joined` when there are any, after every `Resumed`'s `Lease` (none too: a clear may
  have come while the slot was away), and to every attached slot whenever they change; no marks
  clears them. Each mark's rect is in the pixels of `screen`, within it: a `box`'s and a
  `circle`'s at least 1 × 1, a `point`'s and a `note`'s 0 × 0 (its point). Only a `note` has a
  text, of 1–1,120 bytes; every other's is empty, and an empty label is none. A rule broken
  (checked after `missing_field`), an unknown kind and a list of another length are
  `invalid_value`. A client draws the marks over its own view of the desktop, at their place on
  `screen` whatever size it shows the desktop at, never in its pixels, as the agent's: the labels
  and texts are the agent's words, shown as text, never markup. A person may dismiss a mark on
  their own view; it stays dismissed while its id is sent. In vectors, `screen`, `ids` and
  `rects` are arrays of numbers, and `kinds`, `labels` and `texts` arrays of strings.
- **The files messages** (21–26) go only to the connection of the person in control of a session,
  a terminal's or a desktop's, and carry no file's bytes: those go over HTTPS, by the API's
  `/live-sessions/{id}/transfers`, whose ids and states they use.
  - `FilesCopied` says files were copied on the target (`way` `clipboard`) or written to the
    session's drive (`drive`), which the page may download as `offer`; the same `offer` again is
    the same files, renamed. `FilesGone` says it no longer may.
  - `FilesWanted` is the remote reading file `file` of an upload the page offered: the page sends
    the bytes from `offset` up to `until`, and drops what it was sending from elsewhere. An
    `offset` may go back: the remote reads where it likes, and more than once.
  - `TransferChanged` comes at each change of a transfer's state, and at most twice a second while
    it goes. One the page doesn't know is a transfer the target's side started.
  - `FilesChanged` says that what the session can do with files changed (`GET files` answers
    something else now).
  - `FileNotice` is what the target's side of a way refused or put off, in words, of the file `name`
    when it is about one: shown as text, never markup.
  - Names, sizes and words in them come from the target. The server makes each fit before it sends
    it: one line without control characters, cut between two characters; a size over 2⁵³−1 is left
    out.

  A client that doesn't know them ignores them, as every unknown control message.

## 6a. Terminal messages (channel 3)

| Type | Message | Direction | Fields (tag `name`: type) |
|---|---|---|---|
| 1 | `Input` | client → server | retired: 1 `data`: bytes, required, ≤ 64 KiB (65,536 bytes) |
| 2 | `Resize` | client → server | 1 `cols`: uint · 2 `rows`: uint (both required) |
| 3 | `Output` | server → client | retired: 1 `data`: bytes, required |
| 4 | `Diff` | server → client | 1 `seq`: uint · 2 `epoch`: uint · 3 `cols`: uint · 4 `rows`: uint · 5 `data`: bytes · 6 `full`: bool (all required) · 7 `gap`: uints, optional · 8 `colors`: uints, optional · 9 `echo_ack`: uint, optional, ≥ 1 |
| 5 | `Ack` | client → server | 1 `seq`: uint, required |
| 6 | `Key` | client → server | 1 `key`: string · 2 `code`: string · 3 `mods`: uint · 4 `text`: string, optional · 5 `action`: uint, 0–2 (all others required) · 6 `seq`: uint, optional, ≥ 1 |
| 7 | `Paste` | client → server | 1 `text`: string, required, ≤ 1 MiB (1,048,576 bytes) · 2 `seq`: uint, optional, ≥ 1 |
| 8 | `Appearance` | client → server | 1 `theme`: uints · 2 `cell_px`: uints (both required, as in `Open`) |
| 9 | `Mouse` | client → server | 1 `action`: uint, 0 press, 1 release, 2 motion · 2 `button`: uint, 0 none, 1 left, 2 middle, 3 right, 4 wheel up, 5 wheel down, 6 wheel left, 7 wheel right, 8 back, 9 forward · 3 `mods`: uint (`Key`'s bits) · 4 `x`: uint · 5 `y`: uint (all required) |
| 10 | `Focus` | client → server | 1 `focused`: bool, required |
| 11 | `Modes` | server → client | 1 `mouse`: uint, 0–4 · 2 `focus`: bool · 3 `alt_scroll`: bool (these required) · 4 `releases`: bool, optional, false when absent |
| 12 | `Notice` | server → client | 1 `kind`: string, ≤ 64 bytes · 2 `action`: string, `blocked` or `allowed` · 3 `count`: uint, ≥ 1 (all required) · 4 `detail`: string, optional, ≤ 64 bytes |
| 13 | `Clipboard` | server → client | 1 `text`: string, required, ≤ 1 MiB |

- An `Input` over 64 KiB, a `Paste` over 1 MiB, and a `Key.action` above 2 are `invalid_value`.
  The codec puts no range on `Resize`; the server ignores a `Resize` outside 1–1000.
- The server runs the authoritative terminal (libghostty-vt). Each viewer gets
  `Diff`s against the state it was last sent, in a restricted VT subset, and `Ack`s each one once
  it is in its emulator. `seq` counts per viewer from 1. Every `Diff` carries the geometry `epoch`
  and size; the first diff of an epoch is `full`, and a client resizes its emulator (without
  reflowing) before applying it.
- `Key` carries `KeyboardEvent.key` and `.code`, `mods` (shift 1, alt 2, ctrl 4, meta 8) and the
  composed text; the server encodes it from the terminal's modes. `action` is 0 press, 1 repeat,
  2 release; a release produces bytes only when the program asked for kitty event types.
  `Paste` is sanitized (no `ESC [ 200 ~`, `ESC [ 201 ~`, C0 controls other than HT, LF and CR,
  DEL or C1), then bracketed at the server if the program asked.
- **Invalid values:** a `theme` that isn't exactly 19 values each ≤ `0xFFFFFF`, a
  `cell_px` that isn't exactly 2 values each 1–1024, a `gap` that isn't exactly 2 values with
  `count` ≥ 1, a `Mouse.action` above 2, a `Mouse.button` above 9, a `Modes.mouse` above 4, a
  `Notice.action` other than `blocked` and `allowed`, a `Notice.count` of 0, a `Notice.kind` or
  `detail` over 64 bytes, and a `Clipboard.text` over 1 MiB are `invalid_value`.
- **Appearance:** `theme` is the browser's foreground, background and cursor colours,
  then palette entries 0–15, each `0xRRGGBB`. `cell_px` is the renderer's cell width and height
  in device pixels. The server answers colour, colour-scheme and size queries from it, locally.
  A session without one uses ghostty-web 0.4.0's default theme (`d4d4d4 1e1e1e ffffff`, then
  `000000 cd3131 0dbc79 e5e510 2472c8 bc3fbc 11a8cd e5e5e5 666666 f14c4c 23d18b f5f543 3b8eea
  d670d6 29b8db ffffff`) and 9 × 18 px cells. Only the controller's `Appearance` counts: a
  viewer's is dropped silently.
- **Mouse and focus:** `Mouse` positions are device pixels from the text area's
  top-left; the server clamps them to the screen and encodes the event the way the program's
  modes ask, or drops it. A viewer's `Mouse` gets `not_controller` like its `Key`; a viewer's
  `Focus` is dropped silently. `Focus` reaches the program only while it set mode 1004.
- **`Modes`** tells the client how much input to send: `mouse` is 0 when the program
  tracks no mouse, else 1 (X10, mode 9), 2 (1000), 3 (1002) or 4 (1003); `focus` is mode 1004;
  `alt_scroll` is set on the alternate screen with mode 1007 and no mouse tracking (the wheel
  then sends arrow keys); `releases` is set while the program's kitty keyboard flags ask for
  event types (only then does a release produce bytes), and the browser sends a `Key` release
  only then (written only when true). The server sends `Modes` whenever it changes, and after
  `Joined` or `Resumed` it sends the latest `Modes` before any diff. It is only a hint: the
  server's encoder decides the bytes, and a release sent anyway is encoded the same way.
- **`Notice`:** the remote program tried a side effect, and the session's policy
  blocked or allowed it. `kind` is `clipboard_write`, `clipboard_read`, `hyperlink`,
  `file_transfer` or `graphics`; `count` is how many since the last notice of that kind (at most
  one a second per kind); `detail` is the latest one's, such as `zmodem` or a link's scheme.
  Notices go to every attached viewer, except those for allowed clipboard writes, which go to
  the controller only.
- **`Notice` of kind `recording`:** under `recording: fail_closed`, the session's
  recording fell behind, and input is paused (`blocked`: what the controller types is dropped,
  never written later), or it caught up and input works again (`allowed`). `count` is 1 and
  there is no `detail`.
- **`Notice` of kind `locking` (the outage model):** under `[outage] locking = "fail_closed"`,
  the server is fenced and input is paused as above (`blocked`), or the kill log is read again and
  input works (`allowed`). `count` is 1 and there is no `detail`. A desktop session sends it on
  its input channel, as it does `recording`.
- **`Notice` of kind `picture` (D6):** a desktop's V or stills attachment, on its input channel:
  its picture is paused, because no `salsa frame` composes the desktop (`blocked`: it was
  detached for falling a second behind the passthrough primary, or its display restarts), or one
  composes again (`allowed`). An attachment made meanwhile is told at once; a passthrough one never
  is. `count` is 1 and there is no `detail`.
- **`Clipboard`** is text the remote program copied (OSC 52) under a policy that
  allows it. It goes to the controller's connection only.
- **`Diff.gap`:** when a congested viewer's diff skips lines, it carries
  `[first_line, count]`: the first skipped line, counting lines scrolled off the primary screen,
  and how many. The client's scrollback shows a faint `--- N lines skipped ---` marker line in
  their place.
- **Input numbering:** `Key.seq` and `Paste.seq` number the input a client sends.
  The client counts the key presses, repeats and pastes it sends in a session from 1, in one
  sequence, and carries on counting across a `Resume`. Releases carry no `seq`, and a new `Open`
  or `Join` starts again at 1. Only the browser page numbers its input, and only while it is the
  session's controller; dev tools and agents send none. The page numbers an input only while its
  typeahead could show predictions soon (a round trip above 8 ms, none measured yet, or a
  numbered input still unacknowledged): a numbered input may cost a diff that carries only its
  ack, so on a short round trip a key costs its echo alone. Numbers skip nothing: an input sent
  without one doesn't take the next.
- **`Diff.echo_ack`** is the highest input `seq` the server wrote to the program at
  least 50 ms before it took this diff's screen (Mosh's echo ack). The client's typeahead judges
  its predictions for that input against the diff's screen. It goes in the controller's diffs
  only, never before the controller's first numbered input. Any diff carries the ack that is
  due by then. When none has, the server sends a small diff (the cursor's position) to carry
  it: 50 ms after it wrote an input the page's typeahead can't predict, and 250 ms after one
  it can (a printable key or Backspace, with no modifier but Shift), which the page confirms
  by its echo; so a line typed at a steady pace is acknowledged by its own echoes.
- **`Diff.colors`** is the screen's current foreground, background and cursor
  colours, `0xRRGGBB`, after the program's OSC 10, 11 and 12 (or the session's theme when it set
  none). It is in every full diff and in any diff where they changed. OSC 4/10/11/12 never reach
  the client as escape sequences: the server resolves changed palette entries and default
  colours into the cells it sends, as RGB SGR, and the client sets its renderer's default
  colours from `colors`.
- **Invalid values:** a `Key.seq`, `Paste.seq` or `Diff.echo_ack` of 0, and a
  `colors` that isn't exactly 3 values each ≤ `0xFFFFFF`, are `invalid_value`.
- `Input` and `Output` (the raw byte stream) are retired: the server answers `Input` with
  `Error{code: "unsupported"}` and never sends `Output`. Their vectors stay.
- A message that fails to decode on channel 3 is a protocol error, as on channel 0, and a message
  in the wrong direction (`Output`, `Diff`, `Modes`, `Notice` or `Clipboard` from the client) is
  too.
- After the server ends a session (`Closed`), terminal frames the client sent before it heard
  `Closed` (a key's release, an `Ack`) may still arrive. The server drops them until the next
  session opens; a channel-3 frame on a connection that never had a session is still a protocol
  error.

## 6b. Desktop sessions (channels 1, 4 and 16)

A desktop session's adapter translates its source protocol (VNC's RFB, or RDP's
graphics pipeline) into one protocol-neutral display stream, and checks each command
before it forwards it. The server forwards only messages that decode; the receiver (the browser's
rects path, or the gateway's `salsa frame`) enforces the display rules below.

**Display (`display/0`, channel 16), server → client only.** Every field is required.

| Type | Message | Fields (tag `name`: type) |
|---|---|---|
| 1 | `Epoch` | 1 `epoch`: uint, ≥ 1 · 2 `reason`: string, `start`, `resize`, `refresh` or `reset` |
| 2 | `CreateSurface` | 1 `surface`: uint, 1–65535 · 2 `width`: uint, 1–8192 · 3 `height`: uint, 1–8192 |
| 3 | `Codec` | 1 `surface`: uint, 1–65535 · 2 `codec`: uint, 1 (`zstd-raw`), 2 (`uncompressed`), 3 (`planar`), 4 (`clearcodec`), 5 (`progressive`), 6 (`alpha`), 7 (`avc420`), 8 (`avc444`), 9 (`avc444v2`), 10 (`bitmap`), 11 (`remotefx`), 12 (`nscodec`) or 13 (`jpeg`) · 3 `x`: uint, ≤ 8191 · 4 `y`: uint, ≤ 8191 · 5 `width`: uint, 1–8192 · 6 `height`: uint, 1–8192 · 7 `payload`: bytes, non-empty |
| 4 | `SurfaceToSurface` | 1 `source`: uint, 1–65535 · 2 `rect`: uints, exactly 4 (x, y, width, height; x and y ≤ 8191, width and height 1–8192) · 3 `destination`: uint, 1–65535 · 4 `points`: uints, an even count from 2 to 512 (x, y pairs, each ≤ 8191) |
| 5 | `FrameBegin` | 1 `frame`: uint, ≥ 1 |
| 6 | `FrameEnd` | 1 `frame`: uint, ≥ 1 |
| 7 | `Layout` | 1 `width`: uint, 1–8192 · 2 `height`: uint, 1–8192 |
| 8 | `DeleteSurface` | 1 `surface`: uint, 1–65535 |
| 9 | `MapSurfaceToOutput` | 1 `surface`: uint, 1–65535 · 2 `x`: uint, ≤ 8191 · 3 `y`: uint, ≤ 8191 |
| 10 | `SolidFill` | 1 `surface`: uint, 1–65535 · 2 `color`: bytes, exactly 3: R, G, B · 3 `rects`: uints, 4–1024 values in fours (x, y, width, height; x and y ≤ 8191, width and height 1–8192) |
| 11 | `SurfaceToCache` | 1 `surface`: uint, 1–65535 · 2 `slot`: uint, 1–25600 · 3 `rect`: uints, exactly 4, as `SurfaceToSurface.rect` |
| 12 | `CacheToSurface` | 1 `slot`: uint, 1–25600 · 2 `surface`: uint, 1–65535 · 3 `points`: uints, an even count of 2–512, as `SurfaceToSurface.points` |
| 13 | `EvictCache` | 1 `slot`: uint, 1–25600 |
| 14 | `Packed` | 1 `data`: bytes, non-empty: the next bytes of the attachment's zstd stream, which unpack to exactly one display message · 2 `count`: uint, optional, 1–4096: with it, `data` unpacks to that many display messages, each after its length |
| 15 | `CodecPart` | 1 `codec`: uint, as `Codec.codec` · 2 `payload`: bytes, non-empty: the first bytes of the next `Codec`'s payload (rule 9) |

- **`Packed` (type 14) and `pack`.** An `Open`, `Join` or `Resume` with `pack: zstd` (any other
  value is `invalid_value`) asks for the attachment's codec payloads packed. The server then may
  send any `Codec` as a `Packed` whose `data` is the next bytes of one zstd stream (RFC 8878) for
  the attachment: one frame, begun at the attachment's first `Packed`, with a window of at most
  1 MiB, flushed at the end of each `Packed`, so that each one's bytes unpack, there and then, to
  exactly the one message it carries. The edge packs the uncompressed, Planar, ClearCodec,
  Progressive and Alpha codecs, as a `Codec` or a `CodecPart` (level 3, a 256 KiB window), and begins the stream with a `Packed`
  of at least 18 bytes, a frame header's most; it never packs H.264, `zstd-raw` or any other
  message, which come as they are, in order with the packed ones. A new attachment (an `Opened`,
  `Joined` or `Resumed`, a continuing resume's too) is a new stream. The client unpacks each
  `Packed` as it comes, before the display rules, which see the message it carries; a `Packed`
  that doesn't unpack to one message of at most 1 MiB, or that carries a `Packed`, breaks the
  client's display. `display_seq` counts a `Packed` as the one message it carries. The browser
  asks for it on every desktop attachment; a recording, `salsa frame` and the stream a client
  that didn't ask gets never hold a `Packed`.
  - **Many in one (`count`, `Hello.packed_many`).** To a client whose `Hello` said
    `packed_many`, the server may send the payloads of a batch that stand one after another
    as one `Packed` with a `count`: its `data` unpacks to `count` display messages, none of
    them a `Packed`, each as its length (a u32, little-endian) and then its bytes, 1 MiB at
    most in all. The stream of such an attachment has a window of at most 2 MiB (the edge's is
    2 MiB; a payload by itself still comes as a `Packed` with no `count`, in the same stream).
    A `Packed` that doesn't unpack to exactly `count` messages breaks the client's display,
    and `display_seq` counts it as `count` messages. Why: xrdp draws a frame as 64 × 64 tiles,
    a command each, and a `Packed` for each of a dragged window's 900 changed tiles a second
    was 20 bytes of every 110, the message's own and a block of the stream's; and a window
    that comes back to where it was a second ago draws what it drew there, which 256 KiB of
    stream no longer holds. The same five seconds of a drag: 799 kbit/s one in a `Packed`
    with 256 KiB, 394 so.
  - Why: RDP's graphics channel comes compressed with ZGFX (about 2.5 MB of history), which the
    gateway takes off to check every command. Without it a browser got 1.4 to 1.9 times the
    bytes the target sent (the hosts' fixtures); packed, Windows Server 2025's drag fixture is
    335,217 bytes of 700,738, under the 380,756 Windows sent.
- `Epoch` resets everything: the surfaces, the cache, ClearCodec's state and every surface's
  Progressive state. Epochs count from 1 per session.
  `start` is the session's first, `resize` follows a change of the source's size, `refresh`
  gives every viewer a fresh full frame when one joins or resumes, and `reset` follows
  the target's in-channel reset of its graphics pipeline, after the gateway's re-advertise or on
  the target's own. Any other reason is `invalid_value`.
- **`zstd-raw` (codec 1):** the payload is one zstd frame (RFC 8878) whose content is the rect's
  pixels, rows top to bottom, 4 bytes each: R, G, B, A.
- **`uncompressed` (codec 2):** exactly width × height × 4 bytes, rows top to bottom,
  each pixel B, G, R and a fourth byte the output ignores: RDP's `PIXEL_FORMAT_XRGB_8888` and
  `ARGB_8888` bytes as GFX sends them.
- **`planar` (codec 3):** one RDP 6.0 bitmap stream (MS-RDPEGDI 2.2.2.5.1), as GFX's
  `RDPGFX_CODECID_PLANAR` (0x000A) carries it, rows top to bottom. Its alpha plane, if any, is
  ignored: the output is opaque.
- **`clearcodec` (codec 4):** one ClearCodec bitmap stream (MS-RDPEGFX 2.2.4.1) for the
  rect, as GFX's `RDPGFX_CODECID_CLEARCODEC` (0x0008) carries it. Its decoder's V-bar and glyph
  caches belong to the epoch, not to a surface.
- **`progressive` (codec 5):** one RemoteFX Progressive bitmap stream (MS-RDPEGFX
  2.2.4.2), as `WireToSurface2` carries it (`RDPGFX_CODECID_CAPROGRESSIVE`, 0x0009). Its rect is
  its whole surface: the stream itself names the tiles and regions it draws. Its decoder keeps
  each tile's state by surface.
- **`alpha` (codec 6):** one Alpha bitmap stream (MS-RDPEGFX 2.2.4.3,
  `RDPGFX_CODECID_ALPHA`, 0x000C). It carries opacity only, and the output is opaque, so it
  changes no pixel.
- **`avc420` (codec 7):** one `RFX_AVC420_BITMAP_STREAM` (MS-RDPEGFX 2.2.4.4), as GFX's
  `RDPGFX_CODECID_AVC420` (0x000B) carries it, with the gateway's SPS: `numRegionRects` (u32 LE),
  that many `RDPGFX_RECT16` (left, top, right, bottom, u16 LE each, right and bottom exclusive),
  that many quantQuality pairs (2 bytes each), then one H.264 access unit in Annex B form (start
  codes): the *view*. An `avc420` payload's one view is a *main view*.
- **`avc444` (codec 8) and `avc444v2` (codec 9):** one `RFX_AVC444_BITMAP_STREAM`
  (MS-RDPEGFX 2.2.4.5, `RDPGFX_CODECID_AVC444`, 0x000E; 2.2.4.6, `RDPGFX_CODECID_AVC444v2`,
  0x000F). A u32 LE `streamInfo`, whose low 30 bits are `cbAvc420EncodedBitstream1` and top 2 bits
  `LC`, then one or two AVC420 bitmap streams as `avc420`'s:
  - LC 0: the main view in the first `cbAvc420EncodedBitstream1` bytes, then the *auxiliary view*;
  - LC 1: the main view alone; LC 2: the auxiliary view alone. For both,
    `cbAvc420EncodedBitstream1` is 0 or the rest's length;
  - LC 3 is invalid.

  The two codecs differ only in the auxiliary view's layout, which no receiver draws: browsers and
  `salsa frame` show the main view (4:2:0). A `Codec`'s rect for an avc codec is `WireToSurface1`'s
  `destRect`, which lies within the surface (rule 5); it doesn't bound the region rects.
- **`bitmap` (codec 10):** one bitmap of a Bitmap Update (MS-RDPBCGR
  2.2.9.1.1.3.1.2.2, `TS_BITMAP_DATA`) from an RDP host that draws without the graphics pipeline.
  A 6-byte header: the bitmap's width and height (u16 LE each, 1–8192), its bits per pixel (u8:
  15, 16, 24 or 32) and a flags byte (1 compressed, 0 not); then its data, rows bottom to top, as
  the update's `bitmapDataStream` carries it without a compression header. Compressed, it is
  Interleaved RLE (MS-RDPBCGR 2.2.9.1.1.3.1.2.4) below 32 bpp and an RDP 6.0 bitmap stream
  (MS-RDPEGDI 2.2.2.5.1) at 32; uncompressed, exactly width × height pixels: RGB555 or RGB565 (u16
  LE), or B, G, R, or B, G, R and an ignored byte. The rect is drawn from the bitmap's top-left
  corner: the bitmap is at least as wide and as high as the rect. Only `salsa frame` draws it: a
  session whose host sends it is served as V (`design/display-and-media.md` §2.7), and the browser's
  player shows such a recording by its video.
- **`remotefx` (codec 11):** one RemoteFX message (MS-RDPRFX 2.2.2), as a
  legacy host's Set or Stream Surface Bits (MS-RDPBCGR 2.2.9.2.1, 2.2.9.2.2) or GFX's
  `RDPGFX_CODECID_CAVIDEO` carries it: header blocks (which may come only in a stream's first
  message), then at least one frame, each a region and a tileset. A tile lies at the rect's top-left
  plus 64 times its indices, and draws where both a region rect (from the rect's top-left; a region
  with none covers the whole rect) and the rect cover it. Only `salsa frame` draws it: a session
  whose host sends it is served as V, and the browser's player shows such a recording by its video.
- **`nscodec` (codec 12):** one NSCodec bitmap of a legacy host's Set or
  Stream Surface Bits. A 4-byte header: the bitmap's width and height (u16 LE each, 1–8192); then
  an NSCodec bitmap stream (MS-RDPNSC 2.2.1) of that size, its rows bottom to top (as FreeRDP's
  client draws a host's NSCodec surface bits). The rect is drawn from the bitmap's top-left corner: the bitmap is at least as wide and as high as the rect. Only `salsa frame` draws
  it, as `bitmap`'s.
- **`jpeg` (codec 13, Tight's JPEG):** one JPEG image (ITU T.81, JFIF) of exactly the rect's
  size, as a VNC server's Tight JPEG rect carries it (rfbproto's Tight, compression control 9).
  Its frame is baseline, extended or progressive Huffman (SOF0, SOF1 or SOF2) of 8 bits, with 1
  (greyscale) or 3 (YCbCr) components. A person's vnc session asks its server for it while a
  passthrough primary on the LAN watches (`design/display-and-media.md` §6); an agent's never does.
- Any other `codec` is `invalid_value`.
- `SurfaceToSurface` copies `rect` of `source` to each point of `destination`, as if through a
  temporary buffer: VNC's CopyRect.
- **`Layout`, `DeleteSurface` and `MapSurfaceToOutput`** are RDP's `ResetGraphics`,
  `DeleteSurface` and `MapSurfaceToOutput`: a layout epoch's output and the surfaces placed on
  it (rule 2).
- **`SolidFill`, `SurfaceToCache`, `CacheToSurface` and `EvictCache`** are RDP's fills
  and its bitmap cache. `SolidFill` paints each rect of the surface with the colour, opaque.
  `SurfaceToCache` copies the rect's pixels into the slot, `CacheToSurface` copies the slot's
  bitmap to each point of the surface, and `EvictCache` empties the slot (rule 7).
- In vectors, `rects`, `rect` and `points` are arrays of numbers, and `color` and `payload` are
  hex. The codec doesn't
  decompress: a vector's payload is any valid zstd frame.

**Cursor (channel 4), server → client only.**

| Type | Message | Fields (all required) |
|---|---|---|
| 1 | `CursorShape` | 1 `width`: uint, 0–256 · 2 `height`: uint, 0–256 · 3 `hot_x`: uint · 4 `hot_y`: uint · 5 `pixels`: bytes |
| 2 | `CursorPosition` | 1 `x`: uint, ≤ 8191 · 2 `y`: uint, ≤ 8191 |
| 3 | `Act` | 1 `kind`: string, required · 2 `x`, 3 `y`: uint, ≤ 8191, optional, both or neither · 4 `button`: uint, optional, 1, 2 or 4 · 5 `count`: uint, optional, 1–4,096 · 6 `path`: uints, optional · 7 `dx`, 8 `dy`: sint, optional, −8,191–8,191 · 9 `keys`: string, optional, 1–64 characters (only `kind` is required) |

Either width and height are both 0, with `hot_x` and `hot_y` 0 and `pixels` empty: no cursor is
shown. Or both are ≥ 1, with `hot_x` < width, `hot_y` < height, and `pixels` exactly width ×
height × 4 bytes (RGBA, rows top to bottom). The decoder checks these cross-field rules after
`missing_field`, as `AuthPrompt`'s echo count.

A pixel of transparent white, (255, 255, 255, 0), inverts what is under it: an XOR cursor's
inverted pixel, as RDP's AND and XOR masks give it. Every other pixel with alpha 0 is clear, and a
server sends those as (0, 0, 0, 0). A client that can't invert shows the pixel clear; the browser
draws a shape with one over the desktop (design/display-and-media.md §9).

`CursorPosition` is where the pointer is, in desktop pixels, after a pointer input that
moved it, whoever drove it. The server sends it to every attached viewer but the one whose own
input moved it there, at most once per 33 ms per session (the newest position, so the last one
always arrives), and the last one to a viewer that attaches, after the last `CursorShape`. The
viewer whose input moved it knows where its pointer is and draws no other while it controls:
it is sent the position once it controls no longer (after the `Lease` that says so). One kind of viewer is the exception: an agent's
live view gets no cursor message while a person holds the session's lease, and the last shape
and position when the hold ends (§7a, "The hold"). A coordinate over 8191 is `invalid_value`. A client
draws it only while it doesn't control the session.

`Act` is one action of a watched agent's act, as it goes: what a watcher's
overlay shows of it. `kind` is the action's (`click`, `down`, `up`, `drag`, `scroll`, `key`,
`key_down`, `key_up`, `type`, `type_secret`), or `target`: Follow along's (§6e), where the next
pointer action will act, sent that long ahead of it. The other fields are those its kind has: `x`
and `y` where it acts, in desktop pixels; `button` as `Pointer.buttons`' bit; `count` a click's
count, or how many characters a `type` typed (never the text: the picture shows what it shows); a
drag's `path` as x, y, x, y… (2–64 points, each ≤ 8191); a scroll's notches `dx` and `dy` (right and
down positive); a key's or a chord's name as a person reads it, in `keys` (`Ctrl+S`). A
`type_secret` has no field but `kind`. Another `kind`, a value out of its range, an odd `path` or
one of the wrong length, or `x` without `y` (checked after `missing_field`) is `invalid_value`; a
decoder doesn't check which fields a kind has. The server sends it to every attached viewer that
gets cursor messages, just before the action's input goes, and to no one when no one watches. A
client shows it only while it doesn't control the session.

**Input (channel 1).**

| Type | Message | Direction | Fields |
|---|---|---|---|
| 1 | `Pointer` | client → server | 1 `x`: uint, ≤ 8191 · 2 `y`: uint, ≤ 8191 · 3 `buttons`: uint, 0–7: the buttons held, 1 left, 2 middle, 4 right (all three required) · 4 `wheel`: uint, optional: one notch at (x, y), 1 up, 2 down, 3 left, 4 right · 5 `seq`: uint, optional at decode, ≥ 1 · 6 `dx` and 7 `dy`: sint, optional, both or neither, each −8191–8191: relative motion under pointer lock |
| 2 | `KeySym` | client → server | 1 `keysym`: uint, 1–0x1FFFFFFF (an X keysym) · 2 `down`: bool (both required) · 3 `code`: uint, optional: the set-1 scancode of the key that made it, as `Scancode.code` (the VNC keyboard extensions) |
| 3 | `Notice` | server → client | as the terminal channel's `Notice` (§6a). Desktop sessions send kinds `recording`, `locking` and `picture`, and the two clipboard kinds below |
| 4 | `Scancode` | client → server | 1 `code`: uint, a PC/AT set-1 scancode: a make code 0x01–0x7F, or 0xE001–0xE07F for a key with the 0xE0 prefix · 2 `down`: bool (both required) |
| 5 | `Sync` | client → server | 1 `locks`: uint, required, 0–15: bit 0 Scroll Lock, bit 1 Num Lock, bit 2 Caps Lock, bit 3 Kana Lock, each set when that lock is on (a `vnc` session's from the VNC keyboard extensions) |
| 6 | `Resize` | client → server | 1 `width`: uint, even, 200–8192 · 2 `height`: uint, 200–8192 · 3 `scale`: uint, 100–500 (all required) |

- Values outside these rules are `invalid_value`.
- **`Resize`**: the desktop this attachment's page now wants, with its scale, as
  `Open.size` and `Open.scale` would ask for it. An odd width, a side outside 200–8192 or a scale
  outside 100–500 is `invalid_value`, and a missing field `missing_field`: the connection closes
  with 4000, as for any message that fails to decode; on a datagram it is refused as any
  non-motion message is.
  - **The browser** sends it for an `rdp` session it opened, while attached: once its desktop box
    and device pixel ratio have held a new request for 250 ms (a drag sends one), when the request
    differs from the last one asked (the `Open`'s or the last `Resize`'s). Never for a `vnc`
    session or a joined one.
  - **The edge** passes the controller's to a person's desktop session; a viewer's gets
    `not_controller` (at most once a second) and goes nowhere, and an agent's session's goes
    nowhere, even from the person holding its lease. Nothing is audited.
  - **The RDP adapter** keeps only the newest and asks the host on the Display Control channel
    (MS-RDPEDISP), one layout in flight, which ends at the host's next `ResetGraphics` or after
    5 s. The host's answer reaches the display stream as any resize does: an `Epoch` with reason
    `resize` and a `Layout` of the new size over passthrough, a new `VideoConfig` over V. A host
    without the channel, and a `vnc` session, keep their size.
- `Pointer` positions are surface pixels. The server clamps them to the source's framebuffer,
  since a client may be one epoch behind after a resize. Every `Pointer` carries the buttons
  held, so a press or release carries its position.
- **`Pointer.dx` and `dy`: pointer lock.** A `dx` without a `dy`, or the reverse, is
  `invalid_value`, checked after `missing_field`.
  - **The browser,** while it has locked the pointer (in its own full screen, when asked), sends
    every `Pointer` with both: the motion since its last `Pointer`, in desktop pixels (summed
    over the 4 ms it coalesces), and (0, 0) on a press, a release or a wheel notch. Its `x` and
    `y` are where it draws the cursor: the last position plus the motion, kept on the desktop.
    These go on the main stream, never as datagrams, since a lost one would lose motion.
  - **The edge** passes them on as any `Pointer`.
  - **The RDP adapter,** for a host that takes relative input (its Input capability set has
    `INPUT_FLAG_MOUSE_RELATIVE`, MS-RDPBCGR 2.2.7.1.6), sends the motion and the buttons as
    fast-path relative mouse events (2.2.8.1.2.2.7), and a wheel notch as it does without the lock;
    its next position without them is sent even if it hasn't changed. A person's rdp session
    announces relative input (RDP 10.12 and `RNS_UD_CS_RELATIVE_MOUSE_INPUT`); an agent's doesn't.
    For any other host, and in a `vnc` session, the position is used, as without the lock.
- **`Pointer.seq` and motion on datagrams**. A `seq` of 0 is `invalid_value`.
  - **The browser** numbers every `Pointer` it sends in an attachment 1, 2, 3, …, presses,
    releases, wheel notches and motion alike, from 1 after each `Opened`, `Joined` and `Resumed`.
    Motion (a `Pointer` with the buttons of the last one sent and no `wheel`) goes as a datagram
    over WebTransport (§3a); everything else, and everything over WSS, on the main stream. Motion
    stays coalesced to one `Pointer` per 4 ms, and buttons are never delayed.
  - **The edge,** per attachment, keeps `high`, the greatest `seq` it has passed on, and `held`,
    the buttons of the last `Pointer` it passed on (both 0 at the attachment):
    - a `Pointer` from the main stream is passed on, always and in order; then `held` is its
      buttons and, if it has a `seq`, `high` is the greater of `high` and it;
    - a `Pointer` datagram is passed on only if its `seq` is greater than `high` and its `buttons`
      equal `held`; then `high` is its `seq`. Otherwise it is dropped and counted stale: it is
      older than motion or a button the edge has already passed on, or it belongs after a press or
      release still on its way.
  - So motion older than the last button is dropped, the newest motion wins, and a datagram never
    presses or releases a button. A viewer's datagrams get `not_controller` as its stream's do.
    The number stays at the edge: the adapter's `PointerInput` has none.
- A viewer's `Pointer`, `KeySym`, `Scancode` and `Sync` get `Error{code: "not_controller"}`, at
  most once a second, as terminal input does.
- **`Scancode`** is RDP's physical keyboard: the browser maps `KeyboardEvent.code` to the key's
  set-1 scancode, as Windows numbers it, and sends a press for each keydown (repeats included) and
  a release for each keyup. Keys with the 0xE1 prefix (Pause) have no `Scancode`.
- **An `rdp` session takes both `KeySym` and `Scancode`**. The browser sends `KeySym`
  by default, as in any other desktop session: *translated* mode, where the adapter finds the
  character's key in the server's layout (US), and sends a character the layout lacks, or one
  whose Shift state isn't the server's, as a Unicode key event. In *physical* mode (below) the
  browser sends `Scancode` for keys. Composed text (an IME, an emoji picker, a dead key) goes as
  `KeySym` presses and releases, one pair for each code point, in both modes. A `vnc` session
  takes `KeySym` alone.
- **`KeySym.code`** (the VNC keyboard extensions): the browser adds the set-1 scancode of the key
  that made a keysym (`KeyboardEvent.code`'s, as `Scancode` maps it), in any session, and a
  toolbar key's; composed text has none. A `vnc` session whose server confirmed QEMU's Extended
  Key Event (pseudo-encoding −258) sends a key with a `code` as that message, with the keysym and
  the XT scancode (0xE0nn as 0x80 | nn), and QEMU types the key in the guest's layout; a key with
  none, and every key before the confirmation or to a server without it, goes as a KeyEvent. An
  `rdp` session ignores it (its physical mode sends `Scancode`). An out-of-range `code` is
  `invalid_value`.
- **The keyboard modes.** The browser decides an `rdp` session's mode at its `Open`, and
  keeps it for the session. *Physical* (`Scancode` for keys) when it knows the keyboard's layout,
  from Chromium's `navigator.keyboard.getLayoutMap()` or the user's setting, and it sends that
  layout as `Open.keyboard`; *translated* (`KeySym`) when it doesn't, with no `Open.keyboard`.
  The app's Preferences (Keyboard layout: a layout, or Translated) choose either. In a session whose layout isn't `us`, the adapter
  sends every printable `KeySym` as a Unicode event, since the US table would mistype it; named
  keys still go as their scancodes. A page that joins or takes over a session types translated.
- **`Sync`** is RDP's `TS_SYNC_EVENT`: it *sets* the server's lock states, in order with
  the keys. The browser sends one each time the desktop takes the keyboard, before the first key
  or pointer event after it that isn't a lock key's own, with that event's lock states.
  - **A `vnc` session** (the VNC keyboard extensions): the browser sends it for a `vnc` desktop it
    opened too, and again before an event whose lock states differ from the last it sent. VNC has
    no message that sets a lock, so the adapter asks a person's session for QEMU's LED state
    (pseudo-encoding −261), and toggles each of Caps, Num and Scroll Lock that differs from the
    server's, its key pressed and released, at the `Sync` and before the controller's next press
    (so a lock changed on the server is set back to the page's). A lock key the controller
    presses toggles both sides. A server that never reports its LED state (x11vnc) gets nothing.
- **Clipboard notices**: a blocked clipboard transfer (§6d) is a `Notice` with action
  `blocked`, sent to the controller's connection only, at most one a second per kind (`count`
  adds up the rest):

  | `kind` | `detail` | Meaning |
  |---|---|---|
  | `clipboard_to_remote` | `policy` | the target's policy doesn't accept pastes, or a paste's text |
  | `clipboard_to_remote` | `size` | the text is over the target's `clipboard_max_bytes` |
  | `clipboard_to_remote` | `unsupported` | the desktop has no clipboard channel |
  | `clipboard_from_remote` | `policy` | the target's policy doesn't allow copying out |
  | `clipboard_from_remote` | `size` | the copied text is too large |
  | `clipboard_from_remote` | `rate` | the desktop copied again within 500 ms |
  | `clipboard_to_remote`, `clipboard_from_remote` | `dlp` | the server's DLP webhook didn't allow the transfer, or didn't answer in time |

  **The rich clipboard's formats** (§6d's `Rich`): a notice about the HTML or the image alone
  names it, as `REASON:html` or `REASON:image` (`size:image`, `policy:html`,
  `unsupported:image`); the bare reason is about the text, or the whole transfer. A format over
  its limit (the text or HTML over `clipboard_max_bytes`, the image over
  `clipboard_max_image_bytes`, or beyond the RDP adapter's 3840 × 2160 pixels) is left out and
  the rest goes on, with a `size:FORMAT` notice for the format left out; a format the target's
  `clipboard_formats` doesn't take is left out silently. Only a transfer with nothing left is
  refused: `size:FORMAT` if a format was left out for its size, else `policy:FORMAT`. A desktop
  that can't take a format (VNC an image) sends `unsupported:FORMAT`, and a target's copy whose
  image the adapter can't read `unsupported:image`. The DLP webhook (`[dlp]`) decides what is
  left, whole: its refusal is `dlp`, or `dlp:FORMAT` for a transfer of that format alone.

  A transfer that goes through whole sends no notice. A desktop session's `recording` notices
  still go to every viewer.
- The client reassembles channels 4 and 16 up to 1 MiB a message, and the server reassembles
  channel 1 up to 64 KiB. A frame on channel 4 or 16 from the client is a protocol error, and so
  is a `Notice` on 1.

**The display rules**, which a receiver
enforces on what it receives. `salsa frame` enforces all of them, and so does the browser's
passthrough, rule 8 included, with one difference for H.264: a view the browser's
decoder doesn't decode, or gives no picture for within a second, loses the browser's picture (the
page sends `Lost`) rather than closing the connection, since the browser's decoders have limits of
their own that the stream may not have broken. The browser's rects path keeps a
subset, the single-surface epoch with zstd-raw: no RDP stream reaches it, and a layout message, a
fill or a cache message there breaks rule 2.
1. A viewer's first display message is an `Epoch`, and each `Epoch.epoch` is greater than the
   last.
2. **An epoch's shape.** After an `Epoch`, no surface and no output exist. The first message
   after the `Epoch` decides the epoch's shape:
   - **single-surface** (VNC): a `CreateSurface`. It makes a surface, opaque black (0, 0, 0,
     255), and that surface is the output. A second `CreateSurface`, a `Layout`, a
     `DeleteSurface`, a `MapSurfaceToOutput`, a `SolidFill`, a `SurfaceToCache`, a
     `CacheToSurface` or an `EvictCache` in the epoch is invalid.
   - **layout** (RDP): a `Layout`. It makes the output, opaque black, at its size.
     - Another `Layout` resizes the output and turns it black. Surfaces, their pixels and their
       places survive it.
     - `CreateSurface` makes a surface, opaque black. `MapSurfaceToOutput` places it with its top
       left at (x, y) of the output; placing it again moves it. `DeleteSurface` removes it.
     - The output shows black where no placed surface covers it. Where placed surfaces overlap,
       it shows the one placed last. Pixels beyond the output's edge aren't shown.
     - At most 256 surfaces exist at once, and their areas sum to at most 33,554,432 pixels (8192
       × 4096). A `CreateSurface` for a surface that exists is invalid.
3. `Epoch` and `Layout` come outside frames, and so does a single-surface epoch's `CreateSurface`.
   In a layout epoch, `CreateSurface`, `DeleteSurface` and `MapSurfaceToOutput` may come inside or
   outside a frame, and so may `SurfaceToCache` and `EvictCache`. `Codec`, `SurfaceToSurface`,
   `SolidFill` and `CacheToSurface` come only inside one.
4. `FrameBegin.frame` is greater than the last frame's. Frames don't nest, and `FrameEnd.frame`
   is the open frame's.
5. Every surface a message names exists. A frame needs the epoch's output: a single-surface
   epoch's surface, or a layout epoch's `Layout`. A `Codec`'s rect lies within its surface. A
   `SurfaceToSurface`'s rect lies within its source, and the rect placed at each point lies
   within its destination. A `SolidFill`'s rects lie within its surface. A `SurfaceToCache`'s
   rect lies within its surface. A `CacheToSurface`'s slot is filled, and its bitmap placed at
   each point lies within the surface. An `EvictCache`'s slot is filled.
6. A zstd-raw payload decompresses to exactly width × height × 4 bytes. An uncompressed payload
   is exactly width × height × 4 bytes. A planar payload decodes to exactly a width × height
   bitmap. A clearcodec payload decodes, with the epoch's ClearCodec state, to a width × height
   bitmap. A progressive payload's rect is its whole surface (x and y 0, the surface's width and
   height), and it decodes with that surface's Progressive state. An alpha payload decodes for a
   width × height bitmap. A bitmap payload's header is one (codec 10), its bitmap at least as wide and as high as the
   rect, and its data decodes to exactly that bitmap. A remotefx payload is a RemoteFX message of at
   least one frame whose tiles decode, each tile's quantization in its tileset. An nscodec
   payload's header is one, its bitmap at least as wide and as high as the rect, and its stream
   decodes to exactly that bitmap. A jpeg payload starts with SOI, its frame header is one of codec 13's, its
   size is the rect's, and it decodes. An avc payload is its codec's bitmap stream, with at most
   8,192 region rects a view, each within its surface. Each view's access unit holds only NAL
   units of types 1, 5, 6, 7, 8, 9, 10, 11 and 12, and one picture: at least one slice, all IDR or
   none. Each SPS describes a progressive 8-bit 4:2:0 picture of profile 66, 77 or 100 (for 100,
   without `qpprime_y_zero_transform_bypass_flag`), at a level of at most 5.2, with at most 16
   reference frames. Its macroblocks are its surface's sides rounded up to 16 (its width may be
   rounded up to 32 instead, as Windows' AVC444v2 pads it), at most 36,864 of them, and its
   picture (the macroblocks less the frame cropping) covers the surface. The view decodes.
7. **The cache** (layout epochs).
   - Slots are 1–25,600. A `SurfaceToCache` into a filled slot replaces its bitmap.
   - The bitmaps' bytes (width × height × 4 each) sum to at most 104,857,600: MS-RDPEGFX
     3.3.1.4's 100 MB cache. A `SurfaceToCache` that would pass it is invalid.
   - The cache survives `Layout` and `DeleteSurface`.
8. **H.264 on a surface** (layout epochs).
   - A surface's views form one H.264 stream, decoded in the order they arrive by one decoder of
     that surface.
   - Its first view is an IDR access unit with an SPS and a PPS.
   - Each view gives one picture. Each region rect of a main view's picture is copied to the
     surface at the same place. An auxiliary view's picture isn't drawn.
   - An `Epoch` ends every surface's stream; a `DeleteSurface`, or a `CreateSurface` that
     replaces the surface, ends that surface's. A `Layout` ends none.
9. **Codec parts.** A codec payload over one message's 1,048,512 bytes comes as `CodecPart`s of
   its first bytes, each with the next, then its `Codec` with the rest. A `CodecPart` comes inside
   a frame, and the message after it is a `CodecPart` or a `Codec` of its codec. The receiver
   joins their payloads in order, the `Codec`'s last, to at most 16 MiB (16,777,216 bytes), and
   applies the `Codec` with the joined payload to every other rule. (Why: RDP's hosts may send a
   codec payload over 1 MiB, such as FreeRDP's shadow server's whole screen as one bitmap, while
   a message stays within a recording's record and the client's 1 MiB reassembly.)

**What survives what.** An `Epoch` resets everything: the surfaces, the cache, ClearCodec's state,
every surface's Progressive state and every surface's H.264 stream (rule 8). A `Layout` resets
none of them: RDP's clients keep them through a `ResetGraphics`, and Windows relies on it. A
`DeleteSurface` drops that surface's Progressive state and ends its H.264 stream.

A client that receives a message breaking a rule closes the connection with 4000 (`bad display
stream: RULE`). A viewer that joins or resumes gets no display message before an `Epoch`, and
cursor messages at once (a live view held during a take-over gets them at the hand-back: §7a);
after an `Epoch`, a client keeps showing its last picture until the new
epoch's first `FrameEnd`.

## 6c. Video (channel 17)

Two sandboxed processes per desktop session turn the adapter's display stream into
video: `salsa frame` composes the picture and checks every display rule again, and `salsa encode`
encodes it, without ever parsing a byte the target sent. The browser's display
worker decodes it with WebCodecs. The stream's codec is the session's (`video`, §3): AV1, or
H.264 from a server built with its H.264 encoder (and from a GPU's NVENC).

**Video (`video/0`, channel 17), server → client only.** Every field is required but
`VideoConfig.color`, `VideoFrame.after` and `coded`, and `Exact.fresh`.

| Type | Message | Fields (tag `name`: type) |
|---|---|---|
| 1 | `VideoConfig` | 1 `codec`: string, a WebCodecs codec string (below) · 2 `width`: uint, 1–8192 · 3 `height`: uint, 1–8192 · 4 `picture_width`: uint, 1–`width` · 5 `picture_height`: uint, 1–`height` · 6 `color`: string, `bt709-full` or `bt601-limited`, optional |
| 2 | `VideoFrame` | 1 `frame`: uint, ≥ 1 · 2 `key`: bool · 3 `refine`: bool · 4 `data`: bytes, non-empty · 5 `after`: uint, ≥ 1, optional · 6 `coded`: bytes, optional: 1 to 64 rects of 8 bytes |
| 4 | `Exact` | 1 `x`: uint, ≤ 8191 · 2 `y`: uint, ≤ 8191 · 3 `width`: uint, 1–8192 · 4 `height`: uint, 1–8192 · 5 `data`: bytes, non-empty · 6 `fresh`: bool, optional · 7 `zstd`: bool, optional |
| 5 | `Screen` | 1 `width`: uint, 1–8192 · 2 `height`: uint, 1–8192 · 3 `tiles`: uints, in fives (x, y, width, height, bytes), 1 to 4,096 fives · 4 `data`: bytes, as many as the tiles' `bytes` |
| 3 | `Still` | 1 `source`: uint, the display frame it shows · 2 `width`: uint, 1–8192 · 3 `height`: uint, 1–8192 · 4 `surface_width`: uint, 1–8192, ≥ `width` · 5 `surface_height`: uint, 1–8192, ≥ `height` · 6 `reason`: string, `join`, `behind`, `stills` or `budget` · 7 `data`: bytes, non-empty, a JPEG |

- Values outside these rules are `invalid_value`. The decoder checks the picture against `width`
  and `height` after `missing_field`, as `CursorShape`'s rules.
- **`VideoConfig` starts a stream.** The canvas takes `width` × `height`: the desktop's surface
  size. It may come some time ahead of the stream's key frame (a session's first, which the
  gateway sends as soon as its encoder is made, while the target draws its first picture): the
  client makes its decoder and sizes its canvas meanwhile. Each decoded frame's top-left `picture_width` × `picture_height` pixels are drawn over the
  whole canvas. The picture is smaller than the surface only when the gateway scales down a
  desktop larger than the gateway encodes (3840 × 2160, or 2160 × 3840 portrait). `codec` is the
  WebCodecs codec string, which the client configures its decoder with. One of three forms, and
  anything else is `invalid_value`: AV1's `av01.P.LLT.DD` (the profile, 0–2; the level's index,
  two digits, 00–31; the tier, `M` or `H`; the bit depth, `08`, `10` or `12`: `av01.0.08M.08`);
  VP9's `vp09.PP.LL.DD` (the profile, 00–03; the level, two digits; the bit depth); or H.264's
  `avc1.` and six lowercase hex digits (the SPS's `profile_idc`, constraint flags and
  `level_idc`).
- **`VideoConfig.color`**: how the stream's YUV maps to RGB, which the client
  configures its decoder with (`VideoDecoderConfig.colorSpace`), whatever the stream's VUI says.
  `bt709-full` is primaries BT.709, transfer sRGB, matrix BT.709 and full range: `salsa encode`'s.
  `bt601-limited` is the same primaries and transfer, matrix SMPTE 170M (BT.601's) and limited
  range: the GPU encode broker's, as NVENC converts RGB. Absent means `bt709-full`, and the
  canonical encoding writes it only when it is `bt601-limited`; in vectors' JSON it appears only
  then too. Any other value is `invalid_value`.
- **`VideoFrame`:** `data` is one access unit of the config's codec, as its WebCodecs decoder
  takes it with no `description`: an AV1 temporal unit (its OBUs in the low-overhead format,
  each with its size), a VP9 frame, or an H.264 access unit in Annex B form (start codes). A
  key frame is one a decoder can start at, and begins with the stream's headers: an AV1 key
  frame with its sequence header, an H.264 IDR with its SPS and PPS. `refine` marks the same picture encoded again at a
  higher quality, once the screen stops changing: it carries no new content. `frame` counts from 1
  per session, across configs. `after` is set on a frame stream's droppable access unit alone
  (§3a), and names the frame it follows: a client decodes it right after that one or drops it,
  so rule 3 never sees one out of its place. `coded` names the parts of the picture the access
  unit codes: each rect is four big-endian 16-bit numbers, x, y, width and height in picture
  pixels, width and height at least 1 (anything else, or a length that isn't 8 to 512 in
  eights, is `invalid_value`). Everywhere outside them it decodes to what the access
  unit before it does (to within a level in a few samples at block edges, the decoder's
  deblocking), so a client that drew that one may draw these parts alone. Without
  `coded` it is the whole picture (every key frame is).
- **`Exact`**: a part of the desktop as it is, pixel for pixel: a PNG (RGB at 8 bits, or a
  palette of up to 256 colours at 1, 2, 4 or 8 bits) of `width` × `height`, drawn at (`x`, `y`) of the surface over what the video shows there.
  With `zstd` (only to a client that said `Hello.exact_zstd`) `data` is no PNG but one zstd
  frame whose content is the part's pixels, `width` × `height` × 4 bytes of R, G, B and 255,
  rows top to bottom: a `zstd-raw` payload (§6b), under its rules (the frame states its content
  size, exactly the part's, and asks for no window over 1 MiB beyond it). A client that can't
  unpack one drops the part, as it drops a PNG that doesn't decode. Such a part is a
  rectangle of up to 2 MiB of pixels, where a PNG is a run of at most 512 × 64: a page's
  lines are the same glyphs again lines apart, which zstd's window reaches and a PNG's
  doesn't. A video's
  picture of a still screen is as sharp as its codec makes it, which is not the screen (its
  colour is at half the resolution); once the stream's picture is settled, the server sends a
  client that said `Hello.exact` the screen's own pixels, a part at a time, where they are
  text, a window's furniture or a plain background (a part with a photograph's colours stays
  the video's). A small change of a still screen (a key's glyph) comes as an `Exact` alone,
  of the changed rect, with no `VideoFrame` of it: what the decoder shows there is then older
  than the canvas, until a `VideoFrame` codes there. Such an `Exact` says `fresh`: drawing it
  presents a picture, as a `VideoFrame` that is no refinement does, where an `Exact` without
  it only makes exact what the stream already shows. It comes only on a stream whose picture
  is the surface's size, and never before the stream's first key frame. It ends nothing: the decoder goes on from its own
  picture, and a later `VideoFrame` is drawn over an `Exact` where it is `coded`, and nowhere
  else. A client draws an `Exact` after every `VideoFrame` that came before it and before every
  one that came after (whatever order their decoding ends in), and one that draws a
  `VideoFrame` whole (it was hidden, or has no picture of the one before) loses what was exact,
  which the server sends again when the page is seen again.
- **`Screen`**: the desktop's whole picture as it is, ahead of its stream's first `VideoFrame`:
  the `width` × `height` surface in tiles, each one zstd frame of its rect's pixels as the
  display channel's `zstd-raw` is (§6b: rows top to bottom, each R, G, B, A), their frames one
  after another in `data`, in the tiles' order. Each tile is inside the surface, with sides and
  `bytes` of at least 1, and `data` is as long as the tiles say (anything else is
  `invalid_value`, checked after `missing_field`). A session's first picture is otherwise its
  stream's key frame, which the gateway composes and encodes and the client decodes before
  anything shows; where the tiles' bytes cost the link nothing (the opener of a vnc session,
  on a LAN: `docs/design/display-and-media.md` §7.3), the server sends a client that said `Hello.screen` the first frame as the
  adapter translated it, the moment it is whole: ahead of the stream's key frame, which
  follows and is drawn over it, and ahead of the stream's `VideoConfig` too where the encoder
  hasn't said it yet (a `Screen` says its surface's size itself, and takes no decoder). A
  client draws it only before the attachment's first `VideoConfig`, or between a `VideoConfig`
  whose surface is its size and that stream's first `VideoFrame`, on a page that is seen;
  anywhere else it drops it, and tiles that aren't the surface's pixels are no picture. Neither
  breaks a rule: the key frame is then the first picture. It is no frame of the stream (rules
  1 and 2 hold for the `VideoFrame` after it: a `VideoConfig` comes first, and its first frame
  is a key frame), and no `Presented` or `VideoReceived` answers it.
- **`Still`**: a baseline JPEG of the whole desktop from `salsa frame`, fitted into
  1280 × 720 (720 × 1280 upright), drawn over the whole `surface_width` × `surface_height` canvas.
  `reason` says why it came: `join` (the slot waits for its rung's key frame after a `Join`,
  `Resume` or return from `away`, or a live view's release when a person hands back: §7a),
  `behind` (the slot fell behind on the watch rung and rejoins),
  `stills` (the slot's egress is `stills`) or `budget` (the watch rung is off under the server's
  frame budget). The decoder checks the surface after `missing_field`.
- In vectors, `data` is hex, `coded` a list of `[x, y, width, height]`, and `tiles` a list of
  `[x, y, width, height, bytes]`. The codec doesn't parse the access unit, the JPEG, the PNG or
  a tile's zstd frame.
- The client reassembles channel 17 up to 4 MiB a message. A frame on 17 from the client is a
  protocol error.

**The video rules,** which a client enforces on what it receives:
1. An attachment's first channel-17 message is a `VideoConfig`, a `Still` or a `Screen`, and no
   `VideoFrame` comes before a `VideoConfig`.
2. The first `VideoFrame` after each `VideoConfig` has `key` true.
3. `VideoFrame.frame` is greater than the last `VideoFrame.frame` received.
4. The client's decoder accepts the codec and decodes every frame.
5. After a `Still`, a `VideoFrame` comes only after a new `VideoConfig`: a still ends the video
   stream for the client.
6. A `stills` attachment gets no `VideoConfig` and no `VideoFrame`.

A client that sees rule 1, 2, 3, 5 or 6 broken closes the connection with 4000 (`bad video
stream: RULE`). A still that doesn't decode as an image is dropped and counted, not a protocol
error. A V viewer that opens gets nothing on 17 before a `VideoConfig` and a key frame, but a
`Screen` before or between them; one that
joins or resumes may get a `Still` first (§7a). The canvas keeps its last picture until the new
stream's first decoded frame.

**What the server keeps to**: it sends a slot `Still`s only while the slot waits for a
key frame, is a `stills` slot, or is on a watch rung at level `off`. After any still, the slot's
next video message is a `VideoConfig` (the cached one, with its key frame).

## 6d. Clipboard (channel 6)

A desktop session's clipboard.

| Type | Message | Direction | Fields |
|---|---|---|---|
| 1 | `Text` | both ways | 1 `text`: string, required, 1 to 1,048,576 bytes |
| 2 | `Rich` | both ways | 1 `text`: string, optional, 1 to 1,048,576 bytes · 2 `html`: string, optional, 1 to 1,048,576 bytes · 3 `png`: bytes, optional, 9 to 8,388,608 bytes, starting with the PNG signature (`89 50 4E 47 0D 0A 1A 0A`) |

- **Client → server:** the controller's local clipboard, at a paste. The browser sends it before
  the paste's keystroke, and the server hands it to the target before that key.
- **Server → client:** what was copied on the target, for the controller's connection only. No
  other viewer is sent one.
- **`Rich`** is one copy's every format: the text, the HTML and the image a copy brought. It
  holds `html` or `png`, or both; text alone is a `Text`. A `Rich` with neither is
  `missing_field` if it has no text either, else `invalid_value`. Its HTML is a fragment as the
  browser's `text/html` holds it. The server sends a `Rich` only when a format beyond text is left
  after the target's policy: a client that has only `Text` gets text alone.
- An empty `text` or `html`, either over 1 MiB, and a `png` over 8 MiB or without the signature,
  are `invalid_value`.
- The channel opens and closes with a desktop session's others (1, 2, 4, 7, 16 and 17, §4). A frame on
  it at any other time is a protocol error. The server reassembles it up to 2 MiB + 8 MiB + 32
  bytes (a `Rich` at its largest), and so does the client.
- A viewer's `Text` or `Rich` gets `Error{code: "not_controller"}`, at most once a second, as its
  keys do.
- **The server decides every transfer** by the target's policy (`clipboard`: `both`, `to-remote`,
  `from-remote` or `off`; `clipboard_max_bytes` for the text and the HTML; `clipboard_formats`,
  which formats beyond text cross; and `clipboard_max_image_bytes`), and takes a target's copy at
  most once in 500 ms. A format the policy doesn't take is left out; a transfer with no format
  left, or with one over its size, is refused. A refusal is a `Notice` on channel 1 (§6b);
  nothing is sent on channel 6 for it.
- Neither side logs a message's content: the Rust type's `Debug` and the TypeScript port's
  `describeClipboard` print each format's byte count.

## 6e. Feedback (channel 2)

What the client tells the server about its own rendering. Client → server only.

| Type | Message | Fields |
|---|---|---|
| 1 | `Presented` | 1 `frame`: uint, ≥ 1, required |
| 2 | `Received` | 1 `frame`: uint, ≥ 1, required · 2 `held_ms`: uint, optional, 1–250; outside them `invalid_value` |
| 3 | `Visibility` | 1 `state`: string, required, `visible`, `hidden` or `away`; any other value is `invalid_value` |
| 4 | `Lost` | none |
| 5 | `AudioDelay` | 1 `ms`: uint, required, 0–2,000; over 2,000 is `invalid_value` |
| 6 | `VideoReceived` | 1 `frame`: uint, ≥ 1, required · 2 `at_us`: uint, required |
| 7 | `FollowAlong` | 1 `on`: bool, required |
| 8 | `VideoLate` | 1 `frame`: uint, ≥ 1, required · 2 `ms`: uint, required, 1–10,000; outside them `invalid_value` |

- **`Presented{frame}`** says the client has presented the display frame that `FrameEnd.frame`
  names (§6b). A passthrough client sends one after each `FrameEnd` it presents, in order. It may
  skip frames when a later `FrameEnd` is already waiting (fast-forward): acks are cumulative. A
  hidden page presents nothing, and sends `Presented` for each frame it applies.
- **`Received{frame}`** says every message of the display frame that `FrameEnd.frame`
  names has arrived. A passthrough client sends it as each `FrameEnd` arrives, before it applies
  it, and so before that frame's `Presented`; or it holds it back, at most 250 ms, to send it
  with that frame's `Presented` in one message (a WebSocket message, or one write), and says how
  long in `held_ms`. The server takes `held_ms` off the time the `Received` came, but never to
  before the last `Received`'s time or the transport's taking of the frame. The browser holds
  each for at most 25 ms, and sends it alone then, or when the next `FrameEnd` arrives first: a
  frame's feedback is then one message on the wire, not two.
- **The server checks both** for the session's passthrough slot: a `frame` that isn't greater than
  that slot's last `Presented` (or `Received`), or names a frame the server hasn't sent that client,
  closes the connection with 4000 (`bad feedback`). "Sent that client" spans the attachments a
  continuing resume joins (§7a). A `Presented` or `Received` from any other slot is ignored.
- **`Visibility{state}`**: the page is `visible`, `hidden` (by the document's
  visibility), or `away` (hidden for 60 s without a break). The page owns the clock. A client sends
  it at each change, and right after its `Opened`, `Joined` or `Resumed` when the state isn't
  `visible`: every slot attaches `visible`. A state equal to the current one is ignored, and a
  `hidden` while away changes nothing. A passthrough or V slot acts on it (§7a); any other slot's
  (rects, stills, a terminal session's) is only kept. Whatever the slot, it is what says that a
  person watches an agent's session (require_observer): a policy can let an agent's call go only
  while a slot of the session's watchers (a live view's and an unlisted watch's apart) is attached
  and `visible`. A terminal session's page sends `Visibility` for that alone, with `visible` and
  `hidden`; any other feedback message on a terminal's channel 2 is ignored.
- **`Lost`**: the page lost its picture, through a reclaimed video decoder
  (`QuotaExceededError`) or a lost WebGL context. A V slot gets the cached `VideoConfig` and a key
  frame (a held live view, §7a, at the hand-back); a `full` session's passthrough slot becomes V; a `lean` session's starts
  its stream again at an `Epoch` the server asks the target for, where the target resets in-channel
  ("A `lean` primary's own `Epoch`s", §7a), and ends with
  `Closed{reason: "display_lost"}` elsewhere. A rects slot ignores it.
- **Who paces the target's acks**. The server acks the target's frames up to
  the newest frame every pacer of the session has finished, and that frame never falls. `salsa
  frame`'s lag is the time since the server relayed it the oldest `FrameEnd` it hasn't composed
  yet (0 when it has composed them all); *within its second* means under 1,000 ms:

  | Session | Its passthrough slot | Pacers | `pacing` in the dev stats |
  |---|---|---|---|
  | `full` | attached and `visible`, `salsa frame` within its second | the slot's egress pacer | `primary` |
  | `full` | attached and `visible`, `salsa frame` a second or more behind, on a host that makes no `Epoch` when asked | `salsa frame`, and the slot's egress pacer | `both` |
  | `full` | `hidden`, `away`, detached, lapsed, on V, or none | `salsa frame` | `frame` |
  | `lean` | attached (`visible`, `hidden` or `away`) | the slot's egress pacer, within the replay bound | `primary` |
  | `lean` | detached | the replay bound: each frame once it is buffered, while the buffer is within the bound | `replay` |

  - **The egress pacer's frame** is the newest frame the transport has taken for the slot while
    the client is clear, else the slot's newest `Presented`. **Clear** means the decode backlog (the
    newest `Received` less the newest `Presented`) is at most 2 frames, and no frame is overdue:
    taken more than `min_rtt + 2 × interval` ago with no `Received` covering it (250 ms before the
    first `Received`). `min_rtt` is the smallest time from taken to the covering `Received` over
    the last 10 s; `interval` is the median of the last 30 gaps between passthrough `FrameEnd`s,
    clamped to 16–100 ms. Clear also needs the link within its window: the bytes taken and not
    yet covered by a `Received` at most the delivery rate × `min_rtt`. The rate is the most the
    `Received`s have confirmed over any 150 ms or more of the last 2 s, each sample over no less
    than the time the transport took those bytes over. The window applies for 2 s after a frame
    queued behind the one before it: taken before that one's `Received`, and covered later than
    `min_rtt` by more than half an `interval` (and at least 8 ms). A link that shows only jitter
    has no window.
  - **`salsa frame` detaches** (D6) where the target makes an `Epoch` when asked (its probe found
    an in-channel reset; any VNC desktop): a second behind a `visible` passthrough slot, it stops,
    and a new one takes the stream from the next `Epoch` the forced `Epoch`s' rules allow (§7a)
    or the target's own; the slot alone paces meanwhile (`primary`). Once no visible passthrough
    slot drives (it left, is hidden, or is on V), that `Epoch` is asked for at once. V and stills attachments
    keep their last picture behind a `picture` notice (§6a) until the new `salsa frame`
    composes, and their next video message is a `VideoConfig` with its key frame.
  - Hidden viewers never pace a `full` session, and V viewers never pace.
  - A switch to a row with `salsa frame` among its pacers holds the acked frame where it is until
    `salsa frame` catches up: it never falls.
- **`AudioDelay{ms}`**: how long a sample that reaches the page now waits before the
  speaker: the jitter buffer's depth, plus the `AudioContext`'s `outputLatency` (its `baseLatency`
  while that is 0), plus half the connection's smoothed round trip, in whole milliseconds. The page
  sends one when it plays the first frame of an attachment, then whenever the value moves 10 ms or
  more from the last one sent, at most once a second. The server passes the session's
  controller's on to the adapter, whose RDPSND Wave Confirms add it, and ignores anyone else's,
  silently: it is feedback, not input.
- **`VideoReceived{frame, at_us}`** says the V access unit that `VideoFrame.frame` (§6c)
  names has arrived whole, and when: `at_us` is microseconds on a clock of the client's own that
  never goes back (the browser's `performance.now()`), of which only differences mean anything. A
  V client sends one as each `VideoFrame` arrives, at once and alone. The server's rate control
  reads the native rung's slot's: each access unit's arrival less when the server queued it gives
  its delay (with the clocks' offset, which the least delay of the last 10 s takes away), and the
  arrivals the rate the link carries; a growing delay lowers the bitrate `salsa encode` targets,
  and an empty queue lets it grow back. Arrival times on the client's clock serve both transports
  alike: the way back, and over WSS TCP's delayed acks, don't count. A hidden page's arrival times
  don't count either (its events can come late), only that the access unit is no longer in
  flight. Any other slot's, one of a frame the server hasn't sent that slot, and a repeat are
  ignored, silently: it is feedback, and a client that sends none is paced by its queue alone
  (§7a).
- **`VideoLate{frame, ms}`** says the client showed the V access unit that `VideoFrame.frame`
  names `ms` after it arrived whole, and has shown every one that late for a while: its decoder,
  or its page, doesn't keep up with the stream (software decoding on a machine with few or busy
  cores). A frame is late when it is shown 50 ms or more after it arrived, on the client's own
  clock; a V client sends a `VideoLate` once every frame it has shown for 200 ms was late, for
  the frame it shows then, and again each 200 ms while that lasts. It sends none while its
  pictures are shown as they come, none for a page that isn't `visible`, and none for a moment's
  stall (what queued meanwhile is shown at once after it, and the frames after that on time).
  The server acts on the native rung's slot's alone, while its page is `visible`: each one widens
  the least time between that rung's access units by a quarter, from the interval in force or
  from a 30 a second stream's (33.3 ms → 41 → 51 → …, to 100 ms at most), and one that comes
  within 150 ms of the last one counted isn't counted. Each access unit is still the newest
  picture; the pictures between are never made, where they would be made, sent and decoded in
  order, each older than the last when it is shown. The interval narrows back by a tenth each
  second with no `VideoLate`, and at 33.3 ms it is gone: the rung makes every picture the
  desktop draws again. Any other slot's (the watch rung is shared), one of a frame the session
  hasn't made, and one from a client the server doesn't know the message of (it is an unknown
  type there, and ignored) change nothing: it is feedback, and a client that sends none is
  served as before.
- **`FollowAlong{on}`**: this watcher of an agent's desktop wants the agent
  slowed to a pace a person can follow, or no longer does. A client sends it at each change, and
  again right after each `Resumed` while it is on: a slot's is off at each attach, and goes off
  when its connection does. While any attached slot of the session has it on, each of the agent's
  pointer actions that presses or scrolls (`click`, `down`, `up`, `drag`, `scroll`, and a
  `type_secret`'s click) is shown first: an `Act` of kind `target` at its point goes to every
  viewer (§6b), and the action's input follows 600 ms later. The act's settle and its screen's
  binding are as before; the call takes that much longer, and isn't refused. A slot of any other
  session is ignored, silently.
- The channel opens and closes with a session's others (§4): a message on it before
  `Opened`, `Joined` or `Resumed` is a protocol error. Over WebTransport it travels on the main
  stream, as every channel below 16 does.
- An unknown message type on it is ignored, as on channels 1 and 6.

## 6f. Audio (channel 7)

A desktop session's sound, server → client only.

| Type | Message | Fields |
|---|---|---|
| 1 | `OpusFrame` | 1 `seq`: uint, required, ≥ 1 · 2 `opus`: bytes, required, 1–1,275 · 3 `red`: bytes, optional, 1–1,275 |
| 2 | `AacFrame` | 1 `seq`: uint, required, ≥ 1 · 2 `aac`: bytes, required, 1–1,536 · 3 `config`: bytes, required, 2–16 |

- **`seq`** numbers the session's audio frames from 1, one more for each 20 ms frame the gateway
  encodes, whatever pauses the host makes: a missing number is a lost frame.
- **`opus`** is one Opus packet (RFC 6716) of 20 ms at 48 kHz, two channels: what WebCodecs
  decodes as `{codec: 'opus', sampleRate: 48000, numberOfChannels: 2}`, with no description.
- **`red`** is the packet of frame `seq − 1`: one redundant frame, at distance 1. It comes on
  datagrams, when that frame exists and the datagram stays within 1,000 bytes; never over WSS.
- `seq` 0, and an `opus` or `red` that is empty or over 1,275 bytes, are `invalid_value`.
- **`AacFrame`** (AAC passthrough) is one AAC-LC access unit as the host sent it: `aac` the raw
  access unit (no ADTS header, 1,024 samples a channel), `config` the stream's AudioSpecificConfig
  (ISO/IEC 14496-3 1.6.2.1; Windows Server 2025's 44.1 kHz stereo is `12 10`), in every frame, so
  that a viewer decodes from any frame: `{codec: 'mp4a.40.2', sampleRate, numberOfChannels,
  description: config}`. It is numbered on `OpusFrame`'s `seq`, has no `red`, and goes only to the
  attachments that asked for `audio: aac`. `seq` 0, an empty `aac` or one over 1,536 bytes, and a
  `config` under 2 or over 16 bytes are `invalid_value`.
- **Who gets it:** the attachments of an `rdp` session that asked for `audio` (§6), and whose
  viewer queue is under the server's backpressure mark: a slot over it misses that frame. An
  agent's session has no sound.
- **How it travels:** over WebTransport, each `OpusFrame` with `red` (an `AacFrame` as it is) as a datagram when it fits in
  the smaller of 1,000 bytes and the session's datagram limit, else without `red`, else on the
  main stream. Over WSS, each without `red` on the WebSocket.
- **The channel opens and closes with a desktop session's others** (§4). A client reassembles it up
  to 4,096 bytes. A frame on it from a client is a protocol error. A message on it that fails to
  decode is a protocol error (4000), and an unknown type is ignored.

## 7. Handshake and liveness

Every connection is authorized by a **ticket** with **proof of possession**, and by
nothing else: `/swp` reads no cookie, and the connection acts for the ticket's principal. It is
the same over a WebSocket and over a WebTransport session (§3a), on whose main stream it runs.

- **Getting a ticket** happens over HTTPS before the connection opens:
  1. The API's `launch_create` (`POST /api/v1/launches`) with `{"target": NAME}`,
     `{"join": SESSION}` or `{"resume": SESSION, "viewer": VIEWER}` answers a one-time code
     (`{"code", "expires_at"}`, 30 s). It is authorized by the page's sign-in (`--dev`: the dev
     user).
  2. `POST /api/ticket` with `{"code", "jwk"}` takes the code out (single use) and answers
     `{"ticket", "edge", "expires_at"}`: a ticket bound to the client's P-256 public key `jwk`,
     exactly `{"kty":"EC","crv":"P-256","x":X,"y":Y}`. It reads no cookie: the code is the
     credential.
     - Where the edge serves WebTransport, the answer also has
       `"webtransport": {"certificate_hashes": [HEX]}`: the SHA-256 (lowercase hex) of the
       certificate QUIC serves now, for the client to pin. It is a list so that a later version
       can offer two. The member is absent with `salsa serve --webtransport off`.
     - The WebTransport URL isn't in the answer. A client derives it: `https://`, the host and
       port it reached the API at, and `/swp`.

  Neither the code nor the ticket is ever in a URL.
- **The ticket** is PASETO v4.public, signed by the edge with a key that never leaves its memory,
  valid for 60 s, for one use, for this edge (`aud`, the `edge` above), and for one attachment
  (`act`: `open` a `target`, `join` a session `sid`, `resume` its slot `vid`, or
  `view` an agent desktop session `sid` from a live view). `cnf.jwk` is the key it is bound to.
- **Live views: `GET /swp/live`** runs the same connection as `/swp` (the handshake,
  the PoP with transport `wss`, the heartbeat), for the MCP Apps live view in an MCP host's
  sandboxed frame. It takes any `Origin` header, `null` or none, and no `Sec-Fetch-Site` rule,
  and reads no cookie: its ticket is the only credential. Only `view` tickets work there, and
  `/swp` refuses them: either way the ticket is spent, `Error{code: "ticket_refused"}` and close
  4003, logged with reason `endpoint`. A `view` ticket has exactly the common claims and `sid`;
  only the app-only MCP tool `live_view_ticket` mints one, for the agent principal that owns the
  session (its `sub`), bound to the key the view makes. `launch_create` never does. There is
  no WebTransport route for a live view.
- **Embed tickets.** A page on another site embeds Salsa's terminals and desktops with
  tickets its own backend mints: `POST /api/v1/embed/tickets`, called as a service principal
  that the server's `[embed] principals` names (`dev` in `--dev`), with the browser's `jwk` and
  the embedder's `user`. The ticket is an `open` (`target`), a `resume` (`sid`, `vid`) or a
  `view` (`sid`, a desktop session the principal's agent drives: its own, or one of its runs')
  with one more claim, `"embed": {"user": USER}`: USER is 1–128 bytes of UTF-8 with no control
  character, `sub` is the service principal's id (never a user's), and a ticket with `embed` and
  any other `act` (a `join`) is refused (`claims`). Every other ticket keeps exactly its claims.
- **A sign-in's tickets.** A ticket that a person's browser launched in login mode, with its
  sign-in cookie, has one more claim, `"login": "ls-…"`: the id of that sign-in (`ls-` and 16
  lowercase hex digits, the id its `login.signed_in` and `login.ended` audit entries name). A
  `login` of another form, or on a ticket whose `sub` isn't a person's (`u-…`), an embed ticket or
  `--dev`'s, is refused (`claims`); a launch made with a token has none. The connection lasts as
  long as that sign-in: about once a second the server reads whether the store still has it,
  unexpired, and once it doesn't (a sign-out, its `expires_at`, a new sign-in in the same browser
  that replaced it, its person turned off), it closes the connection with **4004**, as a dropped
  connection: its slot stays for a resume, which a new sign-in of the same person launches
  (`launch_create`'s 401 tells the page it is signed out meanwhile). Another browser's connections,
  on sign-ins of their own, go on.
  An embed `view` is an embed ticket, not a live view's: `/swp/live` refuses it (`endpoint`), and
  at `/swp` from a listed origin (or `/swp/embed`) its `Join` makes a live-view slot as above.
  That slot goes with its connection, as a live view's does, so an embed `resume` of a desktop
  the principal may view (minted as a `view` is, whatever `vid` it names) joins it again: its
  `Resume` makes a new live-view slot and is answered by `Joined{…, viewer_id, role: "viewer"}`
  with the new slot's id, not `Resumed`; a desktop it may no longer view is `unknown_session`.
  An embed ticket of a principal that is killed (an agent kill) is refused at step 4 as below,
  logged with reason `killed`, and so is an `Open`, `Join` or `Resume` on a connection it
  welcomed before the kill: `Error{code: "ticket_refused"}` and 4003.
- **The origin rule**, at `/swp` over WSS and over WebTransport, in both modes:

  | The upgrade's `Origin` | The upgrade | At `Hello` |
  |---|---|---|
  | Salsa's own | admitted, as above | any ticket but an embed ticket |
  | none | `--dev`: admitted; login mode: 403 | the same |
  | listed in `[embed] origins` | admitted, whatever `Sec-Fetch-Site` says | only an embed ticket |
  | any other | 403 (WebTransport: 403 `origin`) | — |

  A refusal at `Hello` comes once the ticket's checks pass, so the ticket is spent: step 4's
  `Error{code: "ticket_refused"}` and 4003, logged with reason `embed_origin`. Nothing a cookie
  can mint is accepted from a listed origin, and an embed ticket is accepted from nowhere else.
  `/swp/live` is unchanged.
- **The handshake,** in this order:
  1. **`Hello`** is the client's first message, on channel 0, with the ticket in tag 4.
     - A well-formed control message other than `Hello` closes with **4008**.
     - A `Hello` that fails to decode gets `Error{code: <decode error code>}` and 4000.
  2. **The version comes first:** the server picks the highest version both sides support (only
     1 for now). With no common version it sends `Error{code: "unsupported_version"}` and closes
     with **4001**, before it looks at the ticket, so the ticket isn't spent.
  3. **The ticket's checks,** in order: present (`missing`); `v4.public.`, the base64url of a
     message and its 64-byte signature, no footer, ≤ 4,096 bytes (`malformed`); the signature,
     with the implicit assertion `salsa-ticket-v1` (`signature`); exactly the claims for its
     `act` (`claims`); not expired (`expired`); this edge's id (`audience`); never presented
     before (`replayed`). The first failure sends `Error{code: "ticket_refused"}` and closes with
     **4003**, "ticket refused".
  4. **The ticket is spent.** A ticket at the wrong endpoint (a `view` ticket on `/swp`, any
     other on `/swp/live`) is refused now, as in step 3 (`endpoint`), and so is a ticket on the
     wrong side of the origin rule above (`embed_origin`): it is spent, and gets no
     `Challenge`. Otherwise the server sends **`Challenge{nonce}`**: 32 fresh random bytes
     (unless the connection's `Challenge` went ahead of its `Hello`, below: its nonce is the
     connection's, and no other is sent).
  5. **The client's next control message is `Proof{signature}`:** an ECDSA P-256 signature with
     SHA-256, 64 bytes r ‖ s (IEEE P1363, as WebCrypto returns it), by the ticket's key, over the
     **PoP input**. It is UTF-8, with `\n` between the lines and none at the end:

     ```
     salsa-pop-v1
     NONCE         the Challenge's 32 bytes, base64url without padding (43 characters)
     TICKET_HASH   SHA-256 of the ticket's characters, base64url without padding
     EDGE          the edge id that redeeming, or `live_view_ticket`, answered (e-…)
     TRANSPORT     wss, or webtransport: the transport this connection is on
     ```

     The server builds the input for the transport the connection came on, so a `Proof` made
     for the other one doesn't verify.

     A signature that doesn't verify, or any other message in its place, gets
     `Error{code: "ticket_refused"}` and 4003. A `Proof` that fails to decode gets
     `Error{code}` and 4000.
  6. **`Welcome{heartbeat_ms: 1000}`.** The connection's principal is the ticket's, and so is its
     one attachment (§7a).

  The client needn't wait for `Welcome` to attach: its `Open`, `Join` or `Resume` may follow its
  `Proof` at once, in the same WebSocket message or write. The server reads the messages in order,
  so it handles the attachment once the proof has passed, and answers it after `Welcome`; behind a
  proof that fails, nothing more is read. The browser does so, saving the round trip to `Welcome`
  before its session opens.
- **The `Challenge` ahead of `Hello`.** A connection whose request has `challenge=early` in its
  query (`/swp?challenge=early`, over WSS or WebTransport) is sent its `Challenge{nonce}` as soon
  as it stands, before the client has sent anything: over WSS as the connection's first message,
  over WebTransport on a stream of its own (§3a). The nonce is what step 4's is: 32 fresh random
  bytes, made by the edge for this connection, and never used for another. The client sends
  `Hello`, and its `Proof` over that nonce and its attachment right behind, without waiting for a
  word: one round trip to `Welcome` and the attachment's answer rather than two. Everything else
  is as above, in the same order: the version, the ticket's checks, the ticket spent, and the
  proof checked against the PoP input of this connection's nonce, ticket, edge and transport; the
  server sends no second `Challenge`. What the proof shows is unchanged: the key's holder signed
  this connection's nonce after the edge made it. The nonce says nothing of a ticket: it is sent
  before one is shown, and a ticket that fails its checks is refused as ever.
  - A client asks only if it takes the `Challenge` whenever it comes, before or after its `Hello`.
    Any other value of the parameter, or none, is the handshake above. An edge that doesn't know
    the parameter ignores it, and its `Challenge` follows `Hello`.
  - A server that shares its store with other nodes reads the `Hello` first, as it must to know
    whose the connection is (`reliability-and-scale.md`, "Several nodes"), and its `Challenge`
    follows it, from the node that holds the connection.
  - Salsa's browser client asks, on every session's connection (a live view's doesn't).
- **The first-frame deadline:** `Welcome` must go out within the deadline (default 5 s,
  `salsa serve --first-frame-timeout MS`), whether `Hello` or `Proof` is missing. Otherwise the
  server closes with **4008**. It runs from the WebSocket upgrade, or from the moment the
  WebTransport session request is answered.
- [`testdata/swp/pop.json`](../../testdata/swp/pop.json) holds PoP vectors: the input from its
  parts, the key's RFC 7638 thumbprint, and signatures that must and mustn't verify.
- **Heartbeat:** after `Welcome`, the server sends `Ping` every `heartbeat_ms`, with a fresh
  nonce each time, except while the client pings: a `Ping` from the client puts the server's next
  one off to 1.5 × `heartbeat_ms` after it, so a client that pings every heartbeat (the browser's
  round-trip probe) gets only `Pong`s, and an idle connection carries one exchange a heartbeat,
  not two. Either side answers a `Ping` with a `Pong` carrying the same nonce. A side
  that receives nothing at all for 3 × `heartbeat_ms` closes the connection (server code
  **4002**). The server counts that from the end of its handling of the client's last frames, so
  a message it takes long to handle, such as an `Open` waiting on a slow disk, isn't the client's
  silence. Nor is a time in which the server sent no `Ping`, a whole heartbeat past the
  one it owed, because its process was paused: it then counts afresh, and sends the `Ping` at once.
- **Protocol errors** close with **4000**: bad framing (any frame-level decode error), reserved
  flags, a frame on a channel that isn't open, a WebSocket message that ends inside a frame, and
  text messages. These apply before and after `Hello`.
- After the handshake, a control message that fails to decode for a reason other than
  `unknown_message_type` is also a protocol error (4000). The server sends `Error{code}` first.
- An `Error` from the client is logged; it doesn't close the connection.
- A second `Hello`, or a `Welcome`, `Challenge` or `Proof` from the client after `Welcome`, is a
  protocol error (4000).

Over WebTransport these codes ride the session's close (§3a).

| Close code | Meaning |
|---|---|
| 1000 | Normal close |
| 1001 | The server is shutting down |
| 4000 | Protocol error |
| 4001 | No common SWP version |
| 4002 | Heartbeat timeout: nothing received for 3 × `heartbeat_ms` |
| 4003 | Ticket refused: the ticket's checks or its proof failed (`Error{code: "ticket_refused"}`) |
| 4004 | Signed out: the sign-in whose launch made the ticket (its `login`) ended. The connection detaches; its session lingers for a resume |
| 4008 | The handshake didn't finish (`Hello` with a ticket, then `Proof`) before the first-frame deadline, or a first message that isn't `Hello` |

## 7a. Sessions

- **One attachment per connection:** a connection makes the one attachment its ticket names (an
  `Open` of its `target`, a `Join` of its `sid`, or a `Resume` of its `sid` and `vid`). To
  attach again, the client launches again and opens a new connection. An `Open`, `Join` or
  `Resume` is checked in this order:
  1. the connection has a session, open or opening: `session_limit`;
  2. the connection has already made its attachment, whatever its outcome: `ticket_used`;
  3. the message isn't the ticket's attachment (another kind, target, session or viewer):
     `ticket_mismatch`, which doesn't use up the connection;
  4. the checks below (`unknown_target`, `unknown_session`, `unknown_viewer` and the rest).

  Before all four, the outage model (`docs/design/reliability-and-scale.md` §2): an `Open`, `Join`
  or `Resume` once the server is fenced (its last good reading of the store's kill log is older
  than `[outage] stale_after_s`) gets `gateway_fenced`, with a message that says how long the
  server hasn't been able to read its revocations. It doesn't use up the connection.

  On `/swp/live` one check comes before all four: a `Join` of another session than the `view`
  ticket's is `unknown_session` (§7a), whatever the connection has attached, and doesn't use up
  the connection. An `Open` or `Resume` there is step 3's `ticket_mismatch`.

  A refused attachment leaves the connection open. After its session ends, the connection stays
  open (heartbeats only) until the client closes it.

- **Opening:** the client sends `Open{target, cols, rows}` for a terminal target, or
  `Open{target}` for a desktop target. The server answers `Opened{session_id,
  channel}` with the session's main channel, and its channels are then open (§4). A desktop
  `Open` may carry `egress` (§6), and an `rdp` target's `size`. A failed `Open`
  gets `Error{code}`, with code `unknown_target`, `missing_field` (a terminal target without
  `cols` and `rows`), `target_unreachable`, `auth_failed`, `auth_timeout` (the target's prompt
  wasn't answered in time, §7b), `host_key_mismatch`, `certificate_mismatch` (the RDP
  server's TLS certificate isn't the target's pin), `egress_unsupported` (below),
  `target_unsupported` (a desktop target's RFB version or security types; an RDP server
  without NLA or the graphics pipeline, or a GFX command or codec the gateway doesn't relay yet),
  `target_protocol` (the desktop target broke RFB or RDP before the session opened),
  `recording_failed` (the session's recording fell too far behind under `recording: fail_closed`
  before it opened), `at_capacity` (the server runs its most desktop sessions at once,
  `[budget] desktops`; nothing is spawned), `gateway_fenced` (the outage model, above: nothing is
  spawned), `session_limit`, `ticket_mismatch`, `ticket_used` or `internal`.
  The connection stays open.
- **The certificate presented**: a failed `Open`'s `certificate_mismatch` whose
  target presented a certificate of its own (an RDP server's, a VNC server's over VeNCrypt, or a
  vnc target's WebSocket server's) carries the message "presented " and that certificate's
  SHA-256 in 64 lowercase hex digits, which its connection's `cert_sha256` would pin, pinned or
  not yet.
- **Why a target is unsupported**: a failed `Open`'s `target_unsupported` may
  carry the message `legacy` (the RDP host draws without the graphics pipeline, and the session
  is lean: only a full session's `salsa frame` draws its bitmaps) or `drawing` (the host draws
  with something Salsa doesn't relay yet: surface bits, drawing orders, a bitmap's depth, or a
  graphics pipeline command or codec). Without one, it is what a sign-in or version needs.
- **Why a target can't be reached**: a failed `Open`'s `target_unreachable`
  may carry the message `waiting` (the target is a computer an enrolment key enrolled, which
  waits for an admin to admit it: it opens for nobody until then). Without one, it is the dial's.
- **Why an RDS broker's redirect wasn't followed**: the target is a farm's
  connection broker, and a failed `Open` may carry the message of the cause, each with its one
  code: `no_session_hosts` (`target_unsupported`: the target lists no session hosts to follow the
  redirect to), `unnamed_session_host` (`target_unsupported`: the broker named an address without
  the host's FQDN), `unlisted_session_host` (`target_denied`: a host that isn't one of the
  target's session hosts), `session_host_pin` (`certificate_mismatch`: the session host's
  certificate isn't its own pin; never `presented`, which would be offered as the target's pin) or
  `redirected_again` (`target_protocol`: the session host redirected the session again). The
  broker itself passed: its certificate, and the sign-in it took.
- **Why a Proxmox console didn't open** (Proxmox consoles): the target is a Proxmox VE guest's
  console, whose ticket Salsa asks the Proxmox API for at each open, and a failed `Open` may
  carry the message of the cause, each with its one code: `proxmox_not_running`
  (`target_unreachable`: the guest isn't running, so its console has nothing to show),
  `proxmox_refused` (`target_unreachable`: the API answered and refused the console for another
  reason, as for a guest or a node it doesn't have) or `proxmox_token` (`auth_failed`: the API
  refused the target's API token, or the token may not open the guest's console).
  Any other failed `Open` carries no message: what else the target said stays in the server's
  log.
- **`egress_unsupported`**: an `Open`, `Join` or `Resume` of an `rdp` session that asks
  for `egress: rects`. The rects path decodes only `zstd-raw`; a browser decodes RDP's codecs only
  through `passthrough`. Nothing attaches, and an `Open` starts no session. Also
  any `Open` that asks for `egress: stills`, and a live view's `Join`
  that asks for `rects`, whatever the session's kind (§7a); its `passthrough` is served `v`.
- **`lean_session`**: a `Join` of a `lean` session (an rdp session that runs no
  `salsa frame` and no `salsa encode`, of a target whose class is `lean`), or a `Resume` of one that
  can't continue its display stream (no `display_seq`, or one outside the replay buffer)
  where its target doesn't reset in-channel. Only its opener views it. Nothing attaches, and a detached session goes on lingering. A
  lean session whose host resets in-channel (its target's stored
  readiness, `salsa rdp probe --epoch`) admits joiners: the first one promotes it to `full` (its
  display processes start, and `salsa frame` from an `Epoch` the server asks the host for; the
  joiner gets V, the opener keeps passthrough), and it is demoted 10 s after the last joiner left
  (no `Epoch`). A `Join` of any other lean session gets `lean_session` with a `message` that says
  why; one beyond the frame budget, `at_capacity`. A joiner whose promotion fails (the host made no
  `Epoch`) gets `Closed{display_failed}`.
- **One session per connection** at a time: an `Open` while a session is open, or opening, gets
  `session_limit`.
- **Ending:** the server sends `Closed{reason}` and the session's channels close. A desktop
  session's reason is `client_closed`, `target_closed`, `signed_in_elsewhere` (an RDP host ended it
  because the same account signed in from somewhere else, by its Set Error Info
  `ERRINFO_DISCONNECTED_BY_OTHERCONNECTION`), `adapter_failed`, `recording_failed`,
  `display_failed` (its `salsa frame` or `salsa encode` died or broke, and it couldn't
  be restarted: the server starts them again at the next `Epoch`
  and the session goes on, its V viewers getting a new `VideoConfig` and key frame, unless the
  host can't make an `Epoch` in-channel or they fail more than 3 times in 60 s), `display_lost`
  (a `lean` session's page lost its picture, §6e, and no `Epoch` could bring it back),
  `revoked` (the server ended
  it because the person's access was revoked, as when an admin turns their account off; a terminal
  session's too), `access_revoked` (the server ended it because its opener may no longer use its
  target: an admin took a role from the person or from the target; the server checks every
  running session's opener against the store each second; a terminal session's too),
  `target_removed` (the server ended it because an admin removed its target: at once on the node
  the removal was made on, else at that check; a terminal session's too), `ended_by_admin` (Live sessions and the audit log: an admin ended it from the live sessions' list; a
  terminal session's too), `store_lost` (the outage model: the server couldn't read its
  store's kill log for twice `[outage] stale_after_s` under `locking = "fail_closed"`, or for the
  whole authorization lease, `[outage] lease_s`; a terminal session's too), `node_lost` (the
  node that held the session is gone: the node this connection was carried through to it says
  so, as the relay to it breaks; a terminal session's too) or `error`; a
  terminal session's is one of:
  - `exit`, with `exit_status` or `exit_signal`, when the shell exits;
  - `client_closed`, after the client's `Close`;
  - `adapter_failed`, when the session's adapter process dies;
  - `target_closed`, when the target ends the session without an exit status;
  - `recording_failed`, when the session's recording fell too far behind under
    `recording: fail_closed`;
  - `error`, for anything else.
- A `Close` with no session open is ignored.
- **Viewers:** the connection that opened a session is its **controller**. Another
  connection joins with `Join{session_id}` and gets `Joined{…, role: "viewer"}` and a full diff
  (a desktop session: a fresh `Epoch` and a full frame over rects, §6b; over V, the cached
  `VideoConfig` and the next key frame, which the join asks the encoder for, §6c; an agent's
  live view that joins while a person holds the lease gets its picture at the hand-back, §7a).
  A viewer's `Key`, `Paste` and `Resize` are dropped, with at most one
  `Error{code: "not_controller"}` per second.
- **Resume:** a connection that drops without `Close` leaves its viewer slot open (all but a
  live view's, which goes with its connection: §7a). A new
  connection sends `Resume{session_id, viewer_id, last_seq}`; the server answers
  `Resumed{session_id, channel, role}` (the role is kept) and a diff from the screen at
  `last_seq` if it still has it, otherwise a full diff. Unknown ids get `Error{code}` with
  `unknown_session` or `unknown_viewer`.
- **Resume within the replay bound**. A passthrough slot keeps, in the server's memory,
  every channel-16 message of the session's display stream that its client hasn't confirmed with
  `Received`, sent or held while the slot is detached. Each message's `seq` is its 1-based number
  in the slot's passthrough stream since the stream's first `Epoch` (message 1); every channel-16
  message counts, those outside frames included. **A passthrough stream** begins at the
  opener's first `Epoch`, or at the `Epoch` where a slot returns from V, and goes on across every
  later `Epoch` while the slot stays on passthrough: a later `Epoch` is one more message, not a new
  count. A client's count is 0 again at an attachment that doesn't continue, at a channel-17
  `VideoConfig` (the slot went to V), and when it loses its picture; and the first `Epoch` after
  it sent `Lost` is message 1 again (a `lean` stream that starts again). The bound is 1,048,576
  bytes, or the oldest message's age reaching 30 s.
  - A client whose passthrough state is intact resumes with `egress: passthrough` and
    `display_seq: N`, the number of messages it holds. When the slot hasn't lapsed and its buffer
    holds every message after N, the server answers `Resumed{…, display_seq: N}`, then sends the
    buffered messages after N in order, then the live stream: no `Epoch`, no repaint. The client
    keeps its display state. The slot attaches `visible`.
  - Otherwise, and for a `Resume` without `display_seq`, a `full` session serves V, and a `lean`
    session starts the stream again at an `Epoch` (below) or answers `Error{code: "lean_session"}`.
  - In a `full` session the slot **lapses** when its page is away, sends `Lost`, or passes the
    bound while detached or hidden: its buffer is dropped, it gets no more channel 16, and it gets V
    (the cached `VideoConfig` and a key frame) at its next `visible` or resume.
  - A `lean` session's slot lapses only detached past the bound, where its target resets
    in-channel (below). While detached, the target's acks stop at the bound, and past the bound,
    or after 60 s, the server asks the target to stop drawing. A buffer that reaches 16 MiB ends
    the session (audited `replay_overflow`).
  - **A `lean` primary's own `Epoch`s**. Where the target resets
    in-channel (its stored readiness for the session's profile) and no `Epoch` of the session was
    refused, a `lean` slot that sent `Lost`, or whose `Resume` over passthrough can't continue
    (answered `Resumed` without `display_seq`), gets nothing more on channel 16 until an `Epoch`
    the server asks the target for: its stream starts again there, as message 1. A Video
    session's slot back from `away`, whose page closed its H.264 decoders, gets nothing until such
    an `Epoch` either, its stream numbered on. A target that refuses that `Epoch`, or doesn't make
    it in 10 s, ends the session with `Closed{reason: "display_lost"}`.
- **The return to passthrough**. In a `full` rdp session, the opener's slot whose last
  `Open` or `Resume` asked for `passthrough` (and, on an agent's session, the lease holder's slot
  whose last `Join` or `Resume` did: a lease hand-over), attached and `visible` but on V, returns to
  passthrough at the next `Epoch` in the display stream: its new stream starts with that `Epoch`
  (message 1), after the last V message it was sent, and no channel 17 follows. Over WebTransport a
  V message sent before the `Epoch` may still arrive after it, and the client drops it (§3a). Its
  client switches paths at the `Epoch` (an `Epoch` then a `Layout` on channel 16), and keeps showing V's last
  picture until passthrough's first present. Joiners, watchers but the lease holder, slots that
  asked for `v` or `rects`, and `lean` sessions never switch. A holder who leaves the lease (a
  hand-back, another's take-over) is a watcher again: over V at once, on the watch rung (§6c).
- **Forced `Epoch`s**. When such a slot waits and the target supports an in-channel
  reset, the server asks the target for one (`Epoch{reason: "reset"}`): at an idle moment (no input
  for 1 s, or 10 s of waiting), after the slot's V key frame, at most once in 10 minutes, and with
  the forced `Epoch`s' repaint bytes within 5% of the session's display bytes over the last hour
  (the first of an hour exempt). A lease hand-over's `Epoch` isn't held to the 10 minutes and the
  5%, only to the idle moment and the key frame. A target that confirms without resetting is never
  asked again in the session, and the slot stays on V. No client message forces one.
- **Visibility** (§6e). A `hidden` page keeps receiving and applying its stream, and
  presents nothing. An `away` page closes its video decoder: a `full` session's passthrough slot
  lapses, a `lean` session's asks the target to stop drawing until `visible`, and a V slot gets no
  channel 17 until `visible`, when it gets the cached `VideoConfig` and a key frame (a held live
  view, at the hand-back: "The hold", below).
- **A `lean` session waits for its opener**: when the opener's connection drops, it
  lingers for `session_linger` like any other session. A `Close` still ends it at once.
- **A viewer slot is bound to a key:** the thumbprint of the ticket key whose connection made
  it (the opener's for the controller slot, the joiner's for a viewer slot). A `Resume` whose
  ticket is bound to another key gets `unknown_viewer`, as for a slot that doesn't exist. The
  slot keeps its key across resumes.
- **Ending:** the controller's `Close` ends the session for everyone (viewers get
  `Closed{reason: "client_closed"}`); a viewer's `Close` detaches only that viewer. A session with
  no connected viewers lingers for `salsa serve --session-linger MS` (default 60,000), then ends.
- `Join` and `Resume` need a ticket of their own, and a fresh proof, like `Open`.
- **Watching an agent:** `Join` and `Resume`'s `session_id` may also be an agent
  desktop session's handle (`sh-…`), or `HANDLE/JOB` for one of an agent ssh session's tty jobs,
  which the watcher may watch (only the user the agent acts for, and `--dev`'s page; and, with a
  `view` ticket on `/swp/live`, the agent's own principal as a live view of its desktop, below;
  anyone else gets `unknown_session`, as for a session that doesn't exist). A desktop's watcher is joined on
  channel 16, a tty job's on 3. A watcher's role follows the session's input lease: `controller`
  while its slot holds it, else `viewer`; `Joined.role` and `Resumed.role` say which, and `Lease`
  (§6) says so at every change. Only the holder's input reaches the target. The holder's `Resize`
  resizes a tty job's terminal, for the job, its watchers and the agent's screen views (a
  viewer's is dropped, as in any session, and a desktop's, whose size its agent's observations
  use); a tty job's `Appearance` is always dropped.
- **Rungs**. A desktop session's V viewers get one of two video streams, both from its
  one `salsa encode`. **`native`:** the opener's own, while its slot's egress is `v` (a person's
  session only; an agent's has none): the picture fitted into 3840 × 2160, one layer, every
  picture while a person's input came within 250 ms, else at most 15 access units a second. Nobody else's join, resume or slow link touches it. Its bitrate follows its slot's link: the rate control of §6e's `VideoReceived` lowers it under the link's rate, up to the bitrate for its picture, and the server makes no access unit while the slot's queue is long (64 KiB at the server), or while more is in flight than the link has carried over its least round trip and two frame intervals since its delays last grew (for a client whose `Hello.video_received` says it answers, from its attachment's first access unit too: 16 KiB until the link has shown its rate). Its pictures a second follow its slot's decoder: §6e's `VideoLate` makes them fewer while the client shows them late, each still the newest. **`watch`:** shared by every other V
  slot (joiners, and an agent's watchers): fitted into 1920 × 1080, at most 30 access units a
  second, with three temporal layers (L1T3; two on a GPU's NVENC), whose top layer (no access
  unit refers to it: every other one) a slow watcher loses first, then the middle one (a
  reference layer only the top one refers to, every fourth access unit), so that its picture
  keeps moving at a quarter of the rate: the stream decodes without them (an AV1 decoder misses
  nothing it refers to; an H.264 one takes the gaps in `frame_num` that this leaves, which the
  SPS allows, `gaps_in_frame_num_value_allowed_flag`). Frame numbers count both rungs, so a slot's `frame`s have gaps. A watch slot whose
  queue stays long is sent nothing more until it drains, then rejoins (a `Still` with reason
  `behind`, then the cached `VideoConfig` and a key frame). Rects and passthrough slots use no
  rung.
- **Joins**: at most one join key frame per rung every 2 s; many joins share one. A
  rung that no slot received since its last key frame (every slot on it left or went `away`) is
  asked at once: nobody else has its stream. A
  slot that attaches by `Join` or `Resume`, returns from `away`, or rejoins, is first sent a
  `Still` (reason `join`, or `behind`), once `salsa frame` has a picture, then the cached
  `VideoConfig` and the rung's next key frame. An `Open` gets no still. A live view's start
  waits for a person's hand-back, and takes nothing made before it ("The hold", below).
- **Stills**: `salsa frame` makes at most two a second, each only when the picture
  changed, but for two cases: a live view's return ("Nothing from the take-over
  afterwards", below), and a slot owed a masking still that the kept one can't serve (older than
  the picture, or for a live view from a take-over), which has one asked for even of an
  unchanged screen. A slot is sent one only while its queue is short; it then gets the next one. A
  `stills` slot (§6) gets every new one, as do a watch rung's slots while the server's frame
  budget has turned the rung off (reason `budget`); a held live view gets none.
- **The participant list**. Every session numbers its slots from 1 in the order it
  makes them (the opener's is 1), and a slot keeps its number across resumes. `Watchers` (§6)
  lists the attached slots: each one's role, and the name of the user who made it (their name,
  else their email, else their id; `dev` under `--dev`; control characters become spaces, cut to
  64 characters), or `NAME (live view)` for an agent's live view (below). It goes to every
  attached slot when the list changes (an attach, resume,
  detach, close or role change) if the list has two or more entries or had just before, and to a
  slot right after its `Opened`, `Joined` or `Resumed` (after `Lease`, if any), before any
  display, video, cursor or terminal message, if the list then has two or more. A session with one
  participant gets none. Over 64 attached slots, it lists the receiving slot and the lowest other
  numbers, 64 in all, and `count` gives the total. Every attached slot is listed: no one watches
  invisibly.
- **Live-view slots**. A `view` ticket's connection makes one attachment,
  `Join{session_id: the ticket's sid, egress}`, of an agent's vnc or rdp session that the
  ticket's principal owns; another handle, another principal's session, an ssh session or a
  person's session is `unknown_session`. Its egress is `v` (the default, and what `passthrough` is
  served) or `stills`; `rects` is `egress_unsupported`, and nothing attaches; `audio` is ignored. The slot is a
  watcher's (§6's `Lease` and `Watchers`, the watch rung or stills, the cursor, `Closed`), but:
  its role is always `viewer`; its input (channel 1) and clipboard (6) are dropped with
  `Error{not_controller}` at most once a second; a take-over naming it is refused (409); it is
  listed as `NAME (live view)`, cut to 64 characters in all, NAME being the ticket's principal's,
  an agent's (`dev` under `--dev`, else its id), not a person's; and it has no resume: its slot goes
  with its connection, however the server learns that it ended, and a `Resume` naming it is
  `unknown_viewer`.
- **The hold**. While the session's lease is `person`, a live-view slot receives
  nothing on channels 4, 16 and 17, on any path (a join during the take-over, the cursor's replay,
  a still in flight, the stills egress); `Lease`, `Watchers`, `Ping` and `Closed` still go. It
  counts as `away` for the rungs and the frame budget, so it keeps no encoder busy. The hold
  follows the lease's own state, not its `Lease` messages: a take-over is in force, and its
  holder's input taken, while the agent's act in progress still stops (up to 1 s), and the
  `Lease` that says `person` goes only after. When the lease leaves `person`, each held slot
  comes back as from `away`: the cursor's last shape and position, then on V a `Still` (reason
  `join`), the cached `VideoConfig` and the rung's next key frame; on `stills` the next still.
  The person's own slots are never held.
- **Nothing from the take-over afterwards**. From the moment the lease leaves `person`,
  a live-view slot, whether it was held or joins later, gets no `Still` that was asked for by
  then: neither the still the server kept for other watchers (which the stills' pace of two a
  second, above, would otherwise serve for up to 500 ms), nor one that was being made. A new one
  is made for it, at most that pace away, even if the screen hasn't changed. Another slot whose
  last `Still` since it attached shows that same frame gets no second copy; one that attached
  since, or missed that still, gets it. So a live view's still's `source` is never older than
  the newest frame composed at the hand-back. The slot then starts on no key frame whose picture
  is from before the screen's last change by then: one that was on its way is passed up, and
  another asked for. The first picture it gets shows the desktop as the person left it. The dev stats give the floor as
  `video.stills.live_floor` (`{"still", "source"}`: the newest composed frame at the hand-back,
  and the frame a key frame's source must be newer than; null until a person has handed a lease
  back).

## 7b. Keyboard-interactive prompts

A target may ask questions while a session logs in, after its certificate (and its vaulted
password, when it has one): a one-time code, a PIN. The server relays them to the person who opened
the session.

- **`AuthPrompt`** is a round of the target's questions, for the session's opener, after its
  `Open` and before `Opened`; or for the join that opens a tty job's watch session (§7a), which
  logs in as the person who joins, after its `Join` and before `Joined`. `round` counts the session's relayed rounds from 1. `echo` 1 means
  the answer may be shown as it is typed, and 0 that it must not be. The server omits an empty
  `name` or `instruction`. The text is the target's, with control characters removed (C0 other
  than HT and LF, DEL and C1; LF too in the name and the prompts): a client shows it as text,
  never as markup.
- **`AuthAnswer`** answers the last `AuthPrompt`, in order, one answer per prompt. The server
  forwards it only when all of these hold:
  - the connection opened the session, which isn't open yet, or its `Join` waits for a watch
    session's login;
  - the last prompt it was sent has this `round`;
  - it has as many answers as that prompt has prompts;
  - that round hasn't been answered.

  Otherwise it gets `Error{code: "no_prompt"}` and is dropped; the connection stays open, and so
  does the prompt.
- **Only the opener** sees a session's prompts: a session can't be joined before `Opened`. If the
  opener's connection drops (no `Close`) while its session is opening, the session ends, since no
  one else can answer. A `Close` ends it too, as for any opening session.
- **A tty job's watch session**: the `Join`s of its
  watch id that come while its login asks wait for it, with no `Joined`. It logs in as the person
  whose `Join` opened it, so only that person's `Join`s are asked: the first of them is sent each
  round; if it leaves (its `Close`, answered by `Closed`, or its connection dropping), the next of
  them is sent the round still unanswered, and with none left the watch session ends (another
  person's waiting `Join` gets `Error` `unknown_session`, and its next `Join` opens a watch
  session that logs in as them). When
  the login goes through each waiting `Join` gets its `Joined`, then its `Lease`; when it fails,
  each gets the `Error` (`auth_failed`, `auth_timeout`) an opener would. The answers are checked
  as an opener's are.
- **Outcomes:** the session opens (`Opened`), or the `Open` fails with `auth_failed` (a wrong
  answer: the client opens again to retry) or `auth_timeout` (no answer within the server's
  `[ssh] prompt_timeout_s`, 60 s by default).
- **Wrong direction:** an `AuthPrompt` from the client, or an `AuthAnswer` from the server, is a
  protocol error (4000), as for the other messages.
- Agent sessions (the API and MCP) never answer prompts: a target that asks fails them with
  `auth_failed`.
- **An rdp target's sign-in**: a target with `credentials = prompt` asks the person who
  opens it for their account with an `AuthPrompt` and its `AuthAnswer`, as keyboard-interactive
  does: one round, before the host is dialed, prompts `User` (echo 1) and `Password` (echo 0), its
  instruction `Your account for HOST (REALM)`. The wire is unchanged.
- Answers are never logged, by the server or the client.

## 8. Decode error codes

These codes appear in code, in `Error.code`, and in the golden vectors.

| Level | Codes |
|---|---|
| frame | `truncated`, `reserved_flags`, `frame_too_large`, `message_too_large` |
| message | `truncated`, `unknown_message_type`, `missing_field`, `duplicate_field`, `invalid_utf8`, `invalid_value` |

Every channel's messages (control, input, feedback, terminal, cursor, clipboard, audio, display and video now, others later) use the same `msg_type` + TLV
layout and these codes.

## 9. Golden vectors

[`testdata/swp/vectors.json`](../../testdata/swp/vectors.json) is `{"cases": [...]}`. Each case
has a unique `name`, a `kind` and lowercase `hex`.

- **`frame`** cases are whole frame sequences. Valid ones carry `frames`, a list of
  `{channel, flags, payload}` with the payload in hex.
- **`message`** cases are one message's payload (`msg_type` plus fields) on the channel named in
  `channel`. Valid ones carry `message`: `{"type": "<Name>", ...fields}`, with absent optional
  fields left out, *bytes* fields in lowercase hex, *uints* fields as arrays of numbers, and
  *strings* fields as arrays of strings.
- **Valid** cases must decode to exactly `frames` or `message`, then re-encode to exactly
  `canonical_hex` if present, otherwise `hex`. `canonical_hex` marks input that decodes but isn't
  canonical: an unknown tag, fields out of order, or a non-minimal varint.
- **Invalid** cases carry `error`, one of the codes in §8.
- Rust reads them in `tests/golden_vectors.rs`, TypeScript in `web/packages/client/src/swp/vectors.test.ts`.

## 10. Evolution

Until Salsa's first release, SWP stays at version 1 and changes in place:

- later changes add messages and fields, and may retire messages;
- a change to a message updates that message's golden vectors;
- vectors for retired messages stay, because the codec still decodes them;
- every other vector stays as it is.

The version number starts to mean something at the first release.
