// A grace hold on the --dev server, whose browser is the dev user and
// whose agent is dev: a permit annotated `@hold("grace")` on the keyboard of targets tagged `grace`
// holds an MCP agent's `act` that types for 5 s. The person watching its session sees "The agent
// will type on … in N s" counting down over the desktop, with the act's target marked there, and
// Stop: stopped, the agent's call is declined and nothing is typed. The next one, which no one
// stops, the Inbox shows with Stop as it counts down; the agent's call returns after its grace,
// and the text was typed. Stop pressed from the keyboard, and a grace run out under the focus, leave
// the focus on the agent's lease, never on the page's body.
//
// An agent run's (Agents in the app) typing, held so, is counted down on its row in the Runs view,
// with Stop and Run now: Stop declines it there, the focus staying on the row, and Run now lets the
// next one run at once.
//
// The policy is the server's, and the suite's workers share the server: the spec adds its one
// permit to the policy in force once (the first test to find it missing), and the permit names
// only targets tagged `grace`, which are this spec's own desktops.

import { randomBytes } from 'node:crypto';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { appUrl, panel, panelDrawn, panelOpen } from './app-helpers.ts';
import { openInbox } from './app-inbox-helpers.ts';
import { type Vendor, devMcp, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, salsaCli } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';

test.use({ viewport: { width: 1280, height: 800 } });

const GRACE = `
// app-grace-hold.spec.ts: keyboard input to targets tagged grace waits 5 s, for a person to stop.
@id("e2e-grace")
@hold("grace")
permit (principal, action == Salsa::Action::"keyboard", resource)
when { resource.tags.contains("grace") };
`;

