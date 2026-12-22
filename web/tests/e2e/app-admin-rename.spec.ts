// An admin renames a connection on its page in the app. On the `--dev` server, a
// VNC desktop whose password is a vault secret, opened once by its old name: a name that breaks the
// rule, its own and one in use are refused at the dialog's field, saying why; renamed, its page
// opens by the new name, its secret still bound, and its vaulted password still opens it from home;
// its recordings and audit entries are found by the new name, those made under the old one too.
// On the login server, frank renames a connection in a folder of its own that the policy in force
// names: its folder stays, and the policy names it by its new name (the policy is the server's,
// which the workers share: set and set back alone, as app-agents.spec.ts's is).

import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, focused } from './app-helpers.ts';
import { choose, cleanUp, field, fill, newSecret, openFromHome, passwordFile, save } from './app-admin-helpers.ts';
import { alone } from './app-policy-helpers.ts';
import { type Vnc, addTarget, env, startVnc, stopVnc, uniqueName } from './desktop-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

let made: { state: string; targets: string[]; secrets: string[] } | null = null;
let vnc: Vnc | null = null;
test.afterEach(async () => {
  if (made !== null) cleanUp(made.state, made.targets, made.secrets);
  made = null;
  if (vnc !== null) await stopVnc(vnc);
  vnc = null;
});

/** Opens the Rename dialog on the connection page of `name`: its field has the focus, holding the name. */
async function openRename(page: Page, name: string): Promise<void> {
  await page.getByTestId('app-admin-rename').click();
  await expect(page.getByTestId('app-admin-rename-dialog')).toBeVisible();
  await expect(page.getByTestId('app-admin-rename-field')).toBeFocused();
  await expect(page.getByTestId('app-admin-rename-field')).toHaveValue(name);
}

