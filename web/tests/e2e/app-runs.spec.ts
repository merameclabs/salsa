// Agents in the app (Agents in the app), on the --dev server with a Claude transcript replayed by
// checks/app/vendor.py: an admin sets up an Anthropic provider in the app (its key a password field,
// never shown again); a person opens a desktop, opens the agent panel beside it, types a task, and
// follows its steps as they come until it is done, and the fake vendor got the key; on a desktop
// tagged prod the act waits, and the person confirms it in place; and a run is stopped while the
// model thinks; New task then offers the providers as they are now. A long run's steps scroll in the panel, which stays as tall as the session: the
// session is never resized by them, and a confirmation comes into view.
//
// The providers' page: Enter in the dialog saves it, a new base URL without the key is refused in
// a whole sentence before anything is sent, and a provider's model and base URL are each on one
// line of the table. Its CA certificates are PEM, what isn't refused at the field (a private key
// too), and a change of them needs the key again. The panel reads the providers again when its tab comes back; says the
// server's reason when a start is refused for no field's fault (the most runs at once); shows the
// task box again when its run is gone from the server; and in a small window its steps have most
// of its height.
//
// The suite runs three times over on several workers against one server: every provider and target
// is the test's own, and the panel picks its provider by name.

import { expect, test } from '@playwright/test';

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { appUrl, openFromHome, panel, panelOpen } from './app-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { TOOLSET, type Vendor, chooseProvider, privateCa, longTranscript, providerName, removeProvider, setUpProvider, startVendor, transcriptFile, vendorRequests } from './app-runs-helpers.ts';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
/** Directories of a test's own, removed after it. */
let scratch: string[] = [];
test.afterEach(async ({ page }) => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  desktops = [];
  vendors = [];
  providers = [];
  scratch = [];
});

/** Opens `target` from home, shows its agent panel, and starts `task` on provider `name`. */
async function startTask(page: import('@playwright/test').Page, target: string, name: string, task: string) {
  await page.goto(appUrl());
  await openFromHome(page, target);
  const p = panel(page, target);
  await p.getByTestId('app-session-agent').click();
  await expect(p.getByTestId('app-session-agent')).toHaveAttribute('aria-expanded', 'true');
  const agent = p.getByTestId('app-agent-panel');
  await expect(agent).toBeVisible();
  await expect(agent.getByRole('heading', { name: 'Agent' })).toBeVisible();
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill(task);
  await agent.getByTestId('salsa-agent-start').click();
  return agent;
}

