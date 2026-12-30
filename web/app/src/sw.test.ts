// The app's service worker, `public/sw.js`, run here with a worker's globals stood
// in: a push message becomes a notification, and a click on it opens its link, a path in the app
// on the worker's own origin and nothing else.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const ORIGIN = 'https://salsa.test:8443';

interface Shown {
  readonly title: string;
  readonly options: { body: string; tag?: string; renotify: boolean; requireInteraction: boolean; data: { url: string; kind?: string } };
}

interface Waited {
  waitUntil(p: Promise<unknown>): void;
}

/** The worker, loaded: its listeners, what it showed and what it opened. */
function worker() {
  const listeners = new Map<string, (event: never) => void>();
  const shown: Shown[] = [];
  const opened: string[] = [];
  const self = {
    location: { origin: ORIGIN },
    addEventListener: (type: string, listener: (event: never) => void) => listeners.set(type, listener),
    skipWaiting: () => Promise.resolve(),
    clients: {
      claim: () => Promise.resolve(),
      openWindow: (url: string) => {
        opened.push(url);
        return Promise.resolve(null);
      },
    },
    registration: {
      showNotification: (title: string, options: Shown['options']) => {
        shown.push({ title, options });
        return Promise.resolve();
      },
    },
  };
  runInNewContext(readFileSync(new URL('../public/sw.js', import.meta.url), 'utf8'), { self, URL });
  const fire = async (type: string, event: object): Promise<void> => {
    const waits: Promise<unknown>[] = [];
    const waited: Waited = { waitUntil: (p) => void waits.push(p) };
    listeners.get(type)!({ ...event, ...waited } as never);
    await Promise.all(waits);
  };
  return {
    shown,
    opened,
    /** A push message whose data is `payload` (a string: not JSON). */
    push: (payload: unknown) =>
      fire('push', {
        data:
          payload === undefined
            ? null
            : {
                json: () => {
                  if (typeof payload === 'string') throw new SyntaxError('not JSON');
                  return payload;
                },
              },
      }),
    /** A click on a notification whose data is `data`: whether it was closed. */
    click: async (data: unknown): Promise<boolean> => {
      let closed = false;
      await fire('notificationclick', { notification: { data, close: () => void (closed = true) } });
      return closed;
    },
  };
}

test("a push message is shown as a notification, and a click opens its link in the app", async () => {
  const sw = worker();
  await sw.push({ kind: 'confirm', title: 'A confirmation waits for you', body: 'Deploy, on prod: confirm or deny.', url: '/app/confirmations/ap-12', tag: 'ru-1' });
  assert.equal(sw.shown.length, 1);
  const { title, options } = sw.shown[0]!;
  assert.equal(title, 'A confirmation waits for you');
  assert.deepEqual({ ...options, data: { ...options.data } }, {
    body: 'Deploy, on prod: confirm or deny.',
    tag: 'ru-1',
    renotify: true,
    requireInteraction: true,
    data: { url: '/app/confirmations/ap-12', kind: 'confirm' },
  });
  assert.equal(await sw.click(options.data), true);
  assert.deepEqual(sw.opened, [`${ORIGIN}/app/confirmations/ap-12`]);
  // A run's end doesn't stay until it is clicked.
  await sw.push({ kind: 'ended', title: 'A run ended', body: 'Deploy, on prod: it has ended. Open it to see what came of it.', url: '/app/targets/prod?focus=agent&run=ru-1', tag: 'ru-1' });
  assert.equal(sw.shown[1]!.options.requireInteraction, false);
  assert.equal(await sw.click(sw.shown[1]!.options.data), true);
  assert.equal(sw.opened[1], `${ORIGIN}/app/targets/prod?focus=agent&run=ru-1`);
});

test("a notification's link is a path in the app on this origin, or the app's home", async () => {
  const sw = worker();
  const elsewhere = ['https://evil.example/app/', '//evil.example/app/', '/app//evil.example/', '/oauth/authorize?client_id=x', 'app/confirmations/ap-1', 'javascript:alert(1)', '', 7, null, undefined];
  for (const url of elsewhere) {
    await sw.push({ title: 't', body: 'b', url });
    assert.equal(sw.shown.at(-1)!.options.data.url, '/app/', String(url));
    // The click checks again: a notification's data isn't trusted for having been shown.
    assert.equal(await sw.click({ url }), true);
    assert.equal(sw.opened.at(-1), `${ORIGIN}/app/`, String(url));
  }
  assert.equal(sw.shown.length, elsewhere.length);
  // A notification with no data at all still opens the app.
  await sw.click(undefined);
  assert.equal(sw.opened.at(-1), `${ORIGIN}/app/`);
  assert.ok(sw.opened.every((u) => new URL(u).origin === ORIGIN));
});

test("a message that isn't Salsa's note shows nothing", async () => {
  const sw = worker();
  for (const payload of [undefined, 'not json', {}, { title: 't' }, { title: 1, body: 'b' }, null]) await sw.push(payload);
  assert.deepEqual(sw.shown, []);
});
