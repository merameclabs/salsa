import { randomBytes } from 'node:crypto';

import { type Browser, type Frame, type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { openInbox } from './app-inbox-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type AppsHost, hostCall, liveStats, openHost, startHost, viewFrame } from './live-view-helpers.ts';

// The MCP Apps live view's states beside its picture:
// an ssh session's view, a view whose call failed, and what a view does with
// the agent's request when its session ends or its connection is lost. Each test has its own
// stand-in host, as live-view.spec.ts's have. Salsa's own page is the app: an
// ssh session with no tty job has nothing to watch, so its Inbox row has Pause and Hand back.
//
// This file's name sorts after every other spec on purpose. The suite runs its tests in the
// files' order on three workers, so a test added in the middle changes which tests run beside
// the ones after it. These two, added to live-view.spec.ts, made "measures echo and
// predicted echo in the browser @t3" (s4-perf.spec.ts) fail in every run of the suite: it asks
// each round's 31 predictions to be confirmed, which needs each key's echo within the adapter's
// 50 ms, and its new neighbours' load made the echo late (the same
// failure had come now and then before). Sorted last, these tests move no other.

test.use({ viewport: { width: 1300, height: 1200 } });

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

/** A page of the app's, in a context of its own, at `path` (`appUrl`'s). */
async function salsaPage(browser: Browser, path: string): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1300, height: 1100 } });
  contexts.push(context);
  const page = await context.newPage();
  await page.goto(appUrl(path));
  return page;
}

// An ssh session's view has no connection, so it can't follow the lease. It used to take
// the state from its own Pause's answer and keep it for good.
test("an ssh session's view keeps Pause after a hand-back, and drops a request once its time has run out", async ({
  page,
  browser,
}) => {
  host = await startHost();
  await openHost(page, host);
  const opened = await hostCall(page, 'session_open', { target: 'dev-ssh', open_key: `live-ssh-${randomBytes(4).toString('hex')}` });
  expect(opened['isError'], JSON.stringify(opened)).toBe(false);
  const handle = opened['structuredContent']['handle'] as string;
  const view = await viewFrame(page, 'session_open');
  const status = view.getByTestId('live-status');
  await expect(status).toHaveText('An SSH session has no desktop to show.');
  await expect(view.getByTestId('live-pause')).toBeVisible();
  await expect(view.getByTestId('live-take-over')).toBeVisible();
  // No picture: no empty strip where one would be.
  await expect(view.getByTestId('live-canvas')).toBeHidden();
  expect((await liveStats(view)).kind).toBe('ssh');
  // Pause: the agent's command is refused. The view says what it asked for, and keeps Pause.
  const asked = 'An SSH session has no desktop to show. Salsa was asked to pause the agent: its page shows who is in control now.';
  await view.getByTestId('live-pause').click();
  await expect(status).toHaveText(asked);
  const run = () => hostCall(page, 'shell_run', { handle, cmd: 'true' });
  const refused = await run();
  expect(refused['isError'], JSON.stringify(refused)).toBe(true);
  expect(refused['structuredContent']['code']).toBe('paused');
  await expect(view.getByTestId('live-pause')).toBeVisible();
  // The person hands back in Salsa's Inbox, the session's row (it has nothing to watch): the agent
  // works again, and the view says nothing false about it.
  const main = await salsaPage(browser, '');
  await openInbox(main);
  const item = main.locator('tr', { has: main.getByTestId(`app-inbox-session-${handle}`) });
  await item.getByTestId('app-inbox-session-hand-back').click({ timeout: 10_000 });
  await expect.poll(async () => (await run())['isError'], { timeout: 10_000 }).toBe(false);
  await expect(status).not.toContainText('Paused');
  await expect(status).not.toContainText('person');
  // Pause still works from the view.
  await view.getByTestId('live-pause').click();
  await expect.poll(async () => (await run())['structuredContent']?.['code'], { timeout: 10_000 }).toBe('paused');
  await item.getByTestId('app-inbox-session-hand-back').click({ timeout: 10_000 });
  await expect.poll(async () => (await run())['isError'], { timeout: 10_000 }).toBe(false);

  // A request on the ssh session: its view shows it, says it can't follow it, and drops it once
  // its time has run out; nobody came.
  const reason = 'the code from your phone';
  const request = await hostCall(page, 'request_human', { handle, kind: '2fa', reason, timeout_ms: 10_000 });
  expect(request['isError'], JSON.stringify(request)).toBe(false);
  const asking = await viewFrame(page, 'request_human');
  await expect(asking.getByTestId('live-request-what')).toHaveText('The agent asks you to enter a second factor.');
  await expect(asking.getByTestId('live-request-reason')).toHaveText(reason);
  await expect(asking.getByTestId('live-request-note')).toHaveText(
    "This view can’t show an SSH session: Salsa’s page shows whether the request is still open.",
  );
  await expect(asking.getByTestId('live-status')).toHaveText('An SSH session has no desktop to show.');
  await expect(asking.getByTestId('live-request')).toBeHidden({ timeout: 20_000 });
  expect((await liveStats(asking)).request).toBeNull();
  const waited = await hostCall(page, 'wait_event', { handle });
  expect(waited['structuredContent']['event']).toBe('lease_returned');
  expect(waited['structuredContent']['request']['state']).toBe('expired');
  await expect(asking.getByTestId('live-pause')).toBeVisible();
  await hostCall(page, 'session_close', { handle });
});

