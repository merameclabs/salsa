// A person's agents' confirmations and live sessions in the app, on
// the --dev server, whose browser is the dev user and whose agent is dev: an act the policy holds
// on a desktop tagged prod shows in the banner's Inbox without a reload, wherever the person is,
// and in the inbox with its screen; confirmed there, the agent's call runs; declined, it is
// refused. The link the held call gives opens it on its own page, which says once it was answered.
// The agent's sessions are listed, and Watch opens one, watching. A confirmation coming and being
// answered never resizes an open terminal.
//
// Every test's confirmations are the dev user's, and other tests (agent runs) hold acts too: each
// finds its own card by its id, and never decides another's.

import { randomBytes } from 'node:crypto';

import { type Page, expect, firefox, test, webkit } from '@playwright/test';

import { appUrl, expectTitle, hookOf, openAppShell, panel, panelOpen } from './app-helpers.ts';
import { card, heldOf, holdAct, openInbox, pageApi } from './app-inbox-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env, salsaCli, stopVnc } from './desktop-helpers.ts';
import { salsaUrl, waitingAnswer } from './helpers.ts';

let desktops: Desktop[] = [];
let handles: string[] = [];
test.afterEach(async ({ page }) => {
  for (const handle of handles) await devMcp(page, 'session_close', { handle }).catch(() => {});
  await Promise.all(desktops.map((d) => d.done()));
  desktops = [];
  handles = [];
});

/** A desktop tagged prod, for this test. */
async function prodDesktop(): Promise<Desktop> {
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);
  return desk;
}

/** The sizes a confirmation's picture is held to: a laptop's, a phone's, and a window so low that the
 * picture is at its least height. */
const SIZES = [
  { width: 1360, height: 860 },
  { width: 390, height: 844 },
  { width: 1360, height: 500 },
] as const;

/** Card `id`'s marker, and its field's box, are on the picture itself, in pixels, at every size: the
 * marker's middle on pixel `at` of the picture, the box around `field`. A person confirms by them. */
async function onThePicture(page: Page, id: string, at: { x: number; y: number }, field: { x: number; y: number; width: number; height: number } | null, browser: string): Promise<void> {
  const c = card(page, id);
  const image = c.getByTestId('app-confirm-screen-image');
  await expect.poll(() => image.evaluate((i) => (i as HTMLImageElement).naturalWidth), { timeout: 15_000 }).toBeGreaterThan(0);
  for (const size of SIZES) {
    await page.setViewportSize(size);
    // The page has the new size once its navigation has folded or unfolded beside the card.
    await expect
      .poll(() => c.evaluate(async (el) => {
        const at = () => JSON.stringify(el.getBoundingClientRect());
        const before = at();
        await new Promise((r) => setTimeout(r, 300));
        return before === at() && el.getBoundingClientRect().width > innerWidth / 2;
      }))
      .toBe(true);
    // Measured at once: other tests' cards may come and go above it.
    const m = await c.evaluate((el) => {
      const rect = (testid: string) => el.querySelector(`[data-testid="${testid}"]`)?.getBoundingClientRect().toJSON() as { x: number; y: number; width: number; height: number; bottom: number } | undefined;
      const i = el.querySelector<HTMLImageElement>('[data-testid="app-confirm-screen-image"]')!;
      const border = Number.parseFloat(getComputedStyle(i).borderLeftWidth);
      return {
        image: rect('app-confirm-screen-image')!, marker: rect('app-confirm-target')!, field: rect('app-confirm-field'), no: rect('app-confirm-no')!,
        card: el.getBoundingClientRect().height, border, natural: { width: i.naturalWidth, height: i.naturalHeight },
      };
    });
    const said = JSON.stringify({ browser, size, m });
    const across = (m.image.width - 2 * m.border) / m.natural.width;
    const down = (m.image.height - 2 * m.border) / m.natural.height;
    expect(Math.abs(across / down - 1), `undistorted: ${said}`).toBeLessThan(0.01);
    const near = (got: number, want: number) => expect(Math.abs(got - want), said).toBeLessThanOrEqual(1.5);
    near(m.marker.x + m.marker.width / 2, m.image.x + m.border + (at.x + 0.5) * across);
    near(m.marker.y + m.marker.height / 2, m.image.y + m.border + (at.y + 0.5) * down);
    if (field !== null) {
      near(m.field!.x, m.image.x + m.border + field.x * across);
      near(m.field!.y, m.image.y + m.border + field.y * down);
      near(m.field!.width, field.width * across);
      near(m.field!.height, field.height * down);
    }
    // The whole card, picture and both buttons, fits the screen, but for the low one.
    if (size.height > 500) expect(m.card, said).toBeLessThan(size.height);
  }
  await page.setViewportSize({ width: 1280, height: 720 });
}