test('an admin sets up a provider, and a person gives an agent a task beside a desktop and follows it to the end @app', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  // The admin's page: set up a provider, its key never shown again.
  await page.goto(appUrl('admin/providers'));
  await expect(page.getByTestId('app-agents-nav-providers')).toHaveAttribute('aria-current', 'page');
  await page.getByTestId('app-providers-add').click();
  const dialog = page.getByTestId('app-providers-edit-dialog');
  // What only the admin has comes first; the rest starts as Anthropic's.
  await expect(dialog.getByTestId('app-providers-edit-key')).toBeFocused();
  await dialog.getByTestId('app-providers-edit-more-summary').click();
  await expect(dialog.getByTestId('app-providers-edit-name')).toHaveValue('claude');
  await dialog.getByTestId('app-providers-edit-name').fill(name);
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
  await expect(dialog.getByTestId('app-providers-edit-key')).toHaveAttribute('type', 'password');
  await dialog.getByTestId('app-providers-save').click();
  await expect(dialog.getByRole('alert')).toHaveText('A new provider needs its API key.');
  // A wrong key is said as the provider is set up, in its vendor's words; the right one answers.
  await dialog.getByTestId('app-providers-edit-key').fill('sk-ant-e2e-wrong');
  await dialog.getByTestId('app-providers-save').click();
  await expect(page.getByTestId('app-providers-status')).toHaveText(`${name} is set up.`);
  const tested = page.getByTestId('app-providers-tested');
  await expect(tested).toHaveText(`The provider ${name} answered 401 (authentication_error: invalid x-api-key).`);
  await page.getByTestId(`app-providers-change-${name}`).click();
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-save').click();
  await expect(tested).toHaveText(`${name} works: it answered.`);
  await expect(page.getByTestId(`app-providers-key-${name}`)).toContainText('Set');
  await expect(page.getByTestId(`app-providers-change-${name}`)).toBeFocused();
  expect(await page.content()).not.toContain(vendor.key);

  // A person's task beside the desktop: its steps come as they happen, and it ends done.
  const agent = await startTask(page, desk.target, name, 'Type salsa in the window');
  const steps = agent.getByTestId('salsa-agent-steps');
  await expect(steps.getByTestId('salsa-agent-step-started')).toContainText('Type salsa in the window');
  await expect(steps.getByTestId('salsa-agent-step-action').filter({ hasText: 'type “salsa”' })).toHaveText(
    'It does: click at (683, 384), type “salsa”, press Return',
    { timeout: 30_000 },
  );
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(steps.getByTestId('salsa-agent-step-ended')).toHaveText('Ended');
  // The tokens used are a meter, named by how many, which shows in words only once a run at
  // work has a quarter of its budget left, or less.
  await expect(agent.getByTestId('salsa-agent-tokens')).toHaveAttribute('role', 'meter');
  await expect(agent.getByTestId('salsa-agent-tokens')).toHaveAccessibleName('3120 of 2000000 tokens used');
  await expect(agent.getByTestId('salsa-agent-tokens')).toHaveAttribute('aria-valuenow', '3120');
  await expect(agent.getByTestId('salsa-agent-tokens')).toHaveClass('unseen');
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Done');
  await expect(agent.getByTestId('salsa-agent-log')).toHaveAttribute('role', 'log');
  await expect(agent.getByTestId('salsa-agent-again')).toBeVisible();
  const asked = vendorRequests(vendor);
  expect(asked.length).toBe(2);
  expect(asked.every((r) => r.key_ok)).toBe(true);
});

test('an admin sets up an OpenAI provider, and a person gives an agent a task beside a desktop on it @app', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor(TOOLSET, [], 'openai');
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  // The API's choice puts in its own model and base URL, while they are still the other's.
  await page.goto(appUrl('admin/providers'));
  await page.getByTestId('app-providers-add').click();
  const dialog = page.getByTestId('app-providers-edit-dialog');
  await dialog.getByTestId('app-providers-edit-more-summary').click();
  await dialog.getByTestId('app-providers-edit-name').fill(name);
  await expect(dialog.getByTestId('app-providers-edit-kind')).toHaveValue('anthropic');
  await dialog.getByTestId('app-providers-edit-kind').selectOption('openai');
  await expect(dialog.getByTestId('app-providers-edit-model')).toHaveValue('gpt-6.2-sol');
  await expect(dialog.getByTestId('app-providers-edit-url')).toHaveValue('https://api.openai.com/v1');
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
  // Back and forth: a base URL typed stays, the model follows the API.
  await dialog.getByTestId('app-providers-edit-kind').selectOption('anthropic');
  await expect(dialog.getByTestId('app-providers-edit-model')).toHaveValue('claude-opus-5-5');
  await expect(dialog.getByTestId('app-providers-edit-url')).toHaveValue(`http://127.0.0.1:${vendor.port}`);
  await dialog.getByTestId('app-providers-edit-kind').selectOption('openai');
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-edit-key').press('Enter');
  await expect(page.getByTestId('app-providers-status')).toHaveText(`${name} is set up.`);
  await expect(page.getByTestId(`app-providers-kind-${name}`)).toHaveText('OpenAI');
  await expect(page.getByTestId(`app-providers-model-${name}`)).toHaveText('gpt-6.2-sol');

  const agent = await startTask(page, desk.target, name, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveText(name);
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${name} (gpt-6.2-sol): Type salsa in the window`);
  const steps = agent.getByTestId('salsa-agent-steps');
  await expect(steps.getByTestId('salsa-agent-step-action').filter({ hasText: 'type “salsa”' })).toHaveText(
    'It does: click at (683, 384), type “salsa”, press enter',
    { timeout: 30_000 },
  );
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  const asked = vendorRequests(vendor);
  expect(asked.length).toBe(2);
  expect(asked.every((r) => r.key_ok && r.auth === 'bearer' && r.path === '/responses')).toBe(true);
});

test('an admin sets up a Gemini provider, and a person gives an agent a task beside a desktop on it @app', async ({ page }) => {
  test.setTimeout(120_000);
  // Gemini's clicks are in its 0–999 grid: (500, 500) is the screen's middle.
  const vendor = await startVendor(['click', 500, 500, '+', 'type', 'salsa', '+', 'key', 'Return', '+', 'screenshot', 'say', 'Done.', 'done'], [], 'gemini');
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  await page.goto(appUrl('admin/providers'));
  await page.getByTestId('app-providers-add').click();
  const dialog = page.getByTestId('app-providers-edit-dialog');
  await dialog.getByTestId('app-providers-edit-more-summary').click();
  await dialog.getByTestId('app-providers-edit-name').fill(name);
  await dialog.getByTestId('app-providers-edit-kind').selectOption('gemini');
  await expect(dialog.getByTestId('app-providers-edit-model')).toHaveValue('gemini-3.8-flash');
  await expect(dialog.getByTestId('app-providers-edit-url')).toHaveValue('https://generativelanguage.googleapis.com');
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-edit-key').press('Enter');
  await expect(page.getByTestId('app-providers-status')).toHaveText(`${name} is set up.`);
  await expect(page.getByTestId(`app-providers-kind-${name}`)).toHaveText('Gemini');
  await expect(page.getByTestId(`app-providers-model-${name}`)).toHaveText('gemini-3.8-flash');

  const agent = await startTask(page, desk.target, name, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${name} (gemini-3.8-flash): Type salsa in the window`);
  const steps = agent.getByTestId('salsa-agent-steps');
  await expect(steps.getByTestId('salsa-agent-step-action').filter({ hasText: 'type “salsa”' })).toHaveText(
    'It does: click at (500, 500), type “salsa”, press enter',
    { timeout: 30_000 },
  );
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  const asked = vendorRequests(vendor);
  expect(asked.length).toBe(2);
  expect(asked.every((r) => r.key_ok && r.auth === 'x-goog-api-key' && r.path === '/v1beta/interactions')).toBe(true);
});

