// Admin roles: the kinds of admin, and removing a person, in the app. Each test has a login server
// of its own (the suite's shared one has one kind of admin, and its people are other tests'):
// frank holds admin, dave sysops (`[admin] sysadmin_roles`), grace auditor and erin ops, and they
// sign in through the test IdP.
// - An admin removes erin from her page: the dialog says what goes, Cancel has the focus and Escape
//   returns it to Remove (the identity provider's sentence is for its accounts, not a passkey's);
//   Remove takes her to Users, which says so; she is signed out, her role is
//   no one's, the audit log says who removed her, and signing in again she is a new person with no
//   roles. An admin's own page has no Remove.
// - A sysadmin has Users and Roles, which shows each role's kind, and neither Live sessions nor the
//   audit log; an admin's page has a note in place of Remove, and taking an admin's role away,
//   turning an admin off or giving the auditor's role is refused by Save, in the server's words; a
//   role of no kind is theirs to give. An auditor has the audit log, and none of the admin's pages.
// - A sysadmin who tries to give or take away a role that makes a kind of admin reads the server's
//   words, which name the role, wherever they try: Invite, Grant, a new agent, an agent's roles
//   and its Remove (a role of 63 characters wraps inside the dialog). And the page of a person who
//   holds one, whose name is the longest the server takes with no space in it, wraps its note: it
//   doesn't scroll sideways at 1280 px nor at a tablet's width.
// - A role held by twelve people and twelve connections lists the first
//   ten of each and says how many more people; Show more, pressed by the keyboard, reads the rest of
//   its connections, goes, and leaves the focus on the first it added; axe finds nothing. After a
//   grant from the page, each role's connections are those of the list's new read.

import { mkdirSync, rmSync } from 'node:fs';

import { type Browser, type Page, expect, test } from '@playwright/test';

import { axeViolations, idpSignIn, noSidewaysScroll } from './app-helpers.ts';
import { type OwnLogin, ownLogin } from './app-own-login.ts';
import { salsaCli } from './desktop-helpers.ts';
import { addVirtualAuthenticator } from './helpers.ts';

const FRANK = 'frank@example.test';
const DAVE = 'dave@example.test';
const GRACE = 'grace@example.test';
const ERIN = 'erin@example.test';

/** The server's words to a sysadmin whose change gives or takes away `role`, which makes `makes`. */
function reserved(role: string, makes: string): string {
  return `only an admin gives or takes away the role ${role}, which makes ${makes}: you are a sysadmin`;
}

/** A second role that makes an admin, as long as a role's name gets, with no dash to break at. */
const CHIEF = 'chief'.padEnd(63, 'x');

/** The test's own server: the four people's roles, no step-up (they sign in through the IdP). */
async function server(name: string): Promise<{ login: OwnLogin; done: () => Promise<void> }> {
  const base = test.info().outputPath(name);
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });
  const login = await ownLogin(base, {
    admin: ['step_up = false', `roles = ["admin", "${CHIEF}"]`, 'sysadmin_roles = ["sysops"]'],
    grants: [
      [FRANK, 'admin'],
      [DAVE, 'sysops'],
      [GRACE, 'auditor'],
      [ERIN, 'ops'],
    ],
  });
  return {
    login,
    done: async () => {
      await login.stop();
      rmSync(base, { recursive: true, force: true });
    },
  };
}

/** A new context's page, signed in to `url`'s app as `email` through the IdP, at `path`; with
 * `bypassCSP`, a context axe runs in. */
async function signedIn(browser: Browser, url: string, email: string, path = '', bypassCSP = false): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, bypassCSP });
  const page = await context.newPage();
  await page.goto(`${url}/app/${path}`);
  await page.getByTestId('app-sign-in-oidc').click();
  await idpSignIn(page, email);
  await expect(page.getByTestId('app-user-menu')).toHaveText(email);
  return page;
}

/** Opens the page of the user with `email`, from Users. */
async function openUser(page: Page, url: string, email: string): Promise<void> {
  await page.goto(`${url}/app/admin/users`);
  const row = page.getByTestId('app-admin-users-table').locator('tr', { hasText: email });
  await expect(row).toHaveCount(1);
  await row.getByRole('link').click();
  await expect(page.getByTestId('app-admin-user-form')).toBeVisible();
}

