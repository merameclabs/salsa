// The live sessions at thousands: on a `--dev` server of the spec's own (whose
// browser is an admin), seeded with `salsa-dev seed --live 2000` (sessions in the store with no
// process behind them, on a node no one reaches: the suite's shared server is every worker's, and
// its list is the other specs'), and a dozen real terminals opened beside them on the run's sshd,
// which trusts this server's user CA.
// - The Live page asks for one page and the count, and reads that page again on a timer, never the
//   whole list; a search or a filter asks the server again. A session that opens or ends shows
//   within 2 s. The focus stays on the filter that was chosen, and a session that ends while the
//   focus is on its End goes to the same place in the session now at its place.
// - With 200 cards in the list, a thumbnail is read only while its card is on screen: about as
//   many a second as are on screen, and scrolling moves which. A card scrolled away asks no more
//   (the server stops asking a desktop for stills 5 s after its last read: thumbs.sh --idle, and
//   the hub's thumbnails_ask_for_stills_while_read_and_say_their_age). A card's picture frame has
//   its height before its first picture, so that cards never yet on screen don't grow.
// - Show more keeps the person's place, its last press too (the button gives way to words that say
//   why there is no more, or to nothing): the focus never goes to the first card, nor the page to
//   its top.
// - A search longer than the server takes is refused at the field, with the reason, and not asked:
//   the list stays the last search's and is still read on its timer.
// - Home's count and a joined session's tab title each make one bounded read.
// - No page scrolls sideways or overflows at 1280, 1024, 900, 834 and 768 px, as cards and as a
//   table, and axe finds nothing.

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { appendFileSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type BrowserContext, type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, elementStatus, noSidewaysScroll, sessionOpen } from './app-helpers.ts';
import { describe as described, laidOut, measure } from './app-overflow-helpers.ts';
import { type SshTarget, env, sshTargetFor, sshd } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

/** How many sessions are seeded, and how many real ones are opened beside them. */
const SEEDED = 2000;
const REAL = 12;

// axe's script goes into the page, whose policy (Trusted Types) refuses it otherwise.
test.use({ bypassCSP: true });
// One server, its sessions opened once: the tests share them, in order.
test.describe.configure({ mode: 'serial' });

let server: ChildProcess | null = null;
let url = '';
let dir = '';
let ssh: SshTarget | null = null;
let terminals: BrowserContext | null = null;
/** The real sessions' ids, oldest first. */
const real: string[] = [];

test.beforeAll(async ({ browser }) => {
  test.setTimeout(150_000);
  real.length = 0;
  dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-live-thousands-'));
  const state = path.join(dir, 'state');
  // Seeded before the server starts: the store is made by the seed. 50 people, each with 40.
  execFileSync(env('SALSA_E2E_DEV_BIN'), ['seed', '--state-dir', state, '--targets', '20', '--roles', '2', '--people', '50', '--real', '0', '--live', String(SEEDED)], {
    stdio: ['ignore', 'ignore', 'inherit'],
  });
  const child = spawn(env('SALSA_E2E_BIN'), ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', state, '--web-root', webRoot()], {
    stdio: ['ignore', 'pipe', 'inherit'],
    env: { ...process.env, RUST_LOG: process.env['RUST_LOG'] ?? 'error' },
  });
  server = child;
  const lines = createInterface({ input: child.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('salsa serve wrote no line within 30 s')), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    child.once('exit', (code) => reject(new Error(`salsa serve exited (${code}) before it listened`)));
  });
  child.removeAllListeners('exit');
  lines.on('line', () => {});
  const line = JSON.parse(first) as { event?: string; url?: string };
  if (line.event !== 'listening' || typeof line.url !== 'string') throw new Error(`unexpected startup line: ${first}`);
  url = line.url;
  // The run's sshd trusts this server's user CA too (one short O_APPEND write, as the principals'),
  // and a target of its own names it.
  appendFileSync(sshd().user_ca_keys, readFileSync(path.join(state, 'keys', 'ssh-user-ca.pub'), 'utf8'));
  ssh = sshTargetFor(state, [], 'live-k');
  // A dozen real terminals, each in a page of its own, opened one after another so that the
  // list's newest-first order is theirs.
  terminals = await browser.newContext({ ignoreHTTPSErrors: true });
  for (let i = 0; i < REAL; i++) real.push(await openTerminal(terminals));
});