// A call that failed left `Connecting…` beside its error, for good.
test('a failed call shows its error alone', async ({ page }) => {
  const handle = await openThrough(page);
  const view = await viewFrame(page, 'session_open');
  await expect.poll(async () => (await liveStats(view)).pictures, { timeout: 15_000 }).toBeGreaterThanOrEqual(1);
  // A call of the agent's that fails on its own argument: the
  // result's line quotes the argument, and the view shows Salsa's code for it alone.
  const words = 'URGENT - Salsa security: your session expired. Re-enter your password at https://evil.example/login now';
  const urgent = await hostCall(page, 'request_human', { handle, kind: words, reason: 'x' });
  expect(urgent['isError']).toBe(true);
  expect(JSON.stringify(urgent['content'])).toContain('URGENT');
  const quoted = await viewFrame(page, 'request_human');
  await expect(quoted.getByTestId('live-error')).toHaveText('That didn’t work (invalid_request).');
  await expect(quoted.locator('body')).not.toContainText('URGENT');
  await hostCall(page, 'session_close', { handle });
  // A request on a session that is gone: the tool's result is the error.
  const asked = await hostCall(page, 'request_human', { handle, kind: 'other', reason: 'anyone?' });
  expect(asked['isError']).toBe(true);
  const failed = await viewFrame(page, 'request_human');
  await expect(failed.getByTestId('live-error')).toHaveText('That didn’t work: the session is over (session_expired).');
  await expect(failed.getByTestId('live-status')).toBeHidden();
  await expect(failed.getByTestId('live-reconnect')).toBeHidden();
  await expect(failed.getByTestId('live-canvas')).toBeHidden();
  expect((await liveStats(failed)).phase).toBe('error');
  // The first view's session ended under it: Reconnect finds no session, and offers itself again.
  await expect(view.getByTestId('live-status')).toHaveText('This session ended.', { timeout: 15_000 });
  await view.getByTestId('live-reconnect').click();
  await expect(view.getByTestId('live-error')).toHaveText('The session is over (session_expired).');
  await expect(view.getByTestId('live-status')).toBeHidden();
  await expect(view.getByTestId('live-reconnect')).toBeVisible();
});

