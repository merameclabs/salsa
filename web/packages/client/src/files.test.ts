// embed-terminal-files: fileGrantSource moves a terminal's files with Salsa itself, with one file
// grant per session, kept while it lives.

import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';

import { type FileGrant, fileGrantSource } from './files.ts';

const realFetch = globalThis.fetch;
const realXhr = (globalThis as { XMLHttpRequest?: unknown }).XMLHttpRequest;
afterEach(() => {
  globalThis.fetch = realFetch;
  (globalThis as { XMLHttpRequest?: unknown }).XMLHttpRequest = realXhr;
});

const A = 's-000000000000000000000001';
const B = 's-000000000000000000000002';
const fileUrl = (session: string) => `https://salsa.example/api/v1/live-sessions/${session}/file`;
const later = (ms: number) => new Date(Date.now() + ms).toISOString();
const signal = new AbortController().signal;

/** A grant source that answers `grant-N` for its Nth ask, expiring `lifeMs` from then. */
function grants(lifeMs = 300_000) {
  const asked: string[] = [];
  const source = async ({ session }: { session: string }): Promise<FileGrant> => {
    asked.push(session);
    return { grant: `grant-${asked.length}`, session, url: fileUrl(session), expires_at: later(lifeMs) };
  };
  return { asked, source };
}

/** Salsa's stand-in for downloads: answers each by `answer`, and records (url, authorization). */
function salsa(answer: (url: string, auth: string) => Response) {
  const reads: Array<[string, string]> = [];
  globalThis.fetch = (async (input: string, init: RequestInit) => {
    const auth = (init.headers as Record<string, string>)['Authorization'] ?? '';
    assert.equal(init.credentials, 'omit');
    reads.push([input, auth]);
    return answer(input, auth);
  }) as typeof fetch;
  return reads;
}

/** Salsa's stand-in for uploads, as XMLHttpRequest: answers each by `answer` after saying the
 * body went in two halves; records (method, url, authorization, body). */
