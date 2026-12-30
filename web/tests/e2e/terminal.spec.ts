import { expect, test } from '@playwright/test';

import { appUrl, hookOf, openAppShell, panel, panelOpen, panelStatus, screenText, typeLine } from './app-helpers.ts';
import { salsaUrl } from './helpers.ts';

// global-setup.ts configures two targets on a test sshd: dev-ssh, and dev-ssh-badpin with a
// wrong host-key pin. Its shell prompt is `salsa-test$ `. In the app: its
// home lists the targets, and the session view opens one.

test('lists the configured targets', async ({ page }) => {
  // The app lists the inventory, where other tests add targets of their own while this one runs:
  // the configured two are all that a search for their name finds, each with its kind and its
  // host.
  await page.goto(appUrl('?q=dev-ssh'));
  const list = page.getByTestId('salsa-targets-list');
  await expect(list.getByTestId('salsa-target-dev-ssh')).toHaveText('dev-sshSSH127.0.0.1');
  await expect(list.getByTestId('salsa-target-dev-ssh-badpin')).toHaveText('dev-ssh-badpinSSH127.0.0.1');
  await expect(list.getByRole('link')).toHaveCount(2);
  // The contract's target_list, unfiltered, which the old page's /api/targets was. Unfiltered, it
  // has the targets other tests add while this one runs too (a desktop test's `vnc-…`, which made
  // an exact list fail one run in three beside watch.spec.ts): the configured two are the ones
  // named dev-ssh…, in order, each item is a name, a kind, a host and a folder alone, and the list is
  // one page.
  const api = await page.request.get(`${salsaUrl()}/api/v1/targets`);
  const body = (await api.json()) as { items: Record<string, unknown>[]; next_cursor: string | null };
  expect(Object.keys(body).sort()).toEqual(['items', 'next_cursor']);
  expect(body.next_cursor).toBeNull();
  expect(body.items.filter((item) => String(item['name']).startsWith('dev-ssh'))).toEqual([
    { name: 'dev-ssh', kind: 'ssh', host: '127.0.0.1', group: null },
    { name: 'dev-ssh-badpin', kind: 'ssh', host: '127.0.0.1', group: null },
  ]);
  for (const item of body.items) expect(Object.keys(item).sort()).toEqual(['group', 'host', 'kind', 'name']);
});

test('runs a command and shows its output', async ({ page }) => {
  // The terminal (WebAssembly, canvas, its input textarea) runs under the CSP without
  // violations or errors, cross-origin isolated, so the net worker's ring is in use (ring.ts).
  const problems: string[] = [];
  page.on('console', (m) => {
    if (m.type() === 'error') problems.push(`console: ${m.text()}`);
  });
  page.on('pageerror', (e) => problems.push(`page error: ${e.message}`));
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => {
      console.error(`CSP violation: ${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  await openAppShell(page);
  await expect(page.getByTestId('app-session-terminal')).toBeVisible();
  expect(await page.evaluate(() => crossOriginIsolated)).toBe(true);
  await typeLine(page, 'echo salsa-$((6*7))');
  await expect.poll(() => screenText(page)).toMatch(/^salsa-42$/m);
  expect(problems).toEqual([]);
});

test('resizes the remote pty', async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 700 });
  await openAppShell(page);
  const before = await hookOf(page).terminalSize();
  expect(before.cols).toBeGreaterThan(20);
  expect(before.rows).toBeGreaterThan(5);
  await typeLine(page, 'stty size');
  await expect.poll(() => screenText(page)).toMatch(new RegExp(`^${before.rows} ${before.cols}$`, 'm'));

  // A shell that prints the PTY's size when the resize reaches it (SIGWINCH), then exits. It says
  // when it waits for that: the line typed is no sign of it, and is cleared as it starts.
  await typeLine(page, "clear; bash -c 'trap \"stty size; exit\" WINCH; echo waiting; while :; do sleep 0.05; done'");
  await expect.poll(() => screenText(page)).toMatch(/^waiting$/m);
  await page.setViewportSize({ width: 700, height: 450 });
  await expect.poll(async () => (await hookOf(page).terminalSize()).cols).toBeLessThan(before.cols);
  const after = await hookOf(page).terminalSize();
  expect(after.rows).toBeLessThan(before.rows);
  await expect.poll(() => screenText(page)).toMatch(new RegExp(`^${after.rows} ${after.cols}$`, 'm'));
});

test('shows the exit status when the shell exits', async ({ page }) => {
  await openAppShell(page);
  await typeLine(page, 'exit 3');
  await expect(page.getByTestId('app-session-status')).toHaveText('Closed');
  // The session view says it where it says the session ended, and its
  // details panel lists it.
  await expect(page.getByTestId('app-session-exit')).toHaveText('The shell exited with 3.');
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-details').click();
  await expect(page.getByTestId('app-details-exit')).toHaveText('Status 3');
  // An embedder's element has it in its status, the library's StatusDetail.
  const status = await panelStatus(panel(page, 'dev-ssh'));
  expect(status).toMatchObject({ status: 'closed', error: null, exitStatus: 3, exitSignal: null });
  // The session's own state (its hook's `state()`) has it, and the connection stays up.
  expect((await hookOf(page).state())?.exitStatus).toBe(3);
  expect((await hookOf(page).net())?.status).toBe('connected');
});

test('names the signal that killed the shell', async ({ page }) => {
  await openAppShell(page);
  await typeLine(page, 'kill -KILL $$');
  await expect(page.getByTestId('app-session-status')).toHaveText('Closed');
  await expect(page.getByTestId('app-session-exit')).toHaveText('The shell was killed by SIGKILL.');
  const status = await panelStatus(panel(page, 'dev-ssh'));
  expect(status).toMatchObject({ status: 'closed', exitStatus: null, exitSignal: 'KILL' });
});

test('reports a host key mismatch', async ({ page }) => {
  await page.goto(appUrl('targets/dev-ssh-badpin'));
  await expect(page.getByTestId('app-session-status')).toHaveText('Failed');
  await expect(page.getByTestId('app-session-error')).toHaveAttribute('data-code', 'host_key_mismatch');
  expect((await hookOf(page).state())?.error).toBe('host_key_mismatch');
  // The connection stays open, so the user can pick another target.
  expect((await hookOf(page).net())?.status).toBe('connected');
  await page.getByTestId('app-nav-targets').click();
  await page.getByTestId('salsa-target-dev-ssh').click();
  await panelOpen(panel(page, 'dev-ssh'));
});
