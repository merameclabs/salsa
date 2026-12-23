# Salsa: Architecture & Plan

**The scale-out** is whole nodes on one store
with a relay between them (`design/reliability-and-scale.md`, "Several nodes"). §4's deployment
shapes, §9, §10's Phase 2 and the glossary say it. It replaces an earlier plan of a separate
control service, a message bus and connectors: elsewhere, read "gateway node" as a node and
"control" as the store and a node's link to it (§12); where §8 names a connector or a cell, the
connector's place is the Salsa client's, and the cell is the instance.

**Where things are:**
- this document: decisions, targets, architecture, cost, roadmap;
- `docs/design/`: mechanics.

**Design documents** in `docs/design/`:

| Document | Covers |
|---|---|
| [`display-and-media.md`](design/display-and-media.md) | SWP display model, RDP GFX relay, acks, H.264 and AV1, VNC, `salsa-frame`, V, stills, browser renderer, audio |
| [`transport.md`](design/transport.md) | SWP transport and channels |
| [`terminal.md`](design/terminal.md) | Terminals |
| [`input-clipboard-files.md`](design/input-clipboard-files.md) | Input, clipboard, files, printing |
| [`agent-surface.md`](design/agent-surface.md) | The agent surface |
| [`security.md`](design/security.md) | Security architecture |
| [`reliability-and-scale.md`](design/reliability-and-scale.md) | Reliability and scale |
| [`validation.md`](design/validation.md) | Validation |
| [`browser-matrix.md`](design/browser-matrix.md) | Browser capability matrix |

Salsa is a clientless gateway for RDP, SSH and VNC, with a host daemon later. It is built for
the modern browser and meant to replace Apache Guacamole where latency, image quality, cost per
session, security and programmability matter. It serves two kinds of user with one core:

- **humans in a browser**, who need low latency and high fidelity;
- **AI agents over MCP, an API or a CLI**, who need deterministic observation and action,
  structured shell access, and guardrails.

---

## 1. Executive summary

**The problem with Guacamole.** `guacd` decodes every remote screen and re-encodes it as
PNG/JPEG/WebP tiles. Those travel as base64 text through a Java tunnel to a Canvas2D client. The
costs:
- it burns server CPU on every session;
- it loses quality to generation loss;
- it adds latency;
- it ignores the client's video hardware;
- it offers agents nothing.

Guacamole 1.6 (June 2025) added RDP GFX, but guacd still decodes it. H.264 reaches the browser
only in forks.

**Salsa's thesis is a decode-once gateway with explicit cost classes.**

1. **The gateway owns all protocol state.** That covers RDP ZGFX history, GFX caps and acks,
   surfaces, caches and codec contexts, VNC zlib streams, and terminal screens. It emits a
   validated, protocol-neutral display command stream (SWP).
2. **Per viewer, one of three egresses:**
   - **passthrough** forwards the target's own codec payloads (for example ClearCodec,
     Progressive and H.264) to a capable primary viewer, and the gateway does no pixel work;
   - **V** is gateway-encoded video (AV1) from `salsa-frame`, a sandboxed Rust engine that holds
     the decoded state;
   - **stills** are JPEG/WebP snapshots for thumbnails and embeds.
3. **Three session classes chosen by policy:**
   - `lean` is passthrough only, with no server pixel work;
   - `full` runs `salsa-frame` always and is the default when monitoring, sharing or agents
     apply;
   - `strict` is V-only, so no target-controlled bitstream reaches a browser.
4. **Terminals are synchronized state.** An authoritative gateway emulator sends Mosh-style
   diffs, so sanitization, freshness under congestion, instant joins and agent text snapshots
   come for free.
5. **Agents are first-class.** The MCP, CLI and SDK paths are designed around how real hosts
   behave: retries, timeouts, parallel calls, text-only connectors. Agents get per-action policy,
   approvals and human take-over.
6. **Security by compartment and reliability by design.** Each part of the node is isolated:
   - an edge that holds no credentials;
   - one sandboxed adapter per session;
   - a decoder that holds no credentials;
   - encoders that never parse target input;
   - a dialer that reaches only authorized targets.

   Sessions survive edge restarts and hours of control-plane outage. Revocation, by contrast,
   fails closed per role.

### Decision table

| # | Decision | Why | Cost | What could reverse it |
|---|---|---|---|---|
| D1 | The gateway is a **protocol-aware relay**. It owns state and forwards validated codec payloads | Opaque forwarding broke resume, join, monitoring and validation. Transcoding everything costs CPU and quality | ~2.5 MB of ZGFX history per RDP session, plus parsing | S1 interop |
| D2 | **Decode once and egress per viewer** (passthrough, V or stills) | Local problems (join, lag, weak client, hidden tab) get a local IDR or still, never a global reset of the target stream (in `full`/`strict`) | `salsa-frame` decode in `full`, and encode per V viewer | S7 and S9 costs |
| D3 | Session classes **`lean` / `full` / `strict`** by policy | Makes density against capability explicit, so efficiency claims are stated per class | Policy complexity | — |
| D4 | **WebCodecs plus WASM codecs plus a WebGL2 compositor** for passthrough; **one V path** for everything else, and later for Salsa Host | RDP GFX isn't a WebRTC media track, and one video path beats three | Client WASM codecs (Progressive is the default Windows path) | S2 client budget; S3 may move V to WebRTC (str0m) |
| D5 | **WebTransport (`requireUnreliable`) plus first-class tuned WSS** | No cross-channel head-of-line blocking, and datagrams for audio and pointer. WSS is needed on networks that block UDP | Two transports | S3 |
| D6 | **Gateway-synthesized GFX acks with egress-based shaping.** A visible passthrough primary never waits on `salsa-frame` | End-to-end flow control without letting the server decoder throttle humans | Ack rules (design doc) | S1 (Windows window W) |
| D7 | **Terminal state sync** with a matched engine pair (libghostty-vt on the gateway, ghostty-web in the browser) | Ctrl-C works under floods; sanitized output; joins; agent snapshots | One engine dependency | S4 |
| D8 | **Agents through three paths:** MCP tools, `salsa exec` via the agent's own Bash tool, and vendor computer-use adapters | Meets each host where it is. Coding agents already have Bash | Host matrix upkeep | S8 |
| D9 | **Compartments:** supervisor, edge, node agent, per-session adapter, `salsa-frame`, `salsa-encode`, GPU encode broker, dialer, control, keys | A parser bug yields one session, not the node | More processes per session (PSS budget) | S7 density |
| D10 | **Kerberos-first, least-delegation credentials.** SSH certificates ≤ 1 h with compensating controls | Protected Users and NTLM-off domains; hostile targets | Configuration burden on AD | S6 |
| D11 | **Recording at the source:** local fsync'd spool, anchored off the node, with a low-fps audit track | Integrity without coupling live sessions to S3 or control | Disk, plus a small encode per `full` session (policy) | S7 |
| D12 | **Rust everywhere server-side.** IronRDP, russh, a custom RFB client, shared Rust/WASM codecs. C only inside sandboxes | Memory safety plus one codec codebase | IronRDP GFX maturity (new when this was decided) | S1; FreeRDP stays the test oracle |

