# @salsa/api

The REST API of [Salsa](https://github.com/merameclabs/salsa), a remote-access gateway for SSH,
VNC and RDP, as a TypeScript client: every operation of the API's contract (`api/openapi.json`,
served by a Salsa server at `/api/v1/openapi.json`) as a typed method, an interface for every
schema, and the transport that makes the calls with `fetch`. Salsa's own web application makes
every call through it. It is one ES module that imports nothing, for Node 24 or later or a
browser.

On Node, **most programs want [`@salsa/sdk`](../sdk/README.md)** instead: it signs in from an
agent file and gives you this package's `Api`, ready to call. Use `@salsa/api` alone in a page on
Salsa's own origin (it sends the sign-in cookie), or in a backend that makes the DPoP headers
itself.

## Installing it

**The package isn't on npm.** `nix develop -c just packages`, in a clone of Salsa's repository,
makes its tarball, `target/packages/salsa-api-VERSION.tgz`, and a project installs it by its path
(`npm install ./salsa-api-VERSION.tgz`). A release of Salsa carries the same file. The tarball has
`dist/salsa-api.js` and its declarations in `dist/types/`.

Its version is the API's own: `@salsa/api` X.Y.Z is the API whose contract says `info.version`
X.Y.Z. [The embedder's guide](../../../docs/guides/embedding.md#installing-the-packages)
(`docs/guides/embedding.md`, "Installing the packages") shows a backend that calls with DPoP, and
says what a new version may change.

## Use

```ts
import { ApiError, createApi } from '@salsa/api';

const api = createApi();
const me = await api.me();
const page = await api.targetList({ q: 'dev', kind: 'ssh', limit: 20 });
try {
  await api.targetGet('lab-ssh');
} catch (e) {
  if (e instanceof ApiError && e.code === 'not_found') {
    // Nothing the caller may use is named lab-ssh.
  }
}
```

`Api` has a method per operation, in camelCase of its `operationId`, in the document's order. Its
arguments are the path parameters in path order, then the query object (when the operation has
query parameters), then the body (when it takes one), then the headers object (when it has header
parameters), then `options?: {signal?: AbortSignal, progress?}` (`progress(sent, total)` is called
as an upload's bytes go). It returns a `Promise` of the success's schema (a 201 is read as a 200
is), of `void` for a 204, or, for an operation that answers bytes (`recordingCast`,
`recordingRecords`), of the `Response` itself, its body unread, for the caller to
stream.

**Header parameters** are an edit's preconditions: each `PUT` takes `{ifMatch?: string,
ifNoneMatch?: '*'}` and each `DELETE` of a setting `{ifMatch?: string}`, each member the header's name in
camelCase, sent as `If-Match` and `If-None-Match` when given. Create with `ifNoneMatch: '*'`, and
replace or delete with `ifMatch` set to the `etag` you read (quotes included):

```ts
const made = await api.adminTargetPut('web-1', settings, { ifNoneMatch: '*' });
await api.adminTargetPut('web-1', { ...settings, tags: ['prod'] }, { ifMatch: made.etag });
await api.adminTargetDelete('web-1', { ifMatch: made.etag }); // 412 stale: it changed since
```

## Schema constants

For each schema a request body names, `api.ts` exports `<Name>Schema`: that schema as a standalone
JSON Schema 2020-12 (`$schema`, `$id` `urn:salsa:api:<Name>`, its own members, and `$defs` with
every schema it references, each `$ref` rewritten to `#/$defs/<Name>`), `as const`. A form builds
its fields from one, as Salsa's admin screens do from `TargetSettingsSchema`, and an embedder
validates with it before it sends; the server checks the same rules, and a few more the schema can't
say (`TargetSettings`' own description lists them). A constant nothing imports is dropped by the
bundler.

```ts
import { TargetSettingsSchema } from '@salsa/api';
```

## `createApi(options?)`

| Option | Default | What |
|---|---|---|
| `baseUrl` | `'/api/v1'` | The API's base URL. The default is on the page's own origin. |
| `fetch` | `globalThis.fetch` | What sends each request. |

- **Requests.** Query values are encoded with `URLSearchParams`, and those left out (`undefined`)
  aren't sent. A body is JSON, with `Content-Type: application/json`; a body of bytes goes with
  its own type. Every request asks for `credentials: 'same-origin'`, so a page
  on Salsa's origin sends its sign-in cookie: the API's `session` scheme, which each operation
  whose own `security` names it takes. See the contract's description, "Browsers".
- **Headers.** The header parameters given are sent; those left out (`undefined`) aren't.
- **Answers.** A 2xx is parsed as JSON (a 200 and a 201 alike); a 204 is `undefined`; an answer
  of bytes is the `Response`, unread.
- **`authorization`** sends that `Authorization` header with every call, in place of the cookie.
- **An embedder's backend** calls as a service principal: it passes a `fetch` that adds the DPoP
  headers (`Authorization: DPoP <token>` and a fresh `DPoP` proof) to each request.

## `ApiError`

Every answer that isn't a 2xx rejects with an `ApiError`:

| Member | What |
|---|---|
| `status` | The HTTP status. |
| `code` | The server's code (`not_found`, `invalid_request`, `busy`, …), switch on it. |
| `detail` | For people: problem details' `detail`, or the envelope's `message`. |
| `retryable` | Whether the same request may work later. |
| `errors` | For `invalid_request` in problem details, each parameter or member that broke its rule (`{in, name, detail}`); otherwise `null`. |

The operations under the API's conventions (`me`, `target_list`, `target_get`, `launch_create`,
`ticket_redeem`, and every later one) answer errors as RFC 9457 problem details; the agent
operations answer the envelope `{"error": {"code", "message", "retryable"}}`. Both become an
`ApiError`. An answer that is neither is `internal`, with `detail` `HTTP STATUS`. A `fetch` that
rejects (the network is down, or the call was aborted) rejects the call with its own error,
unchanged.

## In Salsa's repository

`src/api.ts` is generated from `api/openapi.json` (`just sdk-gen` writes it and the Python SDK's
client): never edit it. `src/index.ts` is the hand-written part: `createApi`, `ApiError`,
`guacamoleTokens`, and a re-export of everything `api.ts` has. `guacamoleTokens(url, form)` is for
Salsa's own page at Guacamole's address: it posts Guacamole's encrypted JSON (`{data}`), or a
token it answered (`{token}`), to `POST /api/tokens` (`url`, outside `/api/v1`), and answers its
JSON, or null when the sign-in was refused (the operator's guide, "An application that signs its
users in with Guacamole's encrypted JSON").
