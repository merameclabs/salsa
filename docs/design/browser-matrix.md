# Design: browser capability matrix (October 2026)

Part of Salsa's design. Everything here is verified in Phase 0 (S2, S3), and every API is
feature-detected at runtime.

**Minimum supported browsers:**
- current Chrome and Edge;
- Firefox (desktop) 130+ and ESR 128+;
- Safari 26.x.

**Unsupported, or V/stills only:**
- Firefox Android, which has no WebCodecs;
- Firefox ESR 115.

| Capability | Chrome/Edge | Firefox (desktop) | Safari 26.x | Salsa handling |
|---|---|---|---|---|
| WebTransport | ✓ (no HTTP/2 fallback) | ✓ (no HTTP/2 fallback) | ✓ 26.4. **Falls back to HTTP/2 unless `requireUnreliable`**. `createWritable()` datagrams only; `maxDatagramSize` 1024. **Safari 27.2 on macOS 15.8: sends no packet, and its networking process crashed under half of Salsa's dials** | `requireUnreliable`; datagram shim; ≤ 1000 B. In WebKit, `auto` is WSS alone (`isWebKit`, transport.ts); `?transport=webtransport` still tries it |
| WebTransport `reliability` attributes | ≈ 157 | ≈ 158 | ✓ | Assert `supports-unreliable` |
| `serverCertificateHashes` | 100+ (ECDSA) | 125+ | 26.4 (`allowPooling:false`) | Self-signed homelab, ≤ 14-day certificates |
| WebCodecs video / audio | ✓ / ✓ | ✓ / ✓ (130+) | ✓ / ✓ (26.0+) | `optimizeForLatency` is mandatory |
| AV1 in `VideoDecoder` (the gateway's video, V) | ✓ software and hardware | ✓ software and hardware | Only on a device with a hardware AV1 decoder (Apple's M3 and later, iPhone 15 Pro and later); no software decoder | The page probes `av01` and names what it decodes in `Open`'s `video`. A browser without it gets the lossless rects for a VNC desktop, and passthrough for an RDP one, until the gateway makes VP9 (planned, not built) |
| H.264 in `VideoDecoder` (an RDP host's AVC over passthrough; V from a gateway built with its own H.264) | ✓ | ✓ with the system's libavcodec on Linux | ✓ | The gateway relays a host's AVC and decodes none of it; its own H.264 is a build feature no shipped build has (`display-and-media.md` §7.2) |
| `isConfigSupported` | Software "yes" for any size unless `prefer-hardware` | Varies | Varies | Probe with `prefer-hardware` and the real dimensions |
| `copyTo` from GPU-backed frames | Synchronous unless the destination is a SharedArrayBuffer | GPU frames give RGB only | IOSurface can be mapped | No browser full colour until Phase 3 |
| `desynchronized` | `HTMLCanvasElement` only | ✗ | ✗ | Main-thread presenter spike (S2) |
| WebGL2 in a worker | ✓. No SwiftShader auto-fallback since 138; 4 contexts off the main thread, 16 on it | ✓ | ✓. No `contextlost` event | basic mode via Canvas2D; poll `isContextLost` |
| WebGPU | ✓ (Linux: Intel Gen12+ only) | Windows (`importExternalTexture` 144+) and Apple Silicon | ✓ | Deferred to Phase 3 |
| `devicePixelContentBoxSize` | ✓ | ✓ | ✗ (`observe` with `box: 'device-pixel-content-box'` throws a TypeError) | DPR × CSS-size fallback; the observe falls back to `content-box` (`observeDevicePixels`, desktop.ts) |
| `pointerrawupdate` | ✓ (secure context; 142+) | 148+ (140–147 report zero movement) | ✗ | Coalesced `pointermove` fallback |
| Pointer Lock `unadjustedMovement` | Windows, macOS, ChromeOS (not Linux) | 152+ | 18.4+ (no iOS) | Warp emulation |
| Keyboard lock | `navigator.keyboard.lock()` (top-level, fullscreen) | Fullscreen `keyboardLock` 151+ | Fullscreen `keyboardLock` 26.4 (macOS only) | Toolbar for OS shortcuts |
| WebSocketStream | ✓ | ✗ | ✗ | Upload gating in the app |
| `ImageDecoder` | ✓ | ✓ | ✗ | `createImageBitmap` for stills and JPEG |
| Trusted Types | ✓ | 148+ | 26+ | |
| ClipboardItem with a Promise | ✓ | ✓ | ✓ (5 s activation window) | Timeout plus reject |
| `clipboardchange` | 144+ | ✗ | ✗ | Optional |
| DBSC | 146+ (Windows) | ✗ | ✗ | Where available |
| MediaStreamTrackGenerator / VideoTrackGenerator | MSTG (main thread) | ✗ | VTG (18+, workers) | Best-effort field presentation timing on V |
| Window Management API | ✓ | ✗ | ✗ | Phase 3 multi-window |
| Fullscreen on iPhone | n/a | n/a | ✗ (iPad: limited) | |
| Codec reclamation (Chromium) | Hidden page, 90 s inactive, above a per-OS pressure threshold (Windows > 6, macOS > 24, Linux > 0) | — | — | 60 s hidden grace, then close decoders (`display-and-media.md` §8.4) |
