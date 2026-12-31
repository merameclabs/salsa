// A run that failed says why on its card, on the --dev server
// with the fake provider: its provider answers 400 with a message, as a real one out of credit does.
// Its Runs card says it failed because of its LLM provider, whose it is to mend (the --dev person is
// an admin: a link to Model providers), and what the provider answered; home's Ended unfinished has
// the same row; both at 1280 and at 390 px, with nothing
// scrolling sideways.
//
// A run whose target refuses it (its session wouldn't open: the sshd refuses the sign-in) and one
// whose model declines (the fake vendor's `stop_reason: refusal`) each say so in their own words, on
// their Runs card and on home: whose it is to mend.
//
// A run that fails while the person is on the Runs lists (the pointer over them, or the keyboard in
// them) keeps its row where it is, and that row says why too (it said "It failed."
// alone until the person left the lists, which nothing told them to do): on its one state line
// under the pointer, whole in its title, the row no taller than it was; in its first lines while
// the keyboard is in the row, and at 390 px. Home says how many more runs ended unfinished than the
// three it lists.
//
// The suite runs three times over on several workers against one server: the target (on the test
// sshd), the provider and the run are the test's own, and the page sees only them (`onlyRunsOn`).

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { type SshTarget, env, removeTarget, salsaCli, sshTargetFor, sshd, uniqueName } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { type Step, type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';

let vendors: Vendor[] = [];
let providers: string[] = [];
let targets: SshTarget[] = [];
let scratch: string[] = [];
let page0: Page | null = null;
test.afterEach(async () => {
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  scratch = [];
  if (page0 !== null) {
    await stopRunsOn(page0, new Set(targets.map((x) => x.target)));
    for (const p of providers) await removeProvider(page0, p);
  }
  for (const v of vendors) v.stop();
  for (const x of targets) x.done();
  vendors = [];
  providers = [];
  targets = [];
  page0 = null;
});

/** What the provider answers, as the audit's real one did. */
const MESSAGE = 'You have reached your specified API usage limits. You will regain access on 2027-01-01 at 00:00 UTC.';
const REFUSAL = JSON.stringify({ type: 'error', error: { type: 'invalid_request_error', message: MESSAGE } });

/** Waits for run `id` to end as `want` (`STATE ENDED_REASON`), as the API says it. */
async function endedAs(page: Page, id: string, want: string): Promise<void> {
  await expect
    .poll(async () => {
      const got = await page.request.get(`${salsaUrl()}/api/v1/runs`);
      const run = ((await got.json()) as { items: { id: string; state: string; ended_reason: string | null }[] }).items.find((x) => x.id === id);
      return run === undefined ? null : `${run.state} ${run.ended_reason}`;
    }, { timeout: 30_000 })
    .toBe(want);
}

test('a run whose provider refuses it says so on its Runs card and on home, naming its provider, whose it is to mend and what it answered @app', async ({ page }) => {
  test.setTimeout(120_000);
  page0 = page;
  const t = sshTargetFor(env('SALSA_E2E_STATE'), [], 'failed-why');
  targets.push(t);
  const vendor = await startVendor(['answer', 400, REFUSAL]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  await onlyRunsOn(page, new Set([t.target]), new Set([name]));

  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target: t.target, provider: name, task: 'Print the kernel version' } });
  expect(r.status(), await r.text()).toBe(201);
  const id = ((await r.json()) as { id: string }).id;
  await endedAs(page, id, 'failed provider');

  const why = `It failed: the model provider ${name} refused it or couldn’t be reached.`;
  const said = `the provider answered 400: ${MESSAGE}`;
  for (const [width, height] of [
    [1280, 800],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.goto(appUrl('runs'));
    const card = page.locator(`[data-testid="app-runs-ended"] [data-testid="app-runs-run"][data-run="${id}"]`);
    await expect(card.getByTestId('app-runs-run-pill')).toHaveText('Failed');
    await expect(card.getByTestId('app-runs-run-state')).toContainText(why);
    await expect(card.getByTestId('app-runs-run-why-mend')).toHaveAttribute('href', '/app/admin/providers');
    await expect(card.getByTestId('app-runs-run-summary')).toHaveText(said);
    // Over the lists too, where a person back at the page looks first.
    await expect(page.getByTestId('app-runs-unfinished')).toHaveText('1 run ended unfinished in the last day: Print the kernel version');
    await expect(page.getByTestId('app-runs-unfinished-last')).toHaveAttribute('href', new RegExp(`[?&]run=${id}$`));
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), `Runs scrolls sideways at ${width} px`).toBe(true);

    await page.goto(appUrl());
    // The person's only target, as the page has it, needs no choosing in the task box.
    await expect(page.getByTestId('app-runs-new-target')).toHaveValue(t.target);
    const row = page.locator(`[data-testid="app-home-unfinished"] [data-testid="app-runs-run"][data-run="${id}"]`);
    await expect(row.getByTestId('app-runs-run-task')).toHaveText('Print the kernel version');
    await expect(row.getByTestId('app-runs-run-state')).toContainText(why);
    await expect(row.getByTestId('app-runs-run-why-mend')).toHaveAttribute('href', '/app/admin/providers');
    // Its first lines, the whole in its title.
    await expect(row.getByTestId('app-runs-run-summary')).toHaveAttribute('title', said);
    await expect(row.getByTestId('app-runs-run-summary')).toContainText('the provider answered 400: You have reached your specified API usage limits.');
    await row.scrollIntoViewIfNeeded();
    await expect(row.getByTestId('app-runs-run-summary')).toBeInViewport();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), `home scrolls sideways at ${width} px`).toBe(true);
  }
});

