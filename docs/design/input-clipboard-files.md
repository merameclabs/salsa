# Design: input, clipboard and files

How a person's keyboard, pointer and clipboard reach a remote desktop through a browser, how
files move, and what a target's policy decides of each. [The architecture](../PLAN.md) says
where this sits. [§5](#5-designed-not-built) lists what this design names and the code doesn't have.

## 1. Keyboard

### RDP

Windows fixes a desktop's keyboard layout when it is signed in to, and keeps it through every
reconnect. So the layout is chosen at connect time, and Salsa remembers it: the adapter tells
the edge the desktop's logon and the layout it asked for, and the store keeps the pair for each
target. An agent that reaches a desktop still signed in then places its shortcuts on that
desktop's own layout.

Two modes:
1. **Physical.** Scancodes from `KeyboardEvent.code`: the key's place on the keyboard, whatever
   is printed on it. Used when the page knows the person's layout, from `getLayoutMap()` in
   Chromium or from the person's own setting in Preferences.
2. **Translated.** Used otherwise. Scancodes in the desktop's layout where the character has a
   key there, and Unicode events where it has none.

**Details:**
- An IME and an emoji picker go through a hidden text box that takes the composition,
  and reach the desktop as Unicode events.
- The lock keys' state (Caps Lock, Num Lock) is sent before the first key or pointer event after
  the desktop gets focus.
- On a Mac, Cmd is sent as Ctrl unless the person turns that off.
- Keys held are released when the desktop loses focus.

### VNC

Keysyms come from `KeyboardEvent.key`. Where a server supports QEMU's extended key events and
says so, the page's scancodes go instead, and the lock keys' lights follow the server's.

### Agents

An agent's `type` takes text. The node chooses how to send it by the target: keysyms to a VNC
server, Unicode events to Windows, the US layout's keys and then Unicode to another RDP host.
The result's `method_used` says which.

### Shortcuts and keyboard lock

A browser keeps some keys for itself (Ctrl+W, Alt+Tab, the Windows key).

- **In full screen,** the page asks the browser to give it the keyboard:
  `navigator.keyboard.lock()` in Chromium, `requestFullscreen({keyboardLock: "browser"})` where
  a browser has that. The operating system's own shortcuts (Alt+Tab, Cmd+Tab, the Windows key)
  stay with it.
- **The session menu** sends what can't be typed: Ctrl+Alt+Del, the Windows key, Alt+Tab.
- **Leaving the desktop with the keyboard** (WCAG 2.1.2): Ctrl+Alt+Shift+Enter, or a chord of the
  person's choosing, moves focus out of the desktop to its toolbar.
- **In a window,** the page asks before it is closed, since Ctrl+W can't be caught.

## 2. Pointer

- **Motion** is read from `pointerrawupdate` where the browser has it, else `pointermove`, and
  sent at most once every 4 ms with the latest position.
- **Buttons and the wheel are never delayed.** A press or release goes at once with its
  position, ahead of any motion waiting.
- **The wheel:** deltas accumulate, and every 50 pixels is one notch.
- **A locked pointer** ("Full screen with the mouse locked", for a program that reads the
  mouse's movement) sends relative motion. RDP carries it as relative pointer events where the
  host takes them; otherwise the node turns it into positions.

## 3. Clipboard

**What is carried:**
- **RDP:** text, HTML and images, between the browser's text, HTML and PNG and Windows'
  `CF_UNICODETEXT`, "HTML Format" and `CF_DIB`.
- **VNC:** text.
- **HTML is rebuilt from an allowlist, both ways.** References to UNC paths and `file:` URLs are
  dropped, and so are images fetched from the web. Otherwise pasting a copied page into Windows
  can make it sign in to an attacker's server with the person's NTLM credentials.

**From this computer to the remote one:**
- The page listens for the browser's `paste` event, which needs no permission prompt. It
  doesn't stop the Ctrl+V or Cmd+V that caused it.
- The adapter holds that keystroke until the host has taken the new clipboard, or for a second.
- The session menu's **Paste from this computer** reads the clipboard directly
  (`clipboard.read()`), for when no key was pressed.

**From the remote one to this computer:**
- On the person's copy keystroke, the page writes a `ClipboardItem` whose value is a promise,
  and fills it when the host's text arrives. After 2 s with nothing it rejects, so a copy of
  nothing doesn't clear the local clipboard.
- A copy made from a menu on the remote desktop arrives with no keystroke in the page. The page
  tries to write it, and where the browser refuses, a toast offers **Copy it here**.

**Policy, enforced at the node** (`crates/salsa-ledger/src/clipboard.rs`): each target says
which directions and which formats (text, HTML, images) its clipboard carries, and how large a
transfer may be. Each transfer is in the audit log with a keyed hash (HMAC) of what was
carried, so two transfers of the same content can be matched without the log holding the
content. With `[dlp]`, each transfer of a desktop's clipboard is first sent to a webhook of the
operator's, which allows or refuses it. An error or a timeout refuses it.

## 4. Files

- **SSH:** files move over SFTP: Upload and Download in the session's menu, or a file dropped
  on the terminal. A target's setting allows both directions, one, or neither. A file is 1 GiB
  at most, and each transfer is in the audit log.
- **Agents** read and write files with `fs_read` and `fs_write`
  ([`agent-surface.md`](agent-surface.md)), under the agent policy.
- **RDP and VNC** have no file transfer.

## 5. Designed, not built

None of this is in the code:

- **RDP drive redirection** and copying files through the clipboard.
- **Printing** (a redirected printer that gives the browser a PDF).
- **A microphone.**
- **Touch and pen** (RDP's touch channel), and handling made for phones and tablets: the
  on-screen keyboard, a wake lock.
- **Resuming a file transfer,** and a policy by file type.
- **A method for an agent's `type`** chosen by the agent, and a report of characters that
  couldn't be sent.
- **Raw pointer deltas** (`unadjustedMovement`) for a locked pointer.
- **Format lists sent ahead of a copy keystroke** (`clipboardchange`).
- **Limits on how fast a person may type,** where a target's clipboard is closed inbound.