/** The same in Firefox and in WebKit, as the dev user there. */
async function inOtherBrowsers(id: string, at: { x: number; y: number }, field: { x: number; y: number; width: number; height: number } | null): Promise<void> {
  for (const type of [firefox, webkit]) {
    // The dev shell's WebKit doesn't know this flag of Playwright's.
    const browser = await type.launch(type === webkit ? { ignoreDefaultArgs: ['--disable-audio-output'] } : {});
    try {
      const page = await browser.newPage({ ignoreHTTPSErrors: true });
      await page.goto(appUrl('inbox'));
      await expect(card(page, id)).toBeVisible({ timeout: 20_000 });
      await onThePicture(page, id, at, field, type.name());
    } finally {
      await browser.close();
    }
  }
}

test('a held act shows in the Inbox without a reload, with its screen, and is confirmed there; the agent then acts @app', async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await prodDesktop();
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const held = await holdAct(page, desk.target);
  handles.push(held.handle);
  expect(new URL(held.url).pathname).toBe(`/app/confirmations/${held.id}`);

  // Wherever the person is: the banner's badge counts it, without a reload.
  await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText(/^[1-9][0-9]*\+?$/, { timeout: 10_000 });
  await expect(page.getByTestId('app-nav-inbox')).toHaveAccessibleName(
    // Another test's agent may ask for the dev user at the same time (live-view.spec.ts).
    /^Inbox (1 confirmation waits for you|\d+ confirmations wait for you)(, (1 agent asks|\d+ agents ask) for you)?$/,
  );

  await openInbox(page);
  const c = card(page, held.id);
  await expect(c).toBeVisible();
  await expect(c.getByTestId('app-confirm-plain')).toHaveText(`dev wants to use the mouse on ${desk.target}`);
  await expect(c.getByTestId('app-confirm-what')).toHaveText('Dev mode’s agent · pointer');
  await expect(c.getByTestId('app-confirm-detail')).toHaveText('click 200,100 left x1');
  await expect(c.getByTestId('app-confirm-expires')).toHaveText(/^Expires in \d+ (s|min)$/);
  await expect(c.getByTestId('app-confirm-binds')).toHaveText('It runs only if the screen under the numbered marks is unchanged.');
  // The screen it was held on, loaded, with marker 1 on (200, 100) of the picture.
  const image = c.getByTestId('app-confirm-screen-image');
  await expect.poll(() => image.evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
  await expect(c.getByTestId('app-confirm-target')).toHaveText(['1']);
  const marker = await c.getByTestId('app-confirm-target').evaluate((m) => ({ left: (m as HTMLElement).style.left, top: (m as HTMLElement).style.top }));
  const natural = await image.evaluate((i) => ({ w: (i as HTMLImageElement).naturalWidth, h: (i as HTMLImageElement).naturalHeight }));
  expect(Number.parseFloat(marker.left)).toBeCloseTo((200.5 / natural.w) * 100, 1);
  expect(Number.parseFloat(marker.top)).toBeCloseTo((100.5 / natural.h) * 100, 1);

  // On a laptop, a phone and a low window, in three browsers.
  await onThePicture(page, held.id, { x: 200, y: 100 }, null, 'chromium');
  await inOtherBrowsers(held.id, { x: 200, y: 100 }, null);
  // In the list it is a small picture: a press shows it large in its place, its mark on the same
  // point of it, and a press again small.
  await page.setViewportSize({ width: 1280, height: 800 });
  const zoom = c.getByTestId('app-confirm-screen-zoom');
  await expect(zoom).toHaveAttribute('aria-expanded', 'false');
  await expect(zoom).toHaveAccessibleName(/The numbers mark where it acts\. Show it larger$/);
  const small = (await image.boundingBox())!;
  expect(small.height).toBeLessThanOrEqual(150);
  await zoom.click();
  await expect(zoom).toHaveAttribute('aria-expanded', 'true');
  await expect(zoom).toHaveAccessibleName(/Show it smaller$/);
  const large = (await image.boundingBox())!;
  expect(large.height).toBeGreaterThan(2 * small.height);
  await onThePicture(page, held.id, { x: 200, y: 100 }, null, 'chromium, enlarged');
  await page.setViewportSize({ width: 1280, height: 800 });
  await zoom.click();
  await expect(zoom).toHaveAttribute('aria-expanded', 'false');

  // The second press of a double-click decides nothing (in a list it lands on the next card's
  // button, once the first one's card has gone from under the pointer): it still waits.
  await c.getByTestId('app-confirm-no').dispatchEvent('click', { detail: 2 });
  await c.getByTestId('app-confirm-yes').dispatchEvent('click', { detail: 2 });
  expect((await pageApi(page, 'GET', `/me/approvals/${held.id}`)).body.status).toBe('pending');
  await expect(c.getByTestId('app-confirm-yes')).not.toHaveAttribute('aria-busy', 'true');

  // Confirm: the card goes, the status says so, and the same act runs.
  await c.getByTestId('app-confirm-yes').click();
  await expect(page.getByTestId('app-inbox-status')).toHaveText(`Confirmed: use the mouse on ${desk.target}.`);
  await expect(c).toHaveCount(0);
  const ran = await devMcp(page, 'act', held.act);
  expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);
});