test('two runs that failed on one provider: the line over the Runs lists says so once, naming the provider, with the way to it for an admin @app', async ({ page }) => {
  test.setTimeout(120_000);
  page0 = page;
  const t = sshTargetFor(env('SALSA_E2E_STATE'), [], 'failed-both');
  targets.push(t);
  // One provider, which refuses each run's first request.
  const vendor = await startVendor(['answer', 400, REFUSAL, 'answer', 400, REFUSAL]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  await onlyRunsOn(page, new Set([t.target]), new Set([name]));
  for (const task of ['Print the kernel version', 'Print the uptime']) {
    const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target: t.target, provider: name, task } });
    expect(r.status(), await r.text()).toBe(201);
    await endedAs(page, ((await r.json()) as { id: string }).id, 'failed provider');
  }

  for (const [width, height] of [
    [1280, 800],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.goto(appUrl('runs'));
    const line = page.getByTestId('app-runs-unfinished');
    await expect(line).toHaveText(`2 runs ended unfinished in the last day, the last one: Print the uptime. 2 of them failed because the model provider ${name} refused them or couldn’t be reached. Check the provider`);
    await expect(line.getByTestId('app-runs-unfinished-cause')).toHaveCount(1);
    await expect(line.getByTestId('app-runs-unfinished-mend')).toHaveAttribute('href', '/app/admin/providers');
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), `Runs scrolls sideways at ${width} px`).toBe(true);
  }
});

test('a run whose target refuses its session, and one whose model declines, each say so in their own words on their Runs card and on home @app', async ({ page }) => {
  test.setTimeout(120_000);
  page0 = page;
  const state = env('SALSA_E2E_STATE');
  // A target the test sshd refuses: its name isn't among the sshd's principals, so its sign-in fails.
  const s = sshd();
  const refusing = uniqueName('failed-target');
  const added = salsaCli(['target', 'add', refusing, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256], state);
  expect(added.status, added.stderr).toBe(0);
  targets.push({ target: refusing, state, sshd: s, done: () => removeTarget(state, refusing) });
  const t = sshTargetFor(state, [], 'failed-model');
  targets.push(t);
  const names = new Set<string>();
  await onlyRunsOn(page, new Set([refusing, t.target]), names);
  const { id: refused } = await startWith(page, refusing, names, 'Print the uptime', ['say', 'I run it.', 'shell', 'true', 'done']);
  const { id: declined } = await startWith(page, t.target, names, 'Print the load', ['say', 'I won’t do that.', 'stop', 'refusal']);
  await endedAs(page, refused, 'failed target');
  await endedAs(page, declined, 'failed model');

  const cases = [
    { id: refused, task: 'Print the uptime', why: 'It failed: a target refused it: its session wouldn’t open. Whoever looks after that target mends that.', said: `Salsa couldn't open ${refusing}` },
    { id: declined, task: 'Print the load', why: 'It failed: the model gave up on the task. Try again, or put the task another way.', said: 'The model declined to go on with the task.' },
  ];
  for (const [width, height] of [
    [1280, 800],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.goto(appUrl('runs'));
    await page.locator('main h1').hover();
    for (const c of cases) {
      const card = cardIn(page, 'ended', c.id);
      await expect(card.getByTestId('app-runs-run-pill')).toHaveText('Failed');
      await expect(card.getByTestId('app-runs-run-state')).toHaveText(c.why);
      // Neither is an admin's to mend in Model providers.
      await expect(card.getByTestId('app-runs-run-why-mend')).toHaveCount(0);
      await expect(card.getByTestId('app-runs-run-summary')).toContainText(c.said);
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), `Runs scrolls sideways at ${width} px`).toBe(true);

    await page.goto(appUrl());
    for (const c of cases) {
      const row = page.locator(`[data-testid="app-home-unfinished"] [data-testid="app-runs-run"][data-run="${c.id}"]`);
      await expect(row.getByTestId('app-runs-run-task')).toHaveText(c.task);
      await expect(row.getByTestId('app-runs-run-state')).toHaveText(c.why);
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), `home scrolls sideways at ${width} px`).toBe(true);
  }
});

