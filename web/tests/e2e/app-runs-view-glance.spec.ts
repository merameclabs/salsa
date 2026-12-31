// Runs and the Inbox at a glance, on the --dev server with the fake provider: six
// runs (two waiting for a confirmation, one asking for a person, two at work, one ended), each a row
// with its pill, task, target and its kind, provider, last step and time; what needs the person
// first, saying what it needs, with the action that answers it; one confirmed from the Inbox's card
// without opening its session. A run that ends, and one that starts, while the person is on the
// lists move nothing under the pointer or the focus, and take their places once the person is off
// them. The empty states: no runs yet, nothing that needs the person, an empty Inbox. axe on both
// pages in both themes.
//
// The suite runs three times over on several workers against one server: the targets (on the test
// sshd), the providers and the runs are the test's own, and the page sees only them (`onlyRunsOn`).

import { type Browser, type Locator, type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, themed } from './app-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { salsaUrl, waitingAnswer } from './helpers.ts';
import { type Step, type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';

let vendors: Vendor[] = [];
let providers: string[] = [];
let targets: SshTarget[] = [];
let pages: Page[] = [];
test.afterEach(async () => {
  const page = pages[0];
  if (page !== undefined) {
    await stopRunsOn(page, new Set(targets.map((x) => x.target)));
    for (const p of providers) await removeProvider(page, p);
  }
  for (const v of vendors) v.stop();
  for (const x of targets) x.done();
  for (const p of pages) await p.context().close();
  vendors = [];
  providers = [];
  targets = [];
  pages = [];
});

/** A page of a context of the test's own (axe's bypasses the CSP), in `theme`. */
async function pageFor(browser: Browser, theme: Theme = 'light'): Promise<Page> {
  const page = await themed(browser, theme);
  pages.push(page);
  return page;
}

/** An SSH target of the test's own on the test sshd (`flags`: `--tag prod`). */
function sshTarget(flags: string[] = []): string {
  const x = sshTargetFor(env('SALSA_E2E_STATE'), flags, 'glance');
  targets.push(x);
  return x.target;
}

/** A provider of the run's own on a fake vendor replaying `steps` (`holds`: its answers kept). */
async function providerFor(page: Page, steps: readonly Step[], holds: string[] = []): Promise<string> {
  const vendor = await startVendor(steps, holds);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  return name;
}

/** Starts `task` on `target` with `provider`, as the app does (`run_create`): the run's id. */
async function startRun(page: Page, target: string, provider: string, task: string): Promise<string> {
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider, task } });
  expect(r.status(), await r.text()).toBe(201);
  return ((await r.json()) as { id: string }).id;
}

