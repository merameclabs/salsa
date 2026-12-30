// A long task, on the --dev server with a Claude transcript replayed by
// checks/app/vendor.py: the agent waits for a change (its wait_for), and the run sleeps. The panel
// says what it waits for and until when, shows it as a step, and offers Wake beside Stop; it holds
// no session, so there is nothing to watch; the Inbox lists it under Waiting for a change, and the
// Runs view among those at work. Wake makes it look now (the model hears the person woke it, and
// waits again), a message wakes it with the person's words, and Stop ends it while it sleeps. The
// keyboard: Wake puts the focus on the steps as it goes. With two runs on one target, the Inbox's
// and the Runs view's Steps and Reply open the panel on their own run, not the target's newest. A read of the run that fails (the server
// restarting) is said in a line of its own until a read succeeds again. And axe on the panel and the Inbox while
// it sleeps, in either theme.
//
// The suite runs three times over on several workers against one server: every provider, target and
// transcript is the test's own, and the panel picks its provider by name.

import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, openFromHome, panel, themed, withTheme, chooseTarget } from './app-helpers.ts';
import { type Desktop, desktopFor, env, rdpDesktopFor, x11 } from './desktop-helpers.ts';
import { type Step, type Vendor, chooseProvider, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

const WHAT = 'the build window';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
test.afterEach(async ({ page }) => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  desktops = [];
  vendors = [];
  providers = [];
});

/** The steps of a turn that waits (the runner's wait_for, beside the toolset): checks every 2 s,
 * for at most 10 min (checks/app/transcript.py). */
const WAIT: readonly Step[] = ['say', 'I wait for it.', 'wait_for', WHAT, 'with', 'check_every', '2', 'with', 'until', '600'];

/** A vendor whose model waits, and waits again after each waking; then ends. Its provider, set up
 * as `page`'s. */
