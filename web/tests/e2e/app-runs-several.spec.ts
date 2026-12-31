// A task across several targets, on the --dev server with a fake vendor
// replaying a Claude transcript: from the runs view a person starts one task on an SSH target (the
// test sshd) and a desktop together. The agent reads a code on the SSH host and types it on the
// desktop, each step saying where, in the agent panel of either target's tab. Before it types, the
// person watches the desktop from the run's card, takes it over and hands it back: the model's act
// on the screen it saw before isn't run, it hears so with the screen now, and its act sent again
// types the code on the desktop (an xev window there sees it). The run then ends done, and its card
// links both sessions' recordings.
//
// The suite runs three times over on several workers against one server: the targets, the provider
// and the run are the test's own, and the page sees only this test's (`onlyRunsOn`).

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Locator, type Page, expect, test } from '@playwright/test';

import { appUrl, axeViolations, panel, panelOpen, themed, chooseTarget, addTarget } from './app-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, keyEvents, sshTargetFor, startXev } from './desktop-helpers.ts';
import { type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests, moreOptions } from './app-runs-helpers.ts';

let desktops: Desktop[] = [];
let hosts: SshTarget[] = [];
let vendors: Vendor[] = [];
let providers: string[] = [];
let scratch: string[] = [];
let closers: (() => void)[] = [];
test.afterEach(async ({ page }) => {
  for (const close of closers) close();
  closers = [];
  await stopRunsOn(page, new Set(hosts.map((h) => h.target)));
  await Promise.all(desktops.map((d) => d.done()));
  for (const h of hosts) h.done();
  for (const v of vendors) v.stop();
  for (const p of providers) await removeProvider(page, p);
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  desktops = [];
  hosts = [];
  vendors = [];
  providers = [];
  scratch = [];
});

/** The run card of the run started on `target`. */
function card(page: Page, target: string): Locator {
  return page.locator(`[data-testid="app-runs-run"][data-target="${target}"]`);
}

/** The card's line of the run's session on `target`. */
function sessionLine(c: Locator, target: string): Locator {
  return c.locator(`[data-testid="app-runs-run-session"][data-target="${target}"]`);
}

