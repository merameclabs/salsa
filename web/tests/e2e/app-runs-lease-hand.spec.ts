// The person's hand wins, on the --dev server: on a workspace tab watching
// a run's desktop, the person's click takes the session over at once (the click itself isn't sent;
// their next one is), and the model hears that a person took control; moving the pointer across
// the view first takes nothing. A key does the same, and Escape twice within a second pauses the
// agent, once does nothing. With the person's `input_takes_over` off, neither does anything to the
// lease. The lease's changes are read from the run's own steps in its agent panel, in order: a
// change that shouldn't have happened shows there among those that should.
//
// The suite runs three times over on several workers against one server: every provider, target
// and session is the test's own. The --dev server's one person shares their preferences with every
// test, so the one with the preference off answers this page's read of them (`page.route`) and
// writes nothing.

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel, panelDrawn, panelElement, panelOpen, panelPoint } from './app-helpers.ts';
import { type Desktop, desktopFor, env, focused, keyEvents, startXev } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
let scratch: string[] = [];
let closers: (() => void)[] = [];
test.afterEach(async ({ page }) => {
  for (const close of closers) close();
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  closers = [];
  desktops = [];
  vendors = [];
  providers = [];
  scratch = [];
});

const TAKEN = 'Control: A person took over: the agent waits for the hand-back.';
const BACK = 'Control: Handed back: the agent acts again.';
const PAUSED = 'Control: Paused: no one acts on the session.';

interface Watched {
  readonly desk: Desktop;
  readonly vendor: Vendor;
  /** The file that lets the model's first answer go. */
  readonly go: string;
  /** The run's agent panel, in its target's tab. */
  readonly agent: Locator;
  /** The workspace tab watching the run's desktop, and its tab. */
  readonly w: Locator;
  readonly tab: Locator;
  /** xev's window in the desktop's middle, under the pointer: what it was sent. */
  readonly xev: () => string;
  /** Where the page shows the middle of xev's window. */
  readonly middle: { x: number; y: number };
}

/** A run on a desktop of its own whose model thinks (its first answer waits for `go`, its second
 * for nothing the test gives), watched in a workspace tab from its agent panel's Watch, with xev's
 * window over the desktop's middle. */