test('an act held on a prod desktop waits, and the person confirms it in place @app', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  desktops.push(desk);

  const agent = await startTask(page, desk.target, name, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Waiting for you to confirm an action.', { timeout: 30_000 });
  // The held action is a card under the steps: what the agent will do and where in plain words,
  // the held call as the policy saw it in its details, and no step of its own until it is decided.
  const held = agent.getByTestId('salsa-agent-held');
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Waiting for you');
  await expect(held.getByTestId('salsa-agent-held-what')).toHaveText(`Click at (683, 384), type “salsa”, press Return on ${desk.target}`);
  await expect(held.getByTestId('salsa-agent-held-raw')).toBeHidden();
  await held.getByText('Details').click();
  await expect(held.getByTestId('salsa-agent-held-raw')).toHaveText(new RegExp(`^keyboard: .* on ${desk.target}$`));
  await expect(agent.getByTestId('salsa-agent-step-confirmation')).toHaveCount(0);
  await held.getByTestId('salsa-agent-confirm').click();
  await expect(agent.getByTestId('salsa-agent-step-decided')).toHaveText('You confirmed it.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-confirmation')).toHaveCount(0);
  await expect(held).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-confirm')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-result').filter({ hasText: 'done' })).toHaveCount(1);
});

test('a person stops a run while the model thinks, and starts a new task @app', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  const agent = await startTask(page, desk.target, name, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-step-session')).toBeVisible({ timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-watch')).toBeVisible();
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);

  // In a small window the panel is short, and what is above its steps is short too: the panel
  // itself doesn't scroll (its state and Stop stay on it), and the steps have more than the
  // least their list is ever given (8rem), with the run's provider and target on one line.
  await page.setViewportSize({ width: 800, height: 600 });
  await expect.poll(() => agent.evaluate((e) => e.scrollHeight - e.clientHeight)).toBeLessThanOrEqual(1);
  const small = await agent.evaluate((e) => {
    // The panel's pieces are the element's, in its shadow root.
    const height = (testId: string) => e.querySelector('salsa-agent')?.shadowRoot?.querySelector(`[data-testid="${testId}"]`)?.getBoundingClientRect().height ?? 0;
    return { panel: e.getBoundingClientRect().height, log: height('salsa-agent-log'), task: height('salsa-agent-run-task'), rem: parseFloat(getComputedStyle(document.documentElement).fontSize) };
  });
  expect(small.log, JSON.stringify(small)).toBeGreaterThan(8 * small.rem + 8);
  expect(small.task, JSON.stringify(small)).toBeLessThan(2 * small.rem);
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveText(name);
  await expect(agent.getByTestId('salsa-agent-run-task')).toHaveAttribute('title', `On ${name} (claude-opus-5-5): Type salsa in the window`);
  // (With a run, the head's first piece is its state: the heading is a screen reader's alone.)
  await expect(agent.getByRole('heading', { name: 'Agent' })).toHaveCount(1);
  await expect(agent.getByTestId('salsa-agent-state')).toBeInViewport({ ratio: 1 });
  await expect(agent.getByTestId('salsa-agent-stop')).toBeInViewport({ ratio: 1 });

  await agent.getByTestId('salsa-agent-stop').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 5_000 });
  await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveText('Ended: Stopped by you');
  await expect(agent.getByTestId('salsa-agent-stop')).toHaveCount(0);
  // New task: the task box again, with the focus in it.
  await agent.getByTestId('salsa-agent-again').click();
  await expect(agent.getByTestId('salsa-agent-task')).toBeFocused();
});

