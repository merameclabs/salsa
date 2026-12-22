import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';

import { type PlaybackGrant, playbackSource } from './playback-source.ts';

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
});

const URL0 = 'https://salsa.example/api/v1/recordings/s-000000000000000000000001';
const later = (ms: number) => new Date(Date.now() + ms).toISOString();

/** A grant source that answers `grant-N` for its Nth ask, expiring `lifeMs` from then. */
function grants(lifeMs = 300_000) {
  const asked: string[] = [];
  const source = async ({ recording }: { recording: string }): Promise<PlaybackGrant> => {
    asked.push(recording);
    return { grant: `grant-${asked.length}`, url: URL0.replace(/s-\w+$/, recording), expires_at: later(lifeMs) };
  };
  return { asked, source };
}

/** Salsa's stand-in: answers each read by `answer`, and records (url, authorization). */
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

const signal = new AbortController().signal;

test('playbackSource: reads from Salsa with one grant per recording, kept while it lives', async () => {
  const g = grants();
  const reads = salsa(() => new Response('bytes'));
  const source = playbackSource(g.source);
  const a = 's-000000000000000000000001';
  const b = 's-000000000000000000000002';
  assert.equal(await (await source({ recording: a, format: 'records', fromMs: 0 }, signal)).text(), 'bytes');
  await source({ recording: a, format: 'records', fromMs: 1234.7 }, signal);
  await source({ recording: b, format: 'cast' }, signal);
  assert.deepEqual(g.asked, [a, b]);
  assert.deepEqual(reads, [
    [`${URL0}/records`, 'Playback grant-1'],
    [`${URL0}/records?from_ms=1234`, 'Playback grant-1'],
    [URL0.replace(/s-\w+$/, b) + '/cast', 'Playback grant-2'],
  ]);
});

test('playbackSource: asks again for a grant near its end, and once on a 401', async () => {
  const near = grants(5_000);
  salsa(() => new Response('bytes'));
  const source = playbackSource(near.source);
  const a = 's-000000000000000000000001';
  await source({ recording: a, format: 'cast' }, signal);
  await source({ recording: a, format: 'cast' }, signal);
  assert.equal(near.asked.length, 2);

  const g = grants();
  const reads = salsa((_, auth) =>
    auth === 'Playback grant-1' ? Response.json({ code: 'unauthenticated', detail: 'expired' }, { status: 401 }) : new Response('bytes'),
  );
  const again = playbackSource(g.source);
  assert.equal(await (await again({ recording: a, format: 'cast' }, signal)).text(), 'bytes');
  assert.deepEqual(reads.map(([, auth]) => auth), ['Playback grant-1', 'Playback grant-2']);
  // A second 401 isn't asked about again: it is the answer.
  salsa(() => Response.json({ code: 'unauthenticated', detail: 'no' }, { status: 401 }));
  await assert.rejects(playbackSource(grants().source)({ recording: a, format: 'cast' }, signal), { code: 'unauthenticated', message: 'no' });
});

test("playbackSource: Salsa's refusal and a grant source's bad answer reject with their code", async () => {
  const a = 's-000000000000000000000001';
  salsa(() => Response.json({ code: 'forbidden', detail: 'this playback grant is for another recording' }, { status: 403 }));
  await assert.rejects(playbackSource(grants().source)({ recording: a, format: 'cast' }, signal), {
    code: 'forbidden',
    message: 'this playback grant is for another recording',
  });
  salsa(() => new Response('<html>', { status: 502 }));
  await assert.rejects(playbackSource(grants().source)({ recording: a, format: 'cast' }, signal), { code: 'http_502' });
  const bad = async () => ({ grant: 'g', url: 'javascript:alert(1)', expires_at: later(60_000) });
  await assert.rejects(playbackSource(bad)({ recording: a, format: 'cast' }, signal), { code: 'grant_source' });
  assert.throws(() => playbackSource(null as never), TypeError);
});
