// A person over several runs works from the tab they watch one in, on the --dev server with the fake
// provider: the bar over the run's desktop has the action it waits to have confirmed, then its reply's
// field, as its row in Runs does, with its last step; the focus stays in the bar once each is
// answered. Next, above it, opens the other run that needs them, and from there comes back. A run
// they hold is handed back from its row in Runs. axe finds nothing on the bar in either theme.
//
// The suite runs three times over on several workers against one server: the targets, the providers
// and the runs are the test's own, and the page sees only them (`onlyRunsOn`).

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, panel, panelOpen, themed, withTheme } from './app-helpers.ts';
import { type Desktop, type SshTarget, desktopFor, env, sshTargetFor } from './desktop-helpers.ts';
import { salsaUrl } from './helpers.ts';
import { type Step, type Vendor, onlyRunsOn, providerName, removeProvider, setUpProvider, startVendor, stopRunsOn, vendorRequests } from './app-runs-helpers.ts';

let desk: Desktop | null = null;
let ssh: SshTarget | null = null;
let vendors: Vendor[] = [];
let providers: string[] = [];
test.afterEach(async ({ page }) => {
  await stopRunsOn(page, new Set([desk?.target, ssh?.target].filter((x) => x !== undefined)));
  for (const p of providers) await removeProvider(page, p);
  for (const v of vendors) v.stop();
  await desk?.done();
  ssh?.done();
  desk = null;
  ssh = null;
  vendors = [];
  providers = [];
});

/** Starts a run of `task` on `target` whose provider answers as `steps` say: its id. */
async function start(page: Page, target: string, task: string, steps: readonly Step[]): Promise<string> {
  const vendor = await startVendor(steps);
  vendors.push(vendor);
  const provider = providerName();
  providers.push(provider);
  await setUpProvider(page, provider, vendor);
  const r = await page.request.post(`${salsaUrl()}/api/v1/runs`, { headers: { 'sec-fetch-site': 'same-origin' }, data: { target, provider, task } });
  expect(r.status(), await r.text()).toBe(201);
  return ((await r.json()) as { id: string }).id;
}

test('a watched run is confirmed, answered and handed back where it is watched or listed, and Next goes through the runs that need the person @app', async ({ browser }) => {
  test.setTimeout(180_000);
  const page = await themed(browser, 'light');
  desk = await desktopFor(env('SALSA_E2E_STATE'), [], ['--tag', 'prod']);
  ssh = sshTargetFor(env('SALSA_E2E_STATE'), [], 'watch-answers');
  const one = await start(page, desk.target, 'File the invoice', ['say', 'I press OK.', 'click', 300, 200, 'chat', 'Filed. Which folder is it for?', 'chat', 'In 2026, then. Anything else?']);
  const two = await start(page, ssh.target, 'Clean up the exports', ['chat', 'Delete all nine?']);
  await onlyRunsOn(page, new Set([desk.target, ssh.target]), new Set(providers));

  await page.goto(appUrl('runs'));
  const row = page.locator(`[data-testid="app-runs-run"][data-run="${one}"]`);
  await expect(row.getByTestId('app-runs-run-held')).toBeVisible({ timeout: 30_000 });
  await row.getByTestId('app-runs-run-watch').click();
  await expect(page).toHaveURL(/\/app\/sessions\/sh-[0-9a-f]{24}\?kind=desktop$/);
  const handle = new URL(page.url()).pathname.split('/').at(-1) ?? '';
  const w = panel(page, `join.${handle}`);
  await panelOpen(w);

  // The held action, in the bar over the desktop it is about.
  const asked = w.getByTestId('app-lease-asked');
  await expect(asked.getByTestId('app-runs-run-held-what')).toContainText(desk.target, { timeout: 15_000 });
  await asked.getByTestId('app-runs-run-confirm').click();
  // The answer in words that follows, with the field for the reply.
  await expect(asked.getByTestId('app-lease-said')).toHaveText('It said: Filed. Which folder is it for?', { timeout: 30_000 });
  await expect(w.getByTestId('app-lease-step')).toHaveText('Last step: click at (300, 200)');
  for (const theme of ['light', 'dark'] as const satisfies readonly Theme[]) {
    await withTheme(page, theme);
    await page.reload();
    await panelOpen(w);
    await expect(asked.getByTestId('app-run-reply')).toBeVisible({ timeout: 15_000 });
    expect(await axeViolations(page), theme).toEqual([]);
  }
  await asked.getByTestId('app-run-reply').fill('2026');
  await page.keyboard.press('Enter');
  await expect.poll(() => vendorRequests(vendors[0]!).length, { timeout: 30_000 }).toBe(3);
  expect(vendorRequests(vendors[0]!)[2]?.body.messages.at(-1)).toEqual({ role: 'user', content: [{ type: 'text', text: '2026' }] });
  await expect(asked.getByTestId('app-lease-said')).toContainText('Anything else?', { timeout: 30_000 });

  // Next: the other run that needs them, in its agent panel, and back.
  const next = w.getByTestId('app-session-next');
  await expect(next).toHaveAccessibleName(`Next: Clean up the exports on ${ssh.target}, waiting for you`);
  await next.click();
  await expect(page).toHaveURL(new RegExp(`/app/targets/${ssh.target}\\?focus=agent&run=${two}$`));
  const p = panel(page, ssh.target);
  await expect(p.getByTestId('salsa-agent-message')).toBeFocused({ timeout: 15_000 });
  await expect(p.getByTestId('app-session-next')).toHaveAccessibleName(`Next: File the invoice on ${desk.target}, waiting for you`);
  await p.getByTestId('app-session-next').click();
  await expect(asked).toBeVisible();

  // Taken over and handed back with no word: nothing is sent, and the bar has the focus.
  await w.getByTestId('app-lease-take-over').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('You’re in control.');
  await expect(w.getByTestId('app-lease-note')).toBeVisible();
  await w.getByTestId('app-lease-hand-back').click();
  await expect(w.getByTestId('app-lease-state')).toHaveText('The agent is in control.');
  await expect(w.getByTestId('app-lease')).toBeFocused();
  expect(vendorRequests(vendors[0]!)).toHaveLength(3);
  await page.context().close();
});

