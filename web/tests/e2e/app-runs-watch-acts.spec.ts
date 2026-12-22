// Watching an agent shows each act, on the --dev server with the fake
// provider: a person watching a run's desktop sees a ripple at its click, a chip "Ctrl+S" for its
// chord and "typed 5 characters" for its type of "hello" (never "hello"). With Follow along on, the
// click's target is marked on the watching tab, and the click reaches the desktop (xev's log) at
// least 500 ms after; off, the next click comes with no target ahead of it.
//
// What the watching tab showed is kept as it is drawn (each act fades in about a second): a
// MutationObserver on the acts layer, in the page, notes each act's kind, its text and when, on the
// clock the test reads xev's log by (the machine's wall clock).
//
// The suite runs three times over on several workers against one server: every provider, target
// and session is the test's own.

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel, panelDrawn, panelOpen } from './app-helpers.ts';
import { type Desktop, desktopFor, env, startXev } from './desktop-helpers.ts';
import { type Step, type Vendor, chooseProvider, providerName, removeProvider, setUpProvider, startVendor } from './app-runs-helpers.ts';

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

/** One act as the watching tab drew it. */
interface Shown {
  kind: string;
  text: string;
  at: number;
}

interface Watched {
  readonly agent: Locator;
  readonly w: Locator;
  readonly desk: Desktop;
  /** Lets the model's answer `n` go. */
  readonly go: (n: number) => void;
  /** xev's window over the desktop's middle, where the model clicks: when each press came. */
  readonly presses: () => number[];
}

/** A run of `steps` (each turn's answer held until the test lets it go) on a desktop of its own,
 * watched in a workspace tab from its agent panel's Watch, with xev's window over the desktop's
 * middle, and every act the tab draws noted from then on. */
async function watchARun(page: Page, steps: readonly Step[], turns: number): Promise<Watched> {
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-hold-'));
  scratch.push(held);
  const file = (n: number) => path.join(held, `go-${n}`);
  const vendor = await startVendor(steps, Array.from({ length: turns + 1 }, (_, n) => `${n}:${file(n)}`));
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const v = desk.vnc;
  const [cx, cy] = [Math.round(v.width / 2), Math.round(v.height / 2)];
  const xev = startXev(v, ['-geometry', `400x300+${cx - 200}+${cy - 150}`, '-event', 'button']);
  // Each press, when the test read it in xev's log: polled often, so that a press is seen within
  // a few ms of xev's writing it.
  const pressedAt: number[] = [];
  const poll = setInterval(() => {
    const n = (xev.out().match(/^ButtonPress event/gm) ?? []).length;
    while (pressedAt.length < n) pressedAt.push(Date.now());
  }, 5);
  closers.push(() => {
    clearInterval(poll);
    xev.child.kill();
  });

  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const agent = panel(page, desk.target).getByTestId('app-agent-panel');
  await panel(page, desk.target).getByTestId('app-session-agent').click();
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill('Save the document');
  await agent.getByTestId('salsa-agent-start').click();
  const session = agent.getByTestId('salsa-agent-step-session');
  await expect(session).toBeVisible({ timeout: 30_000 });
  const handle = (await session.locator('.text').textContent()) ?? '';
  expect(handle).toMatch(/^sh-[0-9a-f]{24}$/);

  await agent.getByTestId('salsa-agent-watch').click();
  const w = panel(page, `join.${handle}`);
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.', { timeout: 15_000 });
  await panelDrawn(w);
  await w.getByTestId('agent-acts').evaluate((layer) => {
    const shown: Shown[] = [];
    (window as unknown as { shownActs: Shown[] }).shownActs = shown;
    new MutationObserver((records) => {
      const at = Date.now();
      for (const r of records) {
        for (const n of r.addedNodes) {
          if (n instanceof Element && n.getAttribute('data-testid') === 'agent-act') {
            shown.push({ kind: n.getAttribute('data-kind') ?? '', text: n.textContent ?? '', at });
          }
        }
      }
    }).observe(layer, { childList: true, subtree: true });
  });
  return { agent, w, desk, go: (n) => writeFileSync(file(n), ''), presses: () => [...pressedAt] };
}

/** Every act the watching tab drew so far. */
function shownActs(page: Page): Promise<Shown[]> {
  return page.evaluate(() => (window as unknown as { shownActs: Shown[] }).shownActs);
}

/** Stops the run, from its agent panel. */
async function stopRun(page: Page, run: Watched): Promise<void> {
  await page.getByTestId(`app-tab-${run.desk.target}`).click();
  await run.agent.getByTestId('salsa-agent-stop').click();
  await expect(run.agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 30_000 });
}

test('a watched run shows a ripple at its click, its chord by name, and how many characters it typed, never the text @app', async ({ page }) => {
  test.setTimeout(150_000);
  const run = await watchARun(page, ['click', 683, 384, '+', 'key', 'ctrl+s', '+', 'type', 'hello', 'say', 'Done.', 'done'], 1);
  run.go(0);
  await expect.poll(async () => (await shownActs(page)).map((a) => a.kind), { timeout: 30_000 }).toEqual(['click', 'key', 'type']);
  const shown = await shownActs(page);
  expect(shown.map((a) => a.text)).toEqual(['Click', 'Ctrl+S', 'typed 5 characters']);
  // The click reached the desktop; nothing the watcher saw holds the text typed.
  await expect.poll(() => run.presses().length, { timeout: 10_000 }).toBe(1);
  expect(JSON.stringify(shown)).not.toContain('hello');
  // And each fades: a moment later the layer shows none of them.
  await expect(run.w.locator('[data-testid="agent-act"]')).toHaveCount(0, { timeout: 5_000 });
  await stopRun(page, run);
});

test('with Follow along on, the click is sent 500 ms or more after its target is marked; off, with no target @app', async ({ page }) => {
  test.setTimeout(150_000);
  const run = await watchARun(page, ['click', 683, 384, 'click', 683, 384, 'say', 'Done.', 'done'], 2);
  const follow = run.w.getByTestId('app-lease-follow');
  await expect(follow).toHaveText('Follow along');
  await expect(follow).toHaveAttribute('aria-pressed', 'false');
  await follow.click();
  await expect(follow).toHaveAttribute('aria-pressed', 'true');

  // On: the target first, then the click, in the tab; and in xev's log the press, 500 ms or more
  // after the target was marked.
  run.go(0);
  await expect.poll(() => run.presses().length, { timeout: 30_000 }).toBe(1);
  await expect.poll(async () => (await shownActs(page)).map((a) => a.kind)).toEqual(['target', 'click']);
  const [target, click] = await shownActs(page);
  expect(run.presses()[0]! - target!.at).toBeGreaterThanOrEqual(500);
  expect(click!.at - target!.at).toBeGreaterThanOrEqual(500);

  // Off: the next click comes with no target ahead of it.
  await follow.click();
  await expect(follow).toHaveAttribute('aria-pressed', 'false');
  run.go(1);
  await expect.poll(() => run.presses().length, { timeout: 30_000 }).toBe(2);
  await expect.poll(async () => (await shownActs(page)).map((a) => a.kind)).toEqual(['target', 'click', 'click']);
  await stopRun(page, run);
});
