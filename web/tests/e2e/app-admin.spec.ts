// The admin's connections in the app. On the
// `--dev` server, whose browser is an admin, the tests make targets of their own under unique names
// (an ssh one on the test sshd, `sshTargetName`'s, and testenv desktops) and delete them. On the login server, frank
// is the admin and grace has `staff`: the one target made there is granted to `staff` alone, so
// the other users' lists, which other tests count, never change.

import { spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { type Request, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, auditEntries, expectTitle, headingFocused } from './app-helpers.ts';
import { choose, cleanUp, deleteFromRow, duplicateFromRow, field, fill, moreOptions, newSecret, openFromHome, passwordFile, save, sshd } from './app-admin-helpers.ts';
import { type Rdp, type Vnc, addTarget, env, removeTarget, salsaCli, sshTargetName, startRdp, startVnc, stopVnc, uniqueName } from './desktop-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

let made: { state: string; targets: string[]; secrets: string[] } | null = null;
const desktops: (Vnc | Rdp)[] = [];
test.afterEach(async () => {
  if (made !== null) cleanUp(made.state, made.targets, made.secrets);
  made = null;
  for (const d of desktops.splice(0)) await stopVnc(d);
});

test('an admin adds an ssh, a vnc and an rdp target in the app, and each opens @app', async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const vncName = uniqueName('adm-vnc');
  const rdpName = uniqueName('adm-rdp');
  const sshName = sshTargetName('adm-ssh');
  made = { state, targets: [sshName, vncName, rdpName], secrets: [`${vncName}-password`, `${rdpName}-password`] };
  const vncPassword = randomBytes(6).toString('hex');
  const pw = passwordFile(vncPassword);
  let vnc: Vnc;
  try {
    vnc = await startVnc(['--password-file', pw.file]);
  } finally {
    pw.remove();
  }
  desktops.push(vnc);
  const rdp = await startRdp();
  desktops.push(rdp);
  const s = sshd();

  // The banner's Connections, then Add a connection.
  await page.goto(appUrl());
  // The folders' list, read as Connections opens.
  const folders = page.waitForResponse((r) => new URL(r.url()).pathname === '/api/v1/admin/target-groups');
  await page.getByTestId('app-nav-admin').click();
  await expect(page.getByTestId('app-admin-targets')).toBeVisible();
  await expect(page.getByTestId('app-nav-admin')).toHaveAttribute('aria-current', 'page');
  await expectTitle(page, 'Connections · Salsa');
  // This server has no folder (no spec makes one here): once its folders are read, Connections
  // shows no breadcrumb, no folders' table and no Folder column, as before folders.
  expect((await folders).status()).toBe(200);
  await expect(page.getByTestId('app-admin-table')).toBeVisible();
  await expect(page.getByTestId('app-admin-folders-box')).toHaveCount(0);
  await expect(page.getByTestId('app-admin-table').getByRole('columnheader', { name: 'Folder', exact: true })).toHaveCount(0);

  // SSH: the sshd's host, port, user and pin.
  await page.getByTestId('app-admin-add').click();
  await expect(page.getByTestId('app-admin-target-new')).toBeVisible();
  await expectTitle(page, 'New connection · Salsa');
  await fill(page, 'name', sshName);
  await expect(field(page, 'kind-ssh')).toBeChecked();
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(s.port));
  await fill(page, 'user', s.user);
  await fill(page, 'host_trust.sha256', s.host_key_sha256);
  await save(page, sshName);

  // VNC, with a new secret for its password.
  await page.getByTestId('app-admin-add').click();
  await fill(page, 'name', vncName);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(vnc.port));
  await expect(await newSecret(page, 'password_ref', vncPassword)).toBe(`${vncName}-password`);
  await save(page, vncName);

  // RDP: NTLM, the vault's credentials with a new secret; the logon left to the authentication.
  await page.getByTestId('app-admin-add').click();
  await fill(page, 'name', rdpName);
  await choose(page, 'kind', 'rdp');
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(rdp.port));
  await fill(page, 'cert_sha256', rdp.cert_sha256);
  await choose(page, 'login.auth.type', 'ntlm');
  await expect(field(page, 'login.auth.realm')).toHaveCount(0);
  await fill(page, 'login.credentials.user', rdp.user);
  await newSecret(page, 'login.credentials.password_ref', rdp.password);
  await save(page, rdpName);

  // Each listed, with its kind, address and source.
  for (const [name, kind, port] of [
    [sshName, 'SSH', s.port],
    [vncName, 'VNC', vnc.port],
    [rdpName, 'RDP', rdp.port],
  ] as const) {
    const row = page.getByTestId('app-admin-table').locator('tr', { has: page.getByTestId(`app-admin-target-${name}`) });
    await expect(row).toContainText(kind);
    await expect(row).toContainText(`127.0.0.1:${port}`);
    // One made here says nothing of where it came from; one of the config file says so.
    await expect(page.getByTestId(`app-admin-source-${name}`)).toHaveCount(0);
  }
  await page.getByTestId('app-admin-search').fill('dev-ssh');
  await expect(page.getByTestId('app-admin-source-dev-ssh')).toHaveText('From the server’s config file');
  await page.getByTestId('app-admin-search').fill('');
  // The form's empty logon resolved by the authentication: NTLM delegates.
  await page.getByTestId(`app-admin-target-${rdpName}`).click();
  await expect(field(page, 'login.logon')).toHaveValue('delegate');
  await expect(field(page, 'login.credentials.password_ref')).toHaveValue(`${rdpName}-password`);
  await page.getByTestId('app-admin-cancel').click();
  await expect(page.getByTestId('app-admin-targets')).toBeVisible();

  // Each opens from home, and its first picture shows.
  for (const name of [sshName, vncName, rdpName]) {
    await openFromHome(page, salsaUrl(), name);
    await page.getByTestId('app-session-menu').click();
    await page.getByTestId('app-session-close').click();
    await expect(page.getByTestId('app-home')).toBeVisible();
  }
});