test("a held type_secret's screen boxes the field it types into, beside the click's marker, and is confirmed there @app", async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const desk = await desktopFor(state);
  desktops.push(desk);
  const ref = `${desk.target}-otp`;
  expect(salsaCli(['secret', 'set', ref, '--target', desk.target, '--typeable'], state, `Otp${randomBytes(6).toString('hex')}`).status).toBe(0);
  await page.goto(appUrl('inbox'));
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  try {
    const opened = await devMcp(page, 'session_open', { target: desk.target, open_key: `inbox-field-${Date.now()}` });
    expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
    const handle = opened.sc['handle'] as string;
    handles.push(handle);
    expect((await devMcp(page, 'observe', { handle })).isError).toBe(false);
    // The field, in the desktop's pixels: the click is at its centre.
    const field = { x: 300, y: 200, width: 240, height: 30 };
    const act = { handle, space: 'screen', return: 'none', actions: [{ type: 'type_secret', ref, region: field }] };
    const held = heldOf(await devMcp(page, 'act', act));

    // The item names the field in the image's pixels, beside the click's marker.
    const item = await pageApi(page, 'GET', `/me/approvals/${held.id}`);
    expect(item.status).toBe(200);
    const screen = item.body.screen as { width: number; image: { width: number }; region: { x: number; y: number; width: number; height: number }; targets: { x: number; y: number }[] };
    const k = screen.image.width / screen.width;
    const r = screen.region;
    for (const [got, want] of [
      [r.x, field.x * k],
      [r.y, field.y * k],
      [r.width, field.width * k],
      [r.height, field.height * k],
    ] as const) {
      expect(Math.abs(got - want), JSON.stringify(screen)).toBeLessThanOrEqual(2);
    }

    const c = card(page, held.id);
    await expect(c).toBeVisible({ timeout: 10_000 });
    const image = c.getByTestId('app-confirm-screen-image');
    await expect.poll(() => image.evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
    await expect(c.getByTestId('app-confirm-target')).toHaveText(['1']);
    // The box sits on the region's pixels of the picture as it is shown, the marker inside it:
    // measured at once, as other tests' cards may come and go above it and move the card.
    const { shown, box, marker } = await c.getByTestId('app-confirm-screen').evaluate((f) => {
      const rect = (testid: string) => f.querySelector(`[data-testid="${testid}"]`)!.getBoundingClientRect();
      const i = f.querySelector('img')!;
      const r = i.getBoundingClientRect();
      const b = Number.parseFloat(getComputedStyle(i).borderLeftWidth);
      return {
        shown: { x: r.x + b, y: r.y + b, scale: (r.width - 2 * b) / i.naturalWidth },
        box: rect('app-confirm-field').toJSON() as { x: number; y: number; width: number; height: number },
        marker: rect('app-confirm-target').toJSON() as { x: number; y: number; width: number; height: number },
      };
    });
    for (const [got, want] of [
      [box.x, shown.x + r.x * shown.scale],
      [box.y, shown.y + r.y * shown.scale],
      [box.width, r.width * shown.scale],
      [box.height, r.height * shown.scale],
    ] as const) {
      expect(Math.abs(got - want), JSON.stringify({ box, shown, r })).toBeLessThanOrEqual(2);
    }
    const centre = { x: marker.x + marker.width / 2, y: marker.y + marker.height / 2 };
    expect(centre.x).toBeGreaterThan(box.x);
    expect(centre.x).toBeLessThan(box.x + box.width);
    expect(centre.y).toBeGreaterThan(box.y);
    expect(centre.y).toBeLessThan(box.y + box.height);
    await onThePicture(page, held.id, screen.targets[0]!, r, 'chromium');
    await inOtherBrowsers(held.id, screen.targets[0]!, r);
    await expect(image).toHaveAttribute('alt', /The box marks the field the secret is typed into/);

    // Confirmed there, the agent's typing runs.
    await c.getByTestId('app-confirm-yes').click();
    await expect(c).toHaveCount(0);
    const typed = await devMcp(page, 'act', act);
    expect(typed.isError, JSON.stringify(typed.sc)).toBe(false);
  } finally {
    salsaCli(['secret', 'remove', ref], state);
  }
});