---

## 2. Goals and non-goals

**Goals, in priority order:**
1. **Low latency for humans.** Within about one vsync of native clients.
2. **High fidelity.** Lossless text where the source sends it; smooth motion; 1:1 device pixels.
3. **Agent usability.** Deterministic, auditable, token-efficient, guarded.
4. **Security.** Compartments; no credentials on clients; honest enforcement.
5. **Efficiency.** No server pixel work unless a class needs it; decode once; encode per viewer.
6. **Reliability.** Sessions outlive component restarts and control outages.
7. **Operability.** One distribution: one node for a homelab, several of the same for an
   enterprise.

**Non-goals for now:**
- native desktop apps;
- P2P and NAT traversal;
- gaming at 120 Hz or more;
- client USB and smart-card redirection;
- AVC444 full-colour recombination, in both browser and server (Phase 3, opt-in);
- FIPS 140-3 in Phases 1–2;
- server-side OCR or element detection;
- built-in LLM features;
- hosting sandboxes.

**Users:**
- **humans:** homelab, enterprise PAM and bastion, MSPs (multi-tenant), and embedders;
- **agents:** computer-use loops, shell and coding agents, platforms running sandbox fleets that
  need live view and take-over, and PAM-for-agents.

---

## 3. Targets

Each target names its workload and the spike that owns it. They are measured on the
`design/validation.md` rig: HID injection, a photodiode and SO_TIMESTAMPING.

| # | Metric (workload) | Target | Owner |
|---|---|---|---|
| T1 | Gateway-added latency on the passthrough path, in `lean` and `full`, at T5/T5f load | p50 < 0.5 ms, p99 < 2 ms (pacing reported separately) | S7 |
| T2 | Input-to-photon, LAN, passthrough, host at 60 fps (typing, scroll, window drag) | ≤ native + 1 vsync + 5 ms at p50, ≤ native + 2 vsyncs at p95. Chrome/Windows ≤ native + 10 ms **if** S2's main-thread presenter wins | S1, S2 |
| T2v | Input-to-photon via V (typing, scroll) | GPU broker: ≤ passthrough + 8 ms at p50. Software: ≤ passthrough + 20 ms | S9 |
| T3 | SSH echo | Terminal model updated by RTT + 2 ms; on screen by RTT + 1 vsync; predicted echo within 1 vsync | S4 |
| T4 | Time to first frame | RDP with Kerberos NLA < 1.5 s and SSH < 0.5 s (LAN, p50). An agent's first settled observation on a warm target < 3 s | S1, S8 |
| T5 | `lean` density (office mix of about 1 Mbps; recording on) | ≤ 3 vCPU per Gbps relayed, plus ≤ 0.5 vCPU per 1,000 sessions. PSS ≤ 14 MB at p50 and ≤ 20 MB at p99. Node capacity = min(CPU, NIC egress) | S7 |
| T5f | `full` overhead (Text profile, office content) | Decode ≤ 10% of a core at p95 per active session. Approximate PSS per session, with SMALL_CACHE / with the full cache: 1080p ≤ 60 / 140 MB; 2880×1800 ≤ 110 / 190 MB; 4K ≤ 160 / 240 MB. These need lazily allocated Progressive tiles | S7 |
| T5v | V encode | GPU broker: ≥ 50 full-motion 1080p30 encodes per two-engine Ada GPU, or ≥ 100 damage-gated encodes at ≤ 15 fps on average. Software: ≤ 15% of a core per office-content 1080p stream | S9 |
| T6 | Bandwidth vs Guacamole 1.6 | ≥ 2× lower on scroll and video; ≤ Guacamole on static text | S3 |
| T7 | Client cost, 1080p60 scroll, 2022 reference laptop, Chrome | ≤ 25% of one core on the H.264 path; ≤ 60% on WASM Progressive (tile-parallel); decoder lag 0 | S2 |
| T8 | Fidelity | Lossless codecs bit-exact against FreeRDP. H.264 within decoder tolerance. V text legibility measured on the text corpus | S1, S9 |
| T9 | Agents, per 16 vCPU (Text profile with SMALL_CACHE, 1280×800, office corpus) | ≥ 200 sessions with paced recording and one observe per 3 s. Full-rate recording measured separately. Observe-after-act ≤ settle + 100 ms at p50. Gate on median image tokens per step | S8 |
| T10 | Reliability | ≥ 99.9% resume success across an edge restart. Standard roles survive a 4 h control outage. Privileged roles freeze at T = 5 min of revocation staleness and terminate at 2T. Kill ≤ 2 s at p99 on a connected gateway. ≤ 1 Salsa-caused termination per 1,000 session-hours | S7, M4 |

