import { expect, test } from '@playwright/test';

import { appUrl, hookOf, sessionOpen } from './app-helpers.ts';

// The walking skeleton, in the app: the old page's status bar showed the
// connection's state, SWP's version and the transport; the app's hook reads the same (`net()`),
// and its details panel shows the transport.

test('connects and shows the negotiated protocol', async ({ page }) => {
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  // The page connects only when it opens a target: home has no session.
  await expect(page.locator('salsa-terminal, salsa-desktop')).toHaveCount(0);
  await page.getByTestId('salsa-target-dev-ssh').click();
  // No transport until a connection has one, then the one it has.
  await sessionOpen(page);
  const net = await hookOf(page).net();
  expect(net).toMatchObject({ status: 'connected', version: 1 });
  // The race decides which; transport.spec.ts asserts each.
  expect(net?.transport).toMatch(/^(webtransport|wss)$/);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-details').click();
  await expect(page.getByTestId('app-details-transport')).toHaveText(net?.transport === 'wss' ? 'WSS' : 'WebTransport');
});

test('loads with no CSP violations or console errors', async ({ page }) => {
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
  const response = await page.goto(appUrl());
  expect(response?.headers()['content-security-policy']).toContain("frame-ancestors 'none'");
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  expect((await hookOf(page).net())?.status).toBe('connected');
  expect(problems).toEqual([]);
});

test('stays connected across heartbeats', async ({ page }) => {
  await page.goto(appUrl());
  await page.getByTestId('salsa-target-dev-ssh').click();
  await sessionOpen(page);
  await expect.poll(async () => (await hookOf(page).net())?.status).toBe('connected');
  // The server closes a client that sends nothing for 3 heartbeats (3 s); the page answers
  // each Ping.
  await page.waitForTimeout(3_500);
  expect((await hookOf(page).net())?.status).toBe('connected');
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
});
