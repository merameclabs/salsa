// Everything the app does, done through the API with no Salsa UI. The app makes
// every call through @salsa/api's `Api` (app/src/api.ts), or names a URL of the API for the
// browser to load (an <img>'s `src`). This walks the app's modules for both, finds each one's
// operation in api/openapi.json, and holds each to what an embedder's backend calls with: DPoP.
// A call whose operation takes a person's sign-in alone is one an embedder's backend can't make,
// so HEADLESS says why it doesn't need to (a person's own), or which DPoP operation does it
// instead. The app hands @salsa/client's transfer engine a session's URL, and the engine makes the
// session's file requests under it: each of those is found in the contract too, and held to what an
// embedder's page calls with, the session's file grant. app-operations.test.ts runs it on the app.

import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';

import { parseSync } from 'vite';

/** Why an embedder's backend doesn't need an app call that takes a person's sign-in alone. */
export type Headless =
  /** It is a person's own, as a person signed in to Salsa: an embedder's users are its own. */
  | { readonly person: string }
  /** Another operation, which takes DPoP, does it for an embedder's backend. */
  | { readonly instead: string; readonly why: string };

/**
 * The app's calls whose operations take a person's sign-in alone, each with why an embedder's
 * backend doesn't need it. Every other call the app makes takes DPoP (or no credentials at all).
 * A new call of the app's that takes the sign-in alone fails the test until it is here, or its
 * operation takes DPoP; an entry the app no longer needs fails it too.
 */
export const HEADLESS: Readonly<Record<string, Headless>> = {
  recent_target_list: { person: "home's targets a person opened last: an embedder lists its users' own" },
  passkey_list: { person: "a person's passkeys, for signing in to Salsa" },
  passkey_registration_start: { person: "a person's passkeys, for signing in to Salsa" },
  passkey_create: { person: "a person's passkeys, for signing in to Salsa" },
  passkey_delete: { person: "a person's passkeys, for signing in to Salsa" },
  launch_create: { instead: 'embed_ticket', why: "the backend mints its user a ticket for the elements, where the app launches the signed-in person's" },
  app_list: { person: "the apps acting for a person, hers to manage: an embedder's agents are its runs" },
  app_revoke: { person: "the apps acting for a person, hers to manage: an embedder's agents are its runs" },
  connector_token_list: { person: "a person's connector tokens, hers to manage: an embedder's agents are its runs" },
  connector_token_create: { person: "a person's connector tokens, hers to manage: an embedder's agents are its runs" },
  connector_token_revoke: { person: "a person's connector tokens, hers to manage: an embedder's agents are its runs" },
  agent_kill: { instead: 'run_stop', why: "a person's kill switch of her own agents: an embedder's agents are its runs, which it stops" },
  agent_lift: { person: "a person lifts her kill of her own agents: an embedder doesn't kill its runs, it stops them" },
  authorization_request_get: { person: "a person's consent to an app that will act for her" },
  authorization_request_decide: { person: "a person's consent to an app that will act for her" },
  approval_get: { instead: 'run_events', why: "a person's agents' held calls: an embedder's are its runs', in their events" },
  approval_decide: { instead: 'run_decide', why: "a person decides her agents' held calls: an embedder decides its runs'" },
  approval_screen: { instead: 'embed_ticket', why: "the screen a held desktop act was held on: an embedder's user watches its run's desktop, held on that screen, by a view ticket" },
  agent_session_list: { instead: 'run_list', why: "a person's agents' open sessions: each of an embedder's runs names its session (Run.session)" },
  waiting_get: { instead: 'embed_events', why: "what waits for a person, in one read that waits for a change: an embedder's backend follows its sessions, the confirmations it decides and its runs' states by its events" },
  push_subscription_list: { person: "the browsers that a person's notifications reach" },
  push_subscription_create: { person: "the browsers that a person's notifications reach" },
  push_subscription_delete: { person: "the browsers that a person's notifications reach" },
  chat_link_get: { person: "a person's links in chats (Microsoft Teams, Slack, Discord), for her notifications" },
  chat_link_code: { person: "a person's links in chats (Microsoft Teams, Slack, Discord), for her notifications" },
  chat_link_delete: { person: "a person's links in chats (Microsoft Teams, Slack, Discord), for her notifications" },
  session_link_create: { person: "a one-time address a person opens on the remote computer of her own session: an embedder's page moves files by the session's file grant" },
  session_link_close: { person: "a one-time address a person opens on the remote computer of her own session: an embedder's page moves files by the session's file grant" },
  live_session_share: { person: "a person shares her own session with the people who may use its target: an embed session isn't shared, its embedder's user watches it by a ticket the backend mints" },
  live_session_ask_get: { person: "a person's Ask about her own desktop's screen: an embedder's backend starts its own runs (run_create), which see their own screens" },
  live_session_ask: { person: "a person's Ask about her own desktop's screen: an embedder's backend starts its own runs (run_create), which see their own screens" },
};