/** The cards of run `id`, wherever its row is, and in list `list`. */
const cardOf = (page: Page, id: string): Locator => page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
const cardIn = (page: Page, list: 'running' | 'ended', id: string): Locator => page.getByTestId(`app-runs-${list}`).locator(`[data-testid="app-runs-run"][data-run="${id}"]`);

/** Starts a run on `target` that runs a command and then fails: its provider (one of its own, which
 * `names` gets) refuses its second request with REFUSAL, once `go` exists when `go` is given. Its
 * id, and its provider's name. */
async function startFailing(page: Page, target: string, names: Set<string>, task: string, go?: string): Promise<{ id: string; name: string }> {
  return startWith(page, target, names, task, ['say', 'I run it.', 'shell', 'true', 'answer', 400, REFUSAL], go === undefined ? [] : [`1:${go}`]);
}

/** Starts a run of `task` on `target` whose provider (one of its own, which `names` gets) answers
 * as `steps` say, held at `holds`. Its id, and its provider's name. */
async function startWith(page: Page, target: string, names: Set<string>, task: string, steps: readonly Step[], holds: string[] = []): Promise<{ id: string; name: string }> {
  const vendor = await startVendor(steps, holds);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  names.add(name);
  await setUpProvider(page, name, vendor);
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider: name, task } });
  expect(r.status(), await r.text()).toBe(201);
  return { id: ((await r.json()) as { id: string }).id, name };
}

/** Whether the element shows all its words: none cut at its line's end, none under its last line. */
const whole = (e: Locator): Promise<boolean> => e.evaluate((p) => p.scrollWidth <= p.clientWidth && p.scrollHeight <= p.clientHeight);