/** Stops run `id`, as another page or the agent's owner elsewhere would. */
async function stopRun(page: Page, id: string): Promise<void> {
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs/${id}/stop`, { headers: { 'sec-fetch-site': 'same-origin' } });
  expect(r.status(), await r.text()).toBe(200);
}

/** The row of run `id`. */
function row(page: Page, id: string): Locator {
  return page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
}

/** The ids of the rows of list `name`, in order. */
function idsIn(page: Page, name: 'needs' | 'running' | 'ended'): Promise<string[]> {
  return page
    .getByTestId(`app-runs-${name}`)
    .getByTestId('app-runs-run')
    .evaluateAll((rows) => rows.map((r) => (r as HTMLElement).dataset['run'] ?? ''));
}

/** axe's findings on the page as it is, each with its theme and what it was. */
async function axeOn(page: Page, what: string, theme: Theme, found: string[]): Promise<void> {
  for (const v of await axeViolations(page)) found.push(`${theme} ${what}: ${v}`);
}

/** Moves the person off the lists: the pointer onto the page's heading, and the focus to it. */
async function offTheLists(page: Page): Promise<void> {
  await page.locator('main h1').hover();
  await page.locator('main h1').focus();
}

const HELD: Step[] = ['say', 'I print the date.', 'shell', 'date', 'say', 'Printed.', 'done'];
const ASKS: Step[] = ['say', 'I need you to sign in.', 'ask_person', 'login', 'Sign in to the bank, please', 'with', 'wait_seconds', 600, 'say', 'Signed in.', 'done'];
const WORKS: Step[] = ['shell', 'hostname', 'say', 'Done.', 'done'];

test('six runs: the person sees which need them and what each needs, then confirms one from the Inbox without opening its session @app', async ({ browser }) => {
  test.setTimeout(240_000);
  const page = await pageFor(browser);
  const prod = sshTarget(['--tag', 'prod']);
  const plain = sshTarget();
  // Two held on prod, one asking for a person, two whose model thinks on after their first step,
  // and one done at once: oldest first, so the lists (newest first) have them the other way.
  const made = [
    { key: 'done', target: plain, task: 'Print the host name', steps: WORKS, holds: [] as string[] },
    { key: 'work1', target: plain, task: 'Watch the build log until it settles', steps: WORKS, holds: ['1:/nonexistent/never'] },
    { key: 'work2', target: plain, task: 'Tail the deploy log', steps: WORKS, holds: ['1:/nonexistent/never'] },
    { key: 'asks', target: plain, task: 'Log in to the bank', steps: ASKS, holds: [] },
    { key: 'held1', target: prod, task: 'Print the date on prod, first', steps: HELD, holds: [] },
    { key: 'held2', target: prod, task: 'Print the date on prod, second', steps: HELD, holds: [] },
  ];
  const names = new Map<string, string>();
  for (const m of made) names.set(m.key, await providerFor(page, m.steps, m.holds));
  await onlyRunsOn(page, new Set([prod, plain]), new Set(names.values()));
  await page.goto(appUrl('runs'));
  await expect(page.getByTestId('app-runs-empty')).toBeVisible();
  const ids = new Map<string, string>();
  for (const m of made) ids.set(m.key, await startRun(page, m.target, names.get(m.key) ?? '', m.task));
  const id = (key: string) => ids.get(key) ?? '';

  // What needs the person first, newest first; then those at work; then the ended one.
  await expect.poll(() => idsIn(page, 'needs'), { timeout: 30_000 }).toEqual([id('held2'), id('held1'), id('asks')]);
  await expect.poll(() => idsIn(page, 'running'), { timeout: 30_000 }).toEqual([id('work2'), id('work1')]);
  await expect.poll(() => idsIn(page, 'ended'), { timeout: 30_000 }).toEqual([id('done')]);
  await expect(page.getByTestId('app-runs-needs-heading')).toHaveText('Waiting for you (3)');
  await expect(page.getByTestId('app-nav-runs-badge')).toHaveText('3');

  // A held run: its pill, task, target (a terminal) and provider, last step and wait; what is held,
  // in plain words and in detail, with Confirm and Decline in place and its details a link away.
  for (const key of ['held1', 'held2']) {
    const r = row(page, id(key));
    await expect(r.getByTestId('app-runs-run-pill')).toHaveText('Waiting for you: confirm');
    await expect(r.getByTestId('app-runs-run-task')).toHaveText(made.find((m) => m.key === key)?.task ?? '');
    await expect(r.getByTestId('app-runs-run-target')).toHaveText(prod);
    await expect(r.getByTestId('app-runs-run-target')).toHaveAttribute('data-kind', 'terminal');
    await expect(r.getByTestId('app-runs-run-with')).toHaveText(`${names.get(key)} (claude-opus-5-5)`);
    await expect(r.getByTestId('app-runs-run-step')).toHaveText('Last step: run date');
    await expect(r.getByTestId('app-runs-run-time')).toHaveText(/^\d+ (s|min)$/);
    await expect(r.getByTestId('app-runs-run-state')).toHaveText('It waits for you to confirm an action.');
    await expect(r.getByTestId('app-runs-run-held-what')).toHaveText(`Run a command on ${prod}`);
    await expect(r.getByTestId('app-runs-run-held-detail')).toHaveText('date');
    await expect(r.getByTestId('app-runs-run-expires')).toHaveText(/^Expires in \d+ (s|min)$/);
    // Named by their run too: the two held on prod don't read alike in a list of the buttons.
    const task = made.find((m) => m.key === key)?.task ?? '';
    await expect(r.getByTestId('app-runs-run-confirm')).toHaveAccessibleName(`Confirm: run a command on ${prod}, for the run “${task}”`);
    await expect(r.getByTestId('app-runs-run-decline')).toHaveAccessibleName(`Decline: run a command on ${prod}, for the run “${task}”`);
    await expect(r.getByTestId('app-runs-run-answer')).toHaveAccessibleName(`Details of the confirmation of the run “${made.find((m) => m.key === key)?.task ?? ''}” on ${prod}`);
  }
  // The one asking for a person: what it asks, in its words, and the session to answer it in.
  const asks = row(page, id('asks'));
  await expect(asks.getByTestId('app-runs-run-pill')).toHaveText('Waiting for you: sign in');
  await expect(asks.getByTestId('app-runs-run-state')).toHaveText('The agent asks you to sign in. In the agent’s words (Salsa hasn’t checked them): Sign in to the bank, please');
  await expect(asks.getByTestId('app-runs-run-time')).toHaveText(/^\d+ (s|min)$/);
  await expect(asks.getByTestId('app-runs-run-watch')).toHaveClass(/primary/, { timeout: 15_000 });
  // At work: what each did last, and how long it has run.
  for (const key of ['work1', 'work2']) {
    const r = row(page, id(key));
    await expect(r.getByTestId('app-runs-run-pill')).toHaveText('Working');
    await expect(r.getByTestId('app-runs-run-step')).toHaveText('Last step: run hostname', { timeout: 15_000 });
    await expect(r.getByTestId('app-runs-run-time')).toHaveText(/^Working \d+ (s|min)$/);
    await expect(r.getByTestId('app-runs-run-stop')).toBeVisible();
  }
  const done = row(page, id('done'));
  await expect(done.getByTestId('app-runs-run-pill')).toHaveText('Done');
  await expect(done.getByTestId('app-runs-run-time')).toHaveText(/^Ran (under a second|\d+ (s|min))$/);
  await expect(done.getByTestId('app-runs-run-ended')).toHaveText(/^(just now|\d+ (seconds?|minutes?) ago)$/);
  await expect(done.getByTestId('app-runs-run-stop')).toHaveCount(0);
  // A long task is one line, whole in its title.
  await expect(row(page, id('work1')).getByTestId('app-runs-run-task')).toHaveCSS('white-space', 'nowrap');
  await expect(row(page, id('work1')).getByTestId('app-runs-run-task')).toHaveAttribute('title', 'Watch the build log until it settles');
  const found: string[] = [];
  await axeOn(page, 'the runs view with six runs', 'light', found);

  // The Inbox: a card for each held run, saying what in plain words and in detail, on which target,
  // for which run and task, since when, with a link to its session to see it first.
  await page.getByTestId('app-nav-inbox').click();
  const cards = page.getByTestId('app-inbox-confirm-list').getByTestId('app-confirm');
  await expect(cards).toHaveCount(2, { timeout: 15_000 });
  // The Inbox has them in the order they were held, which two runs started together may reach
  // either way: the second run's card is found by its task.
  const first = cards.filter({ has: page.getByTestId('app-confirm-run-task').getByText('Print the date on prod, second', { exact: true }) });
  await expect(first.getByTestId('app-confirm-plain')).toHaveText(`Your agent wants to run a command on ${prod}`);
  await expect(first.getByTestId('app-confirm-what')).toHaveText('Agent run · shell.run');
  await expect(first.getByTestId('app-confirm-detail')).toHaveText('date');
  await expect(first.getByTestId('app-confirm-run-task')).toHaveText('Print the date on prod, second');
  await expect(first.getByTestId('app-confirm-held')).toHaveText(/^Held since /);
  await expect(first.getByTestId('app-confirm-see')).toHaveAccessibleName(`Open the session of the run “Print the date on prod, second” on ${prod}, to see it first`);
  // Each card's Confirm, Decline and see-first link are named by its run: the two held on one
  // target don't read alike in a screen reader's list of the page's buttons and links.
  const named: string[] = [];
  for (const key of ['held1', 'held2']) {
    const task = made.find((m) => m.key === key)?.task ?? '';
    const card = cards.filter({ has: page.getByTestId('app-confirm-run-task').getByText(task, { exact: true }) });
    await expect(card.getByTestId('app-confirm-yes')).toHaveAccessibleName(`Confirm: run a command on ${prod}, for the run “${task}”`);
    await expect(card.getByTestId('app-confirm-no')).toHaveAccessibleName(`Decline: run a command on ${prod}, for the run “${task}”`);
    await expect(card.getByTestId('app-confirm-see')).toHaveAccessibleName(`Open the session of the run “${task}” on ${prod}, to see it first`);
    for (const testId of ['app-confirm-yes', 'app-confirm-no', 'app-confirm-see']) named.push((await card.getByTestId(testId).getAttribute('aria-label')) ?? '');
  }
  expect(new Set(named).size, named.join(' | ')).toBe(6);
  await expect(first.getByTestId('app-confirm-see')).toHaveAttribute('href', new RegExp(`/app/(sessions/|targets/${prod}).*`));
  await axeOn(page, 'the inbox with two held runs', 'light', found);
  // The sessions table, with the run asking for a person and its Watch of the terminal's job (a
  // command, `Watch exec "${SHELL:-/bin/sh}" -l`), doesn't scroll sideways at 1280.
  await page.setViewportSize({ width: 1280, height: 800 });
  const sessions = page.getByTestId('app-inbox-sessions-table');
  await expect(sessions.getByTestId('app-inbox-session-request').first()).toBeVisible({ timeout: 15_000 });
  await expect(sessions.getByTestId('app-inbox-session-watch').first()).toBeVisible();
  const widths = await sessions.evaluate((el) => {
    const box = el.parentElement as HTMLElement;
    return { scroll: box.scrollWidth, client: box.clientWidth, page: document.documentElement.scrollWidth, view: window.innerWidth, cols: [...el.querySelectorAll('thead th')].map((c) => Math.round(c.getBoundingClientRect().width)), font: getComputedStyle(el).fontSize };
  });
  expect(widths.scroll, JSON.stringify(widths)).toBeLessThanOrEqual(widths.client);
  expect(widths.page, JSON.stringify(widths)).toBeLessThanOrEqual(widths.view);

  // Confirm the second's in place: the card goes, the focus goes to the next card's Confirm, and
  // the page is still the Inbox.
  await first.getByTestId('app-confirm-yes').click();
  await expect(page.getByTestId('app-inbox-status')).toHaveText(`Confirmed: run a command on ${prod}, for the run “Print the date on prod, second”.`);
  await expect(cards).toHaveCount(1);
  await expect(cards.nth(0).getByTestId('app-confirm-run-task')).toHaveText('Print the date on prod, first');
  await expect(cards.nth(0).getByTestId('app-confirm-yes')).toBeFocused();
  expect(new URL(page.url()).pathname).toBe('/app/inbox');

  // Its run goes on to its end; the runs view and the navigation agree.
  await page.getByTestId('app-nav-runs').click();
  await expect.poll(() => idsIn(page, 'ended'), { timeout: 30_000 }).toEqual([id('held2'), id('done')]);
  await expect(page.getByTestId('app-runs-needs-heading')).toHaveText('Waiting for you (2)');
  await expect(page.getByTestId('app-nav-runs-badge')).toHaveText('2');
  // The first's own page, its Details' link, names its card by its run as the Inbox does, and has
  // its session to see first.
  await row(page, id('held1')).getByTestId('app-runs-run-answer').click();
  await expect(page.getByTestId('app-confirm-run-task')).toHaveText('Print the date on prod, first', { timeout: 15_000 });
  await expect(page.getByTestId('app-confirm-yes')).toHaveAccessibleName(`Confirm: run a command on ${prod}, for the run “Print the date on prod, first”`);
  await expect(page.getByTestId('app-confirm-no')).toHaveAccessibleName(`Decline: run a command on ${prod}, for the run “Print the date on prod, first”`);
  await expect(page.getByTestId('app-confirm-see')).toHaveAccessibleName(`Open the session of the run “Print the date on prod, first” on ${prod}, to see it first`);
  await page.getByTestId('app-nav-runs').click();

  // The dark theme, on both pages, three minutes on: the two at work, whose model hasn't answered
  // since, say that they took no step, on home too; the rest wait, and say for what.
  await page.clock.setFixedTime(Date.now() + 3 * 60_000);
  await page.evaluate(() => localStorage.setItem('salsa.theme', 'dark'));
  await page.getByTestId('app-nav-home').click();
  await expect(page.getByTestId('app-home-run-still')).toHaveText(Array(2).fill(/^No new step for \d min\. Last step: run hostname$/), { timeout: 15_000 });
  await page.getByTestId('app-nav-runs').click();
  await page.reload();
  await expect(page.getByTestId('app-runs-run-step').filter({ hasText: 'No new step' })).toHaveCount(2, { timeout: 30_000 });
  for (const key of ['work1', 'work2']) await expect(row(page, id(key)).getByTestId('app-runs-run-step')).toHaveText(/^No new step for \d min\. Last step: run hostname$/);
  await expect.poll(() => idsIn(page, 'needs'), { timeout: 30_000 }).toEqual([id('held1'), id('asks')]);
  await axeOn(page, 'the runs view with six runs', 'dark', found);
  await page.getByTestId('app-nav-inbox').click();
  await expect(cards).toHaveCount(1, { timeout: 15_000 });
  await axeOn(page, 'the inbox with a held run', 'dark', found);
  expect(found).toEqual([]);
});

test('a run that ends, and one that starts, while the person is on the lists move nothing under the pointer or the focus @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const page = await pageFor(browser);
  const plain = sshTarget();
  const names = [await providerFor(page, WORKS, ['1:/nonexistent/never']), await providerFor(page, WORKS, ['1:/nonexistent/never']), await providerFor(page, WORKS, ['1:/nonexistent/never'])];
  await onlyRunsOn(page, new Set([plain]), new Set(names));
  const older = await startRun(page, plain, names[0] ?? '', 'The older run');
  const newer = await startRun(page, plain, names[1] ?? '', 'The newer run');
  await page.goto(appUrl('runs'));
  await expect.poll(() => idsIn(page, 'running'), { timeout: 30_000 }).toEqual([newer, older]);
  await expect(row(page, older).getByTestId('app-runs-run-step')).toHaveText('Last step: run hostname', { timeout: 15_000 });

  // The person is on the older run: its Stop has the focus, and the pointer is on its row.
  const stop = row(page, older).getByTestId('app-runs-run-stop');
  await stop.focus();
  await row(page, older).getByTestId('app-runs-run-task').hover();
  const before = await row(page, older).boundingBox();
  expect(before).not.toBeNull();

  // The newer run ends, from elsewhere, and a third starts: the newer stays in its place, saying it
  // stopped, and the third waits; nothing moves under the pointer, and the focus stays.
  await stopRun(page, newer);
  // The app's read of what waits (`waiting_get`) that has the third, listened for before it starts,
  // to be sure the third has been read and held back.
  const read = waitingAnswer(page, (w) => w.runs.some((r) => r['task'] === 'The third run'));
  const third = await startRun(page, plain, names[2] ?? '', 'The third run');
  await expect(row(page, newer).getByTestId('app-runs-run-pill')).toHaveText('Stopped', { timeout: 15_000 });
  await expect(page.getByTestId('app-runs-running-heading')).toHaveText('Working (2)', { timeout: 15_000 });
  await read;
  expect(await idsIn(page, 'running')).toEqual([newer, older]);
  expect(await idsIn(page, 'ended')).toEqual([]);
  expect(await row(page, older).boundingBox()).toEqual(before);
  await expect(stop).toBeFocused();
  await expect(page.getByTestId('app-runs-said')).toHaveText('');
  // Its summary waits for the Ended list: a line more would push the older run down.
  await expect(row(page, newer).getByTestId('app-runs-run-summary')).toHaveCount(0);

  // Off the lists: the stopped run goes to the ended, with its summary, the third comes in at the
  // top of its list, and is announced.
  await offTheLists(page);
  await expect.poll(() => idsIn(page, 'running'), { timeout: 15_000 }).toEqual([third, older]);
  expect(await idsIn(page, 'ended')).toEqual([newer]);
  await expect(row(page, newer).getByTestId('app-runs-run-summary')).toHaveText('Stopped by you');
  await expect(page.getByTestId('app-runs-said')).toHaveText(`A new run: The third run, on ${plain}.`);
  await expect(page.locator('main h1')).toBeFocused();
});

// Once the focused run's row has changed list while it was held,
// the person leaving the lists (a click elsewhere, a click into the form, Shift+Tab out) moves
// that row to its list, and the focus goes where the person sent it, not back to the row.
test('a focused run that ends while held moves once the person leaves the lists, and the focus goes where they sent it @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const page = await pageFor(browser);
  const plain = sshTarget();
  const names = [await providerFor(page, WORKS, ['1:/nonexistent/never']), await providerFor(page, WORKS, ['1:/nonexistent/never']), await providerFor(page, WORKS, ['1:/nonexistent/never'])];
  await onlyRunsOn(page, new Set([plain]), new Set(names));
  await page.goto(appUrl('runs'));
  await expect(page.getByTestId('app-runs-empty')).toBeVisible();

  /** Starts a run that thinks on after its first step, focuses its Stop, and stops it from
   * elsewhere: its row stays where it was, saying so, with the focus on its task. */
  const endWhileFocused = async (provider: string, task: string): Promise<string> => {
    const id = await startRun(page, plain, provider, task);
    await expect.poll(() => idsIn(page, 'running'), { timeout: 30_000 }).toContain(id);
    // Off the lists, so that a run that came in meanwhile has taken its place.
    await page.locator('main h1').focus();
    await expect.poll(async () => (await idsIn(page, 'running'))[0], { timeout: 15_000 }).toBe(id);
    await expect(row(page, id).getByTestId('app-runs-run-step')).toHaveText('Last step: run hostname', { timeout: 15_000 });
    await row(page, id).getByTestId('app-runs-run-stop').focus();
    await stopRun(page, id);
    await expect(row(page, id).getByTestId('app-runs-run-pill')).toHaveText('Stopped', { timeout: 15_000 });
    await expect(row(page, id).getByTestId('app-runs-run-task')).toBeFocused();
    expect(await idsIn(page, 'running')).toContain(id);
    return id;
  };

  // Shift+Tab out of the lists, from the first row's task: the form over them has the focus (its
  // last control, Start: More options shows once the person is in the form), and the run is in the ended list.
  const first = await endWhileFocused(names[0] ?? '', 'The first run');
  await page.keyboard.press('Shift+Tab');
  await expect.poll(() => idsIn(page, 'ended'), { timeout: 15_000 }).toEqual([first]);
  await expect(page.getByTestId('app-runs-new-start')).toBeFocused();
  await expect(page.getByTestId('app-runs-new-more-toggle')).toBeVisible();

  // A click on the page's heading: the focus stays there, and the page doesn't scroll.
  const second = await endWhileFocused(names[1] ?? '', 'The second run');
  await page.locator('main h1').click();
  await expect.poll(() => idsIn(page, 'ended'), { timeout: 15_000 }).toEqual([second, first]);
  const y = await page.evaluate(() => window.scrollY);
  await expect(page.locator('main h1')).toBeFocused();
  expect(await page.evaluate(() => window.scrollY)).toBe(y);

  // A click into the form's Task, and typing: the words are in the field, which keeps the focus.
  const third = await endWhileFocused(names[2] ?? '', 'The third run');
  const field = page.getByTestId('app-runs-new-task');
  await field.click();
  await page.keyboard.type('hello');
  await expect.poll(() => idsIn(page, 'ended'), { timeout: 15_000 }).toEqual([third, second, first]);
  await expect(field).toBeFocused();
  await expect(field).toHaveValue('hello');
});

test('the empty states: no runs yet, nothing that needs the person with the running count, and an empty Inbox @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as const) {
    const page = await pageFor(browser, theme);
    const plain = sshTarget();
    const name = await providerFor(page, WORKS, ['1:/nonexistent/never']);
    await onlyRunsOn(page, new Set([plain]), new Set([name]));

    // No runs yet: what a run is, under the form that starts one; the header's New task goes to it.
    await page.goto(appUrl('runs'));
    const empty = page.getByTestId('app-runs-empty');
    await expect(empty).toContainText('No runs yet');
    await expect(empty).toContainText('A run is an agent at work on a task you give it');
    await expect(page.getByTestId('app-runs-needs')).toHaveCount(0);
    await expect(page.getByTestId('app-runs-new-target')).toBeVisible();
    await axeOn(page, 'the runs view with no runs', theme, found);
    await expect(empty).toContainText('Start one above');
    await page.locator('main h1').focus();
    await page.getByTestId('app-runs-new-open').click();
    await expect.poll(() => page.evaluate(() => document.activeElement?.closest('#app-runs-new') !== null)).toBe(true);

    // One at work and none that needs the person: said calmly, with the running count.
    await startRun(page, plain, name, 'Watch the build log');
    await expect(page.getByTestId('app-runs-needs-empty')).toHaveText('Nothing is waiting for you. 1 run is working.', { timeout: 30_000 });
    await axeOn(page, 'the runs view with nothing that needs the person', theme, found);

    // An empty Inbox says so in one line, with where to look for what ran.
    await page.getByTestId('app-nav-inbox').click();
    const none = page.getByTestId('app-inbox-confirms-empty');
    await expect(none).toHaveText('Nothing is waiting for you.Go to RunsGo to Recordings');
    await expect(none.getByTestId('app-inbox-empty-runs')).toHaveAttribute('href', '/app/runs');
    await expect(none.getByTestId('app-inbox-empty-recordings')).toHaveAttribute('href', '/app/recordings');
    await axeOn(page, 'an empty inbox', theme, found);
  }
  expect(found).toEqual([]);
});

test('a run whose same step gets the same answer again and again says so, on home and in Runs; one whose answers differ does not @app', async ({ browser }) => {
  const page = await pageFor(browser);
  const target = sshTarget();
  // Both ask five times, then their model thinks on: one hears the same each time, one the time.
  const five = (command: string): Step[] => [...Array(5).fill(['shell', command]).flat(), 'done'] as Step[];
  const stuck = await providerFor(page, five('hostname'), ['5:/nonexistent/never']);
  const moving = await providerFor(page, five('date +%N'), ['5:/nonexistent/never']);
  await onlyRunsOn(page, new Set([target]), new Set([stuck, moving]));
  const ids = [await startRun(page, target, stuck, 'Find the host'), await startRun(page, target, moving, 'Read the clock')] as const;
  await page.goto(appUrl('runs'));
  await expect(row(page, ids[0]).getByTestId('app-runs-run-step')).toHaveText('Same step 5 times, nothing changed: run hostname', { timeout: 30_000 });
  // The other has taken its five steps too.
  await expect
    .poll(async () => ((await (await page.request.get(`${salsaUrl()}/api/v1/runs/${ids[1]}/events`)).json()) as { events: { kind: string }[] }).events.filter((e) => e.kind === 'result').length, { timeout: 30_000 })
    .toBe(5);
  await expect(row(page, ids[1]).getByTestId('app-runs-run-step')).toHaveText('Last step: run date +%N');
  await page.getByTestId('app-nav-home').click();
  await expect(page.getByTestId('app-home-run-still')).toHaveText(['Same step 5 times, nothing changed: run hostname']);
});