test("a held act declined in the inbox is refused to the agent, and the agent's words are text @app", async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await prodDesktop();
  await page.goto(appUrl('inbox'));
  await expect(page.getByTestId('app-inbox')).toBeVisible();
  const opened = await devMcp(page, 'session_open', { target: desk.target, open_key: `inbox-decline-${Date.now()}` });
  const handle = opened.sc['handle'] as string;
  handles.push(handle);
  const words = '<b>Close</b> the dialog';
  const act = { handle, return: 'none', actions: [{ type: 'click', x: 30, y: 40 }], justification: words };
  const held = await devMcp(page, 'act', act);
  const id = (held.sc['approval'] as { id: string }).id;
  const c = card(page, id);
  // The inbox shows it as it comes, without a reload.
  await expect(c).toBeVisible({ timeout: 10_000 });
  await expect(c.getByTestId('app-confirm-why-text')).toHaveText(words);
  await expect(c.getByTestId('app-confirm-why').locator('b')).toHaveCount(0);
  await c.getByTestId('app-confirm-no').click();
  await expect(page.getByTestId('app-inbox-status')).toHaveText(`Declined: use the mouse on ${desk.target}.`);
  await expect(c).toHaveCount(0);
  const refused = await devMcp(page, 'act', act);
  expect(refused.isError).toBe(true);
  expect(refused.sc['code']).toBe('policy_denied');
});