test('one task on an SSH target and a desktop: the agent moves between them, the person takes the desktop over and hands back, and both sessions are recorded @app', async ({ page, browser }) => {
  test.setTimeout(180_000);
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-several-'));
  scratch.push(dir);
  const code = `code${Math.floor(Math.random() * 1e6)}`;
  const file = path.join(dir, 'code.txt');
  writeFileSync(file, `${code}\n`);
  const host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'run-several');
  hosts.push(host);
  const desk = await desktopFor(env('SALSA_E2E_STATE'));
  desktops.push(desk);
  // A window under the model's click (the screen's middle): the keys it types go to it.
  const v = desk.vnc;
  const xev = startXev(v, ['-geometry', `400x300+${Math.round(v.width / 2) - 200}+${Math.round(v.height / 2) - 150}`, '-event', 'keyboard']);
  closers.push(() => xev.child.kill());
  const [ssh, vnc] = [host.target, desk.target];
  // The model's act on the desktop waits for `go`: the person takes the desktop over and hands it
  // back first. The model sends the act again once it hears it didn't run.
  const go = path.join(dir, 'go');
  const vendor = await startVendor(
    ['say', 'I read the code.', 'shell', `cat ${file}`, 'on', ssh, 'say', 'I type it.', 'click', 683, 384, '+', 'type', code, '+', 'key', 'Return', 'say', 'Again.', 'click', 683, 384, '+', 'type', code, '+', 'key', 'Return', 'say', 'Typed it.', 'done'],
    [`1:${go}`],
  );
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  await onlyRunsOn(page, new Set([ssh, vnc]), new Set([name]));

  // Start it from the runs view: the SSH target, and the desktop too.
  await page.goto(appUrl('runs'));
  const form = page.getByTestId('app-runs-new');
  await chooseTarget(form, 'app-runs-new-target', ssh);
  await moreOptions(form);
  await addTarget(form, 'app-runs-new-also', vnc);
  // The one provider it sees has no choice to make.
  await expect(form.getByTestId('app-runs-new-provider')).toHaveCount(0);
  await form.getByTestId('app-runs-new-task').fill('Type the code from the SSH host on the desktop');
  await form.getByTestId('app-runs-new-start').click();
  await expect(form.getByTestId('app-runs-new-status')).toHaveText(`Started a run on ${ssh}, ${vnc}.`);
  const c = card(page, ssh);
  await expect(c.getByTestId('app-runs-run-on')).toHaveText(`On ${ssh}, ${vnc}`);
  await expect(c.getByTestId('app-runs-run-with')).toContainText(name);
  // Its sessions, one on each: the desktop's watched from here.
  await expect(c.getByTestId('app-runs-run-session')).toHaveCount(2);
  const watch = sessionLine(c, vnc).getByTestId('app-runs-run-session-watch');
  await expect(watch).toBeVisible({ timeout: 30_000 });
  await expect(watch).toHaveAccessibleName(`Watch the run “Type the code from the SSH…” on ${vnc}`);
  await expect(sessionLine(c, ssh).getByTestId('app-runs-run-session-watch')).toHaveCount(0);

  // The steps, in the SSH target's panel: the command ran there, and said where.
  await c.getByTestId('app-runs-run-open').click();
  const agent = panel(page, ssh).getByTestId('app-agent-panel');
  const actions = agent.getByTestId('salsa-agent-step-action');
  await expect(actions.filter({ hasText: 'run cat' })).toHaveText(`It does: run cat ${file} on ${ssh}`, { timeout: 30_000 });
  await expect(actions.filter({ hasText: 'open ' })).toHaveText([`It does: open ${ssh}`, `It does: open ${vnc}`]);
  await expect(agent.getByTestId('salsa-agent-step-result').filter({ hasText: code })).toHaveCount(1);
  // The run's other session, from this panel: the desktop, watched in its tab.
  await expect(agent.getByTestId('app-agent-other')).toHaveCount(1);
  await expect(agent.getByTestId('app-agent-other-open')).toHaveText(vnc);
  await expect(agent.getByTestId('app-agent-other-watch')).toHaveAccessibleName(`Watch the run “Type the code from the SSH…” on ${vnc}`);
  // Its words are in its name (it said 'Watch its screen', which axe's label-content-name-mismatch
  // refuses), and nothing else of the panel with its other session fails axe: looked at in a page
  // of its own, since axe's script needs a context that bypasses the CSP (as app-a11y.spec.ts).
  await expect(agent.getByTestId('app-agent-other-watch')).toHaveText('Watch');
  const axed = await themed(browser, 'light');
  try {
    await axed.goto(appUrl(`targets/${ssh}`));
    await expect(panel(axed, ssh).getByTestId('app-agent-other-watch')).toHaveAccessibleName(`Watch the run “Type the code from the SSH…” on ${vnc}`, { timeout: 30_000 });
    expect(await axeViolations(axed)).toEqual([]);
  } finally {
    await axed.context().close();
  }

  // The person watches the desktop from the run's card, takes it over, and hands it back.
  await page.getByTestId('app-nav-runs').click();
  const handle = (await watch.getAttribute('href'))?.match(/sessions\/(sh-[0-9a-f]{24})/)?.[1] ?? '';
  expect(handle).not.toBe('');
  await watch.click();
  const w = panel(page, `join.${handle}`);
  await panelOpen(w);
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.', { timeout: 15_000 });
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await page.getByTestId('app-nav-runs').click();
  await expect(card(page, ssh).getByTestId('app-runs-run-state')).toHaveText('You have its desktop: it waits for you to hand it back.', { timeout: 15_000 });
  await page.getByTestId('app-nav-sessions').click();
  await expect(page.getByTestId(`app-tab-join.${handle}`)).toHaveAttribute('aria-selected', 'true');
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');

  // The model goes on: its act on the screen from before the take-over isn't run; sent again, it
  // types the code on the desktop, once, and the run ends done.
  writeFileSync(go, '');
  const typed = () => keyEvents(xev.out()).filter((e) => /^press .$/.test(e)).map((e) => e.slice(-1)).join('');
  await expect.poll(typed, { timeout: 30_000 }).toContain(code);
  await page.getByTestId('app-nav-runs').click();
  const ended = page.getByTestId('app-runs-ended');
  await expect(ended.locator(`[data-target="${ssh}"]`).getByTestId('app-runs-run-state')).toHaveText('Done.', { timeout: 30_000 });
  // Both sessions in its record: each one's recording, and nothing left to watch.
  const done = card(page, ssh);
  await expect(done.getByTestId('app-runs-run-session-watch')).toHaveCount(0);
  // Its sessions are with the rest of an ended run's: opened from its row.
  await done.getByTestId('app-runs-run-more').click();
  await expect(done.getByTestId('app-runs-run-more')).toHaveAttribute('aria-expanded', 'true');
  for (const target of [ssh, vnc]) {
    const link = sessionLine(done, target).getByTestId('app-runs-run-session-recording');
    await expect(link).toHaveAccessibleName(`Recording of ${target}`);
    // With the run, whose steps the page shows beside it.
    await expect(link).toHaveAttribute('href', /\/app\/recordings\/s-[0-9a-f]+\?run=ru-[0-9a-f]+$/);
  }
  // The desktop's recording opens.
  await sessionLine(done, vnc).getByTestId('app-runs-run-session-recording').click();
  await expect(page.locator('main h1')).toContainText(vnc, { timeout: 15_000 });

  // The panel of the desktop's tab has the run's steps too: the act there, said where, after the
  // person's take-over and hand-back.
  await page.goto(appUrl(`targets/${encodeURIComponent(vnc)}?focus=agent`));
  const there = panel(page, vnc).getByTestId('app-agent-panel');
  const act = `It does: click at (683, 384), type “${code}”, press Return on ${vnc}`;
  await expect(there.getByTestId('salsa-agent-step-action').filter({ hasText: 'click at' })).toHaveText([act, act], { timeout: 15_000 });
  // The first wasn't run, and the person reads why in words of theirs; the second ran.
  await expect(there.getByTestId('salsa-agent-step-result').filter({ hasText: 'last saw it' })).toHaveText(
    "Failed: What the agent acted on had changed, so it didn’t act. A person had the desktop since the agent last saw it, so it didn't act: it looks again first",
  );
  await expect(there.getByTestId('salsa-agent-step-result').filter({ hasText: 'last saw it' })).toHaveAttribute('data-code', 'precondition_failed');
  const leases = there.getByTestId('salsa-agent-step-lease');
  await expect(leases).toHaveCount(2);
  await expect(leases.first()).toContainText(`On ${vnc}: A person took over`);
  // The model was told both targets, and heard the code from the SSH host.
  const asked = vendorRequests(vendor);
  expect(asked.length).toBe(4);
  expect(JSON.stringify(asked[1]?.body.messages.at(-1))).toContain(code);
  const told = JSON.stringify(asked[2]?.body.messages.at(-1));
  expect(told).toContain('Not run: a person took control');
  expect(told).not.toContain('wait_event');
  expect(typed().split(code).length - 1).toBe(1);
});
