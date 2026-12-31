// With a swarm of agents the Ended list would push the New
// task form a long history down, so the runs view shows its ten newest ended runs, its heading
// counting them all, and a button under them shows the rest. From the keyboard: the button is the
// next stop after the tenth run's controls, and pressing it puts the focus on the first run it
// added, whose controls come next.
//
// One real run ends on the --dev server, with checks/app/vendor.py's transcript; the page's reads of
// the runs then answer with thirty copies of it (each its own id and task, newest first), since
// thirty real runs would take minutes and say nothing more about the list. The page sees only this
// test's target and provider (`onlyRunsOn`): the suite runs on several workers against one server.
//
// The server reads a person's runs a page at a time, as far back as there are runs.
// What waits (`waiting_get`) has the newest 50 ended and the cursor of the rest; past them, Show
// older runs reads `run_list`'s next page, and the next, to the first. The second test answers the
// page's reads with runs of its own (110 ended, in pages of 50), since 110 real runs would take
// minutes and say nothing more about the list.

import { type Page, expect, test } from '@playwright/test';

import { appUrl, chooseTarget } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { changeWaiting } from './helpers.ts';
import { type Vendor, answerItems, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';

let desktop: Desktop | null = null;
let vendor: Vendor | null = null;
let provider: string | null = null;
test.afterEach(async ({ page }) => {
  if (desktop !== null) {
    await stopRunsOn(page, new Set([desktop.target]));
    await desktop.done();
  }
  vendor?.stop();
  if (provider !== null) await removeProvider(page, provider);
  desktop = null;
  vendor = null;
  provider = null;
});

/** Answers the page's reads of the runs with the runs on `target`, or, once `many.count` is set,
 * with that many copies of its one ended run, newest first. */
async function copiesOf(page: Page, target: string, many: { count: number }): Promise<void> {
  const copies = (items: Record<string, unknown>[]) => {
    const mine = items.filter((r) => r['target'] === target);
    const run = mine[0];
    if (many.count === 0 || run === undefined) return mine;
    return Array.from({ length: many.count }, (_, k) => ({ ...run, id: `${String(run['id'])}-${k + 1}`, task: `Ended task ${k + 1}` }));
  };
  await answerItems(page, '/api/v1/runs', copies);
  // The app's one poller reads them (`waiting_get`).
  await changeWaiting(page, 'runs', copies);
}

test('with thirty ended runs, the runs view shows the newest ten, counts thirty, and shows the rest from the keyboard @app', async ({ page }) => {
  test.setTimeout(120_000);
  vendor = await startVendor();
  provider = providerName();
  await setUpProvider(page, provider, vendor);
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const target = desktop.target;
  await onlyRunsOn(page, new Set([target]), new Set([provider]));
  const many = { count: 0 };
  await copiesOf(page, target, many);

  // One run, done at once: under ten ended runs, no button.
  await page.goto(appUrl('runs'));
  await expect(page.locator('main h1')).toHaveText('Runs');
  const form = page.getByTestId('app-runs-new');
  await chooseTarget(form, 'app-runs-new-target', target);
  // The page sees one provider, this test's, so the form asks for none.
  await expect(form.getByTestId('app-runs-new-provider')).toHaveCount(0);
  await form.getByTestId('app-runs-new-task').fill('Type salsa in the window');
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${target}.`);
  const ended = page.getByTestId('app-runs-ended');
  await expect(ended.getByTestId('app-runs-run-state')).toHaveText(['Done.'], { timeout: 30_000 });
  await expect(ended.getByTestId('app-runs-ended-heading')).toHaveText('Ended (1)');
  await expect(ended.getByTestId('app-runs-ended-more')).toHaveCount(0);

  // Thirty: the newest ten, the heading's whole count, and the rest a button away.
  many.count = 30;
  await page.reload();
  await expect(ended.getByTestId('app-runs-ended-heading')).toHaveText('Ended (30)', { timeout: 15_000 });
  const tasks = ended.getByTestId('app-runs-run-task');
  await expect(tasks).toHaveText(Array.from({ length: 10 }, (_, k) => `Ended task ${k + 1}`));
  const more = ended.getByTestId('app-runs-ended-more');
  await expect(more).toHaveText('Show 20 older runs');

  // From the keyboard: the tenth run's Steps, then the button; Enter shows the rest, and the focus
  // is on the first of them, whose Steps come next.
  const runs = ended.getByTestId('app-runs-run');
  await runs.nth(9).getByTestId('app-runs-run-open').focus();
  await page.keyboard.press('Tab');
  await expect(runs.nth(9).getByTestId('app-runs-run-more')).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(more).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(tasks).toHaveText(Array.from({ length: 30 }, (_, k) => `Ended task ${k + 1}`));
  await expect(more).toHaveCount(0);
  await expect(tasks.nth(10)).toBeFocused();
  await expect(ended.getByTestId('app-runs-ended-heading')).toHaveText('Ended (30)');
  await page.keyboard.press('Tab');
  await expect(runs.nth(10).getByTestId('app-runs-run-open')).toBeFocused();
  // The form is still under the lists.
  await expect(form).toBeVisible();
});

/** An ended run as the API has it: the `n`th, newest first. */
function endedRun(n: number): Record<string, unknown> {
  return {
    id: `ru-older-${String(n).padStart(4, '0')}`,
    task: `Older task ${n}`,
    target: 'dev-ssh',
    kind: 'terminal',
    provider: 'claude',
    model: 'claude-opus-5-5',
    targets: ['dev-ssh'],
    state: 'done',
    session: null,
    sessions: [],
    waiting: null,
    lapsed: null,
    wait: null,
    tokens: 100,
    budget: 1000,
    skill: null,
    created_at: new Date(Date.UTC(2026, 0, 1) - n * 60_000).toISOString().replace('.000', ''),
    ended_at: new Date(Date.UTC(2026, 0, 1) - n * 60_000 + 30_000).toISOString().replace('.000', ''),
    since: null,
    step: null,
    answer: null,
    summary: `Did task ${n}.`,
    ended_reason: null,
  };
}

test('a cursor of older runs that the server refuses, as after an update, has the list read again, with no error @app', async ({ page }) => {
  await page.route(
    (u) => u.pathname === '/api/v1/me/waiting',
    async (route) => {
      if (new URL(route.request().url()).searchParams.has('after')) await new Promise((r) => setTimeout(r, 300));
      return route.fulfill({ json: { version: 'older-runs-0002', approvals: [], sessions: [], runs: runsFrom(1, 50), ended_cursor: 'from-before' } }).catch(() => {});
    },
  );
  await page.route(
    (u) => u.pathname === '/api/v1/runs',
    async (route) => {
      const query = new URL(route.request().url()).searchParams;
      if (query.get('cursor') !== 'from-before') return route.fulfill({ json: { items: query.get('ended') === 'true' ? runsFrom(1, 60) : [], next_cursor: null } });
      const errors = [{ in: 'query', name: 'cursor', detail: 'belongs to another query' }];
      return route.fulfill({ status: 400, contentType: 'application/problem+json', json: { type: 'about:blank', title: 'Bad Request', status: 400, code: 'invalid_request', detail: 'cursor belongs to another query', retryable: false, errors } });
    },
  );
  await page.goto(appUrl('runs'));
  const ended = page.getByTestId('app-runs-ended');
  await ended.getByTestId('app-runs-ended-more').click({ timeout: 15_000 });
  await ended.getByTestId('app-runs-ended-older').click();
  await expect(ended.getByTestId('app-runs-run-task')).toHaveCount(60);
  await expect(ended.getByTestId('app-runs-run-task').nth(50)).toHaveText('Older task 51');
  await expect(ended.getByTestId('app-runs-run-task').nth(50)).toBeFocused();
  await expect(page.getByTestId('app-runs-status')).toHaveText('');
});

const runsFrom = (from: number, count: number) => Array.from({ length: count }, (_, k) => endedRun(from + k));

test('past the newest fifty ended runs, the runs view reads the older ones a page at a time, back to the first @app', async ({ page }) => {
  // What waits: no confirmation, no agent's session, and the newest 50 ended runs, with the cursor
  // of the rest. The pages after it: 50 more, then the last 10.
  await page.route(
    (u) => u.pathname === '/api/v1/me/waiting',
    async (route) => {
      if (new URL(route.request().url()).searchParams.has('after')) await new Promise((r) => setTimeout(r, 300));
      return route.fulfill({ json: { version: 'older-runs-0001', approvals: [], sessions: [], runs: runsFrom(1, 50), ended_cursor: 'page-2' } }).catch(() => {});
    },
  );
  const asked: string[] = [];
  await page.route(
    (u) => u.pathname === '/api/v1/runs',
    async (route) => {
      if (route.request().method() !== 'GET') return route.continue();
      const query = new URL(route.request().url()).searchParams;
      if (query.has('cursor')) asked.push(query.toString());
      const pages: Record<string, { items: Record<string, unknown>[]; next_cursor: string | null }> = {
        'page-2': { items: runsFrom(51, 50), next_cursor: 'page-3' },
        'page-3': { items: runsFrom(101, 10), next_cursor: null },
      };
      const answer = pages[query.get('cursor') ?? ''];
      if (query.get('ended') !== 'true' || answer === undefined) return route.fulfill({ json: { items: [], next_cursor: null } });
      return route.fulfill({ json: answer });
    },
  );
  await page.goto(appUrl('runs'));
  const ended = page.getByTestId('app-runs-ended');
  const tasks = ended.getByTestId('app-runs-run-task');
  // The newest ten; the heading says there are more than the fifty read.
  await expect(ended.getByTestId('app-runs-ended-heading')).toHaveText('Ended (50+)', { timeout: 15_000 });
  await expect(tasks).toHaveCount(10);
  await expect(ended.getByTestId('app-runs-ended-older')).toHaveCount(0);
  await ended.getByTestId('app-runs-ended-more').click();
  await expect(tasks).toHaveCount(50);
  // Then the server's next page, from the keyboard: the focus on the first run it added.
  const older = ended.getByTestId('app-runs-ended-older');
  await expect(older).toHaveText('Show older runs');
  await older.focus();
  await page.keyboard.press('Enter');
  await expect(tasks).toHaveCount(100);
  await expect(tasks.nth(50)).toHaveText('Older task 51');
  await expect(tasks.nth(50)).toBeFocused();
  await expect(ended.getByTestId('app-runs-ended-heading')).toHaveText('Ended (100+)');
  // The last page: every run, oldest last, and no more to read.
  await older.click();
  await expect(tasks).toHaveCount(110);
  await expect(tasks.last()).toHaveText('Older task 110');
  await expect(ended.getByTestId('app-runs-ended-heading')).toHaveText('Ended (110)');
  await expect(older).toHaveCount(0);
  expect(asked).toEqual(['ended=true&cursor=page-2', 'ended=true&cursor=page-3']);
});
