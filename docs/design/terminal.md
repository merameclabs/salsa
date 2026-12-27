# Design: terminals (an authoritative emulator plus state sync)

Part of Salsa's design (`../PLAN.md` §6, D7).

## 1. Gateway SSH client (russh)

**Auth:**
- per-session ephemeral keys with CA certificates (`security.md` §3);
- vaulted keys or passwords;
- keyboard-interactive prompts relayed to the user.

**Host keys:** a host CA, or **admin-approved** pins. No first-user TOFU.

**Compatibility:**
- legacy algorithm profiles per connection, for network gear. ssh-dss is not supported by russh;
- ProxyJump;
- an SCP fallback.

## 2. Engine

**Pairing:**
- The gateway runs **libghostty-vt**, and the browser renders with **ghostty-web**.
- Using a matched pair avoids disagreements about character width (VS16, ZWJ sequences, flags,
  ambiguous widths).
- Fallback, allowed only if S4 proves zero divergence: `alacritty_terminal` with xterm.js. That
  requires registering the gateway's width table as xterm.js's Unicode provider, and an explicit
  cursor move (CUP) after every non-ASCII run.

**Queries:** the gateway answers **every query the engine parses**, locally and faster than a round
trip. Unanswered startup probes stall shells and editors. The queries include:
- DA, DSR/CPR, DECRQM, DECRQSS, XTVERSION, XTGETTCAP;
- kitty `CSI ? u`;
- OSC 4, 10 and 11, from the client theme;
- `CSI t`, from client metrics.

**Input encoding:** keys are encoded according to the terminal's current modes: application
cursor, bracketed paste, mouse modes and kitty keyboard flags.

**Paste sanitization:** `ESC[201~` and C0 controls are stripped from pasted text, including agent
`shell_write` and `send` text.

**Side-effect policy:** enforced at emulator level, not by filtering raw bytes:
- OSC 52 set and query;
- the OSC 8 scheme allowlist;
- OSC 1337 `File=`;
- ZMODEM detection;
- kitty graphics and sixel.

**Synchronized output:** DECSET 2026 is honoured through libghostty-vt's render hold, with a 1 s
timeout.

## 3. Sync to clients

**Diffs:**
- Each viewer receives diffs against the **sent** state.
- The encoding is a restricted VT subset that includes the alternate screen (DECSET 1049).

**Pacing:**
- **Burst-end sending:** a diff is sent after 1–2 ms of quiet, and never later than 8 ms after
  the first change. That is Mosh's collection interval, and it avoids shipping half-drawn
  redraws.
- **Under backpressure:** at most about two frames per RTT (SRTT/2, clamped to 20–250 ms).
- **A stream of output nobody is typing at:** at most one diff every 50 ms (20 a second). Each
  diff costs about 100 bytes of headers on the wire, more than the line of text it carries. An
  echo, a command's output within 250 ms of its input, and the first change after a quiet spell
  aren't held.

**Scrolling:**
- Scrolling is emitted as **a line feed at the bottom margin with the top margin at 0**. That is
  what fills scrollback in xterm.js and ghostty; `CSI S` drops lines instead.
- Lines skipped under congestion become a **gap marker**. A separate **history view** fetches them
  from the recorded PTY bytes, so there is no large in-memory scrollback.

**Resize:** every diff carries a **geometry epoch**, and the client never reflows on its own.

**Late join** is a diff from the empty state.

**Resume** starts from the last diff sequence number the client acknowledged.

## 4. Client

