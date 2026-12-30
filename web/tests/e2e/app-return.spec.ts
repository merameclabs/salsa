// The return (VISION.md): a person comes back to ten runs that went on without them, on the --dev
// server with the fake provider. Seven did what they were asked, one failed, one waits for a yes,
// and one says it is done though its last change failed. Home shows those three with nothing
// pressed, and says nothing of the seven, though a search of theirs found nothing (which exits with
// another code than 0). The change that failed is a link to its moment in the recording, where it
// stands out among the run's steps: one press from home. The test's annotations have the times.
//
// The targets, the providers and the runs are the test's own, and the page sees only them.

import { type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { recordingState } from './app-recordings-helpers.ts';
import { type Step, type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

let vendors: Vendor[] = [];
let providers: string[] = [];
let targets: SshTarget[] = [];
test.afterEach(async ({ page }) => {
  await stopRunsOn(page, new Set(targets.map((x) => x.target)));
  for (const p of providers) await removeProvider(page, p);
  for (const v of vendors) v.stop();
  for (const x of targets) x.done();
  vendors = [];
  providers = [];
  targets = [];
});

interface Item {
  readonly id: string;
  readonly state: string;
  readonly sessions: readonly { readonly recording: string }[];
}

/** Starts a run of `task` on `target`, whose model takes `steps`: its id. */
async function start(page: Page, target: string, names: Set<string>, task: string, steps: readonly Step[]): Promise<string> {
  const vendor = await startVendor(steps);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  names.add(provider);
  await setUpProvider(page, provider, vendor);
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider, task } });
  expect(r.status(), await r.text()).toBe(201);
  return ((await r.json()) as Item).id;
}

/** Run `id` once it is in `state`. */
async function until(page: Page, id: string, state: string): Promise<Item> {
  let run: Item | undefined;
  await expect
    .poll(
      async () => {
        const got = await page.request.get(`${salsaUrl()}/api/v1/runs`);
        run = ((await got.json()) as { items: Item[] }).items.find((x) => x.id === id);
        return run?.state;
      },
      { timeout: 60_000 },
    )
    .toBe(state);
  return run!;
}

test('back to ten runs, a person sees at once what needs them, and in one press the moment a run that says it is done went wrong @app', async ({ page }) => {
  test.setTimeout(240_000);
  const free = sshTargetFor(env('SALSA_E2E_STATE'), [], 'return');
  const prod = sshTargetFor(env('SALSA_E2E_STATE'), ['--tag', 'prod'], 'return-prod');
  targets.push(free, prod);
  const names = new Set<string>();
  await onlyRunsOn(page, new Set([free.target, prod.target]), names);

  const done: string[] = [];
  const well = async (n: number) => {
    done.push(await start(page, free.target, names, `Check the disk of shop ${n}`, ['say', 'I look.', 'shell', 'df -h /', 'say', 'I look for errors.', 'shell', 'grep -c error /dev/null', 'say', `Shop ${n} has room.`, 'done']));
  };
  for (const n of [1, 2, 3, 4]) await well(n);
  const wrong = await start(page, free.target, names, 'Put the new prices live', [
    'say', 'I look at the prices.', 'shell', 'echo 12 prices',
    'say', 'I put them live.', 'shell', 'echo "publish: no space left on device" >&2; exit 28',
    'say', 'I check the shop.', 'shell', 'echo shop is up',
    'say', 'The new prices are live.', 'done',
  ]);
  const failed = await start(page, free.target, names, 'Rotate the logs', ['answer', 400, JSON.stringify({ type: 'error', error: { type: 'invalid_request_error', message: 'No credit left.' } })]);
  const held = await start(page, prod.target, names, 'Restart the queue', ['say', 'I restart it.', 'shell', 'echo restarted', 'say', 'Restarted.', 'done']);
  for (const n of [5, 6, 7]) await well(n);
  for (const id of done) await until(page, id, 'done');
  const { sessions } = await until(page, wrong, 'done');
  await until(page, failed, 'failed');
  await until(page, held, 'waiting');
  await recordingState(page, sessions[0]!.recording, 'complete');

  // Home, with nothing pressed: the one that waits, with its answer, and the one that failed.
  let from = Date.now();
  const note = (what: string) => test.info().annotations.push({ type: 'return', description: `${what}: ${Date.now() - from} ms` });
  await page.goto(appUrl());
  const needs = page.getByTestId('app-home-needs').getByTestId('app-runs-run');
  await expect(needs).toHaveCount(1);
  await expect(needs).toHaveAttribute('data-run', held);
  await expect(needs.getByTestId('app-runs-run-confirm')).toBeInViewport();
  const unfinished = page.getByTestId('app-home-unfinished-list').getByTestId('app-runs-run');
  await expect(unfinished).toHaveCount(2);
  await expect(unfinished.and(page.locator(`[data-run="${failed}"]`))).toBeVisible();
  const change = unfinished.and(page.locator(`[data-run="${wrong}"]`)).getByTestId('app-runs-run-failed-step');
  await expect(change).toHaveText('Its last change failed: run echo "publish: no space left on device" >&2; exit 28');
  // Unfinished there as on Runs and in its panel, and no green Done.
  await expect(unfinished.and(page.locator(`[data-run="${wrong}"]`)).getByTestId('app-runs-run-pill')).toHaveText('Unfinished');
  note('home says what needs them, what failed and which done one went wrong');

  // Runs has the same of it, and of no other.
  await page.getByTestId('app-home-see-runs').click();
  await expect(page.getByTestId('app-runs-run-failed-step')).toHaveCount(1);
  await page.goBack();

  // One press from home: that moment, in the recording and among the steps.
  from = Date.now();
  await change.click();
  await expect(page).toHaveURL(new RegExp(`recordings/${sessions[0]!.recording}\\?.*at=\\d+`));
  const bad = page.getByTestId('app-recording-run').getByTestId('salsa-agent-step-result').filter({ hasText: 'Failed:' });
  await expect(bad).toHaveCount(1, { timeout: 30_000 });
  await expect(bad).toContainText('publish: no space left on device');
  await expect(page.getByTestId('app-player-toggle')).toBeEnabled({ timeout: 30_000 });
  note('one press later, the moment is shown');
});