async function waitVendor(page: Page): Promise<{ vendor: Vendor; name: string }> {
  const vendor = await startVendor([...WAIT, ...WAIT, ...WAIT, 'say', 'It never came.', 'done']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  return { vendor, name };
}

/** Opens `target` from home, shows its agent panel, and starts `task` on provider `name`. */
async function startTask(page: Page, target: string, name: string, task: string) {
  await page.goto(appUrl());
  await openFromHome(page, target);
  const p = panel(page, target);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill(task);
  await agent.getByTestId('salsa-agent-start').click();
  return agent;
}

/** The text of the tool result the model's request `n` (from 0) ends with. */
function lastResult(vendor: Vendor, n: number): string {
  const request = vendorRequests(vendor)[n];
  const last = request?.body.messages.at(-1);
  const result = last?.content[0] as { content?: { text?: string }[] } | undefined;
  return result?.content?.[0]?.text ?? '';
}

test('a run that waits for a change: the panel and the Inbox say what for; Wake makes it look, a message wakes it, Stop ends it @app', async ({ page, context }) => {
  test.setTimeout(150_000);
  const { vendor, name } = await waitVendor(page);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const task = `Wait for the build window on ${desk.target}`;

  const agent = await startTask(page, desk.target, name, task);
  const steps = agent.getByTestId('salsa-agent-steps');
  const status = agent.getByTestId('salsa-agent-status');
  // It sleeps: what for, until when, as a step and in the status; Wake beside Stop; nothing to
  // watch, since it holds no session.
  await expect(steps.getByTestId('salsa-agent-step-sleeping')).toHaveText(`It waits for: ${WHAT}`, { timeout: 30_000 });
  await expect(status).toHaveText(new RegExp(`^It waits for ${WHAT}, until .+\\. Salsa checks for it and wakes the agent when it comes\\.$`));
  const wake = agent.getByTestId('salsa-agent-wake');
  await expect(wake).toHaveText('Wake');
  await expect(agent.getByTestId('salsa-agent-stop')).toBeVisible();
  await expect(agent.getByTestId('salsa-agent-watch')).toHaveCount(0);
  expect(vendorRequests(vendor)).toHaveLength(1);

  // The Inbox lists it under Waiting for a change, with Steps to its panel; the Runs view at work.
  const other = await context.newPage();
  await other.goto(appUrl('inbox'));
  const card = other.getByTestId('app-inbox-sleeping').getByTestId('app-runs-run').filter({ hasText: task });
  await expect(card).toBeVisible({ timeout: 15_000 });
  await expect(card.getByTestId('app-runs-run-state')).toHaveText(new RegExp(`^It waits for ${WHAT}, until .+\\. Salsa checks for it and wakes the agent when it comes\\.$`));
  await expect(card.getByTestId('app-runs-run-open')).toHaveAccessibleName(`Steps of the run “Wait for the build window on…” on ${desk.target}, in its agent panel`);
  await other.goto(appUrl('runs'));
  const row = other.getByTestId('app-runs-running').locator(`[data-target="${desk.target}"]`);
  await expect(row.getByTestId('app-runs-run-state')).toHaveText(new RegExp(`^It waits for ${WHAT}, until `), { timeout: 15_000 });
  await other.close();

  // Wake: it looks now, and the model hears the person woke it; the focus goes to the steps.
  await wake.click();
  await expect(steps.getByTestId('salsa-agent-step-woke')).toHaveText('Woke: You woke it: the agent looks now.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  expect(lastResult(vendor, 1)).toMatch(/^The person woke you, after .+: look now\.$/);
  // It waits again; a message wakes it, and the model hears the person's words after the result.
  await expect(steps.getByTestId('salsa-agent-step-sleeping')).toHaveCount(2, { timeout: 30_000 });
  await expect(wake).toBeVisible();
  const box = agent.getByTestId('salsa-agent-message');
  await box.fill('Look once more.');
  await page.keyboard.press('Enter');
  await expect(steps.getByTestId('salsa-agent-step-woke').nth(1)).toHaveText('Woke: Your message woke it.', { timeout: 30_000 });
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(3);
  expect(lastResult(vendor, 2)).toMatch(/^The person wrote to you, after .+: their words follow\.$/);
  expect(vendorRequests(vendor)[2]?.body.messages.at(-1)?.content.at(-1)).toEqual({ type: 'text', text: 'Look once more.' });

  // Stop while it sleeps: it ends at once, and Wake goes with it.
  await expect(steps.getByTestId('salsa-agent-step-sleeping')).toHaveCount(3, { timeout: 30_000 });
  await agent.getByTestId('salsa-agent-stop').click();
  await expect(status).toHaveText('Stopped.', { timeout: 10_000 });
  await expect(wake).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  expect(vendorRequests(vendor)).toHaveLength(3);
});

for (const [where, region, said, delay, kind] of [
  ['the screen', [], 'The screen', '20', 'vnc'],
  // As slowly as a caret blinks: what stopped just as the wait begins isn't one.
  ['the screen, letter by letter,', [], 'The screen', '400', 'vnc'],
  // Models often name the page, without the browser's bar.
  ['a part of it', ['with', 'region', '[0, 0, 1229, 700]'], 'The region you gave', '20', 'vnc'],
  // With nobody there, a desktop is looked at twice a second ([recording] agent_rate): what comes
  // quickly in one place then comes as slowly as a caret blinks.
  ['the screen, nobody there,', [], 'The screen', '20', 'vnc'],
  ['the screen over RDP, nobody there,', [], 'The screen', '20', 'rdp'],
] as const) test(`a wait on ${where} compares with what its model saw last: what comes later wakes it, and so does what came before its first look @app`, async ({ page }) => {
  test.setTimeout(150_000);
  const release = join(mkdtempSync(join(tmpdir(), 'salsa-wait-')), 'go');
  // The model clicks and waits; once woken it asks to wait again, but only when `release` is there.
  const vendor = await startVendor(['click', '640', '400', ...WAIT, ...region, ...WAIT, ...region, 'say', 'It came.', 'done'], [`2:${release}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await (kind === 'rdp' ? rdpDesktopFor : desktopFor)(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const write = (text: string) => {
    x11(desk.vnc, 'xdotool', ['mousemove', '200', '100']);
    x11(desk.vnc, 'xdotool', ['type', '--delay', delay, text]);
  };
  const agent = await startTask(page, desk.target, name, `Wait on ${desk.target}`);
  const steps = agent.getByTestId('salsa-agent-steps');
  await expect(steps.getByTestId('salsa-agent-step-sleeping')).toHaveText(`It waits for: ${WHAT}`, { timeout: 30_000 });
  const gone = where.includes('nobody there');
  if (gone) await page.goto('about:blank');
  // Nothing comes: it sleeps on, past its first looks. Then something does.
  await page.waitForTimeout(5_000);
  expect(vendorRequests(vendor)).toHaveLength(2);
  write('later');
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(3);
  expect(lastResult(vendor, 2)).toMatch(new RegExp(`^${said} changed, after .+ and ([2-9]|\\d\\d+) checks\\.`));
  // It comes while the model is still asking for its wait: it doesn't sleep.
  write('sooner');
  writeFileSync(release, '');
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(4);
  expect(lastResult(vendor, 3)).toMatch(/^The screen had already changed when the wait began/);
  if (!gone) await expect(agent.getByTestId('salsa-agent-status')).toHaveText(/^Done/, { timeout: 30_000 });
});

test('a read of the run that fails (the server restarting) says so, and says so no more once the server answers again @app', async ({ page }) => {
  test.setTimeout(120_000);
  const { vendor, name } = await waitVendor(page);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const agent = await startTask(page, desk.target, name, 'Wait for the build window');
  const steps = agent.getByTestId('salsa-agent-steps');
  const status = agent.getByTestId('salsa-agent-status');
  const asleep = new RegExp(`^It waits for ${WHAT}, until .+\\. Salsa checks for it and wakes the agent when it comes\\.$`);
  await expect(status).toHaveText(asleep, { timeout: 30_000 });
  // The server can't be reached: the panel's next read of the run fails (the one going ends with
  // the wake's step), and is tried again.
  const events = (url: URL) => /\/runs\/[^/]+\/events$/.test(url.pathname);
  await page.route(events, (route) => route.abort('connectionrefused'));
  await agent.getByTestId('salsa-agent-wake').click();
  // The run's state stays, and a line of its own says why it isn't followed for now.
  const trouble = agent.getByTestId('salsa-agent-trouble');
  await expect(trouble).toContainText('The server can’t be reached. Check your connection and try again.', { timeout: 30_000 });
  await expect(trouble).toHaveAttribute('role', 'status');
  // It answers again: the run's state alone, with the steps it missed (the error
  // stayed until a message was sent).
  await page.unroute(events);
  await expect(steps.getByTestId('salsa-agent-step-sleeping')).toHaveCount(2, { timeout: 30_000 });
  await expect(status).toHaveText(asleep, { timeout: 30_000 });
  await expect(trouble).toHaveCount(0);
  expect(vendorRequests(vendor)).toHaveLength(2);
  await agent.getByTestId('salsa-agent-stop').click();
  await expect(status).toHaveText('Stopped.', { timeout: 30_000 });
});

test("two runs on one target: a sleeping run's Steps and an asking run's Reply each open the panel on that run, not the target's newest @app", async ({ page, context }) => {
  // Steps of a sleeping run that wasn't its target's newest opened the panel on the
  // newest run, whose Wake then woke the wrong one; Reply did the same for an asking run.
  test.setTimeout(150_000);
  const sleeper = await waitVendor(page);
  const asker = await startVendor(['chat', 'Which window should I watch?', 'say', 'Thanks.', 'done']);
  vendors.push(asker);
  const askerName = providerName();
  providers.push(askerName);
  await setUpProvider(page, askerName, asker);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  // The asking run first, from the target's panel; then the sleeping one, the target's newest, from
  // the Runs view.
  const asking = `Ask which window on ${desk.target}`;
  const sleeping = `Wait for the build window on ${desk.target}`;
  const first = await startTask(page, desk.target, askerName, asking);
  await expect(first.getByTestId('salsa-agent-message')).toBeVisible({ timeout: 30_000 });
  await page.goto(appUrl('runs'));
  await chooseTarget(page, 'app-runs-new-target', desk.target);
  await page.getByTestId('app-runs-new-provider').selectOption(sleeper.name);
  await page.getByTestId('app-runs-new-task').fill(sleeping);
  await page.getByTestId('app-runs-new-start').click();
  await expect(page.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${desk.target}.`);

  // The Inbox's Steps, on a page with no tab of the target: the panel shows the asking run, with
  // the keyboard in its reply box.
  const other = await context.newPage();
  await other.goto(appUrl('inbox'));
  await expect(other.getByTestId('app-inbox-sleeping').getByTestId('app-runs-run').filter({ hasText: sleeping })).toBeVisible({ timeout: 30_000 });
  await other.getByTestId('app-inbox-replies').getByTestId('app-runs-run').filter({ hasText: asking }).getByTestId('app-runs-run-open').click();
  const agent = panel(other, desk.target).getByTestId('app-agent-panel');
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${askerName} (claude-opus-5-5): ${asking}`, { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-message')).toBeFocused();

  // The Inbox's Steps of the sleeping run, the target's tab open: the panel shows that run, and its
  // Wake wakes it, not the other.
  await other.getByTestId('app-nav-inbox').click();
  await other.getByTestId('app-inbox-sleeping').getByTestId('app-runs-run').filter({ hasText: sleeping }).getByTestId('app-runs-run-open').click();
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${sleeper.name} (claude-opus-5-5): ${sleeping}`, { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await agent.getByTestId('salsa-agent-wake').click();
  await expect(agent.getByTestId('salsa-agent-steps').getByTestId('salsa-agent-step-woke')).toHaveText('Woke: You woke it: the agent looks now.', { timeout: 30_000 });
  await expect.poll(() => vendorRequests(sleeper.vendor).length, { timeout: 30_000 }).toBe(2);

  // The Runs view's Steps goes back to the asking run, and a message there is that run's reply.
  await other.getByTestId('app-nav-runs').click();
  const row = other.getByTestId('app-runs-run').filter({ hasText: asking });
  await expect(row.getByTestId('app-runs-run-open')).toHaveText('Steps', { timeout: 15_000 });
  await row.getByTestId('app-runs-run-open').click();
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${askerName} (claude-opus-5-5): ${asking}`, { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-message')).toBeFocused();
  await agent.getByTestId('salsa-agent-message').fill('The build window.');
  await other.keyboard.press('Enter');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText(/^Done/, { timeout: 30_000 });
  expect(vendorRequests(asker)[1]?.body.messages.at(-1)?.content.at(-1)).toEqual({ type: 'text', text: 'The build window.' });
  expect(vendorRequests(sleeper.vendor)).toHaveLength(2);

  // The Runs view's Steps of the sleeping run, and its Stop there.
  await other.getByTestId('app-nav-runs').click();
  const asleep = other.getByTestId('app-runs-run').filter({ hasText: sleeping });
  await expect(asleep.getByTestId('app-runs-run-state')).toHaveText(new RegExp(`^It waits for ${WHAT}, until `), { timeout: 30_000 });
  await asleep.getByTestId('app-runs-run-open').click();
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${sleeper.name} (claude-opus-5-5): ${sleeping}`, { timeout: 30_000 });
  await agent.getByTestId('salsa-agent-stop').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 30_000 });
  await other.close();
});

test('no axe violation on the agent panel and the Inbox while a run sleeps, in either theme @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  for (const theme of ['light', 'dark'] as const satisfies readonly Theme[]) {
    const page = await themed(browser, theme);
    const { name } = await waitVendor(page);
    const desk = await desktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    const agent = await startTask(page, desk.target, name, 'Wait for the build window');
    await expect(agent.getByTestId('salsa-agent-wake')).toBeVisible({ timeout: 30_000 });
    for (const v of await axeViolations(page)) found.push(`${theme} a sleeping run's panel: ${v}`);
    const inbox = await page.context().newPage();
    await withTheme(inbox, theme);
    await inbox.goto(appUrl('inbox'));
    await expect(inbox.getByTestId('app-inbox-sleeping')).toBeVisible({ timeout: 15_000 });
    for (const v of await axeViolations(inbox)) found.push(`${theme} the inbox with a run sleeping: ${v}`);
    await inbox.close();
    await agent.getByTestId('salsa-agent-stop').click();
    await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 30_000 });
    await page.context().close();
  }
  expect(found).toEqual([]);
});
