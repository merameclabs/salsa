// Picking a target among thousands: on a `--dev` server of the spec's
// own, seeded with `salsa-dev seed` (5,000 targets, 50 roles, 500 people: the suite's shared server
// is every worker's, and its lists are the other specs'), home loads with one page of targets
// asked for and nothing read in a loop; the task box's picker finds `zz-4999` as it is typed and
// starts a run on it, by the keyboard alone; Connections finds it and Show more pages on. With a
// target's name of the longest allowed length and no space in it, no page scrolls sideways at 1280,
// 1024, 900, 834 or 768 px with the pickers open, and axe finds nothing. Tab with a picker's list
// open (it scrolls) goes on to the next field, and a name that is no target is said where it is
// typed: Target says so as it is left, and Also on adds only a target listed (a name left in it is
// added, or said there, and Start never goes without it). The dev person may use
// every target: what a person's roles let them use is the server's, tested at thousands by
// `a_page_of_targets_reads_a_page_from_the_store`. The connector-token dialog (a signed-in
// person's: `--dev` has none) has the same picker, which app-mine.spec.ts and connectors.spec.ts
// use on the login server.

import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type Page, expect, request, test } from '@playwright/test';

import { addTarget, appUrl, axeViolations, chooseTarget, noSidewaysScroll, tabTo } from './app-helpers.ts';
import { describe as described, laidOut, measure } from './app-overflow-helpers.ts';
import { type Vendor, providerName, startVendor, moreOptions } from './app-runs-helpers.ts';
import { env } from './desktop-helpers.ts';
import { webRoot } from './web-root.ts';

/** A target's name of the longest allowed length (63), with no space in it. */
const LONG = `zz-long-${'a'.repeat(55)}`;
/** A folder's path of the longest allowed length (8 names of 63: 511), with no space in it, and the
 * seeded target put in it. */
const LONGEST = Array.from({ length: 8 }, (_, i) => `${i}${'f'.repeat(62)}`).join('/');
const IN_LONGEST = 'zz-4990';

// axe's script goes into the page, whose policy (Trusted Types) refuses it otherwise.
test.use({ bypassCSP: true });

let server: ChildProcess | null = null;
let url = '';
let dir = '';
let vendor: Vendor | null = null;