test.afterAll(async () => {
  await terminals?.close();
  terminals = null;
  if (server !== null && server.exitCode === null && server.signalCode === null) {
    const gone = new Promise<void>((resolve) => server!.once('exit', () => resolve()));
    server.kill('SIGTERM');
    await gone;
  }
  server = null;
  ssh?.done();
  ssh = null;
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** Opens a terminal on the sshd in a new page of `context`: its session's id. */
async function openTerminal(context: BrowserContext): Promise<string> {
  const page = await context.newPage();
  await page.goto(appUrl(`targets/${ssh!.target}`, url));
  await sessionOpen(page, 30_000);
  return (await elementStatus(page)).session!;
}

/** The page's reads of the live sessions' list, from now: each one's query. */
function listReads(page: Page): URLSearchParams[] {
  const seen: URLSearchParams[] = [];
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (u.pathname === '/api/v1/live-sessions') seen.push(u.searchParams);
  });
  return seen;
}

/** The page's reads of thumbnails, from now: each one's session and time. */
function thumbReads(page: Page): { readonly id: string; readonly at: number }[] {
  const seen: { id: string; at: number }[] = [];
  page.on('request', (r) => {
    const m = /^\/api\/v1\/live-sessions\/([^/]+)\/thumbnail$/.exec(new URL(r.url()).pathname);
    if (m !== null) seen.push({ id: decodeURIComponent(m[1]!), at: Date.now() });
  });
  return seen;
}

/** The live list's card for session `id`. */
function card(page: Page, id: string) {
  return page.getByTestId('app-live-card').filter({ has: page.getByTestId(`app-live-${id}`) });
}

/** The sessions of the cards shown, in their order. */
function shownIds(page: Page): Promise<string[]> {
  return page
    .locator('[data-testid="app-live-card"] [data-testid^="app-live-s-"]')
    .evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset['testid']!.replace('app-live-', '')));
}

/** Ends session `id` as the admin, from outside the page. */
async function endSession(page: Page, id: string): Promise<void> {
  const answer = await page.request.post(`${url}/api/v1/admin/live-sessions/${id}/end`, { headers: { 'sec-fetch-site': 'same-origin' } });
  expect(answer.status(), await answer.text()).toBe(204);
}

