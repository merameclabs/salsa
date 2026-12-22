// Your agents: axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its
// best-practice rules find nothing on the view, in either theme, on the login server (--dev's
// browser has no apps or tokens): the view with a token listed and killed, the new token's dialog
// with its errors and with a token made, and the revoke dialog. Each theme's token is its own,
// revoked at the end. As in app-a11y.spec.ts, axe's context bypasses the CSP.

import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, addTarget, appSignedIn, axeViolations, withTheme } from './app-helpers.ts';

const THEMES = ['light', 'dark'] as const;

test('no axe violation in your agents, in either theme @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    await expect(p.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(p)) found.push(`${what} (${theme}): ${v}`);
  };
  for (const theme of THEMES) {
    const name = `a11y-${theme}-${randomBytes(4).toString('hex')}`;
    const p = await appSignedIn(browser, 'dave@example.test', 'me/agents', { bypassCSP: true });
    await withTheme(p, theme);
    await p.reload();
    await expect(p.getByTestId('app-mine-tokens')).toBeVisible();
    await p.getByTestId('app-mine-token-new').click();
    await p.getByTestId('app-mine-new-create').click();
    await expect(p.getByTestId('app-mine-new-dialog')).toContainText('Give it a name');
    await check(p, 'A new token, with errors', theme);
    const dialog = p.getByTestId('app-mine-new-dialog');
    await p.getByTestId('app-mine-new-name').fill(name);
    await dialog.locator('[data-testid="app-mine-new-tool"][data-value="shell_run"]').check();
    await addTarget(dialog, 'app-mine-new-targets', 'dev-ssh');
    await p.getByTestId('app-mine-new-create').click();
    await expect(p.getByTestId('app-mine-made-token')).toHaveValue(/^salsa_ct_/);
    await check(p, 'A new token, made', theme);
    await p.getByTestId('app-mine-made-done').click();
    const row = p.locator('[data-testid^="app-mine-token-ct-"]').filter({ hasText: name });
    await expect(row).toHaveCount(1);
    const id = (await row.getAttribute('data-testid'))!.replace('app-mine-token-', '');
    await p.getByRole('button', { name: `Kill ${name}` }).click();
    await expect(p.getByRole('button', { name: `Lift the kill of ${name}` })).toBeVisible();
    await check(p, 'Your agents, one killed', theme);
    await p.getByTestId(`app-mine-revoke-${id}`).click();
    await expect(p.getByTestId('app-mine-revoke-dialog')).toBeVisible();
    await check(p, 'Your agents, revoking', theme);
    await p.getByTestId('app-mine-revoke-confirm').click();
    await expect(p.getByTestId(`app-mine-token-${id}`)).toHaveCount(0);
    await p.context().close();
  }
  expect(found).toEqual([]);
});