/** Where in the app a call is: `FILE:LINE`. */
export interface Call {
  readonly where: string;
  /** The `Api` method it calls (`runCreate`), or null for a URL. */
  readonly method: string | null;
  /** The URL's path under /api/v1, each `${…}` as `{}` (`/me/approvals/{}/screen`), or null. */
  readonly url: string | null;
  /** The URL's method, where it isn't a GET. */
  readonly http?: string;
  /** `base`: the URL is a session's, which the app hands the transfer engine (a `FilesAccess`).
   * `request`: the engine makes this request under one. */
  readonly engine?: 'base' | 'request';
}

/** An operation of the contract: its method, path and security schemes. */
export interface Operation {
  readonly method: string;
  readonly path: string;
  /** Each requirement's scheme names: `[['dpop'], ['session']]`; `[]` takes no credentials. */
  readonly security: readonly (readonly string[])[];
}

type Node = { readonly type: string; readonly [field: string]: unknown };

function isNode(value: unknown): value is Node {
  return typeof value === 'object' && value !== null && typeof (value as { type?: unknown }).type === 'string';
}

function walk(node: unknown, visit: (node: Node) => void): void {
  if (Array.isArray(node)) {
    for (const child of node) walk(child, visit);
    return;
  }
  if (!isNode(node)) return;
  visit(node);
  for (const [key, child] of Object.entries(node)) {
    if (key !== 'type' && typeof child === 'object' && child !== null) walk(child, visit);
  }
}

function parse(file: string, source: string): Node {
  const parsed = parseSync(file, source);
  if (parsed.errors.length > 0) throw new Error(`${file}: ${parsed.errors[0]!.message} (web/scripts/app-operations.ts)`);
  return parsed.program as unknown as Node;
}

const API_V1 = '/api/v1/';

/**
 * The calls one module of the app makes: each use of `api` imported from the app's api.ts (a
 * call, or a method passed on), and each string or template that is a URL of the API. Throws on
 * `api[expr]`, whose method it can't tell.
 */