test('the Live page asks for a page and the count, searched and filtered by the server, and follows sessions as they open and end within 2 s @app', async ({ page }) => {
  test.setTimeout(120_000);
  const reads = listReads(page);
  // A repeat's server is the same: the sessions an earlier one ended are gone.
  const total = SEEDED + real.length;
  await page.goto(appUrl('live', url));
  const count = page.getByTestId('app-live-count');
  await expect(count).toHaveText(`50 of ${total} live sessions shown`);
  // Newest first: the real ones at the top (those opened in one second, by their ids).
  await expect(page.getByTestId('app-live-card')).toHaveCount(50);
  expect((await shownIds(page)).slice(0, real.length).sort()).toEqual([...real].sort());
  // Read again on a timer: the same page each time, never a cursor or the whole list.
  const at = reads.length;
  await page.waitForTimeout(4_000);
  const again = reads.slice(at);
  expect(again.length, 'reads in 4 s').toBeGreaterThanOrEqual(2);
  expect(again.length, 'reads in 4 s').toBeLessThanOrEqual(4);
  expect(reads.map((q) => q.toString())).toEqual(reads.map(() => 'limit=50'));

  // A search asks the server once the typing pauses: a seeded person's 40.
  const field = page.getByTestId('app-live-q');
  await field.fill('person-0007@');
  await expect(count).toHaveText('40 live sessions');
  await expect(page.getByTestId('app-live-who').first()).toHaveText('person-0007@seed.test');
  expect(reads.at(-1)?.get('q')).toBe('person-0007@');
  expect(reads.filter((q) => q.has('q')).every((q) => q.get('q') === 'person-0007@'), 'one search, as typed in one go').toBe(true);

  // A filter asks again, and the focus stays on it: the person's agents' sessions (none of 40:
  // every tenth seeded one is an agent's, none of theirs), then every agent's session.
  const which = page.getByTestId('app-live-which');
  await which.focus();
  await which.selectOption('agent');
  await expect(page.getByTestId('app-live-empty')).toHaveText('No live session matches.');
  await expect(which).toBeFocused();
  expect(reads.at(-1)?.get('agent')).toBe('true');
  await field.fill('');
  await expect(count).toHaveText(`50 of ${SEEDED / 10} live sessions shown`);
  await which.focus();
  // People's terminals: every seeded one but the agents' (a tenth) and the desktops (a fifth: those
  // on the seeded vnc and rdp targets), and the real ones.
  await which.selectOption('terminal');
  await expect(count).toHaveText(`50 of ${total - SEEDED / 10 - SEEDED / 5} live sessions shown`);
  await expect(which).toBeFocused();
  await which.selectOption('all');
  await expect(count).toHaveText(`50 of ${total} live sessions shown`);
  expect(reads.every((q) => q.get('limit') === '50' && !q.has('cursor')), 'every read one page').toBe(true);

  // A session that opens shows within 2 s; one that ends goes within 2 s.
  const opened = await openTerminal(terminals!);
  await expect(card(page, opened)).toBeVisible({ timeout: 2_000 });
  await expect(count).toHaveText(`50 of ${total + 1} live sessions shown`);
  await endSession(page, opened);
  await expect(card(page, opened)).toHaveCount(0, { timeout: 2_000 });

  // A session that ends while the focus is on its End (the second card's): the focus goes to the
  // same place in the session now at its place (its Watch, the card's first action), not to the
  // page.
  const [, gone, next] = await shownIds(page);
  real.splice(real.indexOf(gone!), 1);
  await card(page, gone!).getByTestId('app-live-end').focus();
  await endSession(page, gone!);
  await expect(card(page, gone!)).toHaveCount(0, { timeout: 2_000 });
  await expect(card(page, next!).getByTestId('app-live-watch')).toBeFocused();
});

test('with 200 cards, a thumbnail is read only while its card is on screen, and scrolling moves which @app', async ({ page }) => {
  test.setTimeout(90_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const reads = listReads(page);
  const thumbs = thumbReads(page);
  await page.goto(appUrl('live', url));
  const cards = page.getByTestId('app-live-card');
  await expect(cards).toHaveCount(50);
  for (const shown of [100, 150, 200]) {
    await page.getByTestId('app-live-more').click();
    await expect(cards).toHaveCount(shown);
  }
  await expect(page.getByTestId('app-live-more')).toHaveCount(0);
  await expect(page.getByTestId('app-live-most')).toHaveText('The newest 200 are shown: search or choose what to show to find the others.');
  expect(reads.at(-1)?.get('limit')).toBe('200');
  await page.evaluate(() => window.scrollTo(0, 0));
  // Every card's picture frame is as tall, those never yet on screen too: none grows when it is.
  const frames = await page.locator('[data-testid="app-live-thumb"]').evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().height)));
  expect(frames.length).toBe(200);
  expect(frames[0], 'a frame has its height').toBeGreaterThan(50);
  expect(new Set(frames), 'every frame as tall').toEqual(new Set([frames[0]]));

  /** The sessions whose cards' thumbnails are on screen now, and the thumbnails read over the
   * next `ms`. */
  const over = async (ms: number) => {
    const from = Date.now();
    await page.waitForTimeout(ms);
    const onScreen = await page
      .locator('[data-testid="app-live-card"]:has([data-testid="app-live-thumb"][data-on-screen="true"]) [data-testid^="app-live-s-"]')
      .evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset['testid']!.replace('app-live-', '')));
    const read = thumbs.filter((r) => r.at >= from && r.at < from + ms);
    return { onScreen, read, ids: [...new Set(read.map((r) => r.id))].sort() };
  };
  // A second after a scroll the observer has said which are on screen; then, over 3 s, about one
  // read a second of each card on screen, and none of any other.
  await page.waitForTimeout(1_000);
  const top = await over(3_000);
  expect(top.onScreen.length, 'cards on screen at the top').toBeGreaterThan(0);
  expect(top.onScreen.length, 'cards on screen at the top').toBeLessThanOrEqual(15);
  expect(real, "the first card, a real session's, is on screen").toContain(top.onScreen[0]);
  expect(top.ids, 'the thumbnails read are those on screen, each').toEqual([...top.onScreen].sort());
  expect(top.read.length, `thumbnails read in 3 s with ${top.onScreen.length} cards on screen`).toBeLessThanOrEqual(top.onScreen.length * 4);

  // Scrolled to the end: the last cards' thumbnails are read, and the top's no more.
  await cards.last().scrollIntoViewIfNeeded();
  await page.waitForTimeout(1_500);
  const end = await over(3_000);
  expect(end.onScreen.length, 'cards on screen at the end').toBeGreaterThan(0);
  expect(end.onScreen.filter((id) => top.onScreen.includes(id)), 'the top cards are scrolled away').toEqual([]);
  expect(end.ids, 'the thumbnails read are those on screen, each').toEqual([...end.onScreen].sort());
  expect(end.read.length, `thumbnails read in 3 s with ${end.onScreen.length} cards on screen`).toBeLessThanOrEqual(end.onScreen.length * 4);
});

