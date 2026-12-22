// Field templates in the app and the CLI, on the `--dev`
// server, whose browser is an admin: the dev agent's type_secret into a desktop's xterm prompt is
// held; its confirmation's page has no Remember this field while it is pending, and once the
// person confirms it there, names the field and registers it (a name in use is refused at the
// name). The target's page lists it (its field, its screen, the confirmation it came from) and
// `salsa template list` names it; Remove asks first, removes it, and the list says there is none.

import { randomBytes } from 'node:crypto';

import { expect, test } from '@playwright/test';

import { appUrl, axeViolations } from './app-helpers.ts';
import { heldOf } from './app-inbox-helpers.ts';
import { devMcp } from './app-runs-helpers.ts';
import { type Desktop, desktopFor, env, salsaCli, xtermCell } from './desktop-helpers.ts';

// bypassCSP: axe's script, as the a11y specs run it (app-helpers.ts's axeViolations).
test.use({ viewport: { width: 1400, height: 1300 }, bypassCSP: true });

let desktop: Desktop | undefined;
let handle: string | undefined;
let secret: string | undefined;
test.afterEach(async ({ page }) => {
  if (handle !== undefined) await devMcp(page, 'session_close', { handle }).catch(() => {});
  if (secret !== undefined && desktop !== undefined) salsaCli(['secret', 'remove', secret], desktop.state);
  await desktop?.done();
  desktop = undefined;
  handle = undefined;
  secret = undefined;
});

test('a confirmed type_secret’s field is remembered on its page, listed on its target’s page and by the CLI, and removed @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state);
  const target = desktop.target;
  secret = `${target}-otp`;
  expect(salsaCli(['secret', 'set', secret, '--target', target, '--typeable'], state, `Otp${randomBytes(6).toString('hex')}`).status).toBe(0);
  await page.goto(appUrl());
  await expect(page.getByTestId('app-home')).toBeVisible();
  const opened = await devMcp(page, 'session_open', { target, open_key: `template-${Date.now()}` });
  expect(opened.isError, JSON.stringify(opened.sc)).toBe(false);
  handle = opened.sc['handle'] as string;
  expect((await devMcp(page, 'observe', { handle })).isError).toBe(false);
  // The field: the xterm's prompt line, its first 40 cells, in screen pixels.
  const [c0, c1, r1] = [xtermCell(desktop.vnc, 0, 0), xtermCell(desktop.vnc, 1, 0), xtermCell(desktop.vnc, 0, 1)];
  const [cw, ch] = [c1.x - c0.x, r1.y - c0.y];
  const region = { x: Math.round(c0.x - cw / 2), y: Math.round(c0.y - ch / 2), width: Math.round(40 * cw), height: Math.round(ch) };
  const held = heldOf(await devMcp(page, 'act', { handle, space: 'screen', return: 'none', actions: [{ type: 'type_secret', ref: secret, region }] }));

  // Pending: Confirm and Decline, and nothing to remember yet.
  await page.goto(appUrl(`confirmations/${held.id}`));
  await expect(page.getByTestId('app-confirm-yes')).toBeVisible();
  await expect(page.getByTestId('app-confirm-template')).toHaveCount(0);
  await page.getByTestId('app-confirm-yes').click();
  await expect(page.getByTestId('app-confirm-state')).toHaveAttribute('data-status', 'confirmed');

  // Confirmed: Remember this field, a name required.
  const form = page.getByTestId('app-confirm-template');
  await expect(form).toBeVisible();
  expect(await axeViolations(page)).toEqual([]);
  await page.getByTestId('app-confirm-template-submit').click();
  await expect(page.getByTestId('app-confirm-template-errors')).toContainText('Give the template a name.');
  await page.getByLabel('Template name').fill('login-otp');
  await page.getByTestId('app-confirm-template-submit').click();
  await expect(page.getByTestId('app-confirm-template-done')).toHaveText(`Remembered as the field template login-otp of ${target}.`);

  // Once more, on the page read again: the name is in use.
  await page.reload();
  await page.getByLabel('Template name').fill('login-otp');
  await page.getByTestId('app-confirm-template-submit').click();
  await expect(page.getByTestId('app-confirm-template-errors')).toContainText(`${target} has a field template named login-otp already`);

  // The CLI names it.
  const listed = salsaCli(['template', 'list', target, '--json'], state);
  expect(listed.status, listed.stderr).toBe(0);
  expect((JSON.parse(listed.stdout) as { templates: { name: string }[] }).templates.map((t) => t.name)).toEqual(['login-otp']);

  // Its target's page lists it, from the confirmation's link.
  await page.reload();
  await page.getByLabel('Template name').fill('admin-otp');
  await page.getByTestId('app-confirm-template-submit').click();
  await page.getByTestId('app-confirm-template-target').click();
  const table = page.getByTestId('admin-templates-table');
  await expect(table).toBeVisible();
  const row = table.locator('tr', { has: page.getByTestId('admin-template-login-otp') });
  await expect(row).toContainText(held.id);
  await expect(row).toContainText(`${Math.round(40 * cw)}×${Math.round(ch)} at ${region.x}, ${region.y}`);
  await expect(table.locator('tbody tr')).toHaveCount(2);
  expect(await axeViolations(page)).toEqual([]);

  // Remove asks first; Cancel keeps it.
  await page.getByTestId('admin-template-remove-login-otp').click();
  await expect(page.getByTestId('admin-template-remove-dialog')).toContainText('Remove the field template login-otp?');
  await page.getByTestId('admin-template-remove-cancel').click();
  await expect(page.getByTestId('admin-template-login-otp')).toBeVisible();
  for (const name of ['login-otp', 'admin-otp']) {
    await page.getByTestId(`admin-template-remove-${name}`).click();
    await page.getByTestId('admin-template-remove-confirm').click();
    await expect(page.getByTestId('admin-templates-status')).toHaveText(`Removed the field template ${name}.`);
  }
  await expect(page.getByTestId('admin-templates-none')).toBeVisible();
  const after = salsaCli(['template', 'list', target, '--json'], state);
  expect(JSON.parse(after.stdout)).toEqual({ templates: [] });
});
