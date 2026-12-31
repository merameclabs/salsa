// The lease in the app, on the --dev server: a person pauses a run's agent from
// the agent panel, takes over its desktop in a workspace tab of its own and types there, hands it
// back, and the run goes on to its end, the model told that a person took control, and the tab
// says how it ended, with its steps; and an MCP agent's desktop, watched in
// a workspace tab, asks for a person (`request_human`): the tab shows its request as text and says
// it needs them, the person takes over (the agent's calls refused) and hands back, which ends the
// request.
//
// The suite runs three times over on several workers against one server: every provider, target
// and session is the test's own.

import { randomBytes } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel, panelElement, panelOpen, panelPoint } from './app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, focused, rest, typeKeys } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, devMcp, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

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

test("a person pauses a run's agent, takes over its desktop in the workspace, hands it back, and the run goes on @app", async ({ page }) => {
  test.setTimeout(150_000);
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-hold-'));
  scratch.push(held);
  const hold = path.join(held, 'go');
  const after = path.join(held, 'after');
  // The model thinks until the person has the desktop, and after the hand-back until the test has
  // seen it: the run's next answer ends it, which closes the session and its tab's lease bar.
  const vendor = await startVendor(undefined, [`0:${hold}`, `1:${after}`]);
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
  await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
  await agent.getByTestId('salsa-agent-start').click();
  const session = agent.getByTestId('salsa-agent-step-session');
  await expect(session).toBeVisible({ timeout: 30_000 });
  const handle = (await session.locator('.text').textContent()) ?? '';
  expect(handle).toMatch(/^sh-[0-9a-f]{24}$/);
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);

  // Pause, from the panel: the step says so, and the panel offers Take over and Hand back.
  await agent.getByTestId('salsa-agent-pause').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Paused.');
  await expect(agent.getByTestId('salsa-agent-step-lease').last()).toHaveText('Control: Paused: no one acts on the session.');
  await expect(agent.getByTestId('salsa-agent-log')).toBeFocused();
  await expect(agent.getByTestId('salsa-agent-pause')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-hand-back')).toBeVisible();

  // Take over: the session's own tab opens, watching, and takes control; the keyboard is its.
  await agent.getByTestId('salsa-agent-take-over').click();
  const w = panel(page, `join.${handle}`);
  await expect(page.getByTestId(`app-tab-join.${handle}`)).toHaveAttribute('aria-selected', 'true');
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await expect(w.getByTestId('app-lease-take-over')).toHaveCount(0);
  await expect(w.getByTestId('app-lease-pause')).toHaveCount(0);
  await expect.poll(() => focused(page)).toBe('app-session-desktop');

  // The model answers now: its act is refused, and nothing of it reaches the desktop. The
  // person's own keys do.
  writeFileSync(hold, '');
  const at = await panelPoint(w, 200, 100);
  await page.mouse.click(at.x, at.y);
  await typeKeys(page, 'echo taken > taken.txt');
  await page.keyboard.press('Enter');
  await fileHolds(desk.vnc, 'taken.txt', 'taken', 10_000);

  // Hand back, in the tab: the agent acts again, and the run goes on to its end.
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await expect(w.getByTestId('app-lease')).toBeFocused();
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  writeFileSync(after, '');
  // The run ends, and its session under the person: the tab says how the
  // run ended and what the agent said, and leads to its steps, with the keyboard; no Reopen, which
  // would join a session that is gone.
  const end = w.getByTestId('app-session-ended');
  await expect(end.getByTestId('app-session-ended-title')).toHaveText(`The agent’s run on ${desk.target} has ended.`, { timeout: 30_000 });
  await expect(end.getByTestId('app-session-ended-said')).toHaveText('It said: Done.');
  await expect(end.getByTestId('app-session-reconnect')).toHaveCount(0);
  await expect(end.getByTestId('app-session-steps')).toBeFocused();
  // See its steps: beside the session's recording, each with its time.
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/\/app\/recordings\/s-[0-9a-f]{24}\?run=ru-[0-9a-f]{24}$/);
  const steps = page.getByTestId('app-recording-run');
  await expect(steps.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(steps.getByTestId('salsa-agent-step-lease')).toHaveText([
    /^\d.*Control: Paused: no one acts on the session\.\s*$/,
    /^\d.*Control: A person took over: the agent waits for the hand-back\.\s*$/,
    /^\d.*Control: Handed back: the agent acts again\.\s*$/,
  ]);
  // The call the take-over refused: a person decided, nothing failed, said in words with its code
  // on `data-code`.
  const revoked = steps.locator('[data-testid="salsa-agent-step-result"][data-code="control_revoked"]');
  await expect(revoked).toHaveCount(1);
  await expect(revoked).toHaveText(/Not run: A person is in control, so the agent waits until they hand back\.\s*$/);
  // The model heard that a person took control, with the screen then.
  const asked = readFileSync(vendor.log, 'utf8').trim().split('\n');
  expect(asked.length).toBe(2);
  expect(asked[1]).toContain('Not run: a person took control');
});