test('a user of the role the admin grants finds the new target and opens it @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const staffName = sshTargetName('adm-staff-ssh');
  made = { state, targets: [staffName], secrets: [] };
  const s = sshd();
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/targets');
  await expect(frank.getByTestId('app-nav-admin')).toBeVisible();
  await frank.getByTestId('app-admin-add').click();
  await fill(frank, 'name', staffName);
  await fill(frank, 'address.host', '127.0.0.1');
  await fill(frank, 'address.port', String(s.port));
  await fill(frank, 'user', s.user);
  await fill(frank, 'host_trust.sha256', s.host_key_sha256);
  await fill(frank, 'roles', 'staff');
  await save(frank, staffName);
  const row = frank.getByTestId('app-admin-table').locator('tr', { has: frank.getByTestId(`app-admin-target-${staffName}`) });
  await expect(row).toContainText('staff');

  // grace has staff: home lists it, alone, and it opens.
  const grace = await appSignedIn(browser, 'grace@example.test');
  await expect(grace.getByTestId('app-nav-admin')).toHaveCount(0);
  await expect(grace.getByTestId('salsa-targets-list').locator('a')).toHaveCount(1);
  await expect(grace.getByTestId(`salsa-target-${staffName}`)).toBeVisible();
  await openFromHome(grace, loginUrl(), staffName);
  await grace.context().close();

  // frank deletes it from the table.
  await deleteFromRow(frank, staffName);
  await expect(frank.getByTestId('app-admin-delete-cancel')).toBeFocused();
  await frank.getByTestId('app-admin-delete-confirm').click();
  await expect(frank.getByTestId('app-admin-status')).toHaveText(`Deleted ${staffName}`);
  await expect(frank.getByTestId(`app-admin-target-${staffName}`)).toHaveCount(0);
  await frank.context().close();
});

test("a desktop's password under 8 bytes is given in the form's New secret, which saves the target first @app", async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const name = uniqueName('adm-short');
  const switched = uniqueName('adm-switch');
  made = { state, targets: [name, switched], secrets: [`${name}-password`, `${switched}-password`] };
  // A Mac account's password may be this short.
  const password = 'bob12';
  const pw = passwordFile(password);
  let vnc: Vnc;
  try {
    vnc = await startVnc(['--password-file', pw.file]);
  } finally {
    pw.remove();
  }
  desktops.push(vnc);
  const listed = () => (JSON.parse(salsaCli(['secret', 'list', '--json'], state).stdout) as { secrets: { name: string; targets: string[] }[] }).secrets;
  const dialog = page.getByTestId('app-admin-secret-dialog');
  const errors = page.getByTestId('app-admin-secret-errors');

  // A new ssh target's New secret: the rule, and a short value refused, as the server refuses it.
  await page.goto(appUrl('admin/targets/new'));
  await fill(page, 'name', name);
  await page.getByTestId('admin-secret-new-password_ref').click();
  // The dialog asks for a password in a person's words, not the vault's.
  await expect(dialog.getByRole('heading')).toHaveText('Set a password');
  await expect(page.getByTestId('app-admin-secret-value')).toHaveAccessibleName('Password');
  await expect(page.getByTestId('app-admin-secret-name')).toHaveAccessibleName('Name in the vault');
  await expect(page.getByTestId('app-admin-secret-value')).toHaveAccessibleDescription(
    'On one line: 8 to 1,024 bytes, or 1 to 1,024 when each connection it is sent to is a VNC or RDP one.',
  );
  await page.getByTestId('app-admin-secret-value').fill(password);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(errors).toContainText('/value must be 8 to 1024 bytes');
  await expect(errors).not.toContainText('saved as a VNC or RDP connection first');
  await page.getByTestId('app-admin-secret-cancel').click();
  await expect(dialog).toBeHidden();

  // As VNC with no host: the dialog says the target must be saved first, and why it wasn't.
  await choose(page, 'kind', 'vnc');
  await page.getByTestId('admin-secret-new-password_ref').click();
  await expect(page.getByTestId('app-admin-secret-value')).toHaveAccessibleDescription(
    `On one line: 8 to 1,024 bytes, or 1 to 1,024 when each connection it is sent to is a VNC or RDP one. A value under 8 bytes saves ${name} first, as the form is.`,
  );
  await page.getByTestId('app-admin-secret-value').fill(password);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(errors).toContainText(`A value under 8 bytes needs ${name} saved as a VNC or RDP connection first, and it wasn’t saved:`);
  await expect(errors).toContainText('Host: is empty');
  await page.getByTestId('app-admin-secret-cancel').click();
  await expect(dialog).toBeHidden();
  await expectTitle(page, 'New connection · Salsa');
  expect(listed().some((s) => s.name === `${name}-password`)).toBe(false);

  // With its host: Save saves the target, then the secret, and the target opens as saved.
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(vnc.port));
  await page.getByTestId('admin-secret-new-password_ref').click();
  await page.getByTestId('app-admin-secret-value').fill(password);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(dialog).toBeHidden();
  await expectTitle(page, `${name} · Salsa`);
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name} and its secret ${name}-password`);
  await expect(field(page, 'name')).toHaveAttribute('readonly', '');
  await expect(field(page, 'password_ref')).toHaveValue(`${name}-password`);
  expect(listed().find((s) => s.name === `${name}-password`)?.targets).toEqual([name]);
  await openFromHome(page, salsaUrl(), name);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();

  // An ssh target switched to VNC in its form: the same, and the form stays, saved.
  const s = sshd();
  const added = salsaCli(['target', 'add', switched, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256], state);
  expect(added.status, added.stderr).toBe(0);
  await page.goto(appUrl(`admin/targets/${switched}`));
  await expect(field(page, 'user')).toHaveValue(s.user);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'user', '');
  await fill(page, 'address.port', String(vnc.port));
  await expect(await newSecret(page, 'password_ref', password)).toBe(`${switched}-password`);
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${switched} and its secret ${switched}-password`);
  await save(page, switched);
  const row = page.getByTestId('app-admin-table').locator('tr', { has: page.getByTestId(`app-admin-target-${switched}`) });
  await expect(row).toContainText('VNC');
  await openFromHome(page, salsaUrl(), switched);
});