test('an admin removes a person: they are signed out, their roles go, and the audit log says so @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const { login, done } = await server('remove');
  try {
    const { url } = login;
    const erin = await signedIn(browser, url, ERIN);
    const frank = await signedIn(browser, url, FRANK, 'admin/users');

    // Her page's Remove asks first: what goes, Cancel focused; Escape goes back to Remove.
    await openUser(frank, url, ERIN);
    const remove = frank.getByTestId('app-admin-user-remove');
    const dialog = frank.getByTestId('app-admin-user-remove-dialog');
    await remove.click();
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('heading')).toHaveText(/^Remove .+\?$/);
    await expect(frank.getByTestId('app-admin-user-remove-roles')).toHaveText(`Their roles are taken away from ${ERIN}.`);
    await expect(frank.getByTestId('app-admin-user-remove-again')).toHaveText('If they sign in again through the identity provider, they join as a new person with no roles.');
    await expect(frank.getByTestId('app-admin-user-remove-cancel')).toBeFocused();
    await frank.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(remove).toBeFocused();
    await expect(frank.getByTestId('app-admin-user-form')).toBeVisible();

    // Removed: Users says so, and no longer lists her.
    await remove.click();
    const deleted = frank.waitForResponse((r) => r.request().method() === 'DELETE' && r.url().startsWith(`${url}/api/v1/admin/users/`));
    await frank.getByTestId('app-admin-user-remove-confirm').click();
    const answer = await deleted;
    expect(answer.status()).toBe(200);
    expect(await answer.json()).toEqual({ unreached: [] });
    await expect(frank).toHaveURL(`${url}/app/admin/users`);
    await expect(frank.getByTestId('app-admin-users-status')).toHaveText(/^Removed .+\.$/);
    await expect(frank.getByTestId('app-admin-users-table')).toBeVisible();
    await expect(frank.getByTestId('app-admin-users-table').locator('tr', { hasText: ERIN })).toHaveCount(0);

    // Her sign-in ended, and ops is no one's: the roles that are left say their kind.
    await erin.reload();
    await expect(erin.getByTestId('app-sign-in')).toBeVisible();
    await frank.goto(`${url}/app/admin/roles`);
    await expect(frank.getByTestId('app-admin-role-admin-kind')).toHaveText('Admin: everything');
    await expect(frank.getByTestId('app-admin-role-sysops-kind')).toHaveText('Sysadmin: settings only');
    await expect(frank.getByTestId('app-admin-role-auditor-kind')).toHaveText('Auditor: reads only');
    await expect(frank.getByTestId('app-admin-role-ops')).toHaveCount(0);

    // The audit log: frank removed a person.
    await frank.goto(`${url}/app/audit`);
    const removed = frank.locator('[data-testid="app-audit-action-cell"][data-action="user.removed"]');
    await expect(removed).toHaveCount(1);
    await expect(removed).toHaveText('Removed a person');

    // She signs in again through the identity provider: a new person, with no roles.
    await erin.getByTestId('app-sign-in-oidc').click();
    const form = erin.locator('#login');
    await expect(form.or(erin.getByTestId('app-user-menu')).first()).toBeVisible();
    if (await form.isVisible()) await idpSignIn(erin, ERIN);
    await expect(erin.getByTestId('app-user-menu')).toHaveText(ERIN);
    await frank.goto(`${url}/app/admin/users`);
    const again = frank.getByTestId('app-admin-users-table').locator('tr', { hasText: ERIN });
    await expect(again).toHaveCount(1);
    await expect(again).toContainText('none');

    // An admin's own page has no Remove.
    await openUser(frank, url, FRANK);
    await expect(frank.getByTestId('app-admin-user-remove')).toHaveCount(0);
    await erin.context().close();
    await frank.context().close();
  } finally {
    await done();
  }
});

