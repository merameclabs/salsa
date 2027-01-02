// embed-terminal-files: a terminal element's file transfers over its host's FileSource: at most
// four going at once, the rest waiting in order; each one's progress and end, a refusal's code and
// reason, a cancel while it waits or goes, and an upload over the limit failed unsent.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import type { FileDownloadRequest, FileSource, FileUploadRequest } from '@salsa/client';

import { MAX_TRANSFERS, type TransferDetail, Transfers, errorOf } from './files.ts';

const S = 's-000000000000000000000001';

/** A source whose every transfer waits until the test settles it; what it was asked, in order. */
function held() {
  const asked: Array<{ what: string; signal: AbortSignal; settle: (ok: boolean, value?: unknown) => void; request: FileUploadRequest | FileDownloadRequest }> = [];
  const wait = <T>(what: string, request: FileUploadRequest | FileDownloadRequest, signal: AbortSignal) =>
    new Promise<T>((resolve, reject) => {
      signal.addEventListener('abort', () => reject(new DOMException('cancelled', 'AbortError')), { once: true });
      asked.push({ what, signal, request, settle: (ok, value) => (ok ? resolve(value as T) : reject(value)) });
    });
  const source: FileSource = {
    upload: (request, signal) => wait(`upload ${request.path}`, request, signal),
    download: (request, signal) => wait(`download ${request.path}`, request, signal),
  };
  return { asked, source };
}

function heard() {
  const told: TransferDetail[] = [];
  const transfers = new Transfers((d) => told.push(d));
  const states = (id: number) => told.filter((d) => d.id === id).map((d) => d.state);
  return { told, transfers, states };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

test('at most four transfers go at once; the rest wait, in order, and a waiting one can be cancelled', async () => {
  assert.equal(MAX_TRANSFERS, 4);
  const { asked, source } = held();
  const { transfers, states } = heard();
  const t = [1, 2, 3, 4, 5, 6, 7].map((n) => transfers.download(source, S, `f${n}`));
  assert.deepEqual(asked.map((a) => a.what), ['download f1', 'download f2', 'download f3', 'download f4']);
  assert.deepEqual(states(5), ['waiting']);
  t[5]!.cancel();
  assert.equal((await t[5]!.ended).state, 'cancelled');
  t[5]!.cancel();
  assert.deepEqual(states(6), ['waiting', 'cancelled'], 'a second cancel says nothing more');
  asked[0]!.settle(true, new Response('one'));
  await tick();
  assert.deepEqual(asked.map((a) => a.what).slice(4), ['download f5']);
  asked[1]!.settle(false, Object.assign(new Error('x'), { code: 'not_found', detail: 'f2 isn\'t there' }));
  await tick();
  assert.deepEqual(asked.map((a) => a.what).slice(4), ['download f5', 'download f7']);
  const two = await t[1]!.ended;
  assert.deepEqual([two.state, two.error], ['failed', { code: 'not_found', message: 'f2 isn\'t there' }]);
  for (const a of asked.slice(2)) a.settle(true, new Response(''));
  await tick();
  // Room again: the next goes at once.
  transfers.download(source, S, 'f8');
  assert.equal(asked.at(-1)!.what, 'download f8');
});

test('a download says its progress and ends with its bytes; an upload with where it went', async () => {
  const { asked, source } = held();
  const { told, transfers } = heard();
  const down = transfers.download(source, S, 'notes.txt');
  const body = new ReadableStream<Uint8Array>({
    start(c) {
      c.enqueue(new Uint8Array([1, 2, 3]));
      c.enqueue(new Uint8Array([4, 5]));
      c.close();
    },
  });
  asked[0]!.settle(true, new Response(body, { headers: { 'Content-Length': '5' } }));
  const got = await down.ended;
  assert.equal(got.state, 'done');
  assert.deepEqual([...new Uint8Array(await got.file!.arrayBuffer())], [1, 2, 3, 4, 5]);
  assert.deepEqual(told.filter((d) => d.state === 'going').map((d) => [d.done, d.total]), [[0, 0], [0, 5], [3, 5], [5, 5]]);

  const up = transfers.upload(source, S, new Blob(['hello']), 'in.txt');
  const request = asked[1]!.request as FileUploadRequest;
  assert.equal(request.session, S);
  request.progress(2, 5);
  asked[1]!.settle(true, { path: '/home/u/in.txt' });
  const put = await up.ended;
  assert.deepEqual([put.state, put.path, put.file, put.total], ['done', '/home/u/in.txt', null, 5]);
  assert.ok(told.some((d) => d.id === up.id && d.state === 'going' && d.done === 2 && d.total === 5));
});

test('a going transfer cancelled is aborted at its source; one over 1 GiB goes', async () => {
  const { asked, source } = held();
  const { transfers, states } = heard();
  const up = transfers.upload(source, S, new Blob(['x']), 'x');
  up.cancel();
  assert.equal(asked[0]!.signal.aborted, true);
  assert.equal((await up.ended).state, 'cancelled');
  assert.deepEqual(states(up.id), ['waiting', 'going', 'cancelled']);

  // A file has no largest size: one over the 1 GiB that used to be the most goes too.
  const big = { size: 1024 * 1024 * 1024 + 1 } as Blob;
  const large = transfers.upload(source, S, big, 'big');
  assert.equal(asked.length, 2);
  asked[1]!.settle(true, { path: '/home/u/big' });
  assert.equal((await large.ended).state, 'done');

  // The element's removal cancels what hasn't ended.
  const a = transfers.download(source, S, 'a');
  transfers.cancelAll();
  assert.equal((await a.ended).state, 'cancelled');
});

test("a source's error says its code and its reason in words", () => {
  assert.deepEqual(errorOf(Object.assign(new Error('forbidden: off'), { code: 'forbidden', detail: 'off' })), { code: 'forbidden', message: 'off' });
  assert.deepEqual(errorOf(Object.assign(new Error('the connection broke'), { code: 'network' })), { code: 'network', message: 'the connection broke' });
  assert.deepEqual(errorOf(new TypeError('Failed to fetch')), { code: 'file_source', message: 'Failed to fetch' });
  assert.deepEqual(errorOf('odd'), { code: 'file_source', message: 'odd' });
});
