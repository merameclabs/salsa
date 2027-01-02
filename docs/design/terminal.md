# Design: terminals

A Salsa terminal is not a pipe of bytes to the browser. The node runs the terminal emulator
itself, and sends each viewer the changes to its screen. That is why Ctrl+C works under a flood
of output, why a watcher who joins late sees the same screen at once, why an agent can read a
full-screen program, and why a host can't send the browser an escape sequence Salsa didn't
choose. [The architecture](../PLAN.md) says where this sits. [§6](#6-designed-not-built) lists what this
design names and the code doesn't have.

## 1. The SSH client

Each session's adapter is the SSH client (russh).

**Signing in,** in this order:
- a key made for the session, with a certificate from Salsa's CA
  ([`security.md`](security.md) §3);
- a password from the vault;
- keyboard-interactive prompts, relayed to the person (a person's terminal only, never an
  agent's).

**Host keys:** a target names a host CA or a pinned key, and the adapter checks it before it
signs in. Nothing is trusted on first use.

## 2. The engine

**Two engines of one family.** The adapter runs **libghostty-vt**, and the browser draws with
**ghostty-web**. Both are Ghostty's emulator, so they agree on the width of a character
(emoji, joined sequences, flags). They are separate packages with their own versions, and where
they differ the gateway sends what both read the same way (it resolves colours to RGB, for one).

**Queries.** A program that asks the terminal a question (its size, its colours, what it
supports) gets its answer from the adapter, sooner than a round trip to the browser. An
unanswered probe stalls a shell or an editor at its start. Answered:
- DA, DSR and CPR, DECRQM, DECRQSS (for `m`, ` q`, `r` and `s`), XTVERSION, XTGETTCAP;
- kitty's `CSI ? u`;
- OSC 4, 10, 11 and 12, from the person's theme;
- `CSI t`, from the browser's own measures.

**Input encoding:** keys are encoded for the terminal's modes of the moment: application
cursor keys, bracketed paste, the mouse modes, kitty's keyboard flags.

**Paste:** `ESC[200~`, `ESC[201~` and control characters other than tab and the line ends are
taken out of a person's pasted text, so a paste can't end its own bracket and run a command.
An agent's `shell_write` is not a paste: its characters, control characters among them, are
written as they are.

**What a host may make the browser do** is decided at the emulator, not by filtering bytes:

| Sequence | What happens | Setting |
|---|---|---|
| OSC 52, write the clipboard | Refused unless allowed; 1 MiB of text at most | `osc52 = "deny"` (the default) or `"allow-write"` |
| OSC 52, read the clipboard | Refused | none |
| OSC 8 links | `http` and `https` | `osc8_schemes` |
| OSC 1337 `File=` | Refused | none |
| ZMODEM | Noticed and cancelled | none |
| kitty graphics, sixel | Refused | none |

The two settings are `[terminal]`'s, and a target's own `[target.terminal]` overrides them.

**Synchronized output:** DECSET 2026 is honoured. The adapter holds its diffs while a program
has it set, for a second at most.

## 3. Sync to clients

**Diffs:**
- Each viewer gets diffs against the screen it was last sent.
- A diff is written in a small subset of VT sequences, the alternate screen (DECSET 1049)
  among them.

**Pacing:**
- **At the end of a burst:** a diff goes after 1 ms of quiet, and never later than 8 ms after
  the first change. Half-drawn redraws aren't shipped.
- **Under backpressure** (two diffs unacknowledged, or 64 KiB queued): about two a round trip
  (SRTT/2, between 20 and 250 ms).
- **A stream of output nobody is typing at:** one diff every 50 ms at most. Each costs about
  100 bytes of headers, more than the line of text it carries. An echo, a command's output
  within 250 ms of its input, and the first change after a quiet spell aren't held.

**Scrolling:**
- A scroll is sent as **a line feed at the bottom margin**, which is what fills the browser's
  scrollback.
- Lines a viewer couldn't be sent in time become a **gap marker**. The app's history view
  fetches them from the session's recording, so the node keeps no large scrollback in memory
  (1,000 lines).

**Resize:** every diff carries a **geometry epoch**, and the client never reflows on its own.

**A late join** is a diff from the empty screen.

**A resume** starts from the last diff the client acknowledged, or from a whole screen when the
node no longer has that one.

## 4. The client

- **Selection and copy** are local.
- **Typeahead:** the page shows a typed character before its echo arrives, as Mosh does, when
  the smoothed round trip is over 16 ms (and until it falls to 8 ms).
  - **Why 16 and 8 ms:** a page draws once a frame (16.7 ms at 60 Hz). Past a frame of round
    trip the echo is always a frame or more behind the prediction. Under half a frame it is in
    the same frame more often than not, and nothing is predicted.
  - **Shown only once confirmed:** a printable key at the end of the cursor's row, or Backspace
    there, is predicted. It is shown once some prediction since the last key that can't be
    predicted (Enter, a control key, a paste, a click) has been confirmed. So nothing shows at a
    password prompt, or in a program that doesn't echo what is typed.
  - **Confirmed by the echo, refuted by the ack:** a prediction is made only in a blank cell,
    so a diff after which the cell shows the predicted character confirms it. Only the
    gateway's `echo_ack` (the key was written 50 ms or more before this screen was taken) can
    say that a key was *not* echoed: a prediction not yet shown then dies unseen, and a shown
    one is rolled back with every later one.
  - **The ack rides the next diff:** while a line is typed, each key's echo carries the ack of
    the key before it. A diff for an ack alone goes 50 ms after a key the page can't predict,
    and 250 ms after one it can.
  - **One frame a key:** predictions are drawn on a small canvas over the rows they are on. An
    echo that changes no pixel the overlay shows asks for no frame of its own, so a key typed
    on a predicted line costs the browser one frame, as it does with no prediction.
  - A prediction is underlined when the round trip is above 80 ms (until 50 ms).
  - Only the person who controls the terminal gets typeahead: not agents, not watchers.
- **Drawing:** the canvas is drawn only when its picture changes (a diff, the cursor, the place
  in the scrollback, a selection, a link under the pointer). A terminal nobody types at gives
  the browser no frame to draw but its cursor's blink.
- **The cursor** is shown steady for about a blink after each diff, so it stays where the eye
  follows it while a person types or a program writes. Left alone, it blinks again.
- **Screen-reader mode** mirrors the terminal's rows as text and announces new output
  ([`validation.md`](validation.md) §7 names its tests).

## 5. Recording and files

- **Recording:**
  - the host's output, as the adapter received it, before any filtering;
  - what the person typed only with `[recording] input` on (off by default). Typed text that
    isn't echoed within a second, as at a password prompt, is stored as its length alone;
  - `salsa recording export` writes asciicast v2.
- **Files:** SFTP, from the session's Files panel, its menu (Upload, Download) or by dropping
  files and folders on the terminal.
- **Agents** read a full-screen program's screen with `shell_write{view:"screen"}`
  ([`agent-surface.md`](agent-surface.md)), from an emulator of the same library.

## 6. Designed, not built

None of this is in the code:

- **Private keys in the vault.** A target signs in with Salsa's certificate, a vaulted password
  or keyboard-interactive.
- **ProxyJump,** an SCP fallback where SFTP is off, and per-connection profiles of legacy
  algorithms for old network gear.
- **Search** in the terminal.
- **A setting** for the sequences the table in §2 marks "none".
- **Sanitizing an agent's `shell_write`.**
