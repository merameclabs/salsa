# @salsa/elements

Salsa's custom elements: a terminal, a desktop, a recording or an agent's panel of
[Salsa](https://github.com/merameclabs/salsa), a remote-access gateway for SSH, VNC and RDP, as a
tag in any page, with or without a framework.

| Tag | What it shows |
|---|---|
| `<salsa-terminal>` | a live terminal on an SSH target |
| `<salsa-desktop>` | a live desktop on a VNC or RDP target, or an agent's desktop watched and taken over |
| `<salsa-player>` | a recording, played back |
| `<salsa-targets>` | the target picker |
| `<salsa-recordings>` | the recordings list |
| `<salsa-confirmations>` | the inbox: what an agent's run holds for a person's decision or reply |
| `<salsa-agent>` | the agent panel: a task, the run's steps, Confirm and Decline, Stop |

The first three draw a picture and nothing else; the last four are the parts of Salsa's own app
that have text and controls. None of them calls Salsa's API or holds a credential: each asks
functions the host page gives it, which ask the host's backend.

Importing the package defines the seven tags (a tag that is already defined is skipped) and types
them in `HTMLElementTagNameMap`. `salsa-elements.js` is one file, which imports
[`@salsa/client`](../client/README.md) by that name and nothing else: a page maps that name (an
import map, or a bundler).

**The package isn't on npm.** It is built from Salsa's repository, with `@salsa/client`
([Installing, versions and licences](#installing-versions-and-licences)).
[The embedder's guide](../../../docs/guides/embedding.md) walks through a whole host, page and
backend; this file is the reference.

## A minimal page

```html
<script type="importmap">{"imports": {"@salsa/client": "/vendor/client/salsa-client.js",
  "@salsa/elements": "/vendor/elements/salsa-elements.js"}}</script>
<salsa-terminal id="t" target="dev-ssh" assets="/vendor/client/"></salsa-terminal>
<button id="go">Connect</button>
<script type="module">
  import '@salsa/elements';
  import { TicketError } from '@salsa/client';
  const t = document.getElementById('t');
  t.tickets = async (request, signal) => {
    const r = await fetch('/tickets', { method: 'POST', body: JSON.stringify(request), signal,
      headers: { 'Content-Type': 'application/json' } });
    const body = await r.json();
    if (!r.ok) throw new TicketError(body.error.code, body.error.message);
    return body;
  };
  t.addEventListener('salsa-status', (e) => console.log(e.detail.status));
  document.getElementById('go').addEventListener('click', () => t.connect());
</script>
```

The page's backend answers `/tickets` by asking Salsa's `POST /api/v1/embed/tickets` (the
`@salsa/client` README says how; the guide's quick start has one in under 40 lines), and serves
`@salsa/client`'s `dist/` under `assets`. `web/examples/plain` in the repository is a fuller page:
it puts the module in a file of its own, so that its CSP allows scripts from `'self'` and the
import map by its hash alone.

## `<salsa-terminal>` and `<salsa-desktop>`

Both elements have these:

| Member | Kind | What |
|---|---|---|
| `target` | attribute and property, string | the target `connect()` opens |
| `assets` | attribute and property, string | where `@salsa/client`'s `dist/` is served, on the page's origin; empty is the package's default |
| `transport` | attribute and property | `auto` (the default), `webtransport` or `wss`; another value reads as `auto` |
| `tickets` | property, `TicketSource \| null` | the ticket source; default `null` |
| `status` | read-only property | the session's `StatusDetail`; `idle` before the first `connect()`. Once a terminal's shell has ended, its `exitStatus` (`3` after `exit 3`) or `exitSignal` (`KILL`) |
| `size` | read-only property | a terminal's `{cols, rows}`, a desktop's `{width, height}`, or `null` |
| `session` | read-only property | the library's `TerminalSession` or `DesktopSession`, while there is one |
| `connect()` | method | makes a session in the shadow root and opens `target`. A `TypeError` without `tickets` or `target`; an `InvalidStateError` while one is connecting or open |
| `close()` | method | closes the session |
| `focus()` | method (`HTMLElement`'s) | with `delegatesFocus`, gives the keyboard to the session; a terminal's called before its terminal is made (just after `connect()`) gives it as the terminal is made, unless the focus has moved meanwhile. A terminal doesn't take the keyboard by itself from where the page has put it (a field, a list), only from nowhere or from the button or link whose press called `connect()`, while the focus is still on it (a Connect button that calls `connect()` alone gives it the keyboard) |
| `sendKeys(chord)` | method | one chord, as the library's `sendKeys` (`Ctrl+Alt+Delete`, `Meta`, `Ctrl+C`) |
| `fullscreen()` | method | the element itself, full screen, the keyboard locked where the browser allows it; the escape chord ends it |
| `lockPointer()` | method (desktop) | as `fullscreen()`, and a click on the desktop then locks the pointer to it, until Escape or the full screen's end (the library's `fullscreen(element, {pointerLock: true})`) |
| `salsa-prompt` | event, `CustomEvent<PromptDetail>` | a round of the target's sign-in questions |
| `salsa-notice` | event, `CustomEvent<NoticeDetail>` | a policy or session notice |
| `salsa-watchers` | event, `CustomEvent<WatchersDetail>` | who is attached |
| `salsa-details` | event (desktop), `CustomEvent<DesktopDetails>` | the desktop's details changed |
| `salsa-lease` | event, `CustomEvent<LeaseDetail>` | a watched agent session's input lease: who acts on it (`agent`, `paused` or `person`) and the agent's open request for a person, at the first and at each change |
| `escape-chord` / `escapeChord` | attribute and property | the chord that gives the keyboard back (default `Ctrl+Alt+Shift+Enter`); a bad attribute value is the default, with one console warning, and a bad property value is a `RangeError`; live |
| `hidden` | attribute, observed | the element is a background session: its session's `visible` is false (no presents, `Visibility hidden`, no size asked while it measures 0 × 0) |
| `keyboard-layout` / `keyboardLayout` | attribute and property (desktop) | `auto` (the default), `translated` or a layout id; read at the next `connect()` |
| `egress` | attribute and property (desktop) | the egress the desktop asks for: `auto` (the default: the library chooses; another value reads as it), `v`, `rects` (lossless), `passthrough`, or `stills` (for a join); read at the next `connect()` or `join()` |
| `cmd-ctrl` / `cmdCtrl` | attribute and property (desktop): `auto`, `on`, `off` | whether Cmd acts as Ctrl (`auto`: on for an Apple platform); live |
| `aria-describedby` | attribute (desktop) | ids, in the element's own tree, of what describes the desktop (a hint of how to leave it, say): its text field, which has the keyboard, takes them as its description, since an id can't reach into the shadow root; live |
| `muted` | boolean attribute and property (desktop) | the sound muted; live |
| `zoom` | attribute and property (desktop) | `fit` (the default; another value reads as it): a desktop larger than the element is scaled down to fit it, never up; or `100%`: it scrolls in the element; live |
| `follow-along` / `followAlong` | boolean attribute and property (desktop) | while it is set on a watched agent's desktop, each of the agent's pointer actions shows its target first, and goes 600 ms later; live |
| `screen-reader` / `screenReader` | boolean attribute and property (terminal) | screen-reader mode: a visually hidden mirror of the rows and a live region in the shadow root; live |
| `watchers` | read-only property | the session's `WatchersDetail`, or `null` |
| `lease` | read-only property | a watched agent session's `LeaseDetail`, or `null` |
| `details` | read-only property (desktop) | the session's `DesktopDetails`, or `null` |
| `join(session)` | method | as `connect()`, but joins the session: a `TypeError` without `tickets`, an `InvalidStateError` while one is connecting or open |
| `answer(round, answers)` | method | answers a `salsa-prompt` round |
| `paste(text)` | method | the library's `paste` |
| `pasteFormats(formats)` | method (desktop) | the library's `pasteFormats`: a clipboard's text, and its HTML and PNG |
| `refreshTheme()` | method (terminal) | reads the `--salsa-terminal-*` colours again and redraws the open terminal, its scrollback too, in them, and gives them to the gateway; a host calls it after it changes its theme. A change of `prefers-color-scheme` calls it by itself |

Attributes set before `connect()` or `join()` apply to the session made there.

`<salsa-desktop>` also has `protocol` (attribute and property): `vnc`, the default, keeps the
desktop's own size, fitted to the element or scrolling in it (`zoom`); `rdp` asks the target for the element's size and
follows it.

Events: `salsa-status`, `salsa-ready`, `salsa-resize`, `salsa-clipboard`, `salsa-error`,
`salsa-escape`, `salsa-prompt`, `salsa-notice`, `salsa-watchers`, `salsa-lease` and a desktop's `salsa-details`, each a `CustomEvent` that bubbles and is composed, with the library's detail
(`SalsaElementEventMap` in the report, and a desktop's `SalsaDesktopElementEventMap`, which adds
`salsa-details`). Removing an element from the document closes and disposes
its session.

**`salsa-escape`** (`CustomEvent<null>`, cancelable) fires when the escape chord (the element's
`escape-chord`, by default Ctrl+Alt+Shift+Enter: its key by `code`, and Ctrl, Alt, Shift and Meta
each held exactly when it names them) is pressed while the session has the keyboard. The chord
itself isn't sent to the target, and the keys it holds are released. Unless a listener calls
`preventDefault()`, the session then gives up the keyboard: its terminal, or the desktop's text
field, loses the focus, and the element's own full screen (`fullscreen()`) ends, so the user isn't
trapped in key capture (WCAG 2.1.2). A host moves the
focus on in its listener, to its own toolbar say, and tells its users the chord. `preventDefault()`
keeps the keyboard in the session, for a host that offers another way out.

**A terminal's skipped lines.** `<salsa-terminal>` has `gaps` (its session's `TerminalGap`s,
oldest first) and `revealGap(index)`, which brings a gap's marker into view and answers the middle
of its line, and fires `salsa-gap` (`CustomEvent<GapDetail>`: the recording and the gap) at a click
on a `--- N lines skipped ---` marker (`SalsaTerminalElementEventMap`).

**A terminal's files.** `<salsa-terminal>`'s `files` is the host's `FileSource` (`@salsa/client`'s
`fileGrantSource` moves them with Salsa itself, with a file grant from `embed_files`).
`upload(file, path)` sends a `Blob` to a path on the target and `download(path)` fetches one; each
answers a `FileTransfer` (`id`, `ended`, a promise of its last `TransferDetail` that never rejects,
and `cancel()`), and `salsa-transfer` (`CustomEvent<TransferDetail>`) fires at each change: `state`
`waiting` (at most `MAX_TRANSFERS`, 4, go at once), `going` (`done` of `total` bytes), then `done` (a
download's `file`, a `Blob`; an upload's absolute `path`), `failed` (`error`: Salsa's `code` and its
reason) or `cancelled`. Each file is one request, and a download is held in the page's memory: for
large files use `fileMoves`, below.
Each throws a `TypeError` without `files` or a path, and an `InvalidStateError` without an open
session. Removing the element cancels what it still moves.

**Files of any size.** With a `fileAccess`, both elements have `fileMoves` while their session is open
(`@salsa/client`'s `FileMoves`): uploads in parts that go on after a broken connection, whole
folders, downloads the browser saves itself, and the target's folders. On an RDP desktop an upload
goes on its clipboard for the person to paste, and the files they copy there are in
`fileMoves.copied`. `salsa-files` (`CustomEvent<FilesDetail>`: the `list` of transfers and
what was `copied`) fires at each change. The attribute `file-drop` uploads what is dropped on the
element, the best way the target has.

```js
import { fileGrantAccess } from '@salsa/client';

desktop.fileAccess = fileGrantAccess(askTheBackendForAGrant); // as fileGrantSource's
desktop.fileDrop = true;
desktop.addEventListener('salsa-files', (e) => draw(e.detail.list, e.detail.copied));
```

**Watching an agent and taking over.** `join(session)` with an agent session's handle watches it
(the server lets a person watch their own agents' sessions). `salsa-lease` then says who acts on
it: `agent`, `paused` (no one) or `person` (a watcher, this element when its `status.role` is
`controller`); and `request`, the agent's open request for a person (`{kind, reason}`, the reason
the agent's words: show it as text, never as markup), or `null`. The host offers Pause, Take
over and Hand back through the API's `agent_session_lease`
(`POST /api/v1/me/agent-sessions/{handle}/lease`): `{"op": "pause" | "hand_back"}`, or
`{"op": "take_over", "viewer": element.status.viewer}`, which gives this element the keyboard and
the pointer. In a host's own page, the host's backend makes that call, and the element takes over
only if its `join` ticket (and its `resume`s) was asked for with `"control": true` (`embed_ticket`;
the embedder's guide, "Taking it over"): without it the element is a live view, which only watches.

## `<salsa-player>`

```html
<salsa-player id="p" recording="s-0123456789abcdef01234567" kind="terminal" assets="/vendor/client/"></salsa-player>
<script type="module">
  import '@salsa/elements';
  const p = document.querySelector('#p');
  p.source = (request, signal) => fetchRecording(request, signal); // a Response, from your backend
  p.addEventListener('salsa-player-state', (e) => render(e.detail.state));
  await p.load();
  p.play();
</script>
```

A recording, played by `@salsa/client`'s `RecordingPlayer`. It is **headless**: it draws the
recording (`::part(screen)`), a desktop's pointer (`::part(pointer)`), a seek's display
checkpoint (`::part(checkpoint)`) and, greyed, the fields an agent typed a secret into
(`::part(blanks)`), and has no control and no text; the host draws its own. Where it
is shorter than a recorded terminal, it scrolls to the row the output reached.

| Member | Kind | What |
|---|---|---|
| `recording`, `kind`, `assets` | attribute and property | the recording's id; `terminal`, `agent` or `desktop` (null for anything else); the client's assets |
| `hidden` | attribute | pauses a playing player |
| `zoom` | attribute and property (desktop) | `fit` (the default; another value reads as it): a desktop's recording is scaled down to fit the element whole, never up; or `100%`: one CSS pixel a desktop pixel, scrolling in the element; live |
| `source` | property | the host's `RecordingSource`, or null; anything else is a `TypeError`. One that answers display checkpoints says so (`source.checkpoints = true`, `@salsa/client`'s README): a desktop's seek then shows one at once, and `player.thumbnail(ms)` answers one for a seek bar |
| `speed` | property | 1, 2, 4, 8 or 16 |
| `state`, `error`, `position`, `duration`, `timeline`, `truncated`, `presented`, `player` | read-only | the player's, and the `RecordingPlayer` (null before `load()`) |
| `load()` | method | makes a player (it needs `recording`, `kind` and `source`, else rejects with a `TypeError`) and reads the recording; a new `load()` disposes the last |
| `play()`, `pause()`, `seek(ms)`, `screenText()`, `close()` | methods | the player's; `close()` disposes it |
| `refreshTheme()` | method | as `<salsa-terminal>`'s: a terminal's or an agent's recording is drawn in the colours now |

Events: `salsa-player-state`, `salsa-player-time` and `salsa-player-timeline`, each the player's own
event again, bubbling and composed (`SalsaPlayerElementEventMap`). Removing the element disposes
its player.

## The lists and the agent

`<salsa-targets>`, `<salsa-recordings>`, `<salsa-confirmations>` and `<salsa-agent>` draw what Salsa's
app draws, and the app is built from them (its home, its recordings list and its agent panel). Each takes **host
functions** for its data, so that the host's backend stays the only caller of Salsa's API: the
element never calls Salsa. A function's rejection is shown as its `message`, with Retry where a
read failed. Their **words** are English by default, and each is a member of `messages` (set some
or all; `TARGETS_MESSAGES`, `RECORDINGS_MESSAGES`, `CONFIRMATIONS_MESSAGES` and `AGENT_MESSAGES` are
the defaults). A host that bundles the package and sets every word of each element it shows can
leave the defaults out: its bundler defines `__SALSA_ELEMENTS_WORDS__` as `false` (Vite's `define`,
as Salsa's app does), and the four constants are then empty objects. A host that never shows
`<salsa-confirmations>` can leave it out the same way: `__SALSA_ELEMENTS_CONFIRMATIONS__` as `false`
skips its `define`, and its bundler drops the element's code (Salsa's app does this too). And one
whose own code never reads `PROPERTIES.tokens`, the table of the design tokens' names, defines
`__SALSA_ELEMENTS_HOST__` as `false`: the table is then empty.

Each piece a host's tests look for has a `data-testid` starting `salsa-`, inside an open shadow
root (Playwright's `getByTestId` finds it). Most are in the tree only while they show; a few (the
counts, an error's line, the agent's status) stay there, empty or hidden.

`web/examples/plain/elements.js` uses all four. The three lists (not the agent) are also the entry
`@salsa/elements/lists` (`dist/salsa-lists.js`), which imports nothing: a page that shows only lists
loads none of the sessions' code, as Salsa's home does. The main entry has a copy of its own, so
that it is one file: a page that loads both entries (the lists first, the sessions when one opens)
loads the lists' code twice, and the tags are those of the entry it loaded first. `<salsa-agent>`
is the main entry's: an agent goes with the session it drives, whose code a page with the agent
loads anyway.

```js
targets.source = ({ q, cursor }, signal) => fetchJson(`/api/targets?q=${encodeURIComponent(q)}`, signal); // {items, next_cursor}
targets.addEventListener('salsa-open', (e) => openTarget(e.detail.target));
recordings.source = ({ cursor }, signal) => fetchJson('/api/recordings', signal);                      // {items, next_cursor}
recordings.player = 'player'; // the id of a <salsa-player>: a recording opened plays there
inbox.source = (signal) => fetchJson('/api/confirmations', signal);                                     // {items}
inbox.decide = (item, decision) => postJson(`/api/runs/${item.run}/confirmations/${item.id}`, { decision });
inbox.open = (item) => { agent.target = item.target; agent.run = item.run; };                          // a run that asks or sleeps
agent.target = 'dev-ssh';
agent.source = { providers, start, events, stop, decide };                                              // the backend's run routes
```

**`<salsa-targets>`**: the targets the person may open, searched by name.

| Member | Kind | What |
|---|---|---|
| `q` | attribute and property | the search; setting it lists again |
| `no-search` | attribute | no search field |
| `tasks` | attribute | each target has Give a task beside it: the `salsa-task` event |
| `source` | property | `(query: {q, cursor}, signal) => Promise<{items: {name, kind, host?}[], next_cursor}>` (`target_list`); setting it lists |
| `link` | property | `(target) => string`: each target a link to that URL; null (the default): a button |
| `messages` | property | its words (`TargetsMessages`) |
| `items`, `state` | read-only | the targets shown; `idle`, `loading`, `error` or `ready` |
| `refresh()` | method | lists again from the first page |

It has two slots for the host's own pieces: `above`, between the search and the list (Salsa's home
puts the targets opened last there), and `heading`, the list's heading beside its count.

Each change of the search asks the source again, and an older answer that comes later is dropped
(its `signal` aborts); the list shown stays until the new one comes. Show more follows
`next_cursor` with the search it listed with, and is busy while a first page is on its way (a new
search, a `refresh()`), so a list never mixes the pages of two reads. A live region says how many show. Events:
`salsa-open` (`{target}`, cancelable: `preventDefault()` keeps a link from being followed),
`salsa-search` (`{q}`, at each change the person makes) and, with `tasks`, `salsa-task` (`{target}`:
the host gives the target to its own task box, as Salsa's home does). Each target is a card
(`part="item"`): its kind's icon (a terminal for `ssh`, a screen for a desktop) beside its name,
with its kind and, when it has one, its host on one line of muted text under it
(`part="target-kind"`, `part="target-host"`), and the word Open (`part="open"`, `messages.open`).
Open is the card's link or button drawn as its action, not a control of its own: a press anywhere
on the card opens the target, and a screen reader hears one link, named by the target. Give a task
stands beside it (`part="task"`). The search's label is its placeholder; the label itself is for
a screen reader. Focusing the element focuses its search.
A target still listed when a read answers keeps its element, updated in place when what it shows
changed, so a read again (a `refresh()` on a timer, say) keeps the focus where it is. When the
focused target is no longer listed, the focus goes to the target in its place (or the last), else to
Retry or the count, never to the page's `<body>`.
Test ids: `salsa-targets-search`, `-count`, `-list`, `salsa-target-NAME`, `salsa-task-NAME`, `salsa-targets-more`,
`-empty`, `-none-match`, `-loading`, `-error`, `-retry`.

**`<salsa-recordings>`**: recordings in a table (started, target, who, kind, length, state): a
recording's target beside its kind's icon (`part="target"`), its state a pill in the state's colour
(`part="state"`: Live, Complete, Incomplete, Missing), and none an empty state with an icon (`part="empty"`).

| Member | Kind | What |
|---|---|---|
| `player` | attribute and property | the id of a `<salsa-player>` in the element's document: a recording opened is loaded and played there |
| `source` | property | `({cursor}, signal) => Promise<{items, next_cursor}>` (`recording_list`, with the host's own filters); setting it lists |
| `link`, `whoLink` | properties | `(recording) => string`: its time a link (else a button), and who recorded it a link (else text) |
| `messages` | property | its words (`RecordingsMessages`), times and lengths among them |
| `items`, `state`, `refresh()` | | as `<salsa-targets>`' |

A recording is `{id, kind, target, who?, principal?, started_at, duration_ms, state}`, as
`recording_list` gives it; the Who column shows when an item has `who`. Event: `salsa-open`
(`{recording}`, cancelable: it keeps a link from being followed and the player from playing it).
A recording still listed keeps its row as a target does, a Live one turned Complete among them.
Its table scrolls sideways in a region that the keyboard reaches, a landmark named by the table's
caption ("Recordings"): don't also name the section around it "Recordings", or a screen reader
lists two landmarks with the same name.
Test ids: `salsa-recordings-table`, `salsa-recording-ID`, `salsa-recordings-who`, `-count`, `-more`,
`-empty`, `-loading`, `-error`, `-retry`.

**`<salsa-confirmations>`**: the actions held for the person's decision, with Confirm and Decline,
and, when the source lists them, the runs that wait for the person's words, as Salsa's app's Inbox
lists them: a run that asks (its state `asking`) with Reply, and a run that sleeps in a wait for a
change (`sleeping`) with Open, each of which calls the host's `open`.

| Member | Kind | What |
|---|---|---|
| `interval` | attribute and property | seconds between reads of the source; 0 (the default): only at `refresh()` and after a decision |
| `source` | property | `(signal) => Promise<{items}>`, each `{id, kind?, what, task?, target?, detail?, expires_at?, cut?}` (and any member of the host's own). `cut: true` says the item's words aren't all of what is held: it then has Decline and no Confirm (`messages.cut` in its place) |
| `decide` | property | `(item, 'confirm' \| 'decline') => Promise`: its rejection is shown on the item |
| `open` | property | `(item) => unknown`, for an item whose `kind` is `asking` or `sleeping`: shows the run where the person replies or wakes it (its `<salsa-agent>`); a rejection or a throw is shown on the item. With none, Reply and Open are disabled |
| `messages`, `items`, `state`, `refresh()` | | as above |

An item's `kind` is `confirmation` when left out. For a run that asks, `what` is what its model
said (the Run's `answer`); for one that sleeps, what it waits for, and `expires_at` when the wait
runs out (its `wait`'s `what` and `until`), said as `messages.until`. `task`, when given, is the
run's task (`messages.task`), which tells two runs on one target apart. A run's item stays while the
run waits, and goes at a read again once it doesn't (the person replied or woke it): the host's
`open` doesn't remove it.

Event: `salsa-decided` (`{confirmation, decision}`). An item keeps its element while it waits, updated
in place when its words change, so a read again keeps the focus where it is. When the focused item
goes (decided here or elsewhere), the focus goes to the list, or to the count when none is left:
never to another item's button, where a second Enter would decide an action not yet read. Test ids: `salsa-confirmation-ID`, and in it
`salsa-confirmation-what`, `-task`, `-kind` (a run's: `messages.asking` or `messages.sleeping`),
`-confirm`, `-decline`, `-open` (a run's Reply or Open), `-error`; `salsa-confirmations-count`,
`-list`, `-error`, `-retry`. Parts: `item`, `kind`, `task`, `what`, `target`, `detail`, `expires`,
`until`, `confirm`, `decline`, `open`.

**`<salsa-agent>`**: an agent on one target, as Salsa's app shows it beside a target's session
(the app's panel is this element): a task, then the run as a conversation: its state in a word, its
steps as they come, a held action as a card with Confirm and Decline, Stop until it ends, then New
task; and, each when the host gives what it needs, a message box, Wake, the lease's Pause, Take over
and Hand back, a link that watches its session, and a choice of the person's skills to start from.

| Member | Kind | What |
|---|---|---|
| `target` | attribute and property | the target its runs work on |
| `run` | attribute and property | the run followed: set it to follow one already going (from its first event); the element sets it when it starts one, and removes it at New task |
| `source` | property | an `AgentSource`: `providers(signal)`, `start({task, target, provider?, skill?, inputs?})`, `events(run, after, signal)`, `stop(run)`, `decide(run, approval, decision)`, the backend's `provider_list`, `run_create`, `run_events`, `run_stop` and `run_decide`; and optionally `confirmation(run, approval)` (`run_confirmation`'s `text`: with it, an action that the run's event doesn't say whole is shown whole, with Confirm; without it, it can only be declined there), `message(run, text)` (`run_message`), `wake(run)` (`run_wake`), `lease(session, 'pause' \| 'hand_back')` (`agent_session_lease`), `skills(signal)` (`skill_list`) and `transcribe(clip)` (`speech_transcribe`'s `text`: with it, while `providers` answers `speech: true`, the task and the message box have a microphone, @salsa/client's `microphone`) |
| `link` | property | `(watch) => string`: where the host shows what a person watches of the run; with it, the head's controls have a link there while there is something to watch. Null (the default): no link |
| `takeOver` | property | `(watch) => void`: what Take over does (the host shows the session and takes it over there). Null (the default): no Take over |
| `moment` | property | `(event) => {time, href} \| null`: when a step was, and where the host shows that moment (its session's recording); each step then starts with its time, a link there. Set it before `run`. Null (the default): no times |
| `messages` | property | its words (`AgentMessages`) |
| `current`, `events` | read-only | the run as last read, or null; its events read so far |
| `watch` | read-only | what a person watches of the run now, an `AgentWatch` `{id, kind, session}`, or null |
| `refreshProviders()` | method | reads the providers again (New task does too); the one chosen stays chosen while it is still there |
| `refreshSkills()` | method | reads the skills again, when the source has `skills` (New task does too); the one chosen stays chosen while it still works on the target |
| `focus()` | method | focuses the task, or the heading when a run is there |
| `focusRun()` | method | focuses where the person acts on the run: the reply box while it asks, else its steps (at their end); with no run, as `focus()` |
| `send(text)` | method | sends `text` as the person's words, as Send and Start do (a host's hands-free talk): a message to the run while it goes on, else the task of a new run, on the provider chosen; words sent while a start or a message is on its way wait for it and go in turn (to the run it started, say); what was typed stays in its box |

One run at a time: the task form is there only while no run is followed. A read of `events` that
rejects with `retryable: true` is tried again (1 s, then twice as long up to 10 s) and a line says
why; any other rejection ends the follow, says why, and shows the form again (a run the backend no
longer has, say). A `start` that rejects with `field: 'task'`, `field: 'provider'` or `field: 'skill'`
is said on that field, one with `inputs` (`{NAME: what is wrong with it}`, a skill's inputs) on each
of those inputs, and any other in the status line; the focus goes to the first field that is wrong.
Events: `salsa-run` (`{run}`, at its start and each change of
its state; null when there is none, or when the run asked for can't be followed), with which a
host keeps the run's id across a reload; and `salsa-events` (`{run, events}`, each read that
brought events), with which a host follows what the run does: when `watch` is no longer null, say,
it can show the agent's desktop.

- **The head** is one row where it has the room (Salsa's panel, 22rem wide, has it), and two where
  it hasn't: the run's state in a word, a pill in the state's colour (`part="state"`: Starting,
  Working, Waiting for you, Paused, You’re in control, Sleeping, Retrying, Done, Unfinished (its agent says
  it is done, and its last change failed), Failed, Stopped, Out of tokens, Killed;
  `messages.pill`); its provider and target (`part="run"`, `messages.meta`; pointed at, it says the
  model and the task); its controls (`part="actions"`): Wake, Stop (the danger action), then New
  task (the task form again, with the providers read again: one chosen stays chosen while it is
  still there); and in a row of their own, who acts on its session (`part="lease"`: Pause, Take
  over, and Hand back, which is Resume after a pause alone) and the link that watches, each by its
  name. Under the head, a line says the tokens used once a run at work has a quarter of its budget
  left or less (`part="tokens"`, `role="meter"`, named by `messages.tokens`; a screen reader has
  it always). The state's sentence
  (`part="status"`, `role="status"`) is what a screen reader hears; it shows only where the pill
  doesn't say it all (what a sleeping run waits for and until when, a refusal).
- **The steps are a conversation** (`part="log"`, a `role="log"`, and in it `part="steps"`): the
  task and the person's messages on the person's side, the agent's words as its messages, each of
  its actions as a compact row with an icon for its kind (a click, text typed, keys, a command, a
  look at the screen, a wait), which opens to its whole words, what came
  of an action under it (when it failed, Salsa's sentence for its error's code, `messages.failure`,
  then the server's words, with the code on the step's `data-code`; when the policy refused it, or
  a person paused or took over the session, the same under `messages.step('refused')`, in the quiet
  tone: someone decided, nothing failed; a call the person declined is said once, by the decision's
  step, and not by its refusal after it), the agent's request for a person as a message that stands out (Salsa's
  sentence for its kind, then the agent's own words, as text), and the rest (the session, the
  lease's changes, a wait, the end) as quiet lines. Each step is `part="step step-KIND"`. The steps
  are one stop for Tab, however many they are: with the focus on them, Enter moves to the newest
  action, the arrow keys between actions (Enter or Space opens one), and Escape back.
- **A held action** is a card at the foot of the steps (`part="held"`), in the warning colour,
  which stays in view while they scroll: what the agent will do and where, in plain words (the
  action it was held at: "Click at (683, 384), type “salsa” on desk-1"; `messages.heldWhat`), the
  held call as the policy saw it in its details, and Confirm and Decline (`part="confirm"`,
  `part="decline"`). It is in the steps' list (a screen reader hears it as it comes), never taller
  than the list, and scrolls in its own box when its words are long. Decided, it is two of the
  steps.
- **The message box** (`source.message`, `part="message-form"`) is under the steps, as in a
  chat: while the run goes on it sends the person's words, which the model reads at its next turn;
  while the run asks (`asking`), the box is the reply's. Enter sends, Shift+Enter starts a new
  line. What was sent shows at once on the person's side (`part="step pending"`) until the run's
  own step for it comes; when a send fails it is back in the box, and the rejection is said under
  the box.
- **From a skill** (`source.skills`, which answers `{items}` of `AgentSkill` `{name, description,
  inputs, targets, version}`, as the backend's `skill_list` does): the task form offers **Skill**
  (`part="skill"`), the skills that work on the element's `target` (those that name it, or none),
  and under it a box for each of the chosen one's inputs (`part="input"`), each required
  (`messages.inputRequired`); the task is then words added to the skill's, and may be empty
  (`messages.taskMore`). `start` gets the skill's name as `skill` and the inputs as `inputs`
  (`run_create`'s). The skills are read again when one is chosen, and when a start from one is
  refused for a field or an input, so that the form shows the skill as it is now: one that is
  gone or no longer works on the target is unchosen, and Skill says why (`messages.skillGone`,
  `messages.skillNotOn`); one that changed shows its inputs as they are now, what was typed kept,
  one it gained said as empty, and the status line says its version (`messages.skillChanged`).
  A run started from a skill names it and its version in a step after its task (`step-skill`), as
  one that picks a skill later does. With no `skills`, or none that works on the target, the form
  has no Skill.
- **Wake** (`source.wake`): while the run sleeps (`sleeping`; the status says what for, from the
  run's `wait`), Wake makes it look now.
- **The lease:** while a run with something to watch goes on, **Pause** and **Hand back**
  (`source.lease`, with the agent session's handle) and **Take over** (`takeOver`): a take-over
  names a watching element's slot, which the panel isn't, so the host shows the session
  (`join(watch.id)` in a `<salsa-desktop>` or `<salsa-terminal>`) and takes it over there. The
  pill says while the agent doesn't act (Paused; Waiting for you, when it asks for a person;
  You’re in control, when a person has it), and each change is a step.
- **A run over several targets** (its `targets`): the element watches and leases its own target's
  session. `agentWatch(events, target)` says what a person watches on another.
- **Its size and its steps:** the element is a column, as tall as the host makes it (`height`, or
  a flex item); the task form scrolls in its own box where that is too short for it (a skill may
  have many inputs); its steps scroll in their own list (`part="log"`: 16rem tall where the host gives
  the element no height, and never under 8rem), which follows the newest step
  unless the person scrolled back, is at its end when a confirmation comes, and again when the
  element is shown after being hidden. Hidden, it keeps following its run.
- **The focus:** Start, Stop, Wake, Confirm, Decline, Pause and Hand back put it on the steps,
  since each removes the button pressed, and New task on the task. A start refused on a field puts
  it on the first field that is wrong. A piece that goes while it has
  the focus (a Confirm decided elsewhere, Stop as the run ends) leaves it on the steps: never on
  the page's `<body>`.
- **The slots:** `actions` is before the head's controls (Wake, Stop, New task), and `details` between the head and the
  steps, for a host's own controls and words for the run.

The model's words (and a run's end, its summary) are drawn as the Markdown models write: bold,
emphasis, inline and fenced code, lists, headings (as a bold line), a break, and links to http or
https URLs (in a new tab, with no opener); anything else is text. The model's HTML is never markup:
each element is the panel's own, and each of the model's words a text node. Test ids: `salsa-agent-task`,
`-task-error`, `-provider`, `-provider-error`, `-skill`, `-skill-error`, `salsa-agent-input-NAME` and
`-input-NAME-error` (each input of the chosen skill), `-start`, `-state` (the pill), `-status`, `-stop`,
`-again`, `-wake`, `-pause`, `-take-over`, `-hand-back`, `-trouble`, `-run-task` (the provider and
target), `-watch`, `-tokens` (the meter), `-log`, `-steps`, `salsa-agent-step-KIND` (each event's
kind; a confirmation's once it is decided), `salsa-agent-request-reason`, `salsa-agent-pending`,
`salsa-agent-held` (the card) and in it `-held-what`, `-held-raw`, `salsa-agent-confirm` and
`-decline`; `-message-form`, `-message`, `-message-error`, `-message-send`, `-no-provider`.

## Styling, and what it leaves alone

- The shadow root is open, with `delegatesFocus` (but `<salsa-player>`'s, which takes no focus).
  Its styles are adopted (constructable) style sheets. Nothing goes into the document: no
  `<style>` or `<link>`, no change to `document.adoptedStyleSheets`, and no global property.
- `:host` is a block, 24rem tall unless the host page says otherwise: the host gives the element
  its size. A terminal fits it, an rdp desktop asks for it, and a vnc desktop larger than it is fitted
  to it (or scrolls in it at `zoom="100%"`). A terminal that joined as a viewer keeps its
  controller's size, and scrolls in the element when larger: a sideways wheel (or Shift with the
  wheel) scrolls it, and the wheel up and down the terminal's scrollback.
- `--salsa-background` colours the box around the picture (default `#1a1b26`, as Salsa's page),
  and `--salsa-agent-mark` an agent's marks over a watched desktop (default `#7c3aed`).
- `--salsa-terminal-padding` is room between a terminal's text and the element's edges, on every
  side, in the terminal's background (default `0`; Salsa's app sets 12 px). `<salsa-terminal>`'s
  columns and rows fit the space inside it, and `<salsa-player>` keeps it around a terminal's or an
  agent's recording.
- `--salsa-terminal-foreground`, `-background`, `-cursor` and the palette's 16 (`-black` to
  `-white`, `-bright-black` to `-bright-white`) are a terminal's colours, which `<salsa-terminal>`
  reads at `connect()` and `join()` and `<salsa-player>` at `load()` (a terminal's or an agent's
  recording), as `@salsa/client`'s `TerminalTheme`, and again at `refreshTheme()` and when
  `prefers-color-scheme` changes. One unset, or not an opaque colour, is Salsa's.
- The lists and the agent take the page's own font and text colour, and read Salsa's design tokens
  for the rest: `--salsa-color-bg`, `-surface`, `-sunken`, `-text`, `-text-muted`, `-border`,
  `-border-subtle`, `-accent`, `-accent-text`, `-danger` and `-focus`, `--salsa-font-family-mono`,
  `--salsa-font-size-1`, `--salsa-space-1` to `-4` and `--salsa-radius`, each Salsa's light theme's
  value when unset. The recordings list and the agent also read the status colours, each with the
  `-subtle` it stands on (`--salsa-color-success`, `-warning`, `-danger` and `-info`: a
  recording's state, a run's pill, a held action's card, the agent's request; a run that is Done
  has the neutral colours). The agent reads
  `--salsa-color-accent-subtle` (behind the person's own words) and `--salsa-radius-lg` (a
  message's and a card's corners). What it colours with a token it also
  gives that theme's text colour, so a host that sets the surfaces sets `--salsa-color-text` too. Two fall back to another token when unset: `-sunken` (a field's background) to `-bg`, and `-border-subtle` (the lines between rows and
  around cards) to `-border`. Their pieces are named by `part` (`::part(list)`, `::part(target)`,
  `::part(table)`, `::part(steps)`…).
- `PROPERTIES` names every custom property the elements read;
  [the embedder's guide](../../../docs/guides/embedding.md#theming) (`docs/guides/embedding.md`,
  "Theming") lists each with Salsa's value and what it colours.
- `::part(screen)` is the drawing surface: the terminal's canvas, or the desktop's visible canvas.
- Under a host CSP of `script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self'
  data: blob:; connect-src 'self' wss://SALSA https://SALSA; worker-src 'self';
  require-trusted-types-for 'script'; trusted-types salsa`, nothing the elements do is refused:
  `connect-src` needs `'self'` for the WebAssembly the library fetches from the assets base, as
  well as Salsa's `wss:` and `https:` (WebTransport) URLs, and `img-src` the desktop's cursor
  (`@salsa/client`'s README, "Assets, and the host page's CSP"). The plain example's `serve.py`
  sends these directives, with a hash for its import map in `script-src`.

The whole public surface, as declarations, is `api/elements.api.d.ts` in the repository.

## Installing, versions and licences

The package isn't on npm. `nix develop -c just packages`, in a clone of Salsa's repository, makes
its tarball and `@salsa/client`'s in `target/packages/`, which a host installs together (`npm
install ./salsa-client-VERSION.tgz ./salsa-elements-VERSION.tgz`): it depends on `@salsa/client`
at exactly its own version, and on nothing else (the embedder's guide,
`docs/guides/embedding.md`, "Installing the packages"). A release of Salsa carries the same two
files. The tarball has the package's types, its licence (`LICENSE.md`) and the licence of
the icons its files carry, Lucide's (`THIRD-PARTY-NOTICES.md`). Its version is semantic, and one
with `@salsa/client`'s: what each number promises, and how a member is deprecated before it goes,
is in the guide's "Versions and what stays stable".
