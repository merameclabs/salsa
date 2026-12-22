// @salsa/api's transport, against a stand-in fetch.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { ApiError, createApi } from './index.ts';

interface Sent {
  readonly url: string;
  readonly init: RequestInit;
}

function stub(...answers: Response[]): { fetch: typeof fetch; sent: Sent[] } {
  const sent: Sent[] = [];
  const fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    sent.push({ url: String(input), init: init ?? {} });
    const answer = answers.shift();
    if (!answer) throw new Error('no answer left');
    return answer;
  }) as typeof globalThis.fetch;
  return { fetch, sent };
}

function json(status: number, body: unknown, type = 'application/json'): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': type } });
}

async function rejection(promise: Promise<unknown>): Promise<ApiError> {
  try {
    await promise;
  } catch (e) {
    assert.ok(e instanceof ApiError, `${String(e)} is an ApiError`);
    return e;
  }
  assert.fail('the call resolved');
}

test('problem details and the envelope both become an ApiError, and query parameters are encoded', async () => {
  const problem = {
    type: 'about:blank',
    title: 'Bad Request',
    status: 400,
    detail: 'limit: must be an integer from 1 to 200',
    code: 'invalid_request',
    retryable: false,
    errors: [{ in: 'query', name: 'limit', detail: 'must be an integer from 1 to 200' }],
  };
  const { fetch, sent } = stub(
    json(200, { items: [{ name: 'dev-ssh', kind: 'ssh' }], next_cursor: null }),
    json(400, problem, 'application/problem+json'),
    json(410, { error: { code: 'session_expired', message: 'no open session', retryable: false } }),
    new Response('<html>bad gateway</html>', { status: 502 }),
    json(503, { ...problem, status: 503, code: 'busy', retryable: true, errors: null }, 'application/problem+json'),
    new Response(null, { status: 204 }),
    json(200, { code: 'c', expires_at: '2026-11-22T00:00:00Z' }),
  );
  const api = createApi({ fetch, baseUrl: 'https://salsa.example/api/v1/' });

  // Query values are URLSearchParams-encoded; those left out aren't sent.
  const page = await api.targetList({ q: 'dev ssh&x=1', kind: 'ssh' });
  assert.deepEqual(page, { items: [{ name: 'dev-ssh', kind: 'ssh' }], next_cursor: null });
  assert.equal(sent[0]?.url, 'https://salsa.example/api/v1/targets?q=dev+ssh%26x%3D1&kind=ssh');
  assert.equal(sent[0]?.init.method, 'GET');
  assert.equal(sent[0]?.init.credentials, 'same-origin');
  assert.equal(sent[0]?.init.body, undefined);

  // Problem details.
  let e = await rejection(api.targetList({ limit: 0, cursor: 'a/b' }));
  assert.equal(sent[1]?.url, 'https://salsa.example/api/v1/targets?limit=0&cursor=a%2Fb');
  assert.deepEqual(
    [e.status, e.code, e.detail, e.retryable, e.errors],
    [400, 'invalid_request', problem.detail, false, problem.errors],
  );
  assert.equal(e.message, `invalid_request: ${problem.detail}`);

  // The envelope: detail is its message, and errors null. A path parameter is one segment.
  e = await rejection(api.sessionClose('s/1 2'));
  assert.equal(sent[2]?.url, 'https://salsa.example/api/v1/sessions/s%2F1%202');
  assert.equal(sent[2]?.init.method, 'DELETE');
  assert.deepEqual([e.status, e.code, e.detail, e.retryable, e.errors], [410, 'session_expired', 'no open session', false, null]);

  // Neither: internal, with the status.
  e = await rejection(api.me());
  assert.deepEqual([e.status, e.code, e.detail, e.retryable], [502, 'internal', 'HTTP 502', false]);

  // A retryable problem.
  e = await rejection(api.launchCreate({ target: 'dev-ssh' }));
  assert.deepEqual([e.status, e.code, e.retryable, e.errors], [503, 'busy', true, null]);
  // A body is JSON, with its Content-Type.
  assert.equal(sent[4]?.init.body, '{"target":"dev-ssh"}');
  assert.equal((sent[4]?.init.headers as Record<string, string>)['Content-Type'], 'application/json');

  // 204 is nothing; a 2xx is its JSON.
  assert.equal(await api.targetRemove('sbx-1'), undefined);
  assert.deepEqual(await api.launchCreate({ join: 's-1' }), { code: 'c', expires_at: '2026-11-22T00:00:00Z' });

  // A fetch that rejects rejects the call as it is; the default base is /api/v1.
  const offline = new TypeError('Failed to fetch');
  const failing = createApi({ fetch: (async () => Promise.reject(offline)) as typeof globalThis.fetch });
  await assert.rejects(failing.me(), (got) => got === offline);
  const { fetch: f2, sent: s2 } = stub(json(200, {}));
  await createApi({ fetch: f2 }).targetGet('dev ssh');
  assert.equal(s2[0]?.url, '/api/v1/targets/dev%20ssh');
});

