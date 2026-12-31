// First run, in the browser. Each test
// starts a server of its own on an empty state directory, with no config file (first-run-helpers.ts):
// first run happens once per server, and the shared login server's is closed.

import { type Browser, type Page, expect, test } from '@playwright/test';

import { auditEntries, expectTitle, meOf } from './app-helpers.ts';
import { type FirstRunServer, startFirstRun } from './first-run-helpers.ts';
import { addVirtualAuthenticator } from './helpers.ts';

let server: FirstRunServer | null = null;

test.afterEach(async () => {
  await server?.stop();
  server = null;
});

/** A page of a new context, with a virtual authenticator. */
async function withAuthenticator(browser: Browser): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await addVirtualAuthenticator(page);
  return page;
}

async function fillForm(page: Page, code: string | null, email: string, name: string): Promise<void> {
  if (code !== null) await page.getByTestId('app-first-run-code').fill(code);
  await page.getByTestId('app-first-run-email').fill(email);
  await page.getByTestId('app-first-run-name').fill(name);
  await page.getByTestId('app-first-run-submit').click();
}

test('a new server is set up from the browser: the first admin with a passkey, who then sees the checklist @app', async ({ browser }) => {
  test.setTimeout(90_000);
  server = await startFirstRun();
  const page = await withAuthenticator(browser);

  // The link: the form, which takes its code from the fragment and doesn't ask for it; the code
  // leaves the URL.
  await page.goto(server.link);
  await expect(page.getByTestId('app-first-run')).toBeVisible();
  await expectTitle(page, 'Set up Salsa · Salsa');
  await expect(page.getByTestId('app-first-run-email')).toBeVisible();
  await expect(page.getByTestId('app-first-run-code')).toHaveCount(0);
  await expect(page.getByTestId('app-first-run-submit')).toHaveText('Add a passkey and continue');
  // The browser may fill both in: an email's field (a phone's keyboard has its @), and a name's.
  await expect(page.getByTestId('app-first-run-email')).toHaveAttribute('type', 'email');
  await expect(page.getByTestId('app-first-run-email')).toHaveAttribute('autocomplete', 'email');
  await expect(page.getByTestId('app-first-run-name')).toHaveAttribute('autocomplete', 'name');
  // Its steps: the admin's passkey now, then the server's set-up, which the checklist leads.
  const steps = page.getByRole('list', { name: 'Setting up' });
  await expect(steps.locator('li')).toHaveText(['1Your admin passkey', '2Set up this server']);
  await expect(steps.locator('li[aria-current="step"]')).toHaveText('1Your admin passkey');
  expect(new URL(page.url()).hash).toBe('');
  expect(page.url()).not.toContain(server.code);

  // A reload keeps the code, though the URL no longer has it: still no field for it, and the form
  // completes below.
  await page.reload();
  await expect(page.getByTestId('app-first-run-email')).toBeVisible();
  await expect(page.getByTestId('app-first-run-code')).toHaveCount(0);
  expect(page.url()).not.toContain(server.code);
  // An empty form is told so at its fields, in the form's own words.
  await page.getByTestId('app-first-run-submit').click();
  await expect(page.getByTestId('app-first-run-errors')).toBeFocused();
  await expect(page.locator('#app-first-run-email-error')).toHaveText('Type your email.');
  await expect(page.locator('#app-first-run-name-error')).toHaveText('Type your name.');
  await expect(page.getByTestId('app-first-run-code')).toHaveCount(0);

  // The admin, signed in at home: Connections and Users, and the checklist's three items open (no
  // target, no LLM provider, nobody with a role but the admin).
  await fillForm(page, null, 'root@example.test', 'Root');
  await expect(page).toHaveURL(`${server.url}/app/`);
  await expect(page.getByTestId('app-user-menu')).toHaveText('root@example.test');
  await expect(page.getByTestId('app-nav-admin')).toBeVisible();
  await expect(page.getByTestId('app-nav-users')).toBeVisible();
  const checklist = page.getByTestId('app-checklist');
  await expect(checklist).toBeVisible();
  await expect(page.getByRole('region', { name: 'Set up this server' })).toBeVisible();
  for (const item of ['target', 'provider', 'people']) {
    await expect(page.getByTestId(`app-checklist-${item}`)).toHaveAttribute('data-done', 'false');
  }
  // Its progress, in words and as a bar of the checklist's name.
  await expect(page.getByTestId('app-checklist-progress')).toHaveText('0 of 3 done');
  await expect(page.getByRole('progressbar', { name: 'Set up this server' })).toHaveAttribute('value', '0');
  await expect(page.getByTestId('app-checklist-target-link')).toHaveAttribute('href', '/app/admin/targets/new');
  await expect(page.getByTestId('app-checklist-provider-link')).toHaveAttribute('href', '/app/admin/providers');
  await expect(page.getByTestId('app-checklist-people-link')).toHaveAttribute('href', '/app/admin/users');
  // Each item: its state (for a screen reader: the icon shows it), what to do, and what it is for.
  await expect(page.getByTestId('app-checklist-target')).toHaveText('To doAdd a connectionA computer to open from here.');
  await expect(page.getByTestId('app-checklist-provider')).toHaveText('To doSet up a model providerSo that people can give agents tasks.');
  await expect(page.getByTestId('app-checklist-people')).toHaveText('To doGive people rolesSo that they can use your connections.');
  await expect(page.getByRole('button', { name: 'Hide this list' })).toHaveText('Hide');
  const me = await meOf(page);
  expect(me).toMatchObject({ kind: 'user', email: 'root@example.test', method: 'passkey', admin: true });

  // Preferences: one passkey, whose Remove is refused (a local account's last).
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-preferences').click();
  const list = page.getByTestId('app-passkeys-list');
  await expect(list.locator('li')).toHaveCount(1);
  await list.getByRole('button', { name: /^Remove/ }).click();
  await expect(page.getByTestId('app-passkey-remove-dialog')).toBeVisible();
  await expect(page.getByTestId('app-passkey-remove-cancel')).toBeFocused();
  await page.getByTestId('app-passkey-remove-confirm').click();
  await expect(page.getByTestId('app-passkeys-error')).toHaveText('this is your only way to sign in: add another passkey first');
  await expect(list.locator('li')).toHaveCount(1);

  // Signed out, the passkey signs root in again.
  await page.getByTestId('app-user-menu').click();
  await page.getByTestId('app-menu-sign-out').click();
  await expect(page.getByTestId('app-sign-in-passkey')).toBeVisible();
  await page.getByTestId('app-sign-in-passkey').click();
  await expect(page).toHaveURL(`${server.url}/app/`);
  await expect(page.getByTestId('app-user-menu')).toHaveText('root@example.test');
  expect((await meOf(page)).method).toBe('passkey');

  // The audit log: setup.completed, as the new user.
  const entries = auditEntries(server.state);
  expect(entries.some((e) => e.action === 'setup.completed' && e.actor === me.id && e.subject === me.id)).toBe(true);
  await page.context().close();
});