---

## 4. Architecture on one page

```
 Browsers: desktop mode (WASM codecs + WebCodecs + WebGL2) | basic (V only) | lite (JS-only V or stills)
 Agents:   MCP hosts | `salsa exec` via the agent's Bash tool | SDK adapters for vendor computer-use APIs
                │ WebTransport (requireUnreliable) | WSS | HTTPS
 ═══════════════▼══════════════════════════════════════════════════════════════════ internet
 ┌─────────────────────────────── Node: a whole `salsa serve` ────────────────────────────────┐
 │ SUPERVISOR   parses nothing; holds listeners + adapter socketpairs; restarts edges         │
 │ EDGE         QUIC/H3/WT, WSS, HTTPS, MCP; tickets + PoP; no target credentials             │
 │   control    a library in the edge: authn, MCP authorization server, policy, approvals,    │
 │              inventory, placement, the audit log                                           │
 │ KEYS         SSH CA, vault, recording key wrap; the same on every node; never in the edge  │
 │ NODE AGENT   node identity, authorization leases, kill log, frame budget, anchors          │
 │ ADAPTER      one per session; protocol client + state owner + policy + recorder;           │
 │              holds that session's credentials; cannot connect(); own uid                   │
 │ SALSA-FRAME  one per full/strict session; decodes validated SWP; no creds, no network      │
 │ SALSA-ENCODE / GPU ENCODE BROKER   encode V from raw frames; never parse target bytes      │
 │ DIALER       opens only ticket-authorized, policy-allowed host:port; passes fds            │
 └──────┬───────────────────────────────┬───────────────────────────────┬─────────────────────┘
        │ SQL                           │ the relay (node keys)         │ dials, or is dialled
 ┌──────▼──────────────────────┐ ┌──────▼──────────────────────┐ ┌──────▼─────────────────────┐
 │ STORE, one an instance:     │ │ OTHER NODES, each the same: │ │ TARGETS: RDP/SSH/VNC hosts │
 │ SQLite on one machine, or   │ │ a request about a session,  │ │ that a node dials, and     │
 │ Postgres. Which node holds  │ │ a run or a held call that   │ │ computers that run the     │
 │ what, kills, what waits for │ │ another node holds is       │ │ SALSA CLIENT, which        │
 │ a person, inventory, audit  │ │ carried to that node        │ │ connects out to any node   │
 └─────────────────────────────┘ └─────────────────────────────┘ └────────────────────────────┘
```

**The passthrough data path:**
target → adapter, which runs TLS/CredSSP, decompresses ZGFX, parses and validates, rewrites the
SPS, and emits SWP → edge → browser, which decodes with WebCodecs and WASM and composites in
WebGL2.

**The V data path:**
adapter → `salsa-frame`, which decodes once on the CPU → raw damaged frames over sealed shared
memory → `salsa-encode` (AV1) or the GPU broker (NVENC: H.264) → edge → browser (WebCodecs).

**Deployment shapes** (`design/reliability-and-scale.md`, "Several nodes"):
- **All-in-one:** `salsa serve` runs every process from one distribution, with SQLite and a
  local spool. One node is a complete deployment, with nothing else to install.
- **Scale-out:** several nodes, each that same `salsa serve`, on one store, which is Postgres
  once they are on more than one machine. A node joins with one token and has the instance's
  keys. Any node answers any request, carrying it over the relay to the node that holds the
  session, so a load balancer in front needs nothing sticky. There is no separate control
  service, no message bus and no connector tier: a computer that no node can dial runs the
  Salsa client. Keys on KMS or an HSM stay Phase 2's.
- **From the first to the second** without starting over: the store is copied from SQLite to
  Postgres, and a second node joins.

---

## 5. Session classes, egress and cost

### 5.1 Which viewer gets which egress

| Viewer | `lean` | `full` | `strict` (Phase 2) |
|---|---|---|---|
| Primary on a desktop client with a healthy link | passthrough | passthrough | V (its own encoder) |
| Primary with a degraded link (bandwidth deficit ≥ 3 s after ack shaping) | passthrough, shaped | V (its own encoder). Returns to passthrough within 30 s by fast-forward, otherwise at a budgeted `Epoch` | V |
| Primary hidden ≤ 60 s | Gateway buffers; acks pause at the replay bound, so the source waits. Fast-forward on return | Buffered within the replay bound while `salsa-frame` keeps the source flowing. Fast-forward on return, or V if the bound was exceeded | paused |
| Primary hidden > 60 s | SuppressOutput; `Epoch` on return | V on return, passthrough at the next `Epoch` | V |
| Primary on a basic or lite client | promote to `full` | V (its own encoder) | V |
| Watcher, co-controller or admin monitor | promote to `full` | V `watch` rung (shared, with temporal layers) | V |
| Thumbnail, dashboard or lite fallback | promote to `full` | stills (≤ 2 fps) | stills |
| Agent | n/a: agents always run `full` | observed directly from `salsa-frame` | observed directly from `salsa-frame` |

**Promotion** from `lean` to `full` attaches `salsa-frame` at an `Epoch`. On V10.3–V10.7 hosts that
is an in-channel GFX reset, which every viewer sees as a repaint. On older hosts it is an ARC
reconnect.

**Demotion** from `full` back to `lean` is allowed after a hold-down period. It simply stops
`salsa-frame`, with no `Epoch`.

**Forced `Epoch`s** are budgeted at one per 10 minutes and at most 5% of session bytes per hour.
They are scheduled at idle moments.

