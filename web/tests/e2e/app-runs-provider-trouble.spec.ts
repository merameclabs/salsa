// A run outlives its provider's bad minute, on the --dev server with
// checks/app/vendor.py: its provider answers 429 (retry-after: 1), then 529, then the model's
// turns. While Salsa waits to ask again, the panel's pill says Retrying, its status that the
// provider can't answer just now, and a step what the provider answered; the Runs view says how
// long it has waited for its provider. The run goes on by itself and ends done, its newest pause
// still a step. Stop ends a run at once while it waits. The vendor's second answer is held (its
// `--hold`) while the test reads the panel, so nothing races the pause.
//
// The suite runs three times over on several workers against one server: every provider, target and
// transcript is the test's own, and the panel picks its provider by name.

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, openFromHome, panel } from './app-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { type Step, type Vendor, chooseProvider, providerName, removeProvider, setUpProvider, startVendor, vendorRequests } from './app-runs-helpers.ts';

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

const RATE = '{"type": "error", "error": {"type": "rate_limit_error", "message": "Number of requests has exceeded your rate limit"}}';
const OVER = '{"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}';

/** A vendor on `steps` (its answers in `holds` kept until their file exists), and its provider, set
 * up as `page`'s. */
async function troubledVendor(page: Page, steps: readonly Step[], holds: string[] = []): Promise<{ vendor: Vendor; name: string }> {
  const vendor = await startVendor(steps, holds);
  vendors.push(vendor);
  const name = providerName();
  providers.push(name);
  await setUpProvider(page, name, vendor);
  return { vendor, name };
}

/** Opens a terminal target of the test's own from home, shows its agent panel, and starts `task`
 * on provider `name`: the panel, and the target. */
async function startTask(page: Page, name: string, task: string) {
  const t = sshTargetFor(env('SALSA_E2E_STATE'), [], 'run-ssh');
  targets.push(t);
  await page.goto(appUrl());
  await openFromHome(page, t.target);
  const p = panel(page, t.target);
  await p.getByTestId('app-session-agent').click();
  const agent = p.getByTestId('app-agent-panel');
  await chooseProvider(agent, name);
  await agent.getByTestId('salsa-agent-task').fill(task);
  await agent.getByTestId('salsa-agent-start').click();
  return { agent, target: t.target };
}

const STATUS = 'Its provider can’t answer just now: Salsa asks it again, and the agent goes on once it answers.';

test("a run whose provider answers 429, then 529, says it waits for its provider, goes on by itself and ends done @app", async ({ page, context }) => {
  test.setTimeout(120_000);
  const dir = mkdtempSync(path.join(tmpdir(), 'salsa-e2e-provider-'));
  scratch.push(dir);
  const go = path.join(dir, 'go');
  const { vendor, name } = await troubledVendor(
    page,
    ['answer', 429, RATE, 'header', 'retry-after', '1', 'answer', 529, OVER, 'shell', 'printf "P-%s\\n" DONE', 'say', 'Printed.', 'done'],
    [`1:${go}`],
  );
  const { agent, target } = await startTask(page, name, 'Print P-DONE');
  const steps = agent.getByTestId('salsa-agent-steps');
  // The 429 was answered; Salsa asked again, and the vendor holds that answer: the run waits for
  // its provider, and says so.
  await expect.poll(() => vendorRequests(vendor).length, { timeout: 30_000 }).toBe(2);
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Retrying');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText(STATUS);
  await expect(steps.getByTestId('salsa-agent-step-retrying')).toHaveText(
    `Waiting for the provider: The provider ${name} couldn't answer: it answered 429 (rate_limit_error: Number of requests has exceeded your rate limit). Salsa asks it again in 1 s.`,
  );
  await expect(agent.getByTestId('salsa-agent-stop')).toBeVisible();
  // The Runs view: among those at work, waiting for its provider.
  const other = await context.newPage();
  await other.goto(appUrl('runs'));
  const row = other.getByTestId('app-runs-running').locator(`[data-target="${target}"]`);
  await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Retrying', { timeout: 15_000 });
  await expect(row.getByTestId('app-runs-run-time')).toHaveText(/^Waiting \d+ (s|min) for its provider$/);
  await expect(row.getByTestId('app-runs-run-state')).toHaveText(STATUS);
  await other.close();

  // The 529: its pause is the newest step, one in place of the two; then the run goes on.
  writeFileSync(go, '');
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
  await expect(steps.getByTestId('salsa-agent-step-retrying')).toHaveText(
    `Waiting for the provider: The provider ${name} couldn't answer: it answered 529 (overloaded_error: Overloaded). Salsa asks it again in 2 s.`,
  );
  await expect(steps.getByTestId('salsa-agent-step-result')).toContainText('P-DONE');
  await expect(steps.getByTestId('salsa-agent-step-ended')).toHaveText('Ended: Printed.');
  // The same request each time, then the command's result.
  const requests = vendorRequests(vendor);
  expect(requests).toHaveLength(4);
  expect(requests[1]?.body).toEqual(requests[0]?.body);
  expect(requests[2]?.body).toEqual(requests[0]?.body);
});

test('Stop ends a run at once while it waits for its provider @app', async ({ page }) => {
  test.setTimeout(90_000);
  const { vendor, name } = await troubledVendor(page, ['answer', 429, RATE, 'header', 'retry-after', '60', 'say', 'Never.', 'done']);
  const { agent } = await startTask(page, name, 'Print P-DONE');
  await expect(agent.getByTestId('salsa-agent-state')).toHaveText('Retrying', { timeout: 30_000 });
  await expect(agent.getByTestId('salsa-agent-step-retrying')).toContainText('Salsa asks it again in 1 min.');
  await agent.getByTestId('salsa-agent-stop').click();
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Stopped.', { timeout: 5_000 });
  await expect(agent.getByTestId('salsa-agent-step-ended')).toHaveText('Ended: Stopped by you');
  expect(vendorRequests(vendor)).toHaveLength(1);
});
