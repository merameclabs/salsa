# The app in real browsers

The app walked as a person uses it, in Chrome, Edge and Firefox on Windows Server 2025 (November
2026) and in Safari on macOS 15 (December 2026). `docs/design/browser-matrix.md` says what Salsa
expects of each browser; this says what happened.

- **How:** the walk (`tools/walk/walk`) drove each browser through its own WebDriver server, a
  window of 1280 × 900 in a 1920 × 1080 desktop, against a Salsa on AWS (Graviton, a Let's Encrypt
  certificate, sign-in through Amazon Cognito) built from `15aeac29` (with the Firefox fix below;
  each record's `server_commit` names it), with SSH, VNC (Xfce on Ubuntu 24.04, TigerVNC) and RDP
  (Windows Server 2025, NLA) targets. The Windows machine has no GPU.
- **Safari:** the same walk, against a Salsa built from `f6c314d2` (with the Safari fix below), in
  Safari 27.2 on macOS 15.8.3 on an AWS `mac1.metal` (an Intel Mac mini 2018), through
  `safaridriver`. Its window was 1280 × 900 too.
- **The record:** [browser-matrix.json](browser-matrix.json), one entry per browser: each step's
  result and what it saw, and each session's path.
- **Not in it:** iPadOS and ChromeOS, and Safari on macOS 26, which a `mac1.metal` can't run.
- **Older than the codec:** these builds encoded a desktop's video (V) as H.264, as the paths in
  the table say. Today's builds encode it as AV1, which every browser here but Safari decodes;
  Safari decodes AV1 only on a device with a hardware AV1 decoder, and a 2018 Intel Mac has none.
  The walk hasn't been run again since.

## The walk, by browser

| Step | Chrome 158.0.8127.89<br>Windows Server 2025 (10.0.26100.33822) | Edge 157.0.4341.57<br>Windows Server 2025 (10.0.26100.33822) | Firefox 161.0<br>Windows Server 2025 (10.0.26100.33822) | Safari 27.2<br>macOS 15.8.3 (24H241) |
|---|---|---|---|---|
| Sign in (OIDC) | ✓ | ✓ | ✓ | ✓ |
| SSH: open, type | ✓ | ✓ | ✓ | ✓ |
| SSH: copy to this computer | ✓ | ✓ | ✓ | ✓ |
| SSH: paste from this computer | ✓ | ✓ | ✓ | ✓ |
| VNC: open, type, paste | ✓ | ✓ | ✓ | ✓ |
| RDP: open, type, paste | ✓ | ✓ | ✓ | ✓ |
| Full screen and back (RDP) | ✓ | ✓ | ✓ | ✓ |
| Play the SSH recording | ✓ | ✓ | ✓ | ✓ |
| Admin: add a connection, delete it | ✓ | ✓ | ✓ | ✓ |
| Admin: change a person's roles | ✓ | ✓ | ✓ | ✓ |
| Agent: direct it, take over, hand back | ✓ | ✓ | ✓ | ✓ |
| SSH's path | WebTransport | WebTransport | WebTransport | WSS |
| VNC's path | WebTransport · V (WebCodecs H.264, WebGL2) | WebTransport · V (WebCodecs H.264, WebGL2) | WebTransport · V (WebCodecs H.264, Canvas2D) | WSS · V (WebCodecs H.264, WebGL2) |
| RDP's path | WebTransport · passthrough (WASM codecs, WebGL2) | WebTransport · passthrough (WASM codecs, WebGL2) | WebTransport · V (WebCodecs H.264, Canvas2D) | WSS · passthrough (WASM codecs, WebGL2) |
| Passed | 11 of 11 | 11 of 11 | 11 of 11 | 11 of 11 |

What each step does is in `tools/walk/README.md`, "The walk". In short: the typing is read
back from the terminal's screen, and on a desktop from the keys and the pasted text the page sent;
copy and paste go through the system's clipboard with the paste keys (Ctrl+C and Ctrl+V into a field
of the page); full screen is the session's own button, left with the escape chord
(Ctrl+Alt+Shift+Enter); the recording plays to its end and shows what was typed.

