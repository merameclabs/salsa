# @salsa/sdk: Salsa from TypeScript

`@salsa/sdk` lets your own TypeScript or JavaScript on Node give a task to an agent that a
[Salsa](https://github.com/merameclabs/salsa) server runs on one of its computers, answer it, and
collect its result:

```ts
import { Salsa } from '@salsa/sdk';

using salsa = await Salsa.connect();
const run = await salsa.startRun('Which version of Firefox is installed here?', { target: 'desk-1' });
console.log(await run.result({ onQuestion: () => null }));
```

It also lets your code be the agent: run jobs and read and write files over Salsa's REST API, call
its MCP tools, and drive a desktop while the person who directs the agent watches it in Salsa's
page, confirms what is held for them, and can pause it, take over and hand it back. And it is what
a web application's backend uses to put a Salsa session in its own page (`salsa.ticket`). It is
the [Python SDK](../../../sdk/python/README.md) in TypeScript, without the vendors' computer-use
adapters: your loop calls the model, and the SDK does Salsa's part.

## Install

It is two tarballs, `@salsa/sdk` and the `@salsa/api` it depends on. **They aren't on npm.** Build
them from a clone of Salsa's repository, with `nix develop -c just packages`, which writes them into
`target/packages/`, and install them in your project by their paths (`npm install
PATH/salsa-api-*.tgz PATH/salsa-sdk-*.tgz`).

<!-- unpublished-note -->
> [!NOTE]
> Salsa's container image, release and packages are not published yet, so the commands here that
> pull `merameclabs/salsa`, download a release or install a published package don't work today.
> What works today is a build from source, in a clone of the repository:
> `nix develop -c just demo-local` runs Salsa on this machine with three targets, and
> `nix develop -c just release` builds the binary.

A release of Salsa carries the same two files. Once one is published, install the ones made with
your server from its page:

```sh
v=$(curl -s https://salsa.home.example:8443/version | jq -r .version)   # your server's: 0.2.0-dev.25
base=https://github.com/merameclabs/salsa/releases/download/v$v
npm install "$base/salsa-api-0.23.0.tgz" "$base/salsa-sdk-$v.tgz"
```

`@salsa/sdk` has its release's version, and the first line asks your server for its own, so the SDK is
the one made with it. Once the server is updated, the same lines move you to its new one. `@salsa/api`
has the API's version, 0.23.0 here: the release's page lists its files, and `SHA256SUMS` has their
digests. Install both from one release.

Your program needs `"type": "module"` in its `package.json` (`npm pkg set type=module`), as every
ES module does, and Node runs its TypeScript as it is: `node task.ts`.

`@salsa/sdk` depends on `@salsa/api` (the REST client, generated from Salsa's `api/openapi.json`)
at exactly the version built with it, and on nothing else. It needs Node 24 or later: it signs with
WebCrypto and speaks HTTPS with `node:https`. Each tarball's `dist/types/` has its declarations.

## The agent file

`Salsa.connect()` signs in as a principal named by an agent file, the way `salsa exec` does: JSON
with exactly `url` (`https://HOST[:PORT]`, or `http://` for a server on this machine), `principal`,
`key_file` (a P-256 PKCS#8 PEM key that only its owner can read, mode 0600) and an optional
`ca_file` (then the only certificates trusted). Relative paths are the file's.
It is found in this order:

1. the `agentFile` option;
2. `$SALSA_AGENT_FILE`;
3. `dev-agent.json` in the `stateDir` option;
4. `dev-agent.json` in `$SALSA_STATE_DIR`;
5. `dev-agent.json` in `$XDG_STATE_HOME/salsa`;
6. `dev-agent.json` in `~/.local/state/salsa`.

An admin makes one in the app: **Agents**, then **Add a service principal**, downloads the key and
its agent file. Give the principal a role that opens the target and, for `startRun`, one that may
use an LLM provider. (`docs/homelab.md`, step 7, does the same from a shell.) `salsa serve --dev`
writes `dev-agent.json`, the page's own dev agent, at each start. A missing or bad file rejects with `SalsaError` `agent_file`, naming the file
and the problem. `url` overrides the file's URL.

Every request carries an access token and a fresh DPoP proof (RFC 9449, ES256). Tokens are
renewed a minute before they expire, and the key is read again for each one, so a restarted
`--dev` server is no problem. The key is imported into WebCrypto unextractable; the key, the
tokens and the proofs never appear in an error or in what `util.inspect` shows.

## `Run`: a task for an agent

`salsa.startRun(task, { target })` gives a task to an agent on the server, which works whatever
becomes of your program. `target` is a target's name, or a list of them; `provider` names the LLM
provider when you may use more than one; `skill` and `inputs` run a skill. `salsa.run(id)` finds a
run again by its `run.id`.

- **`run.result({…})`** waits for the end and resolves to what the agent says it did.
  `onQuestion(text)` gives your reply when the agent speaks to you and waits, or null to take what
  it said as the result: a task it can answer in words alone ends so. `onConfirmation(text)` says
  whether an action the policy holds may run, once; `text` is all that it does. `onEvent(event)` hears each event. `timeoutMs`
  and `signal` limit the wait, not the run.
- **When it doesn't end in a result,** it rejects with `SalsaError`: `run_failed`, `run_stopped`,
  `run_budget` or `run_killed`, with why. With no handler for what the agent waits for, it rejects
  with `needs_reply` or `needs_decision`, with the words; after `timeoutMs`, `timeout`. The run
  goes on after these three: answer it, and call `result` again.
- **`run.events()`** yields each event (`kind`, `text`, `detail`) as it happens, until the end, for
  a `for await` loop of your own. `run.state`, `run.question` and `run.info` are the run as last
  read.
- **`run.reply(text)`** answers it, or directs it at any time; **`confirm(shown)`** and
  **`decline(shown)`** decide the held action you were shown, given its `confirmation` event or its
  id (`needs_decision`'s `data.waiting`), and never another one that waits by then; **`done()`** takes what it said as the result; **`stop()`** stops it;
  **`wake()`** ends its sleep.

- **`run.info.sessions`** lists each session it opened, with its `recording`, an id for
  `salsa.api.recordingGet`, `recordingCast` (a terminal's, as an asciicast) and `recordingRecords`.

A program that goes on with other work is told when a run needs a person, and when it ended, by a
request to an address of its own: `readWebhook(body, headers, secret)` checks that Salsa sent it
([how](../../../docs/guides/agents.md#being-told-when-a-run-needs-a-person-or-ended);
`examples/webhook.ts`).

A dropped connection, a restarting server or a rate limit is waited out, for up to five minutes.
`examples/task.ts` asks you the agent's questions on the terminal.

## `Salsa`

```ts
import { Salsa } from '@salsa/sdk';

const salsa = await Salsa.connect();
const opened = await salsa.api.sessionOpen({ target: 'dev-ssh', open_key: 'build' });
const job = await salsa.api.shellRun(opened.handle, { cmd: 'make test' });
console.log(job.status, job.head, salsa.lastResumed);
salsa.close();
```

- **`salsa.api`** is `@salsa/api`'s `Api`: a method per operation of the API, in camelCase
  (`sessionOpen`, `shellRun`, `fsRead`, `targetRegister`, …), typed by the contract's schemas (its
  README). **`salsa.lastResumed`** is true when the last REST answer carried
  `Salsa-Resumed: true`: the session had idled out and was reconnected, and this is the first
  success since. An MCP result says it as `resumed`.
- **`salsa.mcp`** calls Salsa's MCP tools: `await salsa.mcp.call('shell_run', {...})` resolves to
  a `ToolResult` (`structured`, `text`, `image`, `resumed`, `content`); `listTools()` lists them,
  `discover()` asks `server/discover`, and `callRaw()` gives the result as Salsa sent it.
- **`salsa.openDesktop(target, options)`** opens a desktop session (below).
- **`salsa.ticket(request, { user, targets })`** is the ticket a page of yours asks for, to show a
  session ([the embedder's guide](../../../docs/guides/embedding.md#quick-start)); `watch` and
  `takeOver` name the runs' sessions it may show, or take over too.
- **`salsa.httpSeconds`** is the time spent inside HTTP requests to the server.
- **`salsa.close()`** ends the connections it keeps open (`using salsa = await Salsa.connect()`
  does it at the block's end).

`Salsa.connect` also takes `timeoutMs` (each request's limit, a minute by default) and `fetch`
(what sends each request: tests pass a stand-in).

### Errors

Every failure is a `SalsaError` with `code`: the server's own (such as `policy_denied`), `protocol`
for a JSON-RPC error, `unreachable` for a server that can't be reached or doesn't answer within
`timeoutMs`, or `agent_file`. It has `detail`, `status`, `retryable`, `retryAfter` (seconds), `data`
(an MCP tool error's `structuredContent`) and `image` (its picture: a stale act's new screen). Its
`message` is `CODE: DETAIL`.

## `Desktop`

```ts
const desk = await salsa.openDesktop('dev-vnc', { image: { width: 1366, height: 768 } });
const shot = await desk.screenshot(); // .data, .mimeType, .width, .height, .cursor, .base64()
const outcome = await desk.act(
  [{ type: 'click', x: 683, y: 384 }, { type: 'type', text: 'hi' }],
  { callId: 'my-1' },
);
console.log(outcome.status); // ran | stale | lease_returned | stopped
await desk.close();
```

A `Desktop` speaks MCP, whose `act` has what an agent loop needs:

- **The step.** Each act carries the newest result's `step`. If the screen changed under it since
  the agent last looked, nothing runs: `status` is `stale`, with the new screen.
- **`callId`** lets an intentional repeat (`Tab`, `Tab`) through Salsa's de-duplication.
- **Confirmations.** An act Salsa's policy holds, or one carrying a model's safety checks
  (`modelSafety: [{id, code, message}]`), waits for a person: `onApproval(approval)` is called (by
  default, a line on stderr with the approval's URL), the person confirms or declines in the
  page's **Confirmations** box, and the same call is sent once more. Confirmed, it runs; declined,
  it rejects with `SalsaError` `policy_denied`. Only someone who can confirm for the principal can:
  `--dev`'s page confirms for its dev agent; a service principal's flagged acts wait for an
  approver (a person with an approver's or an admin's role), since it acts for no one.
- **The lease.** When the person pauses the session or takes it over (`paused`,
  `control_revoked`), `onLeaseWait(details)` is called once and the act waits, up to
  `leaseWaitMs` (an hour), until they hand it back. Nothing of the act ran; `status` is
  `lease_returned`, with the screen then and the person's `humanActivity`. The act isn't sent
  again: the screen changed, so the model looks again.
- **A stop part-way.** Where an act's window may have changed (after a click, a key or a wait),
  Salsa decides the rest again in the window then. When its policy holds or forbids the rest
  there, the act ends: `status` is `stopped`, `stopped` says why, `ranActions` counts the actions
  that ran, with the screen now. Send what didn't run again, and that act is held for a person (or
  refused) as any is.

`desk.actAll(actions, options)` splits a list longer than one act takes (32 actions, 25 s of
waits) into consecutive acts, `callId` suffixed `.0`, `.1`, …. Salsa releases what an act holds at
its end, so no act ends between a `key_down` or `down` and its release, nor inside a `type` it had
to cut; when what is held can't fit one act, it rejects with `invalid_request` and sends nothing.
The first act that doesn't run, or that Salsa stopped part-way, ends the list: its outcome's
`ranActions` (or the `SalsaError`'s) counts the actions that ran in full. `planActs(actions)`
shows the split without sending it. Coordinates are in the screenshots' pixels
(`space: 'image'`, the default), `norm1000` (0–999 on each axis), or the desktop's own pixels
(`space: 'screen'`).

A screenshot's `mimeType` is the image's media type: `image/png`, or `image/jpeg` when the PNG is
over the observation's `max_bytes` (a busy screen: photos, a video). Send it with the bytes when
you hand the picture to a model. `screenshot(region, { maxBytes })` caps an image yourself (16,384
to 3,145,728 bytes): a PNG over it comes as a JPEG, and one over it as a JPEG too rejects with
`protocol`.

## The example

`examples/desktop.ts` runs a job over REST and types into a desktop over MCP. With `just dev-ssh`
running (`SALSA_STATE_DIR` set to the state directory it prints), from the repository:

```sh
node web/packages/sdk/examples/desktop.ts
```

It prints what each step did: the job's `salsa-sdk-ts`, then the act on dev-vnc, which clicks into
its terminal (at 300,200 of the screenshot: `--click X,Y` moves it), types `echo salsa-sdk-ts` and
presses Return, so that the terminal shows `salsa-sdk-ts`. Watch it from the app's **Inbox**,
whose **Your agents' sessions** lists the dev agent's.

## Developing it

Its sources are `src/`: `auth.ts` (the agent file, the key, the JWTs), `transport.ts` (tokens,
proofs, the 401 renewal), `https.ts` (HTTPS with the agent file's `ca_file`), `mcp.ts`,
`desktop.ts`, `run.ts`, `ticket.ts`, `webhook.ts`, `errors.ts` and `index.ts`. The tests are `src/*.test.ts`, on a stand-in server
(`fake-salsa.ts`), in the web unit tests (`npm --prefix web test`). `npm --prefix web -w
@salsa/sdk run build` writes `dist/`, and `checks/sdk/gate.sh` holds the tests, the tarball and the
example to what this file says.
