// The links the old page gave out, opened once it is gone: the server's root
// sends the browser to the app, and each old link to the app's view of the same thing. A held
// call's confirmation (`/?confirm=ID`) and a hosted client's authorization request
// (`/?consent=ID`), on the login server; a join link (`/?join=ID`), of a terminal and of a desktop,
// on the --dev server, where it carried no kind: the server names the running session's, and an
// agent's desktop's for its Watch link (`/?join=HANDLE`).

import { randomBytes } from 'node:crypto';

import { type Page, type Request, expect, test } from '@playwright/test';

import {
  appSignIn,
  appSignedIn,
  appUrl,
  hookOf,
  idpSignIn,
  openAppShell,
  panel,
  panelOpen,
  screenText,
  typeLine,
} from './app-helpers.ts';
import { card, holdCommand, mintToken } from './app-inbox-helpers.ts';
import { desktopStats, detail, openDesktop } from './desktop-app-helpers.ts';
import { desktopFor, env, rest } from './desktop-helpers.ts';
import { authorizeUrl, loginUrl, registerApp, salsaUrl } from './helpers.ts';

/** The old page's link `?QUERY` on the server at `base`: its root. */
function oldLink(base: string, query: string): string {
  return `${base}/?${query}`;
}

/** The session id of the session `page` shows, once it has one. */
async function sessionOf(page: Page): Promise<string> {
  let id: string | null | undefined = null;
  await expect.poll(async () => (id = (await hookOf(page).state())?.session) ?? null).not.toBeNull();
  return id!;
}

test('the server root opens the app', async ({ page }) => {
  await page.goto(`${salsaUrl()}/`);
  await expect(page).toHaveURL(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  // A query the old page read (its transport, say) opens the app's home, and carries the page's
  // own parameters there, which the app reads when it loads.
  await page.goto(oldLink(salsaUrl(), 'transport=wss'));
  await expect(page).toHaveURL(appUrl('?transport=wss'));
  await expect(page.getByTestId('app-home')).toBeVisible();
});

test("an old confirmation link opens the confirmation, through the app's sign-in when signed out", async ({ browser }) => {
  const page = await appSignedIn(browser, 'erin@example.test', 'me/agents');
  const { token } = await mintToken(page, ['prod-ssh']);
  const suffix = randomBytes(4).toString('hex');
  const held = await holdCommand(page, token, 'prod-ssh', `echo old-link-${suffix}`);

  // Signed in: the confirmation's own view.
  await page.goto(oldLink(loginUrl(), `confirm=${held.id}`));
  await expect(page).toHaveURL(appUrl(`confirmations/${held.id}`, loginUrl()));
  const view = card(page, held.id);
  await expect(view).toBeVisible();
  await expect(view.getByTestId('app-confirm-detail')).toHaveText(`echo old-link-${suffix}`);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('It waits for you.');

  // Signed out, in a context of its own: the sign-in, then back to the same confirmation.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  try {
    const other = await context.newPage();
    await other.goto(oldLink(loginUrl(), `confirm=${held.id}`));
    await expect(other.getByTestId('app-sign-in')).toBeVisible();
    await other.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(other, 'erin@example.test');
    await expect(other).toHaveURL(appUrl(`confirmations/${held.id}`, loginUrl()));
    await expect(card(other, held.id).getByTestId('app-confirm-detail')).toHaveText(`echo old-link-${suffix}`);
  } finally {
    await context.close();
  }

  // Declined from the old link's view: the agent is told.
  await view.getByTestId('app-confirm-no').click();
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.');
  await page.context().close();
});

test("an old authorization request's link opens its consent page, and its answer reaches the app", async ({ browser }) => {
  const app = await registerApp('old-link', 'Old link app');
  const page = await appSignedIn(browser, 'alice@example.test');
  try {
    const state = randomBytes(8).toString('hex');
    await page.goto(authorizeUrl(app, state));
    await expect(page.getByTestId('app-consent-request')).toBeVisible();
    const id = /^\/app\/consent\/([A-Za-z0-9_-]{43})$/.exec(new URL(page.url()).pathname)?.[1];
    expect(id).toBeDefined();
    // The old page's link of the same request.
    await page.goto(oldLink(loginUrl(), `consent=${id}`));
    await expect(page).toHaveURL(appUrl(`consent/${id}`, loginUrl()));
    await expect(page.getByTestId('app-consent-request')).toBeVisible();
    await expect(page.getByTestId('app-consent-client-id')).toHaveText(app.clientId);
    // Allow: the browser goes to the app's redirect URI with a code and the request's state.
    const prefix = `http://127.0.0.1:${app.port}/callback?`;
    const request = page.waitForRequest((r: Request) => r.url().startsWith(prefix));
    await page.getByTestId('app-consent-allow').click();
    const url = new URL((await request).url());
    expect(url.searchParams.get('state')).toBe(state);
    expect(url.searchParams.get('code')).toMatch(/^[A-Za-z0-9_-]{43}$/);
  } finally {
    await page.context().close();
  }
});