## What the paths say

- **WebTransport in Chrome, Edge and Firefox.** Every session there connected over WebTransport
  (HTTP/3 to UDP 8443), as the session's Details said; none fell back to WSS.
- **WSS in Safari,** by the client's rule: in WebKit, `auto` is WSS alone (below).
- **Full screen locks the keyboard** in each: Chrome and Edge with `navigator.keyboard.lock()`
  (the walk read `lock: keyboard`), Firefox 161 with full screen's own `keyboardLock`
  (`lock: fullscreen`). In each, Escape alone stays in full screen and the escape chord leaves it.
- **Firefox drew without WebGL2** on this machine: it has no GPU, and Firefox doesn't offer WebGL2
  on Windows' software renderer, where Chrome and Edge use WARP (*Microsoft Basic Render Driver*).
  So Firefox wasn't in desktop mode, and its RDP desktop came over V, decoded with WebCodecs, the
  fallback for a browser out of desktop mode (`web/packages/client/src/egress.ts`). A Windows machine with a GPU would
  give it passthrough as Chrome's.

## What failed, and what was done

- **Firefox: taking over an agent's desktop hung at Connecting** (fixed,
  `web/packages/client/src/link.ts`). A desktop's join posted its `join` to the net worker before
  the session's `init`, whenever its own promises settled before the session's key pair was made:
  the worker drops what comes before `init`, so the join never connected. In Firefox it did each of the
  three times tried; in Chrome and Edge the key came first. The link now holds what the worker can't take before `init`
  and posts it right after (`link.test.ts`). Firefox then took over and handed back, as the table
  says.
- Nothing else failed in these three browsers.
- **Safari: its networking process crashed under Salsa's WebTransport** (fixed,
  `web/packages/client/src/net/transport.ts`). Safari 27.2 on macOS 15.8.3 has a `WebTransport`
  that sends no packet (nothing reached UDP 8443 on the server, where `nc -u` from the Mac did), and
  Salsa's dial crashed `com.apple.WebKit.Networking` (SIGSEGV in Network.framework,
  `nw_protocol_webtransport_stream_remove_input_handler`) in 2 of 3 forced opens and 2 of 5 raced
  ones. That process is every tab's: each of their connections dropped, and so did the walk's
  browser, at its first SSH session, in both of the walks before the fix. WSS alone never crashed
  it. A page can't tell macOS 15 from 26 (Safari's user agent says 10_15_7 on each), so in WebKit
  (Safari, and every browser on iOS and iPadOS) `auto` is now WSS alone, and `?transport=webtransport`
  still tries it. Then Safari walked 11 of 11, twice. Whether WebTransport works in Safari on macOS 26 or
  iPadOS 26 hasn't been tested.
- **Safari: what the walk itself needed:** safaridriver
  refuses a click on an element in a shadow root (`click intercepted`: the targets' search, the
  agent panel), so the walk clicks there with the mouse; and its element send once lost a key in
  Cognito's email field, so the sign-in types and reads its fields back. Neither is Salsa's: a
  person's click and typing reach both.
- **Safari 26.6 on iPadOS 26 and macOS, tried by hand** (not part of the walk): an SSH terminal
  opened, typed, copied and pasted; no desktop opened. The desktop's view observed its canvases'
  size with a `ResizeObserver` and `box: 'device-pixel-content-box'`, which WebKit doesn't have, so
  the session's constructor threw (fixed, `web/packages/client/src/desktop.ts`: it observes
  `content-box` where the device-pixel box is refused). `web/tests/e2e/desktop-webkit.spec.ts`
  opens a VNC and an RDP desktop in Playwright's WebKit, and Safari 27.2 opened both in the walk
  above. The fix hasn't been tried again on an iPad.