async function watchARun(page: Page): Promise<Watched> {
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-hold-'));
  scratch.push(held);
  const go = path.join(held, 'go');
  const vendor = await startVendor(undefined, [`0:${go}`, `1:${path.join(held, 'never')}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const v = desk.vnc;
  const [cx, cy] = [Math.round(v.width / 2), Math.round(v.height / 2)];
  const xev = startXev(v, ['-geometry', `400x300+${cx - 200}+${cy - 150}`, '-event', 'button', '-event', 'keyboard']);
  closers.push(() => xev.child.kill());

  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const agent = panel(page, desk.target).getByTestId('app-agent-panel');
  await panel(page, desk.target).getByTestId('app-session-agent').click();
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
  await agent.getByTestId('salsa-agent-start').click();
  const session = agent.getByTestId('salsa-agent-step-session');
  await expect(session).toBeVisible({ timeout: 30_000 });
  const handle = (await session.locator('.text').textContent()) ?? '';
  expect(handle).toMatch(/^sh-[0-9a-f]{24}$/);
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);

  await agent.getByTestId('salsa-agent-watch').click();
  const tab = page.getByTestId(`app-tab-join.${handle}`);
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  const w = panel(page, `join.${handle}`);
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.', { timeout: 15_000 });
  await panelDrawn(w);
  return { desk, vendor, go, agent, w, tab, xev: xev.out, middle: await panelPoint(w, cx, cy) };
}

/** The run's lease steps, in its agent panel (the target's tab, selected for the look). */
async function leaseSteps(page: Page, run: Watched, steps: readonly string[]): Promise<void> {
  await page.getByTestId(`app-tab-${run.desk.target}`).click();
  await expect(run.agent.getByTestId('salsa-agent-step-lease')).toHaveText([...steps]);
  await run.tab.click();
}

/** Stops the run, from its agent panel. */
async function stopRun(page: Page, run: Watched): Promise<void> {
  await page.getByTestId(`app-tab-${run.desk.target}`).click();
  await run.agent.getByTestId('salsa-agent-stop').click();
  await expect(run.agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 30_000 });
}

/** How many button presses xev's window had. */
function presses(out: string): number {
  return (out.match(/^ButtonPress event/gm) ?? []).length;
}

test("a click on a watched run's desktop takes it over and isn't sent, the next one is, and the model hears it @app", async ({ page }) => {
  test.setTimeout(150_000);
  const run = await watchARun(page);
  const { w, middle } = run;
  // The first time, the desktop says what a click does.
  await expect(w.getByTestId('app-session-hand-tip')).toHaveText('A click or a key on the desktop takes it over from the agent. Escape twice pauses it.');

  // The pointer moves across the whole view, and over xev's window: nothing changes hands.
  const box = (await panelElement(w).boundingBox())!;
  for (const [fx, fy] of [[0.1, 0.1], [0.9, 0.2], [0.5, 0.5], [0.2, 0.9], [0.9, 0.9]] as const) {
    await page.mouse.move(box.x + box.width * fx, box.y + box.height * fy, { steps: 5 });
  }
  await page.mouse.move(middle.x, middle.y, { steps: 5 });
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');

  // A click: the session is the person's, with the keyboard, and the click reached nothing.
  await page.mouse.click(middle.x, middle.y);
  await expect(w.getByTestId('app-lease-state')).toHaveText('You are in control.');
  await expect(w.getByTestId('app-lease-take-over')).toHaveCount(0);
  await expect.poll(() => focused(page)).toBe('app-session-desktop');

  // The model answers now: its act is refused (`control_revoked`, one of the run's steps), and
  // reaches nothing.
  writeFileSync(run.go, '');
  await page.getByTestId(`app-tab-${run.desk.target}`).click();
  await expect(run.agent.locator('[data-testid="salsa-agent-step-result"][data-code="control_revoked"]')).toHaveCount(1, { timeout: 30_000 });
  await run.tab.click();

  // The person's next click is sent, and is the window's first press: the one that took over
  // never reached it, nor did the model's.
  expect(presses(run.xev())).toBe(0);
  await page.mouse.click(middle.x, middle.y);
  await expect.poll(() => presses(run.xev()), { timeout: 10_000 }).toBe(1);

  // Handed back, the model hears that a person took control.
  await w.getByTestId('app-lease-hand-back').click();
  await expect.poll(() => vendorRequests(run.vendor).length, { timeout: 30_000 }).toBe(2);
  const asked = readFileSync(run.vendor.log, 'utf8').trim().split('\n');
  expect(asked[1]).toContain('Not run: a person took control');
  await leaseSteps(page, run, [TAKEN, BACK]);
  await stopRun(page, run);
});

test('a key on a watched desktop takes it over and isn\'t sent; Escape once does nothing, twice pauses @app', async ({ page }) => {
  test.setTimeout(150_000);
  const run = await watchARun(page);
  const { w, middle } = run;
  await panelElement(w).focus();

  // Escape, and again after more than a second: two Escapes that aren't twice. A modifier alone
  // takes nothing either.
  await page.keyboard.press('Escape');
  // The wait is the rule's own: more than a second apart, two Escapes are two, not twice.
  await page.waitForTimeout(1_300);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Shift');
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');

  // A key: the session is the person's, and the key wasn't sent; their next one is.
  await page.keyboard.press('KeyX');
  await expect(w.getByTestId('app-lease-state')).toHaveText('You are in control.');
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  // Under the X pointer, xev's window has the keyboard.
  await page.mouse.move(middle.x, middle.y, { steps: 3 });
  await page.keyboard.press('KeyY');
  await expect.poll(() => keyEvents(run.xev()).filter((e) => e.startsWith('press')), { timeout: 10_000 }).toEqual(['press y']);
  // Neither lone Escape paused it: the take-over is the lease's first change.
  await leaseSteps(page, run, [TAKEN]);

  // Handed back, the desktop watched again: Escape twice pauses the agent, said in the lease bar,
  // and the keyboard stays on the desktop.
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await panelElement(w).focus();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(w.getByTestId('app-lease-state')).toHaveText('Paused: no one is in control.');
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  await leaseSteps(page, run, [TAKEN, BACK, PAUSED]);
  expect(keyEvents(run.xev()).filter((e) => e.startsWith('press'))).toEqual(['press y']);
  await stopRun(page, run);
});

test('with input_takes_over off, a click, a key and Escape twice do nothing to the lease @app', async ({ page }) => {
  test.setTimeout(150_000);
  // This page reads the person's preferences with the member off.
  await page.route(
    (u) => u.pathname === '/api/v1/me/preferences',
    async (route) => {
      if (route.request().method() !== 'GET') return route.fallback();
      const response = await route.fetch();
      const body = (await response.json()) as { preferences: Record<string, unknown> };
      body.preferences['input_takes_over'] = false;
      return route.fulfill({ response, json: body });
    },
  );
  const run = await watchARun(page);
  const { w, middle } = run;
  await expect(w.getByTestId('app-session-hand-tip')).toHaveCount(0);

  await page.mouse.click(middle.x, middle.y);
  await page.keyboard.press('KeyX');
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  // The agent still acts: Pause is offered, and is the lease's one change.
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await w.getByTestId('app-lease-pause').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('Paused: no one is in control.');
  await leaseSteps(page, run, [PAUSED]);
  // As a watcher's, none of it reached the desktop.
  expect(presses(run.xev())).toBe(0);
  expect(keyEvents(run.xev())).toEqual([]);
  await stopRun(page, run);
});
