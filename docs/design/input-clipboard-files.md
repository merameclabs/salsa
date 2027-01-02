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

A person's files move between their browser and the target with no limit on a file's size, and the
node keeps none of them: bytes stream through it in pieces. A target's setting allows both
directions, one, or neither, and each transfer is in the audit log.

- **Uploads** go in parts of up to 8 MiB, each a request of its own, a few ahead of each other: a
  broken connection costs a part, and the page goes on from the offset the node names. The page
  reads each part from the file as it sends it, never the whole.
- **Downloads** are the browser's own, to its disk. The page only shows their progress.
- **The Files panel** in the app leads with the best way the target has: its folders, its clipboard
  (files sent are pasted there with Ctrl+V, and files copied there are offered to download), or a
  link to open there. A name that is there already is a question, Replace or Keep both.
- **A paste after files were sent** to a desktop's clipboard leaves them there: the page doesn't send
  this computer's clipboard until it has something new.
- **A reload** forgets the files being sent. The session before it waits for them a while, and the
  page asks for the same file to go on with.
- **Several nodes.** Any node takes a file's requests, and streams them to and from the one that
  runs the session.
- **A node's edge that dies** forgets its transfers, but a terminal's adapter keeps the uploads that
  were open. The page hears 404, starts the transfer again, and goes on where the target is, if it
  is the same file: path, size and time of change. A download goes on with a `Range`.
- **What stands still** for a minute is paused, and an hour later cancelled, its unfinished file
  removed from the target. A download whose reader takes nothing for ten minutes is cut off; the
  browser's own resume goes on from there. Within five seconds of an admin turning a target's files
  off, what was going stops.
- **`[dlp]`** is asked about a desktop's files before the first byte, by name and size.
- **Keys and pictures go first:** the pieces of files wait in a queue of their own, behind
  everything else that goes to the session's adapter.
- **Agents** read and write files with `fs_read` and `fs_write`
  ([`agent-surface.md`](agent-surface.md)), under the agent policy.
