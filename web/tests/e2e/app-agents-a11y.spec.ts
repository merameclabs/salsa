// Agents' access (Agents' access): axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its best-practice
// rules find nothing on the agents' views, in either theme, on the `--dev` server (whose browser is
// an admin): the new principal's form with its errors, its files' step, the service principals with
// one killed (both tables) and each dialog open, and the policy with a check's problems. As in
// app-a11y.spec.ts, axe's contexts bypass the CSP. Each theme's principal is its own, removed at
// the end.

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, themed } from './app-helpers.ts';

const THEMES = ['light', 'dark'] as const;

test('no axe violation in the agents views, in either theme @app', async ({ browser }, info) => {
  test.setTimeout(150_000);
  const found: string[] = [];
  const check = async (p: Page, what: string, theme: Theme) => {
    await expect(p.locator('html')).toHaveAttribute('data-theme', theme);
    for (const v of await axeViolations(p)) found.push(`${what} (${theme}): ${v}`);
  };
  for (const theme of THEMES) {
    const name = `a11y-bot-${theme}-${info.repeatEachIndex}-${Math.random().toString(16).slice(2, 8)}`;
    const p = await themed(browser, theme);
    await p.goto(appUrl('admin/agents/new'));
    await expect(p.getByTestId('app-agents-new-save')).toBeVisible();
    await check(p, 'A new principal', theme);
    await p.getByTestId('app-agents-new-roles').fill('Not A Role');
    await p.getByTestId('app-agents-new-name').fill(name);
    await p.getByTestId('app-agents-new-save').click();
    await expect(p.getByTestId('app-agents-new-errors')).toBeVisible();
    await check(p, 'A new principal, with errors', theme);
    await p.getByTestId('app-agents-new-roles').fill('ops');
    await p.getByTestId('app-agents-new-save').click();
    await expect(p.getByTestId('app-agents-files')).toBeVisible();
    await check(p, "A new principal's files", theme);
    await p.getByTestId('app-agents-files-done').click();
    await expect(p.getByTestId(`app-agents-state-${name}`)).toHaveText('Active');
    await check(p, 'Service principals', theme);
    // The row's menu, open.
    await p.getByTestId(`app-agents-actions-${name}`).click();
    await expect(p.getByTestId(`app-agents-roles-${name}`)).toBeVisible();
    await check(p, "Service principals, a row's menu", theme);
    await p.keyboard.press('Escape');
    // Roles and Remove are in the row's menu; Kill is the row's button.
    for (const [menu, open, dialog, cancel] of [
      [true, `app-agents-roles-${name}`, 'app-agents-roles-dialog', 'app-agents-roles-cancel'],
      [true, `app-agents-needs-${name}`, 'app-agents-needs-dialog', 'app-agents-needs-cancel'],
      [true, `app-agents-remove-${name}`, 'app-agents-remove-dialog', 'app-agents-remove-cancel'],
      [false, `app-agents-kill-${name}`, 'app-agents-kill-dialog', 'app-agents-kill-cancel'],
    ] as const) {
      if (menu) await p.getByTestId(`app-agents-actions-${name}`).click();
      await p.getByTestId(open).click();
      await expect(p.getByTestId(dialog)).toBeVisible();
      await check(p, `Service principals, ${dialog}`, theme);
      await p.getByTestId(cancel).click();
    }
    await p.getByTestId(`app-agents-kill-${name}`).click();
    await p.getByTestId('app-agents-kill-confirm').click();
    await expect(p.getByTestId('app-agents-kills-table')).toBeVisible();
    await check(p, 'Service principals, one killed', theme);
    await p.goto(appUrl('admin/policy'));
    const text = p.getByTestId('app-policy-text');
    await expect(text).not.toHaveValue('');
    await text.fill('permit (principal, action, resource) when { resource.nothing };');
    await p.getByTestId('app-policy-check').click();
    await expect(p.getByTestId('app-policy-problems')).toContainText('problem');
    await p.getByTestId('app-policy-schema').locator('summary').click();
    await check(p, 'The policy, with problems', theme);
    // The principal's kill is lifted, and it goes.
    await p.goto(appUrl('admin/agents'));
    await p.getByTestId(`app-agents-lift-${name}`).click();
    await expect(p.getByTestId(`app-agents-state-${name}`)).toHaveText('Active');
    await p.getByTestId(`app-agents-actions-${name}`).click();
    await p.getByTestId(`app-agents-remove-${name}`).click();
    await p.getByTestId('app-agents-remove-confirm').click();
    await expect(p.getByTestId(`app-agents-principal-${name}`)).toHaveCount(0);
    await p.context().close();
  }
  expect(found).toEqual([]);
});