export function moduleCalls(file: string, source: string): Call[] {
  const program = parse(file, source);
  const line = (node: Node) => `${file}:${source.slice(0, typeof node['start'] === 'number' ? node['start'] : 0).split('\n').length}`;
  // The names `api` is imported as, from the app's api.ts.
  const names = new Set<string>();
  walk(program, (node) => {
    if (node.type !== 'ImportDeclaration' || node['importKind'] === 'type') return;
    const from = (node['source'] as { value: string }).value;
    if (!/(^|\/)api\.ts$/.test(from)) return;
    for (const spec of (node['specifiers'] as Node[] | null) ?? []) {
      const imported = spec['imported'] as Node | undefined;
      if (spec.type === 'ImportSpecifier' && spec['importKind'] !== 'type' && imported?.['name'] === 'api') {
        names.add((spec['local'] as Node)['name'] as string);
      }
    }
  });
  // The names @salsa/api's `Api` type is imported as: a module that is handed the app's `api`
  // types what it calls of it as `Pick<Api, 'method' | …>` (tickets.ts's LaunchApi).
  const types = new Set<string>();
  walk(program, (node) => {
    if (node.type !== 'ImportDeclaration' || (node['source'] as { value: string }).value !== '@salsa/api') return;
    for (const spec of (node['specifiers'] as Node[] | null) ?? []) {
      if (spec.type === 'ImportSpecifier' && (spec['imported'] as Node)['name'] === 'Api') types.add((spec['local'] as Node)['name'] as string);
    }
  });
  const isApi = (node: unknown): node is Node =>
    isNode(node) && node.type === 'TSTypeReference' && types.has((node['typeName'] as Node)['name'] as string);
  const typed = new Set<Node>();
  const calls: Call[] = [];
  // The URLs of a `FilesAccess`'s answer: `{ url, authorization }`.
  const bases = new Set<unknown>();
  walk(program, (node) => {
    if (node.type !== 'ObjectExpression') return;
    const field = (name: string) => (node['properties'] as Node[]).find((p) => p.type === 'Property' && (p['key'] as Node)['name'] === name);
    if (field('authorization') !== undefined) bases.add(field('url')?.['value']);
  });
  walk(program, (node) => {
    if (node.type === 'TSTypeReference' && !isApi(node)) {
      const name = (node['typeName'] as Node)['name'];
      const [of, which] = ((node['typeArguments'] as Node | null)?.['params'] as Node[] | undefined) ?? [];
      if (isApi(of) && name === 'Pick') {
        typed.add(of);
        const literals = which?.type === 'TSUnionType' ? (which['types'] as Node[]) : which === undefined ? [] : [which];
        for (const literal of literals) {
          const value = (literal['literal'] as Node | undefined)?.['value'];
          if (literal.type !== 'TSLiteralType' || typeof value !== 'string') {
            throw new Error(`${line(node)}: Pick<Api, …> of no method names: name each, so that the app's calls can be told (web/scripts/app-operations.ts)`);
          }
          calls.push({ where: line(literal), method: value, url: null });
        }
      } else if (isApi(of) && name === 'Omit' && isNode(which) && which.type === 'TSTypeReference' && (which['typeName'] as Node)['name'] === 'ApiLeftOut') {
        // The app's `api` itself (api.ts): what of it the app calls is the rest of the walk.
        typed.add(of);
      }
    }
    if (isApi(node) && !typed.has(node)) {
      throw new Error(`${line(node)}: the whole Api, where the app's calls can't be told: take Pick<Api, 'method' | …> (web/scripts/app-operations.ts)`);
    }
    if (node.type === 'MemberExpression' && isNode(node['object']) && node['object'].type === 'Identifier' && names.has(node['object']['name'] as string)) {
      const property = node['property'] as Node;
      if (node['computed'] === true || property.type !== 'Identifier') {
        throw new Error(`${line(node)}: api[…]: name the method, so that the app's calls can be told (web/scripts/app-operations.ts)`);
      }
      calls.push({ where: line(node), method: property['name'] as string, url: null });
    }
    if (node.type === 'Literal' && typeof node['value'] === 'string' && node['value'].startsWith(API_V1)) {
      calls.push({ where: line(node), method: null, url: urlPath(node['value']) });
    }
    if (node.type === 'TemplateLiteral') {
      const quasis = (node['quasis'] as Array<{ value: { raw: string } }>).map((q) => q.value.raw);
      if (quasis[0]!.startsWith(API_V1)) calls.push({ where: line(node), method: null, url: urlPath(quasis.join('{}')), ...(bases.has(node) ? { engine: 'base' as const } : {}) });
    }
  });
  return calls;
}

/** A URL's path under /api/v1, without its query. */
function urlPath(url: string): string {
  return `/${url.slice(API_V1.length).split(/[?#]/)[0]}`;
}

/**
 * The requests the transfer engine (@salsa/client's file-transfers.ts) makes under a session's URL:
 * each call of its `#json(method, path)`, and of its `#put(path)`, which posts a part. Throws on one
 * whose method or path it can't tell.
 */