test('New task reads the providers again: one set up while a run went on is offered, one removed is not @app', async ({ page }) => {
  test.setTimeout(120_000);
  const vendor = await startVendor(undefined, ['0:/nonexistent/never']);
  vendors.push(vendor);
  const name = providerName();
  const gone = providerName();
  providers.push(name, gone);
  await setUpProvider(page, name, vendor);
  await setUpProvider(page, gone, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  const agent = await startTask(page, desk.target, name, 'Type salsa in the window');
  await expect(agent.getByTestId('salsa-agent-stop')).toBeVisible({ timeout: 30_000 });
  // While the run goes on, an admin sets up a provider and removes another (the API: the panel
  // stays shown, so nothing but New task reads them again).
  const added = providerName();
  providers.push(added);
  await setUpProvider(page, added, vendor);
  await removeProvider(page, gone);
  await agent.getByTestId('salsa-agent-stop').click();
  await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveText('Ended: Stopped by you');

  // New task offers the providers as they are now, with no reload, and keeps the one chosen.
  await agent.getByTestId('salsa-agent-again').click();
  await expect(agent.getByTestId('salsa-agent-task')).toBeFocused();
  const select = agent.getByTestId('salsa-agent-provider');
  await expect(select.locator(`option[value="${added}"]`)).toHaveCount(1);
  await expect(select.locator(`option[value="${gone}"]`)).toHaveCount(0);
  await expect(select).toHaveValue(name);
});

test("a long run's steps scroll in the panel: the session keeps its size, and a confirmation comes into view @app", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1280, height: 800 });
  const transcript = transcriptFile(longTranscript(14));
  try {
    const vendor = await startVendor(transcript.path);
    vendors.push(vendor);
    const name = providerName();
    providers.push(name);
    await setUpProvider(page, name, vendor);
    const desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
    desktops.push(desk);

    // The panel open beside the desktop, before any run: the sizes a run must leave alone.
    await page.goto(appUrl());
    await openFromHome(page, desk.target);
    const p = panel(page, desk.target);
    await panelOpen(p);
    await p.getByTestId('app-session-agent').click();
    const agent = p.getByTestId('app-agent-panel');
    await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
    const screen = p.getByTestId('app-session-desktop');
    const sizes = async () => ({
      screen: await screen.boundingBox(),
      panel: (await agent.boundingBox())?.height,
      page: await page.evaluate(() => document.documentElement.scrollHeight),
    });
    const before = await sizes();
    expect(before.screen).not.toBeNull();
    // The panel is as tall as the session beside it.
    expect(Math.abs((before.panel ?? 0) - (before.screen?.height ?? 0))).toBeLessThanOrEqual(1);

    // Fourteen looks, each two steps, then a click that the prod desktop holds.
    await chooseProvider(agent, name);
    await agent.getByTestId('salsa-agent-task').fill('Click the window once it has drawn');
    await agent.getByTestId('salsa-agent-start').click();
    const confirm = agent.getByTestId('salsa-agent-confirm');
    await expect(confirm).toBeVisible({ timeout: 90_000 });
    await expect(agent.getByTestId('salsa-agent-step-model')).toHaveCount(15);

    // Nothing grew: not the session, not the panel, not the page. The steps scroll in their list,
    // which is at its end, and Confirm is on the screen with no scroll of the page.
    expect(await sizes()).toEqual(before);
    const log = agent.getByTestId('salsa-agent-log');
    const list = await log.evaluate((e) => ({ scroll: e.scrollHeight, top: e.scrollTop, client: e.clientHeight }));
    expect(list.scroll).toBeGreaterThan(list.client + 100);
    expect(list.scroll - list.top - list.client).toBeLessThanOrEqual(1);
    await expect(confirm).toBeInViewport({ ratio: 1 });
    await expect(agent.getByTestId('salsa-agent-decline')).toBeInViewport({ ratio: 1 });
    expect(await page.evaluate(() => window.scrollY)).toBe(0);

    // Confirmed from wherever the person had scrolled to, the list follows the run to its end.
    await log.evaluate((e) => {
      e.scrollTop = 0;
    });
    await confirm.click();
    await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
    await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveText('Ended');
    await expect(agent.getByTestId('salsa-agent-step-ended')).toBeInViewport({ ratio: 1 });
    expect(await sizes()).toEqual(before);
  } finally {
    rmSync(transcript.dir, { recursive: true, force: true });
  }
});