test("a held call's link opens its confirmation, which says once it was answered and used @app", async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await prodDesktop();
  await page.goto(appUrl());
  const held = await holdAct(page, desk.target, 300, 200);
  handles.push(held.handle);
  await page.goto(held.url);
  await expect(page.getByTestId('app-confirmation')).toBeVisible();
  await expectTitle(page, 'Confirmation · Salsa');
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  const c = card(page, held.id);
  await expect(c.getByTestId('app-confirm-plain')).toHaveText(`dev wants to use the mouse on ${desk.target}`);
  await expect(c.getByTestId('app-confirm-what')).toHaveText('Dev mode’s agent · pointer');
  await expect(c.getByTestId('app-confirm-detail')).toHaveText('click 300,200 left x1');
  const image = c.getByTestId('app-confirm-screen-image');
  await expect.poll(() => image.evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
  // On its own page the screen is large, and a press on it opens it at its full size, to read
  // what is small.
  await expect(c.getByTestId('app-confirm-screen-zoom')).toHaveCount(0);
  const natural = await image.evaluate((i) => (i as HTMLImageElement).naturalWidth);
  const [whole] = await Promise.all([page.waitForEvent('popup'), image.click()]);
  await expect.poll(() => whole.locator('img').evaluate((i) => (i as HTMLImageElement).naturalWidth)).toBe(natural);
  await whole.close();

  await c.getByTestId('app-confirm-yes').click();
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Confirmed: it runs when the agent tries again.');
  await expect(page.getByTestId('app-confirm-state')).toBeFocused();
  await expect(page.getByTestId('app-confirm-status')).toHaveText(`Confirmed: use the mouse on ${desk.target}.`);
  await expect(c.getByTestId('app-confirm-yes')).toHaveCount(0);
  const ran = await devMcp(page, 'act', held.act);
  expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);
  // The link opened again: it was answered, and used; no buttons, and no screen (it is dropped).
  await page.goto(held.url);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Confirmed, and it ran.');
  await expect(c.getByTestId('app-confirm-yes')).toHaveCount(0);
  await expect(c.getByTestId('app-confirm-screen')).toHaveCount(0);

  // One answered elsewhere while the page shows it: the page follows.
  const other = await holdAct(page, desk.target, 310, 210);
  await page.goto(other.url);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  const decided = await page.request.post(`${salsaUrl()}/api/v1/me/approvals/${other.id}`, { data: { decision: 'decline' } });
  expect(decided.status()).toBe(200);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.', { timeout: 10_000 });

  // One read of it that fails meanwhile (the server away for a moment) doesn't end the page's reads.
  const third = await holdAct(page, desk.target, 320, 220);
  await page.goto(third.url);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  let failed = 0;
  const reads = (u: URL) => u.pathname === `/api/v1/me/approvals/${third.id}`;
  await page.route(reads, (route) =>
    route.request().method() === 'GET' && failed++ === 0
      ? route.fulfill({ status: 503, contentType: 'application/problem+json', body: JSON.stringify({ type: 'about:blank', title: 'Away', status: 503, code: 'store_away', detail: 'away' }) })
      : route.continue(),
  );
  await expect.poll(() => failed, { timeout: 10_000 }).toBeGreaterThan(0);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  const declined = await page.request.post(`${salsaUrl()}/api/v1/me/approvals/${third.id}`, { data: { decision: 'decline' } });
  expect(declined.status()).toBe(200);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Declined: the agent was told.', { timeout: 10_000 });
  await page.unroute(reads);

  // Reads that go on failing don't leave it up with its buttons as if it still waited: the second
  // in a row shows why, with Retry, which reads it again. One refused because of who asks shows so
  // at once, and isn't asked again.
  const fourth = await holdAct(page, desk.target, 330, 230);
  await page.goto(fourth.url);
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  const problem = (status: number, code: string) => ({ status, contentType: 'application/problem+json', body: JSON.stringify({ type: 'about:blank', title: code, status, code, detail: code }) });
  const again = (u: URL) => u.pathname === `/api/v1/me/approvals/${fourth.id}`;
  await page.route(again, (route) => (route.request().method() === 'GET' ? route.fulfill(problem(503, 'store_away')) : route.continue()));
  await expect(page.getByTestId('app-error')).toHaveText(/The server can’t reach its database right now/, { timeout: 15_000 });
  await expect(page.getByTestId('app-confirm-yes')).toHaveCount(0);
  await page.unroute(again);
  await page.getByTestId('app-error-retry').click();
  await expect(page.getByTestId('app-confirm-state')).toHaveText('Waiting for you');
  let refused = 0;
  await page.route(again, (route) => {
    if (route.request().method() !== 'GET') return route.continue();
    refused += 1;
    return route.fulfill(problem(403, 'forbidden'));
  });
  await expect.poll(() => refused, { timeout: 15_000 }).toBe(1);
  await expect(page.getByTestId('app-error')).toHaveText(/The server refused the request\./);
  await expect(page.getByTestId('app-confirm-yes')).toHaveCount(0);
  await page.waitForTimeout(3 * 2000);
  expect(refused).toBe(1);
  await page.unroute(again);
  const over = await page.request.post(`${salsaUrl()}/api/v1/me/approvals/${fourth.id}`, { data: { decision: 'decline' } });
  expect(over.status()).toBe(200);

  // One that isn't there.
  await page.goto(appUrl('confirmations/ap-000000000000000000000000'));
  await expect(page.getByTestId('app-confirm-gone')).toBeVisible();
});