test('a run that fails while the person is on the Runs lists says why on the row kept in place, under the pointer and with the keyboard in it @app', async ({ page }) => {
  test.setTimeout(180_000);
  page0 = page;
  const t = sshTargetFor(env('SALSA_E2E_STATE'), [], 'failed-kept');
  targets.push(t);
  const names = new Set<string>();
  await onlyRunsOn(page, new Set([t.target]), names);
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-failed-kept-'));
  scratch.push(dir);
  const keptWords = (name: string) => `It failed: the model provider ${name} refused it or couldn’t be reached. the provider answered 400: ${MESSAGE}`;

  // Under the pointer, at 1280 px and at a phone's 390.
  for (const [width, height] of [
    [1280, 800],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    await page.goto(appUrl('runs'));
    const go = path.join(dir, `go-${width}`);
    const { id, name } = await startFailing(page, t.target, names, `Fail under the pointer at ${width}`, go);
    const row = cardIn(page, 'running', id);
    // At work, its command run, its model's next answer on its way: the pointer goes onto its row.
    await expect(row.getByTestId('app-runs-run-step')).toHaveText('Last step: run true', { timeout: 30_000 });
    await expect(row.getByTestId('app-runs-run-state')).toHaveText('Working…');
    await row.getByTestId('app-runs-run-task').hover();
    const before = await row.evaluate((e) => e.getBoundingClientRect().height);
    writeFileSync(go, '');
    // It failed: its row stays among those at work, and says why, the whole in its title.
    await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Failed', { timeout: 30_000 });
    const state = row.getByTestId('app-runs-run-state');
    await expect(state).toHaveText(keptWords(name));
    await expect(state).toHaveAttribute('title', keptWords(name));
    await expect(row.getByTestId('app-runs-run-summary')).toHaveCount(0);
    if (width === 1280) {
      // On its one line, cut at its end: the row is no taller, and nothing under it moved.
      expect(await row.evaluate((e) => e.getBoundingClientRect().height)).toBe(before);
      expect(await whole(state)).toBe(false);
    } else {
      // A phone has no hover to read a title with: its lines, whole.
      expect(await whole(state)).toBe(true);
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), `Runs scrolls sideways at ${width} px`).toBe(true);
    // Off the lists: it goes to Ended, with the link an admin mends it by and its summary.
    await page.locator('main h1').hover();
    const ended = cardIn(page, 'ended', id);
    await expect(ended.getByTestId('app-runs-run-why-mend')).toHaveAttribute('href', '/app/admin/providers');
    await expect(ended.getByTestId('app-runs-run-state')).not.toHaveAttribute('title');
    await expect(ended.getByTestId('app-runs-run-summary')).toHaveText(`the provider answered 400: ${MESSAGE}`);
  }

  // With the keyboard in its row: Tab to its Stop, and it fails.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(appUrl('runs'));
  const go = path.join(dir, 'go-keys');
  const { id, name } = await startFailing(page, t.target, names, 'Fail under the keyboard focus', go);
  const stop = cardIn(page, 'running', id).getByTestId('app-runs-run-stop');
  await expect(cardIn(page, 'running', id).getByTestId('app-runs-run-step')).toHaveText('Last step: run true', { timeout: 30_000 });
  await page.locator('main h1').focus();
  for (let k = 0; k < 10 && !(await stop.evaluate((e) => e === document.activeElement)); k += 1) await page.keyboard.press('Tab');
  await expect(stop).toBeFocused();
  writeFileSync(go, '');
  // Its Stop goes, the focus to its task; the row stays, and says why in whole lines: the keyboard
  // has no pointer to read a title with.
  const row = cardIn(page, 'running', id);
  await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Failed', { timeout: 30_000 });
  await expect(row.getByTestId('app-runs-run-task')).toBeFocused();
  await expect(row.getByTestId('app-runs-run-state')).toHaveText(keptWords(name));
  expect(await whole(row.getByTestId('app-runs-run-state'))).toBe(true);
  // The focus off the lists: Ended has it.
  await page.locator('main h1').focus();
  await expect(cardIn(page, 'ended', id).getByTestId('app-runs-run-summary')).toHaveText(`the provider answered 400: ${MESSAGE}`);
  await expect(cardOf(page, id)).toHaveCount(1);
});

test('home says how many more runs ended unfinished than the three it lists @app', async ({ page }) => {
  test.setTimeout(180_000);
  page0 = page;
  const t = sshTargetFor(env('SALSA_E2E_STATE'), [], 'failed-more');
  targets.push(t);
  const names = new Set<string>();
  await onlyRunsOn(page, new Set([t.target]), names);
  const failed = async (id: string) => {
    await expect
      .poll(async () => {
        const got = await page.request.get(`${salsaUrl()}/api/v1/runs`);
        return ((await got.json()) as { items: { id: string; state: string }[] }).items.find((x) => x.id === id)?.state ?? null;
      }, { timeout: 30_000 })
      .toBe('failed');
  };
  // Three: home lists each, and says of no more.
  const ids: string[] = [];
  for (const k of [1, 2, 3]) {
    const { id } = await startFailing(page, t.target, names, `Fail, number ${k}`);
    await failed(id);
    ids.push(id);
  }
  await page.goto(appUrl());
  const rows = page.getByTestId('app-home-unfinished').getByTestId('app-runs-run');
  await expect(rows).toHaveCount(3);
  await expect(page.getByTestId('app-home-unfinished-more')).toHaveCount(0);
  // A fourth, and a fifth: the newest three, and how many more, on the open page.
  for (const [k, words] of [
    [4, '1 more in the last day. See it in Runs, under Ended.'],
    [5, '2 more in the last day. See them in Runs, under Ended.'],
  ] as const) {
    const { id } = await startFailing(page, t.target, names, `Fail, number ${k}`);
    await failed(id);
    ids.push(id);
    await expect(page.getByTestId('app-home-unfinished-more')).toHaveText(words, { timeout: 15_000 });
    await expect(rows).toHaveCount(3);
    expect(await rows.evaluateAll((list) => list.map((e) => (e as HTMLElement).dataset['run']))).toEqual(ids.slice(-3).reverse());
  }
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await page.getByTestId('app-home-unfinished-more').scrollIntoViewIfNeeded();
    await expect(page.getByTestId('app-home-unfinished-more')).toBeInViewport();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth), `home scrolls sideways at ${width} px`).toBe(true);
  }
});
