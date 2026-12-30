// The app's build of @salsa/api's `Api` without the methods it never calls (api-methods.ts).

import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';

import { toldByName } from '../app/src/api-by-name.ts';
import { API_LEFT_OUT } from '../app/src/api-left-out.ts';
import { transformSync } from 'rolldown/utils';

import { apiAsTable, apiMethodNames, apiMethodsLeftOut, apiWithoutMethods, apiWithoutOperationIds, nameUses, readsOperation, shortNames, withShortCalls } from './api-methods.ts';

const CLASS = `export class Api {
  readonly #transport: Transport;

  /** Open a session on a target */
  sessionOpen(body: SessionOpenRequest, options?: CallOptions): Promise<SessionOpened> {
    return this.#transport.call({
      operation: "session_open",
    }) as Promise<SessionOpened>;
  }

  /** Write to a job */
  shellWrite(
    handle: string,
    options?: CallOptions,
  ): Promise<JobResult> {
    return this.#transport.call({ operation: "shell_write" }) as Promise<JobResult>;
  }

  /** Who is signed in */
  me(options?: CallOptions): Promise<Me> {
    return this.#transport.call({
      operation: "me",
      method: "GET",
    }) as Promise<Me>;
  }
}
`;

test('the named methods go, each with its documentation, and nothing else', () => {
  const out = apiWithoutMethods(CLASS, ['sessionOpen', 'shellWrite']);
  assert.equal(
    out,
    `export class Api {
  readonly #transport: Transport;

  /** Who is signed in */
  me(options?: CallOptions): Promise<Me> {
    return this.#transport.call({
      operation: "me",
      method: "GET",
    }) as Promise<Me>;
  }
}
`,
  );
  assert.equal(apiWithoutMethods(CLASS, []), CLASS);
});

test('a name that is no method, or that two methods have, is refused', () => {
  assert.throws(() => apiWithoutMethods(CLASS, ['observe']), /0 methods named observe/);
  assert.throws(() => apiWithoutMethods(CLASS + CLASS, ['me']), /2 methods named me/);
});

