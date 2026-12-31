// The admin's walk from the keyboard alone, in the dark theme, at a
// tablet's 768 × 1024, on the `--dev` server: an ssh target of the test's own (`sshTargetName`) added
// through the form and deleted from the table, every step `page.keyboard`. Each control the walk
// stops on shows its focus ring, and no admin route scrolls sideways.

import { expect, test } from '@playwright/test';

import { appUrl, focused, headingFocused, noSidewaysScroll, ringed, tabTo, withTheme } from './app-helpers.ts';
import { cleanUp, sshd } from './app-admin-helpers.ts';
import { env, sshTargetName } from './desktop-helpers.ts';

/** The test's target, named as it starts. */
let NAME = '';

test.afterEach(() => cleanUp(env('SALSA_E2E_STATE'), [NAME]));

test("an admin adds a target and deletes it with the keyboard alone, at a tablet's width @app", async ({ browser }) => {
  test.setTimeout(90_000);
  NAME = sshTargetName('adm-ssh-kbd');
  const s = sshd();
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 768, height: 1024 } });
  const page = await context.newPage();
  await withTheme(page, 'dark');
  const keys = page.keyboard;
  await page.goto(appUrl());
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await headingFocused(page);

  // Connections from the banner, by Shift+Tab from home's heading.
  await tabTo(page, 'app-nav-admin', true);
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-targets')).toBeVisible();
  await headingFocused(page);
  await expect(page.getByTestId('app-admin-table')).toBeVisible();
  await noSidewaysScroll(page);
  // The table's region scrolls inside itself, and takes the focus to do so.
  const region = page.locator('.ds-table[role=region]');
  await expect(region).toHaveAccessibleName('Connections');

  // Add a connection, then the form field by field.
  await tabTo(page, 'app-admin-add');
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-target-new')).toBeVisible();
  await headingFocused(page);
  await noSidewaysScroll(page);
  await tabTo(page, 'admin-field-name');
  await keys.type(NAME);
  // Tab enters the kind's group at the checked radio; the arrows move the choice, and back.
  await keys.press('Tab');
  expect(await focused(page)).toBe('admin-field-kind-ssh');
  await ringed(page);
  await keys.press('ArrowRight');
  await expect(page.getByTestId('admin-field-kind-vnc')).toBeChecked();
  // A desktop's fields: its certificate's CA, and its clipboard's settings among More options, folded.
  await expect(page.getByTestId('admin-field-cert_ca')).toBeVisible();
  await expect(page.getByTestId('admin-field-clipboard.mode')).toBeHidden();
  await keys.press('ArrowLeft');
  await expect(page.getByTestId('admin-field-kind-ssh')).toBeChecked();
  await expect(page.getByTestId('admin-field-name')).toHaveValue(NAME);
  for (const [id, value] of [
    ['admin-field-address.host', '127.0.0.1'],
    ['admin-field-address.port', String(s.port)],
    ['admin-field-user', s.user],
    ['admin-field-host_trust.sha256', s.host_key_sha256],
  ] as const) {
    await tabTo(page, id);
    await keys.type(value);
  }
  // Enter in a field submits the form.
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-targets')).toBeVisible();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${NAME}`);
  await headingFocused(page);

  // Its Delete in the row's menu (Enter opens it on Edit, End goes to Delete); the dialog's focus
  // is on Cancel; Shift+Tab to Delete, Enter.
  await tabTo(page, `app-admin-actions-${NAME}`);
  await noSidewaysScroll(page);
  await keys.press('Enter');
  expect(await focused(page)).toBe(`app-admin-edit-${NAME}`);
  await keys.press('End');
  expect(await focused(page)).toBe(`app-admin-delete-${NAME}`);
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-delete-dialog')).toBeVisible();
  expect(await focused(page)).toBe('app-admin-delete-cancel');
  await ringed(page);
  await keys.press('Shift+Tab');
  expect(await focused(page)).toBe('app-admin-delete-confirm');
  await ringed(page);
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Deleted ${NAME}`);
  await expect(page.getByTestId(`app-admin-target-${NAME}`)).toHaveCount(0);
  await headingFocused(page);

  // A target's own route, and the new target's with each kind, don't scroll sideways either.
  await page.goto(appUrl('admin/targets/dev-ssh'));
  await expect(page.getByTestId('app-admin-read-only')).toBeVisible();
  await noSidewaysScroll(page);
  for (const kind of ['vnc', 'rdp'] as const) {
    await page.goto(appUrl('admin/targets/new'));
    await page.getByTestId(`admin-field-kind-${kind}`).focus();
    await keys.press('Space');
    await expect(page.getByTestId(`admin-field-kind-${kind}`)).toBeChecked();
    await noSidewaysScroll(page);
  }
  await context.close();
});