/** Renames to `to` in the open dialog, and waits for the page by the new name, saying so. */
async function rename(page: Page, from: string, to: string): Promise<void> {
  await page.getByTestId('app-admin-rename-field').fill(to);
  await page.getByTestId('app-admin-rename-save').click();
  await expect(page).toHaveURL(appUrl(`admin/targets/${to}`, new URL(page.url()).origin));
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Renamed ${from} to ${to}.`);
  await expect(field(page, 'name')).toHaveValue(to);
}

test('an admin renames a connection: refused names say why at the field, its vaulted password still opens it, and its recordings and audit entries are found by the new name @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const name = uniqueName('rn-vnc');
  const to = uniqueName('rn-new');
  made = { state, targets: [name, to], secrets: [`${name}-password`] };
  const password = randomBytes(6).toString('hex');
  const pw = passwordFile(password);
  try {
    vnc = await startVnc(['--password-file', pw.file]);
  } finally {
    pw.remove();
  }

  // Made in the app, its password a new secret; opened once by its name.
  await page.goto(appUrl('admin/targets/new'));
  await fill(page, 'name', name);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(vnc.port));
  expect(await newSecret(page, 'password_ref', password)).toBe(`${name}-password`);
  await save(page, name);
  await openFromHome(page, salsaUrl(), name);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();

  // Its page's Rename: what goes with it and that its sessions end, said first; no principal to
  // add for a desktop.
  await page.goto(appUrl(`admin/targets/${name}`));
  await openRename(page, name);
  await expect(page.getByTestId('app-admin-rename-dialog')).toContainText('Its secrets, roles and folder go with it');
  await expect(page.getByTestId('app-admin-rename-dialog')).toContainText('Sessions open on it end.');
  await expect(page.getByTestId('app-admin-rename-principal')).toHaveCount(0);

  // Refused at the field, saying why: the rule, its own name, a name in use (dev-ssh, the config
  // file's). Nothing is renamed.
  const fieldBox = page.getByTestId('app-admin-rename-field');
  for (const [typed, why] of [
    ['Web 1', 'New name: Use 1 to 63 lowercase letters, digits and dashes, starting with a letter or digit.'],
    ['sbx-mine', 'New name: Names starting sbx- are kept for agents’ sandboxes.'],
    [name, `New name: It is called ${name} already.`],
    ['dev-ssh', 'New name: A connection named dev-ssh exists'],
  ] as const) {
    await fieldBox.fill(typed);
    await page.getByTestId('app-admin-rename-save').click();
    await expect(page.getByTestId('app-admin-rename-errors')).toContainText(why);
    await expect(fieldBox).toHaveAttribute('aria-invalid', 'true');
    await expect(page.getByTestId('app-admin-rename-dialog')).toBeVisible();
  }
  // Cancel: the focus goes back to Rename, and the name is as it was.
  await page.getByTestId('app-admin-rename-cancel').click();
  await expect(page.getByTestId('app-admin-rename-dialog')).toBeHidden();
  expect(await focused(page)).toBe('app-admin-rename');
  await expect(field(page, 'name')).toHaveValue(name);

  // Renamed: its page by the new name, its secret still the one bound to it.
  await openRename(page, name);
  await rename(page, name, to);
  await expect(field(page, 'password_ref')).toHaveValue(`${name}-password`);
  await expect(page.getByTestId('admin-secret-note-password_ref')).toBeEmpty();
  await page.goto(appUrl(`admin/targets/${name}`));
  await expect(page.getByTestId('app-not-found')).toHaveText(new RegExp(`There is no connection ${name}\\.`));

  // Its vaulted password opens it from home by the new name.
  await openFromHome(page, salsaUrl(), to);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();
  await expect(page.getByTestId('app-home')).toBeVisible();

  // Its recordings, by the new name: the one made under the old name, and the new one.
  await page.goto(appUrl(`recordings?target=${to}`));
  const table = page.getByTestId('salsa-recordings-table');
  await expect(table.locator('tr', { hasText: name })).toHaveCount(1);
  await expect(table.locator('tr', { hasText: to })).toHaveCount(1);

  // Its audit entries, by the new name: its rename, and its adding under the old one.
  await page.goto(appUrl(`audit?subject=${to}`));
  const actions = page.getByTestId('app-audit-action-cell');
  await expect(actions.and(page.locator('[data-action="target.renamed"]'))).toHaveCount(1);
  await expect(actions.and(page.locator('[data-action="target.renamed"]'))).toHaveText('Renamed a connection');
  await expect(actions.and(page.locator('[data-action="target.added"]'))).toHaveCount(1);
});

test('a renamed connection keeps its folder, and the policy in force names it by its new name @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const name = uniqueName('rn-pol');
  const to = uniqueName('rn-pol-new');
  const folder = uniqueName('rn-folder');
  made = { state, targets: [name, to], secrets: [] };
  addTarget(state, name, 5999, ['--group', folder]);
  const frank = await appSignedIn(browser, 'frank@example.test', `admin/targets/${name}`);
  try {
    await expect(frank.getByTestId('app-admin-group')).toHaveValue(folder);
    await alone('policy', async () => {
      await frank.goto(appUrl('admin/policy', loginUrl()));
      const text = frank.getByTestId('app-policy-text');
      await expect(text).not.toHaveValue('');
      const original = await text.inputValue();
      const naming = `@id("keep-${name}")\nforbid (principal, action, resource == Salsa::Target::"${name}") when { false };\n`;
      try {
        await text.fill(`${original}\n${naming}`);
        await frank.getByTestId('app-policy-save').click();
        await expect(frank.getByTestId('app-policy-said')).toHaveText(/^Saved: version \d+ is in force\.$/);

        await frank.goto(appUrl(`admin/targets/${name}`, loginUrl()));
        await openRename(frank, name);
        await rename(frank, name, to);
        await expect(frank.getByTestId('app-admin-group')).toHaveValue(folder);

        // The policy in force names it by its new name, the rest as it was.
        await frank.goto(appUrl('admin/policy', loginUrl()));
        await expect(text).toHaveValue(`${original}\n${naming.replace(`Target::"${name}"`, `Target::"${to}"`)}`);
      } finally {
        await frank.goto(appUrl('admin/policy', loginUrl()));
        await text.fill(original);
        await frank.getByTestId('app-policy-save').click();
        await expect(frank.getByTestId('app-policy-said')).toHaveText(/^Saved: version \d+ is in force\.$/);
      }
    });
  } finally {
    const removed = await frank.request.delete(`${loginUrl()}/api/v1/admin/target-groups/${encodeURIComponent(folder)}?contents=true`, {
      headers: { 'sec-fetch-site': 'same-origin', 'if-match': '*' },
    });
    expect([204, 404], await removed.text()).toContain(removed.status());
  }
});