test("a short secret's target is saved only when the secret can be, and then names the secret the dialog saved @app", async ({ page }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_STATE');
  const left = uniqueName('adm-left');
  const raced = uniqueName('adm-raced');
  const other = uniqueName('adm-other');
  made = { state, targets: [left, raced, other], secrets: [`${left}-password`, `${left}-pw`, `${raced}-password`, `${raced}-pw`] };
  const password = 'bob12';
  const pw = passwordFile(password);
  let vnc: Vnc;
  try {
    vnc = await startVnc(['--password-file', pw.file]);
  } finally {
    pw.remove();
  }
  desktops.push(vnc);
  const stored = (name: string) => salsaCli(['target', 'list', '--json'], state).stdout.includes(`"${name}"`);
  const dialog = page.getByTestId('app-admin-secret-dialog');
  const errors = page.getByTestId('app-admin-secret-errors');
  const secretsListed = () => page.waitForResponse((r) => r.request().method() === 'GET' && new URL(r.url()).pathname === '/api/v1/admin/secrets');
  const s = sshd();

  // A secret left in the vault under the name the dialog offers (as after a target was deleted and
  // made again): refused before the target is saved, then saved under another name.
  expect(salsaCli(['secret', 'set', `${left}-password`, '--target', left], state, 'oldlongpassword').status).toBe(0);
  const listedLeft = secretsListed();
  await page.goto(appUrl('admin/targets/new'));
  await listedLeft;
  await fill(page, 'name', left);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(vnc.port));
  await fill(page, 'user', 'bob');
  await page.getByTestId('admin-secret-new-password_ref').click();
  await page.getByTestId('app-admin-secret-value').fill(password);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(errors).toContainText(`A secret named ${left}-password exists`);
  expect(stored(left)).toBe(false);
  await page.getByTestId('app-admin-secret-name').fill(`${left}-pw`);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(dialog).toBeHidden();
  await expectTitle(page, `${left} · Salsa`);
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${left} and its secret ${left}-pw`);
  await page.reload();
  await expect(field(page, 'password_ref')).toHaveValue(`${left}-pw`);
  await openFromHome(page, salsaUrl(), left);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();

  // A refusal the dialog couldn't foresee (the secret made after the page listed the vault), after
  // it saved an ssh target switched to VNC: the target names the secret saved under a new name.
  const added = salsaCli(['target', 'add', raced, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256], state);
  expect(added.status, added.stderr).toBe(0);
  const listedRaced = secretsListed();
  await page.goto(appUrl(`admin/targets/${raced}`));
  await listedRaced;
  await expect(field(page, 'user')).toHaveValue(s.user);
  expect(salsaCli(['secret', 'set', `${raced}-password`, '--target', raced], state, 'oldlongpassword').status).toBe(0);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'user', '');
  await fill(page, 'address.port', String(vnc.port));
  await page.getByTestId('admin-secret-new-password_ref').click();
  await page.getByTestId('app-admin-secret-value').fill(password);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(errors).toContainText(`A secret named ${raced}-password exists`);
  await page.getByTestId('app-admin-secret-name').fill(`${raced}-pw`);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${raced} and its secret ${raced}-pw`);
  await expect(field(page, 'password_ref')).toHaveValue(`${raced}-pw`);
  await page.reload();
  await expect(field(page, 'kind-vnc')).toBeChecked();
  await expect(field(page, 'password_ref')).toHaveValue(`${raced}-pw`);
  await openFromHome(page, salsaUrl(), raced);
  await page.getByTestId('app-session-menu').click();
  await page.getByTestId('app-session-close').click();

  // Bound also to an ssh target, the short value is refused by the server, and nothing is saved.
  const otherAdded = salsaCli(['target', 'add', other, '--kind', 'ssh', '--host', '127.0.0.1', '--port', String(s.port), '--user', s.user, '--host-key', s.host_key_sha256], state);
  expect(otherAdded.status, otherAdded.stderr).toBe(0);
  const mixed = uniqueName('adm-mixed');
  made.targets.push(mixed);
  made.secrets.push(`${mixed}-password`);
  await page.goto(appUrl('admin/targets/new'));
  await fill(page, 'name', mixed);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(vnc.port));
  await page.getByTestId('admin-secret-new-password_ref').click();
  await page.getByTestId('app-admin-secret-value').fill(password);
  await page.getByTestId('app-admin-secret-targets').fill(`${mixed} ${other}`);
  await page.getByTestId('app-admin-secret-save').click();
  await expect(errors).toContainText('/value must be 8 to 1024 bytes');
  expect(stored(mixed)).toBe(false);
  await page.getByTestId('app-admin-secret-cancel').click();
  await expect(dialog).toBeHidden();
  await expectTitle(page, 'New connection · Salsa');
  await expect(page.getByTestId('app-admin-status')).toHaveText('');
});