export function engineCalls(file: string, source: string): Call[] {
  const calls: Call[] = [];
  walk(parse(file, source), (node) => {
    const callee = node.type === 'CallExpression' ? (node['callee'] as Node) : null;
    const property = callee?.type === 'MemberExpression' ? (callee['property'] as Node) : null;
    if (property?.type !== 'PrivateIdentifier' || (property['name'] !== 'json' && property['name'] !== 'put')) return;
    const where = `${file}:${source.slice(0, node['start'] as number).split('\n').length}`;
    const texts = (node['arguments'] as Node[]).map((a) =>
      a.type === 'TemplateLiteral' ? (a['quasis'] as Array<{ value: { raw: string } }>).map((q) => q.value.raw).join('{}') : a.type === 'Literal' ? a['value'] : null,
    );
    const [http, url] = property['name'] === 'put' ? ['POST', texts[0]] : texts;
    if (typeof http !== 'string' || typeof url !== 'string') {
      throw new Error(`${where}: #${property['name'] as string} of no written method and path: write both, so that the engine's requests can be told (web/scripts/app-operations.ts)`);
    }
    calls.push({ where, method: null, url: url.split('?')[0]!, http, engine: 'request' });
  });
  return calls;
}

/** `calls`, with the engine's requests under each URL it is handed in that URL's place. */
export function withEngine(calls: readonly Call[], engine: readonly Call[]): Call[] {
  return calls.flatMap((c) => (c.engine !== 'base' ? [c] : engine.map((e) => ({ ...e, url: `${c.url}${e.url}` }))));
}

/** Each method of the generated `Api` class (@salsa/api's api.ts), and the operation it calls. */
export function apiMethods(source: string): Map<string, string> {
  const methods = new Map<string, string>();
  walk(parse('api.ts', source), (node) => {
    if (node.type !== 'ClassDeclaration' || (node['id'] as Node | null)?.['name'] !== 'Api') return;
    for (const member of (node['body'] as { body: Node[] }).body) {
      if (member.type !== 'MethodDefinition' || (member['key'] as Node).type !== 'Identifier') continue;
      const name = (member['key'] as Node)['name'] as string;
      walk(member['value'], (inner) => {
        const key = inner['key'] as Node | undefined;
        const value = inner['value'] as Node | undefined;
        if (inner.type === 'Property' && key?.['name'] === 'operation' && value?.type === 'Literal') methods.set(name, value['value'] as string);
      });
    }
  });
  return methods;
}

/** The contract's operations, by id. */
export function contractOperations(doc: { paths: Record<string, Record<string, unknown>>; security?: unknown }): Map<string, Operation> {
  const operations = new Map<string, Operation>();
  for (const [p, item] of Object.entries(doc.paths)) {
    for (const [method, op] of Object.entries(item)) {
      if (typeof op !== 'object' || op === null || typeof (op as { operationId?: unknown }).operationId !== 'string') continue;
      const { operationId, security } = op as { operationId: string; security?: Array<Record<string, unknown>> };
      const requirements = security ?? (doc.security as Array<Record<string, unknown>> | undefined) ?? [];
      operations.set(operationId, { method: method.toUpperCase(), path: p, security: requirements.map((r) => Object.keys(r)) });
    }
  }
  return operations;
}

/** Whether an embedder's backend can call `op`: its security takes DPoP, or no credentials. */
export function headless(op: Operation): boolean {
  return op.security.length === 0 || op.security.some((schemes) => schemes.length === 1 && schemes[0] === 'dpop');
}

/** Whether an embedder's page can call `op` by itself: it takes the session's file grant alone. */
const granted = (op: Operation): boolean => op.security.some((schemes) => schemes.length === 1 && schemes[0] === 'files');

/** What the app does, found in the contract: each operation the app calls, and where. */
export interface Walk {
  readonly operations: ReadonlyMap<string, readonly string[]>;
  /** What is wrong, in words: empty when every call is the contract's and headless or explained. */
  readonly problems: readonly string[];
}

