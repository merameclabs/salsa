// A run that needs its person notifies them with the app's tab closed: Firefox turns
// notifications on in Preferences, its tab closes, and a run's act held on a prod desktop raises a
// notification through Web Push, whose link opens the confirmation. Firefox, because its push
// service is a pref: tools/harness/push-service stands in for Mozilla's on this machine (Chromium's
// is Google's, which it can't reach). The message is encrypted for the browser and signed with the
// server's push key, and only the browser can read it: a notification shown is the proof.
//
// The spec has its own --dev server, whose `[notify] push_services` lists the stand-in, so that its
// dev principal's subscription is this test's alone. A headless Firefox's notification is its own
// alert window, which no page can click: the test reads the notification from the service worker
// (`getNotifications`) and opens its link as a click would (sw.js's `notificationclick` opens it);
// a person clicks it in the harness (tools/harness/README.md, "Notifications").

import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type BrowserContext, expect, request, test } from '@playwright/test';

import { type PushServer, pushFirefox, pushLog, shownNotifications, startPushServer } from './app-push-helpers.ts';
import { type Vendor, startVendor } from './app-runs-helpers.ts';
import { type Desktop, desktopFor } from './desktop-helpers.ts';

let server: PushServer | null = null;
let profile = '';
let vendor: Vendor | null = null;
let desk: Desktop | null = null;
let browser: BrowserContext | null = null;

test.beforeAll(async () => {
  server = await startPushServer();
});

test.afterEach(async () => {
  await browser?.close();
  browser = null;
  vendor?.stop();
  vendor = null;
  await desk?.done();
  desk = null;
  if (profile) rmSync(profile, { recursive: true, force: true });
  profile = '';
});

test.afterAll(async () => {
  await server?.stop();
});

test("a run's held confirmation notifies its person with the app's tab closed, and the notification opens the confirmation @app", async () => {
  test.setTimeout(120_000);
  const { base, state, pushUrl, messages } = server!;
  profile = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-firefox-'));
  browser = await pushFirefox(server!, profile);

  // Preferences: this browser's notifications, turned on.
  const page = browser.pages()[0] ?? (await browser.newPage());
  await page.goto(`${base}/app/preferences`);
  const section = page.getByTestId('app-prefs-notify');
  await expect(section.getByTestId('app-notify-standing')).toHaveText('This browser doesn’t show your runs’ news.');
  await section.getByTestId('app-notify-toggle').click();
  await expect(section.getByTestId('app-notify-status')).toHaveText('Notifications on', { timeout: 30_000 });
  await expect(section.getByTestId('app-notify-standing')).toHaveText('This browser shows your runs’ news, with Salsa’s tab closed too.');
  await expect(section.getByTestId('app-notify-toggle')).toHaveText('Turn off in this browser');
  const kinds = page.getByTestId('app-prefs-notify-kind');
  await expect(kinds).toHaveCount(5);
  for (const box of await kinds.all()) await expect(box).toBeChecked();
  // The server has it: its push service's origin, never its endpoint.
  const api = await request.newContext({ baseURL: base, ignoreHTTPSErrors: true, extraHTTPHeaders: { 'sec-fetch-site': 'same-origin' } });
  const listed = (await (await api.get('/api/v1/me/push-subscriptions')).json()) as { items: { origin: string; user_agent: string }[] };
  expect(listed.items).toHaveLength(1);
  expect(listed.items[0]!.origin).toBe(pushUrl);
  // The browser's User-Agent (the project's, which the test's contexts take, Firefox's included).
  expect(listed.items[0]!.user_agent).toMatch(/^Mozilla\/5\.0 /);

  // The app's tab closes; the browser stays, with another tab (a Firefox with no window left has
  // quit, and closes its push service's connection).
  const other = await browser.newPage();
  await other.goto('about:blank');
  await page.close();
  expect(browser.pages().map((p) => p.url())).toEqual(['about:blank']);

  // A run on a prod desktop: its first act is held for the person.
  vendor = await startVendor();
  desk = await desktopFor(state, [], ['--tag', 'prod']);
  const provider = await api.put('/api/v1/admin/providers/e2e-notify', {
    headers: { 'if-none-match': '*' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: [], run_tokens: 2_000_000, key: vendor.key },
  });
  expect(provider.status(), await provider.text()).toBe(201);
  const created = await api.post('/api/v1/runs', { data: { task: 'Type salsa in the window', target: desk.target, provider: 'e2e-notify' } });
  expect(created.status(), await created.text()).toBe(201);
  const run = (await created.json()) as { id: string };

  // The push service took the message for the browser, which took it (acked): high urgency, the
  // run's id as its topic.
  const events = async () => ((await (await api.get(`/api/v1/runs/${run.id}/events`)).json()) as { events: { kind: string; text: string }[] }).events.map((e) => `${e.kind}: ${e.text}`);
  await expect.poll(async () => (await messages()).filter((m) => m.acked).length, { timeout: 60_000, message: 'the browser took no message' }).toBeGreaterThanOrEqual(1).catch(async (e: unknown) => {
    throw new Error(`${String(e)}\nthe run's events: ${JSON.stringify(await events())}\nthe push service's messages: ${JSON.stringify(await messages())}\nits log:\n${pushLog(server!)}`);
  });
  const first = (await messages())[0]!;
  expect(first).toMatchObject({ delivered: true, urgency: 'high', topic: run.id });

  // The notification is shown: the service worker has it.
  const look = await browser.newPage();
  await look.goto(`${base}/app/`);
  const shown = await shownNotifications(look);
  expect(shown).toHaveLength(1);
  expect(shown[0]).toMatchObject({ title: 'A confirmation waits for you', body: `Type salsa in the window, on ${desk.target}: confirm or deny the agent's action.`, tag: run.id });
  expect(shown[0]!.url).toMatch(/^\/app\/confirmations\/ap-[0-9a-f]+$/);

  // Its link (what sw.js's notificationclick opens) is the confirmation, which the person confirms.
  await look.goto(new URL(shown[0]!.url, base).href);
  await expect(look.getByTestId('app-confirm-yes')).toBeVisible({ timeout: 30_000 });
  await look.getByTestId('app-confirm-yes').click();
  await expect
    .poll(async () => ((await (await api.get(`/api/v1/runs`)).json()) as { items: { id: string; state: string }[] }).items.find((r) => r.id === run.id)?.state, { timeout: 60_000 })
    .toBe('done');
  // The run's end notifies too (`ended`, on by default), replacing its confirmation's.
  await expect.poll(async () => (await messages()).filter((m) => m.acked).length, { timeout: 30_000 }).toBeGreaterThanOrEqual(2);

  // Off: the server forgets this browser, and nothing more is sent to it.
  await look.goto(`${base}/app/preferences`);
  await look.getByTestId('app-prefs-notify').getByTestId('app-notify-toggle').click();
  await expect(look.getByTestId('app-notify-status')).toHaveText('Notifications off', { timeout: 30_000 });
  const after = (await (await api.get('/api/v1/me/push-subscriptions')).json()) as { items: unknown[] };
  expect(after.items).toHaveLength(0);
  await api.delete('/api/v1/admin/providers/e2e-notify', { headers: { 'if-match': '*' } });
  await api.dispose();
});