test('an edit made since the page loaded is refused, and Reload shows it @app', async ({ browser }) => {
  const state = env('SALSA_E2E_STATE');
  const name = uniqueName('adm-stale');
  made = { state, targets: [name], secrets: [] };
  addTarget(state, name, 5999);
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const first = await context.newPage();
  const second = await context.newPage();
  for (const page of [first, second]) {
    await page.goto(appUrl(`admin/targets/${name}`));
    // The clipboard's settings are under More options: folded while they are the defaults.
    await expect(field(page, 'clipboard.max_bytes')).toBeHidden();
    await moreOptions(page);
    await expect(field(page, 'clipboard.max_bytes')).toHaveValue('1048576');
    await expect(field(page, 'name')).toHaveAttribute('readonly', '');
    await expectTitle(page, `${name} · Salsa`);
  }
  await fill(second, 'clipboard.max_bytes', '4096');
  await save(second, name);
  await fill(first, 'clipboard.max_bytes', '2048');
  await first.getByTestId('app-admin-save').click();
  const stale = first.getByTestId('app-admin-stale');
  await expect(stale).toBeVisible();
  await expect(stale).toHaveAttribute('role', 'alert');
  await expect(stale).toContainText('This connection changed since you opened it.');
  // Reload with the keyboard: its button goes with the alert, and the focus goes to the reloaded
  // form's first field, not the page's body.
  await first.getByTestId('app-admin-reload').press('Enter');
  await expect(stale).toBeHidden();
  await expect(field(first, 'clipboard.max_bytes')).toHaveValue('4096');
  await expect(field(first, 'name')).toBeFocused();

  // Removed between the stale alert and Reload: the page says there is no such connection, and the
  // focus is at the page's heading, the not-found words after it, not the page's body. The stale
  // save is answered 412 by the test, so that the connection is there until it is removed.
  const put = new RegExp(`/api/v1/admin/targets/${name}$`);
  await first.route(put, (route) =>
    route.request().method() === 'PUT'
      ? route.fulfill({
          status: 412,
          contentType: 'application/problem+json',
          body: JSON.stringify({ type: 'about:blank', title: 'Precondition Failed', status: 412, code: 'stale', detail: 'the target changed', retryable: false }),
        })
      : route.continue(),
  );
  await fill(first, 'clipboard.max_bytes', '2048');
  await first.getByTestId('app-admin-save').click();
  await expect(stale).toBeVisible();
  await first.unroute(put);
  removeTarget(state, name);
  await first.getByTestId('app-admin-reload').press('Enter');
  await expect(first.getByTestId('app-not-found')).toContainText(`There is no connection ${name}.`);
  await headingFocused(first);
  await expect(first.locator('main h1')).toHaveText(name);
  await context.close();
});