test('a sysadmin has the settings and nothing an auditor reads, and gives or takes away no admin’s role @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const { login, done } = await server('kinds');
  try {
    const { url } = login;
    // Erin and frank have signed in, so that Users lists them.
    await (await signedIn(browser, url, ERIN)).context().close();
    await (await signedIn(browser, url, FRANK)).context().close();

    // A sysadmin: the admin's pages, and neither Live sessions nor the audit log.
    const dave = await signedIn(browser, url, DAVE, 'admin/users');
    await expect(dave.getByTestId('app-nav-users')).toBeVisible();
    await expect(dave.getByTestId('app-nav-admin')).toBeVisible();
    await expect(dave.getByTestId('app-nav-live')).toHaveCount(0);
    await expect(dave.getByTestId('app-nav-audit')).toHaveCount(0);
    await dave.goto(`${url}/app/audit`);
    await expect(dave.getByTestId('app-forbidden')).toContainText('Only an admin or an auditor can see live sessions and the audit log.');

    // An admin isn't theirs to remove, turn off or take the role from: the page says so in place
    // of Remove, and Save refuses each in the server's words.
    await openUser(dave, url, FRANK);
    await expect(dave.getByTestId('app-admin-user-held')).toHaveText(/^.+ holds admin: only an admin takes it away, turns their account off or on, or removes them\.$/);
    await expect(dave.getByTestId('app-admin-user-remove')).toHaveCount(0);
    await dave.getByTestId('app-admin-user-roles').fill('');
    await dave.getByTestId('app-admin-user-save').click();
    await expect(dave.getByTestId('app-admin-user-refused')).toHaveText(reserved('admin', 'an admin'));
    await dave.getByTestId('app-admin-user-roles').fill('admin');
    await dave.getByTestId('app-admin-user-account-off').check();
    await dave.getByTestId('app-admin-user-save').click();
    await expect(dave.getByTestId('app-admin-user-refused')).toHaveText('only an admin turns off or on a person who holds the role admin, which makes an admin: you are a sysadmin');

    // A role of no kind is theirs to give, and its holder theirs to remove; the auditor's isn't.
    await openUser(dave, url, ERIN);
    await expect(dave.getByTestId('app-admin-user-held')).toHaveCount(0);
    await expect(dave.getByTestId('app-admin-user-remove')).toBeVisible();
    await dave.getByTestId('app-admin-user-roles').fill('ops lab');
    await dave.getByTestId('app-admin-user-save').click();
    await expect(dave.getByTestId('app-admin-user-status')).toHaveText('Saved');
    await dave.getByTestId('app-admin-user-roles').fill('ops lab auditor');
    await dave.getByTestId('app-admin-user-save').click();
    await expect(dave.getByTestId('app-admin-user-refused')).toHaveText(reserved('auditor', 'an auditor'));
    await dave.context().close();

    // An auditor: the audit log, and none of the admin's pages.
    const grace = await signedIn(browser, url, GRACE, 'audit');
    await expect(grace.getByTestId('app-audit-table')).toBeVisible();
    await expect(grace.getByTestId('app-nav-audit')).toBeVisible();
    await expect(grace.getByTestId('app-nav-users')).toHaveCount(0);
    await grace.goto(`${url}/app/admin/users`);
    await expect(grace.getByTestId('app-forbidden')).toContainText('Only an admin of this server can see this.');
    await grace.context().close();
  } finally {
    await done();
  }
});