- **Local features:** selection, search and copy.
- **Typeahead:** Mosh-style local echo when the smoothed round trip is over 16 ms (and until it
  falls to 8 ms).
  - **Why not Mosh's 30 and 20 ms:** those are a native terminal's, which draws an echo when it
    comes. A page draws once a frame (16.7 ms at 60 Hz): a prediction is in the frame after its
    key, an echo in the frame after the round trip. Past a frame of round trip the echo is
    always a frame or more behind the prediction; under half a frame it is in the same frame
    more often than not, and nothing is predicted, numbered or acknowledged.
  - **Shown only in a confirmed epoch:** a printable key at the end of the cursor's row, or
    Backspace there, is predicted; it is shown once some prediction since the last key that
    can't be predicted (Enter, a control key, a paste, a click) has been confirmed. So nothing
    shows at a no-echo prompt, or in a program that doesn't echo what is typed.
  - **Confirmed by the echo, refuted by the ack:** a prediction is made only in a blank cell,
    so a diff after which the cell shows the predicted character is its echo, and confirms it
    at once. Only `echo_ack` (the key was written 50 ms or more before this screen was taken)
    can say that a key was *not* echoed: a tentative prediction then dies unseen, and a shown
    one is rolled back with every later one. A predicted blank (a space, Backspace) is judged
    by the ack alone.
  - **The ack rides the next diff:** the gateway owes the controller a diff for an ack alone
    50 ms after it wrote a key the page can't predict (the page predicts nothing until then),
    and 250 ms after one it can. While a line is typed, each key's echo carries the ack of the
    key before it, and a key costs its echo and nothing else; the ack-only diff goes for the
    last key of a burst. The cost: a shown prediction that was wrong stays 200 ms longer than
    it would with an ack 50 ms after every key.
  - **One frame a key:** predictions are drawn on an overlay, a canvas over the rows they are
    on (one row at a prompt) and no larger: a second layer of the terminal's size cost the
    browser four times the compositing for every frame. The echo of predictions the overlay
    shows, in the default colours and not underlined, changes no pixel (the page knows it by
    the diff's bytes: one run of those characters at their place, then the cursor's place in
    a cell the overlay covers): it is written to the emulator and judged, and no frame is
    asked for it. The terminal is drawn with it, and the overlay without, in the next frame
    anything asks for (the next key's prediction, while a person types), or 250 to 500 ms
    later. So a key typed on a predicted line costs the browser one frame, as it does with
    no prediction, not a frame for the prediction and one for its echo.
  - underlined above 80 ms (until 50 ms);
  - disabled for agents and for viewers.
- **Accessibility:** a screen-reader mode, which is a pass criterion for S4.
- **Drawing:** the canvas is drawn only when its picture changes (a diff, the cursor's place or
  its blink, the place in the scrollback, a selection, a link under the pointer), from an
  animation frame that is asked for only then. The emulator's screen is copied out of its
  WebAssembly memory once for each change of it (a write or a resize), whoever reads it and
  however often: a key typed read the whole screen at the key, at its echo and in the echo's
  frame, a fifth of a millisecond each time, with one change among the three. A terminal nobody types at gives the browser no
  frame to begin or to composite but its cursor's blink, and a key's echo is the next frame's
  only work. An `echo_ack` that comes alone (in a diff
  that only places the cursor where it is, when no other diff has carried a numbered key's ack) doesn't reach the
  page's thread while no prediction can be shown (an SRTT that hasn't gone above 16 ms, or has
  fallen to 8 ms): the net worker knows it by its bytes (the place the last diff left the
  cursor, and nothing else), acknowledges it, and holds its ack, with the time it came, for the
  next diff that goes to the page, or for a second if none does; the page judges it as of that
  time, against the screen it came to. While predictions can be shown, every ack goes to the
  page as it comes, marked by the worker as changing nothing, so that the page writes nothing
  and asks for no frame for it; and one held when that begins goes at once.
- **The cursor** is shown, and doesn't blink, for about a blink after each diff: while a person
  types or a program writes it stays where the eye follows it, and left alone it blinks again.
  The browser's own caret, which the terminal's box has because it is editable for an IME, is
  never shown and never blinks.

## 5. Recording and files

- **Recording:**
  - raw PTY output, captured at the source and before any filtering;
  - input, by policy, with redaction at no-echo prompts;
  - asciicast v2 export.
- **Files:** SFTP.
- **Agents** reach the same engine through `shell_write{view:"screen"}` (`agent-surface.md`).