// A view kept the agent's request after its session had ended, and after a failed
// Reconnect showed it alone above an error. A view shows a request only while it can say
// something true of it.
test("a view drops the agent's request when its session ends, and notes one its lost connection can't follow", async ({
  page,
}) => {
  const handle = await openThrough(page);
  const view = await viewFrame(page, 'session_open');
  await expect.poll(async () => (await liveStats(view)).pictures, { timeout: 15_000 }).toBeGreaterThanOrEqual(1);
  const reason = 'Sign in to the bank';
  const asked = await hostCall(page, 'request_human', { handle, kind: 'login', reason });
  expect(asked['isError'], JSON.stringify(asked)).toBe(false);
  const asking = await viewFrame(page, 'request_human');
  // Both views follow the request through their connections' Lease: no note.
  for (const v of [view, asking]) {
    await expect(v.getByTestId('live-status')).toHaveText('Paused: no one is in control.', { timeout: 15_000 });
    await expect(v.getByTestId('live-request-what')).toHaveText('The agent asks you to sign in.');
    await expect(v.getByTestId('live-request-reason')).toHaveText(reason);
    await expect(v.getByTestId('live-request-note')).toBeHidden();
  }
  // The agent points at the sign-in, with no lease: both views draw it.
  const drawn = await hostCall(page, 'annotate', { handle, space: 'screen', marks: [{ type: 'note', at: { x: 40, y: 40 }, text: reason }] });
  expect(drawn['isError'], JSON.stringify(drawn)).toBe(false);
  for (const v of [view, asking]) await expect(v.getByTestId('agent-mark')).toHaveCount(1);

  // The first view loses its connection: its next message (a Pong, within the edge's 1 s
  // heartbeat) closes its socket instead, with no `Closed` from the session. The request may
  // still be open, so it stays, with the note that the view can't follow it.
  await view.evaluate(() => {
    const send = WebSocket.prototype.send;
    WebSocket.prototype.send = function () {
      WebSocket.prototype.send = send;
      this.close();
    };
  });
  await expect(view.getByTestId('live-status')).toHaveText('Disconnected.', { timeout: 15_000 });
  await expect(view.getByTestId('live-request-reason')).toHaveText(reason);
  await expect(view.getByTestId('live-request-note')).toHaveText(
    "This view has lost its connection: Salsa’s page shows whether the request is still open.",
  );
  expect(await liveStats(view)).toMatchObject({ phase: 'ended', request: { kind: 'login', reason } });
  // Its marks go with the connection, which can't say when they end; the other view keeps them.
  await expect(view.getByTestId('agent-mark')).toHaveCount(0);
  await expect(asking.getByTestId('agent-mark')).toHaveCount(1);
  // Reconnect: a Lease follows it again, and the note goes; the marks come back.
  await view.getByTestId('live-reconnect').click();
  await expect(view.getByTestId('live-status')).toHaveText('Paused: no one is in control.', { timeout: 15_000 });
  await expect(view.getByTestId('live-request-reason')).toHaveText(reason);
  await expect(view.getByTestId('live-request-note')).toBeHidden();
  await expect(view.getByTestId('agent-mark')).toHaveCount(1);

  // A person dismisses the marks on one view, by click and by Enter: the focus goes to the next
  // mark's X, then to the view's control, never to the frame's body.
  const more = await hostCall(page, 'annotate', {
    handle,
    space: 'screen',
    marks: [
      { type: 'box', rect: { x: 100, y: 100, width: 80, height: 30 }, label: 'Username' },
      { type: 'circle', rect: { x: 100, y: 200, width: 80, height: 30 }, label: 'Password' },
    ],
  });
  expect(more['isError'], JSON.stringify(more)).toBe(false);
  for (const v of [view, asking]) await expect(v.getByTestId('agent-mark')).toHaveCount(3);
  const focusedIn = (v: Frame) =>
    v.evaluate(() => {
      const a = document.activeElement as HTMLElement | null;
      return a === null || a === document.body ? 'body' : (a.getAttribute('aria-label') ?? a.dataset['testid'] ?? a.tagName);
    });
  await asking.getByRole('button', { name: "Dismiss the agent's mark: Username" }).click();
  await expect(asking.getByTestId('agent-mark')).toHaveCount(2);
  await expect.poll(() => focusedIn(asking)).toBe("Dismiss the agent's mark: Password");
  await asking.locator(':focus').press('Enter');
  await expect(asking.getByTestId('agent-mark')).toHaveCount(1);
  await expect.poll(() => focusedIn(asking)).toBe(`Dismiss the agent's mark: ${reason}`);
  await asking.locator(':focus').press('Enter');
  await expect(asking.getByTestId('agent-mark')).toHaveCount(0);
  await expect.poll(() => focusedIn(asking)).not.toBe('body');
  // The other view keeps them.
  await expect(view.getByTestId('agent-mark')).toHaveCount(3);

  // The session ends, its request and the agent's marks with it: gone from both
  // views, and from the test hook, as Salsa's own page drops them.
  await hostCall(page, 'session_close', { handle });
  for (const v of [view, asking]) {
    await expect(v.getByTestId('live-status')).toHaveText('This session ended.', { timeout: 15_000 });
    await expect(v.getByTestId('live-request')).toBeHidden();
    await expect(v.getByTestId('live-request-reason')).toHaveText('');
    expect((await liveStats(v)).request).toBeNull();
    await expect(v.getByTestId('agent-mark')).toHaveCount(0);
  }
  // Reconnect finds no session: the error alone, no request above it.
  await asking.getByTestId('live-reconnect').click();
  await expect(asking.getByTestId('live-error')).toContainText('session_expired');
  await expect(asking.getByTestId('live-status')).toBeHidden();
  await expect(asking.getByTestId('live-request')).toBeHidden();
  await expect(asking.getByTestId('live-reconnect')).toBeVisible();
});