- **RDP, by the clipboard** (`crates/salsa-adapter/src/rdp/clip_files.rs`): files copied on one
  side are pasted on the other, where the target's `files` setting allows that direction, also with
  the clipboard itself off. [§4.2](#42-files-on-the-rdp-clipboard) says how.
- **RDP, by the Salsa drive** (`crates/salsa-adapter/src/rdp/drive.rs`): the desktop has a
  network drive named Salsa (`\\tsclient\Salsa` on Windows), where the target's `files` setting
  allows a direction. Nothing is stored for it: the files the person offers are listed there and
  read from the page as the host reads them, and a file written there is a download in the page.
  [§4.1](#41-the-salsa-drive) says what it holds and refuses.
- **VNC** carries no files itself. They go by a files connection (§4.3) or an address (§4.4).

### 4.1 The Salsa drive

The drive is MS-RDPEFS over `ironrdp-rdpdr`, and the only device the session announces. 
Windows serves it only to a client that also offers the sound channel (MS-RDPEFS Appendix A<1>), so
a session without sound, as an agent's is, offers that channel too, and neither asks for sound nor
answers on it. A host
whose policy turns drives off answers it with a refusal, or not at all within 30 s of the logon:
the page then hears that this way isn't there (`host_refuses`).

**To the host.** An offered file can be read from any place, any number of times, and can't be
changed, renamed or deleted there. A read waits for the page's bytes, 30 s at most without any.

**From the host.** The page is told of a file a second after its last writer closed it, by the name
it has then, so that a file saved under another name and renamed shows once. One longer than 3 MiB
shows while it is written. Each file is a download of its own, also in a folder.

- **The last 4 MiB of a file are held,** and a write past that waits until the page has taken
  some: up to 5 minutes, and then it fails there. Programs set the length first, as Explorer does,
  and Windows' writes overtake each other (it has eight of 1 MiB out at once): one up to 16 MiB past
  a gap waits for what is missing, for a minute once nothing more comes.
- **One write may be a whole file** (`File.WriteAllBytes`): it is taken in parts of 1 MiB as its
  chunks come, and answered when the last is in. What waits of all files is at most 64 MiB.
- **A file with a write that failed** is never offered: the page says why, and it leaves the drive.
- **A file of up to 4 MiB is held whole** until it is deleted, or 16 MiB of other files need the
  room: programs can go back in it, read it again, and save over it, which makes a new download.
- **A longer one is written once, from its start to its end.** A program that goes back to a part
  that was sent fails there, and the page says why.
- **A whole file the person declines** leaves the drive, and the page says so.
- **The copy ends there before the person has the file.** The host's program is done when its last
  bytes are held here, so a file moved to the drive is only here until it is downloaded.
- **Not shown:** the files programs keep for themselves (`~$…`, `.~lock.…`, `….tmp`, `desktop.ini`,
  `thumbs.db`).
- **Refused:** named streams, links, compression and every other file system control; names Windows
  doesn't take, and paths over 1,024 characters or 64 names.

Every table of the drive has a bound, and its messages are fuzzed (`crates/salsa-fuzz`, `rdpdr`).
File bytes wait behind keys and acks on the way to the host (`rdp/bulk.rs`).

### 4.2 Files on the RDP clipboard

These are MS-RDPECLIP's file streams, on the same channel as the text. A clipboard holds a list of
files, and the side that pastes asks for their bytes by ranges. A target that allows no direction
announces nothing of files, and a host that takes none is told to the page (`host_refuses`).

**To the host.** The page's offer is a file list on the host's clipboard.
- **Each range is read from the page when the host asks for it:** any file, from any place, several
  at once, as often as it is pasted. At most 4 MiB of answers and 8 MiB read ahead are in memory,
  whatever the file's size.
- **A read that gets no byte from the page for 30 s fails,** and the host's program shows its own
  error. So does one of an offer that has ended.
- **A paste goes on with the offer it began with** when another is made, where the host locks its
  clipboard as Windows does.
- **An offer waits for its paste as long as its page is open,** and ends, in words, once the host can
  paste nothing of it any more: something else is on that clipboard, and the host has let go of its lock
  or read nothing for a minute. So does a file it had read half of. If it reads on after all, they go on.
- **What the host can't paste fails at once,** the other files go: a folder on a host without locks
  and huge files (xrdp, which skips folders without a word), a file of 4 GiB or more, a name too long.
- **Files that failed so are in the Salsa drive still,** and one opened there goes.

**From the host.** The page is told the names and sizes of files copied there, and nothing is read
until the person downloads one.
- **Names are made legal and short,** and a path never leads out of its folder. A list has 10,000
  files at most, and the page is told how many it leaves out.
- **A download asks for 1 to 8 pieces of 256 KiB at once:** more while the host answers within
  100 ms, half as many after an answer that took 300 ms. It can start anywhere in the file.
- **Another copy on the host** leaves a download alone where the host has locks. On one without
  (xrdp), it ends the download, since the host would answer with the newer copy's bytes.
- **A download keeps the host's clipboard.** Windows stops answering for a copy, locked or not, once
  the page puts anything else on the clipboard. So while files are downloaded, and for 3 s after,
  the page is told that none can go this way (`upload: false`). Text or files that come all the same
  wait for the end, with a notice, and the newest wins. The Ctrl+V that came with them is dropped:
  it would paste what was there before.

**A host's limits:** without the protocol's huge files, a file is less than 4 GiB. xrdp 0.10 moves
files of less than 2 GiB and no folders.

**Keys pass files.** File bytes go to the host in slices of 16 KiB, when nothing else waits
(`rdp/bulk.rs`), and the kernel holds 64 KiB unsent at most.

### 4.3 Folders, over SFTP

A terminal's session lists and moves files over SFTP on its own SSH connection. A desktop has no
such connection, so it has a **files connection**: a second adapter process, sandboxed as any, that
opens SFTP and nothing else. It starts when the person first uses the folders, and ends with the
desktop or after five idle minutes. Its other end is either of two:

- **An SSH target the admin names** for the desktop (`files_via`), logged in to as a session of its
  own is: the host key checked, then a certificate, then the vaulted password. Naming it is the
  admin's decision: the desktop's people get files as that account, and no right to open the target.
  A direction is open where the `files` settings of both targets allow it, looked at with every
  request and every few seconds while something goes: files closed on the SSH target are closed
  whatever way they'd go.
  The desktop's adapter never sees its credentials.
- **The Salsa client** on the desktop's own computer, which serves SFTP over its link.

What the store keeps: `target_files_via` names the SSH target. It follows a rename, and the server
refuses to remove a target that one names, or to make it something else.

**How it moves bytes** (`crates/salsa-adapter/src/sftp.rs` and `files/`):
- **Requests are sent ahead within a window that follows the link.** It grows while answers come as
  fast as the link's best, up to 4 MiB, and shrinks when they take 40 ms longer. So a distant target
  is fast, and a slow link keeps a short queue that a terminal's keys don't wait behind.
- **An upload is written beside its destination** under a temporary name, and takes its place when
  whole. It outlives the page's connection and goes on from the offset the adapter names, with the
  SHA-256 of all of it. Nothing is replaced unless the person chose to.
- **A folder** is read a page at a time, and walked for a download to 64 levels and a million
  entries. A link back to a folder being walked is cut.
- **Servers differ.** One without `posix-rename` has the old file moved aside first; one without
  `fsync` is trusted to keep what it took; one with no SFTP at all is said so in the panel.

### 4.4 Files by an address

For a target with no other way, above all a VNC server that Salsa knows by its screen alone. The person
makes an address (`session_link_create`), and opens `https://SALSA/f/CODE` on the remote computer:
typed there by the app as keys, or by hand. In the edge it is a way like the others
(`crates/salsa-edge/src/files/link.rs`): it stands where the adapter stands for the clipboard, so
progress, limits, `[dlp]`, cancelling and the audit log are the same.

**To the remote.** The page lists the files offered, as links; it keeps up with what is offered later.
- **Bytes come from the person's browser as the remote reads them,** 8 pieces of 256 KiB ahead at most.
- **A download can start anywhere** (`Range`, with an `ETag`), so a browser or `curl -C -` goes on with one
  that broke off. Several files also come as one ZIP.

**From the remote.** A file chosen on the page is offered to the person, and moves as their
browser takes it: 1 MiB is held between the two.
- **With the page's script** it goes in parts of `[files] part_bytes`, from wherever it is wanted: any
  size, through a proxy that limits a request, and after a connection that broke.
- **Without script, and with `curl -T`,** a file is one request. It is as large, and lasts as long, as
  every proxy before Salsa allows, and one that breaks off starts again. It waits 5 minutes for the
  person to take it, so a proxy that gives up on a silent request sooner ends it.

**In a cluster** any node takes the request, finds the session's node by the code's hash in the store, and
carries it there as it comes. An address isn't kept when that node's edge restarts.

**Who may use it,** and what someone who sees the code can do, is in
[`security.md`](security.md#a-file-address).

## 5. Designed, not built

None of this is in the code:

- **Printing** (a redirected printer that gives the browser a PDF).
- **A microphone.**
- **Touch and pen** (RDP's touch channel), and handling made for phones and tablets: the
  on-screen keyboard, a wake lock.
- **A policy by file type.**
- **A method for an agent's `type`** chosen by the agent, and a report of characters that
  couldn't be sent.
- **Raw pointer deltas** (`unadjustedMovement`) for a locked pointer.
- **Format lists sent ahead of a copy keystroke** (`clipboardchange`).
- **Limits on how fast a person may type,** where a target's clipboard is closed inbound.