### 5.2 RDP caps profiles

The profile is picked at launch from the host's readiness data (GPO, GPU, codec histogram), the
client's DPR, the workload and the class.

| Profile | What Windows sends | When |
|---|---|---|
| **Text** (`AVC_DISABLED`) | ClearCodec, Planar and Progressive. Progressive is lossy until its final pass | Agents (with SMALL_CACHE). `full` and `strict` by default, because they then need no server-side H.264 decoder. DPR-1 desktops |
| **Video** (AVC allowed) | Default policy: mostly Progressive, with AVC for detected video. With the `AVC444ModePreferred` GPO: full-screen AVC444, about 2–5× less bandwidth on GPU hosts | `lean` on GPO hosts at DPR ≥ 2 or with video-heavy use. `full` only with a configured server H.264 decoder (libavcodec in the sandbox, or hardware; as built, OpenH264 in a build with the `h264` feature) |

Browsers render only the AVC444 *main view* (4:2:0). Full-colour recombination is Phase 3.

### 5.3 Cost per class

These are estimates, validated in S7 and S9.

| | `lean` | `full` (Text) | `full` (Video) | `strict` |
|---|---|---|---|---|
| Server pixel work | none | decode once (Rust codecs) | decode once, including H.264 (licensed decoder) | decode plus encode per viewer |
| CPU | ≤ 3 vCPU/Gbps | + ≤ 10% of a core at p95 per active session | + 0.7–1.4 cores per full-motion 1080p60 AVC444 session (software decode) | + encode (GPU broker preferred) |
| Memory (PSS) | ≤ 20 MB | 60–240 MB, by resolution and cache | + 30–60 MB | + encoder state |
| Client | WASM and WebCodecs | the same for the primary; V viewers use WebCodecs AV1 | the same | WebCodecs AV1 only |
| Sessions per 16 vCPU / 64 GB, office mix (indicative) | ≈ 1,000 at ≤ 3 Mbps average (network-bound) | ≈ 250–400 (memory-bound at 1080p) | ≈ 30–100 (CPU-bound) | bound by GPU: 50–100 per GPU |

Against Guacamole: even `strict`, the most expensive class, is one decode plus one video encode
per viewer stream. Clients then decode with WebCodecs, in hardware where they have it. Guacamole encodes PNG/JPEG on the CPU for
every session.

---

## 6. How it works (summary)

Mechanics are in `docs/design/`.

### RDP

The source is `design/display-and-media.md`.

**Connection and credentials:** IronRDP adapter; X.224/TLS with certificate validation, or
Kerberos mutual auth, before any secret leaves the gateway.

**GFX relay:**
- ZGFX is decompressed at the gateway.
- **`Layout`** is translated from ResetGraphics, and caches survive it.
- **`Epoch`** comes from a re-advertise or ARC, and resets everything.
- Codec contexts and scaled outputs are tracked.
- Semantic misses trigger a reset.

**Acks:** one per frame, in order, zeroed at each `Epoch`. Shaped by egress, with an honest byte
`queueDepth`. `SUSPEND_FRAME_ACKNOWLEDGEMENT` is never used.

