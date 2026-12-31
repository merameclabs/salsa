# Salsa: architecture

Salsa is a gateway to RDP, VNC and SSH that needs nothing but a browser on one side and the
computers on the other. It serves two kinds of user from one core:

- **people in a browser,** who need a remote screen that feels local;
- **AI agents** over MCP, an API or a CLI, who need to see a screen, act on it, run commands
  and move files, within limits a person sets and can watch.

This page is for someone evaluating Salsa's design or about to change its code. It says what
the parts are, how a session flows through them, why the design is what it is, and
([§10](#10-designed-not-built)) what was designed and isn't built. The pages in `design/` have
the mechanics:

| Page | Covers |
|---|---|
| [`display-and-media.md`](design/display-and-media.md) | How a desktop's picture travels: the RDP relay, VNC, the gateway's video, the browser's renderer, sound |
| [`transport.md`](design/transport.md) | The wire protocol (SWP), WebTransport and WSS, tickets, resume |
| [`terminal.md`](design/terminal.md) | Terminals |
| [`input-clipboard-files.md`](design/input-clipboard-files.md) | Keyboard, pointer, clipboard, files |
| [`agent-surface.md`](design/agent-surface.md) | What an agent sees and may do |
| [`security.md`](design/security.md) | The security model, and where it stops |
| [`reliability-and-scale.md`](design/reliability-and-scale.md) | Restarts, outages, several nodes |
| [`web-app.md`](design/web-app.md) | The web application |
| [`validation.md`](design/validation.md) | How Salsa is tested |
| [`browser-matrix.md`](design/browser-matrix.md) | What Salsa needs of a browser |

![How Salsa fits together. People in a browser get AV1 video (an RDP host's own codecs can pass through instead) and terminal state over WebTransport or WSS; AI agents make tool calls over HTTPS through MCP, the REST API, the SDKs or salsa exec. Salsa, one binary, holds the web app, OIDC or passkey sign-in, policy and confirmations, the credentials and every session's recording, with each session in a sandbox. It reaches desktops over RDP and VNC and servers over SSH, and computers with no inbound port open run the Salsa client, which dials out over HTTPS.](images/how-it-fits.svg)

---

## 1. Summary

**The problem with a pixel-pushing gateway.** Apache Guacamole's `guacd` decodes every remote
screen and encodes it again as PNG, JPEG or WebP images, which travel as text through a Java
web application to a canvas in the browser. That costs server CPU for every session, loses
quality at each re-encode, adds latency, leaves the browser's video decoder idle, and gives an
AI agent nothing to hold on to.

**What Salsa does instead:**

1. **The gateway owns the protocol's state.** RDP's compression history, surfaces and caches,
   VNC's zlib streams and a terminal's screen all live in the session's adapter. What leaves it
   is a validated, protocol-neutral stream (SWP), never the target's own bytes.
2. **Each viewer gets the cheapest picture that suits it:**
   - **passthrough** forwards an RDP host's own codec payloads to a browser that can decode
     them, and the gateway decodes no pixels for that viewer;
   - **V** is video the gateway encodes (AV1) from the one decoded copy of the screen;
   - **stills** are JPEG snapshots, for thumbnails and for the moment before a video's first
     key frame.
3. **Decode once.** A desktop that needs its picture on the server (for an agent, a watcher, V)
   has one process that decodes it once, whoever looks.
4. **Terminals are synchronized state.** The gateway runs the terminal emulator and sends each
   viewer the changes to its screen. Output can't flood the link, a late joiner sees the same
   screen, and an agent reads a full-screen program as text.
5. **Agents are first-class users.** They have identities, a policy on every action,
   confirmations by a person, a kill switch, and a recording of every call. A person can watch
   an agent's screen and take it over.
6. **Each session is its own sandboxed processes.** The code that parses a target's bytes
   holds one session's credentials, can't open a network connection, and can't read a file.

### Design decisions

Code comments cite these by number.

| # | Decision | Why | What it costs |
|---|---|---|---|
| D1 | The gateway is a **protocol-aware relay**: it owns the state and forwards validated codec payloads | Forwarding bytes blindly makes resume, joining, watching and validation impossible. Transcoding everything costs CPU and quality | About 2.5 MB of compression history for each RDP session, and the parsing |
| D2 | **Decode once, and give each viewer its own egress** (passthrough, V or stills) | A viewer who joins, lags or hides its tab gets a key frame or a still of its own. The host's stream isn't reset for everyone | A decoder process for each desktop that needs one, and an encoder for each video stream |
| D3 | An RDP target's **class, `full` or `lean`**, says whether the server keeps a decoded copy | Makes the trade between density and capability explicit | A setting to understand |
| D4 | **WebCodecs, WebAssembly codecs and a WebGL2 compositor** for passthrough, and **one video path** for everything else | RDP's graphics aren't a WebRTC media track, and one video path is less to get wrong than three | WebAssembly codecs in the client |
| D5 | **WebTransport, with WSS as an equal** | No head-of-line blocking between channels, and datagrams for pointer motion and sound. WSS for networks that drop UDP | Two transports |
| D6 | **The gateway makes RDP's frame acknowledgements,** paced by what the viewer has really received | End-to-end flow control, without the server's decoder throttling a person | The pacing rules ([`display-and-media.md`](design/display-and-media.md)) |
| D7 | **Terminal state sync,** with Ghostty's emulator on both ends (libghostty-vt in the gateway, ghostty-web in the browser) | Ctrl+C works under a flood of output. Output is sanitized. Joins and agents' snapshots come for free | One engine to depend on |
| D8 | **Agents arrive several ways:** MCP tools, `salsa exec` from the agent's own shell tool, the REST API with adapters for vendors' computer-use APIs, and runs started in the app | Meets each agent host where it is | Several surfaces to keep in step |
| D9 | **Compartments:** a supervisor, an edge, a keys process, a dialer, and for each session an adapter, a decoder and an encoder | A parser bug yields one session, not the node | More processes for each session |
| D10 | **Kerberos first for RDP, and a certificate made for each SSH session** | Works in domains with NTLM off. No long-lived SSH key to steal | The host must trust Salsa's CA and list its principals |
| D11 | **Recording at the source,** to local disk first, with signed anchors | Integrity that doesn't depend on a bucket being reachable | Disk |
| D12 | **Rust on the server.** IronRDP, russh, Salsa's own RFB client, codecs shared between the server and the browser as WebAssembly. The native code that isn't Rust is the AV1 encoder (libaom, in a process that sees no target bytes) and the terminal engine (libghostty-vt) | Memory safety, and one codec codebase | Depending on young libraries |

---

## 2. Goals and non-goals

**Goals, in priority order:**
1. **Agents can use it.** What an agent sees and does is deterministic, cheap in tokens,
   recorded, and limited by a policy.
2. **Low latency and high fidelity for people.** Text is exact where the host sends it so,
   motion is smooth, and a pixel on the host is a pixel on the screen.
3. **Security.** Compartments, no credentials in a browser, and honesty about what is and isn't
   enforced.
4. **Efficiency.** No pixel work on the server that a session doesn't need.
5. **Reliability.** Sessions outlive a restart of the part that serves them, where they can.
6. **One thing to run.** One binary for a home, several of the same for a company.

**Not goals:**
- native desktop apps;
- peer-to-peer connections and NAT traversal;
- gaming at 120 Hz and above;
- USB and smart-card redirection;
- server-side OCR or element detection for agents;
- hosting the sandboxes agents work in.

---

## 3. Targets

The numbers the design aims at, and what holds Salsa to each today. Checks cite them by number.

Every measurement is software timing, taken by a check or a benchmark on a development or
cloud machine. Nothing here was measured glass to glass with a camera or a photodiode, and
where a target compares with a native client, that comparison hasn't been made.

| # | What | Target | Held by |
|---|---|---|---|
| T1 | Latency the gateway adds on the passthrough path | p50 < 0.5 ms, p99 < 2 ms | Measured at p50 0.16 ms, p95 0.22 ms (`reports/m2-density.json`). No p99, and not under load |
| T2 | Key to picture on a LAN, passthrough | Within a frame of a native client | Not measured against a native client. [The benchmark](reports/bench.md) measures key to picture against Guacamole |
| T2v | Key to picture through V | Passthrough + 20 ms with the software encoder, + 8 ms with a GPU | A check holds software V to + 20 ms. With a GPU, + 5.4 ms was measured (`reports/s9.json`) |
| T3 | SSH echo | In the terminal's state by the round trip + 2 ms, on screen a frame later; a predicted echo within a frame | Checks, over loopback |
| T4 | Time to first picture | SSH < 0.5 s, RDP < 1.5 s on a LAN | Checks, against test hosts. [The benchmark](reports/bench.md) has it over shaped links |
| T5 | Cost of a session with no server pixel work | ≤ 3 vCPU for each Gbit/s relayed; ≤ 14 MB a session at p50 and ≤ 20 MB at p99 | A check. Measured: 2.2 vCPU per Gbit/s, 4.0 MB a terminal, 14.5 MB a lean RDP desktop (`reports/m2-density.json`) |
| T5f | Cost of the server's decoded copy | ≤ 10% of a core for office work; ≤ 60 MB at 1080p | A check on office content. A 1080p Progressive stream measured 70.6 MB, over the target |
| T5v | Cost of V | Software: ≤ 15% of a core for an office 1080p stream. A GPU: 50 full-motion 1080p30 streams, or 100 office streams | Software: a check. The GPU target is **not met**: an NVIDIA L4 carried 20 and 40 (`reports/s9.json`) |
| T6 | Bandwidth against Guacamole 1.6 | Half or less on scrolling and video; no more on still text | Measured by [the benchmark](reports/bench.md)'s bandwidth rows |
| T7 | Cost in the browser of a 1080p60 scroll | ≤ 25% of a core through the video decoder, ≤ 60% through the WebAssembly codecs | Not measured on a reference laptop |
| T8 | Fidelity | Lossless codecs bit-exact; V's text legible | Checks: Salsa's decoders compared with FreeRDP's on recorded streams, and a PSNR floor on V's text |
| T9 | Agents' desktops on 16 vCPU | ≥ 200, each observed every 3 s; an observation after an action within 100 ms of the screen settling, at p50 | `checks/desktop/t9.py`. Measured: 200 ran, at a cost that extrapolates to 429; + 50.6 ms (`reports/t9-density.json`) |
| T10 | Reliability | ≥ 99.9% of sessions that can survive an edge restart resume. A kill within 2 s at p99 | Checks, and [`reports/slo.md`](reports/slo.md) |

---

## 4. Architecture on one page

![Salsa's processes. The supervisor holds the listening socket, starts every process and reads nothing from the network. The edge serves HTTPS, WSS and WebTransport, the app, the API and MCP, with sign-in, policy and the store, and can't read the keys. The keys process holds the SSH CA, the vault and the recording key, and opens no socket. Each session has an adapter that speaks RDP, VNC or SSH and holds its login, with no files and no network; a desktop session adds a frame process for the picture and an encode process for AV1 video, with no network and no credential. The dialer is the only process that connects to a target, and holds no secret. Each is confined with seccomp and Landlock.](images/processes.svg)

A **node** is one `salsa serve`. It is a tree of processes, all the same binary, each started by
the supervisor in a sandbox of its own:

```
salsa serve        SUPERVISOR  binds the listening sockets, starts every process, restarts the
 │                             edge. Reads nothing from the network or a target
 ├─ salsa keys     KEYS        the SSH CA, the vault, the key that wraps recordings' keys.
 │                             Opens no socket
 ├─ salsa edge     EDGE        HTTPS, WebTransport, WSS, the REST API, the MCP server, the OAuth
 │                             server and the app. Sign-in, policy, approvals, the inventory
 │                             and the audit log are a library inside it ("control")
 ├─ salsa dialer   DIALER      the only process that connects to a target. Applies the
 │                             destination policy and hands the socket to the adapter
 ├─ salsa broker   GPU BROKER  only with [gpu]: encodes video on an NVIDIA GPU
 └─ for each session
     ├─ salsa adapter          the RDP, VNC or SSH client. Holds the session's credentials and
     │                         protocol state, runs a terminal's emulator, writes the recording
     ├─ salsa frame            a desktop that needs its picture on the server: decodes it once
     └─ salsa encode           beside it: AV1 from that picture, while someone views video
```

Two more are short-lived: `salsa agent-run`, one for each agent run a person starts in the
app, and `salsa replay`, which makes a recording into a video. The processes talk over socket
pairs and pass file descriptors; pictures go from `salsa frame` to the encoder through a sealed
memfd. [`security.md`](design/security.md) §2 says what each holds and what its sandbox forbids.

Outside the node:

- **The store** is the instance's one database: a SQLite file in the state directory, or
  Postgres. It holds the inventory, people and grants, the policy, the audit log, which node
  holds each live session, and what waits for a person.
- **Targets** are the RDP, VNC and SSH hosts a node dials.
- **The Salsa client** is a small program for a computer no node can dial (behind NAT, or with
  no inbound port). It connects out to a node over HTTPS, and sessions reach the computer
  through that link.
- **Other nodes,** in a cluster, each the same `salsa serve` on the same store.

**How a session opens.** A person signs in (OIDC or a passkey) and clicks a target. The page
asks the API to launch it and gets a ticket: single use, good for a minute, bound to a key only
that page holds. The page connects by WebTransport, or by WSS where UDP doesn't get through,
sends the ticket and proves the key. The edge has the supervisor start an adapter; the dialer
connects to the target and hands the adapter the socket; the adapter signs in with credentials
the browser never sees.

**An SSH terminal:**
target ⇄ adapter (SSH, the terminal emulator, the recording) ⇄ edge ⇄ browser. What crosses to
the browser is changes to the terminal's screen, not the host's bytes.

**An RDP desktop on passthrough:**
target → adapter (TLS and CredSSP, decompression, validation; it forwards the host's codec
payloads and decodes none) → edge → browser, which decodes with WebAssembly codecs and
WebCodecs and composites in WebGL2. In a `full` session the edge also feeds `salsa frame`, so
the server has the picture too.

**A desktop as video (V):**
target → adapter → edge → `salsa frame`, which decodes once → pictures in shared memory →
`salsa encode` (AV1) or the GPU broker (H.264) → edge → browser, which decodes with WebCodecs.
A VNC desktop is served this way, and so is an RDP desktop for a watcher, on a slow link, or in
a browser that can't do passthrough.

**An agent:**
an MCP host, `salsa exec` or an SDK → HTTPS → edge, which checks the token and decides each
call by the policy (allow, deny, or hold for a person) → the adapter, for a command, a file or
input; or `salsa frame`, for a screenshot.

**Deployment shapes** (`design/reliability-and-scale.md`, "Several nodes"):
- **One node:** `salsa serve` runs every process, with SQLite and local disk. It is a complete
  deployment, with nothing else to install.
- **Several nodes:** each the same `salsa serve`, on one store, which is Postgres once they are
  on more than one machine. A node joins with one token and gets the instance's keys. A request
  about a session another node holds is carried there over the relay, the nodes' own link, so
  a load balancer in front needs nothing sticky. There is no separate control service, no
  message bus and no connector tier.

---

## 5. Session classes, egress and cost

### 5.1 Which viewer gets which picture

Terminals need none of this. For desktops, `salsa frame` (the server's decoded copy) runs for
every VNC session, every agent's desktop, and every RDP session whose target's class is `full`,
the default. An RDP target set to `lean` runs the adapter alone, for a person on passthrough.

A VNC desktop is served as V. An opener whose page asks for the server's own rectangles
(passthrough) gets them once their link's round trip is 5 ms or less. For RDP:

| Viewer | `full` | `lean` |
|---|---|---|
| The person who opened it, in a browser with WebGL2 and WebAssembly, on a near link | passthrough | passthrough |
| The same on a link with a round trip over 33 ms | V | passthrough |
| The same when the link can't carry passthrough (short of capacity for most of 3 s) | V, and back to passthrough once the link has been healthy for 30 s | passthrough, with the host slowed by the pacing of its acknowledgements |
| The same with the tab hidden for over 60 s | The stream stops; V on return, then passthrough | The host is asked to stop sending, and repaints on return |
| A browser that can't do passthrough | V | The session opens `full` |
| A watcher, or an admin looking in | V, on a stream watchers share | The session becomes `full` while watched |
| An agent | Screenshots from `salsa frame` | An agent's desktop is always `full` |

Thumbnails are stills. A browser that can't decode the video codec on offer gets lossless
rectangles for a VNC desktop, and passthrough for an RDP one.

**Going back to passthrough needs a repaint.** A viewer who was on V has missed the host's
stream, so the host must start afresh: an `Epoch`. Some hosts reset their graphics when asked
(GNOME Remote Desktop). Windows Server doesn't, and there the adapter reconnects with RDP's
auto-reconnect instead. `salsa rdp probe --epoch` finds out which a host does, and a host
never probed is never asked. Forced `Epoch`s are rationed: one in 10 minutes, at most 5% of the
session's bytes in an hour, and at a moment with no input.

**A `lean` session that gains a watcher** becomes `full` at an `Epoch`, and goes back 10 s after
the last one leaves. On a host that was never probed, a `lean` session can't be watched.

### 5.2 RDP capability profiles

What the adapter tells an RDP host it can take decides what the host sends.

| Profile | What the host sends | When |
|---|---|---|
| **Text** (H.264 off) | ClearCodec, Planar and Progressive: lossless or refined to lossless | Every agent's desktop, with a small cache. Every `full` session in a shipped build |
| **Video** (H.264 allowed) | The same, and H.264 (AVC420 or AVC444) where the host's policy uses it | A person's `lean` session in a browser that decodes H.264, on a host whose probe (`salsa rdp probe --profile video --epoch`) found H.264 allowed, and either sent or the page's scale 200% or more |

In the Video profile the host's H.264 goes to the browser's own decoder, and the server
decodes none of it. Shipped builds contain no H.264 decoder or encoder of Salsa's, which is why
a `full` session, whose picture the server must decode, takes Text. (A build with the `h264`
cargo feature has both, for an operator who has settled the licensing for themselves.) A
browser shows AVC444's main view, which is 4:2:0.

Each H.264 stream a host sends begins with a key frame, and the adapter checks that it does.

### 5.3 Cost per class

Measured on one 16-vCPU cloud machine (`reports/m2-density.json`, `reports/t9-density.json`);
the video column is the limits a check holds (`checks/25-v-gateway-h264/gate.sh`). They are one
machine's numbers on test content, not a sizing guide.

| | Terminal | RDP `lean` | RDP `full`, passthrough | Desktop on V | Agent's desktop |
|---|---|---|---|---|---|
| Processes for the session | adapter | adapter | adapter, frame, encode | adapter, frame, encode | adapter, frame, encode |
| Server pixel work | none | none | decode once | decode once, encode for each stream | decode once; a screenshot on request |
| Memory | 4 MB | 14.5 MB | + 70 MB for the picture at 1080p | The picture, and an AV1 encoder held under 110 MB at 1080p | 34 MB in all, at 1280 × 800 |
| CPU | | 2.2 vCPU for each Gbit/s relayed | Up to 0.9 of a core while the whole 1080p screen changes | Encoding held under 6% of a core on office content | 4% of a core, observed every 3 s |

A node's capacity is whichever runs out first. The edge itself adds about 0.2 MB a session.

---

## 6. How it works (summary)

### RDP

[`display-and-media.md`](design/display-and-media.md) has the detail.

- **Connecting:** the adapter is built on IronRDP. It checks the host's certificate against the
  target's pin before any secret leaves the node, then signs in with Kerberos (NTLM only where
  a target asks for it).
- **The graphics relay:** the adapter decompresses the host's graphics stream, parses and
  validates every command, tracks surfaces and caches, and emits SWP. A command that refers to
  something that doesn't exist ends the session.
- **Acknowledgements:** the gateway acknowledges each frame to the host itself, in order,
  paced by what the viewer has received, so a slow viewer slows the host and nothing piles up.
- **H.264 hygiene:** the adapter rewrites each stream's parameters so a browser's decoder
  doesn't hold frames back, and the page asks its decoder for low latency.
- **Also:** resizing with the browser's window and scale (one monitor); redirection by a
  session broker to listed hosts only; sound.
- **Hosts without the graphics pipeline** (xrdp 0.9) are decoded on the server and served as V.

### VNC

- Salsa has its own RFB client. It takes ZRLE, Tight, Raw and CopyRect, the cursor and resizes,
  and signs in with a VNC password, Apple's ARD, or VeNCrypt with X.509.
- A VNC desktop is decoded on the server and served as V. A browser that can't decode the
  video gets lossless rectangles instead, and a page on a LAN can ask for the server's own.
- Keys are sent as keysyms, or as QEMU's extended key events where the server takes them.
- A Proxmox VM's console is opened through Proxmox's API.

### V

- **The codec** is AV1, 8 bit, from libaom's real-time encoder with its screen-content tools.
  With `[gpu]`, an NVIDIA GPU encodes H.264 instead, for browsers that decode it.
- **A viewer names the codecs it decodes,** and a session's video is one codec.
- **No reordered frames, and no periodic key frames.** A key frame is made when a viewer needs
  one, at most one every 2 s for a shared stream, with a still to look at meanwhile.
- **The opener has an encoder of their own.** Watchers share one, in three temporal layers, so
  a watcher who falls behind is sent fewer frames, not older ones.
- **The encoder never runs in the process that decodes a target's bytes.**

### Terminals

[`terminal.md`](design/terminal.md) has the detail.

- **The engine:** libghostty-vt in the adapter answers the programs' queries and decides what a
  host's escape sequences may do.
- **Sync:** each viewer gets diffs against the screen it was last sent, at the end of each
  burst of output and paced by the link.
- **The client:** ghostty-web, with typeahead on a slow link.

### The browser client

[`display-and-media.md`](design/display-and-media.md) §8 and
[`browser-matrix.md`](design/browser-matrix.md) have the detail.

- **Passthrough** is decoded in workers: WebAssembly builds of the same Rust codecs the server
  uses, WebCodecs for H.264, and a WebGL2 compositor.
- **V** is decoded with WebCodecs and drawn on a canvas.
- **A hidden tab** keeps its decoders for 60 s, then gives them up and resumes on return.
- **The live view inside an MCP host** is a smaller client with no workers and no WebAssembly.

### Transport

[`transport.md`](design/transport.md) has the detail.

- **WebTransport** over HTTP/3, with datagrams for pointer motion and sound.
- **WSS** with chunks and socket buffers sized to the link's rate, so input never waits behind
  a picture.
- **A race:** WebTransport first, WSS 250 ms later, and the first that is ready wins.
- **Tickets** bound to a key, sent in the first message.

### Input, clipboard, files

[`input-clipboard-files.md`](design/input-clipboard-files.md) has the detail.

- **Keyboard:** physical keys where the page knows the layout, characters otherwise; an IME's
  text as Unicode.
- **Clipboard:** text for VNC; text, HTML and images for RDP, with HTML rebuilt from an
  allowlist. Each target says which directions and formats it carries.
- **Files:** over SFTP, for SSH targets.

---

## 7. Agent surface (summary)

[`agent-surface.md`](design/agent-surface.md) has the detail, and
[the agents' guide](guides/agents.md) shows it in use.

**Ways in:**
1. **MCP tools,** eleven of them: `session_open` and `session_close`, `observe`, `act`,
   `annotate`, `shell_run`, `shell_write`, `fs_read`, `fs_write`, `request_human` and
   `wait_event`.
2. **`salsa exec` and the CLI,** called from the agent's own shell tool. This suits coding
   agents, which already have one.
3. **The REST API,** with generated Python and TypeScript clients, and in the Python SDK
   adapters for vendors' computer-use APIs: Anthropic's, OpenAI's and Gemini's.
4. **Runs started in Salsa's own app:** a person gives a task beside a target, and Salsa drives
   a model from a provider an admin set up.

**What an agent gets back:** the screenshot, when there is one, and one line of text (the step,
the frame, the sizes, what happened). Many MCP hosts show a model nothing else.

**Calls are safe to retry:**
- A desktop result carries a **step**, which the next action names. An action whose step is
  stale is refused if the screen under its target changed.
- A call repeated with the same step and arguments, as a host does after a timeout, runs once.
- Waits are cut to what the agent's host tolerates, and report progress.

**Observations:**
- Coordinates in the screen's pixels, the image's, or thousandths.
- `if_changed_since` answers "nothing changed" without an image.
- An observation after an action waits for the screen to settle.
- A change the agent didn't cause is reported as one.

**Shell and files:**
- `shell_run` returns the head and tail of the output, a job id and where to read on.
- `shell_write` sends input or a signal to a job, and reads the screen of a full-screen
  program.
- `fs_read` returns a hash, and `fs_write` edits only the version it names.

**Limits and people:**
- A Cedar policy decides every action: allow, deny, or hold for a person. Every decision is in
  the audit log.
- A held desktop action shows the person the screen around its target, and runs only if those
  pixels haven't changed.
- A person can watch an agent's desktop, take it over, and hand it back. An agent can ask for
  a person.
- A kill switch, and limits on calls and jobs.

---

## 8. Security (summary)

[`security.md`](design/security.md) is the page a reviewer should read. In short:

- **Compartments.** The process that parses a target's bytes serves one session, as its own
  processes, with no network, no files and no way to start a program. Long-lived private keys
  are in a process that opens no socket.
- **Credentials stay on the server.** A browser or an agent never receives a target's
  password. SSH sessions sign in with a certificate made for that session and good for an hour
  at most. RDP signs in with Kerberos by default and checks the host's certificate first.
- **Tickets are bound to a key.** A stolen ticket opens nothing.
- **Everything is recorded.** Recordings are encrypted, and their hashes are signed every 5 s.
  The audit log is hash-chained. Both can be checked from outside once anchors leave the node.
- **Admins are accountable.** Seeing someone else's screen, changing the policy or a secret, and
  changing roles need a recent passkey and are in the audit log.
- **What it doesn't do** is stated there too: keys are files on the node, not in a KMS; an
  instance is one tenant; there is one web origin; and nothing stops a person photographing a
  screen.

---

## 9. Reliability (summary)

[`reliability-and-scale.md`](design/reliability-and-scale.md) has the detail.

**When the edge restarts** (a crash, or `SIGHUP` for a planned one), the supervisor starts a
new one and keeps the sessions' adapters for up to 60 s meanwhile, so the connection to the
target isn't dropped. The browser resumes by itself. This holds for people's terminals, agents' SSH
sessions and jobs, runs started in the app, and people's `full` desktops on a host that can
repaint. A `lean` desktop, an agent's desktop and a session on an agent's sandbox target end.

**When the keys process or the dialer dies,** the server stops, and its sessions with it.

**When the store is away,** a node goes on serving the sessions it has:
- What it knows grows stale. Past `[outage] stale_after_s` (5 minutes) it starts, joins and
  resumes nothing.
- With `[outage] locking = "fail_closed"`, input freezes at that point and sessions end at
  twice it. Otherwise they run on.
- After `lease_s` (4 hours) without the store, a node ends its sessions.

**Kills** travel through the store: a kill log that every node reads ten times a second.

**When the bucket is away,** recordings wait on local disk.

**Scale** (`design/reliability-and-scale.md`, "Several nodes"):
- **Nodes:** every node is a whole `salsa serve`, and a cluster is several of the same.
- **The store:** one for the instance. SQLite by default, and Postgres for nodes on more than
  one machine, with the same schema on both.
- **What lives where:** a live session, an agent's handle, a run's driver, a held call and a
  Salsa client's link live in one node's memory, and the store says which node. A request about
  what another node holds is carried there over the relay.
- **Placement:** a new desktop opens on the node its connection reached when that node has
  room, else on the node with the most room. A terminal opens where it lands.
- **A node's death** ends its sessions, as a restart does, and the sessions on other nodes
  that reached their computer through a Salsa client linked to it. Another node closes them in
  the audit log and takes over its agent runs, and its Salsa clients link elsewhere.
- **What was run:** three nodes on one Postgres, seeded with 5,000 targets and 4,000 simulated
  Salsa client links. [`reports/scale.md`](reports/scale.md) says what was measured there and
  what is an estimate. Larger clusters are untested.

---

## 10. Designed, not built

None of these is in the code. Each design page ends with its own list in more detail.

- **Protocols:** RD Gateway, Hyper-V consoles, Kubernetes and Docker exec.
- **RDP features:** more than one monitor, a redirected drive, printing, a microphone,
  RemoteApp, touch and pen, AVC444 in full colour, passwordless sign-in with a virtual smart
  card.
- **Video:** a VP9 encoder for browsers with no AV1 decoder.
- **A `strict` class** in which a browser is sent only video the gateway encoded.
- **Security:** keys in a KMS or HSM, external vaults, tenants, mutual TLS, an
  end-to-end MAC on input, watermarks, separate sites for the viewer and the admin plane.
- **Identity:** SAML, SCIM, and revocation pushed by the identity provider. Sign-in is OIDC or a
  passkey.
- **Agents:** a provider interface that makes targets on demand with warm pools, a helper
  daemon on the target, and accessibility trees.
- **Scale:** regions, and sharding the edge within a node.
- **A host daemon** (a Salsa of the target's own, in place of RDP or VNC).

---

## 11. What Salsa is built on

| Part | Library |
|---|---|
| RDP | IronRDP, with Salsa's own graphics relay. CredSSP and Kerberos from sspi-rs |
| SSH | russh |
| VNC | Salsa's own RFB client |
| Terminal | libghostty-vt on the server, ghostty-web in the browser |
| HTTP/3 and WebTransport | quinn and rustls |
| Video | libaom (AV1), built from source into the binary. NVIDIA's encoder, loaded at run time, with `[gpu]`. OpenH264 only in a build with the `h264` feature, which no shipped build has |
| Policy | Cedar |
| Store | SQLite, or Postgres |
| Sandbox | seccomp, Landlock, namespaces and cgroups: Linux only |

FreeRDP is not part of Salsa. The checks use it as a test host and as the reference decoder
that Salsa's codecs are compared with.

---

## 12. Glossary

| Term | Meaning |
|---|---|
| **SWP** | The Salsa Wire Protocol: binary, multiplexed channels over WebTransport or WSS |
| **passthrough** | Egress that forwards an RDP host's validated codec payloads; the gateway decodes no pixels for that viewer |
| **V** | Egress of video the gateway encodes from `salsa frame`'s picture: AV1, or H.264 from a GPU |
| **stills** | Egress of JPEG snapshots, two a second at most |
| **rung** | A V encoder: `native` (the opener's own) or `watch` (shared by watchers, in temporal layers) |
| **`salsa frame`** | A session's decoder: it holds the decoded picture, with no credentials and no network |
| **`salsa encode`** | A session's software video encoder. It never sees a target's bytes |
| **GPU encode broker** | One process, with `[gpu]`, that encodes video on an NVIDIA GPU |
| **supervisor** | `salsa serve` itself: it holds the listening sockets, starts every process and restarts the edge |
| **edge** | The process that serves browsers and agents. "Control" (sign-in, policy, inventory, the audit log) is a library inside it |
| **node** | A whole `salsa serve` on one machine: supervisor, keys, edge, dialer and each session's processes. One node is a complete deployment, and a cluster is several of the same |
| **store** | The instance's one database: SQLite in the state directory, or Postgres for nodes on more than one machine. It says which node holds each live thing |
| **relay** | The cluster's own node-to-node link. It carries a request to the node that holds the session, the run or the held call it is about |
| **placement** | The choice of node for a new desktop: the node its connection reached when it has room, else the node with the most room |
| **Salsa client** | A program on a computer no node can dial, which connects out to a node |
| **`Epoch`** | An SWP event that resets all of a desktop's display state. A host makes one when it resets its graphics, or the adapter makes one by reconnecting |
| **class** | An RDP target's `full` (the server keeps a decoded copy) or `lean` (it doesn't) |
| **caps profile** | Text or Video: what an RDP host is told it may send |
| **input lease** | Who controls a session's input: a person or an agent |
| **step** | The token on an agent's desktop calls that makes a retry safe |
| **hold** | A policy decision that waits for a person: `confirm` (the agent's own person) or `approver` (someone else) |

---

## Appendix: Salsa vs Guacamole

How the two are built. [The benchmark](reports/bench.md) measures them side by side, and
[the feature comparison](guacamole-parity.md) goes through Guacamole's screens one by one.

| | Guacamole 1.6 | Salsa |
|---|---|---|
| What runs | A Java web application in a servlet container, the `guacd` daemon, usually a database | One binary, with a SQLite file |
| Server pixel work | Decodes and re-encodes every session as images | None for a `lean` RDP session. Otherwise decode once, and encode video only for who watches it |
| In the browser | Images drawn on a canvas | The browser's video decoder (AV1, or a host's H.264), and RDP's codecs in WebAssembly on WebGL2 |
| A viewer who joins or lags | Images for each client | A key frame or a still for that viewer. The host's stream isn't touched |
| Wire | Text with base64, over a WebSocket | Binary SWP over WebTransport, or WSS |
| Terminal | Drawn on the server and sent as images | The emulator's state, synced as diffs and drawn in the browser |
| Isolation | A process for each connection | A sandboxed process for each session, with keys and network dialing in processes of their own |
| A restart of the serving process | Restarting `guacd` ends its sessions | Terminals and most desktops resume when the edge restarts (§9) |
| Agents | None | MCP, a CLI, SDK adapters, a policy on every action, confirmations, take-over |
| Recording | A protocol dump, opt-in for each connection | Every session, encrypted, hash-chained and signed |
