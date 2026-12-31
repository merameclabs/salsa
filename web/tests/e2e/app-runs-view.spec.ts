// The runs view, on the --dev server with a Claude transcript replayed by
// checks/app/vendor.py: a person starts three runs on three targets from the runs view (one on a
// desktop tagged prod, whose act waits for a confirmation; one whose model thinks until the test
// ends; one that is done at once) and sees, in one view, the one that needs them listed first,
// then the one at work, then the ended one; the banner's Runs and the tab's title count it. A pause
// moves a run into the first list and the counts with it; from the view the person watches its
// desktop and takes over (the lease's controls), hands back, answers the confirmation, and stops
// the last run going, which says so where it is while the person is on the lists and moves to the
// ended list once they are off them. All of it again from the keyboard alone,
// confirming in place.
//
// The suite runs three times over on several workers against one server, all as --dev's person:
// every provider and target is the test's own, and the page sees only this test's runs, sessions,
// confirmations, targets and providers (`onlyRunsOn`), so that it can ask exact counts and orders.

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, panel, panelOpen, chooseTarget } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, leaseAs, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests, formProvider } from './app-runs-helpers.ts';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
test.afterEach(async ({ page }) => {
  // Stops what is still going (a test that failed part-way).
  await stopRunsOn(page, new Set(desktops.map((d) => d.target)));
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  desktops = [];
  vendors = [];
  providers = [];
});

/** A run's worth for each of `holds`: a fake vendor (`holds[k]` its held answers), its provider,
 * and a desktop (the first tagged prod). */
async function runsFor(page: Page, holds: string[][]): Promise<{ names: string[]; desks: Desktop[] }> {
  const names: string[] = [];
  const desks: Desktop[] = [];
  for (let k = 0; k < holds.length; k += 1) {
    const vendor = await startVendor(undefined, holds[k] ?? []);
    vendors.push(vendor);
    const name = providerName();
    providers.push(name);
    names.push(name);
    await setUpProvider(page, name, vendor);
    const desk = await desktopFor(env('SALSA_E2E_STATE'), [], k === 0 ? ['--tag', 'prod'] : []);
    desktops.push(desk);
    desks.push(desk);
  }
  await onlyRunsOn(page, new Set(desks.map((d) => d.target)), new Set(names));
  return { names, desks };
}

/** The run card of the run on `target`. */
function card(page: Page, target: string): Locator {
  return page.locator(`[data-testid="app-runs-run"][data-target="${target}"]`);
}

/** The banner's Runs badge, its link's name and the tab's title, as they should be. */
async function counts(page: Page, badge: string, name: string, title: string): Promise<void> {
  await expect(page.getByTestId('app-nav-runs-badge')).toHaveText(badge, { timeout: 15_000 });
  await expect(page.getByTestId('app-nav-runs')).toHaveAccessibleName(name);
  await expect(page).toHaveTitle(title);
}