test('the provider dialog saves on Enter, and asks for the key again in a sentence when the base URL is new @app', async ({ page }) => {
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);

  // A new provider, with the keyboard's Enter in a field: first what is missing, then the save.
  await page.goto(appUrl('admin/providers'));
  await page.getByTestId('app-providers-add').click();
  const dialog = page.getByTestId('app-providers-edit-dialog');
  await dialog.getByTestId('app-providers-edit-more-summary').click();
  await dialog.getByTestId('app-providers-edit-name').fill(name);
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
  await dialog.getByTestId('app-providers-edit-url').press('Enter');
  await expect(dialog.getByRole('alert')).toHaveText('A new provider needs its API key.');
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-edit-key').press('Enter');
  await expect(page.getByTestId('app-providers-status')).toHaveText(`${name} is set up.`);
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId(`app-providers-change-${name}`)).toBeFocused();

  // At 1280 px the row's buttons (Change, and the menu that has Remove) are on the page with no
  // sideways scroll, and neither its model nor its base URL is broken into lines (its roles and its
  // key's date wrap as words do).
  await page.setViewportSize({ width: 1280, height: 800 });
  const change = page.getByTestId(`app-providers-change-${name}`);
  const menu = await page.getByTestId(`app-providers-actions-${name}`).boundingBox();
  // The table's box on the page: what is past its right edge needs a sideways scroll.
  const shown = await page.getByTestId('app-providers-table').locator('xpath=..').boundingBox();
  expect(menu, "the row's menu is drawn").not.toBeNull();
  expect(shown, "the table's box").not.toBeNull();
  expect((shown?.x ?? 0) + (shown?.width ?? 0), "the right edge of the table's box").toBeLessThanOrEqual(1280);
  expect((menu?.x ?? 0) + (menu?.width ?? 0), "the right edge of the row's menu").toBeLessThanOrEqual((shown?.x ?? 0) + (shown?.width ?? 0));
  // It has no role, and --dev's one user may use every provider: the page says who can, and warns of nothing.
  await expect(page.getByTestId('app-providers-table').getByRole('columnheader', { name: 'Who can use it' })).toBeVisible();
  await expect(page.getByTestId(`app-providers-roles-${name}`)).toHaveText('You (dev mode)');
  await expect(page.getByTestId(`app-providers-roles-${name}`)).not.toHaveClass(/ds-pill/);
  await expect(page.getByTestId('app-providers-roles-hint')).toHaveCount(0);
  for (const cell of ['model', 'url']) {
    // Its lines: the tops of its boxes (a long word's pieces, which may break between them, are
    // boxes of their own on one line).
    const lines = await page.getByTestId(`app-providers-${cell}-${name}`).evaluate((e) => new Set(Array.from(e.getClientRects(), (r) => Math.round(r.top))).size);
    expect(lines, `the lines of the provider's ${cell}`).toBe(1);
  }

  // A change of the base URL alone: the key is asked for again, in a whole sentence, and nothing
  // was sent.
  const puts: string[] = [];
  page.on('request', (r) => {
    if (r.method() === 'PUT' && r.url().includes('/api/v1/admin/providers/')) puts.push(r.url());
  });
  await change.click();
  await expect(dialog.getByTestId('app-providers-edit-model')).toBeFocused();
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}/gateway`);
  await dialog.getByTestId('app-providers-edit-url').press('Enter');
  await expect(dialog.getByRole('alert')).toHaveText('Enter the key again: Salsa never sends a saved key to a new address or CA.');
  await expect(dialog.getByTestId('app-providers-edit-key')).toHaveAttribute('aria-invalid', 'true');
  expect(puts).toEqual([]);
  // With the key, Enter saves the change.
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-edit-key').press('Enter');
  await expect(page.getByTestId('app-providers-status')).toHaveText(`Changed ${name}.`);
  await expect(page.getByTestId(`app-providers-url-${name}`)).toHaveText(`http://127.0.0.1:${vendor.port}/gateway`);
  expect(puts.length).toBe(1);

  // The server's own refusal (another client's change, with no key) is the same sentence: the
  // dialog sends what it has when the list it read already had the new address.
  const sent = await page.request.put(`${salsaUrl()}/api/v1/admin/providers/${name}`, {
    headers: { 'if-match': '*', 'sec-fetch-site': 'same-origin' },
    data: { kind: 'anthropic', model: 'claude-opus-5-5', base_url: `http://127.0.0.1:${vendor.port}/other`, roles: [], run_tokens: 2_000_000 },
  });
  expect(sent.status()).toBe(400);
  expect((await sent.json()).errors).toEqual([{ in: 'body', name: '/key', detail: 'is required to change the base URL or the CA certificates: a kept key is never sent to a new address, or through a new trust' }]);
});

