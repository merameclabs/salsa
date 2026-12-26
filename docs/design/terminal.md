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
- **Typeahead:** Mosh-style local echo when RTT is over 30 ms.
  - suppressed at no-echo prompts;
  - disabled for agents.
- **Accessibility:** a screen-reader mode, which is a pass criterion for S4.
- **Drawing:** the canvas is drawn only when its picture changes (a diff, the cursor's place or
  its blink, the place in the scrollback, a selection, a link under the pointer), from an
  animation frame that is asked for only then. A terminal nobody types at gives the browser no
  frame to begin or to composite but its cursor's blink, and a key's echo is the next frame's
  only work. An `echo_ack` that comes alone (in a diff
  that only places the cursor where it is, 50 ms after a numbered key's echo) doesn't reach the
  page's thread while no prediction can be shown (an SRTT that hasn't gone above 30 ms, or has
  fallen to 20 ms): the net worker knows it by its bytes (the place the last diff left the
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
