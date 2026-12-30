# salsa-rec: Salsa's recording format

This crate is the reference for the recording file, as `salsa-proto`'s README is the protocol's.
It writes, reads and verifies recordings, and exports them as
JSONL and asciicast v2. It depends on `ring`, `serde`, `serde_json`, `base64` and `zeroize`, and on
no other Salsa crate.

All integers are big-endian.

## Where recordings live

- `<state>/spool/ID.rec`, one file per terminal, agent or desktop session, where ID is the session's id
  (`^s-[0-9a-f]{24}$`). The directory is mode 0700 and each file 0600.
- The edge makes the file and writes its header (as `.ID.rec.tmp`, then renamed). The session's
  adapter alone appends segments, through an fd it inherits.
- Readers skip names that start with `.`.

## The header

At offset 0:

| Bytes | Field |
|---|---|
| 8 | `SALSAREC` (ASCII) |
| 2 | format version, 1 |
| 4 | `header_len`: the JSON's length, 2–16,384 |
| `header_len` | the header JSON, UTF-8 |

The JSON object has exactly these keys, written in this order, and `user` after `principal` for an embed session's recording alone (spacing is free; readers parse it):

```json
{"recording": "s-…", "kind": "terminal", "target": "dev-ssh", "ssh_user": "dev",
 "principal": "dev", "started_at": "2026-11-06T12:00:00Z", "cols": 80, "rows": 24,
 "mode": "best_effort", "input": false, "freeze_after_s": 30,
 "key": {"alg": "A256GCM", "kek": "rk-0123456789abcdef", "wrapped": "…"}}
```

| Key | Rule |
|---|---|
| `recording` | the session id, equal to the file's name without `.rec` |
| `kind` | `terminal`, `agent` for an agent session's, or `desktop` for a desktop session's |
| `target`, `ssh_user` | the target's name and its SSH user, when the session opened; `""` for a desktop |
| `principal` | the session's owner: `dev`, `u-…` or `sp-…` |
| `user` | optional: an embed session's user, as its embed ticket named it, 1–128 bytes of UTF-8 with no control character. Written only for an embed session, whose `principal` is the embedder's service principal; readers take headers with and without it, and the API's `recording_list` shows such a recording's `who` as "NAME for USER" |
| `started_at` | RFC 3339, UTC, to the second: when the edge made the recording |
| `cols`, `rows` | the size the session opened at; 120 and 40 for an agent recording (the size of its transcript cast); 0 and 0 for a desktop recording, whose size is in its stream |
| `mode`, `input`, `freeze_after_s` | the session's `[recording]` policy; `input` is `false` for an agent recording, whose requests are always recorded, and for a desktop recording, whose keystrokes are never recorded |
| `key.alg` | `A256GCM` |
| `key.kek` | the id of the keys process's recording key, `rk-` and 16 hex digits |
| `key.wrapped` | the data key, wrapped: base64url with no padding, 80 characters (60 bytes) |

A reader refuses a header with another magic or version, a `header_len` out of range, JSON that
isn't one object with exactly these keys and types, or a `recording` that isn't the file's.

**The data key** is 32 random bytes, made for this recording only. Wrapped, it is a 12-byte random
nonce, then AES-256-GCM of the key under the recording key (`<state>/keys/recording.key`), with
the associated data `salsa-recording-key`, a NUL byte and the recording's id. A wrapped key moved to
another recording doesn't open. Without the recording key, no recording can be read: back it up
with the spool.

## Segments

Segments follow the header, back to back. Each is:

| Bytes | Field |
|---|---|
| 4 | `len`: the bytes that follow, 61 + the ciphertext and its 16-byte tag; at most 2 MiB |
| 8 | `index`: 0 for the first segment, then +1 |
| 32 | `prev`: SHA-256 of the previous segment's bytes (`len` included), or, for segment 0, of the header's bytes (magic to JSON) |
| 8 | `t_first_us`: the earliest record time in the segment |
| 8 | `t_last_us`: the latest |
| 4 | `records`: how many records it holds, at least 1 |
| 1 | `flags`: bit 0 is `last`, the recording's final segment; the other bits are 0 |
| `len` − 61 | the records, sealed: AES-256-GCM under the data key, with a 12-byte nonce of 4 zero bytes then `index`, and the 61 bytes from `index` to `flags` as associated data; the 16-byte tag last |

