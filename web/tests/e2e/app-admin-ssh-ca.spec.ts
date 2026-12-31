// The SSH user CA in the app: an ssh target's form shows what its host's sshd
// needs to take Salsa's certificates, each with Copy: Salsa's SSH user CA (admin_ssh_user_ca_get),
// the target's principal (NAME/USER, as typed), and the two sshd_config lines. A test sshd of this
// spec's own, which trusts no CA and lists no principal, set up from exactly what the page copied,
// takes the target's session. On the `--dev` server, whose browser is an admin.

import { type ChildProcess, spawn } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';

import { type Page, expect, test } from '@playwright/test';

import { PROMPT, appUrl, axeViolations, screenText, themed } from './app-helpers.ts';
import { cleanUp, field, fill, save } from './app-admin-helpers.ts';
import { env, uniqueName } from './desktop-helpers.ts';
import { stopped } from './first-run-helpers.ts';
import { salsaUrl } from './helpers.ts';

/** What `testenv sshd --json` says of the sshd: its trust files are `TrustedUserCAKeys` and
 * `AuthorizedPrincipalsFile` in its `dir/sshd_config`, which sshd reads at each login. */
interface Sshd {
  readonly port: number;
  readonly user: string;
  readonly host_key_sha256: string;
  readonly user_ca_keys: string;
  readonly principals: string;
  readonly dir: string;
}

let child: ChildProcess | null = null;
let made: { state: string; targets: string[] } | null = null;
test.afterEach(async () => {
  if (made !== null) cleanUp(made.state, made.targets);
  made = null;
  if (child !== null) await stopped(child);
  child = null;
});

/** A test sshd of this test's own that trusts no user CA and lists no principal: its sessions'
 * certificates are refused until its two files are written. */
async function bareSshd(): Promise<Sshd> {
  const c = spawn(env('SALSA_E2E_DEV_BIN'), ['testenv', 'sshd', '--json'], { stdio: ['ignore', 'pipe', 'inherit'] });
  child = c;
  const lines = createInterface({ input: c.stdout! });
  const first = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('testenv sshd wrote no line within 30 s')), 30_000);
    lines.once('line', (l) => {
      clearTimeout(timer);
      resolve(l);
    });
    c.once('exit', (code) => reject(new Error(`testenv sshd exited (${code}) before its first line`)));
  });
  lines.on('line', () => {});
  const s = JSON.parse(first) as Sshd;
  expect(readFileSync(s.user_ca_keys, 'utf8')).toBe('');
  expect(readFileSync(s.principals, 'utf8')).toBe('');
  return s;
}

/** What Copy `what` put on the clipboard. */
async function copied(page: Page, what: 'key' | 'principal' | 'config'): Promise<string> {
  await page.evaluate(() => navigator.clipboard.writeText(''));
  await page.getByTestId(`admin-ssh-setup-copy-${what}`).click();
  await expect(page.getByTestId('admin-ssh-setup-copied')).not.toBeEmpty();
  return page.evaluate(() => navigator.clipboard.readText());
}

/** Tests the target's connection from its page: whether its certificate was taken. */
async function signIn(page: Page, name: string): Promise<string | null> {
  await page.goto(appUrl(`admin/targets/${name}`));
  await page.getByTestId('admin-test-button').click();
  await expect(page.getByTestId('admin-test-result')).toBeVisible({ timeout: 40_000 });
  return page.getByTestId('admin-test-sign-in').getAttribute('data-step');
}

