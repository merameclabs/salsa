# @salsa/sdk: Salsa from TypeScript

`@salsa/sdk` lets your own TypeScript or JavaScript on Node use a Salsa server as an agent: run
jobs and read and write files over Salsa's REST API, call its MCP tools, and drive a desktop
while the person who directs the agent watches it in Salsa's page, confirms what is held for
them, and can pause it, take over and hand it back. It is the Python SDK (`sdk/python`) in
TypeScript, without the vendors' computer-use adapters: your loop calls the model, and the SDK
does Salsa's part.

## Install

From Salsa's repository (it isn't on npm): `just packages` writes `target/packages/`, and your
project installs two of its tarballs, from the same build:

```sh
npm install ./salsa-api-0.23.0.tgz ./salsa-sdk-0.1.0.tgz
```

`@salsa/sdk` depends on `@salsa/api` (the REST client, generated from Salsa's `api/openapi.json`)
at exactly the version built with it, and on nothing else. It needs Node 24 or later: it signs with
WebCrypto and speaks HTTPS with `node:https`. Each tarball's `dist/types/` has its declarations.

## The agent file

`Salsa.connect()` signs in as a principal named by an agent file, the way `salsa exec` does: JSON
with exactly `url` (`https://HOST:PORT`), `principal`, `key_file` (a P-256 PKCS#8 PEM key, mode
0600) and an optional `ca_file` (then the only certificates trusted). Relative paths are the file's.
It is found in this order:

1. the `agentFile` option;
2. `$SALSA_AGENT_FILE`;
3. `dev-agent.json` in the `stateDir` option;
4. `dev-agent.json` in `$SALSA_STATE_DIR`;
5. `dev-agent.json` in `$XDG_STATE_HOME/salsa`;
6. `dev-agent.json` in `~/.local/state/salsa`.

`salsa serve --dev` writes `dev-agent.json` (the page's own dev agent) at each start; in login
mode, a service principal's key comes from `salsa principal keygen`, it is registered with
`salsa principal add`, and you write its agent file (step 7, **Agents**, of "Setting it up" in
`docs/homelab.md`). A missing or bad file rejects with `SalsaError` `agent_file`, naming the file
and the problem. `url` overrides the file's URL.

Every request carries an access token and a fresh DPoP proof (RFC 9449, ES256). Tokens are
renewed a minute before they expire, and the key is read again for each one, so a restarted
`--dev` server is no problem. The key is imported into WebCrypto unextractable; the key, the
tokens and the proofs never appear in an error or in what `util.inspect` shows.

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
- **`salsa.httpSeconds`** is the time spent inside HTTP requests to the server.
- **`salsa.close()`** ends the connections it keeps open (`using salsa = await Salsa.connect()`
  does it at the block's end).

`Salsa.connect` also takes `timeoutMs` (each request's limit, a minute by default) and `fetch`
(what sends each request: tests pass a stand-in).

### Errors

- **REST's refusals** reject with `@salsa/api`'s `ApiError` (`status`, `code`, `detail`,
  `retryable`, `errors`), which `@salsa/sdk` exports too.
- **Everything else** rejects with `SalsaError`: an MCP tool error, a JSON-RPC error (`protocol`),
  the agent file's (`agent_file`), the token endpoint's (its own code, such as `invalid_client`), and
  the network's (`unreachable`, `retryable`, for a server that can't be reached or doesn't answer
  within `timeoutMs`). It has `code`, `detail`, `status`, `retryable`, `retryAfter` (seconds),
  `data` (an MCP tool error's `structuredContent`) and `image` (its picture: a stale act's new
  screen). Its `message` is `CODE: DETAIL`.

Switch on `code` either way: both name the server's code.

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
  `--dev`'s page confirms for its dev agent; a service principal's flagged acts are refused
  (`policy_denied`), since no one confirms for it.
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
whose **Your agents' sessions** lists the dev agent's. A check runs it on every change to the SDK (`checks/sdk/gate.sh`).

## Developing it

Its sources are `src/`: `auth.ts` (the agent file, the key, the JWTs), `transport.ts` (tokens,
proofs, the 401 renewal), `https.ts` (HTTPS with the agent file's `ca_file`), `mcp.ts`,
`desktop.ts` and `index.ts`. The tests are `src/*.test.ts`, on a stand-in server
(`fake-salsa.ts`), in the web unit tests (`npm --prefix web test`). `npm --prefix web -w
@salsa/sdk run build` writes `dist/`, and `checks/sdk/gate.sh` holds the tests, the tarball and the
example to what this file says.
