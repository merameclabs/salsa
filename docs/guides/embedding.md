# Embedding Salsa

For a developer who wants Salsa's sessions inside an application of their own: a support console
that opens a customer's machine, an admin panel with a terminal in it, a product that shows an
agent at work on a desktop. Your page keeps its own layout, colours and sign-in. Salsa supplies
the parts:

- **A live session:** `<salsa-terminal>` for an SSH target, `<salsa-desktop>` for a VNC or RDP one.
- **A recording played back:** `<salsa-player>`.
- **An agent directed at a task,** with its steps, the actions held for confirmation, and its
  desktop watched live and taken over when it needs a person.
- **Salsa's own lists and agent panel,** if you'd rather not draw them: `<salsa-targets>`,
  `<salsa-recordings>`, `<salsa-confirmations>` and `<salsa-agent>`.

[![A plain cream page titled Salsa, framed: the iframe example, with a list of targets and an empty frame. Open beside back-office puts a live VNC desktop in the frame (status: desktop open), and a line is typed into a notes window on it. Open beside web-01 replaces it with an SSH terminal on a cream background, where cat pickup.txt prints two lines.](https://github.com/merameclabs/salsa/raw/docs-media/embedding-hero.webp)](https://github.com/merameclabs/salsa/raw/docs-media/embedding-hero.webm)

Salsa inside another site's page: [the iframe example](#a-site-that-frames-salsa) opens a remote
desktop in its frame, a line is typed into it, then the same frame shows a terminal in the site's
own colours. Real time.

There are two ways to put them in a page:

| | What your page loads | When to choose it |
|---|---|---|
| **The elements** | `@salsa/client` and `@salsa/elements`: custom elements, which work in plain HTML and in any framework | You want the session as an element of your own page, styled and driven by your code |
| **The frame** | nothing of Salsa's: an `<iframe>` of Salsa's own page, driven by `postMessage` | You want none of Salsa's code in your pages ([A site that frames Salsa](#a-site-that-frames-salsa)) |

Behind both is Salsa's REST API (`api/openapi.json`, served at `/api/v1/openapi.json`), which your
**backend** calls as a service principal. There are SDKs for TypeScript on Node (`@salsa/sdk`,
`@salsa/api`) and for Python (`salsa-sdk`); from any other language, it is HTTP with a DPoP-bound
token.

**How it fits together.** The page never calls Salsa's API and never holds a credential of
Salsa's. When an element needs to connect, it asks a function you give it for a **ticket**. Your
function asks your backend, your backend decides whether this user may open this target, and asks
Salsa. The ticket is good once, for a minute, and bound to a key the browser made for that
session. The browser then connects to Salsa with it. Lists, recordings and agents go the same way:
through your backend, which decides what each of your users may see and do.

On this page:

- [Quick start](#quick-start): one terminal in a page, whole, in two files.
- [The examples](#the-examples): three hosts that run, which the rest of the page quotes.
- By task: [the backend](#the-backend) · [targets](#targets) · [a session](#a-session) ·
  [files](#a-terminals-files) · [recordings](#recordings) · [an agent](#directing-an-agent) ·
  [watching it](#watching-the-run) · [taking it over](#taking-it-over) ·
  [events](#following-what-happens-the-events-stream)
- [Salsa's lists and agent, as elements](#salsas-lists-and-agent-as-elements) ·
  [React](#a-react-application) · [the frame](#a-site-that-frames-salsa) · [theming](#theming)
- [Installing the packages](#installing-the-packages) ·
  [versions and what stays stable](#versions-and-what-stays-stable)

Each package's README is its reference:
[`@salsa/elements`](../../web/packages/elements/README.md),
[`@salsa/client`](../../web/packages/client/README.md),
[`@salsa/api`](../../web/packages/api/README.md),
[`@salsa/sdk`](../../web/packages/sdk/README.md) and
[the Python SDK](../../sdk/python/README.md).

## Quick start

One terminal in a page of yours. It takes a running Salsa with an SSH target, Node 24 or later,
and two files.

### 1. On Salsa's side

An admin does this once.

1. **List your page's origin and your backend's principal** in Salsa's config
   ([Embedding Salsa in another site](../server-reference.md#embedding-salsa-in-another-site) has the
   rules). Without `[embed]`, nothing embeds Salsa:

   <!-- snippet: docs/server-reference.md -->
   ```toml
   [embed]
   origins = ["https://portal.example.com", "http://localhost:8453"]
   principals = ["portal"]
   ```

2. **Register the principal,** with the roles that give it its targets. In the app: Agents →
   Add an agent, which makes its key and its **agent file**. From
   a shell: `salsa principal keygen portal.pem >portal.jwk`, then `salsa principal add portal
   --jwk portal.jwk --role ROLE`. The agent file (`{"url", "principal", "key_file", "ca_file"}`)
   is what your backend loads.

With `salsa serve --dev`, the principal is `dev` and its agent file is `dev-agent.json` in the
server's state directory.

### 2. Get the packages

Four packages: `@salsa/client` and `@salsa/elements` for the page, `@salsa/sdk` and `@salsa/api`
for a backend on Node. They aren't on npm. Build them from a clone of Salsa's repository with
`nix develop -c just packages`, which writes four tarballs into `target/packages/`, and install
those in your project: `npm install PATH/target/packages/salsa-*.tgz`
([Installing the packages](#installing-the-packages) has the details, and the Python wheel).

### 3. The page

`index.html` loads the elements and gives the terminal a `tickets` function that asks its own
backend. Put `<salsa-desktop>` in its place for a VNC target, and `<salsa-desktop protocol="rdp">`
for an RDP one:

<!-- snippet: web/examples/minimal/index.html -->
```html
<!doctype html>
<html lang="en">
  <meta charset="utf-8">
  <title>A session in your page</title>
  <script type="importmap">
    { "imports": { "@salsa/client": "/salsa/client/salsa-client.js", "@salsa/elements": "/salsa/elements/salsa-elements.js" } }
  </script>
  <style>
    salsa-terminal { display: block; height: 30rem; }
  </style>
  <h1>A session in your page</h1>
  <salsa-terminal target="dev-ssh" assets="/salsa/client/"></salsa-terminal>
  <p role="status"></p>
  <script type="module">
    import '@salsa/elements';
    import { TicketError } from '@salsa/client';

    const terminal = document.querySelector('salsa-terminal');
    terminal.addEventListener('salsa-error', (e) => {
      document.querySelector('[role=status]').textContent = e.detail.message;
    });
    terminal.tickets = async (request, signal) => {
      const response = await fetch('/tickets', { method: 'POST', body: JSON.stringify(request), signal });
      const answer = await response.json();
      if (!response.ok) throw new TicketError(answer.code, answer.message);
      return answer;
    };
    terminal.connect();
  </script>
</html>
```

### 4. The backend

`server.ts` serves the page and the two packages' files, and answers `/tickets`. It says who the
user is and what they may open, and `salsa.ticket` asks Salsa:

<!-- snippet: web/examples/minimal/server.ts -->
```ts
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import path from 'node:path';
import { text } from 'node:stream/consumers';

import { Salsa, SalsaError } from '@salsa/sdk';

const port = Number(process.env['PORT'] ?? 8453);
const origin = `http://localhost:${port}`;
const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
const salsa = await Salsa.connect();

const server = createServer(async (request, response) => {
  const answer = (status: number, type: string, body: string | Buffer) => response.writeHead(status, { 'Content-Type': type }).end(body);
  try {
    if (request.method === 'POST' && request.url === '/tickets' && request.headers.origin === origin) {
      const wanted: unknown = JSON.parse(await text(request));
      // Who your page's user is, and what they may open, is yours to say: here, everyone is alice.
      const ticket = await salsa.ticket(wanted, { user: 'alice@example.com', targets: ['dev-ssh'] });
      answer(200, 'application/json', JSON.stringify(ticket));
      return;
    }
    // The page, and the two packages' files.
    const file = /^\/salsa\/(client|elements)\/([\w-]+\.(?:js|wasm))$/.exec(request.url ?? '');
    if (file === null && request.url !== '/') {
      answer(404, 'text/plain', 'not found');
      return;
    }
    const from = file === null ? path.join(import.meta.dirname, 'index.html') : path.resolve('node_modules/@salsa', file[1]!, 'dist', file[2]!);
    answer(200, TYPES[path.extname(from)]!, await readFile(from));
  } catch (e) {
    const refused = e instanceof SalsaError;
    answer(refused ? (e.status ?? 403) : 500, 'application/json', JSON.stringify({ code: refused ? e.code : 'internal', message: refused ? e.detail : 'the page failed' }));
  }
});
server.listen(port, '127.0.0.1', () => console.log(`minimal: ${origin}/`));
```

### 5. Run it

Change `dev-ssh` to a target your principal may use, and start the backend with the agent file:
`SALSA_AGENT_FILE=portal.json node server.ts`. Open `http://localhost:8453/`, which must be one
of the origins `[embed] origins` lists. The terminal connects. Salsa records and audits the
session as the principal's, with `alice@example.com` as its user.

These two files are `web/examples/minimal/` in the repository.

**From Python,** the SDK's `ticket` is the same:
`salsa.ticket(request, user="alice@example.com", targets=["dev-ssh"])`. Both SDKs' `ticket` also
take `role` ([Your users' roles](#your-users-roles)), `watch` (the sessions of your agents' runs
that this user may watch) and `take_over` (`takeOver` in TypeScript: those they may
[take over](#taking-it-over) too). From another language, send `embed_ticket` the body yourself,
as the plain example below does.

## The examples

The rest of this page quotes three example hosts from the repository. Each lists targets, opens
sessions, plays recordings and directs an agent:

| Example | What it is | Where |
|---|---|---|
| **plain** | a page in plain JavaScript with a Python backend; a second page, `/elements`, does the same with Salsa's lists and agent panel | `web/examples/plain/` |
| **React** | a React application on the plain example's backend | `web/examples/react/` |
| **iframe** | a site whose pages are made on its server, with none of Salsa's code in them, that frames Salsa's own page | `web/examples/iframe/` |

Every code sample on this page is copied from one of them (or from `web/examples/minimal/`), and
the repository's browser tests run all four, so what you read here is code that runs.

**To run them,** from a clone of the repository: `nix develop -c just dev-embed`. It starts a
`--dev` server with test targets and an `[embed]` table that lists the examples' origins, and the
three hosts as the dev principal: the plain example on http://localhost:8453, the React one on
:8454 and the iframe one on :8463. It prints each URL; Ctrl-C stops everything. The examples offer
the server's `dev-*` targets and `prod-ssh`, which is tagged `prod`: an agent's command there is
held, so the pages have a confirmation to show.

`just dev-embed` also lists a fourth origin, http://localhost:8473, with no host on it, for a page
of your own: `tools/harness/embed-page DIR` serves a directory there with the plain example's
backend (`tools/harness/README.md`, "A page of your own on an embed origin").

## The backend

The plain example's backend is `serve.py`, run beside Salsa:

<!-- snippet: web/examples/plain/serve.py -->
```
python3 -I web/examples/plain/serve.py --agent-file FILE [--port 8453] --target NAME \
    [--target NAME ...] [--user demo@plain.example] [--page DIR] [--take-over]
```

It calls Salsa through the Python SDK, as the agent file's principal. Each call is one of the
API's operations; a refusal comes back with Salsa's status and code, which it hands to the page:

<!-- snippet: web/examples/plain/serve.py -->
```python
def call(self, ask: object) -> tuple[int, object]:
    """`ask(api)` as the principal: 200 and its answer, or Salsa's status and error."""
    try:
        with self.salsa() as salsa:
            return 200, ask(salsa.api)  # type: ignore[operator]
    except SalsaError as e:
        data = e.data if isinstance(e.data, dict) else {}
        message = data.get("message") or data.get("detail") or str(e)
        return e.status or 502, {"error": {"code": e.code, "message": message, "retryable": e.retryable}}
```

Two rules a real host keeps, as the example does:

- **It answers only its own page.** A request with another `Origin` (or, for a `GET` without one,
  a `Sec-Fetch-Site` other than `same-origin`) is refused.
- **It offers only what its user may have.** The example offers the targets `--target` names, and
  reaches only the principal's runs on those targets. A host checks its own user's rights here:
  Salsa sees only the principal, and the user's name (`user`) it puts in each ticket, which the
  audit log and the recording keep.

Everything Salsa's own app does is an operation of the API, and the backend can call nearly all of
them with its DPoP token. The few that take a person's sign-in alone are a person's own (her
passkeys, her notifications, the apps and tokens acting for her), or the backend does the same
with another operation: `embed_ticket` where the app launches a session, `run_stop` where a person
kills her agent, `run_events` and `run_decide` for the held calls of its runs.

### Your users' roles

A host whose users don't all have the same rights names each one's role in their tickets, and
Salsa holds the ticket to it. A ticket request (`embed_ticket`: `{target, user, jwk}`, or the
resume's and the view's shapes) takes a `role` too: one of the principal's own roles, which are
what it may grant. Registered with `salsa principal add portal --jwk portal.jwk --role ops --role
support`, the principal may give a user `ops` or `support`, and their ticket then reaches only a
target that has that role (`salsa target add … --role support`):

- **A target outside the role** is `404 not_found` ("no such target"), as one the principal may not
  use, even when the principal itself may use it. A view of an agent's desktop on such a target is
  `not_found` too ("no such session").
- **A role the principal doesn't have** is `403 forbidden`, and the message names the roles it may
  grant. `--dev`'s dev principal has none: its tickets take no `role`.
- **Without `role`,** a ticket reaches what the principal may use. A resume reattaches the slot an
  open made for the same user, which that open's role allowed. A view's resume is held to its
  `role` as the view is: name the same one.

The backend still decides which role each of its users has: Salsa trusts the principal for that, as
it trusts it for the user's name.

## Targets

The backend lists the targets the principal may use (`target_list`, searched by name when the page
asks), and keeps the ones it offers:

<!-- snippet: web/examples/plain/serve.py -->
```python
def targets_list(self, q: str | None = None) -> tuple[int, object]:
    """The targets the principal may use that this page offers, whose names have `q` in them."""
    status, answer = self.call(lambda api: api.target_list(q=q or None, limit=200))
    if status != 200:
        return status, answer
    items = [t for t in answer["items"] if self.allowed(t["name"])]  # type: ignore[index]
    return 200, {"items": [{"name": t["name"], "kind": t["kind"], "host": t["host"]} for t in items]}
```

The page draws them in its own list, and opens one in the element of its kind: an ssh target in
`<salsa-terminal>`, a vnc or rdp one in `<salsa-desktop>`, which is told which of the two it is
(`protocol`: an rdp desktop opens at the element's size, with its sound and the person's keyboard
layout):

<!-- snippet: web/examples/plain/host.js -->
```js
function openTarget(target) {
  const kind = target.kind === 'ssh' ? 'terminal' : 'desktop';
  const element = byId(`host-${kind}`);
  if (element.status.status !== 'idle' && element.status.status !== 'closed' && element.status.status !== 'error') {
    element.close();
  }
  element.target = target.name;
  if (kind === 'desktop') element.protocol = target.kind === 'rdp' ? 'rdp' : 'vnc';
  byId(`host-${kind}-target`).textContent = target.name;
  element.connect();
  element.focus();
}
```

## A session

The page imports the elements and gives each one a **ticket source**: a function the session calls
for each ticket it needs, at its open and at each resume after a drop. The example's posts the
request to its backend:

<!-- snippet: web/examples/plain/host.js -->
```js
async function tickets(request, signal) {
  const response = await fetch('/tickets', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(request),
    signal,
  });
  let body = null;
  try {
    body = await response.json();
  } catch {
    body = null;
  }
  if (!response.ok) {
    const error = body?.error ?? {};
    throw new TicketError(typeof error.code === 'string' ? error.code : 'ticket_source', error.message);
  }
  return body;
}
```

The backend asks Salsa for the ticket (`embed_ticket`), with the target, its user and the page's
key, and answers Salsa's body, which the session connects with:

<!-- snippet: web/examples/plain/serve.py -->
```python
if kind == "open":
    target = request.get("target")
    if not isinstance(target, str) or not self.allowed(target):
        return 403, error("forbidden", "this page doesn't offer that target"), f"ticket open {target} 403"
    body = {"target": target, "user": self.user, "jwk": jwk}
    what = f"ticket open {target}"
elif kind == "resume":
    session, viewer = request.get("session"), request.get("viewer")
    body = {"resume": session, "viewer": viewer, "user": self.user, "jwk": jwk}
    # The page's view of a run's desktop comes back with the control it had.
    if self.take_over and self.run_watched(session)[0] == 200:
        body["control"] = True
    what = f"ticket resume {session}"
```

**The packages' files** are the host's to serve, from its own origin. A page with no bundler names
them in an import map, as the quick start does: `salsa-elements.js` is one file, which imports
only `@salsa/client`. The elements' `assets` attribute says where `@salsa/client`'s workers and
WebAssembly are served.

**Size and colour** are the host's. It sizes the elements and colours the box around the picture;
`::part(screen)` styles the drawing surface itself ([Theming](#theming) has the rest):

<!-- snippet: web/examples/plain/host.css -->
```css
salsa-terminal {
  width: 100%;
  height: 20rem;
  --salsa-background: #102030;
}
```

**The page's Content-Security-Policy** can stay strict: the elements need `'wasm-unsafe-eval'`,
Salsa's authority in `connect-src`, workers from the host's own origin, and the Trusted Types
policy `salsa`. The example's:

<!-- snippet: web/examples/plain/serve.py -->
```python
return (
    f"default-src 'none'; script-src {scripts}; style-src 'self'; "
    f"img-src 'self' data: blob:; connect-src 'self' wss://{authority} https://{authority}; "
    "worker-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; "
    "require-trusted-types-for 'script'; trusted-types salsa"
)
```

### A terminal's files

`<salsa-terminal>` moves files to and from its session's target: `upload(file, path)` sends a
`Blob` to a path there (one that isn't absolute is in the account's home folder; a file there is
replaced), and `download(path)` fetches one. Each returns a transfer, `{id, ended, cancel()}`, and
the element reports each one at every change with a `salsa-transfer` event:

| `state` | What it means |
|---|---|
| `waiting` | queued: at most four go at once in a session |
| `going` | moving, with its bytes `done` of `total` |
| `done` | finished; a download's event has the file as `file`, a `Blob` the host saves or shows |
| `failed` | its `error` has Salsa's `code` and its reason |
| `cancelled` | its `cancel()` was called; removing the element cancels what it still moves |

The target's `files` setting (`salsa target add … --files`) decides what it allows, and a refusal
is a failure whose message says so (`file transfers on NAME are off`). Each transfer is audited as
the principal's `file.transferred`, with your user, and leaves a mark in the session's recording.

The element moves the files through its `files` property. The page moves them with Salsa itself,
with a **file grant** its backend asks for (`embed_files`), so no byte of a file goes through the
backend. Salsa grants it only for the principal's open embed session of that user:

<!-- snippet: web/examples/plain/serve.py -->
```python
return self.call(lambda api: api.embed_files({"session": session, "user": self.user}))
```

The grant (`{grant, session, url, expires_at}`) moves that one session's files, for five minutes,
from an origin `[embed] origins` lists (CORS). `@salsa/client`'s `fileGrantSource` turns the page's
request for a grant into the element's `files`: it uploads with `POST URL?path=PATH` and downloads
with `GET URL?path=PATH`, `Authorization: Files GRANT`, keeps the grant while it lives, and asks for
another near its end or when Salsa answers 401:

<!-- snippet: web/examples/plain/host.js -->
```js
terminal.files = fileGrantSource(async ({ session }, signal) => {
  const response = await fetch('/api/files', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ session }), signal });
  const answer = await response.json().catch(() => null);
  if (!response.ok) throw Object.assign(new Error(answer?.error?.message ?? `/api/files answered ${response.status}`), { code: answer?.error?.code ?? 'grant_source' });
  return answer;
});
```

For files of any size, whole folders, and a desktop's files, give either element the same grants as
its `fileAccess` (`fileGrantAccess(grants)`) and use its `fileMoves`: uploads go in parts and go on
after a broken connection, and the browser saves downloads itself, so the page holds no file in
memory. The attribute `file-drop` uploads what is dropped on the element. The READMEs of
`@salsa/client` and `@salsa/elements` have both, with examples.

`files` can also be an object of the host's own, `{upload, download}` (`FileSource`). A backend
that would rather relay the bytes itself sends them with the grant too, which Salsa takes from
anywhere that holds it.

## Recordings

Every session is recorded, the embedded ones and the agents' too. The principal reads its own
recordings and its runs' (`recording_list`); the backend keeps those of the targets it offers:

<!-- snippet: web/examples/plain/serve.py -->
```python
def recordings(self) -> tuple[int, object]:
    """The principal's newest recordings of the targets this page offers."""
    status, answer = self.call(lambda api: api.recording_list(limit=50))
    if status != 200:
        return status, answer
    keep = ("id", "kind", "target", "started_at", "duration_ms", "state")
    items = [{k: r[k] for k in keep} for r in answer["items"] if self.allowed(r["target"])]  # type: ignore[index]
    return 200, {"items": items[:20]}
```

`<salsa-player>` plays one. It draws the recording and nothing else: the host draws its own
controls from the player's state and events. Its `source` is how it gets the bytes. The page reads
them from Salsa itself, with a **playback grant** that its backend asks for (`embed_playback`), so
no byte of a recording goes through the backend. The backend asks only for a recording it offers:

<!-- snippet: web/examples/plain/serve.py -->
```python
status, found = self.call(lambda api: api.recording_get(recording))
if status != 200:
    return status, found
if not self.allowed(found["target"]):  # type: ignore[index]
    return 403, error("forbidden", "this page doesn't offer that recording")
return self.call(lambda api: api.embed_playback({"recording": recording}))
```

The grant (`{grant, recording, url, expires_at}`) reads that one recording, for five minutes, from an origin
`[embed] origins` lists: Salsa answers that origin's reads of the recording's records and cast with
CORS, and no other origin's. `@salsa/client`'s `playbackSource` turns the page's request for a grant
into the player's `source`: it reads `URL/records` (or `URL/cast` for a terminal's asciicast) with
`Authorization: Playback GRANT`, keeps the grant while it lives, and asks for another near its end
or when Salsa answers 401 (a grant that expired, or whose principal `[embed]` no longer lists; a
restart of Salsa keeps grants). A refusal (`forbidden` for another recording) is the player's error:

<!-- snippet: web/examples/plain/host.js -->
```js
const player = byId('host-player');
player.source = playbackSource(async ({ recording }, signal) => {
  const response = await fetch('/api/playback', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ recording }), signal });
  const answer = await response.json().catch(() => null);
  if (!response.ok) throw Object.assign(new Error(answer?.error?.message ?? `/api/playback answered ${response.status}`), { code: answer?.error?.code ?? 'grant_source' });
  return answer;
});
```

Play sets the recording and its kind, then loads and plays. A desktop's recording is scaled down
to fit the element whole, as `<salsa-desktop>` fits a live one; `zoom="100%"` shows it one pixel a
pixel, scrolling in the element:

<!-- snippet: web/examples/plain/host.js -->
```js
async function play(recording) {
  player.recording = recording.id;
  player.kind = recording.kind;
  await player.load();
  player.play();
}
```

A host that would rather keep every byte on its own side reads them through its backend
(`recording_records`, `recording_cast`), as the plain example's elements page and the React example
do: its `source` then fetches the backend's routes and answers their `Response`.

## Directing an agent

A run is an agent Salsa starts on one target, with a model provider, to carry out a task in words.
It needs a provider set up in Salsa (in the app, Agents → Model providers) with one of the
principal's roles: the principal may start runs on the providers its roles hold.

The backend starts the run as its principal (`run_create`): the run has the principal's roles on
that one target, and the principal decides what it holds for confirmation.

<!-- snippet: web/examples/plain/serve.py -->
```python
body = {"task": request["task"], "target": target}
if isinstance(request.get("provider"), str):
    body["provider"] = request["provider"]
return self.call(lambda api: api.run_create(body))  # type: ignore[arg-type]
```

A `start_key` in the body makes a start safe to send again when no answer came
([Starting it once](agents.md#starting-it-once)).

The backend keeps no list of the runs it started: Salsa keeps them. Before it stops a run or
decides for one, it asks Salsa for the run (`run_events`, past its last event) and acts on it only
if it is the principal's and on a target the page offers, so a backend restarted in the middle of
a run still reaches it:

<!-- snippet: web/examples/plain/serve.py -->
```python
def run_offered(self, id: str) -> tuple[int, object]:
    """200 when `id` is one of the principal's runs on a target this page offers, else 404, or
    Salsa's error. Salsa keeps the runs, so a restarted backend still finds them."""
    # From past its last event: the run alone, however long ago it started.
    status, answer = self.run_events(id, 2**53 - 1, 0)
    return (200, answer["run"]) if status == 200 else (status, answer)  # type: ignore[index]
```

The page follows the run as a stream of long polls (`run_events`, through the backend, which
waits up to ten seconds for the next event). Each event is a step in words: what the model said,
what it did, what came back, a confirmation it waits for, and its end. The run goes on in Salsa
whatever happens to a poll, so a poll that may succeed later (the backend restarting, a network
blip, a 5xx, a 429 from the principal's rate limit) is tried again, later each time, and the page
says why it isn't following; only a refusal, such as a run that is gone, ends the follow:

<!-- snippet: web/examples/plain/host.js -->
```js
async function follow(id) {
  const trouble = byId('host-agent-trouble');
  let after = null;
  let wait = 0;
  for (;;) {
    let answer;
    try {
      answer = await backend(`/api/runs/${encodeURIComponent(id)}/events${after === null ? '' : `?after=${after}`}`);
    } catch (error) {
      if (!error.retryable) throw error;
      wait = Math.min(Math.max(2 * wait, 1000), 10_000);
      trouble.textContent = `Not following ${id}: ${error.message} (${error.code}). Trying again in ${wait / 1000} s.`;
      trouble.hidden = false;
      await new Promise((resolve) => setTimeout(resolve, wait));
      continue;
    }
    wait = 0;
    trouble.hidden = true;
    for (const event of answer.events) {
      byId('host-agent-steps').append(item([event.kind, event.text]));
      if (event.kind === 'session' && event.detail.desktop === true) watchRun(event.detail.handle);
    }
    after = answer.after;
    showRun(answer.run);
    if (ENDED.includes(answer.run.state) && answer.events.some((e) => e.kind === 'ended')) return;
  }
}
```

The example's page directs one run at a time: Start is off while a run goes, so two runs' steps
never mix. It keeps the run's id in `sessionStorage`, and a reload follows the run again from its
first event.

**Confirmations.** While the run's state is `waiting`, its `waiting` names the confirmation, which
the page confirms or declines (`run_decide`). A `confirmation` event with `cut` leaves something
out: what a file gets and an environment's values, which may be secrets, and what is too long for
an event. So the page shows the `text` of `run_confirmation`
(`GET /api/v1/runs/ID/confirmations/APPROVAL`), which has all of it, and turns Confirm on only
then.

A confirmation nobody answers in time expires (`[policy] confirm_ttl_s`), and can't be confirmed any
more: the action isn't done, and the run goes on. Its model hears that nobody answered, neither a no
nor a yes, and may ask again, which is a new confirmation.

**Stop** ends the run at any moment (`run_stop`):

<!-- snippet: web/examples/plain/host.js -->
```js
byId('host-agent-stop').addEventListener('click', () => {
  if (run !== null) backend(`/api/runs/${encodeURIComponent(run.id)}/stop`, {}).catch(refused('stop'));
});
for (const decision of ['confirm', 'decline']) {
  byId(`host-agent-${decision}`).addEventListener('click', () => {
    // The action shown, whatever waits by now.
    const approval = shown ?? run?.waiting;
    if (run === null || !approval) return;
    byId('host-agent-held').hidden = true;
    backend(`/api/runs/${encodeURIComponent(run.id)}/confirmations/${encodeURIComponent(approval)}`, { decision }).catch(refused(decision));
  });
}
```

**An admin's kill.** A kill of the principal (`salsa agent kill`, or Kill in the app, under Agents)
stops every run it has going, ends the sessions its pages have open (each closes with `revoked`),
and refuses its next tickets (`agent_killed`); a ticket it minted before the kill attaches nothing
after it. To stop one of its runs alone, kill the run's own agent id, `ru-…/for:sp-…`
(`salsa agent kill`, or `POST /api/v1/admin/agents/{id}/kill` percent-encoded): that run ends
`killed`, and the principal's other runs go on. Its runs are in the live sessions, the audit log
and the recordings as every agent's are.

### Watching the run

A run on a desktop opens its session first, and its `session` event names the session's handle.
The page watches it beside the run's steps, in a `<salsa-desktop>` of its own that joins the
session (`join(handle)`, which the `follow` above calls through `watchRun`):

<!-- snippet: web/examples/plain/host.js -->
```js
function watchRun(handle) {
  if (watch.status.session === handle) return;
  if (!['idle', 'closed', 'error'].includes(watch.status.status)) watch.close();
  byId('host-agent-lease').textContent = '';
  byId('host-agent-watching').hidden = false;
  watch.join(handle);
}
```

A join asks the element's ticket source for a `join` ticket, which the backend turns into a
**view ticket** (`{"view": HANDLE, "user", "jwk"}`), only for the session of one of the principal's
runs on a target the page offers:

<!-- snippet: web/examples/plain/serve.py -->
```python
elif kind == "join":
    session = request.get("session")
    status, found = self.run_watched(session)
    if status != 200:
        return status, found, f"ticket view {session} {status}"
    body = {"view": session, "user": self.user, "jwk": jwk, "control": self.take_over}
    what = f"ticket view {session}"
```

Salsa mints one only for a desktop session the principal's agent drives (one of its runs, or a
session it opened as an agent itself); any other is `not_found`. The page's connection joins the
session as a **live view**: it sees the desktop, without its sound, and nothing it sends acts on
it, unless your backend says otherwise ([Taking it over](#taking-it-over)). When the connection
drops, the element resumes as it does after any drop, with a `resume` ticket request that your
backend passes on as it passes an open's, and watches on as a new live view, with a new
`status.viewer`. The view ends with the session, when the run ends.

The element's `salsa-lease` event says who acts on the desktop, at the join and at each change:
`agent`, `paused` (no one) or `person` (someone took over, on your page or in Salsa):

<!-- snippet: web/examples/plain/host.js -->
```js
watch.addEventListener('salsa-lease', (e) => {
  byId('host-agent-lease').textContent = LEASE[e.detail.state];
  logEvent(watch.localName, 'salsa-lease', e.detail);
  showControls();
});
```

As the agent acts, the element shows each action over its desktop, as it draws the agent's pointer:
a ripple where a click lands (its button and count), a drag's path, a scroll's direction, and a
chip for the keyboard (a chord by its name, `Ctrl+S`; typed text as how many characters, never the
text; a secret as "typed a secret"), each fading in about a second. The boolean attribute
`follow-along` (the element's `followAlong`) slows the agent to a pace a person can follow while
it is set: each of its pointer actions that presses or scrolls shows its target first (its pointer
glides there), and goes 600 ms later. The pace is the session's, for every watcher, until no
watcher has it set; the agent's calls take that much longer, and none is refused.

A run on an ssh target isn't watched: its commands run one at a time, with no terminal to join, and
its steps say what each did.

### Taking it over

Your page's user can take the desktop from the agent, do what only a person can (a sign-in, a code,
a CAPTCHA), and hand it back. Two calls of your **backend's** let it, so a page alone never can, and
a view watches only until both are made:

1. **The view's ticket names `control`:** `{"view": HANDLE, "user", "jwk", "control": true}`. Leave
   it out, or send `false`, and the view only watches. Salsa mints one only for the session of a
   run your principal started (`run_create`): for a session your principal opened as an agent itself
   it is `forbidden`.
2. **The take-over:** `agent_session_lease` with `{"op": "take_over", "viewer": VIEWER}`, the
   `status.viewer` of the page's element. `{"op": "hand_back"}` gives the desktop back to the agent,
   and `{"op": "pause"}` stops the agent with no one in control.

Decide in both whether this user may: Salsa knows your principal, not your user. The plain example
does it with `--take-over` (without it, its page only watches), for the sessions of the runs it
offers:

<!-- snippet: web/examples/plain/serve.py -->
```python
if not self.take_over:
    return 403, error("forbidden", "this page only watches")
op = request.get("op") if isinstance(request, dict) else None
if op not in ("pause", "take_over", "hand_back"):
    return 400, error("invalid_request", "op is pause, take_over or hand_back")
status, found = self.run_watched(session)
if status != 200:
    return status, found
body = {"op": op, "viewer": request.get("viewer")} if op == "take_over" else {"op": op}  # type: ignore[union-attr]
return self.call(lambda api: api.agent_session_lease(session, body))  # type: ignore[arg-type]
```

Its page has a button for each:

<!-- snippet: web/examples/plain/host.js -->
```js
byId('host-agent-take-over').addEventListener('click', async () => {
  try {
    await lease({ op: 'take_over', viewer: watch.status.viewer });
    watch.focus();
  } catch (error) {
    logEvent('host', 'take-over-refused', error.message);
  }
});
```

While your user has the desktop, the element's `status.role` is `controller`, `salsa-lease` says
`person`, and the agent's calls are refused: the model is told that a person took control. After the
hand-back it looks at the desktop again and goes on. The audit log's `session.lease` entry names
your principal and, as `user`, the name in the view's ticket.

When the connection drops, a `resume` request comes to your backend as it does for any view. Name
`control` in its ticket too, as the example's `resume` branch does ([A session](#a-session)), and
the view takes its place back, with the desktop if it had it.

With `<salsa-agent>`, the panel has the buttons: give it `source.lease` for **Pause** and **Hand
back**, and `takeOver` for **Take over**. `web/examples/plain/elements.js` does both.

Two things a view from your page doesn't do. A view with `control` is no proof to Salsa that a
person watches, so a policy rule with `@require_observer` still asks for someone in Salsa's own
page. And an agent's terminal job isn't watched from your page: take it over in Salsa.

## Following what happens: the events stream

A backend that keeps its own records (who is connected, which runs wait for someone) follows the
principal's events rather than asking about each session and run: `embed_events`
(`GET /api/v1/embed/events?after=N&wait_ms=M`, `api.embed_events(after=…, wait_ms=…)` in the
Python SDK), a long poll as `run_events` is. Each answer is `{events, after, missed}`: the events
after `after`, oldest first, or none once `wait_ms` (up to 25,000) passed with none; ask again with
its `after`. The principal reads only its own, and only a principal `[embed] principals` names may
follow them (else `not_found`). Each event has `seq`, `at` and `type`:

| `type` | When | What it carries |
|---|---|---|
| `session.started`, `session.ended` | a session of the principal's, or of one of its runs, starts or ends | its `session` id (the audit log's and the recording's), `kind` (`terminal` or `desktop` for an embed session, `agent` for an agent's), `target`, an embed session's `user`, an agent session's `handle` (what a `{view}` ticket names), its `run`, and an end's `reason` |
| `confirmation.pending` | an action of one of its runs, or a call of the principal's own, is held for the principal's confirmation | the `approval` that `run_decide` decides, its `run`, `target`, `action`, `command` (its first 2,000 characters) and `expires_at`. When `cut` is true, the action does more than the event says: read all of it with `run_confirmation` before a person confirms it |
| `run.needs_person` | one of its runs begins to need a person | its `run`, `target` and `need` (`reply`, `confirm`, `approver` or `request`), a held action's `approval`, and for a `request` the session's `handle`, which your user can [take over](#taking-it-over). A run that asks again for the same thing after nobody came in time doesn't say so again |
| `run.state` | a run of the principal's changes state | each state in order: `starting`, `running`, `waiting` for a confirmation, … to `done`, `failed`, `stopped`, `budget` or `killed`. `unfinished: true` beside `done` means the run's last change failed, though its agent says it is done; the run's `failed_step` has the step, with `unanswered: true` when it was never done because nobody confirmed it in time |
| `server.disk` | a node's disk is nearly full ([when it comes](operator-records.md#before-the-disk-is-full)) | only for a principal whose `[[webhook]]` has `server = true` |

**What Salsa keeps.** Each principal's newest 256 events, up to 1 MiB of them, in its store. On a
cluster every node writes there, so a backend whose requests reach different nodes follows one
stream, and an `after` that one node gave is good at any other.

**When `missed` is true,** some events after the `after` you asked with are gone: older than those
kept, or lost to a restart (of the server, or of one node of a cluster, which ends that node's
sessions and forgets the confirmations held there, with no event for either). Read the state
again, then go on from the answer's `after`. An `after` from before a restart is always `missed`,
and the answer has every event from the restart on.

**Who is connected.** The first answer (no `after`, or 0) and each that says `missed` also have
`sessions`: the principal's sessions open at that answer's `after`, each as its `session.started`
(otherwise `sessions` is null). A backend that keeps who is connected sets its record to that list,
then applies the events after it. For runs and what they wait for, read `run_list` (a run `waiting`
has its confirmation in `run_events`).

**Being called instead.** A backend that would rather not poll names an address in Salsa's config,
which gets a signed request when a run needs a person and when one ended:
[`[[webhook]]`](agents.md#being-told-when-a-run-needs-a-person-or-ended).

## Salsa's lists and agent, as elements

The sections above draw each list, and the agent's form and steps, with the host's own markup.
A host can instead take them from `@salsa/elements`, as Salsa's own app does:

| Element | What it draws |
|---|---|
| `<salsa-targets>` | the target picker, with its search |
| `<salsa-recordings>` | the recordings list |
| `<salsa-confirmations>` | the inbox: what waits for a decision or a reply |
| `<salsa-agent>` | the agent panel: a task, the run's steps, a held action's Confirm and Decline, and Stop |

Each is fed by functions the host gives it, which call its backend, so the backend stays the only
caller of Salsa's API and decides what the page may see. The plain example's second page,
`http://localhost:8453/elements` (`elements.html` and `elements.js`), does everything the first
does with them, on the same backend.
[The package's README](../../web/packages/elements/README.md#the-lists-and-the-agent) lists every
member, event and test id.

**The picker** asks its `source` at each change of its search, and its `salsa-open` event says
which target the person chose:

<!-- snippet: web/examples/plain/elements.js -->
```js
const targets = byId('els-targets');
targets.source = ({ q }, signal) =>
  backend(`/api/targets${q === '' ? '' : `?q=${encodeURIComponent(q)}`}`, undefined, signal).then(({ items }) => ({ items, next_cursor: null }));
targets.addEventListener('salsa-open', ({ detail: { target } }) => {
```

**The recordings list** plays a recording in the `<salsa-player>` its `player` attribute names
(`<salsa-recordings player="els-player">`), whose `source` reads the bytes through the backend
(the other way [Recordings](#recordings) names):

<!-- snippet: web/examples/plain/elements.js -->
```js
const recordings = byId('els-recordings');
recordings.source = (_, signal) => backend('/api/recordings', undefined, signal).then(({ items }) => ({ items, next_cursor: null }));
byId('els-recordings-refresh').addEventListener('click', () => recordings.refresh());
```

**The inbox** lists what the principal's runs wait for. `approval_list` is a person's, so the
backend makes the list from `run_list` (each run `waiting`) and `run_confirmation`, which has all
that the held action does. An item that has only a part of it says `cut: true`, and then has
Decline and no Confirm. The inbox's `decide` is `run_decide`; it reads the source again every
`interval` seconds (`<salsa-confirmations interval="2">`). As Salsa's own Inbox does, it also lists
the runs that wait for the person's words: a run that asks (`asking`, with what its model said) and
one that sleeps in a wait for a change (`sleeping`, with what it waits for and until when). Such an
item has a `kind`, and in place of Confirm and Decline a button (Reply, or Open) that calls the
host's `open`, which shows the run where the person answers it:

<!-- snippet: web/examples/plain/elements.js -->
```js
const confirmations = byId('els-confirmations');
confirmations.source = (signal) => backend('/api/confirmations', undefined, signal);
confirmations.decide = (c, decision) => backend(`/api/runs/${encodeURIComponent(c.run)}/confirmations/${encodeURIComponent(c.id)}`, { decision });
```

The example's `open` follows the run in its `<salsa-agent>` (`agent.run = item.run`) and puts the
focus where the person acts on it (`agent.focusRun()`). The item stays listed until the run no
longer waits.

**The agent panel** takes the backend's run routes as its `source`. It directs one run at a time,
follows it from its first event, tries a read again when its error is `retryable` (the backend
restarting, a 5xx, a 429), as [Directing an agent](#directing-an-agent) does by hand, and says
each change of its run in a `salsa-run` event, with which the page keeps the run's id across a
reload (`agent.run = id` follows it again):

<!-- snippet: web/examples/plain/elements.js -->
```js
agent.source = {
  providers: (signal) => backend('/api/providers', undefined, signal),
  start: (request) => backend('/api/runs', request),
  events: (id, after, signal) => backend(`${run(id)}/events${after === null ? '' : `?after=${after}`}`, undefined, signal),
  stop: (id) => backend(`${run(id)}/stop`, {}),
  decide: (id, approval, decision) => backend(`${run(id)}/confirmations/${encodeURIComponent(approval)}`, { decision }),
  confirmation: (id, approval) => backend(`${run(id)}/confirmations/${encodeURIComponent(approval)}`).then(({ text }) => text),
  message: (id, text) => backend(`${run(id)}/messages`, { text }),
  wake: (id) => backend(`${run(id)}/wake`, {}),
};
```

The first five are the least a source has. The others each add something to the panel:

- **`confirmation`** has the panel show a held action whole when the run's event doesn't, and
  Confirm with it: without it such an action can only be declined there.
- **`message`** gives the panel its message box. A run whose model answers in words (a question,
  or what it needs from the person) waits for the person's reply (its state is `asking`). The box
  sends the person's words to the backend, which says them to the run (`run_message`): the reply
  to a run that asks, or a word that its next turn reads. Without `message`, the person can't
  answer, and the run waits until it is stopped.
- **`wake`** gives it Wake. A run that waits for a change sleeps (`sleeping`) until the change
  comes or someone wakes it, which makes it look now (`run_wake`).

The backend checks first that the run is one of the principal's on a target it offers, as for
Stop:

<!-- snippet: web/examples/plain/serve.py -->
```python
        text = request.get("text") if isinstance(request, dict) else None
        if not isinstance(text, str):
            return 400, error("invalid_request", "the body is {text}")
        status, found = self.run_offered(id)
        if status != 200:
            return status, found
        return self.call(lambda api: api.run_message(id, {"text": text}))
```

The panel does more when the host gives it what each needs:

| The host gives | The panel gains |
|---|---|
| `source.lease` (`agent_session_lease`, which the backend calls for its runs' sessions) | Pause and Hand back for who acts on its session |
| `takeOver`, a function of the page's that shows the session and takes it over there, with the tickets [Taking it over](#taking-it-over) describes | Take over |
| `link` | a link that watches the run's session |
| `moment` | each step's time, with a link to that moment |
| `source.skills` (the backend's `skill_list`) | a choice of the person's skills over the task box, with the chosen one's inputs; `start` then gets `skill` and `inputs`, `run_create`'s |
| `source.askAgain` (`run_ask_again`) | Ask again, on an action nobody confirmed in time |
| `source.transcribe` (`speech_transcribe`), while the providers' list says `speech` | a microphone beside the task and the message box |

Its `salsa-events` event says each read's new events, and its `watch` what a person watches of the
run now: the session to `join()` in a `<salsa-desktop>`, as [Watching the run](#watching-the-run)
does by hand.

The elements' words are English by default; each is a member of their `messages`, which a host
sets to say them in its own words or language. Their look is the page's own font and text colour,
and Salsa's design tokens for the rest ([Theming](#theming)).

## A React application

The React example (`web/examples/react/`) does the same from a React application. There is no
React wrapper package and none is needed: React renders the custom elements as it renders any
tag. The example's React is its own, pinned in its own `package.json`, and Vite bundles it with
the two packages:

<!-- snippet: web/examples/react/package.json -->
```json
"dependencies": {
  "react": "19.3.1",
  "react-dom": "19.3.1"
},
```

The application imports `@salsa/elements` and `@salsa/client` by name. A project that installed
the packages needs nothing more. The example, which lives in Salsa's repository, maps the names
to the files the repository's own build makes (`npm --prefix web run build`):

<!-- snippet: web/examples/react/vite.config.js -->
```js
resolve: {
  alias: {
    '@salsa/client': path.join(packages, 'client/dist/salsa-client.js'),
    '@salsa/elements': path.join(packages, 'elements/dist/salsa-elements.js'),
  },
},
```

Its backend is the plain example's, serving the React build in place of the plain page:
`npm --prefix web/examples/react ci && npm --prefix web/examples/react run build`, then `serve.py`
as above with `--page web/examples/react/dist`. The routes, the rules and the calls to Salsa are the
same, so the page's `tickets` and `backend` are the plain example's too.

The host reaches each element through a ref: it sets the properties that aren't strings (the
ticket source) and listens to the elements' events there:

<!-- snippet: web/examples/react/src/main.jsx -->
```jsx
useEffect(() => {
  const element = ref.current;
  element.tickets = tickets;
  const show = () => setStatus(`${element.status.status}${element.status.error === null ? '' : ` ${element.status.error}`}`);
  element.addEventListener('salsa-status', show);
  return () => element.removeEventListener('salsa-status', show);
}, []);
```

<!-- snippet: web/examples/react/src/main.jsx -->
```jsx
<Element ref={ref} data-testid={`host-${kind}`} assets={ASSETS} />
```

Opening a target is a change of state, which an effect turns into the element's `connect()`:

<!-- snippet: web/examples/react/src/main.jsx -->
```jsx
useEffect(() => {
  if (opened === null) return;
  const element = ref.current;
  if (!['idle', 'closed', 'error'].includes(element.status.status)) element.close();
  element.target = opened.name;
  if (kind === 'desktop') element.protocol = opened.protocol;
  element.connect();
  element.focus();
}, [opened]);
```

![The React example's terminal, open on dev-ssh, with the command typed in it](images/embedding-react-terminal.png)

`<salsa-player>` is the same: its `source` is set in an effect, and Play sets `recording` and
`kind`, then `load()` and `play()`. The agent's run is directed as the plain page directs it, one
at a time, followed through the backend, with what the plain page writes into the document kept in
React's state instead: the steps, the state line, and Confirm and Decline while the run waits.

<!-- snippet: web/examples/react/src/main.jsx -->
```jsx
const held = run !== null && run.state === 'waiting' && run.waiting !== null && run.waiting !== decided;
```

A run's desktop is watched as the plain page watches it ([Watching the run](#watching-the-run)):
the run's `session` event is a change of state, and an effect of the watch's own turns each new
handle into the element's `join()`:

<!-- snippet: web/examples/react/src/main.jsx -->
```jsx
useEffect(() => {
  const element = ref.current;
  if (!['idle', 'closed', 'error'].includes(element.status.status)) element.close();
  setLease(null);
  if (handle !== null) element.join(handle);
}, [handle]);
```

Its `salsa-lease` listener, set in the first effect as the status one is, keeps who acts in React's
state.

## A site that frames Salsa

A host that would rather keep Salsa's code out of its pages shows Salsa's own page in a frame: the
**iframe page**, `SALSA/embed/frame`. It is one element filling the frame, a terminal, a desktop
or a player, which the host's page drives by `postMessage`. The iframe example
(`web/examples/iframe/`) is such a site: its pages are made on its server, its script is a page of
plain JavaScript of its own, and its backend is the plain example's `Host`.

![The iframe example: its own lists beside Salsa's iframe page, a terminal open on dev-ssh](images/embedding-iframe.png)

**Who may frame it.** The iframe page's `Content-Security-Policy` names the origins
`[embed] origins` lists in `frame-ancestors`, so a browser shows it only in a page of one of them;
every other page of Salsa's says `frame-ancestors 'none'`, and so does the iframe page without
`[embed]`. The site's page lets itself frame Salsa's origin, and connect only to its own:

<!-- snippet: web/examples/iframe/serve.py -->
```python
return (
    "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; "
    f"frame-src {salsa}; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"
)
```

<!-- snippet: web/examples/iframe/serve.py -->
```python
<iframe data-testid="site-frame" title="Salsa" src="{esc(self.salsa)}/embed/frame"></iframe>
```

### The messages

Each is an object with a `type`. The host posts to the frame, always with Salsa's origin as the
target origin:

| `type` | The rest | What the frame does |
|---|---|---|
| `salsa:hello` | | answers `salsa:ready`: a host that begins to listen after the frame's own `salsa:ready` learns it listens |
| `salsa:open` | `target`, `kind` (the target's: `ssh`, `vnc` or `rdp`) | opens the target in a terminal or a desktop, in place of what it showed |
| `salsa:play` | `recording`, `kind` (`terminal`, `desktop` or `agent`) | plays the recording |
| `salsa:watch` | `session` (the handle a run's `session` event names) | watches the run's desktop: a desktop that joins the session as a live view, in place of what it showed (nothing changes if it already watches that session) |
| `salsa:close` | | closes what it shows, and reports it `closed` |
| `salsa:theme` | `properties`, `{"--salsa-NAME": value}` (those [Theming](#theming) lists; any other entry is ignored by itself, and named in a warning in the frame's console) | takes the host's colours, in place of the last it sent, at once: the box's, and an open terminal's or a recording's |
| `salsa:ticket` | `id`, and `ticket` (Salsa's answer to `embed_ticket`) or `error` (`{code, message}`) | answers its ticket request `id` |
| `salsa:bytes` | `id`, `status`, `body` (an `ArrayBuffer`, or null), `contentType` | answers its request `id` for a recording's bytes |

The frame takes a message only from its parent window, and answers the origin it came from:

| `type` | The rest | When |
|---|---|---|
| `salsa:ready` | | once it listens (to any origin: it says nothing more), and in answer to each `salsa:hello` |
| `salsa:ticket-request` | `id`, `request` (the session's `TicketRequest`) | at a session's open, and at each resume after a drop |
| `salsa:bytes-request` | `id`, `recording`, `format` (`records` or `cast`), `fromMs` | when the player reads the recording |
| `salsa:status` | `element` (`terminal`, `desktop` or `player`), `status`, `session` (a player's: the recording), `error`, `path` (`direct` or `fallback` when the ticket named the session's node's own URL, else null) | at each change of the element's state, and with `status` `closed` when the frame stops showing it (`salsa:close`, or an open, a play or a watch in its place) |
| `salsa:lease` | `session`, `state` (`agent`, `paused` or `person`), `request` (the agent's open request for a person, `{kind, reason}`, or null) | at a watched session's first lease and at each change: the element's `salsa-lease` |

**What the frame shows by itself.** Over a session that isn't open the frame has one line in its
middle, so a person who looks at the frame alone knows where they are: **Connecting…** until the
session opens, **Reconnecting…** after a drop, **This session ended.** with a **Reopen**
button once it has, and **Couldn't connect:** with why and **Try again** when it never opened. A
watched run's desktop ends with its run, so its line has no button. The line is on a card of its
own colours (light or dark as the browser is), over the box's colour, and the host hears each
state as before (`salsa:status`): its page can say more around the frame, and `salsa:close` or a
new `salsa:open` takes the line away.

The frame never calls Salsa's API and holds no credential: the host passes each request on to its
backend, which asks Salsa as for the plain page (its `POST /tickets` asks `embed_ticket`, and its
recordings' routes `recording_records` or `recording_cast`), and the frame connects to Salsa's
`/swp/embed`, which takes only embed tickets. The site's script does nothing else:

<!-- snippet: web/examples/iframe/site.js -->
```js
window.addEventListener('message', async (event) => {
  // Only the frame, on Salsa's origin.
  if (event.source !== frame.contentWindow || event.origin !== salsa) return;
  const m = event.data;
  if (m?.type === 'salsa:ready') {
    ready();
  } else if (m?.type === 'salsa:ticket-request') {
    tell({ type: 'salsa:ticket', id: m.id, ...(await ticket(m.request)) });
  } else if (m?.type === 'salsa:bytes-request') {
    const answer = await bytes(m);
    tell({ type: 'salsa:bytes', id: m.id, ...answer }, answer.body === null ? [] : [answer.body]);
  } else if (m?.type === 'salsa:status') {
    const status = byId('site-frame-status');
    status.textContent = `${m.element} ${m.status}${m.error ? ` ${m.error}` : ''}`;
    status.dataset.session = m.session ?? '';
    // A watch that ended, or that something else replaced, says nothing of who acts.
    if (['closed', 'error'].includes(m.status)) showLease(null);
  } else if (m?.type === 'salsa:lease' && m.session === watching) {
    showLease(m.state);
  }
});
```

**Wait for `salsa:ready`.** The host may post only once the frame listens, and the frame's own
`salsa:ready` goes once, as its script runs: that can be before the host's script listens (a
deferred script, after a reload that took the frame's page from the browser's cache). So once its
listener is in place the host asks, and takes the first `salsa:ready` it hears. A `salsa:hello`
posted before the frame's page is there is lost, and that page's own `salsa:ready` comes after it:

<!-- snippet: web/examples/iframe/site.js -->
```js
frame.contentWindow.postMessage({ type: 'salsa:hello' }, salsa);
```

The site's colours go to the frame first, which keeps them for each element it shows:

<!-- snippet: web/examples/iframe/site.js -->
```js
tell({
  type: 'salsa:theme',
  properties: {
    '--salsa-background': '#f3ebdd',
    '--salsa-terminal-background': '#fffaf0',
    '--salsa-terminal-foreground': '#2b2118',
    '--salsa-terminal-cursor': '#8a5a2b',
    '--salsa-terminal-red': '#a8322d',
    '--salsa-terminal-green': '#4d7a2a',
    '--salsa-terminal-yellow': '#8a6a10',
    '--salsa-terminal-blue': '#2d5f8a',
    '--salsa-terminal-white': '#6b5d4f',
    '--salsa-terminal-bright-white': '#2b2118',
  },
});
```

Its lists are made on the server from the backend's answers, and each Open and Play button tells
the frame what to show:

<!-- snippet: web/examples/iframe/site.js -->
```js
for (const button of document.querySelectorAll('[data-open]')) {
  button.addEventListener('click', () => tell({ type: 'salsa:open', target: button.dataset.open, kind: button.dataset.kind }));
}
```

### An agent, and watching it

The site directs a run with forms of its own, which its server answers by calling Salsa
(`run_create`, `run_decide`, `run_message`, `run_wake`) and sending the browser back to the page.
The page shows the run's steps as its server read them (`run_events`), and its script follows the
rest through the backend's long poll. While the run holds an action, the page has all of it
(`run_confirmation`) above Confirm and Decline, which post the decision for the action shown:

<!-- snippet: web/examples/iframe/serve.py -->
```python
def decide(self, id: str, form: dict[str, str]) -> None:
    """Decides the held action that the form showed, whatever the run waits for by now."""
    if ID.match(form.get("approval", "")):
        self.host.run_decide(id, form["approval"], {"decision": form.get("decision")})
```

A run on a desktop opens its session first, and its `session` event names the session's handle.
The site's script tells the frame to watch it, beside the run's steps:

<!-- snippet: web/examples/iframe/site.js -->
```js
function watchRun(handle) {
  watching = handle;
  tell({ type: 'salsa:watch', session: handle });
}
```

The frame's desktop joins the session, and asks for a `join` ticket, which the site passes on to its
backend like any other: the plain example's `Host` turns it into a view ticket for one of its
runs' sessions, as for the plain page ([Watching the run](#watching-the-run)). The view sees the
desktop and never acts on it, and ends with the run. The frame passes on who acts on it
(`salsa:lease`), which the site's listener above shows under the run's state, until the frame says
the watch closed.

## Theming

The session elements (`<salsa-terminal>`, `<salsa-desktop>`, `<salsa-player>`) draw no text and no
controls of their own, so a host's theme is little: the colour around the picture, and a
terminal's colours. A host sets them as CSS custom properties on the element or on anything above
it, since they inherit into the elements' shadow roots, and styles the drawing surface itself with
`::part(screen)`. These are all the properties a session element reads (`PROPERTIES`, exported by
`@salsa/elements`, names the same):

| Property | Read by | Salsa's | What it colours |
|---|---|---|---|
| `--salsa-background` | all three | `#1a1b26` | the box around the picture: what shows where the picture doesn't fill the element (a desktop smaller than the element stands in its middle) |
| `--salsa-agent-mark` | desktop, player | `#7c3aed` | an agent's marks over a watched desktop (`annotate`): their outline and their "Agent" badge, behind white text |
| `--salsa-terminal-foreground` | terminal, player | `#d4d4d4` | text in the default colour |
| `--salsa-terminal-background` | terminal, player | `#1e1e1e` | the default background, and the terminal's box behind its cells |
| `--salsa-terminal-cursor` | terminal, player | `#ffffff` | the cursor |
| `--salsa-terminal-black` | terminal, player | `#000000` | colour 0 of the palette (black) |
| `--salsa-terminal-red` | terminal, player | `#cd3131` | colour 1 of the palette (red) |
| `--salsa-terminal-green` | terminal, player | `#0dbc79` | colour 2 of the palette (green) |
| `--salsa-terminal-yellow` | terminal, player | `#e5e510` | colour 3 of the palette (yellow) |
| `--salsa-terminal-blue` | terminal, player | `#2472c8` | colour 4 of the palette (blue) |
| `--salsa-terminal-magenta` | terminal, player | `#bc3fbc` | colour 5 of the palette (magenta) |
| `--salsa-terminal-cyan` | terminal, player | `#11a8cd` | colour 6 of the palette (cyan) |
| `--salsa-terminal-white` | terminal, player | `#e5e5e5` | colour 7 of the palette (white) |
| `--salsa-terminal-bright-black` | terminal, player | `#666666` | colour 8 of the palette (bright black) |
| `--salsa-terminal-bright-red` | terminal, player | `#f14c4c` | colour 9 of the palette (bright red) |
| `--salsa-terminal-bright-green` | terminal, player | `#23d18b` | colour 10 of the palette (bright green) |
| `--salsa-terminal-bright-yellow` | terminal, player | `#f5f543` | colour 11 of the palette (bright yellow) |
| `--salsa-terminal-bright-blue` | terminal, player | `#3b8eea` | colour 12 of the palette (bright blue) |
| `--salsa-terminal-bright-magenta` | terminal, player | `#d670d6` | colour 13 of the palette (bright magenta) |
| `--salsa-terminal-bright-cyan` | terminal, player | `#29b8db` | colour 14 of the palette (bright cyan) |
| `--salsa-terminal-bright-white` | terminal, player | `#ffffff` | colour 15 of the palette (bright white) |

Each value is a CSS colour in any syntax the browser takes (`#0d1117`, `rebeccapurple`, `rgb(…)`,
`oklch(…)`, `lab(…)`, `color(display-p3 …)`, `color-mix(…)`, or a `var()` of the host's own
tokens), which the terminal draws in sRGB. `currentcolor` is the element's own text colour, and
`light-dark(…)` takes the side of the element's `color-scheme`. One that isn't an opaque colour is
Salsa's, and a warning in the console names it. A terminal reads its colours when its session
is made (`connect()`, `join()`), and a player when it loads a terminal's or an agent's recording.

**Changing the theme while a terminal is open.** A host that switches (between light and dark, by
a class on its root, say) calls `refreshTheme()` on each `<salsa-terminal>` and `<salsa-player>`
after it, and the terminal redraws what it shows, and its scrollback, in the new colours, as does a
player's recording. The elements call it themselves when the person's colour scheme changes
(`prefers-color-scheme`), so a theme written with `light-dark(…)` or a media query needs nothing
more. The box's colour, plain CSS, changes at once by itself.

The gateway answers a program's colour queries (OSC 4, 10, 11 and 12, and whether the scheme is
dark or light) from the same colours, so a program in the terminal sees the host's theme too. A
desktop shows the remote machine's own pixels: only its box takes the theme.

**Padding.** A terminal's text starts at its element's edges, unless the host gives it room. The
room is the element's, in the terminal's background (Salsa's own app sets `var(--salsa-space-3)`,
12 px):

| Property | Read by | Salsa's | What it sets |
|---|---|---|---|
| `--salsa-terminal-padding` | terminal, player | `0` | the room between a terminal's text and the element's edges, on every side (any CSS length, or one per side as `padding` takes): the terminal's columns and rows fit the space inside it, and a player's terminal recording has it around it |

The plain example sets its terminal's colours on its page's body, so that every element takes
them:

<!-- snippet: web/examples/plain/host.css -->
```css
body {
  --salsa-terminal-background: #0d1117;
  --salsa-terminal-foreground: #e6edf3;
  --salsa-terminal-cursor: #2f81f7;
  --salsa-terminal-red: #ff7b72;
  --salsa-terminal-green: #3fb950;
  --salsa-terminal-yellow: #d29922;
  --salsa-terminal-blue: #58a6ff;
}
```

The React example does the same in its style sheet, and the iframe example, which can't style
Salsa's page, sends its colours to the frame (`salsa:theme`, [A site that frames
Salsa](#a-site-that-frames-salsa)).

### The lists and the agent

The lists and the agent ([Salsa's lists and agent, as
elements](#salsas-lists-and-agent-as-elements)) have text and controls of their own. Their text
takes the page's own font and colour, and the rest reads Salsa's design tokens, each with the value
of Salsa's light theme when the host sets none. Their look is Salsa's own: buttons, cards and
tables on a raised surface, fields on a sunken one, and light lines between rows.

| Property | Read by | Salsa's | What it colours |
|---|---|---|---|
| `--salsa-color-surface` | lists, agent | `#ffffff` | the raised surface: a button, a target, an inbox item, a table |
| `--salsa-color-sunken` | lists, agent | `#f0f0f2` | the sunken surface: a field's background, a table's head, a button under the pointer |
| `--salsa-color-bg` | lists, agent | `#f7f7f8` | what `--salsa-color-sunken` colours, for a host that sets this one and not that |
| `--salsa-color-border` | lists, agent | `#85858f` | a button's and a field's border |
| `--salsa-color-border-subtle` | lists, agent | `#e2e2e6` | the lines between a table's rows, and around a target, an inbox item and a table |
| `--salsa-color-text` | lists, agent | `#18181b` | a button's and a field's text |
| `--salsa-color-text-muted` | lists, agent | `#5d5d68` | counts, a target's kind, hints |
| `--salsa-color-accent` | lists, agent | `#b23c0b` | links, a target's border on hover, a primary button (Confirm, Start, New task) |
| `--salsa-color-accent-text` | lists, agent | `#ffffff` | a primary button's text |
| `--salsa-color-accent-subtle` | agent | `#fbe9e0` | behind the person's own words in the agent's conversation |
| `--salsa-color-danger` | lists, agent | `#b91c1c` | an error's border and words; Stop; a failed run's state and a failed step |
| `--salsa-color-danger-text` | no element | `#ffffff` | text on `--salsa-color-danger`, as Salsa's app has on its own danger buttons: it is among `TOKENS`, and the elements' Stop is in `--salsa-color-danger` itself |
| `--salsa-color-danger-subtle` | agent | `#fde8e8` | behind a failed run's state |
| `--salsa-color-success` | recordings | `#126b34` | a complete recording's state. A finished run's has the neutral colours: Done is what its agent says, which Salsa doesn't check |
| `--salsa-color-success-subtle` | recordings | `#dff5e6` | behind it |
| `--salsa-color-warning` | recordings, agent | `#9a5b00` | an incomplete recording's state; the state of a run that waits for the person, or that ended Unfinished (its agent says it is done, and its last change failed); the border of an action held for them and of the agent's request for them |
| `--salsa-color-warning-subtle` | recordings, agent | `#fdf0cf` | behind each of those |
| `--salsa-color-info` | recordings, agent | `#1d4ed8` | a live recording's state, a run's at work |
| `--salsa-color-info-subtle` | recordings, agent | `#e2ebfd` | behind it |
| `--salsa-color-focus` | lists, agent | `#1d4ed8` | the focus ring |
| `--salsa-font-family-mono` | inbox, agent | `ui-monospace, monospace` | an action's detail (a command) |
| `--salsa-font-size-1` | lists, agent | `0.8125rem` | small text |
| `--salsa-space-1` | lists, agent | `0.25rem` | the smallest gaps |
| `--salsa-space-2` | lists, agent | `0.5rem` | small gaps and padding |
| `--salsa-space-3` | lists, agent | `0.75rem` | gaps between pieces |
| `--salsa-space-4` | lists, agent | `1rem` | padding in boxes |
| `--salsa-radius` | lists, agent | `0.375rem` | corners |
| `--salsa-radius-lg` | agent | `0.5rem` | a message's corners, and a held action's card's |

Their pieces are named by `part` (`salsa-targets::part(target)`, `salsa-agent::part(steps)`…), for
what the tokens don't reach. The recordings list's table names its `caption`, its `head` and each `row`: a
page that already says "Recordings" over it can hide the caption, and a narrow one can lay a row
out as a few short lines.

## Installing the packages

| Package | For | File |
|---|---|---|
| `@salsa/client` | the page: the sessions, the player, the workers and WebAssembly they load | `salsa-client-VERSION.tgz` |
| `@salsa/elements` | the page: the custom elements, on `@salsa/client` | `salsa-elements-VERSION.tgz` |
| `@salsa/api` | a backend on Node: a typed method for every operation of the API | `salsa-api-VERSION.tgz` |
| `@salsa/sdk` | a backend on Node: `@salsa/api` signed in from an agent file, `ticket`, runs, MCP | `salsa-sdk-VERSION.tgz` |
| `salsa-sdk` | a backend in Python ([its README](../../sdk/python/README.md)) | `salsa_sdk-VERSION-py3-none-any.whl` |

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

**They aren't on npm or PyPI.** Today you build them from Salsa's repository: `nix develop -c just
packages` writes all five files into `target/packages/`, and a project installs them by their
paths, as it installs any package. A release of Salsa carries the same five files, with a
`SHA256SUMS` of their digests, on
[its releases page](https://github.com/merameclabs/salsa/releases): once one is published, install
them by their URLs there instead.

**The page's two.** Install both, from the same build: `npm install ./salsa-client-0.2.0.tgz
./salsa-elements-0.2.0.tgz`. `@salsa/elements` depends on `@salsa/client` at exactly its own
version, and neither depends on anything else, so nothing is fetched: what `@salsa/client` uses of
others' work (ghostty-web and fzstd) is inside its files. Each tarball has:

- **`dist/`:** the modules its `exports` name (`@salsa/client`; `@salsa/elements` and
  `@salsa/elements/lists`), and for `@salsa/client` the workers and the WebAssembly its sessions
  load. A bundler takes the modules by name. The workers and the WebAssembly aren't bundled: copy
  `node_modules/@salsa/client/dist/*.js` and `*.wasm` to a directory your own origin serves, and
  give that directory to the elements as `assets` ([A session](#a-session)). A page with no
  bundler names the files in an import map, as the quick start does.
- **Its types,** `dist/types/`: TypeScript finds them through `exports`, and they stand on their
  own, so a project needn't set `skipLibCheck`.
- **`README.md`,** the package's reference.
- **`LICENSE.md`,** Salsa's licence, and **`THIRD-PARTY-NOTICES.md`,** the licences of what the
  files carry of others' work, each in full: in `@salsa/client`, ghostty-web's and fzstd's (MIT),
  Ghostty's (MIT, in `ghostty-vt.wasm`, with Zig's standard library and the Unicode data of its
  tables) and those of the Rust crates linked into the codecs' WebAssembly
  (`salsa_codecs_bg.wasm`); in `@salsa/elements`, Lucide's icons' (ISC).

**A backend on Node** (24 or later) installs `@salsa/sdk` with `@salsa/api`, as the quick start
does: the SDK reads the agent file, gets the principal's token, signs each request, and gives you
`@salsa/api`'s `Api` signed in ([its README](../../web/packages/sdk/README.md)).

**`@salsa/api` alone** is for a backend that does the signing itself: `npm install
./salsa-api-VERSION.tgz`. It is one ES module, `dist/salsa-api.js`, which imports nothing, with
its types in `dist/types/`: a method for every operation of the API, an interface for every
schema, and `ApiError` for a refusal ([its README](../../web/packages/api/README.md)). Its
version is the API's own (`info.version`): `@salsa/api` X.Y.Z is the API X.Y.Z. The backend gives
`createApi` the API's URL and a `fetch` that adds the principal's DPoP headers to each request,
`Authorization: DPoP TOKEN` and a fresh proof:

<!-- snippet: checks/embed/packages/backend.ts -->
```ts
/** A `fetch` that sends each request with the principal's token and a fresh proof, through `send`. */
export function dpopFetch(key: PrincipalKey, token: string, send: typeof fetch = fetch): typeof fetch {
  return (input, init) => {
    const url = input instanceof Request ? input.url : String(input);
    const headers = new Headers(init?.headers);
    headers.set('Authorization', `DPoP ${token}`);
    headers.set('DPoP', proof(key, init?.method ?? 'GET', url, token));
    return send(input, { ...init, headers });
  };
}

/** Salsa's API at `url` (`https://salsa.example.com/api/v1`), as the principal. */
export function salsa(url: string, key: PrincipalKey, token: string, send?: typeof fetch): Api {
  return createApi({ baseUrl: url, fetch: dpopFetch(key, token, send) });
}
```

That file (`checks/embed/packages/backend.ts`) has the rest: the principal's key from its PEM
file, the proof signed with it (RFC 9449, ES256, with `ath`), and every page of the targets the
principal may use. `@salsa/api` doesn't fetch the access token for you: it comes from Salsa's
token endpoint, as the Python SDK gets it (`sdk/python/src/salsa_sdk/_http.py`).

## Versions and what stays stable

Two things have a version, each `MAJOR.MINOR.PATCH` as semantic versioning has it:

- **the page's packages:** one version for `@salsa/client` and `@salsa/elements`, in each one's
  `package.json` and in its tarball's name;
- **the API:** `info.version` of the contract, which a server answers at `/api/v1/openapi.json`.
  `@salsa/api`, which is generated from the contract, has the API's version: what this section
  says of the API holds for it.

The two SDKs (`@salsa/sdk` and the Python `salsa-sdk`) have the version of the Salsa release they
come with: install the one made with your server.

**What a version covers.** Of the packages: everything `@salsa/client`, `@salsa/elements` and
`@salsa/elements/lists` export, with the members of each class and interface, the elements' tags,
attributes and events, and the custom properties of [Theming](#theming). Of the API: every
operation, with its parameters, what its request takes, what its answers give, and the ways to
authenticate. Not covered: `@salsa/client/internal`, which is Salsa's own and isn't in the
tarballs; what a description says, in words; and how the elements look.

**What each number means:**

- **A new patch version** changes nothing of that: it fixes.
- **A new minor version** only adds: an export, a member, an event, an operation, an optional
  parameter or member of a request, a member or a value in an answer. So write a host to ignore
  what it doesn't know: a member of an answer it has no use for, a state or a kind it has never
  seen, an event it doesn't listen to.
- **A new major version** may take away or change what the one before had.
- **Before 1.0.0,** which is where both are today, a breaking change comes with a new minor
  version (0.2.0 to 0.3.0) and what is added with any new version, as npm's `^0.2.0` already
  reads them. So depend on one minor version's patches until you have read what the next changed.

**Deprecation,** from 1.0.0 on. Before something is taken away or changed, a release marks it
deprecated and says what to use instead: `@deprecated` on its declaration in the packages (an
editor strikes it through), `deprecated: true` in the contract. What is deprecated goes on working,
unchanged, in every release of that major version. A new major version removes only what a release
of the major version before had deprecated. So moving up within a major version never breaks a
host; and before moving to a new one, move to the last release of yours and replace what it marks.

**How it is held.** A check in Salsa's repository compares the packages' public declarations and
the API's contract with the last release on every change, and fails when a version doesn't fit
what changed. Where it can't tell a change that still fits a host from one that doesn't, it counts
the change as breaking. It reads declarations and the contract, so it doesn't see what they don't
say (an attribute's name, when an event fires, what an operation does): the packages' and the
API's own tests hold those.