- A segment's hash is SHA-256 over its bytes, `len` included: the next segment's `prev`.
- A recording is **complete** when its final segment has `last`, and **incomplete** when it has no
  `last` segment: the session is still live, or the writer died. Nothing may follow a `last`
  segment.
- The recorder seals a segment when its plaintext reaches 64 KiB, when its first record is 250 ms
  old, or when the recording ends. It appends each segment with one write, then fdatasyncs.

## Records

A segment's plaintext is records back to back, each:

| Bytes | Field |
|---|---|
| 8 | `t_us`: microseconds since the adapter started recording (a monotonic clock) |
| 1 | `kind` |
| 4 | `len`, at most 1,048,640 (a 1 MiB paste with its brackets) |
| `len` | the payload |

| Kind | Name | Payload |
|---|---|---|
| 1 | `output` | the bytes the target sent on the PTY, as received, at most 64 KiB per record (a longer read is split) |
| 2 | `input` | the bytes Salsa wrote to the target for one input of the controller |
| 3 | `redacted` | 4 bytes: how many bytes of one input were withheld |
| 4 | `resize` | 2 bytes `cols`, 2 bytes `rows`: the controller resized the PTY |
| 5 | `gap` | JSON `{"viewer", "first", "count"}`: a viewer's diff skipped these lines |
| 6 | `lost` | JSON `{"records", "bytes"}`: records the recorder dropped |
| 7 | `event` | JSON `{"event": NAME, …}` |
| 16 | `call` | JSON: one agent call's head (below) |
| 17 | `request` | 8 bytes `call`, then 1–65,536 bytes of its request body |
| 18 | `reply_data` | 8 bytes `call`, then 1–65,536 bytes of its reply body |
| 19 | `reply` | JSON: the end of one call's reply (below) |
| 20 | `job_output` | the job's id (26 ASCII bytes, `^j-[0-9a-f]{24}$`), then 8 bytes `offset`, then 1–65,536 bytes of the job's output from that offset, masked |
| 32 | `display` | one display-channel (16) SWP message, as the adapter sent it: 1–1,048,640 bytes |
| 33 | `cursor` | one cursor-channel (4) SWP message, as sent: 1–1,048,640 bytes |
| 34 | `pointer` | one cursor-channel (4) `CursorPosition` message: where the pointer is after an input the adapter passed to the target moved it. 1–16 bytes; 9 at most for x, y ≤ 8191 |
| 35 | `audio` | one audio-channel (7) `OpusFrame` message without `red`: one 20 ms Opus frame the adapter encoded, with its `seq`; or (AAC passthrough) one `AacFrame`: an AAC-LC access unit the host sent, with its `seq` and config. 1–1,600 bytes; an `OpusFrame` is 1,289 at most (an 8-byte `seq` and 1,275 bytes of Opus), an `AacFrame` 1,570 (a 10-byte `seq`, 1,536 bytes of AAC and a 16-byte config) |
| 36 | `audit` | one sample of the audit track, a byte then its payload: `1`, the video's coded width and height (2 bytes each) and its codec (a byte: 1 for AV1; a size without it is H.264's, as every track made before AV1 has it), once; `2`, a key byte (1 for a key frame) and an access unit of the codec, an AV1 temporal unit or an H.264 access unit in Annex B (at least 3 bytes in all); or `4` alone: the track stopped before the session did |
| 37 | `checkpoint` | one part of a display checkpoint: a snapshot of the picture as zstd tiles, deduplicated by tile hash (`src/checkpoint.rs` gives its layout) |

**Events:**
- `{"event": "opened"}`: the shell is running. It comes before every `output` record.
- `{"event": "input_frozen", "lag_ms"}` and `{"event": "input_resumed", "lag_ms"}`: under
  `recording: fail_closed`, input paused and resumed as the spool fell behind and caught up.
- `{"event": "end", "reason", …}`: the recording's last record, in its `last` segment. `reason`
  is `exit` (with `exit_status` or `exit_signal`), `closed` (the edge shut the session down),
  `target_closed`, `open_failed` (with `code`), `recording_failed`, or `failed` (with `code`).