test("Show more keeps the person's place, its last press too, as cards and as a table @app", async ({ page }) => {
  test.setTimeout(90_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const reads = listReads(page);
  const more = page.getByTestId('app-live-more');
  for (const shown of ['grid', 'table'] as const) {
    await page.goto(appUrl('live', url));
    await page.getByTestId(`app-live-view-${shown}`).check();
    const items = shown === 'grid' ? page.getByTestId('app-live-card') : page.locator('[data-testid="app-live-table"] tbody > tr');
    await expect(items).toHaveCount(50);
    // Pressed on the keyboard: the focus stays on the button as the added sessions come.
    for (const n of [100, 150]) {
      await more.focus();
      await page.keyboard.press('Enter');
      await expect(items).toHaveCount(n);
      await expect(more).toBeFocused();
    }
    // Its last: the words that say why there is no more take the button's place, and the focus goes
    // to the first session it added (its End), where the person was, and keeps it over the reads
    // that follow; the page stays where it was.
    const y = await page.evaluate(() => window.scrollY);
    expect(y, `${shown}: scrolled to the button`).toBeGreaterThan(1_000);
    await page.keyboard.press('Enter');
    await expect(items).toHaveCount(200);
    await expect(page.getByTestId('app-live-most')).toBeVisible();
    const first = items.nth(150).getByTestId('app-live-end');
    await expect(first).toBeFocused();
    const at = reads.length;
    await expect.poll(() => reads.length, { message: 'two reads more' }).toBeGreaterThanOrEqual(at + 2);
    await expect(first).toBeFocused();
    expect(await page.evaluate(() => window.scrollY), `${shown}: not scrolled to the top`).toBeGreaterThan(y / 2);
  }

  // The agents' sessions are 200 exactly: the last press's read has no more, and the button and
  // its words go. The focus goes to the first session it added (its End), not to the top.
  await page.goto(appUrl('live', url));
  await page.getByTestId('app-live-view-grid').check();
  const which = page.getByTestId('app-live-which');
  await which.focus();
  await which.selectOption('agent');
  const cards = page.getByTestId('app-live-card');
  await expect(page.getByTestId('app-live-count')).toHaveText(`50 of ${SEEDED / 10} live sessions shown`);
  for (const n of [100, 150]) {
    await more.focus();
    await page.keyboard.press('Enter');
    await expect(cards).toHaveCount(n);
  }
  await more.focus();
  await page.keyboard.press('Enter');
  await expect(cards).toHaveCount(200);
  await expect(page.getByTestId('app-live-count')).toHaveText(`${SEEDED / 10} live sessions`);
  await expect(more).toHaveCount(0);
  await expect(page.getByTestId('app-live-most')).toHaveCount(0);
  await expect(cards.nth(150).getByTestId('app-live-end')).toBeFocused();
});

test('a search longer than the server takes is refused at the field, with the reason, and the list stays @app', async ({ page }) => {
  test.setTimeout(60_000);
  const reads = listReads(page);
  const total = SEEDED + real.length;
  await page.goto(appUrl('live', url));
  const count = page.getByTestId('app-live-count');
  const field = page.getByTestId('app-live-q');
  const error = page.getByTestId('app-live-q-error');
  const reason = 'Too long to search: at most 128 bytes (fewer characters in some scripts). Shorten it.';
  await field.fill('person-0007@');
  await expect(count).toHaveText('40 live sessions');
  // 129 bytes, and 43 characters of three bytes each: said where it is typed, asked of no one, and
  // Enter asks nothing; the last search's list stays, read again on its timer.
  for (const long of ['a'.repeat(129), '漢'.repeat(43)]) {
    await field.fill(long);
    await expect(error).toHaveText(reason);
    await expect(field).toHaveAttribute('aria-invalid', 'true');
    await expect(field).toHaveAccessibleDescription(`Who, whose, target or server. ${reason}`);
    await field.press('Enter');
    const at = reads.length;
    await expect.poll(() => reads.length, { message: 'read again on the timer' }).toBeGreaterThanOrEqual(at + 2);
    await expect(count).toHaveText('40 live sessions');
    await expect(page.getByTestId('app-error')).toHaveCount(0);
    await expect(field).toBeFocused();
  }
  expect(reads.every((q) => (q.get('q') ?? '').length <= 128 && q.get('q') !== '漢'.repeat(43)), 'no read asked a long search').toBe(true);
  // 128 bytes are asked, and shortened, the error goes.
  await field.fill('漢'.repeat(42));
  await expect(error).toHaveCount(0);
  await expect(page.getByTestId('app-live-empty')).toHaveText('No live session matches.');
  expect(reads.at(-1)?.get('q')).toBe('漢'.repeat(42));
  await field.fill('');
  await expect(count).toHaveText(`50 of ${total} live sessions shown`);
});

test("home's count and a joined session's tab title each make one bounded read @app", async ({ page }) => {
  test.setTimeout(60_000);
  const reads = listReads(page);
  await page.goto(appUrl('', url));
  await expect(page.getByTestId('app-live-now-count')).toHaveText(`${SEEDED + real.length} sessions are live now.`);
  expect(reads.map((q) => q.toString())).toEqual(['limit=1']);

  const id = real[0]!;
  reads.length = 0;
  await page.goto(appUrl(`sessions/${id}?kind=terminal`, url));
  await sessionOpen(page, 30_000);
  await expect(page.getByTestId(`app-tab-join.${id}`).locator('.ds-tab-label')).toHaveText(`${ssh!.target} (dev)`);
  expect(reads.map((q) => q.toString())).toEqual([`id=${id}&limit=1`]);
});

test('no page scrolls sideways or overflows at five widths, as cards and as a table, and axe finds nothing @app', async ({ page }) => {
  test.setTimeout(120_000);
  await page.goto(appUrl('live', url));
  await expect(page.getByTestId('app-live-card')).toHaveCount(50);
  for (const shown of ['grid', 'table'] as const) {
    await page.getByTestId(`app-live-view-${shown}`).check();
    await expect(page.getByTestId(shown === 'grid' ? 'app-live-grid' : 'app-live-table')).toBeVisible();
    for (const width of [1280, 1024, 900, 834, 768]) {
      await page.setViewportSize({ width, height: 800 });
      await noSidewaysScroll(page);
      const m = await page.evaluate(laidOut).then(() => page.evaluate(measure));
      expect(described(m).filter((l) => l.startsWith('✗')), `${shown} at ${width} px`).toEqual([]);
    }
    expect(await axeViolations(page), shown).toEqual([]);
  }
  await page.getByTestId('app-live-view-grid').check();
});