test('a sysadmin reads why, wherever they try to give or take away an admin’s role, and a long name wraps @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const { login, done } = await server('refusals');
  try {
    const { url } = login;
    // An admin invites an auditor whose name is the longest the server takes, who joins with a
    // passkey, and adds an agent that holds admin.
    const name = 'n'.repeat(128);
    const invited = 'nora@example.test';
    const frank = await signedIn(browser, url, FRANK, 'admin/users');
    await frank.getByTestId('app-admin-users-invite').click();
    await frank.getByTestId('app-admin-invite-email').fill(invited);
    await frank.getByTestId('app-admin-invite-name').fill(name);
    await frank.getByTestId('app-admin-invite-roles').fill('auditor');
    await frank.getByTestId('app-admin-invite-submit').click();
    await expect(frank.getByTestId('app-admin-invite-link')).toBeFocused();
    const link = await frank.getByTestId('app-admin-invite-link').inputValue();
    const nora = await (await browser.newContext({ ignoreHTTPSErrors: true })).newPage();
    await addVirtualAuthenticator(nora);
    await nora.goto(link);
    await nora.getByTestId('app-invite-accept').click();
    await expect(nora.getByTestId('app-user-menu')).toHaveText(invited);
    await nora.context().close();
    // Her account is a passkey's: the Remove dialog says nothing of the identity provider.
    await openUser(frank, url, invited);
    await frank.getByTestId('app-admin-user-remove').click();
    await expect(frank.getByTestId('app-admin-user-remove-roles')).toHaveText(`Their roles are taken away from ${invited}.`);
    await expect(frank.getByTestId('app-admin-user-remove-again')).toHaveCount(0);
    await frank.keyboard.press('Escape');
    await frank.goto(`${url}/app/admin/agents/new`);
    await frank.getByTestId('app-agents-new-name').fill('boss');
    await frank.getByTestId('app-agents-new-roles').fill('admin');
    await frank.getByTestId('app-agents-new-save').click();
    await frank.getByTestId('app-agents-files-done').click();
    await expect(frank.getByTestId('app-agents-principal-boss')).toBeVisible();
    await frank.context().close();

    const dave = await signedIn(browser, url, DAVE, 'admin/users');
    /** The dialog's summary says `text`, and the dialog doesn't scroll sideways. */
    const refusedIn = async (dialog: string, summary: string, text: string) => {
      await expect(dave.getByTestId(summary)).toContainText(text);
      await expect(dave.getByTestId(summary)).toBeFocused();
      const box = await dave.getByTestId(dialog).evaluate((e) => ({ scroll: e.scrollWidth, client: e.clientWidth }));
      expect(box.scroll, `${dialog} scrolls sideways`).toBeLessThanOrEqual(box.client);
      await noSidewaysScroll(dave);
    };

    // Invite a person with an admin's role, the longest a role's name gets.
    await dave.getByTestId('app-admin-users-invite').click();
    await dave.getByTestId('app-admin-invite-email').fill('new@example.test');
    await dave.getByTestId('app-admin-invite-name').fill('New');
    await dave.getByTestId('app-admin-invite-roles').fill(CHIEF);
    await dave.getByTestId('app-admin-invite-submit').click();
    await refusedIn('app-admin-invite-dialog', 'app-admin-invite-errors', reserved(CHIEF, 'an admin'));
    await dave.keyboard.press('Escape');
    await expect(dave.getByTestId('app-admin-invitations-table')).toHaveCount(0);

    // Grant the auditor's role, and an admin's, to an email.
    await dave.goto(`${url}/app/admin/roles`);
    await dave.getByTestId('app-admin-roles-grant').click();
    await dave.getByTestId('app-admin-grant-email').fill('new@example.test');
    await dave.getByTestId('app-admin-grant-roles').fill('auditor');
    await dave.getByTestId('app-admin-grant-submit').click();
    await refusedIn('app-admin-grant-dialog', 'app-admin-grant-errors', reserved('auditor', 'an auditor'));
    await dave.getByTestId('app-admin-grant-roles').fill(CHIEF);
    await dave.getByTestId('app-admin-grant-submit').click();
    await refusedIn('app-admin-grant-dialog', 'app-admin-grant-errors', reserved(CHIEF, 'an admin'));
    await dave.keyboard.press('Escape');

    // A new agent with an admin's role.
    await dave.goto(`${url}/app/admin/agents/new`);
    await dave.getByTestId('app-agents-new-name').fill('mine');
    await dave.getByTestId('app-agents-new-roles').fill('admin');
    await dave.getByTestId('app-agents-new-save').click();
    await expect(dave.getByTestId('app-agents-new-errors')).toContainText(reserved('admin', 'an admin'));
    await expect(dave.getByTestId('app-agents-new-errors')).toBeFocused();

    // An agent that holds one: its roles, and Remove. It stays as it was.
    await dave.goto(`${url}/app/admin/agents`);
    await dave.getByTestId('app-agents-actions-boss').click();
    await dave.getByTestId('app-agents-roles-boss').click();
    await dave.getByTestId('app-agents-roles-field').fill('ops');
    await dave.getByTestId('app-agents-roles-save').click();
    await expect(dave.getByTestId('app-agents-status')).toHaveText(reserved('admin', 'an admin'));
    await expect(dave.getByTestId('app-agents-roles-dialog')).toBeHidden();
    await expect(dave.getByTestId('app-agents-actions-boss')).toBeFocused();
    await dave.getByTestId('app-agents-actions-boss').click();
    await dave.getByTestId('app-agents-remove-boss').click();
    await dave.getByTestId('app-agents-remove-confirm').click();
    await expect(dave.getByTestId('app-agents-remove-dialog')).toBeHidden();
    await expect(dave.getByTestId('app-agents-status')).toHaveText(reserved('admin', 'an admin'));
    await expect(dave.getByTestId('app-agents-actions-boss')).toBeFocused();
    await expect(dave.getByTestId('app-agents-table').locator('tr', { hasText: 'boss' })).toContainText('admin');

    // The page of the auditor with the long name: the note names them, wrapped.
    await openUser(dave, url, invited);
    await expect(dave.getByTestId('app-admin-user-held')).toHaveText(`${name} holds auditor: only an admin takes it away, turns their account off or on, or removes them.`);
    for (const size of [{ width: 1280, height: 800 }, { width: 834, height: 1112 }]) {
      await dave.setViewportSize(size);
      await noSidewaysScroll(dave);
      const note = await dave.getByTestId('app-admin-user-held').evaluate((e) => ({ scroll: e.scrollWidth, client: e.clientWidth }));
      expect(note.scroll, `the note at ${size.width}`).toBeLessThanOrEqual(note.client);
    }
    await dave.context().close();
  } finally {
    await done();
  }
});