test('a host set up from what the ssh form shows (the user CA, the principal, the sshd_config lines) takes a session @app', async ({ browser }) => {
  test.setTimeout(90_000);
  // A bypassCSP page, for axe.
  const page = await themed(browser, 'light');
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin: salsaUrl() });
  const state = env('SALSA_E2E_STATE');
  const s = await bareSshd();
  const name = uniqueName('ssh-ca');
  made = { state, targets: [name] };

  await page.goto(appUrl('admin/targets/new'));
  await expect(field(page, 'kind-ssh')).toBeChecked();
  const setup = page.getByTestId('admin-ssh-setup');
  // The next step of a new connection with no password, so open, under the password, which is a
  // choice and not a field to type one in; its heading folds it, and opens it again.
  await expect(field(page, 'password_ref')).toHaveJSProperty('tagName', 'SELECT');
  await expect(field(page, 'password_ref').locator('option')).toHaveText(['No password']);
  await expect(setup).toContainText('Set up the host for Salsa’s sign-in');
  await expect(setup).toContainText('Do this once on the host. Until then, sessions can sign in only with a password.');
  await expect(page.getByTestId('admin-ssh-setup-key')).toBeVisible();
  await page.getByTestId('admin-ssh-setup-toggle').click();
  await expect(page.getByTestId('admin-ssh-setup-key')).toBeHidden();
  await page.getByTestId('admin-ssh-setup-toggle').click();
  // The CA from the first; the principal once the form has a name and a user.
  await expect(page.getByTestId('admin-ssh-setup-key')).toHaveText(/^ssh-ed25519 [A-Za-z0-9+/]+=* salsa-user-ca$/);
  await expect(page.getByTestId('admin-ssh-setup-fingerprint')).toHaveText(/^Its fingerprint: SHA256:[A-Za-z0-9+/]{43}$/);
  await expect(page.getByTestId('admin-ssh-setup-no-principal')).toBeVisible();
  await fill(page, 'name', name);
  await fill(page, 'user', s.user);
  await expect(page.getByTestId('admin-ssh-setup-principal')).toHaveText(`${name}/${s.user}`);
  await expect(setup).toContainText(`/etc/ssh/principals/${s.user}`);
  const config = 'TrustedUserCAKeys /etc/ssh/salsa_user_ca.pub\nAuthorizedPrincipalsFile /etc/ssh/principals/%u';
  await expect(page.getByTestId('admin-ssh-setup-config')).toHaveText(config);
  // The key is the one `salsa ca show` prints, the server's keys/ssh-user-ca.pub.
  const key = await copied(page, 'key');
  expect(key).toBe(readFileSync(path.join(state, 'keys', 'ssh-user-ca.pub'), 'utf8').trim());
  await expect(page.getByTestId('admin-ssh-setup-copied')).toHaveText('Copied Salsa’s SSH user CA.');
  const principal = await copied(page, 'principal');
  expect(principal).toBe(`${name}/${s.user}`);
  const lines = (await copied(page, 'config')).split('\n');
  expect(lines).toEqual(config.split('\n'));
  expect(await axeViolations(page)).toEqual([]);

  // Through a Salsa client, or to a Proxmox console's terminal, nothing of it: no sshd signs in.
  await page.getByTestId('admin-field-host_trust.type-none').check();
  await expect(setup).toHaveCount(0);
  await page.getByTestId('admin-field-host_trust.type-pin').check();
  await page.getByTestId('admin-field-kind-vnc').check();
  await expect(setup).toHaveCount(0);
  await page.getByTestId('admin-field-kind-ssh').check();
  await expect(page.getByTestId('admin-ssh-setup-principal')).toBeVisible();
  await expect(page.getByTestId('admin-ssh-setup-principal')).toHaveText(`${name}/${s.user}`);

  await fill(page, 'address.host', '127.0.0.1');
  await fill(page, 'address.port', String(s.port));
  await fill(page, 'host_trust.sha256', s.host_key_sha256);
  await save(page, name);
  // Its host isn't set up yet: its certificate is refused.
  expect(await signIn(page, name)).toBe('failed');
  // The stored target's form shows the same, open: its host refused the sign-in, and the result
  // offers no session to open.
  await expect(page.getByTestId('admin-ssh-setup-principal')).toBeVisible();
  await expect(page.getByTestId('admin-ssh-setup-principal')).toHaveText(principal);
  await expect(page.getByTestId('admin-ssh-setup-key')).toHaveText(key);
  await expect(page.getByTestId('admin-test-open')).toHaveCount(0);

  // The host, set up from exactly what was copied: the test sshd's sshd_config has the two lines
  // the page gives, naming its own files, and the CA's line and the principal go in them.
  const sshdConfig = readFileSync(path.join(s.dir, 'sshd_config'), 'utf8').split('\n');
  expect(sshdConfig).toContain(`${lines[0]!.split(' ')[0]} ${s.user_ca_keys}`);
  expect(sshdConfig).toContain(`${lines[1]!.split(' ')[0]} ${s.principals}`);
  writeFileSync(s.user_ca_keys, `${key}\n`);
  writeFileSync(s.principals, `${principal}\n`);
  expect(await signIn(page, name)).toBe('passed');
  // Done, so folded; and the result's next step is to open it.
  await expect(page.getByTestId('admin-ssh-setup-key')).toBeHidden();
  await expect(page.getByTestId('admin-test-open')).toHaveText(`Open ${name}`);

  // And it opens from there, as a person opens it: its shell's prompt.
  await page.getByTestId('admin-test-open').click();
  await expect.poll(() => screenText(page)).toContain(PROMPT);
  await page.context().close();
});