test("a target is duplicated with its secret's binding shown, and deleted from the list @app", async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  const source = uniqueName('adm-dup');
  const copy = `${source}-2`;
  const secret = `${source}-pw`;
  const own = `${copy}-own`;
  made = { state, targets: [source, copy], secrets: [secret, own] };
  addTarget(state, source, 5999, ['--password-ref', secret, '--role', 'staff']);
  expect(salsaCli(['secret', 'set', secret, '--target', source], state, 'first-value-1').status).toBe(0);

  await page.goto(appUrl(`admin/targets?q=${source}`));
  await duplicateFromRow(page, source);
  await expect(page.getByTestId('app-admin-target-new')).toBeVisible();
  await expect(page.getByTestId('app-admin-copy-of')).toHaveText(`A copy of ${source}`);
  await expect(field(page, 'name')).toHaveValue('');
  await expect(field(page, 'kind-vnc')).toBeChecked();
  await expect(field(page, 'password_ref')).toHaveValue(secret);
  await expect(field(page, 'roles')).toHaveValue('staff');
  await fill(page, 'name', copy);
  const note = page.getByTestId('admin-secret-note-password_ref');
  await expect(note).toHaveText(`This connection can’t use ${secret} yet: change the password to allow it.`);

  // Replace value: the secret's name read-only, its targets and this one; the note goes.
  await page.getByTestId('admin-secret-replace-password_ref').click();
  await expect(page.getByTestId('app-admin-secret-value')).toBeFocused();
  await expect(page.getByTestId('app-admin-secret-name')).toHaveValue(secret);
  await expect(page.getByTestId('app-admin-secret-name')).toHaveAttribute('readonly', '');
  await expect(page.getByTestId('app-admin-secret-targets')).toHaveValue(`${source} ${copy}`);
  await page.getByTestId('app-admin-secret-value').fill('second-value-2');
  await page.getByTestId('app-admin-secret-save').click();
  await expect(page.getByTestId('app-admin-secret-dialog')).toBeHidden();
  await expect(note).toHaveText('');
  await expect(field(page, 'password_ref')).toBeFocused();
  const listed = (JSON.parse(salsaCli(['secret', 'list', '--json'], state).stdout) as { secrets: { name: string; targets: string[] }[] }).secrets;
  expect(listed.find((s) => s.name === secret)?.targets).toEqual([source, copy].sort());
  await save(page, copy);
  expect(salsaCli(['secret', 'set', own, '--target', copy], state, 'own-value-12').status).toBe(0);

  // Delete from the table: Cancel has the focus; Escape keeps it; then Delete. The dialog says
  // what happens to the secrets bound to it: the copy's
  // own is deleted, and the shared one stays bound to the source.
  await page.getByTestId('app-admin-search').fill(source);
  // Its row menu: Edit, Duplicate, then Delete, set apart.
  const button = page.getByTestId(`app-admin-actions-${copy}`);
  await expect(button).toHaveAccessibleName(`More actions for ${copy}`);
  await button.click();
  await expect(page.getByTestId(`app-admin-actions-${copy}-wrap`).getByRole('menuitem')).toHaveText(['Edit', 'Duplicate', 'Delete']);
  await page.getByTestId(`app-admin-delete-${copy}`).click();
  const dialog = page.getByTestId('app-admin-delete-dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText(`Delete ${copy}?`);
  await expect(dialog).toContainText('Sessions open on it end within seconds, and no new one can open.');
  await expect(dialog.getByTestId('app-admin-delete-secrets')).toContainText('Its secrets are unbound from it:');
  await expect(dialog.getByTestId('app-admin-delete-secret')).toHaveText([`${own} is deleted: it is bound to this connection alone.`, `${secret} stays bound to ${source}.`]);
  await expect(page.getByTestId('app-admin-delete-cancel')).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(button).toBeFocused();
  await deleteFromRow(page, copy);
  await expect(page.getByTestId('app-admin-delete-confirm')).toHaveClass(/\bdanger\b/);
  await page.getByTestId('app-admin-delete-confirm').click();
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Deleted ${copy}`);
  await expect(page.getByTestId(`app-admin-target-${copy}`)).toHaveCount(0);
  await expect(page.getByTestId(`app-admin-target-${source}`)).toBeVisible();
  await headingFocused(page);
  const after = (JSON.parse(salsaCli(['secret', 'list', '--json'], state).stdout) as { secrets: { name: string; targets: string[] }[] }).secrets;
  expect(after.find((s) => s.name === own)).toBeUndefined();
  expect(after.find((s) => s.name === secret)?.targets).toEqual([source]);
  const removed = auditEntries(state).filter((e) => e.action === 'target.removed' && e.subject === copy);
  expect(removed.at(-1)?.detail).toEqual({ secrets_unbound: [secret], secrets_removed: [own] });
});

test("Save and test saves a connection and shows its test's result in place, on its own page @app", async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  const name = sshTargetName('adm-save-test');
  made = { state, targets: [name], secrets: [] };
  const s = sshd();
  await page.goto(appUrl('admin/targets/new'));
  await fill(page, 'name', name);
  // A host and its port share a line; a new connection's Fetch comes before its pin's field.
  const host = await field(page, 'address.host').boundingBox();
  const port = await field(page, 'address.port').boundingBox();
  expect(port!.y).toBe(host!.y);
  expect(port!.x).toBeGreaterThan(host!.x + host!.width);
  expect(port!.width).toBeLessThan(host!.width);
  const fetch = await page.getByTestId('admin-fetch-ssh-button').boundingBox();
  expect(fetch!.y).toBeLessThan((await field(page, 'host_trust.sha256').boundingBox())!.y);
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(s.port));
  await fill(page, 'user', s.user);
  await fill(page, 'host_trust.sha256', s.host_key_sha256);
  await page.getByTestId('app-admin-save-test').click();
  // Saved, and on its own page, tested as saved: the host reached and its key the trusted one.
  await expect(page).toHaveURL(appUrl(`admin/targets/${name}`));
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name}`);
  await expect(page.getByTestId('admin-test-result')).toBeVisible();
  await expect(page.getByTestId('admin-test-reach')).toHaveAttribute('data-step', 'passed');
  await expect(page.getByTestId('admin-test-trust')).toHaveAttribute('data-step', 'passed');
  // Changed and saved again the same way: the page stays, saved, with a new result and the focus
  // in the form.
  await fill(page, 'address.port', '1');
  await page.getByTestId('app-admin-save-test').click();
  await expect(page.getByTestId('admin-test-reach')).toHaveAttribute('data-step', 'failed');
  await expect(page).toHaveURL(appUrl(`admin/targets/${name}`));
  await expect(page.getByTestId('app-admin-status')).toHaveText(`Saved ${name}`);
  await expect(field(page, 'address.port')).toHaveValue('1');
  await expect(field(page, 'name')).toBeFocused();
  // Save alone goes to the list, as before, and tests nothing.
  await save(page, name);
});