test('the provider dialog takes CA certificates in PEM, refuses what is not one at the field, and asks for the key again when they change @app', async ({ page }) => {
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  const ca = privateCa();
  scratch.push(ca.dir);

  await page.goto(appUrl('admin/providers'));
  await page.getByTestId('app-providers-add').click();
  const dialog = page.getByTestId('app-providers-edit-dialog');
  await dialog.getByTestId('app-providers-edit-more-summary').click();
  await dialog.getByTestId('app-providers-edit-name').fill(name);
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  const field = dialog.getByTestId('app-providers-edit-ca');
  await expect(dialog.getByRole('textbox', { name: 'CA certificates (optional)' })).toBeVisible();
  // Not PEM: refused at the field before anything is sent.
  const puts: string[] = [];
  page.on('request', (r) => {
    if (r.method() === 'PUT' && r.url().includes('/api/v1/admin/providers/')) puts.push(r.url());
  });
  await field.fill('a gateway.example.test certificate');
  await dialog.getByTestId('app-providers-save').click();
  await expect(dialog.getByTestId('app-providers-edit-ca-error')).toHaveText('Paste the CA’s certificate in PEM (-----BEGIN CERTIFICATE-----).');
  await expect(field).toHaveAttribute('aria-invalid', 'true');
  expect(puts).toEqual([]);
  // A block that holds no certificate: the server's reason, at the field.
  await field.fill('-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n');
  await dialog.getByTestId('app-providers-save').click();
  await expect(dialog.getByTestId('app-providers-edit-ca-error')).toContainText("the CA certificates' block 1 isn't a CA's certificate");
  await expect(dialog).toBeVisible();
  // A private key pasted by mistake is refused, never kept.
  await field.fill(`${ca.pem}${ca.key}`);
  await dialog.getByTestId('app-providers-save').click();
  await expect(dialog.getByTestId('app-providers-edit-ca-error')).toContainText('PRIVATE KEY block: give the CA');
  // The CA's certificate: saved, and shown again when the provider is changed.
  await field.fill(ca.pem);
  await dialog.getByTestId('app-providers-save').click();
  await expect(page.getByTestId('app-providers-status')).toHaveText(`${name} is set up.`);
  await page.getByTestId(`app-providers-change-${name}`).click();
  await expect(field).toHaveValue(ca.pem);
  // Cleared, with no key: the key is asked for again, and nothing is sent.
  const before = puts.length;
  await field.fill('');
  await dialog.getByTestId('app-providers-save').click();
  await expect(dialog.getByRole('alert')).toHaveText('Enter the key again: Salsa never sends a saved key to a new address or CA.');
  expect(puts.length).toBe(before);
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-save').click();
  await expect(page.getByTestId('app-providers-status')).toHaveText(`Changed ${name}.`);
  await expect(page.getByTestId(`app-providers-change-${name}`)).toBeFocused();
});

