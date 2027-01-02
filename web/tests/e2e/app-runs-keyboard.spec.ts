// Agents in the app: the agent panel from the keyboard alone, on the --dev server with a Claude
// transcript replayed by checks/app/vendor.py. Every step is `page.keyboard`. The session keeps Tab,
// so the way to the panel is the escape chord (it lands on the toolbar), Tab to Agent, and Enter,
// which opens the panel and puts the focus on the task. A task is typed and started; the held act
// is confirmed in place; a second run is stopped. The focus never falls back to the page: a start,
// a decision and a stop each leave it on the steps, from where Tab reaches Confirm and Shift+Tab
// reaches Stop; and with the panel open, Tab from the Agent button goes into the panel, before the
// session.

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, focused, openFromHome, panel, panelOpen, ringed, tabTo } from './app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { type Vendor, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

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

/** From the task box: the task typed, the provider `name` chosen with the arrows when the panel
 * offers several, Tab to Start, Enter. */
async function startByKeys(page: Page, agent: Locator, name: string, task: string): Promise<void> {
  const keys = page.keyboard;
  await expect(agent.getByTestId('salsa-agent-task')).toBeFocused();
  await ringed(page);
  await keys.type(task);
  await keys.press('Tab');
  if ((await focused(page)) === 'salsa-agent-provider') {
    const select = agent.getByTestId('salsa-agent-provider');
    await keys.press('Home');
    const choices = await select.locator('option').count();
    for (let k = 0; k < choices && (await select.inputValue()) !== name; k += 1) await keys.press('ArrowDown');
    await expect(select).toHaveValue(name);
    await keys.press('Tab');
  }
  await expect(agent.getByTestId('salsa-agent-start')).toBeFocused();
  await ringed(page);
  await keys.press('Enter');
  // The form goes with the start: the focus is on the steps, not on the page.
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await ringed(page);
}

test('a task typed, a held act confirmed and a run stopped in the agent panel with the keyboard alone @app', async ({ page }) => {
  test.setTimeout(180_000);
  const keys = page.keyboard;
  const vendor = await startVendor();
  const holding = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor, holding);
  const name = providerName();
  const held = providerName();
  providers.push(name, held);
  await setUpProvider(page, name, vendor);
  await setUpProvider(page, held, holding);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);

  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const p = panel(page, desk.target);
  await panelOpen(p);
  const agent = p.getByTestId('app-agent-panel');
  const button = p.getByTestId('app-session-agent');

  // The desktop has the keyboard, and keeps Tab. The chord leaves it for the bar's actions;
  // Shift+Tab reaches Ask just before Full screen, then Files, then Agent; Enter
  // opens the panel with the focus on the task.
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  await expect(p.getByTestId('app-session-ask')).toBeVisible({ timeout: 15_000 });
  await keys.press('Control+Alt+Shift+Enter');
  await expect(p.getByTestId('app-session-fullscreen')).toBeFocused();
  await keys.press('Shift+Tab');
  await expect(p.getByTestId('app-session-ask')).toBeFocused();
  await keys.press('Shift+Tab');
  await expect(p.getByTestId('app-session-files')).toBeFocused();
  await keys.press('Shift+Tab');
  await expect(button).toBeFocused();
  await keys.press('Enter');
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  await startByKeys(page, agent, name, 'Type salsa in the window');

  // The act is held: Tab from the steps reaches Confirm, then Decline. Enter on Confirm; the
  // buttons go, and the focus stays on the steps.
  const confirm = agent.getByTestId('salsa-agent-confirm');
  await expect(confirm).toBeVisible({ timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await keys.press('Tab');
  await expect(confirm).toBeFocused();
  await ringed(page);
  await keys.press('Tab');
  await expect(agent.getByTestId('salsa-agent-decline')).toBeFocused();
  await keys.press('Shift+Tab');
  await expect(confirm).toBeFocused();
  await keys.press('Enter');
  await expect(agent.getByTestId('salsa-agent-step-decided')).toHaveText('You confirmed it.', { timeout: 30_000 });
  await expect(confirm).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  expect(vendorRequests(vendor).every((r) => r.key_ok)).toBe(true);

  // From the session again: the chord, Tab to the Session menu, the bar's last action, and one
  // more Tab goes into the open panel, before the session: to Read aloud where the browser has a
  // voice, then to New task, which ends the head's row.
  await p.getByTestId('app-session-desktop').focus();
  await keys.press('Control+Alt+Shift+Enter');
  await expect(p.getByTestId('app-session-fullscreen')).toBeFocused();
  await tabTo(page, 'app-session-menu');
  await keys.press('Tab');
  const aloud = agent.getByTestId('app-agent-aloud');
  if ((await aloud.count()) > 0) {
    await expect(aloud).toBeFocused();
    await keys.press('Tab');
  }
  await expect(agent.getByTestId('salsa-agent-again')).toBeFocused();
  await ringed(page);
  await keys.press('Enter');

  // New task puts the focus on the task. A second one, on a provider that never answers: Shift+Tab
  // from the steps reaches Stop.
  await startByKeys(page, agent, held, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-step-session')).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => vendorRequests(holding).length, { timeout: 30_000 }).toBe(1);
  await tabTo(page, 'salsa-agent-stop', true, 4);
  await keys.press('Enter');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 5_000 });
  await expect(agent.getByTestId('salsa-agent-stop')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();

  // Enter on Agent closes the panel, and opens it again with the focus in it: on its heading,
  // since a run is there.
  await tabTo(page, 'app-session-agent', true);
  await keys.press('Enter');
  await expect(agent).toBeHidden();
  await keys.press('Enter');
  await expect(agent).toBeVisible();
  await expect(agent.getByRole('heading', { name: 'Agent' })).toBeFocused();
});