test("a new name against its rule is told so in plain words as its field is left, and a refused field's error goes once it is changed @app", async ({ page }) => {
  await page.goto(appUrl('admin/targets/new'));
  const name = field(page, 'name');
  const rule = /Use 1 to 63 lowercase letters, digits and dashes, starting with a letter or digit\./;
  // Nothing is wrong while it is typed; the rule is said once the field is left.
  await name.fill('Web 1');
  await expect(name).not.toHaveAttribute('aria-invalid', 'true');
  await name.press('Tab');
  await expect(name).toHaveAttribute('aria-invalid', 'true');
  await expect(name).toHaveAccessibleDescription(rule);
  // Save says the same in the summary, without asking the server: the page stays.
  let puts = 0;
  await page.route(/\/api\/v1\/admin\/targets\//, (route) => {
    if (route.request().method() === 'PUT') puts += 1;
    return route.continue();
  });
  await page.getByTestId('app-admin-save').click();
  const summary = page.getByTestId('app-admin-errors');
  await expect(summary).toBeFocused();
  // With it, the pin its kind needs and doesn't have yet: both at once, not one after the other.
  await expect(summary.locator('h2')).toHaveText('There are 2 problems');
  await expect(summary.getByRole('link').first()).toHaveText(rule);
  await expect(summary.getByRole('link').first()).toContainText('Name: ');
  await expect(summary.getByRole('link').nth(1)).toHaveText('Host key pin: Fetch the host’s key, or paste its pin.');
  await expect(summary).not.toContainText('must match');
  expect(puts).toBe(0);
  // A name kept for agents' sandboxes, likewise.
  await name.fill('sbx-mine');
  await name.press('Tab');
  await expect(name).toHaveAccessibleDescription(/Names starting sbx- are kept for agents’ sandboxes\./);
  // Put right, its field no longer says so.
  await name.fill('web-1');
  await expect(name).not.toHaveAttribute('aria-invalid', 'true');
  // What the server refuses (a port out of range) is said at its field until that field changes.
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', '70000');
  await fill(page, 'user', 'deploy');
  await fill(page, 'host_trust.sha256', 'SHA256:not-a-pin');
  await page.getByTestId('app-admin-save').click();
  const port = field(page, 'address.port');
  await expect(port).toHaveAttribute('aria-invalid', 'true');
  await fill(page, 'address.port', '7000');
  await expect(port).not.toHaveAttribute('aria-invalid', 'true');
  await expectTitle(page, 'New connection · Salsa');
});

test("the server's validation errors are named at their fields and in the summary @app", async ({ page }) => {
  const state = env('SALSA_E2E_STATE');
  const name = uniqueName('adm-bad');
  made = { state, targets: [name], secrets: [] };
  await page.goto(appUrl('admin/targets/new'));
  await fill(page, 'name', name);
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', '70000');
  await fill(page, 'user', 'deploy');
  await fill(page, 'host_trust.sha256', 'SHA256:not-a-pin');

  // The port: its own error, and the summary with the focus, linking to it.
  await page.getByTestId('app-admin-save').click();
  const summary = page.getByTestId('app-admin-errors');
  await expect(summary).toBeFocused();
  await expect(summary).toHaveAttribute('role', 'alert');
  await expect(summary.locator('h2')).toHaveText('There is 1 problem');
  const port = field(page, 'address.port');
  await expect(port).toHaveAttribute('aria-invalid', 'true');
  await expect(port).toHaveAccessibleDescription(/^is 70000; it must be from 1 to 65535/);
  const link = summary.getByRole('link');
  await expect(link).toHaveAttribute('href', '#admin-field-address.port');
  await expect(link).toContainText('Port');
  await link.click();
  await expect(port).toBeFocused();
  await expect(page).toHaveURL(appUrl('admin/targets/new'));

  // Then the pin, at its field: the port's error goes. What was typed isn't said back.
  await fill(page, 'address.port', '22');
  await page.getByTestId('app-admin-save').click();
  await expect(summary).toBeFocused();
  const pin = field(page, 'host_trust.sha256');
  await expect(pin).toHaveAttribute('aria-invalid', 'true');
  await expect(summary).not.toContainText('not "');
  // Left empty, it says what to do, in the form's words.
  await pin.fill('');
  await page.getByTestId('app-admin-save').click();
  await expect(summary.getByRole('link')).toHaveText('Host key pin: Fetch the host’s key, or paste its pin.');
  await expect(pin).toHaveAccessibleDescription(/Fetch the host’s key, or paste its pin\.$/);
  await expect(summary).toBeFocused();
  await expect(port).not.toHaveAttribute('aria-invalid', 'true');
  await expect(summary.getByRole('link')).toHaveAttribute('href', '#admin-field-host_trust.sha256');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Enter');
  await expect(pin).toBeFocused();
  // Nothing was written.
  expect(salsaCli(['target', 'list', '--json'], state).stdout).not.toContain(name);
});