test('the provider dialog refuses CA certificates over 64 KiB at the field, and says a refusal of no field in the dialog @app', async ({ page }) => {
  const vendor = await startVendor();
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  const ca = privateCa();
  scratch.push(ca.dir);
  await setUpProvider(page, name, vendor);
  const puts: string[] = [];
  page.on('request', (r) => {
    if (r.method() === 'PUT' && r.url().includes('/api/v1/admin/providers/')) puts.push(r.url());
  });
  // A whole system bundle pasted (here, the CA's certificate over and over, past 64 KiB): refused
  // at the field with what to do instead, before anything is sent, in either dialog.
  const bundle = ca.pem.repeat(Math.ceil(70_000 / ca.pem.length));
  const said = 'Over 64 KiB: paste the private CA alone, or use salsa provider set --ca-file (it drops the web PKI’s).';
  await page.goto(appUrl('admin/providers'));
  await page.getByTestId('app-providers-add').click();
  const dialog = page.getByTestId('app-providers-edit-dialog');
  await dialog.getByTestId('app-providers-edit-more-summary').click();
  await dialog.getByTestId('app-providers-edit-name').fill(providerName());
  await dialog.getByTestId('app-providers-edit-url').fill(`http://127.0.0.1:${vendor.port}`);
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-edit-ca').fill(bundle);
  await dialog.getByTestId('app-providers-save').click();
  await expect(dialog.getByTestId('app-providers-edit-ca-error')).toHaveText(said);
  await dialog.getByTestId('app-providers-cancel').click();
  await page.getByTestId(`app-providers-change-${name}`).click();
  await expect(dialog).toBeVisible();
  const field = dialog.getByTestId('app-providers-edit-ca');
  await field.fill(bundle);
  await dialog.getByTestId('app-providers-edit-key').fill(vendor.key);
  await dialog.getByTestId('app-providers-save').click();
  await expect(dialog.getByTestId('app-providers-edit-ca-error')).toHaveText(said);
  await expect(field).toHaveAttribute('aria-invalid', 'true');
  expect(puts).toEqual([]);
  // A model's name over the server's 128 bytes: refused at its field, before anything is sent.
  await field.fill('');
  const model = dialog.getByTestId('app-providers-edit-model');
  await model.fill('m'.repeat(129));
  await dialog.getByTestId('app-providers-save').click();
  const modelError = dialog.locator('#app-providers-edit-model-error');
  await expect(modelError).toHaveText('At most 128 characters, with no spaces.');
  await expect(model).toHaveAttribute('aria-invalid', 'true');
  const danger = await modelError.evaluate((e) => getComputedStyle(e).color);
  expect(puts).toEqual([]);
  // A body the server refuses as a whole (roles past its most): said in the Change dialog, which
  // has no Name field to say it at, as an error (the danger colour), and the dialog stays open.
  await model.fill('claude-opus-5-5');
  await dialog.getByTestId('app-providers-edit-roles').fill('r'.repeat(80_000));
  await dialog.getByTestId('app-providers-save').click();
  const alert = dialog.getByTestId('app-providers-edit-error');
  await expect(alert).toContainText('73728 bytes');
  await expect(alert).toHaveAttribute('role', 'alert');
  await expect(alert).toHaveCSS('border-top-color', danger);
  expect(puts.length).toBe(1);
  // Put right, it saves.
  await dialog.getByTestId('app-providers-edit-roles').fill('');
  await dialog.getByTestId('app-providers-save').click();
  await expect(page.getByTestId('app-providers-status')).toHaveText(`Changed ${name}.`);
  await expect(page.getByTestId(`app-providers-change-${name}`)).toBeFocused();
});

