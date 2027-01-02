# @salsa/client

The browser client of [Salsa](https://github.com/merameclabs/salsa), a remote-access gateway for
SSH, VNC and RDP: a terminal or a desktop session, or a recording played back, drawn into an
element of your page. It has the transport (WebTransport, or a WebSocket), the Salsa Wire
Protocol, the desktop's display (WebCodecs, the WebAssembly codecs, WebGL2), sound, the terminal
(ghostty-web), the keyboard and the clipboard. Salsa's own page runs its terminals and desktops on
it.

**Most hosts want [`@salsa/elements`](../elements/README.md)**, the custom elements that wrap this
package (`<salsa-terminal>`, `<salsa-desktop>`, `<salsa-player>`). Use this package directly when
you want the sessions as objects of your own code. [The embedder's
guide](../../../docs/guides/embedding.md) walks through a whole host, page and backend.

The package is framework-free. A session connects with a ticket that its host supplies, draws into
an element it is given, and reports by events. It never calls Salsa's HTTP API, and it connects
wherever the ticket says, never to an address taken from the page's `location`.

**The package isn't on npm.** It is built from Salsa's repository: `nix develop -c just packages`
makes its tarball and `@salsa/elements`' in `target/packages/`, which a host installs together
(`npm install ./salsa-client-VERSION.tgz ./salsa-elements-VERSION.tgz`; the embedder's guide,
`docs/guides/embedding.md`, "Installing the packages"). A release of Salsa carries the same files. The tarball has the package's types, its licence (`LICENSE.md`) and the licences of
what its files carry of others' work, ghostty-web, Ghostty (with Zig's library and Unicode's data),
fzstd, and the Rust crates and standard library linked into the codecs' WebAssembly
(`THIRD-PARTY-NOTICES.md`). Its version is semantic, and one with
`@salsa/elements`': what each number promises, and how a member is deprecated before it goes, is in
the guide's "Versions and what stays stable".

## Tickets: the host's `TicketSource`

```ts
type TicketSource = (request: TicketRequest, signal: AbortSignal) => Promise<Ticket>;
```

A session asks its ticket source once for each attachment: `{kind: 'open', target, jwk}` for an
`open()`, `{kind: 'resume', session, viewer, jwk}` after each drop of the connection (and
`{kind: 'join', session, jwk}` for a `join()`). `jwk` is the session's public P-256 key; its
private half never leaves the browser and can't be exported. `signal` aborts when the session
closes, is disposed, or a newer request replaces this one.

The source asks **its own backend**, never Salsa: the page has no Salsa credential. For each
request the backend calls Salsa's `POST /api/v1/embed/tickets` as a service principal that the
server's `[embed] principals` names (`docs/server-reference.md`, "Embedding Salsa in another site"):

```json
{"target": "NAME", "user": "USER", "jwk": {…}}
{"resume": "SESSION", "viewer": "VIEWER", "user": "USER", "jwk": {…}}
{"view": "SESSION", "user": "USER", "jwk": {…}}
```

(a `join` is a `view`: Salsa mints it for a desktop session the principal's agent drives, and the
join is a live view's, which watches and doesn't act unless the backend asked for the ticket with
`"control": true` and then takes the session over (the embedder's guide, "Taking it over"); its
slot goes with its connection, and its `resume` after a drop, minted as the view was, joins the
desktop again as a new live view)

with `jwk` as the request carries it and `user` the embedder's own user, whom Salsa's audit and
recording name. It hands the answer, `{ticket, url, fallback_url, edge, expires_at,
webtransport}`, back unchanged. For a refusal the source throws `new TicketError(code, message)`: `code` becomes the
session's error. A source that fails any other way is `ticket_source`, and an answer that isn't a
ticket (a `ticket` of at most 4,096 bytes, a `wss:` `url`, an `edge`, and `webtransport` null or
64-hex hashes) is `ticket_invalid`. A resume retries `busy`, `store_away`, `launch_failed`, `ticket_refused`,
`ticket_source` and any error that isn't a `TicketError`, at 100, 200, 400 and 800 ms, then every
2 s; any other code ends the session.

An `open(target)` has the source asked at once, before its `Open` is ready: the `Open` waits a
few tens of milliseconds for what the page can draw (a desktop's canvases and decoders, a
terminal's font), and the ticket's round trips overlap that wait. The source is called from the
page's thread as the open begins, not when the session's worker gets to ask for the ticket: a
click that opens a session keeps the page's thread for tens of milliseconds making its view, and
the request for the ticket leaves during that work, not after it. On a page that called
`prepareSessions()` it is called before `open()` returns: the session's key pair was made ahead,
with its public half read. Without one it is called once WebCrypto has made and read the key,
each a task of its own, which a busy thread gets to when its work is done. A failure of the source is the session's error
once the `Open` is ready. A `close()` before the ticket comes aborts the request (its `signal`).

A host that knows where its tickets go can have the session connect while its ticket is asked, so
that the connection's handshakes overlap the ticket's request rather than follow it: give the
source function a `dialAhead` property. The session reads it as it is made, and at each launch
connects there as it would with such a ticket:

- a URL (`wss://AUTHORITY/swp`, as a ticket's `url`), when the tickets will offer no WebTransport
  the session would race: it dials that URL over WSS;
- `{url, webtransport: {certificate_hashes}}` (a `DialAhead`), when they will offer WebTransport
  with those hashes: it races WebTransport, pinned to them, and WSS there, as it does with a ticket.

The ticket goes on that connection when it names the same URL and would connect the same way (the
same hashes, or WSS alone on both counts); otherwise, or when the ticket takes over 2 s, the
connection is closed unused, and the ticket's own is made. Nothing is sent on it before the ticket
comes. Salsa's app gives its own `wss://HOST/swp`: alone when it remembers that the edge's
WebTransport lost, else with the hashes the edge's last ticket offered that browser. Give none
when you can't tell.

The session's connections ask the server for its `Challenge` ahead of `Hello` (`?challenge=early`
on the ticket's URL), so the proof and the attachment go right behind `Hello`. A proxy in front of
Salsa must pass the query on; one that drops it costs the open a round trip, and nothing else.

## Assets, and the host page's CSP

A session loads its workers, its audio worklet and its WebAssembly from `assets` (default: the
directory of `salsa-client.js`). Module workers must come from the page's own origin, so the host
serves the package's `dist/` files from there:

| File | What |
|---|---|
| `salsa-client.js` | the entry: ES2024, with ghostty-web and fzstd bundled, no bare import |
| `net-worker.js`, `display-worker.js`, `codec-worker.js` | the workers, each whole (a worker gets no import map) |
| `audio-worklet.js` | the sound's worklet |
| `ghostty-vt.wasm`, `salsa_codecs_bg.wasm` | the terminal's and the codecs' WebAssembly (`application/wasm`) |
| `types/` | the declarations |

The host page's Content-Security-Policy needs:
- `script-src 'self' 'wasm-unsafe-eval'` (the WebAssembly is compiled from its own origin) and
  `worker-src 'self'`;
- `connect-src 'self'` (the WebAssembly's fetch) and Salsa's URLs: `wss://SALSA` and
  `https://SALSA` (WebTransport);
- `img-src 'self' data: blob:` for the desktop's cursor;
- with `require-trusted-types-for 'script'`, `trusted-types salsa`: the library makes the one
  policy `salsa` (once a page), which allows only script URLs on the page's origin under the
  assets base. Without a policy it can make, a session's error is `trusted_types`.

A worker or a WebAssembly module that doesn't load (not served at the assets base, or refused by
the CSP) ends the attempt with the error `assets_failed`.

A browser takes tens of milliseconds to start each worker, and a session starts its own on the way
to its first picture (a terminal one, a desktop three or more). A page likely to open a session
can call `prepareSessions({ assets, kinds })` (`kinds`: `'terminal'`, `'desktop'`, default both)
once: while the page is idle, it starts those workers and compiles the WebAssembly, and from then
on it keeps one of each ready, which the next session made with the same `assets` takes (the
ones a session took are replaced a second after its first picture, when the page is idle, not
while that picture is on its way to the screen). It makes
the next session's key pair too (a session's alone, as ever, and never stored), so that the
session asks for its ticket in the turn its `open()` is called in. It costs
the page those idle workers' memory, a few MB each. Salsa's app calls it once its home is idle.

A session opens the kind of target it is for: a `TerminalSession` on a desktop target, or a
`DesktopSession` on a terminal's, ends with `wrong_kind` (the server may refuse the second before,
with its own code).

## The sessions

```ts
import { DesktopSession, TerminalSession, TicketError } from '@salsa/client';

const terminal = new TerminalSession(document.querySelector('#box')!, { tickets, assets: '/vendor/client/' });
terminal.addEventListener('ready', () => hideSpinner());
terminal.open('dev-ssh');
```

`new TerminalSession(container, options)` and `new DesktopSession(container, options)` make the
session's DOM inside `container` and its workers (a terminal's own net worker; a desktop's also a
display worker and a codec pool). `options` is `{tickets, assets?, transport?}` (a terminal's also
takes `theme`, its colours, which `setTheme()` changes); `transport` is
`auto` (the default: WebTransport where it works, else WSS), `webtransport` or `wss`. A desktop's
`options` also take `egress`, the egress it asks for: `auto` (the default: V, rects where the
browser can't decode the server's video codec (AV1), passthrough for an open in desktop mode, which the gateway serves a
vnc opener only on a LAN; another value reads as it), `v`, `rects` (lossless), `passthrough`, or `stills` (a join's; an open sends V). The
constructor throws a `TypeError` when `tickets` isn't a function.

| Member | What |
|---|---|
| `status` | `{status, session, recording, viewer, role, transport, path, error, exitStatus, exitSignal}`; `status` is `idle`, `connecting`, `prompt`, `open`, `reconnecting`, `closed` or `error` |
| `size` | a terminal's `{cols, rows}`, a desktop's `{width, height}` in desktop pixels; `null` before |
| `open(target)` | asks for a ticket, connects to its URL and opens `target`; a desktop's `open(target, 'rdp')` asks for the container's size in device pixels and follows it, with the keyboard's layout and the sound; `vnc`, the default, asks for it in CSS pixels once open and follows it, where the server can resize |
| `join(session)` | joins a session as a viewer |
| `close()` | ends the attachment: `closed` at once, in any state. While connecting, the ticket request is aborted and the launch given up, so the session never opens; a resume given up leaves the server's session to its linger. The workers stay for the next `open` |
| `focus()` | gives the keyboard to the terminal, or the desktop's text field |
| `sendKeys(chord)` | one chord, such as `Ctrl+C`, `Ctrl+Alt+Delete`, `Meta` or `Alt+Tab`, while open and controlling (a terminal's one `Key`; a desktop's presses, then releases in reverse). A chord that doesn't parse is a `RangeError` |
| `paste(text)` | a terminal's paste; a desktop's clipboard text, then Shift+Insert |
| `fullscreen(element?)` | `element` (default: the container) full screen, the keyboard locked where the browser can; rejects when the browser refuses. The escape chord ends it, as do `dispose()` and the browser's own way out. A desktop's `fullscreen(element, {pointerLock: true})` also locks the pointer at a click on the desktop, for a program that takes the mouse (a game, a 3D view): the page draws the cursor, an rdp host that takes relative input gets the mouse's motion, and a vnc one the drawn cursor's positions. Escape, or the full screen's end, unlocks it |
| `answer(round, answers)` | answers a `prompt` round |
| `dispose()` | closes, ends the workers and removes the session's DOM |
| `escapeChord` | the escape chord, get and set (default `DEFAULT_ESCAPE_CHORD`, `Ctrl+Alt+Shift+Enter`): two or more of `Ctrl`, `Alt`, `Shift` and `Meta`, in that order, each followed by `+`, then one key by its `KeyboardEvent.code` (`KeyK`, `Digit1`, `F2`, `Enter`, `Slash`; never Tab or Escape). Live; a chord outside the grammar is a `RangeError`, as it is to `parseEscapeChord(text)`, which checks one before a session exists |
| `visible` | whether the host shows the container, get and set (default `true`); live (below) |
| `watchers` | who is attached (`{count, participants, joined}`), from the attachment's first `Watchers`; `null` before |
| `keyboardLayout` | a desktop's: `auto` (detect the browser's layout), `translated`, or a layout id (`us`, `gb`, `de`, `fr`, `es`, `it`, `se`, `jp`); read at each rdp open. Default `auto` |
| `cmdCtrl` | a desktop's: whether Cmd acts as Ctrl; default on for an Apple platform; live |
| `muted` | a desktop's sound muted; default `false`; live |
| `zoom` | a desktop's zoom: `fit` (the default: a desktop larger than the container is scaled down to fit it whole, its aspect kept, never scaled up) or `100%` (one CSS pixel a desktop pixel, one device pixel for an rdp desktop the session sized; it scrolls in the container); a click lands on the desktop pixel under it at either; live, another value is a `RangeError` |
| `details` | a desktop's `{egress, still, display, keyboard, sound}`: how its picture comes (`v`, `rects`, `passthrough` or `stills`, null before the first), why V's picture is a still (`budget`, `behind`), its `{width, height, scale}`, an rdp open's keyboard `{mode, layout}`, and its sound (`none`, `suspended`, `muted`, `playing`) |
| `lease` | a watched agent session's input lease (`{state, request}`: who acts on it, `agent`, `paused` or `person`, and the agent's open request for a person), or `null`; the `lease` event says each change |
| `followAlong` | a desktop's: while set on a watched agent's desktop, each of the agent's pointer actions shows its target first, and goes 600 ms later; live |
| `screenReader` | a terminal's screen-reader mode, get and set (default `false`); live: a visually hidden mirror of the rows (`role="list"`) and a live region that announces new output, inside the container |

