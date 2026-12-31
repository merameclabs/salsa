// A terminal run's agent asks for a person, on the --dev server: on an SSH
// target the model calls the runner's ask_person; the runner opens a terminal on the host for the
// person, and the agent panel shows the request as a step, its words as text, with Watch, Take over
// and Hand back for that terminal. The person takes it over from the panel, runs a command in it,
// and hands back; the model hears what they did, with the terminal's screen as text, and the run
// goes on to its end. While the person holds it, the runs view (another page) watches that terminal.
// Once the person's terminal's shell has ended (they typed `exit`), its tab ends, and neither it,
// the panel nor the Inbox offers it for the agent's next request: they offer the next terminal.
//
// The suite runs three times over on several workers against one server: the target (on the test
// sshd, `sshTargetFor`'s), the provider and the run are the test's own.

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel, panelOpen, screenText, typeLine } from './app-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, vendorRequests, writeTranscript } from './app-runs-helpers.ts';

let vendors: Vendor[] = [];
let providers: string[] = [];
let targets: SshTarget[] = [];
let scratch: string[] = [];
test.afterEach(async ({ page }) => {
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const t of targets) t.done();
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  vendors = [];
  providers = [];
  targets = [];
  scratch = [];
});

/** An SSH target of this test's own on the test sshd, removed after it. */
function sshTarget(): string {
  const t = sshTargetFor(env('SALSA_E2E_STATE'), [], 'run-ssh');
  targets.push(t);
  return t.target;
}