function uploads(answer: (auth: string) => { status: number; text: string }) {
  const sent: Array<[string, string, string, Blob]> = [];
  class FakeXhr {
    status = 0;
    responseText = '';
    withCredentials = true;
    upload: { onprogress: ((e: { loaded: number; total: number; lengthComputable: boolean }) => void) | null } = { onprogress: null };
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onabort: (() => void) | null = null;
    #method = '';
    #url = '';
    #headers: Record<string, string> = {};
    open(method: string, url: string) {
      this.#method = method;
      this.#url = url;
    }
    setRequestHeader(name: string, value: string) {
      this.#headers[name] = value;
    }
    abort() {
      this.onabort?.();
    }
    send(body: Blob) {
      assert.equal(this.withCredentials, false);
      assert.equal(this.#headers['Content-Type'], 'application/octet-stream');
      const auth = this.#headers['Authorization'] ?? '';
      sent.push([this.#method, this.#url, auth, body]);
      queueMicrotask(() => {
        this.upload.onprogress?.({ loaded: Math.floor(body.size / 2), total: body.size, lengthComputable: true });
        this.upload.onprogress?.({ loaded: body.size, total: body.size, lengthComputable: true });
        const { status, text } = answer(auth);
        if (status === 0) {
          this.onerror?.();
          return;
        }
        this.status = status;
        this.responseText = text;
        this.onload?.();
      });
    }
  }
  (globalThis as { XMLHttpRequest?: unknown }).XMLHttpRequest = FakeXhr;
  return sent;
}

const problem = (status: number, code: string, detail: string) => JSON.stringify({ type: 'about:blank', status, code, detail, retryable: false });

test('fileGrantSource: uploads and downloads with one grant per session, kept while it lives', async () => {
  const g = grants();
  const sent = uploads(() => ({ status: 200, text: JSON.stringify({ path: '/home/u/in.txt', size: 4, sha256: 'x', replaced: false }) }));
  const reads = salsa(() => new Response('bytes'));
  const source = fileGrantSource(g.source);
  const progress: number[] = [];
  const put = await source.upload({ session: A, path: 'in.txt', file: new Blob(['data']), progress: (done) => progress.push(done) }, signal);
  assert.deepEqual(put, { path: '/home/u/in.txt' });
  assert.deepEqual(progress, [2, 4]);
  assert.equal(await (await source.download({ session: A, path: '/tmp/a b.txt' }, signal)).text(), 'bytes');
  await source.download({ session: B, path: 'x' }, signal);
  assert.deepEqual(g.asked, [A, B]);
  assert.deepEqual(
    sent.map(([m, u, a]) => [m, u, a]),
    [['POST', `${fileUrl(A)}?path=in.txt`, 'Files grant-1']],
  );
  assert.deepEqual(reads, [
    [`${fileUrl(A)}?path=%2Ftmp%2Fa%20b.txt`, 'Files grant-1'],
    [`${fileUrl(B)}?path=x`, 'Files grant-2'],
  ]);
});

test('fileGrantSource: asks again for a grant near its end, and once on a 401', async () => {
  const near = grants(5_000);
  salsa(() => new Response('bytes'));
  const source = fileGrantSource(near.source);
  await source.download({ session: A, path: 'x' }, signal);
  await source.download({ session: A, path: 'x' }, signal);
  assert.deepEqual(near.asked, [A, A], 'a grant 5 s from its end is asked for again');

  const g = grants();
  const reads = salsa((_url, auth) => (auth === 'Files grant-1' ? new Response(problem(401, 'unauthenticated', 'expired'), { status: 401 }) : new Response('ok')));
  const again = fileGrantSource(g.source);
  assert.equal(await (await again.download({ session: A, path: 'x' }, signal)).text(), 'ok');
  assert.deepEqual(reads.map(([, a]) => a), ['Files grant-1', 'Files grant-2']);

  const up = grants();
  const sent = uploads((auth) => (auth === 'Files grant-1' ? { status: 401, text: problem(401, 'unauthenticated', 'expired') } : { status: 200, text: '{"path": "/p"}' }));
  const upSource = fileGrantSource(up.source);
  assert.deepEqual(await upSource.upload({ session: A, path: 'p', file: new Blob(['d']), progress: () => {} }, signal), { path: '/p' });
  assert.deepEqual(sent.map(([, , a]) => a), ['Files grant-1', 'Files grant-2']);
});

test("fileGrantSource: Salsa's refusal rejects with its code and detail; a broken connection says so", async () => {
  uploads(() => ({ status: 403, text: problem(403, 'forbidden', 'file transfers on dev-ssh are off') }));
  salsa(() => new Response(problem(404, 'not_found', 'no such file'), { status: 404 }));
  const source = fileGrantSource(grants().source);
  await assert.rejects(source.upload({ session: A, path: 'p', file: new Blob(['d']), progress: () => {} }, signal), {
    code: 'forbidden',
    message: 'file transfers on dev-ssh are off',
  });
  await assert.rejects(source.download({ session: A, path: 'p' }, signal), { code: 'not_found', message: 'no such file' });
  uploads(() => ({ status: 0, text: '' }));
  await assert.rejects(source.upload({ session: A, path: 'p', file: new Blob(['d']), progress: () => {} }, signal), { code: 'network' });
  // A grant source that answers something else, and one that isn't a function.
  const odd = fileGrantSource((async () => ({ grant: 'g' })) as never);
  await assert.rejects(odd.download({ session: A, path: 'p' }, signal), { code: 'grant_source' });
  assert.throws(() => fileGrantSource(null as never), TypeError);
});

test('fileGrantSource: an aborted transfer rejects as aborted', async () => {
  uploads(() => ({ status: 200, text: '{}' }));
  const abort = new AbortController();
  abort.abort();
  const source = fileGrantSource(grants().source);
  await assert.rejects(source.upload({ session: A, path: 'p', file: new Blob(['d']), progress: () => {} }, abort.signal), { name: 'AbortError' });
});