test("the panel's Take over takes over in the session's tab when it is already open, and Watch only watches @app", async ({ page }) => {
  // The panel's Take over left a request that only a newly opened tab read. With
  // the tab open, Take over did nothing; and the request it left made the tab that Watch opened
  // later take the agent's desktop.
  test.setTimeout(150_000);
  const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-hold-'));
  scratch.push(held);
  // The model thinks until the run is stopped.
  const vendor = await startVendor(undefined, [`0:${path.join(held, 'never')}`]);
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
  await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
  await agent.getByTestId('salsa-agent-start').click();
  const session = agent.getByTestId('salsa-agent-step-session');
  await expect(session).toBeVisible({ timeout: 30_000 });
  const handle = (await session.locator('.text').textContent()) ?? '';
  expect(handle).toMatch(/^sh-[0-9a-f]{24}$/);
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);
  const tab = page.getByTestId(`app-tab-join.${handle}`);
  const targetTab = page.getByTestId(`app-tab-${desk.target}`);
  const w = panel(page, `join.${handle}`);
  const steps = agent.getByTestId('salsa-agent-step-lease');
  const paused = 'Control: Paused: no one acts on the session.';
  const taken = 'Control: A person took over: the agent waits for the hand-back.';
  const back = 'Control: Handed back: the agent acts again.';

  // The first Take over opens the tab, which takes over; the panel hands back.
  await agent.getByTestId('salsa-agent-take-over').click();
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await targetTab.click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('You’re in control of its desktop.');
  await agent.getByTestId('salsa-agent-hand-back').click();
  await expect(steps).toHaveText([taken, back]);
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');

  // With the tab open, Take over selects it, and it takes over.
  await agent.getByTestId('salsa-agent-take-over').click();
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await expect.poll(() => focused(page)).toBe('app-session-desktop');
  await targetTab.click();
  await agent.getByTestId('salsa-agent-hand-back').click();
  await expect(steps).toHaveText([taken, back, taken, back]);

  // The tab closed, Watch opens it again, watching: the person pauses it there, and no take-over
  // came first.
  await tab.click();
  await w.getByTestId('app-session-menu').click();
  await w.getByTestId('app-session-close').click();
  await expect(tab).toHaveCount(0);
  await targetTab.click();
  await agent.getByTestId('salsa-agent-watch').click();
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.', { timeout: 15_000 });
  await expect(w.getByTestId('app-lease-pause')).toHaveText('Pause');
  await w.getByTestId('app-lease-pause').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('Paused: no one is in control.');
  // What lets a paused agent go on says so: nothing was taken, so there is nothing to hand back.
  await expect(w.getByTestId('app-lease-hand-back')).toHaveText('Resume');
  await targetTab.click();
  await expect(steps).toHaveText([taken, back, taken, back, paused]);

  await agent.getByTestId('salsa-agent-stop').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 30_000 });
});

test("an MCP agent's desktop, watched in a tab, asks for a person; they take over and hand back @app", async ({ page }) => {
  test.setTimeout(120_000);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  const opened = await rest(page, 'POST', '/sessions', { target: desk.target, open_key: `lease-${randomBytes(4).toString('hex')}` });
  expect(opened.status).toBe(201);
  const handle = opened.body['handle'] as string;
  try {
    await page.goto(appUrl(`sessions/${handle}?kind=desktop`));
    const w = panel(page, `join.${handle}`);
    await panelOpen(w);
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect(w.getByTestId('app-lease-pause')).toBeVisible();
    await expect(w.getByTestId('app-lease-hand-back')).toHaveCount(0);
    await expect(w.getByTestId('app-lease-request')).toHaveCount(0);

    // The agent asks for a person: the request, as text, and the tab says it needs them.
    const reason = '<b>Sign in</b> to the test bank';
    const asked = await devMcp(page, 'request_human', { handle, kind: 'login', reason });
    expect(asked.isError, JSON.stringify(asked.sc)).toBe(false);
    await expect(w.getByTestId('app-lease-request-what')).toHaveText('The agent asks you to sign in.');
    await expect(w.getByTestId('app-lease-request-label')).toHaveText('In the agent’s words (Salsa hasn’t checked them):');
    await expect(w.getByTestId('app-lease-request-reason')).toHaveText(reason);
    await expect(w.getByTestId('app-lease-request').locator('b')).toHaveCount(0);
    await expect(w.getByTestId('app-lease-state')).toHaveText('Paused: no one is in control.');
    await expect(page.getByTestId(`app-tab-join.${handle}`)).toContainText('waiting for you');

    // Take over and Hand back are outside the capture area (design/validation.md §7): in the
    // session's bar, never in the element whose keys are the desktop's.
    await expect(panelElement(w)).toHaveCount(1);
    await expect(panelElement(w).getByTestId('app-lease-take-over')).toHaveCount(0);
    // Take over: this tab drives, and the agent's calls are refused.
    await w.getByTestId('app-lease-take-over').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.');
    // The person is doing what was asked: the tab no longer says it needs them.
    await expect(page.getByTestId(`app-tab-join.${handle}`)).not.toContainText('waiting for you');
    await expect.poll(() => focused(page)).toBe('app-session-desktop');
    // What the person took over, they hand back.
    await expect(w.getByTestId('app-lease-hand-back')).toHaveText('Hand back');
    await expect(panelElement(w).getByTestId('app-lease-hand-back')).toHaveCount(0);
    const refused = await rest(page, 'POST', `/sessions/${handle}/observe`, {});
    expect(refused.status).toBe(403);
    expect((refused.body['error'] as { code: string }).code).toBe('control_revoked');

    // Hand back: the request ends, and the agent acts again.
    await w.getByTestId('app-lease-hand-back').click();
    await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
    await expect(w.getByTestId('app-lease-request')).toHaveCount(0);
    await expect(page.getByTestId(`app-tab-join.${handle}`)).not.toContainText('waiting for you');
    const seen = await rest(page, 'POST', `/sessions/${handle}/observe`, {});
    expect(seen.status).toBe(200);
  } finally {
    await rest(page, 'DELETE', `/sessions/${handle}`);
  }
});
