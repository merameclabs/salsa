// Home's agents: from home alone a person gives an agent a task on a target (its tile's
// Give a task chooses it in the task box), sees the run in "Running now", and confirms its held act
// in "Needs you", in place; axe finds nothing on home at each of those states, in either theme. On
// the --dev server with a transcript replayed by checks/app/vendor.py, on a desktop tagged
// prod (the act waits for a confirmation); the vendor's first answer is held until the test has seen
// the run at work. The page sees only this test's runs, sessions, confirmations, targets and
// providers (`onlyRunsOn`): the suite runs three times over on several workers against one server.
//
// And on the login server, what a new person's home says: carol has no targets (an administrator
// gives them), frank is an admin with none (Add a connection), and alice has targets but no LLM
// provider (an admin sets one up): Give a task, though no run can start, takes the focus to that
// sentence. On the --dev server, Give a task on a target the chosen skill doesn't work on chooses
// no skill, and says so; and a provider set up or removed meanwhile is seen at Give a task and when
// the person comes back to the tab.

import { randomBytes } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appSignedIn, appUrl, axeViolations, themed, withTheme, chooseTarget } from './app-helpers.ts';
import { type Desktop, desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

let desk: Desktop | null = null;
let vendor: Vendor | null = null;
let release: string | null = null;

test.afterEach(async () => {
  await desk?.done();
  vendor?.stop();
  if (release !== null) rmSync(path.dirname(release), { recursive: true, force: true });
  desk = null;
  vendor = null;
  release = null;
});

/** axe on `page` in each theme, the page reloaded into it (an init script of its own: the last
 * added runs last, so it overrides `themed`'s). */
async function axeBoth(page: Page, what: string, found: string[], ready: () => Promise<void>): Promise<void> {
  for (const theme of ['light', 'dark'] as const satisfies readonly Theme[]) {
    await withTheme(page, theme);
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await ready();
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}): ${v}`);
  }
}

test('from home alone, a person gives an agent a task on a target, sees it running, and confirms its held act there @app', async ({ browser }) => {
  test.setTimeout(180_000);
  // The vendor's first answer waits for `release`: until then the run is at work.
  release = path.join(mkdtempSync(path.join(tmpdir(), 'salsa-e2e-home-')), 'release');
  vendor = await startVendor(undefined, [`0:${release}`]);
  const page = await themed(browser, 'light');
  const name = providerName();
  const found: string[] = [];
  try {
    await setUpProvider(page, name, vendor);
    desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
    const target = desk.target;
    await onlyRunsOn(page, new Set([target]), new Set([name]));

    await page.goto(appUrl());
    const box = page.getByTestId('app-runs-new');
    await expect(box.getByRole('heading', { name: 'What should an agent do?' })).toBeVisible();
    // Nothing needs them, runs or has ended: home says none of that, only the task box and the targets.
    await expect(box.getByTestId('app-runs-new-task')).toBeVisible();
    await expect(page.getByTestId('app-home-needs-empty')).toHaveCount(0);
    await expect(page.getByTestId('app-home-at-work')).toHaveCount(0);
    // The one provider is the one a run uses: nothing to choose.
    await expect(box.getByTestId('app-runs-new-task')).toBeVisible();
    await expect(box.getByTestId('app-runs-new-provider')).toHaveCount(0);
    await axeBoth(page, 'home, no run', found, () => expect(box.getByTestId('app-runs-new-task')).toBeVisible());

    // Its tile: the kind's icon, the name and kind, and Give a task, which chooses it in the task
    // box and puts the focus in the task.
    const tile = page.getByTestId(`salsa-target-${target}`);
    await expect(tile).toContainText(target);
    await expect(tile.locator('svg')).toBeVisible();
    const give = page.getByTestId(`salsa-task-${target}`);
    await expect(give).toHaveAccessibleName(`Give a task on ${target}`);
    await give.click();
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(target);
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    await page.keyboard.type('Type salsa in the window');
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${target}.`);
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue('');
    // The words are a link to the run's agent panel; the focus stays on Start, for
    // another task.
    const started = box.getByRole('link', { name: `Started a run on ${target}`, exact: true });
    await expect(started).toHaveAttribute('href', new RegExp(`^/app/targets/${target}\\?focus=agent&run=ru-[0-9a-f]{24}$`));
    await expect(box.getByTestId('app-runs-new-start')).toBeFocused();

    // Running now: the run, a link to its steps.
    const now = page.getByTestId('app-home-at-work');
    const needs = page.getByTestId('app-home-now');
    const run = now.locator(`[data-testid="app-home-run"][data-target="${target}"]`);
    await expect(run).toHaveCount(1, { timeout: 15_000 });
    const link = run.getByTestId('app-home-run-link');
    await expect(link).toHaveText('Type salsa in the window');
    await expect(link).toHaveAttribute('href', new RegExp(`/app/targets/${target}\\?focus=agent&run=ru-`));
    // The run Start's link opens is this one.
    await expect(started).toHaveAttribute('href', (await link.getAttribute('href')) ?? '');
    await expect(page.getByTestId('app-home-needs-empty')).toHaveText('Nothing is waiting for you.');
    await axeBoth(page, 'home, a run at work', found, () => expect(run).toHaveCount(1));

    // The model acts while the person writes another task: the box stays where it is, and the
    // navigation counts what waits.
    const task = box.getByTestId('app-runs-new-task');
    await task.fill('Then print it');
    const at = await task.boundingBox();
    writeFileSync(release, '');
    await expect(page.getByTestId('app-nav-runs-badge')).toHaveText('1', { timeout: 30_000 });
    const card = needs.getByTestId('app-runs-run');
    await expect(card).toHaveCount(0);
    expect(await task.boundingBox()).toEqual(at);
    // Done writing: its click on a prod desktop waits for the person first on the page, above the
    // box, as Runs has it.
    await task.fill('');
    await expect(card).toHaveCount(1, { timeout: 15_000 });
    await expect(card.getByTestId('app-runs-run-task')).toHaveText('Type salsa in the window');
    await expect(card.getByTestId('app-runs-run-held-what')).toContainText(target);
    await expect(card.getByTestId('app-runs-run-expires')).toHaveText(/^Expires in /);
    await expect(needs).toBeInViewport({ ratio: 1 });
    expect((await needs.boundingBox())!.y).toBeLessThan((await box.boundingBox())!.y);
    await expect(run).toHaveCount(0);
    await expect(page.getByTestId('app-home-see-runs')).toHaveAttribute('href', '/app/runs');
    await expect(page.getByTestId('app-home-see-inbox')).toHaveAttribute('href', '/app/inbox');
    await axeBoth(page, 'home, a confirmation', found, () => expect(card).toHaveCount(1, { timeout: 15_000 }));

    // Confirmed in place: the row stays while the person is on it, the focus on its task, and the
    // run goes on to its end; off it, the row goes.
    const yes = card.getByTestId('app-runs-run-confirm');
    await expect(yes).toHaveAccessibleName(/^Confirm: .+, for the run “Type salsa in the window”$/);
    await yes.click();
    await expect(page.getByTestId('app-home-now-status')).toContainText('Confirmed');
    await expect(card.getByTestId('app-runs-run-task')).toBeFocused();
    await expect(card.getByTestId('app-runs-run-pill')).toHaveText('Done', { timeout: 30_000 });
    await page.locator('main h1').focus();
    await page.locator('main h1').hover();
    await expect(card).toHaveCount(0, { timeout: 15_000 });
    await expect(page.getByTestId('app-home-needs-empty')).toHaveText('Nothing is waiting for you.');
    await expect(run).toHaveCount(0);
    await expect(now.getByTestId('app-home-running')).toHaveCount(0);
  } finally {
    if (desk !== null) await stopRunsOn(page, new Set([desk.target]));
    await removeProvider(page, name);
    await page.context().close();
  }
  expect(found).toEqual([]);
});

