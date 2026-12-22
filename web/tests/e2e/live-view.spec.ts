import { randomBytes } from 'node:crypto';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { appUrl, panel, panelOpen } from './app-helpers.ts';
import { type Mine, onlyMine, openInbox } from './app-inbox-helpers.ts';
import { clickXterm } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type AppsHost, hostCall, hostOpened, liveStats, openHost, startHost, viewFrame, viewPsnrAtLeast } from './live-view-helpers.ts';

// The MCP Apps live view: Salsa's live view in the stand-in MCP Apps host, which renders
// it as claude.ai does, in a sandbox proxy on another origin, with the resource's CSP (no worker,
// no WebAssembly). Each test has its own host and its own vnc testenv and target. Salsa's own page
// is the app: the host's Take over opens the session's watching tab
// (`/app/sessions/HANDLE?kind=desktop`), whose lease bar takes over and hands back, and the Inbox
// lists the agent's request.

test.use({ viewport: { width: 1300, height: 1200 } });

/** Legible: the luma PSNR the V tests ask of a canvas against xwd. */
const PSNR_DB = 40;

let desktop: Desktop | undefined;
let host: AppsHost | undefined;
const contexts: { close(): Promise<void> }[] = [];

test.afterEach(async () => {
  for (const c of contexts.splice(0)) await c.close();
  await host?.stop();
  host = undefined;
  await desktop?.done();
  desktop = undefined;
});

/** `session_open` through the host on a new testenv: its handle. */
async function openThrough(page: Page, query = ''): Promise<string> {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  host = await startHost();
  await openHost(page, host, query);
  const opened = await hostCall(page, 'session_open', { target: desktop.target, open_key: `live-${randomBytes(4).toString('hex')}` });
  expect(opened['isError'], JSON.stringify(opened)).toBe(false);
  return opened['structuredContent']['handle'] as string;
}

/** A page of the app's, in a context of its own, at `path` (`appUrl`'s); with `mine`, it sees only
 * those agent sessions and confirmations (`onlyMine`). */
async function salsaPage(browser: Browser, path: string, mine?: Mine): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1300, height: 1100 } });
  contexts.push(context);
  const page = await context.newPage();
  if (mine !== undefined) await onlyMine(page, mine);
  await page.goto(appUrl(path));
  return page;
}

test("an MCP Apps host shows an agent's desktop live, and Pause stops the agent", async ({ page }) => {
  const handle = await openThrough(page);
  const view = await viewFrame(page, 'session_open');
  await expect.poll(async () => (await liveStats(view)).keyframes, { timeout: 15_000 }).toBeGreaterThanOrEqual(1);
  // The agent types into the xterm, a key every 80 ms: the picture moves with each one.
  const keys = 'echo live-view'.split('').flatMap((c) => [
    { type: 'type', text: c },
    { type: 'wait', ms: 80 },
  ]);
  const typed = await hostCall(page, 'act', { handle, actions: [{ type: 'click', x: 200, y: 100 }, ...keys] });
  expect(typed['isError'], JSON.stringify(typed)).toBe(false);
  await expect
    .poll(async () => {
      const s = await liveStats(view);
      return { live: s.phase === 'live', pictures: Math.min(s.pictures, 10), keyframes: Math.min(s.keyframes, 1), s };
    }, { timeout: 15_000 })
    .toMatchObject({ live: true, pictures: 10, keyframes: 1 });
  const stats = await liveStats(view);
  expect(stats.kind).toBe('vnc');
  expect(stats.egress).toBe('v');
  expect(stats.lease).toEqual({ state: 'agent', role: 'viewer' });
  await expect(view.getByTestId('live-status')).toHaveText('The agent is working.');
  await viewPsnrAtLeast(view, desktop!.vnc, PSNR_DB);
  // Pause: the lease is paused, and the agent's act is refused.
  await view.getByTestId('live-pause').click();
  await expect(view.getByTestId('live-status')).toHaveText('Paused: no one is in control.');
  await expect(view.getByTestId('live-pause')).toBeHidden();
  const acted = await hostCall(page, 'act', { handle, actions: [{ type: 'click', x: 10, y: 10 }] });
  expect(acted['isError']).toBe(true);
  expect(acted['structuredContent']['code']).toBe('paused');
  await hostCall(page, 'session_close', { handle });
});

