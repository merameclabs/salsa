// A session's file transfers: parts that end up whole and in order whatever breaks on the way, offers
// the remote computer reads as it likes, and what the page is told, against a stand-in for Salsa.

import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { afterEach, beforeEach, test } from 'node:test';

import { type FileMove, FileMoves, Pace, type Picked, Rate } from './file-transfers.ts';

const SESSION = 's-000000000000000000000001';
const PART = 1024 * 1024;
const real = { fetch: globalThis.fetch, xhr: (globalThis as { XMLHttpRequest?: unknown }).XMLHttpRequest };

interface HeldFile {
  name: string;
  size: number;
  offset: number;
  until: number;
  state: string;
  bytes: Uint8Array[];
  error?: { code: string; detail: string };
}
interface Held {
  id: string;
  direction: string;
  way: string;
  name: string;
  state: string;
  files: HeldFile[];
  url?: string;
}

/** Salsa's stand-in: the transfers of one session, and the faults a test asks for. */
class Salsa {
  transfers = new Map<string, Held>();
  calls: string[] = [];
  parts: { from: number; size: number }[] = [];
  /** Called as a transfer is made, before the page has the answer. */
  onMade: (t: Held) => void = () => {};
  /** The next parts to lose: 'before' never arrives, 'after' arrives and its answer is lost. */
  faults: ('before' | 'after' | number)[] = [];
  /** Each part waits for this. */
  hold: Promise<void> | null = null;
  partBytes = PART;
  out = 0;
  most = 0;

  view(t: Held) {
    return {
      ...t,
      part_bytes: this.partBytes,
      size: t.files.reduce((n, f) => n + f.size, 0),
      bytes: t.files.reduce((n, f) => n + f.offset, 0),
      files: t.files.map(({ bytes: _, ...f }, index) => ({ ...f, index, path: `/home/alice/${f.name}` })),
    };
  }

  json(method: string, path: string, body: unknown): { status: number; body?: unknown } {
    this.calls.push(`${method} ${path}`);
    const [, id] = /^\/transfers\/([^/]+)$/.exec(path) ?? [];
    if (path === '/transfers' && method === 'POST') {
      const ask = body as { direction: string; way: string; paths?: string[]; files?: { name: string; size: number; kind?: string }[] };
      const t: Held = {
        id: `t-${this.transfers.size + 1}`,
        direction: ask.direction,
        way: ask.way,
        name: ask.files?.[0]?.name ?? ask.paths?.[0]?.split('/').at(-1) ?? 'copied',
        state: ask.way === 'folder' && ask.direction === 'upload' ? 'going' : 'waiting',
        files: (ask.files ?? []).map((f) => ({ name: f.name, size: f.size, offset: 0, until: ask.way === 'folder' ? f.size : 0, state: f.kind === 'folder' ? 'done' : 'going', bytes: [] })),
      };
      if (ask.direction === 'download') t.url = `/api/v1/live-sessions/${SESSION}/transfers/${t.id}/data`;
      this.transfers.set(t.id, t);
      this.settle(t);
      this.onMade(t);
      return { status: 201, body: this.view(t) };
    }
    const cancel = /^\/transfers\/([^/]+)\/cancel$/.exec(path);
    if (path === '/transfers') return { status: 200, body: { items: [...this.transfers.values()].map((t) => this.view(t)) } };
    const t = this.transfers.get(cancel?.[1] ?? id ?? '');
    if (t === undefined) return { status: 404, body: { code: 'not_found', detail: 'no such transfer' } };
    if (cancel !== null) {
      t.state = 'cancelled';
      return { status: 204 };
    }
    return { status: 200, body: this.view(t) };
  }

  settle(t: Held) {
    if (t.direction === 'upload' && t.files.every((f) => f.state !== 'going')) t.state = t.files.some((f) => f.state === 'failed') ? 'failed' : 'done';
  }