test("a terminal run's agent asks for a person: they take over its terminal from the panel, type, hand back, and the run goes on @app", async ({ page }) => {
  test.setTimeout(150_000);
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-tty-ask-'));
  scratch.push(dir);
  const reason = '<b>Run</b> the install with sudo, and type your password, please';
  const transcript = path.join(dir, 'ask.json');
  writeTranscript(transcript, ['say', 'This needs your password.', 'ask_person', 'approval', reason, 'say', 'Installed, with your help.', 'done']);
  // The model's answer after the hand-back waits until the test has seen the hand-back: it ends
  // the run, which closes the session and its terminal's tab.
  const after = path.join(dir, 'after');
  const vendor = await startVendor(transcript, [`1:${after}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const target = sshTarget();

  await page.goto(appUrl());
  await openFromHome(page, target);
  const p = panel(page, target);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill('Install the package');
  await agent.getByTestId('salsa-agent-start').click();

  // The terminal the runner opened for the person is a step; the request is one too: Salsa's
  // sentence, then the agent's words as text, its markup shown.
  await expect(agent.getByTestId('salsa-agent-step-action').last()).toHaveText('It does: open a terminal for you: exec "${SHELL:-/bin/sh}" -l', { timeout: 30_000 });
  const request = agent.getByTestId('salsa-agent-step-lease');
  await expect(request).toHaveCount(1, { timeout: 30_000 });
  await expect(request.locator('.label')).toHaveText('It asks you:');
  await expect(request.locator('.text')).toHaveText('The agent asks you to approve something.');
  await expect(request.getByTestId('salsa-agent-request-reason')).toHaveText(reason);
  await expect(request.locator('b')).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It asks for you.');
  await expect(agent.getByTestId('salsa-agent-hand-back')).toBeVisible();
  // Watch is the terminal's: its tty job, HANDLE/JOB.
  const watch = agent.getByTestId('salsa-agent-watch');
  await expect(watch).toBeVisible();
  const joined = /\/sessions\/([^?]+)\?kind=terminal$/.exec((await watch.getAttribute('href')) ?? '');
  const id = decodeURIComponent(joined?.[1] ?? '');
  expect(id).toMatch(/^sh-[0-9a-f]{24}\/j-[0-9a-f]+$/);
  expect(vendorRequests(vendor).length).toBe(1);

  // Take over, from the panel: the terminal's tab opens and takes control.
  await agent.getByTestId('salsa-agent-take-over').click();
  const w = panel(page, `join.${id}`);
  const tab = page.getByTestId(`app-tab-join.${id}`);
  await expect(tab).toHaveAttribute('aria-selected', 'true');
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await expect(w.getByTestId('app-lease-request-reason')).toHaveText(reason);
  await expect(tab).not.toContainText('waiting for you');
  await typeLine(page, 'echo PERSON-$((40+2))');
  await expect.poll(() => screenText(page, `app-panel-join.${id}`), { timeout: 15_000 }).toMatch(/^PERSON-42$/m);

  // The runs view, in another page that sees only this test's runs: the person has its terminal,
  // and Watch is that terminal's.
  const runs = await page.context().newPage();
  await onlyRunsOn(runs, new Set([target]), new Set([name]));
  await runs.goto(appUrl('runs'));
  const held = runs.getByTestId('app-runs-needs').locator(`[data-testid="app-runs-run"][data-target="${target}"]`);
  await expect(held.getByTestId('app-runs-run-state')).toHaveText('You have its terminal: it waits for you to hand it back.', { timeout: 15_000 });
  await expect(held.getByTestId('app-runs-run-watch')).toHaveAttribute('href', `/app/sessions/${encodeURIComponent(id)}?kind=terminal`);
  await runs.close();

  // The panel says the person has its terminal; Hand back, in the tab: the model hears it.
  await page.getByTestId(`app-tab-${target}`).click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('You’re in control of its terminal.');
  await tab.click();
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await expect(w.getByTestId('app-lease-request')).toHaveCount(0);
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  writeFileSync(after, '');
  await page.getByTestId(`app-tab-${target}`).click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-model').last()).toContainText('Installed, with your help.');
  await expect(agent.getByTestId('salsa-agent-step-lease')).toHaveText([
    /^It asks you: The agent asks you to approve something\./,
    'Control: A person took over: the agent waits for the hand-back.',
    'Control: Handed back: the agent acts again.',
  ]);
  const asked = readFileSync(vendor.log, 'utf8').trim().split('\n').map((l) => JSON.parse(l) as { body: { tools: { name?: string }[]; messages: { content: unknown }[] } });
  expect(asked[0]?.body.tools.map((t) => t.name)).toEqual(['shell', 'read_file', 'write_file', 'terminal', 'ask_person', 'wait_for', 'message_person', 'task_done']);
  const result = JSON.stringify(asked[1]?.body.messages[2]?.content);
  expect(result).toContain('toolu_0_0');
  expect(result).toContain('The person took over and has handed the session back');
  expect(result).toContain('\\nPERSON-42\\n');
});

test("a person's terminal whose shell ended is no longer offered: its tab ends, the panel and the Inbox offer the next ask's terminal @app", async ({ page }) => {
  test.setTimeout(180_000);
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-tty-exit-'));
  scratch.push(dir);
  const transcript = path.join(dir, 'ask.json');
  writeTranscript(transcript, [
    ...['say', 'This needs you.', 'ask_person', 'approval', 'Type exit, please'],
    ...['say', 'Once more.', 'ask_person', 'approval', 'Once more, please'],
    ...['say', 'Done, twice.', 'done'],
  ]);
  // The last answer ends the run, which closes the session: it waits until the test has looked.
  const after = path.join(dir, 'after');
  const vendor = await startVendor(transcript, [`2:${after}`]);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  const target = sshTarget();

  await page.goto(appUrl());
  await openFromHome(page, target);
  const p = panel(page, target);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill('Ask twice');
  await agent.getByTestId('salsa-agent-start').click();
  const watch = agent.getByTestId('salsa-agent-watch');
  const watchId = async () => decodeURIComponent(/\/sessions\/([^?]+)\?kind=terminal$/.exec((await watch.getAttribute('href')) ?? '')?.[1] ?? '');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('It asks for you.', { timeout: 30_000 });
  const first = await watchId();
  expect(first).toMatch(/^sh-[0-9a-f]{24}\/j-[0-9a-f]+$/);

  // The person takes it over and ends its shell.
  await agent.getByTestId('salsa-agent-take-over').click();
  const w = panel(page, `join.${first}`);
  const tab = page.getByTestId(`app-tab-join.${first}`);
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await typeLine(page, 'exit');
  // Its tab ends as a terminal whose shell exited: no lease bar, nothing to take over.
  await expect(w.getByTestId('app-session-reconnect')).toBeVisible({ timeout: 15_000 });
  await expect(w.getByTestId('app-lease')).toHaveCount(0);

  // The panel: its end is a step, Watch and Take over are gone, and Hand back is still offered.
  await page.getByTestId(`app-tab-${target}`).click();
  await expect(agent.getByTestId('salsa-agent-step-result').last()).toHaveText("Result: your terminal's shell has ended", { timeout: 15_000 });
  await expect(watch).toHaveCount(0);
  await expect(agent.getByTestId('salsa-agent-take-over')).toHaveCount(0);
  await agent.getByTestId('salsa-agent-hand-back').click();

  // The next ask opens another terminal, which the panel offers.
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  await expect(watch).toBeVisible({ timeout: 30_000 });
  const second = await watchId();
  expect(second).toMatch(/^sh-[0-9a-f]{24}\/j-[0-9a-f]+$/);
  expect(second).not.toBe(first);
  expect(second.split('/')[0]).toBe(first.split('/')[0]);
  await expect(agent.getByTestId('salsa-agent-request-reason').last()).toHaveText('Once more, please', { timeout: 30_000 });

  // The Inbox offers only the live terminal for the request.
  const inbox = await page.context().newPage();
  await inbox.goto(appUrl('inbox'));
  const handle = first.split('/')[0] ?? '';
  const row = inbox.locator('tr', { has: inbox.getByTestId(`app-inbox-session-${handle}`) });
  await expect(row.getByTestId('app-inbox-session-request-reason')).toHaveText('Once more, please', { timeout: 15_000 });
  await expect(row.getByTestId('app-inbox-session-watch')).toHaveCount(1);
  await expect(row.getByTestId('app-inbox-session-watch')).toHaveAttribute('href', `/app/sessions/${encodeURIComponent(second)}?kind=terminal`);
  // The run's session is named by its task.
  await expect(row.getByTestId('app-inbox-session-agent')).toHaveText('Ask twice');
  await inbox.close();

  // While the request is open, the ended terminal's tab doesn't say it needs the person.
  await expect(tab).not.toContainText('waiting for you');
  await tab.click();
  await expect(w.getByTestId('app-lease')).toHaveCount(0);
  await expect(w.getByTestId('app-lease-take-over')).toHaveCount(0);

  // Hand back, and the run ends; the model heard that the first terminal's shell had ended.
  await page.getByTestId(`app-tab-${target}`).click();
  await agent.getByTestId('salsa-agent-hand-back').click();
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(3);
  writeFileSync(after, '');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  const asked = readFileSync(vendor.log, 'utf8').trim().split('\n').map((l) => JSON.parse(l) as { body: { messages: { content: unknown }[] } });
  expect(JSON.stringify(asked[1]?.body.messages[2]?.content)).toContain('Its shell has ended.');
});