`open` and `join` throw an `InvalidStateError` while the session is connecting, prompting, open or
reconnecting, and after `dispose()`.

Events are `CustomEvent`s on the session, typed by `SessionEventMap` (and a desktop's by
`DesktopEventMap`, which adds `details`) for `addEventListener`:
- `status`: every change of `status`;
- `ready` (`{session}`): the first picture of an open or a join (a terminal's first non-blank
  paint, a desktop's first present), not of a resume;
- `resize`: the terminal's geometry or the desktop's size changed;
- `clipboard` (`{text, written, formats}`): text the target copied, and whether
  `navigator.clipboard.writeText` took it;
- `error` (`{code, message}`): `status.error` became non-null; with what the server said of why,
  when it did: `presented` (a `certificate_mismatch`'s certificate, its SHA-256 in hex),
  `unsupported` (a `target_unsupported`'s `legacy` or `drawing`), `unreachable` (a
  `target_unreachable`'s `waiting` or `offline`), `redirect` (an RDS broker's redirect not followed) or `proxmox`
  (a Proxmox console that didn't open). The `message` says the code in English; a page that bundles
  the client from its sources and says each failure in its own words can leave that English out:
  its bundler defines `__SALSA_CLIENT_WORDS__` as `false` (Vite's `define`, as Salsa's app does),
  and each message is then its code;
- `prompt` (`{round, name, instruction, prompts}`): a keyboard-interactive round;
- `notice` (`{kind, action, detail}`): a policy or session notice: the server's (`clipboard_write`,
  `hyperlink`, `recording`, …, `allowed` or `blocked`, with a scheme or a reason in `detail`), and
  the desktop's own (`clipboard_to_remote`, `blocked`, `size` for a paste's text too large, and
  `size:html` or `size:image` for a format left out of it as too large while the rest went: a
  clipboard notice's `detail` names a format beyond text so, the server's too);
- `watchers` (`{count, participants, joined}`): who is attached, at each `Watchers`: each
  participant's `{number, name, role, you}`, and the names of those who started watching since
  the last (none for the one that comes with the attachment);
- `details` (a desktop's): a member of `details` changed (not at every present);
- `escape` (`null`, cancelable): the escape chord (`escapeChord`, by default Ctrl+Alt+Shift+Enter;
  its key by `code`, and Ctrl, Alt, Shift and Meta each held exactly when it names them) was pressed
  while the session had the keyboard. The chord isn't sent and the keys it holds are released.
  Then, unless a listener calls `preventDefault()`, the session gives up the keyboard: its
  terminal, or the desktop's text field, loses the focus, and the session's own full screen from
  `fullscreen()` ends, a terminal's as a desktop's. The page moves the focus on in its listener, the documented way out of key
  capture (WCAG 2.1.2); `preventDefault()` keeps the keyboard in the session.

**A hidden session** (`visible = false`, as for a background tab) is hidden whatever the document's
visibility is: a desktop presents nothing and tells the gateway (`Visibility hidden`), goes away
after 60 s (its decoders closed; the gateway sends V on return), and presents at once when shown
again. While its container measures 0 × 0, a terminal proposes no size and an rdp desktop asks
for none, so a background tab never shrinks its session to nothing.

**A vnc desktop's size** is remembered by its target's name, in the page's `localStorage`
(`salsa.surfaces`: the last 32 targets' widths and heights, and nothing else of them): the next
`open()` of that target gives its canvas that size at once, so that the page has laid it out by
the first picture. Without storage, or with a size the desktop no longer has, the canvas takes
its size when the session says it.

**Sound and keyboard** for a desktop come from the host, never from `localStorage`: the session asks
for sound when the page can play it (a session opened or joined before the page knows, as one
opened as its page loads, makes its context then; a click into the desktop starts a context the
browser holds suspended, and `details.sound` says `suspended` until one), and `keyboardLayout`, `cmdCtrl` and `muted` are the host's to set.

## Skipped lines

A congested viewer's terminal shows `--- N lines skipped ---` where the gateway skipped lines.
`TerminalSession.gaps` lists the gaps the session received, oldest first (`TerminalGap`:
`{first, count}`, the session's lines `[first, first + count)`). A click on a marker line fires
`gap` (`CustomEvent<GapDetail>`: `{recording, first, count}`, `first` null when the marker matches
no gap the session received; `TerminalEventMap`), and `revealGap(index)` scrolls the marker of
`gaps[index]` into view and answers the middle of its line in client coordinates (null when it has
left the buffer). The lines themselves come from the API's `recording_lines`, which the host
calls.

## Recordings: `RecordingPlayer`

```ts
import { RecordingPlayer } from '@salsa/client';
import { createApi } from '@salsa/api';

const api = createApi();
const player = new RecordingPlayer(document.querySelector('#box')!, {
  recording: 's-0123456789abcdef01234567',
  kind: 'desktop', // 'terminal', 'agent' or 'desktop'
  source: (request, signal) => {
    if (request.format === 'cast') return api.recordingCast(request.recording, { signal });
    if (request.format === 'records') return api.recordingRecords(request.recording, { from_ms: request.fromMs }, { signal });
    throw new Error('this source answers no checkpoints'); // asked only of a source that says `checkpoints`
  },
  assets: '/vendor/client/',
});
player.addEventListener('state', (e) => console.log(e.detail.state, e.detail.error));
await player.load(); // ready at 0
player.play();
```

`RecordingPlayer` plays a recording in its container from the bytes its **source** answers: a
function the host gives, as a session takes a `TicketSource`, which answers a `RecordingRequest`
(`{recording, format: 'cast'}` for a terminal's or an agent's asciicast, or `{recording, format:
'records', fromMs}` for a desktop's records, `fromMs` 0 at first and a seek's when it asks again)
with a 2xx `Response`, or rejects. A source that says it answers **display checkpoints**
(`source.checkpoints = true`, or `Object.assign(fn, {checkpoints: true})`) a desktop's player also
asks for them (`{recording, format: 'checkpoint', atMs}`: Salsa's
`recording_checkpoint` with `at_ms`): a seek shows the newest snapshot at or before its target at once,
over the desktop, until the records from the epoch before it draw the exact picture; and
`thumbnail(ms)` answers one for a seek bar (`{tMs, atMs, image}`, `image` RGBA; `tMs` null when
there is none yet). `playbackSource` answers it. The package names no URL. A terminal's plays in a terminal of
its own; a desktop's in a display worker and canvases of its own, with the recorded pointer, and
its sound at 1× to 8×, time-stretched with its pitch kept above 1×, and none at 16× (`play()` in
a user gesture starts it).
A desktop's shows at its **`zoom`** (the option, and a live property), as a desktop session's:
`fit` (the default) scaled down to fit the container whole, its aspect kept, never scaled up; or
`100%`, one CSS pixel a desktop pixel, scrolling in the container. It fits the container's box,
so give the container a height (`<salsa-player>`'s is its own); another value is a `RangeError`.

It draws the recording and nothing else: **no controls, no words.** The host draws them from
`state` (`idle`, `loading`, `ready`, `playing`, `paused`, `seeking`, `ended` or `error`, with
`error` `{code, message}`), `position` and `duration` (ms), `speed` (1, 2, 4, 8 or 16), a desktop's
`timeline` of an agent's calls and the recording's marks (`TimelineEntry`) and `truncated`,
`presented` and `screenText()`, and from its events (`PlayerEventMap`): `state` at each change,
`time` while playing at most four a second and after each seek, and `timeline` once a desktop's
summary has come. `seek(ms)`, `pause()` and `dispose()` do what they say. A source that rejects
with an error that has a string `code` (an `ApiError`) keeps it; anything else is `internal`.

### A recording read from Salsa itself: `playbackSource`

A page on another origin than Salsa's reads a recording from Salsa directly, with a **playback
grant** its backend asks for (`embed_playback`: one recording, for 300 s), not through its
backend:

```ts
import { RecordingPlayer, playbackSource } from '@salsa/client';

const source = playbackSource(async ({ recording }, signal) => {
  const response = await fetch('/api/playback', { method: 'POST', body: JSON.stringify({ recording }), signal });
  return response.json(); // {grant, recording, url, expires_at}, as Salsa answered the backend
});
const player = new RecordingPlayer(box, { recording: id, kind: 'desktop', source, assets: '/vendor/client/' });
```

(`<salsa-player>` takes the same as its `source` property.)

`playbackSource(grants)` is a `RecordingSource` that asks `grants` for a `PlaybackGrant` once per
recording, keeps it while it lives, and reads `URL/records` (or `URL/cast`) with `Authorization:
Playback GRANT`. It asks again near the grant's end, and once when Salsa answers 401 (an expired
grant, or one whose principal `[embed]` no longer lists; a restart of Salsa keeps grants). Salsa answers the page only when its origin is one of
`[embed] origins` (CORS); a refusal rejects with Salsa's `code` (`forbidden` for a grant of another
recording), which the player keeps. A grant source's answer that isn't a grant is `grant_source`.

### A terminal's files moved with Salsa itself: `fileGrantSource`

`<salsa-terminal>`'s `upload()` and `download()` move files through its `files`, a `FileSource`
(`{upload(request, signal), download(request, signal)}`). A page on another origin than Salsa's
moves them with Salsa directly, with a **file grant** its backend asks for (`embed_files`: one
embed terminal session's files, for 300 s), not through its backend:

```ts
import { fileGrantSource } from '@salsa/client';

const terminal = document.querySelector('salsa-terminal')!; // the element, of @salsa/elements
terminal.files = fileGrantSource(async ({ session }, signal) => {
  const response = await fetch('/api/files', { method: 'POST', body: JSON.stringify({ session }), signal });
  return response.json(); // {grant, session, url, expires_at}, as Salsa answered the backend
});
```

`fileGrantSource(grants)` asks `grants` for a `FileGrant` once per session, keeps it while it lives,
uploads with `POST URL?path=PATH` (by `XMLHttpRequest`, which says how much has gone) and downloads
with `GET URL?path=PATH`, each with `Authorization: Files GRANT`. It asks again near the grant's end,
and once when Salsa answers 401. Salsa answers the page only when its origin is one of `[embed]
origins` (CORS); a refusal rejects with Salsa's `code` and its `detail` as the message (`forbidden`,
`file transfers on NAME are off`), a broken connection with `network`. A grant source's answer that
isn't a grant is `grant_source`.

### Files of any size: `FileMoves`

`FileMoves` moves a session's files in parts, for a file of any size. The elements make one
(`fileMoves`) from their `fileAccess`; with a session of your own, make it and give it to the
session:

```ts
import { FileMoves, fileGrantAccess, pickedFiles } from '@salsa/client';

const moves = new FileMoves(sessionId, fileGrantAccess(grants)); // grants as fileGrantSource's
session.useFiles(moves); // it hears what the server says of them
moves.addEventListener('change', () => draw(moves.list));

const { ways } = await moves.offer(); // what the target can do now
moves.upload(pickedFiles(input.files!), { path: '/srv/in', ifExists: 'keep_both' });
const { entries } = await moves.folder('/srv/out');
moves.download({ paths: ['/srv/out/report.pdf'] }); // the browser saves it
```

- **`list`** has each transfer (`FileMove`): its `state`, its bytes `done` of `total`, its `rate` and
  the seconds `left`, its `error`, and the files of it that `failed` while the rest went on.
  `pause`, `resume`, `cancel` and `dismiss` take its `id`.
- **The ways** (`FileWay`): `folder`, the target's folders; `clipboard`, an RDP desktop's, where the
  person pastes what was sent and copies what they want; `drive`, its Salsa drive; `link`, an
  address to open there. `bestWay(offer, direction)` picks one, as `drop(dataTransfer)` does.
- **`copied`**, with its event, is what the person copied there: `moves.download({ way, offer })`.
- **After a reload**, a new `FileMoves` of the same session finds its half-sent uploads (`recover()`),
  and goes on once it has the same files (`give(id, picked)`).

## `@salsa/client/internal/`

Salsa's own code and its tests import single modules under `@salsa/client/internal/` (the
package's sources), and use members marked `@internal`. Both are Salsa's own, unstable, in no API
report, and not for embedders.

The whole public surface, as declarations, is `api/client.api.d.ts` in the repository: it has
what this file leaves out (the microphone's `listen`, `pasteFormats`, and each type by name).