  put(path: string, bytes: Uint8Array): { status: number; body: unknown } {
    const [, id, index, offset] = /^\/transfers\/([^/]+)\/files\/(\d+)\?offset=(\d+)$/.exec(path)!;
    const t = this.transfers.get(id!)!;
    const f = t.files[Number(index)]!;
    if (Number(offset) !== f.offset) return { status: 409, body: { code: 'precondition_failed', detail: 'another offset' } };
    f.bytes.push(bytes);
    f.offset += bytes.length;
    this.parts.push({ from: Number(offset), size: bytes.length });
    if (f.offset === f.size) f.state = 'done';
    this.settle(t);
    return { status: 200, body: { offset: f.offset, until: f.until, state: f.state } };
  }

  /** A part as the server takes it: one ahead of the file waits for those before it. */
  async part(path: string, bytes: Uint8Array): Promise<{ status: number; body: unknown }> {
    const [, id, index, offset] = /^\/transfers\/([^/]+)\/files\/(\d+)\?offset=(\d+)$/.exec(path)!;
    for (let i = 0; i < 50 && Number(offset) > (this.transfers.get(id!)?.files[Number(index)]?.offset ?? 0); i++) await later(2);
    return this.put(path, bytes);
  }
}

const later = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
let salsa: Salsa;
let moves: FileMoves;
let opened: string[];