// A browser's subscription outlives a session that ends without the
// menu's Sign out, and the next person signed in there isn't the one the server lists it for. The
// --dev server has one person, so the server forgets the row by the API, as a subscription of
// someone else's looks to the person signed in: the app, once it has read `me`, ends it in the
// browser (the push service's `unregister`), and Preferences says this browser doesn't show their
// news. A subscription the server lists stays through the same reload.
test("a browser's subscription the server doesn't list as the signed-in person's ends there, and Preferences says it shows nothing @app", async () => {
  test.setTimeout(120_000);
  const { base } = server!;
  profile = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-firefox-'));
  browser = await pushFirefox(server!, profile);
  const page = browser.pages()[0] ?? (await browser.newPage());
  await page.goto(`${base}/app/preferences`);
  const section = page.getByTestId('app-prefs-notify');
  await section.getByTestId('app-notify-toggle').click();
  await expect(section.getByTestId('app-notify-status')).toHaveText('Notifications on', { timeout: 30_000 });
  const subscribed = () => page.evaluate(async () => (await (await navigator.serviceWorker.getRegistration('/app/'))?.pushManager.getSubscription())?.endpoint ?? null);
  const endpoint = await subscribed();
  expect(endpoint).not.toBeNull();

  // Listed as the person's, it stays when the app reads `me` again.
  await page.goto(`${base}/app/`);
  await page.goto(`${base}/app/preferences`);
  await expect(section.getByTestId('app-notify-standing')).toHaveText('This browser shows your runs’ news, with Salsa’s tab closed too.');
  expect(await subscribed()).toBe(endpoint);

  // The server no longer lists it as this person's.
  const api = await request.newContext({ baseURL: base, ignoreHTTPSErrors: true, extraHTTPHeaders: { 'sec-fetch-site': 'same-origin' } });
  try {
    const listed = (await (await api.get('/api/v1/me/push-subscriptions')).json()) as { items: { id: string }[] };
    expect(listed.items).toHaveLength(1);
    const removed = await api.delete(`/api/v1/me/push-subscriptions/${listed.items[0]!.id}`, { headers: { 'if-match': '*' } });
    expect(removed.status(), await removed.text()).toBe(204);
  } finally {
    await api.dispose();
  }

  // The app reads `me`, and the browser's subscription ends; Preferences says so from the start.
  const unregistered = () => pushLog(server!).split('\n').filter((line) => line.includes('unregister')).length;
  const before = unregistered();
  await page.goto(`${base}/app/preferences`);
  await expect(section.getByTestId('app-notify-standing')).toHaveText('This browser doesn’t show your runs’ news.');
  await expect(section.getByTestId('app-notify-toggle')).toHaveText('Turn on in this browser');
  await expect.poll(subscribed, { timeout: 30_000, message: "the browser's subscription didn't end" }).toBeNull();
  await expect.poll(unregistered, { timeout: 30_000, message: 'the push service was told nothing' }).toBe(before + 1);
});