test("the panel reads the providers again when its tab comes back, and says the server's reason for a refused start @app", async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const p = panel(page, desk.target);
  await panelOpen(p);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await expect(agent).toBeVisible();
  // The panel has read its providers (whichever other tests have just now): the task box, or
  // that there is none.
  await expect(agent.getByTestId('salsa-agent-task').or(agent.getByTestId('salsa-agent-no-provider'))).toBeVisible();

  // An admin sets up two providers while this tab is open, and the person looks elsewhere.
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-hold-'));
  scratch.push(held);
  const hold = path.join(held, 'go');
  const vendor = await startVendor(undefined, [`0:${hold}`]);
  vendors.push(vendor);
  const first = providerName();
  const second = providerName();
  providers.push(first, second);
  await setUpProvider(page, first, vendor);
  await setUpProvider(page, second, vendor);
  await page.getByTestId('app-nav-targets').click();
  await expect(page.getByTestId('app-home')).toBeVisible();
  await expect(agent).toBeHidden();
  // Back in the tab, the panel offers both, with no reload of the page.
  await openFromHome(page, desk.target);
  await expect(agent).toBeVisible();
  const select = agent.getByTestId('salsa-agent-provider');
  await expect(select.locator(`option[value="${first}"]`)).toHaveCount(1);
  await expect(select.locator(`option[value="${second}"]`)).toHaveCount(1);
  // The one chosen stays chosen when the panel is closed and opened again.
  await select.selectOption(second);
  await p.getByTestId('app-session-agent').click();
  await expect(agent).toBeHidden();
  await p.getByTestId('app-session-agent').click();
  await expect(agent).toBeVisible();
  await expect(select).toHaveValue(second);

  // A start the server refuses for no field's fault (as at the most runs a person may have
  // going, which the server's own tests reach): the panel says the server's reason.
  let refusals = 0;
  await page.route(
    (url) => url.pathname === '/api/v1/runs',
    (route) => {
      if (route.request().method() !== 'POST' || refusals > 0) return route.continue();
      refusals += 1;
      return route.fulfill({
        status: 400,
        contentType: 'application/problem+json',
        body: JSON.stringify({
          type: 'about:blank',
          title: 'Bad Request',
          status: 400,
          detail: 'you have 16 runs going, the most at once: stop one, or wait for one to end',
          code: 'invalid_request',
          retryable: false,
          errors: null,
        }),
      });
    },
  );
  await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('You have 16 runs going, the most at once: stop one, or wait for one to end.');
  await expect(agent.getByTestId('salsa-agent-task')).toHaveValue('Type salsa in the window');

  // Started again, it runs. Then its run is gone from the server (a restart ends the server's
  // runs: here, every read of its events from now on is answered as that one would be): the
  // panel says so and shows the task box again, where it kept saying Working.
  let gone = false;
  await page.route(
    (url) => /^\/api\/v1\/runs\/[^/]+\/events$/.test(url.pathname),
    (route) =>
      gone
        ? route.fulfill({
            status: 404,
            contentType: 'application/problem+json',
            body: JSON.stringify({ type: 'about:blank', title: 'Not Found', status: 404, detail: 'no such run', code: 'not_found', retryable: false, errors: null }),
          })
        : route.continue(),
  );
  await agent.getByTestId('salsa-agent-start').click();
  await expect(agent.getByTestId('salsa-agent-step-session')).toBeVisible({ timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-stop')).toBeVisible();
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);
  // The read in flight ends with the run's next event (the model's answer, let go now); the read
  // after it is the first that finds the run gone.
  gone = true;
  writeFileSync(hold, '');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('That agent is no longer on the server. Give the task again.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-task')).toBeVisible();
  await expect(agent.getByTestId('salsa-agent-stop')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-steps')).toHaveCount(0);
});
