# Design: what Salsa needs of a browser

Salsa's client checks for features, not versions: each API below is detected when the page
loads, and the page does the next best thing without it. This page says what each is used for,
what happens without it, and which browsers the app has been run in.
[`display-and-media.md`](display-and-media.md) §8 describes the client itself.

## Browsers it has been run in

The app was walked end to end (sign-in, an SSH terminal, a VNC desktop, an RDP desktop, the
clipboard, full screen, a recording) in Chrome 158, Edge 157 and Firefox 161 on Windows, and in
Safari 27.2 on macOS. [`reports/browser-matrix.md`](../reports/browser-matrix.md) is the
record, with the path each session took. The browser tests run in Chromium.

Not run: Firefox ESR, ChromeOS, and Firefox on Android. On an iPad, terminals worked and
desktops didn't open in a first try; the fix hasn't been tried there. The app has no layout
made for a phone.

## What it uses

| Feature | Used for | Without it |
|---|---|---|
| WebAssembly | The terminal's emulator. RDP's codecs, for passthrough | No terminal. A desktop is served as video |
| WebGL2 | Compositing an RDP desktop on passthrough | Where WebGL runs in software, a 2D compositor draws passthrough. With no WebGL2 at all, the desktop is served as video |
| WebCodecs `VideoDecoder`, AV1 | The gateway's video (V). The page probes `av01` and tells the server what it decodes | A VNC desktop arrives as lossless rectangles, and an RDP desktop on passthrough. Safari decodes AV1 only on a device with a hardware decoder (Apple's M3 and later, iPhone 15 Pro and later) |
| WebCodecs `VideoDecoder`, H.264 | An RDP host's own H.264, relayed in the Video profile. Video from a server with `[gpu]` | The host is asked not to send H.264 |
| WebTransport, with `serverCertificateHashes` | The session's transport, with datagrams for pointer motion and sound | WSS |
| WebCrypto, with non-extractable keys | The key a session's ticket is bound to | Needed |
| WebAuthn | Passkeys | Sign-in through an identity provider only, and no changes that ask for a passkey |
| Keyboard lock (`navigator.keyboard.lock()`, or full screen with `keyboardLock`) | Giving a full-screen desktop the browser's shortcuts | The session menu sends Ctrl+Alt+Del, the Windows key and Alt+Tab |
| `navigator.keyboard.getLayoutMap()` | Knowing the person's keyboard layout, to send physical keys to RDP | The person's own setting in Preferences, else keys are sent as characters |
| A `ClipboardItem` whose value is a promise | Copying from the remote desktop on the person's keystroke | A toast offers **Copy it here** |
| `ResizeObserver` with `devicePixelContentBoxSize` | A canvas whose pixels are the screen's, one to one | The CSS size × the device pixel ratio. Safari throws on the option, and the page falls back |
| `pointerrawupdate` | Pointer motion as it happens | `pointermove` |
| Pointer Lock | "Full screen with the mouse locked", for a program that reads the mouse's movement | No locked pointer |
| Trusted Types | Closing the DOM's script sinks. The server's policy requires them | The policy is ignored by a browser without them |
| `SharedArrayBuffer` (a cross-origin isolated page) | A ring shared between the page and its network worker, so an echo is drawn a frame sooner | Messages between them |

## Notes on particular browsers

- **Safari and every browser on iOS and iPadOS (WebKit): WSS alone.** In Safari 27.2 on macOS
  15.8, `WebTransport` sent no packet, and its networking process crashed under half of Salsa's
  dials, which cuts every tab's connections. So the client doesn't try WebTransport in WebKit.
  `?transport=webtransport` still does.
- **WebTransport datagrams** are 1000 bytes or less, since Safari's limit is 1024, and are
  written with `createWritable()` where the browser has it.
- **A WebTransport connection is asked for with `requireUnreliable`,** so that a browser doesn't
  quietly use HTTP/2, which Salsa doesn't serve it over.
- **A hidden tab.** Chromium reclaims the codecs of a page hidden for a while. Salsa's page gives
  its decoders up itself after 60 s hidden, and resumes when it is shown.
- **Firefox on Linux** decodes H.264 with the system's libavcodec.

## Not used

The client doesn't use WebGPU, a
`desynchronized` canvas, WebSocketStream, the Window Management API (several windows for
several monitors), device-bound session credentials, `clipboardchange`, or frame timing through
`MediaStreamTrackGenerator`.