/** Starts `task` on `target` with provider `name`, from the runs view's form. */
async function startFromView(page: Page, target: string, name: string, task: string): Promise<void> {
  const form = page.getByTestId('app-runs-new');
  await chooseTarget(form, 'app-runs-new-target', target);
  await formProvider(form, name);
  await form.getByTestId('app-runs-new-task').fill(task);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${target}.`);
  await expect(card(page, target)).toHaveCount(1);
}

/** Presses Tab until `target` has the focus, at most `most` times. */
async function tabTo(page: Page, target: Locator, most = 30, key = 'Tab'): Promise<void> {
  for (let k = 0; k < most; k += 1) {
    if (await target.evaluate((e) => e === document.activeElement).catch(() => false)) return;
    await page.keyboard.press(key);
  }
  await expect(target).toBeFocused();
}

test('a person starts three runs on three targets from the runs view, sees the one that needs them first, and opens it @app', async ({ page }) => {
  test.setTimeout(180_000);
  // The first waits for a confirmation; the second's model thinks until the test ends; the third
  // is done at once.
  const { names, desks } = await runsFor(page, [[], ['0:/nonexistent/never'], []]);
  const [held, working, quick] = desks.map((d) => d.target) as [string, string, string];

  await page.goto(appUrl());
  await page.getByTestId('app-nav-runs').click();
  await expect(page.locator('main h1')).toHaveText('Runs');
  await expect(page.getByTestId('app-runs-empty')).toContainText('No runs yet');
  await counts(page, '', 'Runs', 'Runs · Salsa');

  await startFromView(page, held, names[0] ?? '', 'Type salsa in the window');
  await startFromView(page, working, names[1] ?? '', 'Type salsa in the window');
  await startFromView(page, quick, names[2] ?? '', 'Type salsa in the window');

  // One view: the one that waits for the person first, then the one at work, then the ended one.
  const needs = page.getByTestId('app-runs-needs');
  const running = page.getByTestId('app-runs-running');
  const ended = page.getByTestId('app-runs-ended');
  await expect(needs.getByTestId('app-runs-run')).toHaveCount(1, { timeout: 30_000 });
  await expect(needs.locator(`[data-target="${held}"]`).getByTestId('app-runs-run-state')).toHaveText('It waits for you to confirm an action.');
  await expect(running.locator(`[data-target="${working}"]`).getByTestId('app-runs-run-state')).toHaveText('Working…', { timeout: 30_000 });
  await expect(ended.locator(`[data-target="${quick}"]`).getByTestId('app-runs-run-state')).toHaveText('Done.', { timeout: 30_000 });
  await expect(needs.getByTestId('app-runs-needs-heading')).toHaveText('Waiting for you (1)');
  await expect(running.getByTestId('app-runs-running-heading')).toHaveText('Working (1)');
  await expect(ended.getByTestId('app-runs-ended-heading')).toHaveText('Ended (1)');
  const order = await page.getByTestId('app-runs-run').evaluateAll((cards) => cards.map((c) => (c as HTMLElement).dataset['target']));
  expect(order).toEqual([held, working, quick]);
  await expect(card(page, held).getByTestId('app-runs-run-on')).toHaveText(`On ${held}`);
  await expect(card(page, held).getByTestId('app-runs-run-with')).toHaveText(`${names[0]} (claude-opus-5-5)`);
  // The banner and the title: one run needs the person (its confirmation, which the title counts once).
  await counts(page, '1', 'Runs 1 run needs you', '(1) Runs · Salsa');
  await expect(card(page, held).getByTestId('app-runs-run-watch')).toBeVisible();
  await expect(card(page, quick).getByTestId('app-runs-run-stop')).toHaveCount(0);
  await expect(card(page, quick).getByTestId('app-runs-run-watch')).toHaveCount(0);

  // A pause of the one at work, from elsewhere: it needs the person now, and is counted.
  const handle = (await card(page, working).getByTestId('app-runs-run-watch').getAttribute('href'))?.match(/sessions\/(sh-[0-9a-f]{24})/)?.[1] ?? '';
  expect(handle).not.toBe('');
  expect(await leaseAs(page, handle, 'pause')).toBe(200);
  await expect(needs.locator(`[data-target="${working}"]`).getByTestId('app-runs-run-state')).toHaveText('Paused: it waits for you to hand it back.', { timeout: 15_000 });
  await expect(page.getByTestId('app-runs-run').evaluateAll((cards) => cards.map((c) => (c as HTMLElement).dataset['target']))).resolves.toEqual([working, held, quick]);
  await expect(running.getByTestId('app-runs-running-empty')).toHaveText('No run is working.');
  await counts(page, '2', 'Runs 2 runs need you', '(2) Runs · Salsa');

  // Open it from the view: its session's tab, watching, with the lease's controls; take over.
  await card(page, working).getByTestId('app-runs-run-watch').click();
  const w = panel(page, `join.${handle}`);
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('Paused: no one is in control.', { timeout: 15_000 });
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await page.getByTestId('app-nav-runs').click();
  await expect(card(page, working).getByTestId('app-runs-run-state')).toHaveText('You have its desktop: it waits for you to hand it back.', { timeout: 15_000 });
  await counts(page, '2', 'Runs 2 runs need you', '(2) Runs · Salsa');
  // Hand back in its tab (the banner's Sessions): it is at work again.
  await page.getByTestId('app-nav-sessions').click();
  await expect(page.getByTestId(`app-tab-join.${handle}`)).toHaveAttribute('aria-selected', 'true');
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await page.getByTestId('app-nav-runs').click();
  await expect(running.locator(`[data-target="${working}"]`)).toHaveCount(1, { timeout: 15_000 });
  await counts(page, '1', 'Runs 1 run needs you', '(1) Runs · Salsa');

  // Answer the confirmation from the view: its own page, then the run goes on to its end.
  await card(page, held).getByTestId('app-runs-run-answer').click();
  await expect(page.locator('main h1')).toHaveText('Confirmation');
  await page.getByTestId('app-confirm-yes').click();
  await expect(page.getByTestId('app-confirm-state')).toContainText('Confirmed', { timeout: 15_000 });
  await page.getByTestId('app-nav-runs').click();
  await expect(ended.locator(`[data-target="${held}"]`).getByTestId('app-runs-run-state')).toHaveText('Done.', { timeout: 30_000 });
  await counts(page, '', 'Runs', 'Runs · Salsa');
  await expect(needs.getByTestId('app-runs-needs-empty')).toBeVisible();

  // Stop the last one going: it says so in its place, under the pointer, the focus on its task;
  // once the person is off the lists, it moves to the ended.
  // Stop asks first, in place: Cancel takes it back, and the run goes on.
  const stopIt = card(page, working).getByTestId('app-runs-run-stop');
  await expect(stopIt).toHaveText('Stop');
  await stopIt.click();
  await expect(stopIt).toHaveText('Stop the run');
  await expect(page.getByTestId('app-runs-status')).toHaveText('');
  await card(page, working).getByTestId('app-runs-run-stop-cancel').click();
  await expect(stopIt).toHaveText('Stop');
  await expect(card(page, working).getByTestId('app-runs-run-stop-cancel')).toHaveCount(0);
  await expect(running.locator(`[data-target="${working}"]`).getByTestId('app-runs-run-pill')).toHaveText('Working');
  // Pressed again, then Stop the run: it stops.
  await stopIt.click();
  await stopIt.click();
  await expect(page.getByTestId('app-runs-status')).toHaveText(`Stopped the run “Type salsa in the window” on ${working}.`);
  await expect(running.locator(`[data-target="${working}"]`).getByTestId('app-runs-run-state')).toHaveText('Stopped.');
  await expect(card(page, working).getByTestId('app-runs-run-task')).toBeFocused();
  await page.locator('main h1').hover();
  await page.locator('main h1').focus();
  await expect(ended.locator(`[data-target="${working}"]`).getByTestId('app-runs-run-state')).toHaveText('Stopped.');
  // All three ended, the last to end first, whenever each began.
  expect(await ended.getByTestId('app-runs-run').evaluateAll((cards) => cards.map((c) => (c as HTMLElement).dataset['target']))).toEqual([working, held, quick]);
  expect(vendorRequests(vendors[0] as Vendor).every((r) => r.key_ok)).toBe(true);
});

test('the runs view from the keyboard alone: two runs started, the one that needs the person reached first, answered, and the other stopped @app', async ({ page }) => {
  test.setTimeout(180_000);
  // The first waits for a confirmation; the second's model thinks until the test ends.
  const { names, desks } = await runsFor(page, [[], ['0:/nonexistent/never']]);
  const [held, working] = desks.map((d) => d.target) as [string, string];

  await page.goto(appUrl('runs'));
  await expect(page.locator('main h1')).toBeFocused();
  const form = page.getByTestId('app-runs-new');
  await expect(form.getByTestId('app-runs-new-target')).toBeVisible();

  // Start two runs: Tab to the target, typed and its option chosen by Enter, and (past Also on) to
  // the provider, chosen by typing its name, Tab to the task, Tab to Start.
  for (const [target, name] of [
    [working, names[1] ?? ''],
    [held, names[0] ?? ''],
  ] as const) {
    await tabTo(page, form.getByTestId('app-runs-new-target'));
    await page.keyboard.type(target);
    await expect(form.locator(`[data-testid="app-runs-new-target-option"][data-value="${target}"]`)).toBeVisible();
    await page.keyboard.press('Enter');
    await expect(form.getByTestId('app-runs-new-target')).toHaveValue(target);
    await expect(form.getByTestId('app-runs-new-target')).toBeFocused();
    // Then the task, then Start, then More options: Enter opens them, with Also on's field (the
    // other target), left empty, and the provider.
    await page.keyboard.press('Tab');
    await expect(form.getByTestId('app-runs-new-task')).toBeFocused();
    await page.keyboard.type('Type salsa in the window');
    await page.keyboard.press('Tab');
    await expect(form.getByTestId('app-runs-new-start')).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(form.getByTestId('app-runs-new-more-toggle')).toBeFocused();
    // They stay open for the second run.
    if ((await form.getByTestId('app-runs-new-more').getAttribute('open')) === null) await page.keyboard.press('Enter');
    await expect(form.getByTestId('app-runs-new-more')).toHaveAttribute('open', '');
    await page.keyboard.press('Tab');
    await expect(form.getByTestId('app-runs-new-also-field')).toBeFocused();
    await expect(form.getByTestId('app-runs-new-also-chosen-target')).toHaveCount(0);
    await page.keyboard.press('Tab');
    await expect(form.getByTestId('app-runs-new-provider')).toBeFocused();
    await page.keyboard.type(name);
    await expect(form.getByTestId('app-runs-new-provider')).toHaveValue(name);
    await form.getByTestId('app-runs-new-start').focus();
    await page.keyboard.press('Enter');
    await expect(form.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${target}.`);
  }
  await expect(page.getByTestId('app-runs-needs').getByTestId('app-runs-run')).toHaveCount(1, { timeout: 30_000 });

  // From the top of the page: the header's New task, then the form (the link to the run it
  // started, then its target), and past the form the Confirm of the run that needs the person, in place: the first control of the lists.
  await page.locator('main h1').focus();
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('app-runs-new-open')).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('app-runs-new-started')).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(page.getByTestId('app-runs-new-target')).toBeFocused();
  await page.evaluate(() => {
    const controls = [...document.querySelectorAll<HTMLElement>('#app-runs-new :is(input, select, textarea, button, summary, a[href])')].filter((e) => e.offsetParent !== null);
    controls.at(-1)?.focus();
  });
  await page.keyboard.press('Tab');
  const confirm = card(page, held).getByTestId('app-runs-run-confirm');
  await expect(confirm).toBeFocused();
  await expect(confirm).toHaveAccessibleName(new RegExp(`^Confirm: .+ on ${held}, for the run “.+”$`));
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('app-runs-status')).toHaveText(new RegExp(`^Confirmed: .+ on ${held}\\.$`));
  // The run goes on to its end where it is, the focus on its task, while the person is on the lists.
  await expect(card(page, held).getByTestId('app-runs-run-state')).toHaveText('Done.', { timeout: 30_000 });
  await expect(card(page, held).getByTestId('app-runs-run-task')).toBeFocused();
  await expect(page.getByTestId('app-runs-needs').locator(`[data-target="${held}"]`)).toHaveCount(1);
  // Ended counts it, and doesn't say beside its count that it has none ("Ended (1)", then
  // "No run has ended yet.").
  await expect(page.getByTestId('app-runs-ended-heading')).toHaveText('Ended (1)');
  await expect(page.getByTestId('app-runs-ended-empty')).toHaveCount(0);

  // Stop the one at work, by its Stop: it says so where it is, the focus on its task.
  const stop = card(page, working).getByTestId('app-runs-run-stop');
  await tabTo(page, stop);
  await expect(stop).toHaveAccessibleName(`Stop the run “Type salsa in the window” on ${working}`);
  // When a run ended is said to the second, and Ended is in that order: this one ends in a later one.
  const first = Date.parse((await card(page, held).getByTestId('app-runs-run-ended').getAttribute('datetime'))!);
  await expect.poll(() => Date.now()).toBeGreaterThanOrEqual(first + 1000);
  // Enter asks (the focus stays on it, Cancel after it), Enter again stops.
  await page.keyboard.press('Enter');
  await expect(stop).toHaveText('Stop the run');
  await expect(stop).toBeFocused();
  await expect(card(page, working).getByTestId('app-runs-run-stop-cancel')).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(card(page, working).getByTestId('app-runs-run-state')).toHaveText('Stopped.');
  await expect(card(page, working).getByTestId('app-runs-run-task')).toBeFocused();
  await expect(page.getByTestId('app-runs-running').locator(`[data-target="${working}"]`)).toHaveCount(1);

  // Off the lists, back to the header's New task: both move to the ended, the last to end first.
  await tabTo(page, page.getByTestId('app-runs-new-open'), 30, 'Shift+Tab');
  await expect
    .poll(() => page.getByTestId('app-runs-ended').getByTestId('app-runs-run').evaluateAll((cards) => cards.map((c) => (c as HTMLElement).dataset['target'])), { timeout: 15_000 })
    .toEqual([working, held]);
  // Nothing at work: said once, by At work's own line (Need you said it too).
  await expect(page.getByTestId('app-runs-needs-empty')).toHaveText('Nothing is waiting for you.');
  await expect(page.getByTestId('app-runs-running-empty')).toHaveText('No run is working.');
});