test.beforeAll(async () => {
  test.setTimeout(90_000);
  dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-thousands-'));
  const state = path.join(dir, 'state');
  const config = path.join(dir, 'salsa.toml');
  writeFileSync(config, ['[[target]]', `name = "${LONG}"`, 'kind = "vnc"', 'host = "long.invalid"', 'port = 5900', ''].join('\n'));
  // Seeded before the server starts: the store is made by the seed.
  execFileSync(env('SALSA_E2E_DEV_BIN'), ['seed', '--state-dir', state, '--targets', '5000', '--roles', '50', '--people', '500', '--real', '0', '--folders', '200'], { stdio: ['ignore', 'ignore', 'inherit'] });
  const child = spawn(env('SALSA_E2E_BIN'), ['serve', '--dev', '--listen', '127.0.0.1:0', '--state-dir', state, '--web-root', webRoot(), '--config', config], {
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
  // A provider, so that the task box is there (each worker has a server of its own).
  vendor = await startVendor(['say', 'Done.', 'done']);
  const api = await request.newContext({ baseURL: url, ignoreHTTPSErrors: true });
  const put = await api.put(`/api/v1/admin/providers/${providerName()}`, {
    headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}`, roles: [], run_tokens: 2_000_000, key: vendor.key },
  });
  expect(put.status(), await put.text()).toBe(201);
  // A target in the folder of the longest path, which the pickers say.
  const moved = await api.post(`/api/v1/admin/targets/${IN_LONGEST}/group`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { group: LONGEST } });
  expect(moved.status(), await moved.text()).toBe(200);
  await api.dispose();
});

test.afterAll(async () => {
  vendor?.stop();
  vendor = null;
  if (server !== null && server.exitCode === null && server.signalCode === null) {
    const gone = new Promise<void>((resolve) => server!.once('exit', () => resolve()));
    server.kill('SIGTERM');
    await gone;
  }
  server = null;
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** Each of `options` whose words run past it, or that runs over the next one: its value, and why. */
function optionsOverlap(options: Element[]): string[] {
  const wrong: string[] = [];
  options.forEach((option, i) => {
    const box = option.getBoundingClientRect();
    const words = [...option.children].map((c) => c.getBoundingClientRect().bottom);
    if (Math.max(...words) > box.bottom + 0.5) wrong.push(`${option.getAttribute('data-value')}: its words run past it`);
    const next = options[i + 1]?.getBoundingClientRect();
    if (next !== undefined && box.bottom > next.top + 0.5) wrong.push(`${option.getAttribute('data-value')}: over the next`);
  });
  return wrong;
}

/** The page's reads of the targets' list, from now: each one's query. */
function targetReads(page: Page): URLSearchParams[] {
  const seen: URLSearchParams[] = [];
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (u.pathname === '/api/v1/targets') seen.push(u.searchParams);
  });
  return seen;
}

test('home loads one page of 5,000 targets, and the task box finds zz-4999 by the keyboard alone and starts a run on it @app', async ({ page }) => {
  test.setTimeout(120_000);
  const reads = targetReads(page);
  await page.goto(appUrl('', url));
  const box = page.getByTestId('app-runs-new');
  const field = box.getByTestId('app-runs-new-target');
  await expect(field).toBeVisible();
  await expect(page.getByTestId('salsa-targets-count')).toHaveText('50 targets shown');
  // One page, asked once for the box and home's list both; none after it.
  expect(reads.map((q) => q.toString())).toEqual(['']);

  // By the keyboard alone: Tab to Target, a combobox.
  await tabTo(page, 'app-runs-new-target');
  await expect(field).toHaveAttribute('role', 'combobox');
  await expect(field).toHaveAttribute('aria-expanded', 'false');
  // Down opens it: the first page offered, the first option active.
  await page.keyboard.press('ArrowDown');
  await expect(field).toHaveAttribute('aria-expanded', 'true');
  // (A run of an earlier repeat may have made zz-4999 a recent target, offered first.)
  const options = box.getByTestId('app-runs-new-target-option');
  await expect(options.nth(49)).toBeVisible();
  const active = async () => page.evaluate(() => document.getElementById(document.activeElement?.getAttribute('aria-activedescendant') ?? '')?.dataset['value'] ?? null);
  expect(await active()).toBe(await options.first().getAttribute('data-value'));
  await expect(box.getByTestId('app-runs-new-target-status')).toHaveText(/^The first 5\d targets: type more of a name to find others\.$/);
  // Typed: the server's answer, asked once the typing pauses.
  await page.keyboard.type('zz-4999');
  await expect(options).toHaveCount(1);
  await expect(options).toHaveAttribute('data-value', 'zz-4999');
  await expect(box.getByTestId('app-runs-new-target-status')).toHaveText('1 target');
  expect(reads.at(-1)?.get('q')).toBe('zz-4999');
  expect(reads.every((q) => !q.has('cursor')), 'no page after the first').toBe(true);
  // Enter chooses it; the focus stays in the field, and the list closes.
  await page.keyboard.press('Enter');
  await expect(field).toHaveValue('zz-4999');
  await expect(field).toBeFocused();
  await expect(field).toHaveAttribute('aria-expanded', 'false');
  // Escape closes the list, then puts back what was chosen, the focus in the field each time.
  await page.keyboard.press('Control+A');
  await page.keyboard.type('zz-12');
  await expect(field).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Escape');
  await expect(field).toHaveAttribute('aria-expanded', 'false');
  await expect(field).toHaveValue('zz-12');
  await expect(field).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(field).toHaveValue('zz-4999');
  await expect(field).toBeFocused();

  // Tab with the list open (50 options: it scrolls, and never takes the focus) goes on to the task;
  // Also on is under More options.
  await page.keyboard.press('ArrowDown');
  await expect(options.nth(40)).toBeVisible();
  await expect(box.getByTestId('app-runs-new-target-list')).toHaveJSProperty('tabIndex', -1);
  expect(await box.getByTestId('app-runs-new-target-list').evaluate((l) => l.scrollHeight > l.clientHeight), 'the list scrolls').toBe(true);
  await page.keyboard.press('Tab');
  await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
  await expect(field).toHaveAttribute('aria-expanded', 'false');
  await moreOptions(box);
  const also = box.getByTestId('app-runs-new-also-field');
  await also.focus();

  // Also on: one added and removed by the keyboard; the focus back in its field.
  await page.keyboard.type('zz-0007');
  await expect(box.locator('[data-testid="app-runs-new-also-field-option"][data-value="zz-0007"]')).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(box.locator('[data-testid="app-runs-new-also-chosen-target"][data-value="zz-0007"]')).toBeVisible();
  await expect(also).toBeFocused();
  await expect(also).toHaveValue('');
  await page.keyboard.press('Shift+Tab');
  await expect(box.locator('[data-testid="app-runs-new-also-remove"][data-value="zz-0007"]')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(box.getByTestId('app-runs-new-also-chosen-target')).toHaveCount(0);
  await expect(also).toBeFocused();

  // The task, then Start: a run on zz-4999. Tab with Also on's list open closes it and goes on;
  // the task is back over More options and Start.
  await page.keyboard.press('ArrowDown');
  await expect(box.getByTestId('app-runs-new-also-field-option').nth(40)).toBeVisible();
  await page.keyboard.press('Tab');
  await expect(also).toHaveAttribute('aria-expanded', 'false');
  await tabTo(page, 'app-runs-new-task', true);
  await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
  await page.keyboard.type('Say done.');
  await page.keyboard.press('Tab');
  await expect(box.getByTestId('app-runs-new-start')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(box.getByTestId('app-runs-new-status')).toHaveText('Started a run on zz-4999.');
  const runs = (await (await page.request.get(`${url}/api/v1/runs`)).json()) as { items: { id: string; target: string }[] };
  const run = runs.items.find((r) => r.target === 'zz-4999');
  expect(run).toBeDefined();
  await page.request.post(`${url}/api/v1/runs/${run!.id}/stop`, { headers: { 'sec-fetch-site': 'same-origin' } });
  expect(reads.every((q) => !q.has('cursor')), 'no page after the first').toBe(true);
});

test('Connections finds zz-4999 among 5,000, and Show more pages on @app', async ({ page }) => {
  test.setTimeout(90_000);
  await page.goto(appUrl('admin/targets', url));
  const count = page.getByTestId('app-admin-count');
  await expect(count).toHaveText('50 connections shown');
  await page.getByTestId('app-admin-more').click();
  await expect(count).toHaveText('100 connections shown');
  await page.getByTestId('app-admin-search').fill('zz-4999');
  await expect(count).toHaveText('1 connection shown');
  await expect(page.getByTestId('app-admin-target-zz-4999')).toBeVisible();
  // zz-1000 to zz-1099, two pages: Show more by the keyboard shows the last, its button goes, and
  // the focus is on the first row it added.
  await page.getByTestId('app-admin-search').fill('zz-10');
  await expect(count).toHaveText('50 connections shown');
  await page.getByTestId('app-admin-more').focus();
  await page.keyboard.press('Enter');
  await expect(count).toHaveText('100 connections shown');
  await expect(page.getByTestId('app-admin-more')).toHaveCount(0);
  await expect(page.getByTestId('app-admin-target-zz-1050')).toBeFocused();
});

test('home browses 200 folders four deep a page at a time, and searches inside one @app', async ({ page }) => {
  test.setTimeout(90_000);
  // Each read of the targets' and the folders' lists, from now: its path and query.
  const reads: string[] = [];
  page.on('request', (r) => {
    const u = new URL(r.url());
    if (u.pathname === '/api/v1/targets' || u.pathname === '/api/v1/target-groups') reads.push(`${u.pathname.slice(7)}?${u.searchParams}`);
  });
  await page.goto(appUrl('', url));
  await expect(page.getByTestId('salsa-targets-count')).toHaveText('50 targets shown');
  const here = page.getByTestId('app-folder-path-here');
  await expect(here).toHaveText('All targets');
  // The seed's four sites, and the top of the longest path (in byte order).
  await expect(page.getByTestId('app-folders-list').getByRole('link')).toHaveText([LONGEST.split('/')[0]!, 'site-0', 'site-1', 'site-2', 'site-3']);
  // Down to a room, a folder at a time: each its targets' first page, and its folders', once.
  const path = ['site-0', 'site-0/floor-0-0', 'site-0/floor-0-0/wing-0-0-0', 'site-0/floor-0-0/wing-0-0-0/room-0-0-0-0'];
  for (const folder of path) {
    const before = reads.length;
    await page.getByTestId(`app-folder-${folder}`).click();
    await expect(here).toBeFocused();
    await expect(here).toHaveText(folder.slice(folder.lastIndexOf('/') + 1));
    await expect(page).toHaveURL(appUrl(`?folder=${encodeURIComponent(folder)}`, url));
    const group = new URLSearchParams({ group: folder, deep: 'true' });
    await expect.poll(() => reads.slice(before).sort()).toEqual([`/target-groups?${new URLSearchParams({ parent: folder })}`, `/targets?${group}`]);
  }
  // A room holds 25 (target i is in folder i % 200), and no folder.
  await expect(page.getByTestId('salsa-targets-count')).toHaveText('25 targets shown');
  await expect(page.getByTestId('app-folders-list')).toHaveCount(0);
  await expect(page.getByTestId('salsa-targets-more')).toHaveCount(0);
  // Searched there: only the room's.
  const before = reads.length;
  await page.getByLabel('Search targets in this folder').fill('zz-48');
  await expect(page.getByTestId('salsa-targets-count')).toHaveText('1 target shown');
  await expect(page.getByTestId('salsa-target-zz-4800')).toBeVisible();
  expect(reads.slice(before).at(-1)).toBe(`/targets?${new URLSearchParams({ group: path[3]!, deep: 'true', q: 'zz-48' })}`);
  // Up to the site, by its crumb: its own and its folders', 400 targets, a page of them.
  await page.getByTestId('salsa-targets-search').fill('');
  await page.getByTestId('app-folder-path-site-0').click();
  await expect(here).toBeFocused();
  await expect(page.getByTestId('salsa-targets-count')).toHaveText('50 targets shown');
  await expect(page.getByTestId('salsa-targets-more')).toBeVisible();
  expect(reads.every((q) => !q.includes('cursor')), 'no page after the first').toBe(true);
});

test('a target named with the longest name and no space fits the pickers at every width, and axe finds nothing @app', async ({ page }) => {
  test.setTimeout(120_000);
  await page.goto(appUrl('runs', url));
  const form = page.getByTestId('app-runs-new');
  // The long one on Also on's list of those chosen, and in Target's field and list.
  await chooseTarget(form, 'app-runs-new-target', 'zz-4999');
  await moreOptions(form);
  await addTarget(form, 'app-runs-new-also', LONG);
  const target = form.getByTestId('app-runs-new-target');
  for (const width of [1280, 1024, 900, 834, 768]) {
    await page.setViewportSize({ width, height: 800 });
    await target.fill(LONG);
    await expect(form.locator(`[data-testid="app-runs-new-target-option"][data-value="${LONG}"]`)).toBeVisible();
    await noSidewaysScroll(page);
    const m = await page.evaluate(laidOut).then(() => page.evaluate(measure));
    expect(described(m).filter((l) => l.startsWith('✗')), `at ${width} px`).toEqual([]);
    // A target's option says its folder, the longest path wrapped.
    await target.fill(IN_LONGEST);
    await expect(form.locator(`[data-testid="app-runs-new-target-option"][data-value="${IN_LONGEST}"]`)).toContainText(`in ${LONGEST}`);
    await noSidewaysScroll(page);
    const n = await page.evaluate(laidOut).then(() => page.evaluate(measure));
    expect(described(n).filter((l) => l.startsWith('✗')), `at ${width} px, the folder's path`).toEqual([]);
    // Ten options, each saying a folder and the list scrolling: each as tall as its words, none over
    // the next (an option shrunk under its folder's line had a click on it pick the next).
    await target.fill('zz-499');
    await expect(form.locator('[data-testid="app-runs-new-target-option"]')).toHaveCount(10);
    expect(await form.locator('[data-testid="app-runs-new-target-option"]').evaluateAll(optionsOverlap), `at ${width} px`).toEqual([]);
  }
  expect(await axeViolations(page)).toEqual([]);
});

test('a name that is no target of yours is refused where it is typed, and the pickers add only a target listed @app', async ({ page }) => {
  test.setTimeout(90_000);
  await page.goto(appUrl('runs', url));
  const box = page.getByTestId('app-runs-new');
  const field = box.getByTestId('app-runs-new-target');
  const error = box.locator('#app-runs-new-target-error');
  // Part of a name, its 20 matches listed, then Tab: said at the field (asked of the server).
  await field.fill('zz-49');
  await expect(box.getByTestId('app-runs-new-target-option')).toHaveCount(20);
  await field.press('Tab');
  await expect(error).toHaveText('No target of yours is named “zz-49”: choose one from the list.');
  await expect(field).toHaveAttribute('aria-invalid', 'true');
  await expect(field).toHaveValue('zz-49');
  // A name no target can have: said at once, by Enter too, the focus kept.
  await field.fill('zz 49');
  await expect(error).toBeHidden();
  await field.press('Enter');
  await expect(error).toHaveText('No target of yours is named “zz 49”: choose one from the list.');
  await expect(field).toBeFocused();
  // A name in full, typed and left at once (not yet listed): chosen, and nothing said.
  await field.fill('zz-4999');
  await field.press('Tab');
  await expect(field).toHaveValue('zz-4999');
  await expect(field).not.toHaveAttribute('aria-invalid', 'true');
  await expect(error).toBeHidden();

  // Also on: a name that matches nothing adds nothing, and Enter doesn't start a run.
  await moreOptions(box);
  const also = box.getByTestId('app-runs-new-also-field');
  await also.fill('zz-4999zz-4999');
  await expect(box.getByTestId('app-runs-new-also-field-status')).toHaveText('No other target of yours matches “zz-4999zz-4999”.');
  await also.press('Enter');
  await expect(also).toBeFocused();
  await expect(also).toHaveValue('zz-4999zz-4999');
  await expect(box.getByTestId('app-runs-new-also-chosen-target')).toHaveCount(0);
  await expect(box.getByTestId('app-runs-new-status')).toHaveText('');
  // A name in full and Enter at once, during its search: added once the answer lists it.
  await also.fill('zz-0008');
  await also.press('Enter');
  await expect(box.locator('[data-testid="app-runs-new-also-chosen-target"][data-value="zz-0008"]')).toBeVisible();
  await expect(also).toHaveValue('');
  await expect(also).toBeFocused();
  // With a list open, the task under it is clicked: the list closes, and the click is the task's.
  await also.fill('zz-00');
  await expect(box.getByTestId('app-runs-new-also-field-option').nth(10)).toBeVisible();
  await box.getByTestId('app-runs-new-task').click();
  await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
  await expect(box.getByTestId('app-runs-new-also-field-list')).toBeHidden();

  // A name in full typed and left with Tab: added (its search lists it), as Target's is chosen,
  // and one left before its search answers too (asked of the server). The field
  // kept it, looking chosen, and the run went without it.
  const added = (name: string) => box.locator(`[data-testid="app-runs-new-also-chosen-target"][data-value="${name}"]`);
  await also.fill('zz-4998');
  await expect(box.getByTestId('app-runs-new-also-field-option')).toHaveCount(1);
  await also.press('Tab');
  await expect(added('zz-4998')).toBeVisible();
  await expect(also).toHaveValue('');
  await also.fill('zz-4997');
  await also.press('Tab');
  await expect(added('zz-4997')).toBeVisible();
  await expect(also).toHaveValue('');
  // A name that is none, left there: said at the field, and Start (clicked) refuses it there.
  const task = box.getByTestId('app-runs-new-task');
  const start = box.getByTestId('app-runs-new-start');
  await task.fill('Say done.');
  await also.fill('zz-49');
  await expect(box.getByTestId('app-runs-new-also-field-option')).toHaveCount(20);
  await start.click();
  await expect(box.locator('#app-runs-new-also-error')).toHaveText('“zz-49” isn’t added: choose it from the list, or clear the field.');
  await expect(also).toBeFocused();
  await expect(also).toHaveAttribute('aria-invalid', 'true');
  await expect(box.getByTestId('app-runs-new-status')).toHaveText('');
  // A listed name, then Start clicked under its open list: added as the field is left (the press
  // still Start's), what was said of Also on goes, and the run is on it too.
  await also.fill('zz-4996');
  await expect(box.getByTestId('app-runs-new-also-field-option')).toHaveCount(1);
  await start.click();
  await expect(box.getByTestId('app-runs-new-status')).toHaveText(/^Started a run on zz-4999/);
  await expect(box.locator('#app-runs-new-also-error')).toBeHidden();
  const runs = (await (await page.request.get(`${url}/api/v1/runs`)).json()) as { items: { id: string; targets: string[] }[] };
  const run = runs.items.find((r) => r.targets.includes('zz-4996'));
  expect(run?.targets).toEqual(['zz-4999', 'zz-0008', 'zz-4998', 'zz-4997', 'zz-4996']);
  await page.request.post(`${url}/api/v1/runs/${run!.id}/stop`, { headers: { 'sec-fetch-site': 'same-origin' } });
});

test('a click under an open list is what was clicked, the list closed by it @app', async ({ page }) => {
  test.setTimeout(60_000);
  await page.goto(appUrl('runs', url));
  const box = page.getByTestId('app-runs-new');
  const field = box.getByTestId('app-runs-new-target');
  // Nothing chosen yet: a name typed in full, its one option listed, then the task clicked; the
  // name is chosen as the field is left (Also on appears), and the click is the task's.
  await field.fill('zz-4999');
  await expect(box.getByTestId('app-runs-new-target-option')).toHaveCount(1);
  await box.getByTestId('app-runs-new-task').click();
  await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
  await expect(field).toHaveValue('zz-4999');
  // The first page open (a list that scrolls), then Start clicked: Start's (the task is wanted).
  await field.click();
  await expect(box.getByTestId('app-runs-new-target-option').nth(40)).toBeVisible();
  await box.getByTestId('app-runs-new-start').click();
  await expect(box.locator('#app-runs-new-task-error')).toBeVisible();
  await expect(box.getByTestId('app-runs-new-target-list')).toBeHidden();
});