test("a role held by more than ten says how many, and Show more reads the rest of its connections @app", async ({ browser }) => {
  test.setTimeout(120_000);
  // Twelve people and twelve connections hold fleet; its entry lists the
  // first ten of each, and the rest of its connections are the admin's list's, for the role.
  const base = test.info().outputPath('fleet');
  rmSync(base, { recursive: true, force: true });
  mkdirSync(base, { recursive: true });
  const twelve = Array.from({ length: 12 }, (_, i) => String(i).padStart(2, '0'));
  const login = await ownLogin(base, {
    admin: ['step_up = false'],
    grants: [[FRANK, 'admin'], [ERIN, 'ops'], ...twelve.map((i) => [`p${i}@example.test`, 'fleet'] as const)],
  });
  try {
    for (const i of twelve) {
      const added = salsaCli(['target', 'add', `fleet-${i}`, '--kind', 'vnc', '--host', '10.0.0.5', '--port', '5900', '--role', 'fleet'], login.state);
      expect(added.status, added.stderr).toBe(0);
    }
    const frank = await signedIn(browser, login.url, FRANK, 'admin/roles', true);
    const people = frank.getByTestId('app-admin-role-fleet-people');
    await expect(people).toHaveText(`${twelve.slice(0, 10).map((i) => `p${i}@example.test`).join(', ')} and 2 more`);
    const targets = frank.getByTestId('app-admin-role-fleet-targets').getByRole('link');
    await expect(targets).toHaveText(twelve.slice(0, 10).map((i) => `fleet-${i}`));
    const more = frank.getByTestId('app-admin-role-fleet-targets-more');
    await expect(more).toHaveText('Show more of 12');
    // Read by the keyboard: the rest are added, Show more goes, and the focus is on the first added.
    const read = frank.waitForResponse((r) => r.url().includes('/api/v1/admin/targets?') && r.url().includes('role=fleet'));
    await more.focus();
    await frank.keyboard.press('Enter');
    expect((await read).status()).toBe(200);
    await expect(targets).toHaveText(twelve.map((i) => `fleet-${i}`));
    await expect(more).toHaveCount(0);
    await expect(frank.getByTestId('app-admin-role-fleet-target-fleet-10')).toBeFocused();
    expect(await axeViolations(frank)).toEqual([]);

    // A connection for fleet and one for ops, which had none, then a grant from the page: the list
    // is read again, and each role's connections are the new read's (fleet's first ten again).
    await expect(frank.getByTestId('app-admin-role-ops-targets')).toHaveCount(0);
    for (const [name, role] of [['fleet-12', 'fleet'], ['ops-box', 'ops']] as const) {
      const added = salsaCli(['target', 'add', name, '--kind', 'vnc', '--host', '10.0.0.5', '--port', '5900', '--role', role], login.state);
      expect(added.status, added.stderr).toBe(0);
    }
    await frank.getByTestId('app-admin-roles-grant').click();
    await frank.getByTestId('app-admin-grant-email').fill('zed@example.test');
    await frank.getByTestId('app-admin-grant-roles').fill('fleet');
    await frank.getByTestId('app-admin-grant-submit').click();
    await expect(people).toHaveText(`${twelve.slice(0, 10).map((i) => `p${i}@example.test`).join(', ')} and 3 more`);
    await expect(targets).toHaveText(twelve.slice(0, 10).map((i) => `fleet-${i}`));
    await expect(more).toHaveText('Show more of 13');
    await expect(frank.getByTestId('app-admin-role-ops-targets').getByRole('link')).toHaveText(['ops-box']);
    await frank.context().close();
  } finally {
    await login.stop();
    rmSync(base, { recursive: true, force: true });
  }
});
