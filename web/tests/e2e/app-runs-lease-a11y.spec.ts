// The lease in the app: axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its
// best-practice rules find nothing on the agent panel with a run's agent paused (its Take over and
// Hand back, and the pause as a step), and on a workspace tab watching an MCP agent's desktop that
// asks for a person (the lease bar, and the request in the agent's words), in either theme, on the
// --dev server. As in app-a11y.spec.ts, axe's context bypasses the CSP.

import { randomBytes } from 'node:crypto';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, openFromHome, panel, panelOpen, themed } from './app-helpers.ts';
import { type Desktop, desktopFor, env, rest } from './desktop-helpers.ts';
import { type Vendor, chooseProvider, devMcp, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

const THEMES = ['light', 'dark'] as const;

let desktops: Desktop[] = [];
let vendors: Vendor[] = [];
let scratch: string[] = [];
test.afterEach(async () => {
  await Promise.all(desktops.map((d) => d.done()));
  for (const v of vendors) v.stop();
  for (const d of scratch) rmSync(d, { recursive: true, force: true });
  desktops = [];
  vendors = [];
  scratch = [];
});

test('no axe violation on a paused run in the agent panel, or on a watching tab with a request, in either theme @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    for (const v of await axeViolations(p)) found.push(`${theme} ${what}: ${v}`);
  };
  for (const theme of THEMES) {
    const page = await themed(browser, theme);
    const held = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-hold-'));
    scratch.push(held);
    const vendor = await startVendor(undefined, [`0:${path.join(held, 'go')}`]);
    vendors.push(vendor);
    const name = providerName();
    await setUpProvider(page, name, vendor);
    const desk = await desktopFor(env('SALSA_E2E_STATE'));
    desktops.push(desk);
    let handle: string | null = null;
    try {
      // A run's agent, paused from the panel while the model thinks.
      await page.goto(appUrl());
      await openFromHome(page, desk.target);
      const p = panel(page, desk.target);
      await p.getByTestId('app-session-agent').click();
      const agent = p.getByTestId('app-agent-panel');
      await chooseProvider(agent, name);
      await agent.getByTestId('salsa-agent-task').fill('Type salsa in the window');
      await agent.getByTestId('salsa-agent-start').click();
      await expect(agent.getByTestId('salsa-agent-pause')).toBeVisible({ timeout: 30_000 });
      await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(1);
      await agent.getByTestId('salsa-agent-pause').click();
      await expect(agent.getByTestId('salsa-agent-hand-back')).toBeVisible();
      await expect(agent.getByTestId('salsa-agent-step-lease')).toHaveCount(1);
      await check(page, 'a paused run in the agent panel', theme);
      await agent.getByTestId('salsa-agent-stop').click();
      await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 5_000 });

      // An MCP agent's desktop, watched in a tab, asking for a person.
      const opened = await rest(page, 'POST', '/sessions', { target: desk.target, open_key: `lease-a11y-${randomBytes(4).toString('hex')}` });
      expect(opened.status).toBe(201);
      handle = opened.body['handle'] as string;
      await page.goto(appUrl(`sessions/${handle}?kind=desktop`));
      const w = panel(page, `join.${handle}`);
      await panelOpen(w);
      await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
      const asked = await devMcp(page, 'request_human', { handle, kind: '2fa', reason: 'Enter the code the bank sent to your phone' });
      expect(asked.isError, JSON.stringify(asked.sc)).toBe(false);
      await expect(w.getByTestId('app-lease-request-reason')).toBeVisible();
      await check(page, 'a watching tab with a request', theme);
    } finally {
      if (handle !== null) await rest(page, 'DELETE', `/sessions/${handle}`);
      await removeProvider(page, name);
      await page.context().close();
    }
  }
  expect(found).toEqual([]);
});