- `{"event": "lease", "op", "state", "epoch", "by", "job"}`: an agent session's input lease
  changed. `op` is `pause`, `take_over`, `hand_back` or `released`, or
  `request` and `expired` (the agent's own request for a person, and its running out), whose
  `by` is the agent's own principal.

**Kinds 21–63 are reserved:** 21–31 for agent recordings, 38–47 for desktops. A reader keeps a
record of a kind it doesn't know, and doesn't count it as an error.

### Desktop recordings

A desktop session's recording (`kind: "desktop"`) is its display stream, as its adapter
sent it to every viewer: each `display` and `cursor` message, recorded before it goes to the edge.
`opened` comes before the first `display` record, and `end` last; `input_frozen` and
`input_resumed` mark `fail_closed`'s freezes. Beside the picture and the cursor's shape it holds:
- **the pointer:** a `pointer` record each time the adapter passes the target a pointer input
  whose position differs from the last one recorded, the controller's (a person's or an agent's
  `act`), clamped to the framebuffer, timed when it went on. Buttons and wheel notches aren't
  recorded, and nothing is while input is frozen;
- **the sound:** an RDP session's `audio` records, each Opus frame the adapter encoded, whether or
  not a viewer asked for sound. An agent's session has no sound;
- **an agent's calls:** an agent's desktop session's `call` and `reply` records;
- **an agent's marks**: what the agent drew on the desktop with
  `annotate`, for the people watching it, beside its calls: a `{"event": "mark", "call", "by", "id",
  "type", "rect": {"x", "y", "width", "height"}, "label", "text", "screen": {"width", "height"}}`
  event as each mark begins (`call` the `annotate` call's number, null for a REST call; `by` the
  principal that drew it; `rect` and `screen` in the screen's pixels, a point's and a note's rect of
  no size; `label` and `text` `""` when it has none), and a `{"event": "mark_ended", "ids", "why"}`
  as marks end, `why` `cleared`, `replaced` (newer marks took their place) or `expired` (their
  `ttl_ms` passed). The `end` event ends the rest (`closed`). A person's dismissal of a mark on their
  own view isn't recorded. `src/marks.rs` follows them; the trajectory export lists each as a
  `{"mark": …}` line, with when and why it ended;
- **the audit track,** when `[recording] audit_track` is on: `audit` records, a low-rate AV1
  video of the session's picture that `salsa frame` encoded while the session ran, at most 2
  pictures a second, each only when the picture changed, and a key frame at least every 60 s.
  The first is its size and its codec, recorded within a second or so of the session's first
  picture. (A recording made before AV1 has an H.264 track, whose size record names no codec;
  its video is muxed from it all the same: muxing decodes nothing.) The
  recording's video (`recording_video`, `salsa recording export --format mp4`) is muxed from it
  when it is whole (`salsa_rec::mp4::AuditTrack`), and made by a replay of the display stream
  otherwise;
- **display checkpoints,** when `[recording] checkpoints` is on (the default): `checkpoint`
  records, snapshots of the picture that `salsa frame` took while the session ran, every 5 s at
  most and only when the picture changed, as zstd tiles deduplicated by tile hash: a key with
  every tile at least once a minute, and deltas with the tiles changed since the checkpoint
  before. They give the player an instant visual seek and its seek bar's thumbnails
  (`recording_checkpoint`); they aren't decoder restart points.

It holds no `input` record: a desktop's keystrokes can't be judged for echo, so they are never
recorded. The page plays it back from the edge's records stream; it has no cast:
`export_cast` refuses it with `a desktop recording has no asciicast`.

### Agent recordings

An agent session's recording (`kind: "agent"`) holds every REST and MCP call made on the
session with the reply the agent got, byte-exact, and the output of the jobs it ran, masked. One
kind of call is left out: a live view's `live_view_ticket`, whose reply holds a ticket.

**A `call` record** is a JSON object with exactly these keys, in this order:

| Key | Value |
|---|---|
| `call` | integer ≥ 1: the call's number in this recording, in the order the calls' records were made |
| `api` | `"rest"` or `"mcp"` |
| `method` | the HTTP method, such as `"POST"` |
| `path` | the request's path and query, as received |
| `tool` | the operation: `session_open`, `session_close`, `shell_run`, `shell_write`, `fs_read`, `fs_write`, `wait_event`, `observe`, `act` or `request_human`, or `lease`, a live view's Pause or Take over (the app-only tool, called with the agent's credentials); REST's operations have MCP's tools' names |
| `rpc_id` | MCP: the JSON-RPC `id` as received, a string or an integer. REST: null |
| `run_id` | MCP: `arguments.run_id` when it is a string; otherwise null |
| `traceparent` | the caller's trace context: MCP's `params._meta.traceparent` when it is a string of 1–128 bytes of visible ASCII, else the request's `traceparent` header when it is one; otherwise null |
| `bytes` | the request body's length, or null when it was refused for its size (413) and not kept |