/** The policy in force, with the spec's grace permit added if it isn't there yet. */
function withGrace(state: string): void {
  const shown = salsaCli(['policy', 'show'], state);
  expect(shown.status, shown.stderr).toBe(0);
  if (shown.stdout.includes('@id("e2e-grace")')) return;
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-grace-'));
  try {
    const file = path.join(dir, 'policy.cedar');
    writeFileSync(file, `${shown.stdout}${GRACE}`);
    const set = salsaCli(['policy', 'set', file], state);
    expect(set.status, set.stderr).toBe(0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

let desktop: Desktop | undefined;
let handle: string | undefined;
let vendor: Vendor | undefined;
let provider: string | undefined;
test.afterEach(async ({ page }) => {
  if (handle !== undefined) await devMcp(page, 'session_close', { handle }).catch(() => {});
  if (desktop !== undefined) await stopRunsOn(page, new Set([desktop.target]));
  await desktop?.done();
  vendor?.stop();
  if (provider !== undefined) await removeProvider(page, provider);
  desktop = undefined;
  handle = undefined;
  vendor = undefined;
  provider = undefined;
});

/** The act that types `line` and Enter into the desktop's xterm, at (200, 100). */
function typing(line: string): Record<string, unknown> {
  return { handle, space: 'screen', return: 'none', actions: [{ type: 'click', x: 200, y: 100 }, { type: 'type', text: `${line}\n` }] };
}

test("an agent's typing a grace holds counts down on the watching tab with its target marked; Stop declines it, and one no one stops runs after its grace @app", async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  withGrace(state);
  desktop = await desktopFor(state, [], ['--tag', 'grace']);
  const target = desktop.target;
  const opened = await devMcp(page, 'session_open', { target, open_key: `grace-${randomBytes(4).toString('hex')}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  await page.goto(appUrl(`sessions/${handle}?kind=desktop`));
  const w = panel(page, `join.${handle}`);
  await panelOpen(w, 30_000);
  await panelDrawn(w);
  const bar = w.getByTestId('app-session-grace');
  const marks = w.locator('[data-testid="agent-mark"][data-kind="point"]');
  await expect(bar).toHaveCount(0);

  // The agent types: held, the watching tab counts down over the desktop, with its target marked.
  const stopped = devMcp(page, 'act', typing('echo stopped > stopped.txt'));
  const countdown = bar.getByTestId('app-confirm-grace');
  await expect(countdown).toHaveText(new RegExp(`^The agent will type on ${target} in [1-5] s$`), { timeout: 4000 });
  await expect(countdown).toHaveAttribute('role', 'timer');
  await expect(marks).toHaveCount(1);
  await expect(marks.locator('.mark-label')).toHaveText('1');
  // Stop, from the keyboard: the agent hears it was declined, as a declined confirmation, and the
  // bar and mark go. The focus goes to the agent's lease, where Pause and Take over are, not to the
  // page's body.
  const lease = w.getByTestId('app-lease');
  await expect(lease).toBeVisible();
  await bar.getByRole('button', { name: `Stop: type on ${target}` }).focus();
  await page.keyboard.press('Enter');
  const r = await stopped;
  expect(r.isError).toBe(true);
  expect(r.sc['code']).toBe('policy_denied');
  expect(r.sc['message']).toBe('the dev user declined this action');
  await expect(bar).toHaveCount(0);
  await expect(marks).toHaveCount(0);
  await expect(lease).toBeFocused();

  // The next, in the Inbox of another tab: its card counts down too, with Stop. No one stops it:
  // the agent's call returns after its grace, and what it typed was typed. What was stopped wasn't.
  const inbox = await page.context().newPage();
  await inbox.goto(appUrl());
  await openInbox(inbox);
  const started = Date.now();
  const graced = devMcp(page, 'act', typing('echo graced > graced.txt'));
  // The watching tab, its Stop focused, counts it down too; the grace runs out under the focus.
  await expect(bar.getByTestId('app-confirm-grace')).toBeVisible({ timeout: 4000 });
  await bar.getByRole('button', { name: `Stop: type on ${target}` }).focus();
  const c = inbox.getByTestId('app-confirm').filter({ hasText: target });
  await expect(c.getByTestId('app-confirm-plain')).toHaveText(`dev wants to type on ${target}`, { timeout: 4000 });
  await expect(c.getByTestId('app-confirm-grace')).toHaveText(/^It runs in [1-5] s unless you stop it$/, { timeout: 4000 });
  await expect(c.getByRole('button', { name: `Stop: type on ${target}` })).toBeVisible();
  await expect(c.getByRole('button', { name: `Run now: type on ${target}` })).toBeVisible();
  // It says when it was held, but no time it expires: it runs long before.
  await expect(c.getByTestId('app-confirm-held')).toBeVisible();
  await expect(c.getByTestId('app-confirm-expires')).toHaveCount(0);
  const ran = await graced;
  expect(ran.isError, JSON.stringify(ran.sc)).toBe(false);
  expect(Date.now() - started).toBeGreaterThanOrEqual(4500);
  await fileHolds(desktop.vnc, 'graced.txt', 'graced', 10_000);
  expect(existsSync(path.join(desktop.vnc.dir, 'stopped.txt'))).toBe(false);
  // It ran: what waits for the person no longer lists it, and the watching tab's focus is kept.
  await expect(c).toHaveCount(0, { timeout: 10_000 });
  await expect(bar).toHaveCount(0);
  await expect(lease).toBeFocused();
  await inbox.close();
});

test("an agent run's typing a grace holds counts down on its row in the Runs view, with Stop and Run now @app", async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  withGrace(state);
  desktop = await desktopFor(state, [], ['--tag', 'grace']);
  const target = desktop.target;
  // Two keyboard acts: the first is stopped; the model asks what next (so that its next act isn't
  // held at once, as the first's countdown goes); the second is let go.
  vendor = await startVendor(['type', 'stopped', 'chat', 'It was stopped. Shall I press Return?', 'key', 'Return', 'say', 'Done.', 'done']);
  provider = providerName();
  await setUpProvider(page, provider, vendor);
  await page.goto(appUrl('runs'));
  const task = 'Type in the grace desk';
  const made = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider, task } });
  expect(made.status(), await made.text()).toBe(201);
  const id = ((await made.json()) as { id: string }).id;
  const row = page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
  const countdown = row.getByTestId('app-confirm-grace');

  // The run's typing, held: its row counts it down, with Stop and Run now named for the run.
  await expect(countdown).toHaveText(new RegExp(`^The agent will type on ${target} in [1-5] s$`), { timeout: 30_000 });
  const stop = row.getByRole('button', { name: `Stop: type on ${target}, for the run “${task}”` });
  await expect(row.getByRole('button', { name: `Run now: type on ${target}, for the run “${task}”` })).toBeVisible();
  const runState = async () => {
    const got = await page.request.get(`${salsaUrl()}/api/v1/runs`);
    return ((await got.json()) as { items: { id: string; state: string }[] }).items.find((x) => x.id === id)?.state ?? null;
  };
  // Stopped from the keyboard: the model hears it declined and asks; the countdown goes and the
  // focus stays on the run's row.
  await stop.focus();
  await page.keyboard.press('Enter');
  await expect.poll(runState, { timeout: 30_000 }).toBe('asking');
  await expect(countdown).toHaveCount(0);
  await expect(row.getByTestId('app-runs-run-task')).toBeFocused();

  // The person's reply: it presses Return, held again; Run now lets it run, and the run ends.
  const said = await page.request.post(`${salsaUrl()}/api/v1/runs/${id}/messages`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { text: 'Yes.' } });
  expect(said.status(), await said.text()).toBe(200);
  await expect(countdown).toHaveText(new RegExp(`^The agent will type on ${target} in [1-5] s$`), { timeout: 30_000 });
  await row.getByRole('button', { name: `Run now: type on ${target}, for the run “${task}”` }).click();
  await expect.poll(runState, { timeout: 30_000 }).toBe('done');
  await expect(countdown).toHaveCount(0);
});
