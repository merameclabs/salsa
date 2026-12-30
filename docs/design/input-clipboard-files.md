# Design: input, clipboard, files, printing

Part of Salsa's design (`../PLAN.md` §6).

## 1. Keyboard

### RDP

The layout is fixed at connect time: `keyboardLayout` plus the type and subtype (JIS keyboards
are type 7). A reconnect keeps the original layout:
Windows keeps, for a desktop's whole life, that of the connection that signed it in. The adapter
tells the edge the desktop's logon id (the auto-reconnect cookie's) and the layout it asked for
(`FromAdapter::Desk`); the store keeps the pair for each target (`rdp_desks`), so an agent that
reaches a desktop still signed in places its shortcuts on that desktop's own layout.

Two modes:
1. **Physical.** Scancodes from `KeyboardEvent.code`. This is the default when the layout is
   known, from `getLayoutMap()` on Chromium or from the user's setting.
2. **Translated.** Scancodes in the server's layout, falling back to Unicode events.

**Details:**
- IME, mobile and emoji input go through Unicode events from a hidden composition target
  (`compositionend` and `beforeinput`).
- `TS_SYNC_EVENT` is sent on focus.
- An optional Cmd→Ctrl remap is available on macOS.
- Keys are released on blur.

### VNC

Keysyms are derived from `KeyboardEvent.key`. QEMU Extended Key Event and LED state follow
`display-and-media.md` §6.

### Agents

`type{method: unicode|paste|keysym|scancode}` reports `method_used` and any characters it
couldn't send. VNC and QEMU targets default to keysyms, because US scancodes mistype on non-US
guests.

### Shortcuts and keyboard lock

- **Chrome:** `navigator.keyboard.lock()`. It works only top-level and only in fullscreen.
- **Safari 26.4 (macOS only) and Firefox 151+:** `requestFullscreen({keyboardLock:"browser"})`.
  - It can't capture OS shortcuts (Cmd/Alt+Tab, Win).
  - Exiting takes a 1.5 s hold of Esc.
- **Toolbar actions:** Ctrl+Alt+Del, Win and Alt+Tab.
- **Escape from key capture:** documented, for WCAG 2.1.2.
- **Windowed mode:** a `beforeunload` guard, since Ctrl+W, Ctrl+T and Ctrl+N can't be
  intercepted.

## 2. Pointer, touch, pen

**Pointer events:**
- `pointerrawupdate` in a secure context; in Firefox only from 148, because 140–147 report zero
  movement;
- otherwise coalesced `pointermove`.

**Rates and buttons:**
- motion is coalesced to at most one event per 4 ms;
- buttons and keys are never delayed;
- buttons carry position and a sequence number.

**Relative mode:**
- RDP sends `TS_FP_RELPOINTER_EVENT` where both client and server support it, and warps
  otherwise.
- Pointer Lock with `unadjustedMovement`:
  - Chrome on Windows, macOS and ChromeOS (not Linux);
  - Firefox 152+;
  - Safari 18.4+;
  - iOS has no Pointer Lock.

**Wheel:** deltas accumulate fractionally. 120 units are one notch.

**Touch and pen:**
- RDPEI is Phase 3.
- On iOS:
  - `visualViewport` handles the on-screen keyboard;
  - `inputmode="none"` is used with hardware keyboards;
  - a wake lock is held (iOS 18.4+).

## 3. Clipboard

**Formats:**
- Browser text, HTML and PNG ⇄ `CF_UNICODETEXT`, "HTML Format" and `CF_DIB`.
- HTML is sanitized, **with UNC and `file:` references stripped**. Otherwise pasting it can
  trigger NTLM authentication from admin laptops.
- `strict` allows text only.

**Local → remote:**
- Use the `paste` event on the focused hidden textarea. The Ctrl/Cmd+V keydown is not
  `preventDefault()`ed. `clipboard.read()` would prompt every time.
- Forward the keystroke only after the server confirms the format list.
- `clipboard.read()` is used only for the session menu's Paste from this computer.

**Remote → local:**
- On a local copy keystroke, write a **Promise-valued `ClipboardItem` with a timeout**. If the
  remote copied nothing, it rejects instead of clobbering the local clipboard.
- For copies started from a remote menu:
  - write directly if the format list arrives within 5 s of the last user activation (WebKit's
    window);
  - otherwise show a "click to copy" toast.
- Optional: Chrome 144+ `clipboardchange` for proactive format lists.

**Policy, enforced at the gateway:** direction, formats, size, a per-tenant HMAC for audit, and a
DLP webhook that fails closed.

## 4. Files and printing

**RDP:** RDPDR "Salsa Drive" (Phase 2), backed by a staging area on disk or S3. Copy-paste of files
works local→remote only.

**SSH:** SFTP. Agents use `fs_read` and `fs_write` (`agent-surface.md`).

**All transfers:**
- paced, so they never delay input;
- resumable;
- checked against size, type and direction policy.

**Printing (Phase 2):**
- A redirected printer that announces the driver "Microsoft Print to PDF", so the server sends a
  real PDF.
- The PDF is subject to file policy.
- No Ghostscript: it is AGPL and has a history of sandbox escapes.