test("an old join link opens the terminal's session, and the desktop's, each in its own kind", async ({ page, context }) => {
  test.setTimeout(90_000);
  // A terminal: the person's own session, joined from a second tab.
  await openAppShell(page);
  const terminal = await sessionOf(page);
  const joined = await context.newPage();
  await joined.goto(oldLink(salsaUrl(), `join=${encodeURIComponent(terminal)}`));
  await expect(joined).toHaveURL(appUrl(`sessions/${encodeURIComponent(terminal)}?kind=terminal`));
  await panelOpen(panel(joined, `join.${terminal}`));
  const word = `joined-${randomBytes(3).toString('hex')}`;
  await typeLine(page, `echo ${word}`);
  await expect.poll(() => screenText(joined)).toMatch(new RegExp(`^${word}$`, 'm'));
  await joined.close();

  // A desktop: the link carried no kind, and the server names the running session's.
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  try {
    await openDesktop(page, desk.target);
    const desktop = await sessionOf(page);
    const watcher = await context.newPage();
    await watcher.goto(oldLink(salsaUrl(), `join=${encodeURIComponent(desktop)}`));
    await expect(watcher).toHaveURL(appUrl(`sessions/${encodeURIComponent(desktop)}?kind=desktop`));
    await panelOpen(panel(watcher, `join.${desktop}`));
    await expect.poll(async () => (await desktopStats(watcher)).frames, { timeout: 10_000 }).toBeGreaterThan(0);
    await watcher.close();
    // The page's own parameters go with the link (the guide's stills join link and
    // `?transport=wss` lost them at the root): the session comes as stills, over WSS.
    const stills = await context.newPage();
    await stills.goto(oldLink(salsaUrl(), `join=${encodeURIComponent(desktop)}&egress=stills&transport=wss`));
    await expect(stills).toHaveURL(
      appUrl(`sessions/${encodeURIComponent(desktop)}?kind=desktop&transport=wss&egress=stills`),
    );
    await panelOpen(panel(stills, `join.${desktop}`));
    await expect(await detail(stills, 'egress')).toHaveText('Stills');
    await expect(await detail(stills, 'transport')).toHaveText('WSS');
    await stills.close();
  } finally {
    await desk.done();
  }
});

test("an old Watch link of an agent's desktop opens it as a desktop", async ({ page }) => {
  test.setTimeout(90_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  try {
    // The dev agent's desktop session: the old page's Watch link joined its handle.
    const opened = await rest(page, 'POST', '/sessions', { target: desk.target, open_key: `old-link-${randomBytes(4).toString('hex')}` });
    expect(opened.status).toBe(201);
    const handle = opened.body['handle'] as string;
    try {
      await page.goto(oldLink(salsaUrl(), `join=${handle}`));
      await expect(page).toHaveURL(appUrl(`sessions/${handle}?kind=desktop`));
      const watching = panel(page, `join.${handle}`);
      await panelOpen(watching);
      await expect(watching.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
      await expect.poll(async () => (await desktopStats(page)).frames, { timeout: 10_000 }).toBeGreaterThan(0);
    } finally {
      await rest(page, 'DELETE', `/sessions/${handle}`);
    }
  } finally {
    await desk.done();
  }
});

test('an old sign-in failure opens the app\'s sign-in with its reason', async ({ page }) => {
  await page.goto(oldLink(loginUrl(), 'login_error=login_expired'));
  await expect(page).toHaveURL(appUrl('sign-in?login_error=login_expired', loginUrl()));
  await expect(page.getByTestId('app-sign-in-error')).toHaveText('The sign-in took too long or was started elsewhere. Sign in again.');
  // And the sign-in works from there.
  await appSignIn(page, 'alice@example.test');
});