beforeEach(() => {
  salsa = new Salsa();
  opened = [];
  const base = `/api/v1/live-sessions/${SESSION}`;
  globalThis.fetch = (async (url: string, init: RequestInit) => {
    const { status, body } = salsa.json(init.method!, url.slice(base.length), init.body === undefined ? undefined : JSON.parse(init.body as string));
    return new Response(body === undefined ? null : JSON.stringify(body), { status });
  }) as typeof fetch;
  class FakeXhr {
    status = 0;
    responseText = '';
    upload: { onprogress: ((e: { loaded: number }) => void) | null } = { onprogress: null };
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    onloadend: (() => void) | null = null;
    #url = '';
    #over = false;
    open(_: string, url: string) {
      this.#url = url.slice(base.length);
    }
    setRequestHeader() {}
    abort() {
      if (this.#over) return;
      this.#over = true;
      salsa.out--;
      this.onabort?.();
    }
    #end(how: (() => void) | null) {
      if (this.#over) return;
      this.#over = true;
      salsa.out--;
      how?.();
      this.onloadend?.();
    }
    async send(body: Blob) {
      salsa.most = Math.max(salsa.most, ++salsa.out);
      const fault = salsa.faults.shift();
      const bytes = new Uint8Array(await body.arrayBuffer());
      await salsa.hold;
      if (this.#over) return;
      this.upload.onprogress?.({ loaded: bytes.length });
      if (fault === 'before') return this.#end(this.onerror);
      if (typeof fault === 'number') {
        this.status = fault;
        return this.#end(this.onload);
      }
      const answer = await salsa.part(this.#url, bytes);
      if (fault === 'after') return this.#end(this.onerror);
      this.status = answer.status;
      this.responseText = JSON.stringify(answer.body);
      this.#end(this.onload);
    }
  }
  const g = globalThis as Record<string, unknown>;
  g['XMLHttpRequest'] = FakeXhr;
  g['location'] = new URL('https://salsa.example/app/');
  g['document'] = {
    createElement: () => ({ click(this: { href: string }) { opened.push(this.href); }, remove() {} }),
    body: { append() {} },
  };
  moves = new FileMoves(SESSION, () => Promise.resolve({ url: `/api/v1/live-sessions/${SESSION}`, authorization: null }));
});
afterEach(() => {
  moves.close();
  globalThis.fetch = real.fetch;
  const g = globalThis as Record<string, unknown>;
  g['XMLHttpRequest'] = real.xhr;
  delete g['location'];
  delete g['document'];
});

const pick = (...files: [string, Uint8Array][]): Picked => ({ files: files.map(([name, bytes]) => ({ name, file: new File([bytes as BlobPart], name.split('/').at(-1)!, { lastModified: 1 }) })), folders: [] });
const now = (id = 1): FileMove => moves.list.find((m) => m.id === id)!;
async function until(what: () => boolean, ms = 8000): Promise<void> {
  for (const end = Date.now() + ms; !what(); await later(5)) if (Date.now() > end) assert.fail(`never: ${what.toString()}; ${JSON.stringify(moves.list)}`);
}
const sha = (parts: Uint8Array[]) => createHash('sha256').update(Buffer.concat(parts)).digest('hex');

test('a file goes as parts of at most the size the server takes, in order, and is whole', async () => {
  const bytes = randomBytes(5 * PART + 1);
  moves.upload(pick(['a.bin', bytes]), { path: '/srv' });
  await until(() => now().state === 'done');
  const held = salsa.transfers.get('t-1')!.files[0]!;
  assert.equal(sha(held.bytes), sha([bytes]));
  assert.ok(salsa.parts.every((p) => p.size <= PART));
  assert.deepEqual([now().done, now().total, now().path], [bytes.length, bytes.length, '/home/alice/a.bin']);
});

test('an empty file is one empty part, and a folder with none in it is made', async () => {
  moves.upload({ files: [{ name: 'photos/none.txt', file: new File([], 'none.txt') }], folders: ['photos/empty'] });
  await until(() => now().state === 'done');
  assert.deepEqual(salsa.parts, [{ from: 0, size: 0 }]);
  assert.equal(now().name, 'photos');
});

test('a part that never arrives, and one whose answer is lost, are made good from where the server is', async () => {
  const bytes = randomBytes(6 * PART + 7);
  salsa.faults = ['before', 'after', 503];
  const states = new Set<string>();
  moves.addEventListener('change', () => states.add(now().state));
  moves.upload(pick(['a.bin', bytes]));
  await until(() => now().state === 'done', 15_000);
  assert.equal(sha(salsa.transfers.get('t-1')!.files[0]!.bytes), sha([bytes]));
  assert.ok(states.has('retrying'));
});

test('a refusal ends it with the server’s code and words', async () => {
  salsa.faults = [413];
  moves.upload(pick(['a.bin', randomBytes(10)]));
  await until(() => now().state === 'failed');
  assert.equal(now().error?.code, 'http_413');
  // Nothing of it waits there, to come back after a reload.
  await until(() => salsa.transfers.get('t-1')!.state === 'cancelled');
});

test('a file that can no longer be read here says so, rather than trying for ever', async () => {
  const file = new File([randomBytes(10)], 'moved.txt');
  const slice = () => ({ size: 1, arrayBuffer: () => Promise.reject(new DOMException('gone', 'NotReadableError')) }) as unknown as Blob;
  file.slice = slice;
  // The browser's request breaks as the network does.
  (globalThis as { XMLHttpRequest: { prototype: { send: () => void } } }).XMLHttpRequest.prototype.send = function (this: { onerror: () => void }) {
    queueMicrotask(() => this.onerror());
  };
  moves.upload({ files: [{ name: 'moved.txt', file }], folders: [] });
  await until(() => now().state === 'failed');
  assert.equal(now().error?.code, 'changed_here');
});

test('pause stops what is on its way; resume goes on from what the server has', async () => {
  const bytes = randomBytes(4 * PART);
  let free = () => {};
  const put = salsa.put.bind(salsa);
  // The first part arrives; those after it are held on their way.
  salsa.put = (path, part) => {
    salsa.hold ??= new Promise((resolve) => (free = resolve));
    return put(path, part);
  };
  moves.upload(pick(['a.bin', bytes]));
  await until(() => salsa.parts.length === 1);
  await until(() => salsa.out > 0);
  moves.pause(1);
  assert.equal(now().state, 'paused');
  assert.equal(salsa.out, 0);
  salsa.put = put;
  salsa.hold = null;
  free();
  moves.resume(1);
  await until(() => now().state === 'done');
  assert.equal(sha(salsa.transfers.get('t-1')!.files[0]!.bytes), sha([bytes]));
});

test('cancel ends it here and there', async () => {
  salsa.hold = new Promise(() => {});
  moves.upload(pick(['a.bin', randomBytes(4 * PART)]));
  await until(() => salsa.out > 0);
  assert.ok(moves.unfinished);
  moves.cancel(1);
  assert.equal(now().state, 'cancelled');
  await until(() => salsa.transfers.get('t-1')!.state === 'cancelled');
  assert.equal(moves.unfinished, false);
  moves.dismiss(1);
  assert.deepEqual(moves.list, []);
});

test('many small files go several at once, over at most four requests', async () => {
  const files = Array.from({ length: 40 }, (_, i) => [`photos/${i}.jpg`, randomBytes(1000 + i)] as [string, Uint8Array]);
  moves.upload(pick(...files));
  await until(() => now().state === 'done');
  assert.deepEqual([now().name, now().count], ['photos', 40]);
  assert.ok(salsa.most > 1 && salsa.most <= 4, `${salsa.most} at once`);
  for (const [i, [, bytes]] of files.entries()) assert.equal(sha(salsa.transfers.get('t-1')!.files[i]!.bytes), sha([bytes]));
});

test('a folder of more files than one transfer takes goes as several, one row', async () => {
  const empty = new File([], 'x');
  const files = Array.from({ length: 10_001 }, (_, i) => ({ name: `big/${i}`, file: empty }));
  // (The stand-in's files are in as they are made: what is tested is the split.)
  const make = salsa.json.bind(salsa);
  salsa.json = (method, path, body) => {
    const answer = make(method, path, body);
    if (method === 'POST') for (const t of salsa.transfers.values()) for (const f of t.files) f.state = 'done';
    for (const t of salsa.transfers.values()) salsa.settle(t);
    return answer;
  };
  moves.upload({ files, folders: [] });
  await until(() => now().state === 'done');
  assert.deepEqual([...salsa.transfers.values()].map((t) => t.files.length), [10_000, 1]);
  assert.equal(moves.list.length, 1);
});

test('files that were there already: the rest go, and trying again with an answer sends only those', async () => {
  const make = salsa.json.bind(salsa);
  const asked: unknown[] = [];
  salsa.json = (method, path, body) => {
    const answer = make(method, path, body);
    if (method === 'POST') {
      asked.push((body as { if_exists: string }).if_exists);
      const f = salsa.transfers.get('t-1')!.files[1]!;
      f.state = 'failed';
      f.error = { code: 'exists', detail: 'b.txt is there already' };
      if (salsa.transfers.size === 1) return { ...answer, body: salsa.view(salsa.transfers.get('t-1')!) };
    }
    return answer;
  };
  moves.upload(pick(['a.txt', randomBytes(5)], ['b.txt', randomBytes(6)]));
  await until(() => now().state === 'done');
  assert.deepEqual(now().failed, [{ name: 'b.txt', code: 'exists', message: 'b.txt is there already' }]);
  moves.resume(1, 'keep_both');
  await until(() => now().state === 'done');
  assert.deepEqual(asked, ['fail', 'keep_both']);
  assert.deepEqual(salsa.transfers.get('t-2')!.files.map((f) => f.name), ['b.txt']);
  assert.deepEqual(now().failed, []);
});

/** Has the server find `names` there already, unless it is told what to do with them. */
function taken(...names: string[]): { made: { names: string[]; ifExists: string }[] } {
  const made: { names: string[]; ifExists: string }[] = [];
  const make = salsa.json.bind(salsa);
  salsa.json = (method, path, body) => {
    const ask = body as { if_exists: string; files: { name: string }[] };
    if (method === 'POST' && path === '/transfers') made.push({ names: ask.files.map((f) => f.name), ifExists: ask.if_exists });
    return make(method, path, body);
  };
  const put = salsa.put.bind(salsa);
  salsa.put = (path, bytes) => {
    const [, id, index] = /^\/transfers\/([^/]+)\/files\/(\d+)/.exec(path)!;
    const t = salsa.transfers.get(id!)!;
    const f = t.files[Number(index)]!;
    if (!names.includes(f.name) || made.at(-1)!.ifExists !== 'fail') return put(path, bytes);
    f.state = 'failed';
    f.error = { code: 'exists', detail: `${f.name} is there already` };
    salsa.settle(t);
    return { status: 412, body: { code: 'exists', detail: `${f.name} is there already` } };
  };
  return { made };
}

test('a name that is taken stops that file alone, is the one named, and is all an answer is for', async () => {
  const { made } = taken('c2.txt');
  const movie = randomBytes(5 * PART);
  moves.upload(pick(['movie.bin', movie], ['c2.txt', randomBytes(6)], ['movie2.bin', movie]));
  await until(() => now().state === 'done');
  assert.deepEqual(now().failed.map((f) => f.name), ['c2.txt']);
  assert.deepEqual(salsa.transfers.get('t-1')!.files.map((f) => f.state), ['done', 'failed', 'done']);
  assert.equal(sha(salsa.transfers.get('t-1')!.files[0]!.bytes), sha([movie]));
  moves.resume(1, 'replace');
  assert.deepEqual([now().name, now().count, now().total], ['c2.txt', 1, 6]);
  await until(() => now().state === 'done');
  assert.deepEqual(made, [{ names: ['movie.bin', 'c2.txt', 'movie2.bin'], ifExists: 'fail' }, { names: ['c2.txt'], ifExists: 'replace' }]);
});

test('with every name taken nothing went, and each is named', async () => {
  const { made } = taken('a.txt', 'b.txt');
  moves.upload(pick(['a.txt', randomBytes(5)], ['b.txt', randomBytes(6)]));
  await until(() => now().state === 'failed');
  assert.deepEqual([now().error?.code, now().failed.map((f) => f.name)], ['exists', ['a.txt', 'b.txt']]);
  moves.resume(1, 'keep_both');
  await until(() => now().state === 'done');
  assert.deepEqual(made.at(-1), { names: ['a.txt', 'b.txt'], ifExists: 'keep_both' });
});

test('what had gone before the whole stopped isn’t sent again', async () => {
  const { made } = taken();
  const json = salsa.json.bind(salsa);
  let ended = false;
  salsa.json = (method, path, body) => (ended && /^\/transfers\/t-1$/.test(path) ? { status: 404, body: { code: 'not_found', detail: 'gone' } } : json(method, path, body));
  const put = salsa.put.bind(salsa);
  salsa.put = (path, bytes) => {
    if (ended || path.includes('/files/0')) return put(path, bytes);
    ended = true;
    return { status: 404, body: { code: 'not_found', detail: 'gone' } };
  };
  moves.upload(pick(['a.txt', randomBytes(5)], ['b.bin', randomBytes(3 * PART)]));
  await until(() => now().state === 'failed');
  assert.equal(now().error?.code, 'ended');
  moves.resume(1);
  await until(() => now().state === 'done');
  assert.deepEqual(made.at(-1)!.names, ['b.bin']);
});

test('an offer sends nothing until the remote computer reads it, and then from where it reads', async () => {
  const bytes = randomBytes(3 * PART);
  moves.upload(pick(['a.bin', bytes]), { way: 'clipboard' });
  await until(() => salsa.transfers.size === 1 && now().state === 'waiting');
  await later(30);
  assert.equal(salsa.parts.length, 0);
  const t = salsa.transfers.get('t-1')!;
  const f = t.files[0]!;
  f.until = 1000;
  moves.notice({ type: 'wanted', transfer: 't-1', file: 0, offset: 0, until: 1000 });
  await until(() => f.offset === 1000);
  // A seek: the remote computer reads the end first.
  f.offset = 2 * PART;
  f.until = 2 * PART + 500;
  moves.notice({ type: 'wanted', transfer: 't-1', file: 0, offset: f.offset, until: f.until });
  await until(() => f.offset === 2 * PART + 500);
  assert.deepEqual(salsa.parts, [{ from: 0, size: 1000 }, { from: 2 * PART, size: 500 }]);
  assert.equal(sha([f.bytes[1]!]), sha([bytes.subarray(2 * PART, 2 * PART + 500)]));
  t.state = 'done';
  moves.notice({ type: 'changed', transfer: 't-1', state: 'done', bytes: bytes.length, size: bytes.length });
  await until(() => now().state === 'done');
});

test('an offer read whole is read again, in one that goes on, one that is over and one off the list', async () => {
  const a = randomBytes(1000);
  moves.upload(pick(['a.bin', a], ['b.bin', randomBytes(1000)]), { way: 'clipboard' });
  await until(() => salsa.transfers.size === 1 && now().state === 'waiting');
  const t = salsa.transfers.get('t-1')!;
  const [f, g] = t.files as [HeldFile, HeldFile];
  const read = async (file: HeldFile) => {
    const index = t.files.indexOf(file);
    Object.assign(file, { offset: 0, until: 1000, state: 'going', bytes: [] });
    t.state = 'going';
    moves.notice({ type: 'wanted', transfer: 't-1', file: index, offset: 0, until: 1000 });
    await until(() => file.offset === 1000);
  };
  const over = async () => {
    t.state = 'done';
    moves.notice({ type: 'changed', transfer: 't-1', state: 'done', bytes: 2000, size: 2000 });
    await until(() => now().state === 'done');
  };
  await read(f);
  await read(f);
  await read(g);
  await over();
  await read(f);
  assert.equal(now().state, 'going');
  assert.equal(sha(f.bytes), sha([a]));
  await over();
  moves.dismiss(1);
  assert.deepEqual(moves.list, []);
  await read(g);
  assert.equal(now().name, 'a.bin');
  await over();
  assert.ok(!salsa.calls.includes('POST /transfers/t-1/cancel'));
});

test('an offer the clipboard lost is over in words, and goes on when it is read from the drive', async () => {
  const a = randomBytes(1000);
  moves.upload(pick(['in/a.bin', a]), { way: 'clipboard' });
  await until(() => salsa.transfers.size === 1 && now().state === 'waiting');
  const t = salsa.transfers.get('t-1')!;
  const file = t.files[0]!;
  const error = { code: 'unsupported', detail: 'this desktop can’t paste folders' };
  Object.assign(file, { state: 'failed', error });
  Object.assign(t, { state: 'failed', error });
  moves.notice({ type: 'changed', transfer: 't-1', state: 'failed', bytes: 0, size: 1000 });
  await until(() => now().state === 'failed');
  assert.deepEqual(now().error, { code: error.code, message: error.detail });
  Object.assign(file, { offset: 0, until: 1000, state: 'going', error: null });
  Object.assign(t, { state: 'going', error: null });
  moves.notice({ type: 'wanted', transfer: 't-1', file: 0, offset: 0, until: 1000 });
  await until(() => file.offset === 1000);
  assert.deepEqual([now().state, now().error], ['going', null]);
  assert.equal(sha(file.bytes), sha([a]));
});

test('what is said of a transfer before its id has come is heard once it has', async () => {
  salsa.onMade = (t) => {
    if (t.direction === 'download') moves.notice({ type: 'changed', transfer: t.id, state: 'waiting', bytes: 0, size: 10 });
    else {
      moves.notice({ type: 'wanted', transfer: t.id, file: 0, offset: 0, until: 1000 });
      salsa.transfers.get(t.id)!.files[0]!.until = 0;
    }
  };
  moves.upload(pick(['a.bin', randomBytes(PART)]), { way: 'clipboard' });
  await until(() => salsa.transfers.get('t-1')?.files[0]!.offset === 1000);
  assert.ok(!salsa.calls.includes('POST /transfers/t-1/cancel'));
  moves.download({ paths: ['/srv/a.txt'] });
  await until(() => opened.length === 1);
  await later(20);
  assert.equal(opened.length, 1);
  assert.equal(moves.list.length, 2);
});

test('a download made elsewhere in the session is not this page’s to open', async () => {
  salsa.json('POST', '/transfers', { direction: 'download', way: 'folder', paths: ['/srv/a.txt'] });
  moves.notice({ type: 'changed', transfer: 't-1', state: 'waiting', bytes: 0, size: 10 });
  await later(20);
  assert.deepEqual([opened, moves.list], [[], []]);
});

test('what the remote computer asks of a transfer this page doesn’t have is refused at once', async () => {
  moves.notice({ type: 'wanted', transfer: 't-old', file: 0, offset: 0, until: 10 });
  await until(() => salsa.calls.includes('POST /transfers/t-old/cancel'));
});

test('a download is opened once as the browser’s own, and its progress is the server’s', async () => {
  moves.download({ paths: ['/srv/report.pdf'] });
  await until(() => opened.length === 1);
  assert.deepEqual(opened, [`https://salsa.example/api/v1/live-sessions/${SESSION}/transfers/t-1/data`]);
  assert.deepEqual([now().name, now().state], ['report.pdf', 'waiting']);
  moves.notice({ type: 'changed', transfer: 't-1', state: 'going', bytes: 50, size: 100 });
  await until(() => now().state === 'going');
  assert.deepEqual([now().done, now().total], [50, 100]);
  salsa.transfers.get('t-1')!.state = 'done';
  moves.notice({ type: 'changed', transfer: 't-1', state: 'done', bytes: 100, size: 100 });
  await until(() => now().state === 'done');
  assert.equal(opened.length, 1);
});

test('transfers that go with their session say it ended, not that the file is missing', async () => {
  let release = () => {};
  salsa.hold = new Promise<void>((resolve) => (release = resolve));
  salsa.faults = [404];
  const ids = [moves.upload(pick(['a.bin', randomBytes(10)])).id, moves.download({ paths: ['/home/alice/report.pdf'] }).id];
  await until(() => salsa.transfers.size === 2 && salsa.out === 1);
  salsa.transfers.clear();
  release();
  moves.refresh();
  await until(() => ids.every((id) => now(id).state === 'failed'));
  assert.deepEqual(ids.map((id) => now(id).error?.code), ['ended', 'ended']);
});

test('after a reload, an upload goes on once the same file is chosen again, and no other', async () => {
  const bytes = randomBytes(3 * PART);
  salsa.transfers.set('t-1', {
    id: 't-1', direction: 'upload', way: 'folder', name: 'a.bin', state: 'paused',
    files: [{ name: 'a.bin', size: bytes.length, offset: PART, until: bytes.length, state: 'going', bytes: [bytes.subarray(0, PART)] }],
  });
  assert.equal(await moves.recover(), 1);
  assert.deepEqual([now().state, now().done], ['stranded', PART]);
  assert.equal(moves.give(1, pick(['a.bin', randomBytes(8)])), false);
  assert.equal(moves.give(1, pick(['a.bin', bytes])), true);
  await until(() => now().state === 'done');
  assert.equal(salsa.parts[0]!.from, PART);
  assert.equal(sha(salsa.transfers.get('t-1')!.files[0]!.bytes), sha([bytes]));
});

test('what was copied there is known from the session, and one copy replaces another', () => {
  const copied = { way: 'clipboard', count: 3, names: ['a', 'b', 'c'], bytes: 10 } as const;
  moves.notice({ type: 'copied', offer: '1', ...copied });
  moves.notice({ type: 'copied', offer: '900', ...copied, way: 'drive' });
  moves.notice({ type: 'copied', offer: '2', ...copied });
  assert.deepEqual(moves.copied.map((c) => c.offer), ['900', '2']);
  moves.notice({ type: 'gone', offer: '2' });
  assert.deepEqual(moves.copied.map((c) => c.offer), ['900']);
});

test('a slow link has one small part on its way; a fast one, several large ones', (t) => {
  t.mock.method(performance, 'now', () => at);
  let at = 10_000;
  const run = (bytesPerSecond: number) => {
    const pace = new Pace();
    for (const end = at + 5000; at < end; ) {
      const size = pace.size(8 * PART);
      pace.sent(size);
      at += (size * 1000) / bytesPerSecond;
      pace.ended(size, true);
    }
    let lanes = 0;
    while (lanes < 9 && pace.room()) {
      pace.sent(pace.size(8 * PART));
      lanes++;
    }
    return [pace.size(8 * PART), lanes];
  };
  assert.deepEqual(run(50_000), [256 * 1024, 1]);
  assert.deepEqual(run(100_000_000), [8 * PART, 4]);
});

test('a rate is of the last few seconds', () => {
  const rate = new Rate();
  rate.saw(0, 0);
  assert.equal(rate.value, null);
  for (let s = 1; s <= 10; s++) rate.saw(s * 1000, s <= 5 ? s * 10 : 50 + (s - 5) * 1000);
  assert.equal(rate.value, 1000);
});