test("Take over opens Salsa's page, and the live view is hidden until the hand-back", async ({ page, context }) => {
  const handle = await openThrough(page);
  const view = await viewFrame(page, 'session_open');
  await expect.poll(async () => (await liveStats(view)).pictures, { timeout: 15_000 }).toBeGreaterThanOrEqual(1);
  // Take over in Salsa: the embed pauses the agent, and the host opens the session's watching tab
  // in the app.
  const popup = context.waitForEvent('page');
  await view.getByTestId('live-take-over').click();
  await expect.poll(() => hostOpened(page)).toEqual([expect.stringMatching(new RegExp(`/app/sessions/${handle}\\?kind=desktop$`))]);
  const watch = await popup;
  const which = `app-panel-join.${handle}`;
  const w = panel(watch, `join.${handle}`);
  await panelOpen(w, 15_000);
  await expect(view.getByTestId('live-status')).toHaveText('Paused: no one is in control.');
  // The person takes over there: the view is held.
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You are in control.');
  await expect.poll(async () => (await liveStats(view)).held).toBe(true);
  await expect(view.getByTestId('live-status')).toHaveText(
    "A person is in control. The agent's view is hidden until they hand back.",
  );
  const before = (await liveStats(view)).pictures;
  // The person types for 2 s: the view draws nothing new.
  await clickXterm(watch, which);
  const started = Date.now();
  while (Date.now() - started < 2000) {
    await watch.keyboard.type('x');
    await watch.waitForTimeout(100);
  }
  expect((await liveStats(view)).pictures).toBe(before);
  // The hand-back: pictures again within 3 s.
  await w.getByTestId('app-lease-hand-back').click();
  await expect
    .poll(async () => (await liveStats(view)).pictures, { timeout: 3000, intervals: [100] })
    .toBeGreaterThan(before);
  expect((await liveStats(view)).held).toBe(false);
  await hostCall(page, 'session_close', { handle });
});

test('request_human shows the request in the host and in Salsa\'s page, and the agent hears lease_returned', async ({
  page,
  browser,
}) => {
  const handle = await openThrough(page);
  const reason = '<b>Sign in</b> to the test bank';
  // Salsa's page sees only this session (the dev user's other agents are other tests').
  const main = await salsaPage(browser, '', { sessions: new Set([handle]), approvals: new Set() });
  const asked = await hostCall(page, 'request_human', { handle, kind: 'login', reason });
  expect(asked['isError'], JSON.stringify(asked)).toBe(false);
  expect(asked['structuredContent']['request']['state']).toBe('pending');
  // The host's view of the request: Salsa's sentence, and the reason as text.
  const view = await viewFrame(page, 'request_human');
  await expect(view.getByTestId('live-request-what')).toHaveText('The agent asks you to sign in.');
  await expect(view.getByTestId('live-request-reason')).toHaveText(reason);
  await expect(view.getByTestId('live-request').locator('b')).toHaveCount(0);
  // Salsa's page counts it in the banner's Inbox and the tab's title,
  // as the old page's title did.
  await expect(main.getByTestId('app-nav-inbox-badge')).toHaveText('1', { timeout: 10_000 });
  await expect(main.getByTestId('app-nav-inbox')).toHaveAccessibleName('Inbox 1 agent asks for you');
  await expect(main).toHaveTitle('(1) Targets · Salsa');
  // Salsa's Inbox: the session's row, the request as Salsa's sentence and the agent's words as
  // text.
  await openInbox(main);
  const item = main.locator('tr', { has: main.getByTestId(`app-inbox-session-${handle}`) });
  await expect(item.getByTestId('app-inbox-session-request-reason')).toHaveText(reason, { timeout: 10_000 });
  await expect(item.getByTestId('app-inbox-session-request')).toHaveText('The agent asks you to sign in.');
  await expect(item.getByTestId('app-inbox-session-control').locator('b')).toHaveCount(0);
  // The watching tab's lease bar shows it; the person takes over and hands back there.
  const watch = await salsaPage(browser, `sessions/${handle}?kind=desktop`);
  const w = panel(watch, `join.${handle}`);
  await panelOpen(w, 15_000);
  await expect(w.getByTestId('app-lease-request-reason')).toHaveText(reason);
  await expect(w.getByTestId('app-lease-request-what')).toHaveText('The agent asks you to sign in.');
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You are in control.');
  // Taken, it no longer waits for anyone: the count goes.
  await expect(main.getByTestId('app-nav-inbox-badge')).toHaveText('', { timeout: 10_000 });
  await expect(main.getByTestId('app-nav-inbox')).toHaveAccessibleName('Inbox');
  await expect(main).toHaveTitle('Inbox · Salsa');
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-request')).toBeHidden();
  // The session's row drops its request; the agent hears lease_returned, the request done.
  await expect(item.getByTestId('app-inbox-session-request')).toHaveCount(0, { timeout: 10_000 });
  const waited = await hostCall(page, 'wait_event', { handle });
  expect(waited['structuredContent']['event']).toBe('lease_returned');
  expect(waited['structuredContent']['request']['state']).toBe('done');
  expect(waited['structuredContent']['human_activity']['took_control']).toBe(true);
  await hostCall(page, 'session_close', { handle });
});

test('the live view falls back to stills without WebCodecs', async ({ page }) => {
  const handle = await openThrough(page, '?no-webcodecs=1');
  const view = await viewFrame(page, 'session_open');
  await expect.poll(async () => (await liveStats(view)).stills, { timeout: 15_000 }).toBeGreaterThanOrEqual(1);
  const first = await liveStats(view);
  expect(first.egress).toBe('stills');
  // The xterm changes: the stills follow.
  await hostCall(page, 'act', {
    handle,
    actions: [
      { type: 'click', x: 200, y: 100 },
      { type: 'type', text: 'stills-follow' },
    ],
  });
  await expect.poll(async () => (await liveStats(view)).stills, { timeout: 10_000 }).toBeGreaterThan(first.stills);
  expect((await liveStats(view)).frames).toBe(0);
  expect((await liveStats(view)).keyframes).toBe(0);
  await hostCall(page, 'session_close', { handle });
});