test('the first-run code works once, a wrong one is refused at its field, and sign-in offers only passkeys @app', async ({ browser }) => {
  test.setTimeout(90_000);
  server = await startFirstRun();
  const page = await withAuthenticator(browser);

  // A wrong code: refused at its field, and in the summary.
  await page.goto(`${server.url}/app/setup`);
  await expect(page.getByTestId('app-first-run-code')).toHaveValue('');
  await fillForm(page, 'AAAA-AAAA-AAAA-AAAA-AAAA', 'root@example.test', 'Root');
  await expect(page.getByTestId('app-first-run-errors')).toBeVisible();
  await expect(page.getByTestId('app-first-run-code')).toHaveAttribute('aria-invalid', 'true');
  await expect(page.locator('#app-first-run-code-error')).toHaveText('That isn’t this server’s code. Each start of the server makes a new one: use the newest link in its log.');
  // The right one, typed lowercased without its hyphens, completes it.
  await fillForm(page, server.code.replaceAll('-', '').toLowerCase(), 'root@example.test', 'Root');
  await expect(page.getByTestId('app-user-menu')).toHaveText('root@example.test');
  await page.context().close();

  // The link again, signed out: the server is set up, and there is no form.
  const other = await withAuthenticator(browser);
  await other.goto(server.link);
  await expect(other.getByTestId('app-first-run-done')).toBeVisible();
  await expect(other.getByTestId('app-first-run-form')).toHaveCount(0);
  // Sign-in: a passkey's, and neither the identity provider's (there is none) nor first run's.
  await other.getByTestId('app-first-run-sign-in').click();
  await expect(other.getByTestId('app-sign-in-passkey')).toBeVisible();
  await expect(other.getByTestId('app-sign-in-oidc')).toHaveCount(0);
  await expect(other.getByTestId('app-sign-in-setup')).toHaveCount(0);
  await expect(other.getByTestId('app-sign-in-first-run')).toHaveCount(0);
  await other.context().close();

  // A restart prints no first-run line.
  const started = await server.restart();
  expect(JSON.parse(started.stdout)).toMatchObject({ event: 'listening' });
  expect(started.stderr().filter((l) => l.includes('first run: open'))).toEqual([]);
});