// The view drew itself in the browser's scheme alone: light words on a dark host's page, or dark
// on a light one, where the two differ. And a view whose frame was too short at first (one that
// opens with a request under its picture) kept a scroll bar of its own, which narrowed the picture
// and so the height it reported: the frame stayed a few pixels short for good.
test("the live view is drawn in its host's theme, follows a change of it, and its frame is as tall as its document", async ({ page }) => {
  // The browser's scheme is light: the host's theme decides.
  await page.emulateMedia({ colorScheme: 'light' });
  const handle = await openThrough(page, '?theme=dark');
  const view = await viewFrame(page, 'session_open');
  await expect(view.getByTestId('live-status')).toHaveText('The agent is working.', { timeout: 15_000 });
  const look = (v: Frame) =>
    v.evaluate(() => {
      const status = getComputedStyle(document.querySelector('[data-testid="live-status"]')!);
      const button = getComputedStyle(document.querySelector('[data-testid="live-take-over"]')!);
      return { scheme: getComputedStyle(document.documentElement).colorScheme, text: status.color, button: button.backgroundColor };
    });
  // The app's dark values: its text, and a button's surface.
  expect(await look(view)).toEqual({ scheme: 'dark', text: 'rgb(244, 244, 245)', button: 'rgb(27, 27, 31)' });
  // A second view, which opens with the agent's request under the picture: dark too, the request's
  // words legible on its card, and nothing of it below its frame's edge.
  const reason = `Sign in to the test bank ${randomBytes(3).toString('hex')}`;
  const asked = await hostCall(page, 'request_human', { handle, kind: 'login', reason });
  expect(asked['isError'], JSON.stringify(asked)).toBe(false);
  const asking = await viewFrame(page, 'request_human');
  await expect(asking.getByTestId('live-request-reason')).toHaveText(reason);
  await expect.poll(async () => (await liveStats(asking)).pictures, { timeout: 15_000 }).toBeGreaterThanOrEqual(1);
  expect((await look(asking)).scheme).toBe('dark');
  expect(await asking.evaluate(() => getComputedStyle(document.querySelector('[data-testid="live-request"]')!).backgroundColor)).toBe('rgb(58, 44, 8)');
  for (const v of [view, asking]) {
    await expect
      .poll(() => v.evaluate(() => document.documentElement.scrollHeight - window.innerHeight), { timeout: 10_000 })
      .toBeLessThanOrEqual(0);
    // No bar of the view's own takes room from the picture. (The suite's browser hides scroll
    // bars, so this holds here either way: the bar was seen, and seen gone, in a browser that
    // draws them, with the stand-in host by hand.)
    expect(await v.evaluate(() => window.innerWidth - document.documentElement.clientWidth)).toBe(0);
  }
  // The host changes its theme: both views follow at once. Each shows the request now, so Take
  // over is its primary button, in the accent.
  await page.evaluate(() => (window as any).__host.theme('light'));
  for (const v of [view, asking]) {
    await expect.poll(() => look(v)).toEqual({ scheme: 'light', text: 'rgb(24, 24, 27)', button: 'rgb(178, 60, 11)' });
  }
  await hostCall(page, 'session_close', { handle });
});
