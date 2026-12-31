// A run's agent asks for a person, on the --dev server: the model calls
// the runner's ask_person; the agent panel shows the request as a step, its words as text, and says
// it asks for the person; they take over from the panel, type on the desktop, and hand back; the
// model hears what they did, with the screen, and the run goes on to its end. While it waits, the
// runs view (another page) lists it under Need you, with the request's words as text.
//
// The suite runs three times over on several workers against one server: every provider, target
// and session is the test's own.

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel, panelOpen, panelPoint } from './app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, focused, typeKeys } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, vendorRequests, writeTranscript } from './app-runs-helpers.ts';

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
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

test("a run's agent asks for a person: the panel shows it, the person takes over and hands back, and the run goes on @app", async ({ page }) => {
  test.setTimeout(150_000);
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-ask-'));
  scratch.push(dir);
  const reason = '<b>Sign in</b> to the test bank, please';
  const transcript = path.join(dir, 'ask.json');
  writeTranscript(transcript, ['say', 'I need you to sign in.', 'ask_person', 'login', reason, 'say', 'Signed in; the bank is open.', 'done']);
  // The model's answer after the hand-back waits until the test has seen the hand-back: it ends
  // the run, which closes the session and its tab's lease bar.
  const after = path.join(dir, 'after');
  const vendor = await startVendor(transcript, [`1:${after}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);

  await page.goto(appUrl());
  await openFromHome(page, desk.target);
  const p = panel(page, desk.target);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill('Open the test bank');
  await agent.getByTestId('salsa-agent-start').click();
  const session = agent.getByTestId('salsa-agent-step-session');
  await expect(session).toBeVisible({ timeout: 30_000 });
  const handle = (await session.locator('.text').textContent()) ?? '';
  expect(handle).toMatch(/^sh-[0-9a-f]{24}$/);

  // The request is a step: Salsa's sentence, then the agent's words as text, its markup shown.
  const request = agent.getByTestId('salsa-agent-step-lease');
  await expect(request).toHaveCount(1, { timeout: 30_000 });
  await expect(request.locator('.label')).toHaveText('It asks you:');
  await expect(request.locator('.text')).toHaveText('The agent asks you to sign in.');
  await expect(request.getByTestId('salsa-agent-request-reason')).toHaveText(reason);
  await expect(request.locator('b')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It asks for you.');
  await expect(agent.getByTestId('salsa-agent-hand-back')).toBeVisible();
  expect(vendorRequests(vendor).length).toBe(1);

  // The runs view, in another page that sees only this test's runs: the run needs the person, for
  // its request, whose words are text; the banner counts it.
  const runs = await page.context().newPage();
  await onlyRunsOn(runs, new Set([desk.target]), new Set([name]));
  await runs.goto(appUrl('runs'));
  const needs = runs.getByTestId('app-runs-needs');
  const asking = needs.locator(`[data-testid="app-runs-run"][data-target="${desk.target}"]`);
  await expect(asking).toHaveCount(1, { timeout: 15_000 });
  await expect(needs.getByTestId('app-runs-needs-heading')).toHaveText('Waiting for you (1)');
  await expect(asking.getByTestId('app-runs-run-state')).toHaveText(`The agent asks you to sign in. In the agent’s words (Salsa hasn’t checked them): ${reason}`);
  await expect(asking.getByTestId('app-runs-run-request')).toHaveText(reason);
  await expect(asking.locator('b')).toHaveCount(0);
  await expect(asking.getByTestId('app-runs-run-watch')).toBeVisible();
  await expect(runs.getByTestId('app-nav-runs-badge')).toHaveText('1');
  // Home's Needs you says the same: the request in the agent's words, then where (it
  // said "It asks you: on TARGET", the words missing), with Watch.
  await runs.goto(appUrl());
  const need = runs.getByTestId('app-home-needs').getByTestId('app-runs-run').filter({ hasText: 'Open the test bank' });
  await expect(need.getByTestId('app-runs-run-state')).toHaveText(`The agent asks you to sign in. In the agent’s words (Salsa hasn’t checked them): ${reason}`, { timeout: 15_000 });
  await expect(need.getByTestId('app-runs-run-request')).toHaveText(reason);
  await expect(need.locator('b')).toHaveCount(0);
  await expect(need.getByTestId('app-runs-run-target')).toHaveText(desk.target);
  await expect(need.getByTestId('app-runs-run-watch')).toHaveText('Watch');
  await runs.close();

  // Take over, from the panel: the session's tab opens and takes control; the keyboard is its.
  await agent.getByTestId('salsa-agent-take-over').click();
  const w = panel(page, `join.${handle}`);
  await expect(page.getByTestId(`app-tab-join.${handle}`)).toHaveAttribute('aria-selected', 'true');
  // Named by its target and the run's task, not its id.
  await expect(page.getByTestId(`app-tab-join.${handle}`).locator('.ds-tab-label')).toHaveText(`${desk.target} (Open the test bank)`, { timeout: 15_000 });
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await expect(w.getByTestId('app-lease-request-reason')).toHaveText(reason);
  await expect(page.getByTestId(`app-tab-join.${handle}`)).not.toContainText('waiting for you');
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  const at = await panelPoint(w, 200, 100);
  await page.mouse.click(at.x, at.y);
  await typeKeys(page, 'echo signed > signed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(desk.vnc, 'signed.txt', 'signed', 10_000);

  // Hand back, in the tab, with a word for the agent: the request ends, and the model hears what the
  // person did, then their words. The bar says so before.
  await expect(w.getByTestId('app-lease-hears')).toHaveText('When you hand back, the agent sees the screen and how much you typed, not what you typed.');
  await w.getByTestId('app-lease-note').fill('Signed in as alice.');
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await expect(w.getByTestId('app-lease-request')).toHaveCount(0);
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  writeFileSync(after, '');
  await page.getByTestId(`app-tab-${desk.target}`).click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-model').last()).toContainText('Signed in; the bank is open.');
  await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveText('Ended');
  await expect(agent.getByTestId('salsa-agent-step-lease')).toHaveText([
    /^It asks you: The agent asks you to sign in\./,
    'Control: A person took over: the agent waits for the hand-back.',
    'Control: Handed back: the agent acts again.',
  ]);
  const asked = readFileSync(vendor.log, 'utf8').trim().split('\n').map((l) => JSON.parse(l) as { body: { tools: { name?: string }[]; messages: { content: unknown }[] } });
  expect(asked[0]?.body.tools.map((t) => t.name)).toContain('ask_person');
  const result = JSON.stringify(asked[1]?.body.messages[2]?.content);
  expect(result).toContain('toolu_0_0');
  expect(result).toContain('The person took over and has handed the computer back');
  expect(result).toContain('png:');
  expect(result).toContain('Signed in as alice.');
});