test("the agent's live sessions are listed, and Watch opens one, watching @app", async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const opened = await devMcp(page, 'session_open', { target: desk.target, open_key: `inbox-watch-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  handles.push(handle);
  await page.goto(appUrl());
  await openInbox(page);
  const row = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
  await expect(row).toBeVisible({ timeout: 10_000 });
  await expect(row.getByTestId('app-inbox-session-agent')).toHaveText('dev');
  await expect(row).toContainText(desk.target);
  await expect(row).toContainText('Desktop');
  await expect(row.getByTestId('app-inbox-session-control')).toHaveText('The agent is in control.');
  await row.getByTestId('app-inbox-session-watch').click();
  const w = panel(page, `join.${handle}`);
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await expect(page).toHaveURL(appUrl(`sessions/${handle}?kind=desktop`));
  // Closed by its agent: it leaves the list.
  await devMcp(page, 'session_close', { handle });
  await openInbox(page);
  await expect(page.getByTestId(`app-inbox-session-${handle}`)).toHaveCount(0, { timeout: 10_000 });
});

// An agent's session that idled out
// says so in its row, with what reconnects it; its Watch resumes it, and the agent's next result
// says it resumed. A second page reads the list while the first watches: a watched session doesn't
// suspend.
test("a suspended session says so in its row, and its Watch resumes it @app", async ({ page, context }) => {
  test.setTimeout(120_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const opened = await devMcp(page, 'session_open', { target: desk.target, open_key: `inbox-suspended-${Date.now()}`, idle_ttl_ms: 1000 });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  handles.push(handle);
  await page.goto(appUrl());
  await openInbox(page);
  const row = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
  await expect(row).toBeVisible({ timeout: 10_000 });
  const suspended = row.getByTestId('app-inbox-session-suspended');
  await expect(suspended).toHaveText('Suspended while idle. Watch reconnects it.', { timeout: 15_000 });
  await expect(row.getByTestId('app-inbox-session-control')).toHaveText('The agent is in control. Suspended while idle. Watch reconnects it.');
  const listed = await pageApi(page, 'GET', '/me/agent-sessions');
  const item = listed.body.items.find((s: { handle: string }) => s.handle === handle);
  expect([item?.suspended, item?.suspended_reason], JSON.stringify(listed.body)).toEqual([true, 'idle']);

  await row.getByTestId('app-inbox-session-watch').click();
  const w = panel(page, `join.${handle}`);
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  const other = await context.newPage();
  await other.goto(appUrl());
  await openInbox(other);
  const again = other.locator('tr', { has: other.getByTestId(`app-inbox-session-${handle}`) });
  await expect(again.getByTestId('app-inbox-session-control')).toHaveText('The agent is in control.', { timeout: 10_000 });
  await expect(again.getByTestId('app-inbox-session-suspended')).toHaveCount(0);
  await other.close();
  const observed = await devMcp(page, 'observe', { handle });
  expect(observed.isError, JSON.stringify(observed.sc)).toBe(false);
  expect(observed.sc['resumed'], JSON.stringify(observed.sc)).toBe(true);
});

// A session whose connection to its target closed (here its
// VNC server stops, as a target that restarts or a sandbox its provider paused does) suspends,
// and its row says its connection was lost, not that it
// idled; the list says `lost`. Its idle timer is far off.
test("a session whose connection was lost says so in its row @app", async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const opened = await devMcp(page, 'session_open', { target: desk.target, open_key: `inbox-lost-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  handles.push(handle);
  await page.goto(appUrl());
  await openInbox(page);
  const row = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
  await expect(row.getByTestId('app-inbox-session-control')).toHaveText('The agent is in control.', { timeout: 10_000 });
  await stopVnc(desk.vnc);
  await expect(row.getByTestId('app-inbox-session-suspended')).toHaveText('Suspended: its connection to the target was lost. Watch reconnects it.', { timeout: 15_000 });
  const listed = await pageApi(page, 'GET', '/me/agent-sessions');
  const item = listed.body.items.find((s: { handle: string }) => s.handle === handle);
  expect([item?.suspended, item?.suspended_reason], JSON.stringify(listed.body)).toEqual([true, 'lost']);
});

// An agent's ssh session with no tty job has nothing to watch, so its row
// pauses it and hands it back (the MCP Apps live view pauses such a session and sends the person
// here). Each button, pressed from the keyboard, gives the focus to the other in its place.
test("a session with nothing to watch is paused and handed back from its row @app", async ({ page }) => {
  test.setTimeout(120_000);
  const opened = await devMcp(page, 'session_open', { target: 'dev-ssh', open_key: `inbox-lease-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  handles.push(handle);
  const run = () => devMcp(page, 'shell_run', { handle, cmd: 'true' });
  await page.goto(appUrl());
  await openInbox(page);
  const row = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
  // Nothing to watch: its row has Pause, and no Watch.
  await expect(row.getByTestId('app-inbox-session-pause')).toBeVisible({ timeout: 10_000 });
  await expect(row.getByTestId('app-inbox-session-watch')).toHaveCount(0);
  await expect(row.getByTestId('app-inbox-session-control')).toHaveText('The agent is in control.');
  await expect(row.getByTestId('app-inbox-session-hand-back')).toHaveCount(0);

  // Pause: no one is in control, the agent's command is refused, and Hand back has the focus.
  const pause = row.getByTestId('app-inbox-session-pause');
  await expect(pause).toHaveAccessibleName('Pause dev on dev-ssh');
  await pause.focus();
  await page.keyboard.press('Enter');
  await expect(row.getByTestId('app-inbox-session-control')).toHaveText('Paused: no one is in control.');
  await expect(page.getByTestId('app-inbox-sessions-status')).toHaveText('Paused dev on dev-ssh: no one is in control.');
  await expect(row.getByTestId('app-inbox-session-hand-back')).toBeFocused();
  const refused = await run();
  expect(refused.isError, JSON.stringify(refused.sc)).toBe(true);
  expect(refused.sc['code']).toBe('paused');

  // Hand back: the agent is in control again, its command runs, and Pause has the focus.
  await page.keyboard.press('Enter');
  await expect(row.getByTestId('app-inbox-session-control')).toHaveText('The agent is in control.');
  await expect(page.getByTestId('app-inbox-sessions-status')).toHaveText('Handed back: dev is in control on dev-ssh.');
  await expect(pause).toBeFocused();
  const ran = await run();
  expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);

  // Paused elsewhere: the next read of the list offers Hand back.
  const paused = await pageApi(page, 'POST', `/me/agent-sessions/${handle}/lease`, { op: 'pause' });
  expect(paused.status, JSON.stringify(paused.body)).toBe(200);
  await expect(row.getByTestId('app-inbox-session-hand-back')).toBeVisible({ timeout: 10_000 });
});

// An agent's request on a session's row is on a line of its
// own and wraps, so that at an ordinary window width the whole of the agent's words (up to 500
// bytes, a long unbroken word among them) and the row's Hand back are on the page, with no
// sideways scroll. (A click scrolls its button into view, so the test measures the boxes.)
test("a session's long request wraps in its row, and the row's Hand back stays on the page @app", async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1280, height: 780 });
  const opened = await devMcp(page, 'session_open', { target: 'dev-ssh', open_key: `inbox-long-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  const handle = opened.sc['handle'] as string;
  handles.push(handle);
  const words = 'Please sign in to the test bank for me, and then hand the session back so that I can go on. ';
  const reason = (words.repeat(5) + 'https://bank.example/' + 'x'.repeat(60)).slice(0, 500);
  expect(new TextEncoder().encode(reason).length).toBeLessThanOrEqual(500);
  const asked = await devMcp(page, 'request_human', { handle, kind: 'other', reason });
  expect(asked.isError, JSON.stringify(asked.sc)).toBe(false);
  await page.goto(appUrl());
  await openInbox(page);
  const row = page.locator('tr', { has: page.getByTestId(`app-inbox-session-${handle}`) });
  await expect(row.getByTestId('app-inbox-session-request-reason')).toHaveText(reason, { timeout: 10_000 });
  const handBack = row.getByTestId('app-inbox-session-hand-back');
  await expect(handBack).toBeVisible();

  // No sideways scroll, in the table or the page.
  const table = page.getByTestId('app-inbox-sessions-table');
  const widths = await table.evaluate((el) => {
    const box = el.parentElement as HTMLElement;
    return { scroll: box.scrollWidth, client: box.clientWidth, page: document.documentElement.scrollWidth, view: window.innerWidth };
  });
  expect(widths.scroll, JSON.stringify(widths)).toBeLessThanOrEqual(widths.client);
  expect(widths.page, JSON.stringify(widths)).toBeLessThanOrEqual(widths.view);
  // The agent's words and the row's Hand back are inside the window, where they are.
  for (const shown of [row.getByTestId('app-inbox-session-request-reason'), handBack]) {
    const box = await shown.boundingBox();
    expect(box, 'a box').not.toBeNull();
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width).toBeLessThanOrEqual(1280);
  }
});

/** The shown terminal's rows and columns, its box, and the banner's: the navigation beside the
 * session, whose width is what would move it. */
async function sizes(page: Page) {
  const box = await page.getByTestId('app-session-terminal').boundingBox();
  const banner = await page.locator('header.shell-banner').boundingBox();
  expect(banner, 'the banner has a box').not.toBeNull();
  return { grid: await hookOf(page).terminalSize(), width: box?.width, height: box?.height, banner: banner?.height, side: banner?.width };
}

test('a confirmation coming and being answered leaves an open terminal’s rows, columns and size unchanged @app', async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await prodDesktop();
  // Its prompt shown: the terminal has its first picture, at the size the page asked for (until
  // then the page's emulator is at its own 80 × 24).
  await openAppShell(page);
  const before = await sizes(page);
  expect(before.grid.cols).toBeGreaterThan(0);

  // It comes: the badge counts it, and nothing moves. (The app's read of what waits answers once
  // it changed: listened for before the act.)
  const came = waitingAnswer(page, (w) => w.approvals.some((a) => a['target'] === desk.target));
  const held = await holdAct(page, desk.target);
  handles.push(held.handle);
  await came;
  await expect(page.getByTestId('app-nav-inbox-badge')).toHaveText(/^[1-9][0-9]*\+?$/);
  expect(await sizes(page)).toEqual(before);

  // It is answered (from elsewhere: the terminal stays shown): the badge's count goes, and nothing
  // moves.
  const gone = waitingAnswer(page, (w) => !w.approvals.some((a) => a['id'] === held.id));
  const decided = await page.request.post(`${salsaUrl()}/api/v1/me/approvals/${held.id}`, { data: { decision: 'decline' } });
  expect(decided.status()).toBe(200);
  await gone;
  expect(await sizes(page)).toEqual(before);
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
});
