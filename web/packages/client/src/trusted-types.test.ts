import assert from 'node:assert/strict';
import { test } from 'node:test';

import { assetScriptUrl, assetsPath, exactUrl } from './trusted-types.ts';

const ORIGIN = 'https://localhost:8444';

test('the script URL policy allows only same-origin assets', () => {
  // Same-origin assets pass, relative or absolute, resolved.
  assert.equal(assetScriptUrl('/assets/worker-AbC123.js', ORIGIN), `${ORIGIN}/assets/worker-AbC123.js`);
  assert.equal(assetScriptUrl(`${ORIGIN}/assets/a.js`, ORIGIN), `${ORIGIN}/assets/a.js`);
  assert.equal(assetScriptUrl('assets/a.js', ORIGIN), `${ORIGIN}/assets/a.js`);
  // Another origin, even by its port or scheme; the app shell, the API and other paths; data:
  // and blob: URLs; and a path that only looks like an asset.
  for (const url of [
    'https://evil.example/assets/a.js',
    'https://localhost:8445/assets/a.js',
    'http://localhost:8444/assets/a.js',
    '//evil.example/assets/a.js',
    '/',
    '/index.html',
    '/api/targets',
    '/api/assets/a.js',
    '/assets/../api/targets',
    '/assets',
    'data:text/javascript,alert(1)',
    'blob:https://localhost:8444/0f6c1c1e-0000-4000-8000-000000000000',
    'javascript:alert(1)',
  ]) {
    assert.throws(() => assetScriptUrl(url, ORIGIN), TypeError, url);
  }
});

test("a script url is allowed only on the document's origin and under the assets base", () => {
  const base = `${ORIGIN}/vendor/client/`;
  // Under the base, by a path, a relative URL or an absolute one; a base given without its slash.
  assert.equal(assetScriptUrl('/vendor/client/net-worker.js', ORIGIN, base), `${ORIGIN}/vendor/client/net-worker.js`);
  assert.equal(assetScriptUrl(`${base}display-worker.js`, ORIGIN, '/vendor/client'), `${base}display-worker.js`);
  assert.equal(assetScriptUrl('vendor/client/codec-worker.js', ORIGIN, base), `${base}codec-worker.js`);
  // Not under it: the page's own /assets/, a sibling that shares the prefix, the base itself, a
  // path that only climbs out of it, another origin with the same path, and data:, blob: and
  // javascript: URLs.
  for (const url of [
    '/assets/worker-AbC123.js',
    '/vendor/clientele/a.js',
    '/vendor/client/',
    '/vendor/client/../a.js',
    '/vendor/a.js',
    'https://cdn.example/vendor/client/net-worker.js',
    'http://localhost:8444/vendor/client/net-worker.js',
    '//evil.example/vendor/client/net-worker.js',
    'data:text/javascript,alert(1)',
    `blob:${ORIGIN}/0f6c1c1e-0000-4000-8000-000000000000`,
    'javascript:alert(1)',
  ]) {
    assert.throws(() => assetScriptUrl(url, ORIGIN, base), TypeError, url);
  }
  // A base on another origin is refused outright: module workers must be same-origin.
  assert.throws(() => assetScriptUrl('https://cdn.example/x/a.js', ORIGIN, 'https://cdn.example/x/'), TypeError);
  assert.equal(assetsPath('/vendor/client', ORIGIN), '/vendor/client/');
  assert.equal(assetsPath(new URL('./', `${base}salsa-client.js`), ORIGIN), '/vendor/client/');
});

test('an exact script URL is a same-origin path alone (agent-notify)', () => {
  assert.equal(exactUrl('/app/sw.js', ORIGIN), `${ORIGIN}/app/sw.js`);
  for (const path of ['app/sw.js', '//evil.example/sw.js', 'https://evil.example/app/sw.js', '/app/sw.js?x=1', '/app/sw.js#x', 'data:text/javascript,1']) {
    assert.throws(() => exactUrl(path, ORIGIN), TypeError, path);
  }
});
