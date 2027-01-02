// Everything the app does, done through the API with no Salsa UI: each call the
// app makes is an operation of api/openapi.json, and an embedder's backend can make it with DPoP,
// or HEADLESS says why it needn't (app-operations.ts).

import assert from 'node:assert/strict';
import path from 'node:path';
import { test } from 'node:test';

import { type Operation, HEADLESS, apiMethods, contractOperations, engineCalls, moduleCalls, walkApp, walkCalls, withEngine } from './app-operations.ts';

const API = `export class Api {
  readonly #transport: Transport;

  /** Start a run */
  runCreate(body: RunCreate, options?: CallOptions): Promise<Run> {
    return this.#transport.call({
      operation: "run_create",
      method: "POST",
      path: "/runs",
      body,
    }) as Promise<Run>;
  }

  /** Your passkeys */
  passkeyList(options?: CallOptions): Promise<PasskeyList> {
    return this.#transport.call({ operation: "passkey_list", method: "GET", path: "/me/passkeys" }) as Promise<PasskeyList>;
  }

  /** Gone from the contract */
  widgetGet(options?: CallOptions): Promise<Widget> {
    return this.#transport.call({ operation: "widget_get", method: "GET", path: "/widgets" }) as Promise<Widget>;
  }
}
`;

const DPOP = [['dpop'], ['session']];
const CONTRACT = new Map<string, Operation>([
  ['run_create', { method: 'POST', path: '/runs', security: DPOP }],
  ['run_list', { method: 'GET', path: '/runs', security: DPOP }],
  ['passkey_list', { method: 'GET', path: '/me/passkeys', security: [['session']] }],
  ['approval_screen', { method: 'GET', path: '/me/approvals/{id}/screen', security: [['session']] }],
  ['ticket_redeem', { method: 'POST', path: '/tickets', security: [] }],
]);
const METHODS = apiMethods(API);
const HEADLESS_SCREEN = { approval_screen: { person: 'p' } };
const VIEW = 'views/x.tsx';
const calls = (source: string) => moduleCalls(VIEW, `import { api } from '../api.ts';\n${source}`);
const walk = (source: string, table = {}) => walkCalls(calls(source), METHODS, CONTRACT, table);

test("each method of @salsa/api's Api is found with its operation", () => {
  assert.deepEqual([...METHODS], [['runCreate', 'run_create'], ['passkeyList', 'passkey_list'], ['widgetGet', 'widget_get']]);
});

test("an app call that names an operation the contract doesn't have fails, with where it is", () => {
  const { problems } = walk("void api.runCreate({});\nconst read = () => api.widgetGet();");
  assert.deepEqual(problems, [`${VIEW}:3: api.widgetGet calls widget_get, an operation api/openapi.json doesn't have`]);
});

test("a call of a method @salsa/api's Api hasn't fails", () => {
  assert.deepEqual(walk('void api.nothingLikeThis();').problems, [`${VIEW}:2: api.nothingLikeThis is no method of @salsa/api's Api`]);
});

test('a URL of the API that the browser loads is a GET of a path the contract has', () => {
  const ok = walk('const src = `/api/v1/me/approvals/${encodeURIComponent(id)}/screen?x=1`;', HEADLESS_SCREEN);
  assert.deepEqual(ok.problems, []);
  assert.deepEqual([...ok.operations.keys()], ['approval_screen']);
  assert.deepEqual(walk("const src = '/api/v1/me/gone';").problems, [`${VIEW}:2: GET /api/v1/me/gone is no operation of api/openapi.json`]);
});

test('a call by DPoP, or by no credentials, passes; one by the sign-in alone fails until HEADLESS says why', () => {
  assert.deepEqual(walk('api.runCreate({});').problems, []);
  const { problems } = walk('api.passkeyList();');
  assert.equal(problems.length, 1);
  assert.match(problems[0]!, /^views\/x\.tsx:2: the app calls passkey_list, which an embedder's backend can't/);
  assert.deepEqual(walk('api.passkeyList();', { passkey_list: { person: 'hers' } }).problems, []);
  assert.deepEqual(walk('api.passkeyList();', { passkey_list: { instead: 'run_list', why: 'w' } }).problems, []);
});

test("HEADLESS's entries are held true: an operation the app doesn't call, one that takes DPoP, an instead that can't", () => {
  assert.deepEqual(walk('api.runCreate({});', { passkey_list: { person: 'p' } }).problems, ["HEADLESS names passkey_list, which the app doesn't call: take it off"]);
  assert.deepEqual(walk('api.runCreate({});', { run_create: { person: 'p' } }).problems, ['HEADLESS names run_create, which takes DPoP now: take it off']);
  assert.deepEqual(walk('api.passkeyList();', { passkey_list: { instead: 'nope', why: 'w' } }).problems, ['HEADLESS says nope does passkey_list\'s work, and api/openapi.json has no nope']);
  assert.deepEqual(walk('api.passkeyList();\nconst s = `/api/v1/me/approvals/${a}/screen`;', { passkey_list: { instead: 'approval_screen', why: 'w' }, approval_screen: { person: 'p' } }).problems, [
    "HEADLESS says approval_screen does passkey_list's work for an embedder's backend, and it doesn't take DPoP",
  ]);
});

