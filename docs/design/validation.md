# Design: validation

How Salsa's claims are held: what is measured and how, which hosts, browsers and agent hosts it
has been run against, and what hasn't been tried. It is for someone weighing the numbers on
other pages, or adding a check. [`checks/README.md`](../../checks/README.md) lists the checks
themselves, and [the reports](../reports/README.md) are the measurements.
[§8](#8-not-done) lists what a reader might expect and hasn't been done.

## 1. How things are measured

Every number Salsa publishes is software timing: a check, a benchmark or a lab script reads a
clock on the machine it runs on.

- **Latency in the browser** is taken from the page's own events and frames in a headless
  Chromium (a key's event to the first frame that shows its effect).
- **Latency the gateway adds** is the time from a message's arrival at the node to its
  departure.
- **Cost** is CPU time and proportional memory (PSS) read from `/proc`, for each process.
- **Limits in checks.** A check that measures holds the number to a limit, and fails when it is
  over. The limits are set for a development machine, so they are looser than the targets in
  [the architecture](../PLAN.md) §3, which they name.

Nothing is measured glass to glass, from a physical key to light on a panel, and nothing is
compared with a native client such as `mstsc`.

## 2. Networks

- **The benchmark** shapes a real link into six profiles (`bench/profiles.toml`): a LAN,
  broadband, transcontinental, lossy Wi-Fi (2% loss each way), mobile and a constrained link
  (250 ms, 1 Mbit/s).
- **Checks** of the transports use `netem` for delay and loss, and a link that drops UDP, to
  hold the fall back to WSS.

## 3. Hosts and browsers

**RDP hosts** run in a lab, with the table in [Desktops](../desktops.md#rdp-desktops): Windows
Server 2016, 2019, 2022 and 2025, and GNOME Remote Desktop. xrdp 0.9 works with `auth = "tls"`. The checks run against FreeRDP's server.

**VNC servers:** TigerVNC and x11vnc in the checks. macOS Screen Sharing and a Proxmox console
by hand in a lab.

**SSH servers:** OpenSSH.

**Browsers:** the app was walked in Chrome, Edge and Firefox on Windows and in Safari on macOS
([`reports/browser-matrix.md`](../reports/browser-matrix.md)). The browser tests run in
Chromium.

## 4. Agents

- **Agent hosts.** Claude Code, VS Code's MCP handshake (with the MCP TypeScript SDK's client)
  and the OpenAI Agents SDK ran the retry, confirmation, revocation, timeout and image scenarios
  against Salsa's server, each driven by a scripted model, not its real one. [Agents on real tasks](../reports/yardstick.md) has
  runs with real models.
- **Settling.** An observation after an action waits for the screen to settle. A corpus of
  screens that never quite settle (a spinner, a toast, a video, a blinking caret) is held to
  zero false "settled" answers (`checks/43-settling-steps-and-staleness-on/corpus.sh`).
- **Density.** `checks/desktop/t9.py` runs 200 agents' desktops through one Salsa
  (`reports/t9-density.json`).
- **MCP conformance:** the MCP conformance suite's server scenarios that apply to Salsa run
  against it (`checks/08-mcp-server/conformance.sh`).

## 5. Correctness

- **The wire protocol:** the Rust and TypeScript implementations of SWP are held to one file of
  golden vectors (`testdata/swp/vectors.json`).
- **RDP codecs:** Salsa's decoders are compared with FreeRDP's on recorded streams
  (`checks/27-rdp-windows-codecs/differential.sh`).
- **Terminals:** the gateway's engine and the browser's are fed the same random streams, at
  least 100,000 of them, and must end on the same screen with none diverging
  (`checks/04-terminal-client/`). `vttest` and `esctest` run against the gateway's engine
  (`checks/03-terminal-fidelity/`).
- **Fuzzing:** four targets, for the parsers of bytes an attacker controls: SWP, the terminal's
  VT stream, RFB and RDP graphics (`crates/salsa-fuzz/`). The checks run each briefly.
- **Failure:** `kill -9` of each of Salsa's processes, and of a whole node in a cluster, with
  what must survive checked ([`reports/slo.md`](../reports/slo.md)).
- **The API:** every request the app makes must be an operation of `api/openapi.json`, and the
  guides' examples are checked against it.

## 6. Comparators

One: Apache Guacamole 1.6, on the same targets, in the same browser, over the same shaped
links ([`reports/bench.md`](../reports/bench.md)). `bench/` is the tool, and anyone can run it.

## 7. Accessibility

Each line names the test that holds it (`web/tests/e2e/`).

- A desktop's canvas has `role="application"` and an accessible name ("Remote desktop"). Held
  by `app-a11y.spec.ts`, "no axe violation on any route, in either theme", which finds the
  desktop's screen by that role and name, and runs axe on every route of the app in both
  themes: it fails for a view of `web/app/src/routes.ts` it ran no axe on.
- There is a documented escape from key capture (WCAG 2.1.2): Ctrl+Alt+Shift+Enter, or the
  person's own chord, which the session's toolbar says beside it and
  [the user's guide](../guides/user.md#the-keyboard-and-the-escape-chord) documents. Held by
  `app-session.spec.ts`, "the escape chord leaves the session for its toolbar" (and its hint, in
  "a terminal opens in the app through the elements, and closes"), `desktop-input.spec.ts`,
  "a viewer's escape chord moves focus out of the desktop, which has no toolbar", and
  `desktop-keyboard.spec.ts`, "full screen locks the keyboard, and the escape chord leaves it".
- The take-over and hand-back controls sit outside the capture area: in the session's bar,
  never in the element. Held by `app-runs-lease.spec.ts`, "an MCP agent's desktop, watched in a
  tab, asks for a person; they take over and hand back".
- An `aria-live` log announces agent actions: the agent panel's steps are a `role="log"` (polite
  live region) that each step joins as it happens. Held by `app-runs.spec.ts`, "an admin sets up
  a provider, and a person gives an agent a task beside a desktop and follows it to the end".
- The terminal has a screen-reader mode. Held by `app-session-controls.spec.ts`, "screen-reader
  mode mirrors the terminal's rows and announces new output", and `screen-reader.spec.ts` (its
  four tests: off until turned on, the rows mirrored, new output announced once, the alternate
  screen followed).
- The web UI has stable test IDs, and every UI action has an API equivalent. Held by
  `app-a11y.spec.ts`, whose run of every route also fails for a control (a link, a button, a
  field, anything focusable) with no `data-testid`, and by `app-contract.spec.ts`, "every request
  the app makes is an operation of api/openapi.json or a sign-in route, and the CSP holds".

## 8. Not done

- **A glass-to-glass latency rig,** and any comparison with native clients.
- **A pass with a real screen reader.** The tests above check roles, names and live regions,
  not what a person using NVDA, JAWS or VoiceOver hears.
- **Hosts not run:** desktop Windows 10 and 11, KDE's KRDP, RealVNC, QEMU's own VNC server,
  Dropbear and network gear's SSH.
- **Browsers not run:** Firefox ESR, ChromeOS, and Safari on an iPad (a first try failed to
  open desktops, and the fix hasn't been tried there).
- **Agent hosts not run:** claude.ai, ChatGPT and Cursor.
- **Networks not run:** recorded traces of mobile and hotel networks, and bursty loss models.
- **Comparators not run:** KasmVNC, Selkies, rustguac, and agents' desktop services.
- **Continuous fuzzing,** and fuzz targets for the SSH, clipboard, audio and CredSSP parsers.
- **A cluster larger than three nodes** ([`reports/scale.md`](../reports/scale.md)).