test('a run whose desktop the person holds is handed back from its row in Runs @app', async ({ page }) => {
  test.setTimeout(120_000);
  desk = await desktopFor(env('SALSA_E2E_STATE'));
  const id = await start(page, desk.target, 'Sign in to the bank', ['say', 'I need you.', 'ask_person', 'login', 'Sign in, please', 'say', 'Signed in.', 'done']);
  await onlyRunsOn(page, new Set([desk.target]), new Set(providers));
  await page.goto(appUrl('runs'));
  const row = page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
  await expect(row.getByTestId('app-runs-run-request')).toBeVisible({ timeout: 30_000 });
  // Nothing is theirs to hand back yet.
  await expect(row.getByTestId('app-runs-run-hand-back')).toHaveCount(0);
  await row.getByTestId('app-runs-run-watch').click();
  await page.getByTestId('app-lease-take-over').click();
  await expect(page.getByTestId('app-lease-state')).toHaveText('You’re in control.', { timeout: 15_000 });
  await page.getByTestId('app-nav-runs').click();
  await expect(row.getByTestId('app-runs-run-state')).toHaveText('You have its desktop: it waits for you to hand it back.', { timeout: 15_000 });
  const back = row.getByTestId('app-runs-run-hand-back');
  await expect(back).toHaveAccessibleName(`Hand back to the run “Sign in to the bank” on ${desk.target}`);
  await back.click();
  await expect(page.getByTestId('app-runs-status')).toHaveText(`Handed back: the run “Sign in to the bank” is in control on ${desk.target}.`);
  await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Done', { timeout: 30_000 });
});

test('a person in control still is after a reload, and a hand-back refused after their words went says so @app', async ({ page }) => {
  test.setTimeout(120_000);
  desk = await desktopFor(env('SALSA_E2E_STATE'));
  const id = await start(page, desk.target, 'Sign in to the shop', ['say', 'I need you.', 'ask_person', 'login', 'Sign in, please', 'say', 'Signed in.', 'done']);
  await onlyRunsOn(page, new Set([desk.target]), new Set(providers));
  await page.goto(appUrl('runs'));
  const row = page.locator(`[data-testid="app-runs-run"][data-run="${id}"]`);
  await expect(row.getByTestId('app-runs-run-request')).toBeVisible({ timeout: 30_000 });
  await row.getByTestId('app-runs-run-watch').click();
  await page.getByTestId('app-lease-take-over').click();
  const state = page.getByTestId('app-lease-state');
  await expect(state).toHaveText('You’re in control.', { timeout: 15_000 });

  await page.reload();
  await expect(state).toHaveText('You’re in control.', { timeout: 15_000 });

  // The words go, and the hand-back after them is refused once.
  await page.route(
    '**/api/v1/me/agent-sessions/*/lease',
    (route) => route.fulfill({ status: 500, contentType: 'application/problem+json', body: JSON.stringify({ type: 'about:blank', title: 'Internal Server Error', status: 500, detail: 'try again', code: 'internal', retryable: true }) }),
    { times: 1 },
  );
  const note = page.getByTestId('app-lease-note');
  await note.fill('Signed in as alice.');
  await page.getByTestId('app-lease-hand-back').click();
  await expect(page.getByTestId('app-lease-error')).toContainText('Your message was sent, but you’re still in control:');
  await expect(state).toHaveText('You’re in control.');
  await expect(note).toHaveValue('');

  // Again, with nothing more to say: the agent goes on, and heard the words once.
  await page.getByTestId('app-lease-hand-back').click();
  await expect(page.getByTestId('app-lease-error')).toBeHidden();
  await page.getByTestId('app-nav-runs').click();
  await expect(row.getByTestId('app-runs-run-pill')).toHaveText('Done', { timeout: 30_000 });
  const events = await page.request.get(`${salsaUrl()}/api/v1/runs/${id}/events`);
  expect((await events.text()).split('Signed in as alice.').length - 1).toBe(1);
});