**Autodetect:** answered at the gateway, from the primary's link when it is on passthrough. Without
one, it reports min(target-leg capacity, k × the top rung's rate).

**H.264 hygiene** (a host's AVC over passthrough):
- `optimizeForLatency` is mandatory;
- the SPS is rewritten (reorder = 0, POC-aware, byte-identical across repeats) with explicit
  colour tags;
- the gateway checks that the first frame after an `Epoch` is an IDR.

**Other:**
- DISP with DesktopScaleFactor;
- CAL persistence on a stable hardware ID;
- redirection only to an allow-set, using the FQDN so Kerberos works;
- legacy (non-GFX) hosts are decoded in `salsa-frame` and served as V.

### VNC

- **Gateway side:** the gateway inflates zlib and forwards self-contained rects to a LAN primary.
  Everyone else gets V.
- **Keys:** derived from `KeyboardEvent.key`, using QEMU extended key events once confirmed.
- **Proxmox:** handled through its API ticket flows.

### V

**Encoder:**
- **Shape:** AV1 Main, 8 bit, from libaom's real-time encoder with its screen-content tools
  (`design/display-and-media.md` §7.2, with the measurements behind the choice); H.264 High,
  CABAC from a GPU's NVENC. No reordered frames, infinite GOP.
- **Negotiation:** a viewer names the codecs it decodes (`av1`, `vp9`, `h264`), and a session's
  V is one codec, the server's first choice among its opener's. A viewer that can't decode it
  gets rects or stills.
- **Rate control:** low-delay CBR with a 1–2-frame VBV, plus a key-frame size cap.
- **Static content:** a low-QP refinement pass.
- **Encoder placement:** in the GPU broker (GPU-resident surfaces, damage-rect uploads, GPU colour
  conversion) or in `salsa-encode` (software). Never inside `salsa-frame`.

**Delivery:**
- A primary on V gets its own encoder. Shared `watch` rungs use temporal layers that are dropped
  per viewer.
- At most one join key frame per rung every 2 s, masked by an immediate still.
- Font smoothing is turned off for V-first sessions.

### Terminals

The source is `design/terminal.md`.
- **Engine:** an authoritative libghostty-vt on the gateway answers every terminal query and
  enforces side-effect policy.
- **Sync:**
  - restricted-VT diffs against the sent state, sent at the end of each burst (1–2 ms of quiet,
    8 ms at most) and paced by backpressure;
  - scrollback filled by line feeds at the bottom margin;
  - a history view for gaps;
  - geometry epochs;
  - DECSET 2026 honoured.
- **Client:** ghostty-web with typeahead. Typeahead is off for agents.

### Browser client

The source is `design/display-and-media.md` §8 and `design/browser-matrix.md`.

**Client modes:**
- **desktop:** WASM codecs, WebCodecs and WebGL2;
- **basic:** V only (WebGL2, or Canvas2D capped at 1080p30 without a GPU);
- **lite:** JS only, rendering V or stills, for MCP Apps and embeds.

**Threading:** separate net and display workers.

**Presenters:**
- a main-thread `desynchronized` presenter is a candidate for Chrome/Windows (S2);
- Safari blits at FrameEnd.

**Lifecycle:** a 60 s hidden-tab grace period, and explicit handling of decoder reclamation and
context loss.

**Requirements:** no SharedArrayBuffer or COOP/COEP needed.

### Transport

The source is `design/transport.md`.
- **WebTransport:** `requireUnreliable`; datagrams at 1000 bytes or less, through an API shim.
- **WSS:** rate-scaled chunking and `TCP_NOTSENT_LOWAT`.
- **Congestion control:** Cubic with pacing; quinn `send_window` = rate × (SRTT + 10 ms).
- **Tickets:** sent in the first frame with nonce PoP.
- **Resume:** time-bounded replay, authorized locally under the outage model (§9).

### Input, clipboard, files, audio

The source is `design/input-clipboard-files.md`.
- **Keyboard:** RDP physical/translated modes, and IME via Unicode.
- **Clipboard:**
  - the `paste` event is used for local→remote;
  - remote→local writes a Promise-valued ClipboardItem, with a timeout;
  - clipboard HTML is sanitized, with UNC and `file:` references stripped.
- **Audio:** AAC passthrough or Opus 20 ms + RED.
- **Printing:** "Microsoft Print to PDF", so there is no Ghostscript.

---

## 7. Agent surface (summary)

The full spec is in `design/agent-surface.md`.

**Three paths:**
1. **MCP tools.** About 10, each annotated:
   - `session_open/close`, `observe`, `act`;
   - `shell_run`, `shell_write`;
   - `fs_read`, `fs_write`;
   - `request_human`, `wait_event`.
2. **`salsa exec` and the CLI,** called through the agent's own Bash tool. This is the
   recommended path for Claude Code and Codex.
3. **SDK adapters** for vendor computer-use APIs:
   - the Anthropic toolset, in both tool shapes;
   - the OpenAI Agents SDK `Computer`, with `on_safety_check`;
   - Gemini.

**What reaches the model:**
- **Content:** every result's `content` is the image, when there is one, plus one text line
  (step, frame, image and screen size, events). Many hosts show only `content`.
- **Hosts:** a host matrix gates desktop tools to image-capable hosts.

**Calls are safe to retry:**
- **Step tokens:** `{lease_epoch, base_frame, seq}`. A step stays reusable until the lease
  changes, the screen resets, or an approval is decided. Each (step, call_id, args) runs once.
- **Stale checks:** only the first desktop action after a new base frame is checked for staleness,
  and only against the tiles under its target.
- **Timeouts:** waits are clamped per host from `clientInfo`, with progress notifications.
- **Retries:** step-bearing tools are annotated `idempotentHint`.

**Observations:**
- an explicit coordinate `transform` and `space` (screen, image or norm1000), with the image
  profile fixed at session open;
- `if_changed_since` saves tokens;
- settling is measured on tile hashes and includes Progressive's final pass;
- a 2 fps ack floor keeps state fresh;
- changes the agent didn't cause are reported as `unsolicited_change` events.

**Shell and files:**
- a Codex-style `shell_run{cmd, workdir, login=true, tty=false, yield_ms, max_output_tokens}`
  that returns head and tail output, a job id and `next_offset`;
- `shell_write` sends input, polls (empty input), signals a process group, and can read the
  screen view of a TUI;
- `fs_read` returns a sha256, and `fs_write` uses Claude-Code-style edits with `if_match`.

**Identity:**
- `McpClient` uses bearer tokens, capped by Cedar with an `actor_assurance` level.
- `ServicePrincipal` requires DPoP or mTLS.
- `on_behalf_of` comes only from the token's `act`/`may_act` chain, and grants the intersection
  of both parties' rights.
- Handles are bound to (subject, actor, run).

**Safety and human in the loop:**
- **Policy and approvals:**
  - per-action Cedar policy with risk-tiered holds;
  - `confirm` comes from the delegating user (M1); `approve` comes from a separate approver,
    with WebAuthn on control's origin (Phase 2);
  - approvals are bound to the screen tiles under the target.
- **Secrets:**
  - `type_secret` is allowed only for secrets rotated after use, and the region is blanked in
    observations;
  - `sudo` runs through a command line the gateway builds itself;
  - human keystrokes are never passed back to the agent.
- **Human control:**
  - input lease operations (`pause`, `take_over`, `hand_back`) and `request_human`;
  - live view through V or stills, plus a lite viewer whose ticket is obtained through an
    app-only tool and bound to the iframe's key.
- **Limits:** a kill switch, budgets and a destination policy for ephemeral targets.

**Lifecycle:**
- `session_open{open_key}` is idempotent;
- `idle_ttl` suspends a session without losing its handle;
- RFB and SSH over WebSocket for HTTPS-only sandboxes, with per-target headers from secret refs;
- `TargetProvider` and **Host-lite** (a Linux sandbox daemon providing AT-SPI and exec) in
  Phase 2.

---

## 8. Security (summary)

The full detail is in `design/security.md`.

**Compartments:**

| Process | Compromise yields | Key controls |
|---|---|---|
| Supervisor | Input into every session on the node | Parses nothing; inherited fds only; peer-credential checks; no ptrace |
| Edge | Live plaintext and bearer tokens of sessions it fronts | Small pre-auth surface; tokens audience-bound to the cell; per-tenant shards for MSPs |
| Node agent | Kill suppression; forged anchors | Minimal and separate; anchors cross-posted to an external witness |
| Adapter | That session's credentials | Own uid, seccomp (no `connect`), `PR_SET_DUMPABLE=0`, cgroup |
| `salsa-frame` | That session's pixels | No credentials or network; pinned software decode; `memory.max` |
| Encoders and GPU broker | Pixels on that GPU | Never parse target bytes; per-tenant brokers (MIG); surfaces zeroed |
| Dialer | Network reach within policy | Destination policy, signed dials, network namespaces |
| Control | Can authorize sessions | Admin on its own site, four-eyes, step-up |
| Keys (Tier 0) | Everything | KMS or HSM, M-of-N, key ceremony |

**Credentials:**
- **RDP:**
  - Kerberos-first CredSSP for the user's own credentials, with a KDC proxy through the
    connector;
  - Restricted Admin or Remote Credential Guard, or LAPS/vault check-out with rotation, for
    vaulted privileged accounts;
  - NTLM and full delegation only by explicit opt-in.
- **SSH:**
  - per-session keys with CA certificates valid for ≤ 1 h;
  - host-bound principals;
  - no forwarding extensions;
  - `permit-pty` only for interactive sessions.

**Recordings:**
- **Capture:** at the source, before any filtering. Agent observations shown before an action are
  stored byte-exact.
- **Durability:** the local fsync'd spool is the durability point. Privileged sessions upload
  within 10 s.
- **Anchoring:** Merkle roots every 5 s, countersigned by control and cross-posted to the
  customer's SIEM or a witness.
- **Encryption:** per-recording keys.
- **Fail-closed** is a separate policy from class: input freezes when spool durability lags by
  N = 30 s.

**MCP authorization server:**
- Metadata fetches go through an SSRF-safe egress proxy.
- Consent is per user and per client.
- No DCR.
- A privileged `McpClient` launch needs WebAuthn with user verification.

**Web:**
- Viewer and playback on registrable domains separate from admin and control.
- `Sec-Fetch-Site` enforcement; `frame-ancestors 'none'` on launch and approval pages.

**Honest enforcement:**
- **Controls:** clipboard, file and print policy; virtual channels; terminal side effects;
  per-action agent policy; target reach; kills; V-only egress.
- **Deterrents:** watermarks, input-rate caps, argv matching.
- **Not claimed:** preventing someone photographing or copying what is visible.

**Incident response for a parser RCE:**
- quarantine sessions by adapter build;
- start new sessions only on patched builds;
- force-cycle affected sessions, with credential rotation;
- seccomp tripwires and encrypted forensic cores;
- notify customers.

---

## 9. Reliability (summary)

The full detail is in `design/reliability-and-scale.md`.

**Edge restarts:**
- The supervisor holds the sockets, so adapters keep their target legs for at least 60 s.
- Stateless-reset keys are derived from a node secret, plus a 1 s heartbeat.
- Resyncs, including V key frames, pass through a token bucket (about 50/s and about 50 MB/s per node).
- Make-before-break is used for planned maintenance.

**Outage model** (one definition for the whole plan). "Control" is the store and a node's
link to it, and the model is about a node that runs and can't reach the store:
- **Leases:** a node's authorization leases last 4 h.
- **The heartbeat** is the node's read of the store's kill log, and its age is the staleness.
- **Resume:**
  - resume is authorized locally, by the node that holds the session, while the heartbeat is
    fresher than T = 5 min, then re-checked against the store asynchronously;
  - resuming from a new network requires the store.
- **Past T,** the node fences itself: no launches, resumes or joins.
- **Kills** travel through the store's kill log, which every node reads:
  - **privileged roles** (`locking: fail_closed`) freeze input at T and terminate at 2T;
  - **standard roles** run until a kill arrives or the lease expires;
  - there is no second kill path: the connector's went with the connector.
- **Clocks:** time is measured on `CLOCK_BOOTTIME`.

**Degradation:**

| Dependency down | Live sessions | Resume | Launch |
|---|---|---|---|
| The store, or a node's link to it | Continue under the outage model | On the session's node, until T | Fail |
| Another node | Those it held end; every other session continues | Fail for those it held | Continue on the nodes that are left |
| Keys or KMS | Continue. SSH reconnects work until certificates expire. Pre-wrapped key pools | Continue | Fail, or degraded |
| Object storage | Continue, spooling at least 1 h locally | Continue | Continue |
| IdP | Continue | Continue | Fail for new logins |

**Scale** (`design/reliability-and-scale.md`, "Several nodes"):
- **Nodes:** every node is a whole `salsa serve`, and a cluster is several of the same. There
  are no control replicas, no bus and no connectors.
- **The store:** one for the instance. SQLite by default, and Postgres for nodes on more than
  one machine, with the same schema on both.
- **What lives where:** a live session, an agent's handle, a run's driver, a held call and a
  Salsa client's link live in one node's memory, and the store says which node. Any node
  answers: a request about what another node holds is carried there over the relay, so no
  sticky load balancer is needed.
- **Kills and what waits for a person** travel through the store. Its kill log is sequenced,
  and how far each node has read it is the SLI.
- **Placement:** a new session opens on the node its connection reached when that node has
  room, else on the node with the most room. `at_capacity` means every node is full.
- **A node's death** ends its sessions, as a restart does, and no more: another node closes
  them in the audit log and takes over its agent runs, and its Salsa clients link elsewhere.
- **Joining** is one token, and the instance's keys are the same on every node.
- **Budgets:** a per-node frame budget is owned by the node agent, and admission control
  degrades rungs before it detaches decoders.
- **The bar:** one instance with 5,000 target computers, 2,000 live sessions and 1,000 agent
  runs at once on about ten nodes, each added node adding its capacity (§5.3).
- **Not planned:** regional cells and residency, tenants, a connector in each site (the Salsa
  client is the path into a network with no inbound port), nodes with different reach.

**SLOs:**
- Salsa-caused terminations per session-hour;
- resume success and its p95;
- launch availability;
- kill p99, connected and partitioned;
- recording RPO.

**Chaos:** a suite per phase, including kill -9 of each process, storage brownouts, Initial floods
and reconnect storms.

---

## 10. Roadmap and gates

### Phase 0: spikes

Each spike has a pre-agreed fallback.

| Spike | Exit criterion | If it fails |
|---|---|---|
| S1 GFX relay | Correct on the Windows matrix (Windows 10/11, Server 2016–2025, ±GPU, ±GPO) and on xrdp, gnome-remote-desktop and KRDP. Records W, the codec and LC mix, IDR-after-`Epoch`, and Server 2016's caps ceiling | Hosts where `Epoch` fails are barred from `lean` (`full` with V only). M2 ships V-first |
| S2 Client | Presenter choice by glass-to-glass latency; WASM Progressive meets T7 without SAB; basic-mode caps; WebKit colour | Route more clients to V; require the AVC GPO for passthrough Video |
| S3 Transport | WebTransport vs WSS on the network matrix; ack shaping keeps p95 queueing ≤ 2 frame intervals; V delay vs WebRTC at 1–2% bursty loss; Cubic vs BBRv3 | V moves to str0m **everywhere** if its p95 delay exceeds WebRTC's by more than 1.5× |
| S4 Terminal | libghostty-vt + ghostty-web: zero divergence under fuzzing, vttest/esctest, every query answered, T3 met, screen-reader pass | Fall back to alacritty_terminal + xterm.js with the width-provider rules |
| S5 Keyboard | 3 OS × 3 browsers × 6 layouts × {RDP physical/translated, VNC/QEMU} | Translated mode by default |
| S6 Credentials | Protected Users, NTLM-off, LAPS, Restricted Admin, Remote Credential Guard, KDC proxy | Narrow the supported credential modes |
| S7 Density | T5/T5f as PSS and vCPU per Gbps; T1 at load; a prototype supervisor survives edge kill -9 | Re-plan class defaults |
| S8 Agents | Host matrix (Claude Code, claude.ai, ChatGPT, VS Code, Cursor, Agents SDK, the Anthropic connector) passes retry, approval, revoke and timeout tests, with `step` handled correctly ≥ 99% of the time; settle corpus; T9; tokens per step | Narrow the host matrix; favour `salsa exec` |
| S9 V encoder | GPU broker vs software: T2v, T5v, IDR-on-join cost, text legibility at the configured bitrate | Make the GPU broker mandatory for V-heavy pools |

### Phase 1: MVP (four shippable milestones)

**M1, SSH for humans and agents:**
- single distribution, SQLite;
- OIDC and passkeys;
- control as MCP authorization server;
- terminal state sync;
- `shell_*`, `fs_*` and `salsa exec`;
- SSH CA;
- recording with spool and anchoring;
- kill switch;
- the `confirm` flow.

**M2, RDP for humans:**
- `lean` and `full` classes, with Text and Video profiles;
- GFX relay with ack and SPS hygiene;
- a **single software V stream for the primary**;
- Kerberos-first NLA;
- clipboard, audio, HiDPI;
- licensing and redirection;
- the audit track.

Not in M2: watcher rungs, the GPU broker, stills.

**M3, agent desktops and V:**
- `observe`/`act` and the agent profile;
- V `watch` rungs and the GPU broker, plus stills;
- watchers and monitoring;
- the lite viewer;
- input lease and `request_human`;
- ephemeral targets and RFB over WebSocket;
- VNC agent mode.

**M4, VNC for humans and hardening:**
- VNC passthrough and V;
- supervisor and edge-restart survival;
- the outage model;
- Phase 1 chaos;
- admin UI;
- the Guacamole importer;
- the interop gate.

### Phase 2: enterprise and scale

- **Scale and connectivity:**
  - several nodes on one store with a relay between them, in place of HA control and a bus:
    Postgres for nodes on more than one machine, a node joined with one token, placement by
    room (`design/reliability-and-scale.md`, "Several nodes");
  - the Salsa client into a network with no inbound port, and fleets enrolled with one key,
    in place of reverse connector legs;
  - edge shards with CID steering;
  - cells and residency are no longer planned.
- **Security and identity:**
  - external vaults and per-tenant CAs;
  - SAML via a broker, SCIM, CAEP;
  - `strict` class, fail-closed locking and an end-to-end input MAC;
  - separate-approver `approve` flows and notifications.
- **Agents and targets:** `TargetProvider` with warm pools; Host-lite.
- **Session features:** multi-monitor (spanning); RDPDR and Print-to-PDF; microphone.
- **Recording:** WORM storage and auditor MP4.
- **Protocols:** Proxmox API consoles, Hyper-V, RD Gateway.
- **Ops:** Phase 2 chaos (Postgres failover, KMS throttling, partitions).

### Phase 3

- Salsa Host, reusing V;
- accessibility trees via an RDP DVC helper or Host;
- RemoteApp and RDPEI;
- WebGPU and multi-window;
- opt-in AVC444 full colour;
- Kubernetes and Docker exec;
- passwordless RDP with a virtual smart card;
- per-viewer forensic watermarks.

---

## 11. Risks and open questions

| # | Risk | Mitigation |
|---|---|---|
| R1 | IronRDP's GFX and reset code is new; the reset is proven on only two hosts | Pin versions; interop lab; upstream budget; FreeRDP oracle; S1 fallback rules |
| R2 | Humans drift off passthrough (tabs, blips, hosts without `Epoch`) | 60 s hidden grace; fast-forward return; byte-budgeted `Epoch`s; S1 and S2 measure time on passthrough using workday traces |
| R3 | Browser cost on the default Progressive path | Tile-parallel WASM; T7 gate; V for weak clients; the AVC GPO |
| R4 | `salsa-frame` and V economics (memory at 4K, NVENC throughput, PCIe) | Text default in `full`; lazy Progressive tiles; GPU-resident surfaces; per-class budgets |
| R5 | Agent loops on real hosts | Host matrix, step semantics, `salsa exec` path, S8 gates |
| R6 | Keyboard and IME | S5 |
| R7 | Credentials in hardened AD | S6, Kerberos-first, KDC proxy |
| R8 | Agent misuse and prompt injection | Per-action policy, screen-bound approvals, secret masking, kill switch. Step tokens give idempotency, not safety |
| R9 | Scope | Milestones; V-first fallback; phase gates |

**Open questions:**
1. Does Windows accept changed caps flags on a re-advertise? That would allow switching Text and
   Video mid-session.
2. What is W on each Windows build?
3. How does the H.264 decoder for `salsa-frame` get licensed under the Video profile: libavcodec
   with patent terms accepted by the operator, or hardware decode? **Decided, for V and for the
   builds Salsa ships:** V is AV1, made with libaom (BSD 2-Clause, with the Alliance for Open
   Media Patent License 1.0), and no shipped build has an H.264 encoder or decoder of Salsa's.
   Salsa's own H.264 (OpenH264 compiled from source: an encoder for V and `salsa-frame`'s
   decoder for the Video profile) is a cargo feature, `h264`, off by default, for an operator
   who has settled the H.264 licensing question for themselves. Without it the Video profile
   is a `lean` session's: the gateway relays the host's AVC to the browser's own decoder. A VP9
   encoder, for browsers with no AV1 decoder, is planned. Still open: libavcodec or hardware
   decode for `salsa-frame`.
4. How many forced `Epoch`s per hour will users tolerate?

---

## 12. Glossary

| Term | Meaning |
|---|---|
| **SWP** | Salsa Wire Protocol: binary, multiplexed channels over WebTransport or WSS |
| **passthrough** | Egress that forwards the target's validated codec payloads; the gateway does no pixel work |
| **V** | Egress of gateway-encoded video from `salsa-frame`'s state: AV1 (H.264 from a GPU's NVENC, or a server built with the `h264` feature) |
| **stills** | Egress of JPEG/WebP snapshots at ≤ 2 fps |
| **rung** | A shared V encoder: `native` (a primary's own) or `watch` (shared, temporal layers) |
| **`salsa-frame`** | Per-session, credential-less decoder and compositor holding the authoritative decoded state |
| **`salsa-encode`** | Software V encoder process. It never parses target bytes |
| **GPU encode broker** | Per-GPU, per-tenant hardware encoder process |
| **supervisor** | Holds sockets and restarts edges. It parses nothing |
| **node** | A whole `salsa serve` on one machine: supervisor, keys, edge, dialer and the per-session processes. One node is a complete deployment, and a cluster is several of the same. "Gateway node" means a node |
| **store** | The instance's one database: SQLite in the state directory, or Postgres for nodes on more than one machine. It says which node holds each live thing. "Control" is a library in each node's edge, and an outage of control is the store, or a node's link to it, being away |
| **relay** | The cluster's own node-to-node link. It carries a request to the node that holds the session, the run or the held call it is about; nodes authenticate each other on it with keys the store publishes |
| **node agent** | The node's duties apart from serving: its identity, authorization leases, the kill log, the frame budget and anchoring. They get no process of their own: they stay in the edge (the design's §2, "Built so far") |
| **placement** | The choice of node for a new session: the node its connection reached when it has room, else the node with the most room |
| **`Epoch`** | SWP event that resets all display state. Produced by an in-channel GFX reset (re-advertise, V10.3–10.7) or by an ARC reconnect |
| **`Layout`** | SWP event translated from ResetGraphics; caches survive it |
| **class** | Session class: `lean`, `full` or `strict` |
| **caps profile** | Text or Video (RDP GFX capabilities) |
| **client mode** | desktop, basic or lite (browser capability) |
| **input lease** | Who controls input in a session (a human or an agent) |
| **authorization lease** | A node's authority to keep its sessions running while it can't reach the store |
| **step** | Retry-safety token on agent calls: `{lease_epoch, base_frame, seq}` |
| **W** | Windows' window of unacknowledged GFX frames |
| **T, N** | Revocation staleness threshold (5 min) and spool-durability freeze threshold (30 s) |

---

## Appendix: Salsa vs Guacamole

| | Guacamole 1.6 | Salsa |
|---|---|---|
| Server pixel work | decode and re-encode every session (CPU, images) | `lean`: none · `full`: decode once · V: AV1 per viewer stream (H.264 on a GPU broker) |
| Client decode | images onto Canvas2D | WebCodecs video (AV1, and a host's H.264) plus WASM RDP codecs, on WebGL2 |
| Joins, lag, weak clients | images per client | local key frame or still; the target stream is untouched (`full`/`strict`) |
| Wire and transport | text plus base64, WebSocket through Java | binary SWP over WebTransport or tuned WSS to a Rust edge |
| Flow control | per hop | end to end: shaped GFX acks, BDP-paced VNC, terminal state sync |
| Terminal | server-rendered images | authoritative emulator plus diffs, rendered on the client GPU |
| Isolation | process per connection | supervisor, edge, adapter, `salsa-frame`, encoders, dialer |
| Reliability | restarting guacd drops its sessions | sessions survive edge restarts and control outages; revocation fails closed per role |
| Agents | none | MCP, `salsa exec`, adapters, per-action policy, take-over |
| Recording | protocol dump, guacenc | source-captured, spooled, anchored, audit track, MP4 |