test("someone who isn't an admin sees no Connections, and the admin routes refuse them @app", async ({ browser }) => {
  const alice = await appSignedIn(browser, 'alice@example.test');
  await expect(alice.getByTestId('app-nav-targets')).toBeVisible();
  await expect(alice.getByTestId('app-nav-admin')).toHaveCount(0);
  for (const [path, root] of [
    ['admin/targets', 'app-admin-targets'],
    ['admin/targets/new', 'app-admin-target-new'],
    ['admin/targets/new?from=dev-ssh', 'app-admin-target-new'],
    ['admin/targets/dev-ssh', 'app-admin-target'],
  ] as const) {
    await alice.goto(appUrl(path, loginUrl()));
    await expect(alice.getByTestId(root)).toBeVisible();
    const forbidden = alice.getByTestId('app-forbidden');
    await expect(forbidden).toContainText('Only an admin of this server can see this.');
    await expect(alice.getByTestId('app-admin-form')).toHaveCount(0);
    await expect(alice.getByTestId('app-admin-table')).toHaveCount(0);
    // The page header's action is an admin's: no Add a connection beside the refusal.
    await expect(alice.getByTestId('app-admin-add')).toHaveCount(0);
    await alice.getByTestId('app-forbidden-home').click();
    await expect(alice.getByTestId('app-home')).toBeVisible();
  }
  await alice.context().close();
  // Signed out, an admin route goes to sign-in, and back after it.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await page.goto(appUrl('admin/targets', loginUrl()));
  await expect(page.getByTestId('app-sign-in')).toBeVisible();
  await context.close();
});

/** `salsa ARGS…` from another machine's point of view: no state directory, only `--agent-file`. */
function overHttp(args: readonly string[], input?: string): { status: number | null; stdout: string; stderr: string } {
  const r = spawnSync(env('SALSA_E2E_BIN'), args, { encoding: 'utf8', ...(input === undefined ? {} : { input }) });
  if (r.error) throw new Error(`salsa ${args.join(' ')}: ${r.error.message}`);
  return { status: r.status, stdout: r.stdout, stderr: r.stderr };
}

test('a target added and a secret set with salsa target and salsa secret over HTTP are what the app shows @app', async ({ browser }) => {
  const state = env('SALSA_E2E_LOGIN_STATE');
  const name = uniqueName('adm-cli');
  const secret = `${name}-pw`;
  const bot = `${name}-bot`;
  made = { state, targets: [name], secrets: [secret] };
  const dir = mkdtempSync(join(tmpdir(), 'salsa-e2e-cli-http-'));
  try {
    // A service principal with the admin role, and its agent file for the login server.
    const key = join(dir, 'bot.pem');
    const jwk = join(dir, 'bot.jwk');
    const keygen = overHttp(['principal', 'keygen', key]);
    expect(keygen.status, keygen.stderr).toBe(0);
    writeFileSync(jwk, keygen.stdout);
    expect(salsaCli(['principal', 'add', bot, '--jwk', jwk, '--role', 'admin'], state).status).toBe(0);
    const file = join(dir, 'bot.json');
    writeFileSync(file, JSON.stringify({ url: loginUrl(), principal: bot, key_file: key, ca_file: join(state, 'tls', 'cert.pem') }));

    // A desktop whose password is a secret not set yet, under a role nobody has: no one's list
    // changes.
    const add = overHttp(['target', 'add', name, '--kind', 'vnc', '--host', '127.0.0.1', '--port', '5999', '--password-ref', secret, '--role', 'cli-http', '--agent-file', file]);
    expect(add.stderr).toBe('');
    expect(add.stdout).toBe(`added target ${name}\n`);
    const frank = await appSignedIn(browser, 'frank@example.test', `admin/targets?q=${name}`);
    const row = frank.getByTestId('app-admin-table').locator('tr', { has: frank.getByTestId(`app-admin-target-${name}`) });
    await expect(row).toContainText('cli-http');
    await frank.goto(appUrl(`admin/targets/${name}`, loginUrl()));
    await expect(field(frank, 'address.host')).toHaveValue('127.0.0.1');
    await expect(field(frank, 'address.port')).toHaveValue('5999');
    const note = frank.getByTestId('admin-secret-note-password_ref');
    await expect(note).toHaveText(`No secret named ${secret} yet`);

    // The secret set over HTTP: the editor shows it there, bound to the target.
    const set = overHttp(['secret', 'set', secret, '--target', name, '--agent-file', file], 'a-value-1234');
    expect(set.stderr).toBe('');
    expect(set.stdout).toBe(`set secret ${secret} for ${name}\n`);
    await frank.reload();
    await expect(frank.getByTestId('admin-secret-replace-password_ref')).toBeVisible();
    await expect(note).toHaveText('');
    await frank.context().close();
  } finally {
    salsaCli(['principal', 'remove', bot], state);
    rmSync(dir, { recursive: true, force: true });
  }
});

interface Operation {
  readonly id: string;
  readonly method: string;
  readonly path: RegExp;
}