test('a person with no targets is told an administrator gives them, with no task box @app', async ({ browser }) => {
  const carol = await appSignedIn(browser, 'carol@example.test');
  await expect(carol.getByTestId('salsa-targets-empty')).toHaveText('You have no targets yet. Ask an admin to give you access.');
  await expect(carol.getByTestId('app-runs-new')).toHaveCount(0);
  await expect(carol.getByTestId('app-home-now')).toHaveCount(0);
  await expect(carol.getByTestId('app-home-at-work')).toHaveCount(0);
  await expect(carol.getByTestId('app-home-add-target')).toHaveCount(0);
  await carol.context().close();
});

test('an admin with no targets is told to add a connection, and can @app', async ({ browser }) => {
  const frank = await appSignedIn(browser, 'frank@example.test');
  await expect(frank.getByTestId('salsa-targets-empty')).toHaveText('No targets yet. Add a connection, then give people a role that opens it.');
  await expect(frank.getByTestId('app-runs-new')).toHaveCount(0);
  const add = frank.getByTestId('app-home-add-target');
  await expect(add).toHaveText('Add a connection');
  await add.click();
  await expect(frank).toHaveURL(appUrl('admin/targets/new', loginUrl()));
  await expect(frank.locator('main h1')).toBeVisible();
  await frank.context().close();
});