test('header parameters are sent as headers, and a 201 is read as a 200 is', async () => {
  const settings = {
    name: 'web-1',
    kind: 'vnc',
    address: { type: 'tcp', host: '192.0.2.5', port: 5900 },
    user: null,
    password_ref: null,
    cert_sha256: null,
    cert_ca: null,
    clipboard: { mode: 'both', max_bytes: 1048576, formats: 'text-html-image', max_image_bytes: 8388608 },
    roles: [],
    tags: [],
  } as const;
  const target = {
    settings,
    source: 'api',
    principal: null,
    updated_at: '2026-11-22T18:00:00Z',
    etag: '"0123456789abcdef0123456789abcdef"',
  };
  const { fetch, sent } = stub(
    json(201, target),
    json(200, { ...target, etag: '"fedcba9876543210fedcba9876543210"' }),
    new Response(null, { status: 204 }),
    json(412, { type: 'about:blank', title: 'Precondition Failed', status: 412, detail: 'web-1 changed',
      code: 'stale', retryable: false, errors: null }, 'application/problem+json'),
  );
  const api = createApi({ fetch, baseUrl: 'https://salsa.example/api/v1' });

  // A create: If-None-Match alone, and the 201's body parsed as a 200's would be.
  const made = await api.adminTargetPut('web-1', settings, { ifNoneMatch: '*' });
  assert.deepEqual(made, target);
  const first = new Headers(sent[0]?.init.headers);
  assert.equal(sent[0]?.init.method, 'PUT');
  assert.equal(sent[0]?.url, 'https://salsa.example/api/v1/admin/targets/web-1');
  assert.equal(first.get('If-None-Match'), '*');
  assert.equal(first.has('If-Match'), false);
  assert.equal(first.get('Content-Type'), 'application/json');
  assert.deepEqual(JSON.parse(String(sent[0]?.init.body)), settings);

  // A replace: If-Match as given, quotes included.
  const replaced = await api.adminTargetPut('web-1', settings, { ifMatch: made.etag });
  assert.equal(replaced.etag, '"fedcba9876543210fedcba9876543210"');
  const second = new Headers(sent[1]?.init.headers);
  assert.equal(second.get('If-Match'), '"0123456789abcdef0123456789abcdef"');
  assert.equal(second.has('If-None-Match'), false);

  // A delete: 204 is undefined; with no headers given, none is sent.
  assert.equal(await api.adminTargetDelete('web-1', { ifMatch: replaced.etag }), undefined);
  assert.equal(new Headers(sent[2]?.init.headers).get('If-Match'), replaced.etag);
  const stale = await rejection(api.adminTargetDelete('web-1'));
  assert.equal(stale.code, 'stale');
  assert.equal(stale.status, 412);
  const fourth = new Headers(sent[3]?.init.headers);
  assert.equal(fourth.has('If-Match'), false);
  assert.equal(fourth.has('If-None-Match'), false);
});

test('a binary operation answers its response unread, and its failure as an ApiError', async () => {
  const cast = '{"version": 2, "width": 80, "height": 24}\n[0.5, "o", "hi\\r\\n"]\n';
  const answer = new Response(cast, { status: 200, headers: { 'Content-Type': 'application/x-asciicast' } });
  const problem = {
    type: 'about:blank',
    title: 'Conflict',
    status: 409,
    detail: "segment 0: the seal doesn't open",
    code: 'recording_invalid',
    retryable: false,
    errors: null,
  };
  const { fetch, sent } = stub(answer, json(409, problem, 'application/problem+json'));
  const api = createApi({ fetch });
  const id = 's-0123456789abcdef01234567';

  // The Response itself, its body unread, with its own media type accepted.
  const got = await api.recordingCast(id);
  assert.equal(got, answer);
  assert.equal(got.bodyUsed, false);
  assert.equal(sent[0]?.url, `/api/v1/recordings/${id}/cast`);
  const headers = sent[0]?.init.headers as Record<string, string>;
  assert.equal(headers.Accept, 'application/x-asciicast, application/problem+json');
  assert.equal(await got.text(), cast);

  // A failure rejects as any other operation's.
  const e = await rejection(api.recordingRecords(id, { from_ms: 1500 }));
  assert.equal(sent[1]?.url, `/api/v1/recordings/${id}/records?from_ms=1500`);
  assert.equal(
    (sent[1]?.init.headers as Record<string, string>).Accept,
    'application/vnd.salsa.records, application/problem+json',
  );
  assert.equal(e.status, 409);
  assert.equal(e.code, 'recording_invalid');
  assert.equal(e.detail, "segment 0: the seal doesn't open");
  assert.equal(e.retryable, false);
});

test('a body of bytes is sent as it is, with its media type (app-file-transfer)', async () => {
  const { fetch, sent } = stub(json(200, { path: '/home/u/a.txt', size: 3, sha256: 'ab', replaced: false }));
  const api = createApi({ fetch });
  let told = 0;
  const file = new Blob(['abc']);
  const done = await api.sessionFileUpload('s-1', { path: 'a.txt' }, file, { progress: () => (told += 1) });
  assert.equal(done.path, '/home/u/a.txt');
  assert.equal(sent[0]!.url, '/api/v1/live-sessions/s-1/file?path=a.txt');
  assert.equal(sent[0]!.init.method, 'POST');
  assert.equal(sent[0]!.init.body, file);
  assert.equal((sent[0]!.init.headers as Record<string, string>)['Content-Type'], 'application/octet-stream');
  // An embedder's fetch sends it: nothing says how much has gone.
  assert.equal(told, 0);
});