/** The document's operations: method, and path template as a pattern under /api/v1. */
function operations(): Operation[] {
  const doc = JSON.parse(readFileSync(new URL('../../../api/openapi.json', import.meta.url), 'utf8')) as {
    servers: { url: string }[];
    paths: Record<string, Record<string, { operationId?: string }>>;
  };
  const base = doc.servers[0]!.url;
  const found: Operation[] = [];
  for (const [template, item] of Object.entries(doc.paths)) {
    const pattern = template.replace(/[.*+?^$()|[\]\\]/g, '\\$&').replace(/\{[^}/]+\}/g, '[^/]+');
    for (const [method, op] of Object.entries(item)) {
      if (op.operationId === undefined) continue;
      found.push({ id: op.operationId, method: method.toUpperCase(), path: new RegExp(`^${base}${pattern}$`) });
    }
  }
  return found;
}

test("every request the admin's walk makes is an operation of api/openapi.json @app", async ({ browser }) => {
  test.setTimeout(60_000);
  const state = env('SALSA_E2E_STATE');
  const name = uniqueName('adm-walk');
  made = { state, targets: [name, `${name}-2`], secrets: [`${name}-password`] };
  const ops = operations();
  const salsa = new URL(salsaUrl()).origin;
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  const seen: { method: string; url: URL }[] = [];
  context.on('request', (r: Request) => {
    const url = new URL(r.url());
    if (url.protocol === 'https:' || url.protocol === 'http:' || url.protocol === 'wss:') seen.push({ method: r.method(), url });
  });
  const violations: string[] = [];
  await page.exposeBinding('__salsaViolation', (_source, text: string) => {
    violations.push(text);
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => {
      (window as unknown as { __salsaViolation: (t: string) => void }).__salsaViolation(`${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  page.on('console', (m) => {
    if (/Content Security Policy|Trusted Type|TrustedScript|Refused to/i.test(m.text())) violations.push(`console: ${m.text()}`);
  });
  page.on('pageerror', (e) => violations.push(`pageerror: ${e.message}`));

  // The walk: the list and its search; a new vnc target with a new secret; an error; its edit;
  // a copy with Replace value; a stale delete; and the deletes.
  await page.goto(appUrl());
  await page.getByTestId('app-nav-admin').click();
  await page.getByTestId('app-admin-search').fill('dev');
  await expect(page.getByTestId('app-admin-target-dev-ssh')).toBeVisible();
  await page.getByTestId('app-admin-add').click();
  await fill(page, 'name', name);
  await choose(page, 'kind', 'vnc');
  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', '0');
  await page.getByTestId('app-admin-save').click();
  await expect(page.getByTestId('app-admin-errors')).toBeVisible();
  await fill(page, 'address.port', '5999');
  await newSecret(page, 'password_ref', 'walk-value-1');
  await save(page, name);
  await page.getByTestId(`app-admin-target-${name}`).click();
  await fill(page, 'tags', 'walked');
  await save(page, name);
  await duplicateFromRow(page, name);
  await fill(page, 'name', `${name}-2`);
  await page.getByTestId('admin-secret-replace-password_ref').click();
  await page.getByTestId('app-admin-secret-value').fill('walk-value-2');
  await page.getByTestId('app-admin-secret-save').click();
  await expect(page.getByTestId('app-admin-secret-dialog')).toBeHidden();
  await save(page, `${name}-2`);
  // A delete whose tag went stale: the list loads again. The search's list is answered before the
  // target changes, or it would carry the new tag and the delete wouldn't be stale.
  const searched = page.waitForResponse((r) => {
    const url = new URL(r.url());
    return url.pathname === '/api/v1/admin/targets' && url.searchParams.get('q') === name;
  });
  await page.getByTestId('app-admin-search').fill(name);
  await searched;
  expect(salsaCli(['target', 'add', name, '--kind', 'vnc', '--host', '127.0.0.1', '--port', '5998', '--replace'], state).status).toBe(0);
  await deleteFromRow(page, name);
  await page.getByTestId('app-admin-delete-confirm').click();
  await expect(page.getByTestId('app-admin-status')).toContainText('changed since the list loaded');
  for (const target of [name, `${name}-2`]) {
    await deleteFromRow(page, target);
    await page.getByTestId('app-admin-delete-confirm').click();
    await expect(page.getByTestId('app-admin-status')).toHaveText(`Deleted ${target}`);
  }
  await page.getByTestId('app-admin-search').fill('');
  await duplicateFromRow(page, 'dev-ssh');
  await expect(field(page, 'host_trust.sha256')).not.toHaveValue('');
  await page.goto(appUrl('admin/targets/dev-ssh'));
  await expect(page.getByTestId('app-admin-read-only')).toBeVisible();
  await context.close();

  const called = new Set<string>();
  const stray: string[] = [];
  for (const s of seen) {
    const what = `${s.method} ${s.url.href}`;
    if (s.url.origin !== salsa) {
      stray.push(what);
      continue;
    }
    const op = ops.find((o) => o.method === s.method && o.path.test(s.url.pathname));
    if (op !== undefined) called.add(op.id);
    else if (!(s.method === 'GET' && s.url.pathname.startsWith('/app/'))) stray.push(what);
  }
  expect(stray).toEqual([]);
  for (const id of ['me', 'admin_target_list', 'admin_target_get', 'admin_target_put', 'admin_target_delete', 'admin_secret_list', 'admin_secret_put']) {
    expect(called, id).toContain(id);
  }
  expect(violations).toEqual([]);
});
