// An agent run's session is named by its target and the run's whole task, a sentence or three,
// on the --dev server: its page's heading keeps to one line,
// cut short as its tab is, with the whole task in its title and its text (what a screen reader
// reads), at 1280 and 768 px, for a task of words and one with no space in it. The Inbox's
// sessions table keeps the row to the task's first two lines, the whole in the cell's title.
//
// The suite runs three times over on several workers against one server: each run's provider and
// desktop are the test's own, and the page sees only this test's runs and sessions (`onlyRunsOn`).

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, panel, panelOpen, chooseTarget } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, formProvider } from './app-runs-helpers.ts';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
test.afterEach(async ({ page }) => {
  await stopRunsOn(page, new Set(desktops.map((d) => d.target)));
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  desktops = [];
  vendors = [];
  providers = [];
});

const WORDS =
  'A terminal window is open on the screen. First ask me (the person) which word to print. Then in the terminal run the command that prints that word, check that it printed, and tell me what it printed and whether anything about the screen looked off.';
const TASKS = [WORDS.padEnd(250, '.').slice(0, 250), 'Aterminalwindowisopenonthescreen.Firstaskmewhichwordtoprint.'.repeat(5).slice(0, 250)];

/** The height of `count` lines of `el`'s text, with its padding and border. */
function lines(el: Locator, count: number): Promise<number> {
  return el.evaluate((e, n) => {
    const s = getComputedStyle(e);
    const px = (v: string) => parseFloat(v) || 0;
    return n * px(s.lineHeight) + px(s.paddingTop) + px(s.paddingBottom) + px(s.borderTopWidth) + px(s.borderBottomWidth);
  }, count);
}

async function height(el: Locator): Promise<number> {
  return el.evaluate((e) => e.getBoundingClientRect().height);
}

/** Starts `task` on `target` with provider `name`, from the runs view's form. */
async function start(page: Page, target: string, name: string, task: string): Promise<void> {
  const form = page.getByTestId('app-runs-new');
  await chooseTarget(form, 'app-runs-new-target', target);
  await formProvider(form, name);
  await form.getByTestId('app-runs-new-task').fill(task);
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${target}.`);
}

test("a run's session with a task of 250 characters has a heading of one line, the whole task in its title, and a row of two lines in the Inbox @app", async ({ page }) => {
  test.setTimeout(120_000);
  const names: string[] = [];
  for (let k = 0; k < TASKS.length; k += 1) {
    // Its model thinks until the test ends: the run is at work, its session open.
    const vendor = await startVendor(undefined, ['0:/nonexistent/never']);
    vendors.push(vendor);
    const name = providerName();
    providers.push(name);
    names.push(name);
    await setUpProvider(page, name, vendor);
    desktops.push(await desktopFor(env('SALSA_E2E_STATE'), [], []));
  }
  const targets = desktops.map((d) => d.target);
  await onlyRunsOn(page, new Set(targets), new Set(names));

  await page.goto(appUrl());
  await page.getByTestId('app-nav-runs').click();
  for (const [k, task] of TASKS.entries()) await start(page, targets[k] ?? '', names[k] ?? '', task);

  const handles: string[] = [];
  for (const [k, task] of TASKS.entries()) {
    const target = targets[k] ?? '';
    const card = page.locator(`[data-testid="app-runs-run"][data-target="${target}"]`);
    const watch = card.getByTestId('app-runs-run-watch');
    await page.getByTestId('app-nav-runs').click();
    await expect(watch).toBeVisible({ timeout: 30_000 });
    const handle = (await watch.getAttribute('href'))?.match(/sessions\/(sh-[0-9a-f]{24})/)?.[1] ?? '';
    expect(handle).not.toBe('');
    handles.push(handle);
    const whole = `${target} (${task})`;
    for (const width of [1280, 768]) {
      await page.setViewportSize({ width, height: 800 });
      await page.getByTestId('app-nav-runs').click();
      await watch.click();
      await panelOpen(panel(page, `join.${handle}`));
      const heading = page.getByTestId('app-session-target');
      // The whole task is the heading's text and its title: a screen reader's, which takes no room
      // in the bar. The tab shows the name: one line of it, cut short, the whole in its tooltip.
      await expect(heading).toHaveText(whole);
      await expect(heading).toHaveAttribute('title', whole);
      expect(await height(heading)).toBeLessThanOrEqual((await lines(heading, 1)) + 1);
      const tab = page.getByTestId(`app-tab-join.${handle}`);
      await expect(tab).toHaveAttribute('title', whole);
      const bar = (await page.getByTestId('app-tabs').boundingBox())!;
      const box = (await tab.boundingBox())!;
      // In the bar (the selected tab is scrolled into its view), on its one line.
      expect(box.x, JSON.stringify({ bar, box })).toBeGreaterThanOrEqual(bar.x - 1);
      expect(box.x + box.width, JSON.stringify({ bar, box })).toBeLessThanOrEqual(bar.x + bar.width + 1);
      expect(box.y + box.height).toBeLessThanOrEqual(bar.y + bar.height + 1);
      const name = tab.locator('.ds-tab-label');
      expect(await height(name)).toBeLessThanOrEqual((await lines(name, 1)) + 1);
      expect(await name.evaluate((e) => e.scrollWidth > e.clientWidth)).toBe(true);
      // Nothing scrolls sideways.
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    }
  }

  // The Inbox's sessions table: the task's first two lines, the whole in the cell's title.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByTestId('app-nav-inbox').click();
  const table = page.getByTestId('app-inbox-sessions-table');
  for (const [k, task] of TASKS.entries()) {
    const row = table.locator('tbody tr', { has: page.getByTestId(`app-inbox-session-${handles[k] ?? ''}`) });
    const agent = row.getByTestId('app-inbox-session-agent');
    await expect(agent).toHaveText(task, { timeout: 15_000 });
    await expect(agent).toHaveAttribute('title', task);
    expect(await height(agent)).toBeLessThanOrEqual((await lines(agent, 2)) + 1);
  }
});