test("the app's api is found under any name it is imported as, passed on, or picked from Api; never a guess", () => {
  const renamed = moduleCalls(VIEW, "import { api as salsa } from '../api.ts';\nconst f = salsa.runCreate;\nconst api = { other: 1 };\napi.other;");
  assert.deepEqual(renamed.map((c) => c.method), ['runCreate']);
  const picked = moduleCalls(VIEW, "import { type Api } from '@salsa/api';\nexport type Launch = Pick<Api, 'runCreate' | 'passkeyList'>;\nexport type One = Pick<Api, 'widgetGet'>;");
  assert.deepEqual(picked.map((c) => [c.method, c.where]), [['runCreate', `${VIEW}:2`], ['passkeyList', `${VIEW}:2`], ['widgetGet', `${VIEW}:3`]]);
  assert.throws(() => moduleCalls(VIEW, "import type { Api } from '@salsa/api';\nexport function f(api: Api) {}"), /views\/x\.tsx:2: the whole Api/);
  assert.throws(() => moduleCalls(VIEW, "import type { Api } from '@salsa/api';\ntype K = string;\nexport type P = Pick<Api, K>;"), /views\/x\.tsx:3: Pick<Api, …> of no method names/);
  assert.throws(() => moduleCalls(VIEW, "import type { Api } from '@salsa/api';\ntype K = keyof Api;"), /views\/x\.tsx:2: the whole Api/);
  assert.throws(() => calls("const m = 'runCreate';\napi[m]();"), /views\/x\.tsx:3: api\[…\]/);
  // The app's own api.ts: the Api less the methods it leaves out.
  assert.deepEqual(moduleCalls('api.ts', "import { type Api } from '@salsa/api';\nexport const api: Omit<Api, ApiLeftOut> = createApi();"), []);
});

test("a session's URL handed to the transfer engine stands for the engine's requests, each of them the contract's and by the file grant", () => {
  const ENGINE = 'file-transfers.ts';
  const contract = new Map<string, Operation>([
    ['files_list', { method: 'GET', path: '/live-sessions/{id}/files', security: [['session'], ['files']] }],
    ['part_send', { method: 'POST', path: '/live-sessions/{id}/transfers/{t}/files/{f}', security: [['session'], ['files']] }],
    ['link_make', { method: 'POST', path: '/live-sessions/{id}/link', security: [['session']] }],
  ]);
  const base = calls('export const own = (id) => ({ url: `/api/v1/live-sessions/${id}`, authorization: null });');
  const made = (source: string, table = {}) => walkCalls(withEngine(base, engineCalls(ENGINE, `class M { #json; #put; a() {\n${source}\n} }`)), METHODS, contract, table);
  const ok = made("this.#json('GET', '/files');\nthis.#put(`/transfers/${t}/files/${f}?offset=${o}`, part);");
  assert.deepEqual(ok.problems, []);
  assert.deepEqual([...ok.operations.keys()], ['files_list', 'part_send']);
  assert.deepEqual(made("this.#json('PUT', '/files');").problems, [`${ENGINE}:2: PUT /api/v1/live-sessions/{}/files is no operation of api/openapi.json`]);
  assert.match(made("this.#json('POST', '/link');").problems.join(), /^file-transfers\.ts:2: the app calls link_make, which an embedder's backend can't/);
  assert.deepEqual(made("this.#json('POST', '/link');", { link_make: { person: 'hers' } }).problems, []);
  assert.deepEqual(made("this.#json('GET', '/files');", { files_list: { person: 'p' } }).problems, ['HEADLESS names files_list, which takes the file grant now: take it off']);
  assert.throws(() => made('this.#json(method, path);'), /file-transfers\.ts:2: #json of no written method and path/);
  // The same URL anywhere else is a GET, as any other.
  assert.equal(walkCalls(calls('const src = `/api/v1/live-sessions/${id}`;'), METHODS, contract, {}).problems.length, 1);
});

test('the contract gives each operation its method, path and security', () => {
  const doc = {
    security: [{ dpop: [] }],
    paths: { '/x/{id}': { parameters: [], get: { operationId: 'x_get' }, put: { operationId: 'x_put', security: [] } } },
  };
  assert.deepEqual([...contractOperations(doc)], [
    ['x_get', { method: 'GET', path: '/x/{id}', security: [['dpop']] }],
    ['x_put', { method: 'PUT', path: '/x/{id}', security: [] }],
  ]);
});

test("the app: every call it makes is an operation of the contract, and an embedder's backend makes it with DPoP or needn't", () => {
  const { operations, problems } = walkApp(path.join(import.meta.dirname, '..'));
  assert.deepEqual(problems, []);
  // The walk found the app's calls: a run's, a lease's (the agent panel's Pause), a launch's (in
  // tickets.ts, by Pick<Api, …>, which the server redeems in the same request: the app makes no
  // `ticket_redeem`), a held screen's (a URL) and the transfer engine's requests.
  for (const op of ['run_create', 'run_decide', 'agent_session_lease', 'launch_create', 'approval_screen', 'target_list', 'session_files', 'session_transfer_part']) {
    assert.ok(operations.has(op), `the walk found no call of ${op}`);
  }
  assert.ok(operations.size > 80, `only ${operations.size} operations`);
  for (const [op, why] of Object.entries(HEADLESS)) assert.ok(('person' in why ? why.person : why.why).length > 0, op);
});
