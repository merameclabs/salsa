# @salsa/api

Salsa's API client for TypeScript: every operation of `api/openapi.json` (`/api/v1`) as a typed
method, and the transport that makes the calls with `fetch`. Salsa's web application makes every
call through it, as an embedder's page or backend can.

- **`src/api.ts` is generated** from `api/openapi.json` by `sdk/python/gen.py --lang typescript`,
  on the same model as the Python SDK's client. Never edit it: change the document, then run
  `just sdk-gen`, which writes both clients. The gate's `api.generated` line fails when the file
  isn't what the document generates.
- **`src/index.ts` is the hand-written part:** `createApi`, `ApiError`, `guacamoleTokens`, and a
  re-export of everything `api.ts` has (an interface or a type for each schema, `OPERATIONS`, and
  `Api`).

`createApi({authorization})` sends that `Authorization` header with every call, in place of the
cookie: Salsa's iframe page at Guacamole's address (`/guacamole/`) launches its connection with its
sign-in's session so (`Guacamole SESSION`, the security scheme `guacamole`).
`guacamoleTokens(url, form)` posts Guacamole's encrypted JSON (`{data}`), or a token it answered
(`{token}`), to Guacamole's `POST /api/tokens` (`url`, outside `/api/v1`), and answers its JSON, or
null when the sign-in was refused (the operator's guide, "An application that signs its users in
with Guacamole's encrypted JSON").

## Installing it

Salsa's app, scripts and tests import the package's sources (its workspace `exports`). A host's
backend, or a page outside Salsa's repository, installs the tarball `just packages` makes,
`target/packages/salsa-api-VERSION.tgz` (`npm install ./salsa-api-VERSION.tgz`): `dist/salsa-api.js`,
one ES module that imports nothing, for Node 24 or a browser, with its declarations in
`dist/types/` (its `publishConfig.exports`, which `web/scripts/pack-packages.mjs` publishes). Its
version is the API's, `info.version` of `api/openapi.json`, which `just sdk-gen` writes into its
`package.json` and `checks/embed/stability.py` holds there. The embedder's guide
(`docs/guides/embedding.md`, "Installing the packages") shows a backend that calls with DPoP.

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
parameters), then `options?: {signal?: AbortSignal}`. It returns a `Promise` of the success's
schema (a 201 is read as a 200 is), or of `void` for a 204.

**Header parameters** are an edit's preconditions: each `PUT` takes `{ifMatch?: string,
ifNoneMatch?: '*'}` and each `DELETE` `{ifMatch?: string}`, each member the header's name in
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
  aren't sent. A body is JSON, with `Content-Type: application/json`. Every request asks for
  `credentials: 'same-origin'`, so a page on Salsa's origin sends its sign-in cookie: the API's
  `session` scheme, which the operations whose own `security` names it take (`me`, `target_list`,
  `target_get`, `launch_create`, the admin's seven, and `preferences_get` and `preferences_put`;
  `ticket_redeem` takes no credentials: its launch code is one).
  See the document's description, "Browsers".
- **Headers.** The header parameters given are sent; those left out (`undefined`) aren't.
- **Answers.** A 2xx is parsed as JSON (a 200 and a 201 alike); a 204 is `undefined`.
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