test('a person with targets and no LLM provider is told who sets one up @app', async ({ browser }) => {
  const alice = await appSignedIn(browser, 'alice@example.test');
  await expect(alice.getByTestId('salsa-target-dev-ssh')).toBeVisible();
  const box = alice.getByTestId('app-runs-new');
  await expect(box.getByRole('heading', { name: 'What should an agent do?' })).toBeVisible();
  await expect(box.getByTestId('app-runs-new-no-provider')).toHaveText('No model provider is set up for you yet. Ask an admin to set one up.');
  await expect(box.getByTestId('app-runs-new-add-provider')).toHaveCount(0);
  await expect(box.getByTestId('app-runs-new-task')).toHaveCount(0);
  // Give a task, though no run can start: the sentence that says why takes the focus, in view.
  const give = alice.getByTestId('salsa-task-dev-ssh');
  await give.click();
  const why = box.getByTestId('app-runs-new-no-provider');
  await expect(why).toBeFocused();
  await expect(why).toBeInViewport();
  await expect(why).toHaveText('To give a task on dev-ssh, an admin has to set up a model provider first.');
  await alice.context().close();
});

test('Give a task on a target the chosen skill does not work on chooses no skill, and says so @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const on = sshTargetFor(state, [], 'home-skill-on');
  const off = sshTargetFor(state, [], 'home-skill-off');
  vendor = await startVendor(['say', 'Done.', 'done']);
  const provider = providerName();
  const skill = `e2e-home-${randomBytes(4).toString('hex')}`;
  try {
    await setUpProvider(page, provider, vendor);
    await onlyRunsOn(page, new Set([on.target, off.target]), new Set([provider]));
    const r = await page.request.put(`${salsaUrl()}/api/v1/skills/${skill}`, {
      headers: { 'if-none-match': '*', 'sec-fetch-site': 'same-origin' },
      data: { description: `Check ${skill}`, instructions: 'Look, then say.', inputs: [], targets: [on.target] },
    });
    expect(r.status(), await r.text()).toBe(201);

    await page.goto(appUrl());
    const box = page.getByTestId('app-runs-new');
    await box.getByTestId('app-runs-new-skill').selectOption(skill);
    // On a target it works on, it stays chosen, with nothing said.
    await page.getByTestId(`salsa-task-${on.target}`).click();
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(on.target);
    await expect(box.getByTestId('app-runs-new-skill')).toHaveValue(skill);
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    await expect(box.getByTestId('app-runs-new-status')).toHaveText('');
    // On one it doesn't: no skill, and the status says why.
    await page.getByTestId(`salsa-task-${off.target}`).click();
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(off.target);
    await expect(box.getByTestId('app-runs-new-skill')).toHaveValue('');
    await expect(box.getByTestId('app-runs-new-status')).toHaveText(`The skill ${skill} doesn’t work on ${off.target}, so no skill is chosen: say the task in your words.`);
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    // Chosen again, what was said about it unchosen goes.
    await box.getByTestId('app-runs-new-skill').selectOption(skill);
    await expect(box.getByTestId('app-runs-new-skill')).toHaveValue(skill);
    await expect(box.getByTestId('app-runs-new-status')).toHaveText('');
  } finally {
    await page.request.delete(`${salsaUrl()}/api/v1/skills/${skill}`, { headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' } });
    await removeProvider(page, provider);
    on.done();
    off.done();
  }
});

test('home sees a provider set up or removed in another tab, at Give a task and when the person comes back @app', async ({ page }) => {
  test.setTimeout(120_000);
  const on = sshTargetFor(env('SALSA_E2E_STATE'), [], 'home-provider');
  // A second target, so that the box has none chosen by itself.
  const beside = sshTargetFor(env('SALSA_E2E_STATE'), [], 'home-beside');
  vendor = await startVendor(['say', 'Done.', 'done']);
  const provider = providerName();
  const other = providerName();
  const box = page.getByTestId('app-runs-new');
  const why = box.getByTestId('app-runs-new-no-provider');
  /** The person comes back to this tab from another. */
  const back = () => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  try {
    // The page sees only this test's provider, not set up yet: the admin is told to add one.
    await onlyRunsOn(page, new Set([on.target, beside.target]), new Set([provider, other]));
    await page.goto(appUrl());
    await expect(why).toBeVisible();
    const add = box.getByTestId('app-runs-new-add-provider');
    await expect(add).toBeVisible();
    // Set up while the focus is on Set up a provider: back in this tab, the form that
    // replaces the sentence takes the focus, at Target, as no target is chosen.
    await add.focus();
    await setUpProvider(page, provider, vendor);
    await back();
    await expect(box.getByTestId('app-runs-new-target')).toBeFocused();
    await expect(why).toHaveCount(0);
    await removeProvider(page, provider);
    await back();
    await expect(why).toBeFocused();
    // Give a task with none: why keeps the focus. Set up, back in this tab: the target it gave is
    // chosen, and the focus is in Task.
    await page.getByTestId(`salsa-task-${on.target}`).click();
    await expect(why).toBeFocused();
    await setUpProvider(page, provider, vendor);
    await back();
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(on.target);
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    await removeProvider(page, provider);
    await back();
    await expect(why).toBeFocused();
    // Set up meanwhile (another tab): Give a task reads the providers again, and the task box is there.
    await setUpProvider(page, provider, vendor);
    await page.getByTestId(`salsa-task-${on.target}`).click();
    await expect(box.getByTestId('app-runs-new-target')).toHaveValue(on.target);
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    await expect(why).toHaveCount(0);
    // Removed meanwhile: back in this tab, the form goes, and the focus that was in it goes to why.
    await removeProvider(page, provider);
    await back();
    await expect(why).toBeVisible();
    await expect(why).toBeFocused();
    await expect(box.getByTestId('app-runs-new-task')).toHaveCount(0);
    // Set up again: back in this tab, the form is there, the focus in its Task.
    await setUpProvider(page, provider, vendor);
    await back();
    await expect(box.getByTestId('app-runs-new-task')).toBeVisible();
    await expect(why).toHaveCount(0);
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    // Swapped for another while the form shows it: Start is refused, says why, and the form reads
    // the providers again, so the next Start uses the one there is now.
    await removeProvider(page, provider);
    await setUpProvider(page, other, vendor);
    await chooseTarget(box, 'app-runs-new-target', on.target);
    await box.getByTestId('app-runs-new-task').fill('Say done.');
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    await expect(box.getByTestId('app-runs-new-task-error')).toContainText(`no provider ${provider} that you may use`);
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${on.target}.`);
    // A task over the server's limit is refused where it is typed, naming the limit, and kept.
    const long = 'x'.repeat(20_000);
    await box.getByTestId('app-runs-new-task').fill(long);
    await box.getByTestId('app-runs-new-start').click();
    await expect(box.getByTestId('app-runs-new-task-error')).toHaveText('This has 20,000 characters: the agent takes at most 4,000. Shorten it.');
    await expect(box.getByTestId('app-runs-new-task')).toBeFocused();
    await expect(box.getByTestId('app-runs-new-task')).toHaveValue(long);
  } finally {
    await stopRunsOn(page, new Set([on.target]));
    await removeProvider(page, provider);
    await removeProvider(page, other);
    on.done();
    beside.done();
  }
});
