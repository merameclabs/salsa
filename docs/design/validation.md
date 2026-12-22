# Design: validation

Part of Salsa's design (`../PLAN.md` §3, §10).

## 1. Measurement rig

**Glass-to-glass latency:**
- A USB HID microcontroller injects keyboard and mouse input.
- A photodiode on the panel detects the result.
- This is the only true glass-to-glass measure. It covers native mstsc and Windows App too.

**Browser-internal timing:** Perfetto. Canvas presentation time isn't exposed to web APIs.

**Gateway latency (T1):** SO_TIMESTAMPING, or packet capture with key logging. Pacing and
congestion-window waits are reported separately.

**Field telemetry:**
- per-frame source id, ingress, egress, arrival, decode and *submitted* timestamps;
- presentation time only on V paths rendered through `<video>` with rVFC (MediaStreamTrackGenerator
  on Chrome, VideoTrackGenerator on Safari 18+).

## 2. Network matrix

**Synthetic cases:** about 20 netem cases, each with:
- **fixed-millisecond bottleneck buffers**;
- Gilbert-Elliott bursty loss at 0.5–5%;
- RTT of 1, 20, 80 or 200 ms;
- rate caps of 2, 10 or 50 Mbps.

**Real traces:** Mahimahi recordings of LTE and hotel Wi-Fi.

**Constrained networks:**
- a case where UDP is rate-policed;
- a WSS-only enterprise proxy.

**S3 comparisons:**
- V against WebRTC at 1–2% bursty loss;
- Cubic against BBRv3.

## 3. Interop lab (nightly)

**Windows:**
- **Versions:** Windows 10 22H2; Windows 11 24H2 and 25H2; Server 2016, 2019, 2022 and 2025.
- **Variants:** each with and without a GPU, with and without the AVC444 GPO, plus an RDSH farm
  with a broker.
- **Recorded per host:**
  - the negotiated caps, including Server 2016's ceiling;
  - W;
  - the codec histogram and LC mix;
  - whether the first frame after an `Epoch` is an IDR;
  - whether a re-advertise accepts changed flags.

**Other targets:**
- **RDP:** xrdp 0.9 (legacy) and 0.10, gnome-remote-desktop, KRDP.
- **VNC:** TigerVNC, x11vnc/Xvfb, QEMU/Proxmox, macOS Screen Sharing, RealVNC.
- **SSH:** OpenSSH, Dropbear, and network gear images.

**Browsers:**
- Chrome, Edge, Firefox (current and ESR 128+; **not** ESR 115, which lacks WebCodecs) and
  Safari 26.x;
- on Windows, macOS, Linux, iPadOS and ChromeOS.

## 4. Agent host matrix (S8)

**Hosts:**
- Claude Code;
- claude.ai and Claude Desktop;
- ChatGPT developer mode;
- VS Code;
- Cursor;
- the OpenAI Agents SDK;
- the Anthropic MCP connector and OpenAI hosted MCP (text-only connectors).

**Tests for each host:**
- **retry** with no double actions, and `step` handled correctly ≥ 99% of the time under
  parallel calls;
- **approval** (`confirm` timeouts, MRTR without loops);
- **revoke** and take-over;
- **timeout** clamping;
- **image delivery**.

**Settle corpus:** spinners, video, toasts, first-logon Windows, Progressive refinement, caret
blink. The target is zero false settles.

**Measurements:**
- T9 density, with paced recording and with full-rate recording;
- median image tokens per step;
- the 60-minute ack-floor behaviour on Windows.

## 5. Correctness

- **Codecs:** differential decoding against FreeRDP on recorded GFX streams. Lossless codecs must
  be bit-exact.
- **V:** text legibility on the text corpus at the configured bitrate.
- **Terminals:** fuzzed differential tests between the gateway engine and the client renderer,
  plus vttest and esctest.
- **Agents:** the MCP conformance suite.
- **Parsers:** continuous fuzzing of every parser (SWP, GFX, RFB, VT, SSH callbacks, CIMD
  documents).

## 6. Comparators

- **Humans:** Guacamole 1.6, rustguac (H.264 passthrough), KasmVNC 1.5, Selkies 2.0, IronRDP web,
  native Windows App and mstsc.
- **Agents:** E2B Desktop, Daytona, Cua.

## 7. Accessibility

Each line names the test that holds it (`web/tests/e2e/`).

- The canvas has `role="application"` and an accessible name ("Remote desktop", on a desktop's
  screen). Held by `app-a11y.spec.ts`, "no axe violation on any route, in either theme", which
  finds the desktop's screen by that role and name, and runs axe on every route of the app in both
  themes: it fails for a view of `web/app/src/routes.ts` it ran no axe on.
- There is a documented escape from key capture (WCAG 2.1.2): Ctrl+Alt+Shift+Enter, or the
  person's own chord, which the session's toolbar says beside it and `docs/homelab.md` documents.
  Held by `app-session.spec.ts`, "the escape chord leaves the session for its toolbar" (and its
  hint, in "a terminal opens in the app through the elements, and closes"), `desktop-input.spec.ts`,
  "a viewer's escape chord moves focus out of the desktop, which has no toolbar", and
  `desktop-keyboard.spec.ts`, "full screen locks the keyboard, and the escape chord leaves it".
- The take-over and hand-back controls sit outside the capture area: in the session's bar, never in
  the element. Held by `app-runs-lease.spec.ts`, "an MCP agent's desktop, watched in a tab, asks
  for a person; they take over and hand back".
- An `aria-live` log announces agent actions: the agent panel's steps are a `role="log"` (polite
  live region) that each step joins as it happens. Held by `app-runs.spec.ts`, "an admin sets up a
  provider, and a person gives an agent a task beside a desktop and follows it to the end".
- The terminal has a screen-reader mode, which is a pass criterion for S4. Held by
  `app-session-controls.spec.ts`, "screen-reader mode mirrors the terminal's rows and announces new
  output", and `screen-reader.spec.ts` (its four tests: off until turned on, the rows mirrored,
  new output announced once, the alternate screen followed).
- The web UI has stable test IDs, and every UI action has an API equivalent. Held by
  `app-a11y.spec.ts`, whose run of every route also fails for a control (a link, a button, a
  field, anything focusable) with no `data-testid`, and by `app-contract.spec.ts`, "every request
  the app makes is an operation of api/openapi.json or a sign-in route, and the CSP holds".
- A screen-reader pass in a real screen reader is a person's to do:
  sign in, a terminal in screen-reader mode, a desktop and its escape chord, the agent panel's log
  during a run, a confirmation answered.