test("@salsa/api's own module: every method the app leaves out is found and goes, and the others stay", () => {
  const file = path.join(import.meta.dirname, '..', 'packages', 'api', 'src', 'api.ts');
  const code = readFileSync(file, 'utf8');
  const methods = (text: string) => [...text.matchAll(/^ {2}(\w+)\(/gm)].map((m) => m[1]);
  const before = methods(code);
  const out = apiWithoutMethods(code, API_LEFT_OUT);
  assert.deepEqual(methods(out), before.filter((name) => !(API_LEFT_OUT as readonly (string | undefined)[]).includes(name)));
  for (const name of API_LEFT_OUT) assert.ok(before.includes(name), name);
  // The class still ends where it did, and the module after it is untouched.
  assert.equal(out.slice(out.lastIndexOf('\n}\n')), code.slice(code.lastIndexOf('\n}\n')));
});

test("the operations' ids go, and nothing else; a module that names none is refused", () => {
  const out = apiWithoutOperationIds(CLASS);
  assert.equal(out, CLASS.replace('      operation: "session_open",\n', '').replace('      operation: "me",\n', ''));
  // The one-line call isn't a line of the generator's: it stays.
  assert.ok(out.includes('{ operation: "shell_write" }'));
  assert.throws(() => apiWithoutOperationIds(apiWithoutOperationIds(CLASS)), /names no operation/);
});

test("@salsa/api's own module loses every operation's id, and its transport never reads one", () => {
  const dir = path.join(import.meta.dirname, '..', 'packages', 'api', 'src');
  const code = readFileSync(path.join(dir, 'api.ts'), 'utf8');
  const methods = [...code.slice(code.indexOf('export class Api')).matchAll(/^ {2}(?!constructor\()(\w+)\(/gm)].length;
  assert.equal(code.match(/^ {6}operation: "/gm)?.length, methods);
  assert.equal(/\boperation: "/.test(apiWithoutOperationIds(code)), false);
  assert.equal(readsOperation(readFileSync(path.join(dir, 'index.ts'), 'utf8')), false);
  assert.equal(readsOperation('// an operation\nconst a = 1; /* operation */'), false);
  assert.equal(readsOperation('const { operation } = request;'), true);
});

test("the plugin writes @salsa/api's module alone, and fails a build that never loaded it", () => {
  type Hooks = {
    buildStart(): void;
    transform(this: unknown, code: string, id: string): { code: string } | null;
    generateBundle(this: { error(message: string): never }): void;
  };
  const plugin = apiMethodsLeftOut(['sessionOpen']) as unknown as Hooks;
  const GENERATED = `const X = 1;\n${TABLE_CLASS.replace('  /** A target', '  /** Open a session on a target */\n  sessionOpen(body: SessionOpenRequest, options?: CallOptions): Promise<SessionOpened> {\n    return this.#transport.call({\n      operation: "session_open",\n      method: "POST",\n      path: "/sessions",\n      body,\n      signal: options?.signal,\n    }) as Promise<SessionOpened>;\n  }\n\n  /** A target')}`;
  const build = { error: (message: string): never => { throw new Error(message); } };
  plugin.buildStart();
  assert.equal(plugin.transform(CLASS, '/repo/web/app/src/api.ts'), null);
  assert.throws(() => plugin.generateBundle.call(build), /loaded no packages\/api\/src\/api\.ts/);
  assert.deepEqual(plugin.transform(GENERATED, '/repo/web/packages/api/src/api.ts?v=1'), { code: apiAsTable(apiWithoutOperationIds(apiWithoutMethods(GENERATED, ['sessionOpen']))), map: null });
  // @salsa/api's transport is read, not written; one that reads the operation fails the build.
  assert.equal(plugin.transform.call(build, 'export const x = 1; // operation', '/repo/web/packages/api/src/index.ts'), null);
  assert.throws(() => plugin.transform.call(build, 'call(r) { r.operation }', '/repo/web/packages/api/src/index.ts'), /reads a call's operation/);
  plugin.generateBundle.call(build);
  plugin.buildStart();
  assert.throws(() => plugin.generateBundle.call(build), /loaded no/);
});

/** A class as the generator writes it, without the operations' ids. */
const TABLE_CLASS = `export class Api {
  readonly #transport: Transport;

  constructor(transport: Transport) {
    this.#transport = transport;
  }

  /** A target */
  targetGet(name: string, options?: CallOptions): Promise<Target> {
    return this.#transport.call({
      operation: "target_get",
      method: "GET",
      path: \`/targets/\${encodeURIComponent(name)}\`,
      signal: options?.signal,
    }) as Promise<Target>;
  }

  /** Replace a field template */
  adminFieldTemplatePut(
    name: string,
    template: string,
    body: FieldTemplateWrite,
    headers: { readonly ifMatch?: string; readonly ifNoneMatch?: "*" } = {},
    options?: CallOptions,
  ): Promise<FieldTemplate> {
    return this.#transport.call({
      operation: "admin_field_template_put",
      method: "PUT",
      path: \`/admin/targets/\${encodeURIComponent(name)}/templates/\${encodeURIComponent(template)}\`,
      body,
      headers: { "If-Match": headers.ifMatch, "If-None-Match": headers.ifNoneMatch },
      signal: options?.signal,
    }) as Promise<FieldTemplate>;
  }

  /** A recording's bytes */
  recordingBody(id: string, query: RecordingBodyQuery = {}, options?: CallOptions): Promise<Response> {
    return this.#transport.call({
      operation: "recording_body",
      method: "GET",
      path: \`/recordings/\${encodeURIComponent(id)}/body\`,
      query,
      raw: "application/vnd.salsa.records, video/mp4",
      signal: options?.signal,
    }) as Promise<Response>;
  }

  /** Transcribe a clip said aloud */
  speechTranscribe(data: Blob, options?: CallOptions): Promise<SpeechTranscript> {
    return this.#transport.call({
      operation: "speech_transcribe",
      method: "POST",
      path: "/speech/transcriptions",
      data: { body: data, type: data.type || "audio/webm" },
      signal: options?.signal,
      progress: options?.progress,
    }) as Promise<SpeechTranscript>;
  }
}
`;

test("the class's methods are one string, a line each: its name, method, path, parameters and type", () => {
  const out = apiAsTable(`const X = 1;\n${apiWithoutOperationIds(TABLE_CLASS)}`);
  assert.ok(out.startsWith(`const X = 1;\nconst METHODS = ${JSON.stringify(
    [
      'targetGet GET /targets/{} -',
      'adminFieldTemplatePut PUT /admin/targets/{}/templates/{} bH',
      'recordingBody GET /recordings/{}/body q application/vnd.salsa.records, video/mp4',
      'speechTranscribe POST /speech/transcriptions D audio/webm',
    ].join('|'),
  )};\n\nexport class Api {`), out);
  assert.ok(!out.includes('targetGet(') && out.includes('static {'), out);
});

test('a member the table has no way to say fails the build', () => {
  const plain = apiWithoutOperationIds(TABLE_CLASS);
  const refused = (code: string, why: RegExp) => assert.throws(() => apiAsTable(code), why);
  refused(plain.replace('      signal: options?.signal,\n    }) as Promise<Target>', '      signal: options?.signal,\n      cache: "no-store",\n    }) as Promise<Target>'), /targetGet: a field "cache: \\"no-store\\","/);
  refused(plain.replace('query: RecordingBodyQuery = {}, options?: CallOptions', 'options?: CallOptions, query: RecordingBodyQuery = {}'), /recordingBody: options that are not its last parameter/);
  refused(plain.replace('/body`,', '/body|x`,'), /recordingBody: a path "\/recordings\/\{\}\/body\|x"/);
  refused(plain.replace('  /** A target */', '  get transport(): Transport {\n    return this.#transport;\n  }\n\n  /** A target */'), /a member the app's build can't read/);
  refused(plain.replace('export class Api {', 'export class Api extends Base {'), /doesn't end with its Api class/);
});

/** A module of `code` (TypeScript) to import. */
async function moduleOf(code: string): Promise<Record<string, unknown>> {
  const { code: js, errors } = transformSync('api.ts', code, { lang: 'ts' });
  assert.deepEqual(errors, []);
  return (await import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`)) as Record<string, unknown>;
}

test("@salsa/api's own module as a table: each method asks the transport for what the generated one does, key for key", async () => {
  const file = path.join(import.meta.dirname, '..', 'packages', 'api', 'src', 'api.ts');
  const generated = apiWithoutOperationIds(apiWithoutMethods(readFileSync(file, 'utf8'), API_LEFT_OUT));
  type Made = new (transport: { call(request: unknown): Promise<unknown> }) => Record<string, (...args: unknown[]) => Promise<unknown>>;
  const [before, after] = (await Promise.all([moduleOf(generated), moduleOf(apiAsTable(generated))])).map((m) => m['Api'] as Made);
  const names = Object.getOwnPropertyNames(before!.prototype).filter((n) => n !== 'constructor');
  assert.ok(names.length > 100, String(names.length));
  assert.deepEqual(Object.getOwnPropertyNames(after!.prototype).filter((n) => n !== 'constructor').sort(), [...names].sort());
  /** What a call of `name` with `args` asks of the transport, or the error it throws. */
  const asked = (made: Made, name: string, args: unknown[]): unknown => {
    let request: unknown = null;
    try {
      void new made({ call: (r) => ((request = r), Promise.resolve()) })[name]!(...args);
    } catch (e) {
      return `throws ${(e as Error).constructor.name}`;
    }
    return request;
  };
  // Each argument something every parameter reads differently: a path's text, a query, a body, the
  // bytes and their type, the preconditions, the options.
  const arg = (i: number) => ({ i, type: i === 1 ? '' : `type/${i}`, ifMatch: `"m${i}"`, ifNoneMatch: '*', signal: `signal ${i}`, progress: `progress ${i}`, toString: () => `a b/${i}` });
  // Named short, all but the ones the app tells by name: the same requests, by the short names.
  const short = shortNames(names, new Map(names.map((n, i) => [n, 1 + (i % 7)])), new Set(['me']), toldByName);
  assert.ok(short.size > 100 && !short.has('me') && !short.has('launchCreate') && !short.has('recordingCast'), String(short.size));
  const brief = (await moduleOf(apiAsTable(generated, short)))['Api'] as Made;
  assert.deepEqual(Object.getOwnPropertyNames(brief.prototype).filter((n) => n !== 'constructor').sort(), names.map((n) => short.get(n) ?? n).sort());
  for (const name of names) {
    for (const args of [[0, 1, 2, 3, 4, 5].map(arg), [], [arg(0)], [arg(1)], [arg(0), arg(1)], [arg(0), undefined, arg(2)]]) {
      assert.deepStrictEqual(asked(after!, name, args), asked(before!, name, args), `${name}(${args.length} arguments)`);
      assert.deepStrictEqual(asked(brief, short.get(name) ?? name, args), asked(before!, name, args), `${name} as ${short.get(name)}(${args.length} arguments)`);
    }
  }
});

test("a method's name is short when only calls say it: the most called a letter, none a method's own name", () => {
  assert.deepEqual(apiMethodNames(`const X = 1;\n${TABLE_CLASS}`), ['targetGet', 'adminFieldTemplatePut', 'recordingBody', 'speechTranscribe']);
  assert.throws(() => apiMethodNames('export class Other {}'), /no Api class/);
  const names = ['a', 'targetGet', 'targetList', 'me', 'launchCreate', 'recordingCast', 'adminPolicyPut', 'neverCalled'];
  const calls = new Map([['targetGet', 2], ['targetList', 5], ['me', 9], ['launchCreate', 3], ['recordingCast', 4], ['adminPolicyPut', 5], ['a', 1]]);
  // `me` is said another way, the launch and the recording's are told by name, one is never called,
  // and `a` is a method's name already: the first letter free is `b`.
  assert.deepEqual([...shortNames(names, calls, new Set(['me']), toldByName)], [['targetList', 'b'], ['adminPolicyPut', 'c'], ['targetGet', 'd'], ['a', 'e']]);
  const many = Array.from({ length: 60 }, (_, i) => `method${i}`);
  const all = shortNames(many, new Map(many.map((n) => [n, 1])), new Set(), () => false);
  assert.deepEqual([all.get('method0'), all.get('method51'), all.get('method52'), all.get('method59')], ['a', 'Z', 'aa', 'ah']);
});

test('nameUses tells a call of a name from every other way a module says it', () => {
  const names = new Set(['targetGet', 'targetList', 'me', 'runStop', 'skillPut', 'chatLinkGet', 'adminMailGet', 'passkeyList', 'launchCreate', 'runList', 'approvalGet']);
  const code = [
    "import { api } from './api.ts';",
    'api.targetGet(name).then((t) => api?.targetList({ q: t.name }));',
    'const { me } = props;',
    "const calls = { runStop: () => api.runStop(id) };",
    "type Launch = Pick<Api, 'launchCreate'>;",
    'function f(a: LaunchApi) { return a.launchCreate(body); }',
    "api['skillPut'](name); const text = `the chatLinkGet call`; /adminMailGet/.test(x);",
    'class C { passkeyList() {} }',
    '// approvalGet in a comment says nothing',
    'const el = <List runList={rows} />;',
  ].join('\n');
  const uses = nameUses('/app/m.tsx', code, names);
  assert.deepEqual(uses.calls.map((c) => [c.name, code.slice(c.start, c.end)]), [['targetGet', 'targetGet'], ['targetList', 'targetList'], ['runStop', 'runStop'], ['launchCreate', 'launchCreate']]);
  assert.deepEqual([...uses.other].sort(), ['adminMailGet', 'chatLinkGet', 'launchCreate', 'me', 'passkeyList', 'runList', 'runStop', 'skillPut']);
  assert.equal(
    withShortCalls(code, uses.calls, new Map([['targetGet', 'a'], ['targetList', 'b']])).split('\n')[1],
    'api.a(name).then((t) => api?.b({ q: t.name }));',
  );
  assert.throws(() => nameUses('/app/m.ts', 'const = ;', names), /\/app\/m\.ts: /);
});

test("the plugin names the methods short in the table and at their calls, and fails a bundle that still says one's name", () => {
  type Hooks = {
    buildStart(this: { error(message: string): never }): void;
    transform(this: { error(message: string): never }, code: string, id: string): { code: string } | null;
    generateBundle(this: { error(message: string): never }, options: unknown, bundle: Record<string, { type: string; fileName: string; code?: string }>): void;
  };
  const dir = mkdtempSync(path.join(tmpdir(), 'api-methods-'));
  try {
    const [app, api] = [path.join(dir, 'app', 'src'), path.join(dir, 'packages', 'api', 'src')];
    mkdirSync(app, { recursive: true });
    mkdirSync(api, { recursive: true });
    const generated = `const X = 1;\n${TABLE_CLASS}`;
    const view = "api.targetGet(name);\napi.speechTranscribe(clip).then(() => api.targetGet(other));\napi.recordingBody(id);\nconst source = { adminFieldTemplatePut: () => api.adminFieldTemplatePut(a, b, c) };\n";
    writeFileSync(path.join(api, 'api.ts'), generated);
    writeFileSync(path.join(app, 'view.ts'), view);
    // A test's own calls are no module of the build.
    writeFileSync(path.join(app, 'view.test.ts'), 'const speechTranscribe = 1;\n');
    const build = { error: (message: string): never => { throw new Error(message); } };
    const plugin = apiMethodsLeftOut([], { sources: [app, api], named: toldByName }) as unknown as Hooks;
    plugin.buildStart.call(build);
    // targetGet has two calls, speechTranscribe one; the recording's is told by name, and the
    // template's is a key of an object too.
    const table = plugin.transform.call(build, generated, path.join(api, 'api.ts'))!.code;
    assert.ok(table.includes('"a GET /targets/{} -|adminFieldTemplatePut PUT /admin/targets/{}/templates/{} bH|recordingBody GET /recordings/{}/body q application/vnd.salsa.records, video/mp4|b POST /speech/transcriptions D audio/webm"'), table);
    assert.equal(
      plugin.transform.call(build, view, path.join(app, 'view.ts'))!.code,
      'api.a(name);\napi.b(clip).then(() => api.a(other));\napi.recordingBody(id);\nconst source = { adminFieldTemplatePut: () => api.adminFieldTemplatePut(a, b, c) };\n',
    );
    // A module that says none of them, and one outside the sources, are left alone.
    assert.equal(plugin.transform.call(build, 'export const x = 1;', path.join(app, 'other.ts')), null);
    assert.equal(plugin.transform.call(build, 'api.targetGet(name);', path.join(dir, 'elsewhere', 'm.ts')), null);
    // One that says a short method's name another way since the sources were read fails the build.
    assert.throws(() => plugin.transform.call(build, 'const targetGet = 1;', path.join(app, 'new.ts')), /says targetGet, which the build names short, and not as a call/);
    const chunk = (code: string) => ({ 'assets/ds.js': { type: 'chunk', fileName: 'assets/ds.js', code }, 'index.html': { type: 'asset', fileName: 'index.html' } });
    plugin.generateBundle.call(build, {}, chunk('x.a(1);x.targetGetter;x.recordingBody(2);'));
    assert.throws(() => plugin.generateBundle.call(build, {}, chunk('x.a(1);y.speechTranscribe(2);')), /assets\/ds\.js says speechTranscribe: the build named the method short/);
    // Sources with no generated module are refused.
    const none = apiMethodsLeftOut([], { sources: [app], named: toldByName }) as unknown as Hooks;
    assert.throws(() => none.buildStart.call(build), /hold no packages\/api\/src\/api\.ts/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