/** Finds each of `calls` in the contract, and holds each to HEADLESS (or `table`). */
export function walkCalls(
  calls: readonly Call[],
  methods: ReadonlyMap<string, string>,
  contract: ReadonlyMap<string, Operation>,
  table: Readonly<Record<string, Headless>> = HEADLESS,
): Walk {
  const problems: string[] = [];
  const operations = new Map<string, string[]>();
  const byGrant = new Set<string>();
  const found = (op: string, where: string) => operations.set(op, [...(operations.get(op) ?? []), where]);
  for (const call of calls) {
    if (call.method !== null) {
      const op = methods.get(call.method);
      if (op === undefined) {
        problems.push(`${call.where}: api.${call.method} is no method of @salsa/api's Api`);
      } else if (!contract.has(op)) {
        problems.push(`${call.where}: api.${call.method} calls ${op}, an operation api/openapi.json doesn't have`);
      } else {
        found(op, call.where);
      }
      continue;
    }
    // A URL the browser loads is a GET; the engine's requests say what they are.
    const http = call.http ?? 'GET';
    const pattern = (p: string) => p.replace(/\{[^}]*\}/g, '{}');
    const match = [...contract].find(([, o]) => o.method === http && pattern(o.path) === call.url);
    if (match === undefined) problems.push(`${call.where}: ${http} /api/v1${call.url} is no operation of api/openapi.json`);
    else {
      found(match[0], call.where);
      if (call.engine === 'request' && granted(match[1])) byGrant.add(match[0]);
    }
  }
  for (const [op, where] of operations) {
    if (headless(contract.get(op)!) || byGrant.has(op) || op in table) continue;
    problems.push(
      `${where[0]}: the app calls ${op}, which an embedder's backend can't (its security is a person's sign-in alone): ` +
        "give it DPoP, or say in HEADLESS (web/scripts/app-operations.ts) why a backend doesn't need it",
    );
  }
  for (const [op, why] of Object.entries(table)) {
    const operation = contract.get(op);
    if (!operations.has(op)) problems.push(`HEADLESS names ${op}, which the app doesn't call: take it off`);
    else if (byGrant.has(op)) problems.push(`HEADLESS names ${op}, which takes the file grant now: take it off`);
    else if (headless(operation!)) problems.push(`HEADLESS names ${op}, which takes DPoP now: take it off`);
    if ('instead' in why) {
      const instead = contract.get(why.instead);
      if (instead === undefined) problems.push(`HEADLESS says ${why.instead} does ${op}'s work, and api/openapi.json has no ${why.instead}`);
      else if (!headless(instead)) problems.push(`HEADLESS says ${why.instead} does ${op}'s work for an embedder's backend, and it doesn't take DPoP`);
    }
  }
  return { operations, problems };
}

/** The app's modules: web/app/src's .ts and .tsx files, less tests and declarations. */
export function appModules(web: string): string[] {
  const dir = path.join(web, 'app', 'src');
  return (readdirSync(dir, { recursive: true }) as string[])
    .filter((f) => /\.tsx?$/.test(f) && !/\.test\.tsx?$/.test(f) && !f.endsWith('.d.ts'))
    .sort()
    .map((f) => path.join(dir, f));
}

/** The walk of the app in `web`, against the repository's contract. */
export function walkApp(web: string): Walk {
  const root = path.dirname(web);
  const calls = appModules(web).flatMap((file) => moduleCalls(path.relative(root, file), readFileSync(file, 'utf8')));
  const engine = path.join(web, 'packages', 'client', 'src', 'file-transfers.ts');
  const methods = apiMethods(readFileSync(path.join(web, 'packages', 'api', 'src', 'api.ts'), 'utf8'));
  const contract = contractOperations(JSON.parse(readFileSync(path.join(root, 'api', 'openapi.json'), 'utf8')));
  return walkCalls(withEngine(calls, engineCalls(path.relative(root, engine), readFileSync(engine, 'utf8'))), methods, contract);
}