**A `reply` record** is a JSON object with exactly these keys, in this order:

| Key | Value |
|---|---|
| `call` | the call's number |
| `status` | the HTTP status, 100–599 |
| `content_type` | the response's `Content-Type`, or null |
| `bytes` | how many body bytes Salsa sent |
| `complete` | false when the client went away before the body ended (an MCP stream dropped) |

- **A call's records,** in order: its `call`; its `request` records, the body as received in pieces
  of at most 64 KiB (none for an empty body); its `reply_data` records, the bytes Salsa handed the
  HTTP layer (a JSON body, or an SSE stream's bytes, progress notifications included); then its
  `reply`. Records of concurrent calls interleave, each naming its call. A call's `call` and
  `request` records come before anything the call does in the session.
- **No headers** but `traceparent` (in `call`) and `Content-Type` (in `reply`). Bodies are
  byte-exact and unmasked, in both directions: a vault value is in them only where the agent sent
  it, or a reply carried it to the agent.
- **`job_output`:** each job the session started or streamed, from where its stream started. A
  job's records don't overlap, and joined in offset order they are its output with every secret the
  session masks masked, as a window over the whole output shows them. A job's input is never in
  them (`shell_write`'s `chars` are in the call's `request`).
- **Events:** `opened`, `input_frozen`, `input_resumed`, `end` (any reason but `exit`), and
  `{"event": "job_ended", "job", "status": "exited"|"lost", "exit_code": N|null, "bytes"}` once a
  job's output is recorded through its final size, `bytes`.

A reader also refuses, as a payload error: a `call` or `reply` that isn't one object with exactly
its keys and types, a `call` of 0, a `request` or `reply_data` shorter than 9 bytes or longer than
65,544, and a `job_output` shorter than 35 bytes or longer than 65,570, or whose id isn't a job's.

Records are in the order the recorder wrote them, which is time order except for `input` and
`redacted`: those carry the time the input was written, up to 1 s before they are recorded
(input is held until its echo is judged). No two inputs carry the same time: inputs written at
once are a microsecond apart, in the order written, so sorting by time puts text typed before an
Enter (held) ahead of the Enter (recorded when written). Segment bounds are the minimum and
maximum of their records' times, and exports sort by `t_us`, keeping ties in order.

## Verifying

`verify` reads the file in order. `verify_reader` does the same from an `io::Read`, reading the
header and then one segment at a time and keeping one segment's bytes at most; `verify`
is `verify_reader` over the bytes. `Segments` is the iterator under both: it hands out each
verified segment with its hash and its plaintext, so a second read can check each segment's hash
against the first's before using it. `bytes_verified` counts the header's and every whole
segment's bytes: where a torn tail starts, or the file ends.

1. **The header**, by the rules above. The data key is opened with the header's `kek` and
   `wrapped`.
2. **Each segment,** in turn:
   - **A torn tail:** if the file ends inside it (fewer than 4 bytes left, or fewer than `len`), it
     is a torn final segment. Reading stops there, without error, if no `last` segment came before.
     Its byte count is reported as `torn_tail_bytes`.
   - Otherwise each of these is an error:
     - `len` outside 77 to 2 MiB (an out-of-range `len` is an error even in a short file: no writer
       writes one);
     - an `index` that isn't the next one;
     - a `prev` that isn't the previous segment's hash (the header's, for segment 0);
     - an unknown flag bit;
     - a seal that doesn't open;
     - records that don't fill the plaintext exactly;
     - a record count that isn't `records`;
     - a record time outside `t_first_us`–`t_last_us`;
     - a record over 1,048,640 bytes;
     - a known kind whose payload breaks its rules (an `output` over 64 KiB, a `redacted` or
       `resize` that isn't 4 bytes, a `gap` or `lost` without exactly its fields, an `event` with
       no name, the agent kinds' rules above, an empty `display` or `cursor`, and an empty or
       too long `pointer` or `audio`, an `audit` record that isn't one of its three shapes, and a `checkpoint` record that breaks its layout).
3. **The end:** bytes after a `last` segment are an error.

- **Messages** name where: `the header: REASON`, `segment N: REASON`, or `data after the last
  segment (N bytes)`. N is the segment's position in the file, counted from 0, whatever its
  `index` says.
- **The outcome:** `complete`, `incomplete` (with `torn_tail_bytes`, maybe 0) or `invalid` (with
  the message).
- **Only a short file is a torn tail.** A whole segment that fails is tampering, even the last.
  A killed writer leaves a short file.
- **What it can't catch without anchors:** a recording cut at a segment boundary reads as
  `incomplete`, and one rewritten consistently by someone holding the node's recording key reads
  as valid. The anchors (below) catch both, once a recording's segments are anchored.

## Exports

Both verify first, and an invalid recording exports nothing.

**JSONL**, byte-exact. One JSON object per line:
- first, `{"header": {…}}`: the stored header object, its keys in their stored order;
- then one line per record, in stored order:
  - `{"t_us", "kind": "output"|"input", "data": BASE64}`;
  - `{"t_us", "kind": "redacted", "bytes"}`;
  - `{"t_us", "kind": "resize", "cols", "rows"}`;
  - `{"t_us", "kind": "gap", "viewer", "first", "count"}`;
  - `{"t_us", "kind": "lost", "records", "bytes"}`;
  - `{"t_us", "kind": "event", "event", …}`, with the event's other fields;
  - `{"t_us", "kind": "call", …}` and `{"t_us", "kind": "reply", …}`, with the object's keys;
  - `{"t_us", "kind": "request"|"reply_data", "call", "data": BASE64}`: a call's request and reply
    bodies are its records' `data`, decoded and joined in order;
  - `{"t_us", "kind": "job_output", "job", "offset", "data": BASE64}`;
  - `{"t_us", "kind": "display"|"cursor"|"pointer"|"audio", "data": BASE64}`: the SWP message;
  - `{"t_us", "kind": N, "data": BASE64}` for a kind it doesn't know;
- last, `{"end": {"state": "complete"|"incomplete", "segments", "records", "torn_tail_bytes"}}`.

BASE64 is standard base64 with padding (RFC 4648 §4).

**asciicast v2:**
- The first line is `{"version":2,"width":COLS,"height":ROWS,"timestamp":UNIX_S,"title":"TARGET ·
  ID","env":{"TERM":"xterm-256color"}}`, from the header's `cols`, `rows` and `started_at`.
- Then events, sorted by `t_us` with ties kept in order, as `[SECONDS,CODE,DATA]`. SECONDS is
  `t_us` / 10⁶, with at most 6 decimals.
  - `output` → `[t,"o",TEXT]`. TEXT is the bytes decoded as UTF-8 across records: a sequence split
    between two output records is joined, and an invalid byte becomes U+FFFD.
  - `input` → `[t,"i",TEXT]`, decoded the same way.
  - `resize` → `[t,"r","COLSxROWS"]`.
  - `redacted` → `[t,"m","input redacted (N bytes)"]`.
  - `lost` → `[t,"m","recording lost N records (M bytes)"]`.
  - `input_frozen` → `[t,"m","input paused: the recording was N s behind"]`.
  - `input_resumed` → `[t,"m","input resumed"]`.
  - `lease` → `[t,"m","lease: OP by BY, now STATE"]`.
  - Other events, gaps and unknown kinds aren't in the cast.
- Nothing else is in it: an incomplete recording's cast just ends.

**An agent recording's cast** is a transcript, 120 × 40. Its events are `o`
unless named, sorted by `t_us` with ties kept in order:
- **A call,** at its `call` record's time, reads as what it does (`told.rs`): `\r\n`, ESC`[1m`, its
  line, ESC`[0m`, ESC`[2m  #N`ESC`[0m`, `\r\n`. The line is `$ CMD` for `shell_run` (with `(with sudo)`
  and `(in DIR)` when it asked for them), `reads PATH` and `writes PATH` or `edits PATH` for a file, and `TOOL KEY=VALUE…`
  for a tool with no words of its own. What it wrote, or typed into a job, follows as text.
- **A reply,** at its `reply` record's time, adds what isn't on the screen yet: a file's content; a
  job's output as the agent was shown it, when the recording has no `job_output` of that job, and
  the job's status when it hasn't exited; ESC`[1;31m#N failed:`ESC`[0m CODE: WHY` for an error; and nothing
  otherwise. One whose `complete` is false adds `[t,"m","call #N: the client went away after B
  bytes"]`. A call and its reply render whole, whatever records came between their pieces.
- **A body that isn't the operation's** is shown as it was sent, under the tool's name, and a reply
  under ESC`[2m#N answered STATUS`ESC`[0m`.
- **Job output,** at each `job_output` record's time: its text, decoded as UTF-8 across that job's
  records. ESC`[2m[$ CMD]`ESC`[0m\r\n` (the job's id, when no call says its command) comes first unless
  the last call was about that job, or the last output was its own. Every `\n` not preceded by `\r`
  becomes `\r\n`, across records too.
- **`job_ended`:** ESC`[2m[STATUS EXIT_CODE]`ESC`[0m\r\n`, without the exit code when it is null, and
  with the job's name before the status when other lines came between.
- **Markers:** `lost`, `input_frozen`, `input_resumed` and `lease`, as for terminals.
- **Text** over 4,096 bytes shows its first 4,096 (cut back to a character boundary), then `… (M more
  bytes)`; every `\n` not preceded by `\r` becomes `\r\n`. In what the agent wrote, control characters
  and those that reorder text are written out (`^[`, `<U+202E>`), so a command can't hide what it says.

The transcript leaves out what a reader has no use for (the JSON-RPC around a call, handles, limits).
The records hold every byte of it, and the JSONL export gives them.

**Counts:** `output_bytes` (in `salsa recording verify --json`, and the dev endpoint's
`output_bytes` and `durable_output_bytes`) counts `job_output` data bytes as well as `output`
bytes.

## Anchors

Anchors bind the recordings and the audit log to signed Merkle roots, chained to each other.
The edge makes one every 5 s when something is new, and sends each to the
witnesses off the node. The `anchor` module reads, writes and checks them.

### The anchor log

`<state>/anchors/anchors.jsonl` (the directory 0700, the file 0600) holds one line per anchor, in
order: compact JSON, then `\n`. Hex is lowercase.

```json
{"anchor":{"v":1,"seq":7,"time_ms":1793744105123,"prev":"<64 hex>","root":"<64 hex>","size":2,"audit_seq":12,"audit_hash":"<64 hex>","kid":"ak-0123456789abcdef","sig":"<86 base64url>"},"leaves":[{"recording":"s-…","index":41,"segment":"<64 hex>"},{"recording":"s-…","index":3,"segment":"<64 hex>"}]}
```

- Each line has exactly the keys `anchor` and `leaves`, in that order. The `anchor` object is
  exactly what witnesses receive; the leaves stay on the node.
- The edge alone appends to it, one whole line per write, and fdatasyncs it before any witness
  hears of the anchor.
- Readers ignore a final line that doesn't end in `\n`: a write the edge didn't finish. At start
  the edge removes it, and refuses to start on any other damage.

### An anchor

| Key | Type | Rule |
|---|---|---|
| `v` | integer | 1 |
| `seq` | integer | 1 for the log's first anchor, then +1 |
| `time_ms` | integer | Unix milliseconds when the edge built it |
| `prev` | 64 hex | the previous anchor's hash; 64 zeros for anchor 1 |
| `root` | 64 hex | the Merkle tree hash of its leaves |
| `size` | integer | how many leaves |
| `audit_seq` | integer | the audit log's newest entry; 0 for an empty audit log |
| `audit_hash` | 64 hex | that entry's hash; 64 zeros when `audit_seq` is 0 |
| `kid` | string | the anchor key's id: `ak-` and the first 8 bytes of the SHA-256 of its Ed25519 public key, in hex |
| `sig` | string | the Ed25519 signature of the message, base64url without padding: 86 characters |

**The message** is 138 bytes, big-endian:

| Bytes | Field |
|---|---|
| 13 | `salsa-anchor` and a NUL byte |
| 1 | `v` |
| 8 | `seq` |
| 8 | `time_ms` |
| 32 | `prev` |
| 32 | `root` |
| 4 | `size` |
| 8 | `audit_seq` |
| 32 | `audit_hash` |

- An anchor's hash is the SHA-256 of its message: the next anchor's `prev`. `kid` and `sig` aren't
  hashed. Signing the message, not the JSON, needs no canonical JSON.
- The anchor key (`<state>/keys/anchor.key`, an Ed25519 seed) signs anchor messages and nothing
  else. Only the keys process holds it.
- An anchor is made only when it holds something new: a leaf, or an `audit_seq` above the previous
  anchor's. A recording's leaves rise in `index` from anchor to anchor, and `audit_seq` never
  falls; an anchor that repeats it repeats its `audit_hash`.

### Leaves and the tree

- **One leaf per recording per anchor,** for each recording with new whole, durable segments: its
  id, the `index` of its newest whole segment, and that segment's hash (`segment`). Each segment's
  `prev` names the one before it, back to the header, so the newest segment's hash pins every
  segment before it and the header.
- **Leaves are sorted** by `recording` (byte order), one per recording.
- **A leaf's data** is the id's 26 ASCII bytes, `index` (8 bytes) and the segment's hash (32
  bytes): 66 bytes.
- **The tree** is RFC 9162's (§2.1.1): an empty list hashes to SHA-256 of the empty string, a leaf
  to SHA-256(0x00 ‖ data), and an inner node to SHA-256(0x01 ‖ left ‖ right), splitting at the
  largest power of two below n.
- **Inclusion proofs** are RFC 9162's audit paths (§2.1.3), so a recording can be checked against
  a witness's roots without other recordings' leaves. `salsa recording verify --json` prints one
  per leaf of the recording: `{"anchor", "index", "segment", "leaf", "size", "path"}`.

### Verifying against the anchors

- **The log** is valid when every line has the keys above, in order, with their types; `seq`s run
  1, 2, … with no gap; each `prev` is the previous anchor's hash; each `kid` is the anchor key's;
  each signature verifies; each `size` is the number of leaves, which are sorted, one per
  recording, with valid ids, and hash to `root`; the rules on leaves' indexes and the audit head
  hold, and no anchor holds nothing new. Errors name `the anchor log: line N: REASON` (a line that
  doesn't parse) or `anchor N: REASON`.
- **A recording,** after the checks in "Verifying" pass: for every leaf naming it (anchor A,
  `index` K, `segment` H), the recording has a whole segment at position K (else `the recording
  ends before segment K, which anchor A holds`), and its hash is H (else `segment K isn't the one
  anchor A holds`). Its `anchored_segments` is the newest leaf's K + 1, or 0.
- **The spool,** with no key: every recording a leaf names exists (else `recording ID is missing,
  but anchor A holds its segment K`), its header and segments chain from the header through the
  newest anchored segment (else `recording ID: segment K doesn't continue the chain`, or `recording
  ID: the header can't be read: REASON`), and each of its leaves holds, as above.
- **The audit log** (in `salsa.db`): for every anchor A with `audit_seq` M > 0, entry M exists and
  its hash is `audit_hash`.
- **A witness's copy:** anchor objects, one per line. Each must parse and its signature verify
  (else `the witness: line N: REASON`); its `seq`s run from 1, each once or repeated identically
  (else `the witness holds two different anchors numbered S`, or `the witness skips from anchor S
  to T`); each equals the local anchor with its `seq` (else `anchor S differs from the
  witness's`); and none is beyond the local log's last (else `the witness holds anchor S, which the
  local log lacks`). Local anchors after the witness's last aren't there yet, which isn't an error.

| Change | Caught by |
|---|---|
| A recording rewritten with the node's keys after its anchor | `segment K isn't the one anchor A holds` |
| A recording cut at a segment boundary, or inside its last segment, after its anchor | `the recording ends before segment K, which anchor A holds` |
| A recording deleted | `recording ID is missing, …` |
| An audit entry edited, removed, or rewritten with every later hash fixed | the audit log's own chain, or the anchored head |
| An anchor log edited | its chain, signatures or roots |
| An anchor log rolled back (newest anchors removed) or remade, re-signed with the node's anchor key | only a witness's copy |

**What anchors can't bind:** what changes between a segment's write and the next anchor (at most
about 5 s), and a recording rewritten before its first anchor.
