// People before their first sign-in, on the login server. frank, its admin,
// invites a person in Users, who opens the link in a browser of their own, adds a passkey, is signed
// in and sees the targets of the role frank gave them; the used link and a withdrawn one are
// refused. frank grants a role to an email in Roles before anyone has signed in with it, and the
// person who then joins with it has the role at once. Each test's people have emails of their own
// (a random part), so repeats and other tests never meet them.

import { randomBytes } from 'node:crypto';

import { type Browser, type CDPSession, type Page, expect, test } from '@playwright/test';

import { appSignedIn, auditEntries, meOf } from './app-helpers.ts';
import { env } from './desktop-helpers.ts';
import { addVirtualAuthenticator } from './helpers.ts';

/** An email no one has: `who-RANDOM@example.test`. */
function freshEmail(who: string): string {
  return `${who}-${randomBytes(4).toString('hex')}@example.test`;
}

/** Each person's browser's virtual authenticator, for `passkeysOn`. */
const authenticators = new WeakMap<Page, { cdp: CDPSession; authenticatorId: string }>();

/** A page of a new context with a virtual authenticator: a browser of the person's own. */
async function personsBrowser(browser: Browser): Promise<Page> {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  authenticators.set(page, await addVirtualAuthenticator(page));
  return page;
}

/** How many passkeys the person's browser holds. */
async function passkeysOn(page: Page): Promise<number> {
  const authenticator = authenticators.get(page);
  if (authenticator === undefined) throw new Error('not a personsBrowser page');
  const { credentials } = await authenticator.cdp.send('WebAuthn.getCredentials', { authenticatorId: authenticator.authenticatorId });
  return credentials.length;
}

/** The invitations' Withdraw buttons, by test id, in the list's order. */
function withdrawButtons(frank: Page): Promise<string[]> {
  return frank.locator('[data-testid="app-admin-invitations-table"] button[data-testid$="-withdraw"]').evaluateAll((buttons) => buttons.map((b) => b.getAttribute('data-testid') ?? ''));
}

/** Withdraws `email`'s invitation in Users through its dialog; the status says `status`, and the
 * focus is on the Withdraw of the row now where it was (else the last row's, else the heading). */
async function withdraw(frank: Page, email: string, status = `Withdrew the invitation of ${email}.`): Promise<void> {
  const before = await withdrawButtons(frank);
  const at = before.indexOf(`app-admin-invitation-${email}-withdraw`);
  expect(at).toBeGreaterThanOrEqual(0);
  await frank.getByTestId(`app-admin-invitation-${email}-withdraw`).click();
  await expect(frank.getByTestId('app-admin-withdraw-dialog')).toBeVisible();
  await expect(frank.getByTestId('app-admin-withdraw-cancel')).toBeFocused();
  await frank.getByTestId('app-admin-withdraw-confirm').click();
  await expect(frank.getByTestId('app-admin-users-status')).toHaveText(status);
  await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toHaveCount(0);
  await focusAfterWithdraw(frank, at);
}

/** The focus after the row at `at` was withdrawn: on the Withdraw of the row now there, else the
 * last row's, else on the view's heading. Never on the page's body. */
async function focusAfterWithdraw(frank: Page, at: number): Promise<void> {
  const after = await withdrawButtons(frank);
  const next = after.length === 0 ? undefined : after[Math.min(at, after.length - 1)];
  if (next === undefined) await expect(frank.locator('main h1')).toBeFocused();
  else await expect(frank.getByTestId(next)).toBeFocused();
}

/** In Users, invites `email` as `name` with `roles`: the link the dialog shows, once. */
async function invite(frank: Page, email: string, name: string, roles: string): Promise<string> {
  await frank.getByTestId('app-nav-users').click();
  await expect(frank.getByTestId('app-admin-users')).toBeVisible();
  await frank.getByTestId('app-admin-users-invite').click();
  const dialog = frank.getByTestId('app-admin-invite-dialog');
  await expect(dialog).toBeVisible();
  await expect(frank.getByTestId('app-admin-invite-email')).toBeFocused();
  await frank.getByTestId('app-admin-invite-email').fill(email);
  await frank.getByTestId('app-admin-invite-name').fill(name);
  await frank.getByTestId('app-admin-invite-roles').fill(roles);
  await frank.getByTestId('app-admin-invite-submit').click();
  const field = frank.getByTestId('app-admin-invite-link');
  await expect(field).toBeFocused();
  const link = await field.inputValue();
  expect(link).toMatch(/^https:\/\/[^/]+\/app\/invite#code=[0-9A-Z]{4}(-[0-9A-Z]{4}){4}$/);
  await frank.getByTestId('app-admin-invite-done').click();
  await expect(dialog).toBeHidden();
  await expect(frank.getByTestId('app-admin-users-status')).toHaveText(`Invited ${email}.`);
  await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toBeVisible();
  return link;
}

/** Opens `link` in the person's browser: the invitation's view, the code out of the URL. */
async function openLink(page: Page, link: string): Promise<void> {
  await page.goto(link);
  await expect(page.getByTestId('app-invite')).toBeVisible();
  await expect(page.locator('main h1')).toHaveText('Join Salsa');
  expect(new URL(page.url()).hash).toBe('');
}

test('an admin invites a person, who joins with a passkey and sees the targets of their role; a used or withdrawn link is refused @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const email = freshEmail('pat');
  const frank = await appSignedIn(browser, 'frank@example.test');
  const frankId = (await meOf(frank)).id;
  const link = await invite(frank, email, 'Pat Invited', 'lab');
  await expect(frank.getByTestId('app-admin-invitations-table').locator('tr', { hasText: email })).toContainText('lab');

  // The person, in a browser of their own: who the link invites, then a passkey and home.
  const pat = await personsBrowser(browser);
  await openLink(pat, link);
  // Who invited them, to which server, and as whom.
  const frankMe = await meOf(frank);
  const inviter = frankMe.name ?? frankMe.email;
  await expect(pat.getByTestId('app-invite-who')).toHaveText(`Pat Invited, ${inviter} invited you to Salsa at ${new URL(link).host} as ${email}.`);
  // A reload keeps the invitation, though the URL has no code.
  await pat.reload();
  await expect(pat.getByTestId('app-invite-who')).toContainText(email);
  // One note under it: what the passkey is for, and how long the link lasts.
  await expect(pat.getByTestId('app-invite-note')).toHaveText(/^A passkey on this device signs you in from now on\. This link works once, until .+\.$/);
  expect(pat.url()).not.toContain('code');
  // Straight home, with no sign-in shown on the way.
  const went: string[] = [];
  pat.on('framenavigated', (frame) => went.push(new URL(frame.url()).pathname));
  await pat.getByTestId('app-invite-accept').click();
  await expect(pat.getByTestId('app-user-menu')).toHaveText(email);
  await expect.poll(() => new URL(pat.url()).pathname).toBe('/app/');
  expect(went).toEqual(['/app/']);
  await expect(pat.getByTestId('salsa-target-lab-ssh')).toBeVisible();
  expect(await meOf(pat)).toMatchObject({ kind: 'user', email, method: 'passkey', admin: false });

  // Signed out, their passkey signs them in again.
  await pat.getByTestId('app-user-menu').click();
  await pat.getByTestId('app-menu-sign-out').click();
  await pat.getByTestId('app-sign-in-passkey').click();
  await expect(pat.getByTestId('app-user-menu')).toHaveText(email);

  // The link again, in another browser: refused, used.
  const again = await personsBrowser(browser);
  await openLink(again, link);
  await expect(again.getByTestId('app-invite-refused')).toHaveText('this invitation has been used: sign in with the passkey it made');
  await expect(again.getByTestId('app-invite-accept')).toHaveCount(0);

  // frank's Users: the invitation is gone, and the person is a user who signs in with a passkey.
  await frank.reload();
  await expect(frank.getByTestId('app-admin-users-table')).toBeVisible();
  await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toHaveCount(0);
  await frank.getByTestId('app-admin-users-search').fill(email);
  const row = frank.getByTestId('app-admin-users-table').locator('tr', { hasText: email });
  await expect(row).toContainText('lab');
  await row.getByRole('link').click();
  await expect(frank.getByTestId('app-admin-user-details')).toContainText('Passkey only');
  await expect(frank.getByTestId('app-admin-user-opens-lab')).toContainText('lab-ssh');
  await frank.goBack();
  await expect(frank.getByTestId('app-admin-users-table')).toBeVisible();

  // A second invitation, withdrawn before it is used: Cancel has the focus; then its link is refused.
  const sam = freshEmail('sam');
  const withdrawn = await invite(frank, sam, 'Sam Withdrawn', '');
  const samBrowser = await personsBrowser(browser);
  await openLink(samBrowser, withdrawn);
  await expect(samBrowser.getByTestId('app-invite-accept')).toBeVisible();
  await withdraw(frank, sam);
  // The page that read it before: refused, as withdrawn, before the browser makes a passkey.
  await samBrowser.getByTestId('app-invite-accept').click();
  await expect(samBrowser.getByTestId('app-invite-refused')).toHaveText('an admin withdrew this invitation: ask them for a new one');
  await expect(samBrowser.getByTestId('app-user-menu')).toHaveCount(0);
  expect(await passkeysOn(samBrowser)).toBe(0);
  await openLink(samBrowser, withdrawn);
  await expect(samBrowser.getByTestId('app-invite-refused')).toHaveText('an admin withdrew this invitation: ask them for a new one');

  // The audit log: each change, and no code in it.
  const entries = auditEntries(env('SALSA_E2E_LOGIN_STATE'));
  const patId = (await meOf(pat)).id;
  const mine = entries.filter((e) => e.subject === email || (e.detail as { email?: string } | null)?.email === email);
  expect(mine.map((e) => [e.action, e.actor])).toEqual([
    ['invitation.created', frankId],
    ['role.granted', frankId],
    ['invitation.accepted', patId],
  ]);
  const code = new URL(link).hash.slice('#code='.length);
  expect(JSON.stringify(entries)).not.toContain(code);
  expect(entries.filter((e) => (e.detail as { email?: string } | null)?.email === sam).map((e) => e.action)).toEqual(['invitation.created', 'invitation.withdrawn']);
  for (const page of [pat, again, samBrowser, frank]) await page.context().close();
});

test('an admin grants a role to an email before its first sign-in, and the person has it at their first @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const email = freshEmail('kim');
  const frank = await appSignedIn(browser, 'frank@example.test');
  const frankId = (await meOf(frank)).id;

  // Roles: Grant a role to an email; a bad email is refused at its field first.
  await frank.getByTestId('app-nav-users').click();
  await frank.getByTestId('app-admin-people-roles').click();
  await expect(frank.getByTestId('app-admin-roles')).toBeVisible();
  await frank.getByTestId('app-admin-roles-grant').click();
  await expect(frank.getByTestId('app-admin-grant-dialog')).toBeVisible();
  await expect(frank.getByTestId('app-admin-grant-email')).toBeFocused();
  await frank.getByTestId('app-admin-grant-email').fill('not an email');
  await frank.getByTestId('app-admin-grant-roles').fill('lab');
  await frank.getByTestId('app-admin-grant-submit').click();
  await expect(frank.getByTestId('app-admin-grant-errors')).toBeFocused();
  await expect(frank.getByTestId('app-admin-grant-email')).toHaveAttribute('aria-invalid', 'true');
  await frank.getByTestId('app-admin-grant-email').fill(email);
  await frank.getByTestId('app-admin-grant-submit').click();
  await expect(frank.getByTestId('app-admin-grant-dialog')).toBeHidden();
  await expect(frank.getByTestId('app-admin-roles-status')).toHaveText(`Granted lab to ${email}.`);
  await expect(frank.getByTestId('app-admin-role-lab-people')).toContainText(email);

  // The person's first sign-in: invited with no role of the invitation's own, they hold lab.
  const link = await invite(frank, email, 'Kim Granted', '');
  const kim = await personsBrowser(browser);
  await openLink(kim, link);
  await kim.getByTestId('app-invite-accept').click();
  await expect(kim.getByTestId('app-user-menu')).toHaveText(email);
  await expect(kim.getByTestId('salsa-target-lab-ssh')).toBeVisible();

  const granted = auditEntries(env('SALSA_E2E_LOGIN_STATE')).filter((e) => e.subject === email && e.action === 'role.granted');
  expect(granted.map((e) => [e.actor, e.detail])).toEqual([[frankId, { roles: ['lab'] }]]);
  await kim.context().close();
  await frank.context().close();
});

test("an admin's invitation is refused, before a passkey, once they're no admin; Users says why; a signed-in browser signs out before it joins @app", async ({ browser }) => {
  test.setTimeout(150_000);
  const ada = freshEmail('ada');
  const yy = freshEmail('yy');
  const mo = freshEmail('mo');
  const frank = await appSignedIn(browser, 'frank@example.test');

  // frank invites ada as an admin, who joins and invites yy.
  const adaLink = await invite(frank, ada, 'Ada Admin', 'admin');
  const adaBrowser = await personsBrowser(browser);
  await openLink(adaBrowser, adaLink);
  await adaBrowser.getByTestId('app-invite-accept').click();
  await expect(adaBrowser.getByTestId('app-user-menu')).toHaveText(ada);
  const adaId = (await meOf(adaBrowser)).id;
  // Her own link again, signed in: refused as used, and the way home, not to sign in.
  await adaBrowser.goto(adaLink);
  await expect(adaBrowser.getByTestId('app-invite-refused')).toHaveText('this invitation has been used: sign in with the passkey it made');
  await expect(adaBrowser.getByTestId('app-invite-home')).toBeVisible();
  await expect(adaBrowser.getByTestId('app-invite-sign-in')).toHaveCount(0);
  const yyLink = await invite(adaBrowser, yy, 'Yy Invited', 'lab');

  // frank sees who invited yy; inviting ada or yy again is refused in words, naming no id.
  await frank.reload();
  const yyRow = frank.getByTestId('app-admin-invitations-table').locator('tr', { hasText: yy });
  await expect(yyRow).toContainText('Ada Admin');
  await frank.getByTestId('app-admin-users-invite').click();
  for (const [email, name, field, error] of [
    [ada, 'Ada', 'app-admin-invite-email', 'Ada Admin has an account with this email already: give them roles on their page'],
    [yy, 'Yy', 'app-admin-invite-email', 'this email has a pending invitation: withdraw it to invite again'],
    [freshEmail('blank'), '   ', 'app-admin-invite-name', "it must have a character that isn't a space"],
  ] as const) {
    await frank.getByTestId('app-admin-invite-email').fill(email);
    await frank.getByTestId('app-admin-invite-name').fill(name);
    await frank.getByTestId('app-admin-invite-submit').click();
    await expect(frank.getByTestId('app-admin-invite-errors')).toBeFocused();
    await expect(frank.getByTestId('app-admin-invite-errors')).toContainText(error);
    await expect(frank.getByTestId(field)).toHaveAttribute('aria-invalid', 'true');
    expect(await frank.getByTestId('app-admin-invite-errors').textContent()).not.toMatch(/\b[ui]-[0-9a-f]{24}\b/);
  }
  await frank.getByTestId('app-admin-invite-cancel').click();

  // frank takes admin from ada: yy's invitation can't be used, and Users says so.
  await frank.getByTestId('app-admin-users-search').fill(ada);
  await frank.getByTestId(`app-admin-user-${adaId}`).click();
  await expect(frank.getByTestId('app-admin-user-form')).toBeVisible();
  await frank.getByTestId('app-admin-user-roles').fill('');
  await frank.getByTestId('app-admin-user-save').click();
  await expect(frank.getByTestId('app-admin-user-status')).toHaveText('Saved');
  await frank.getByTestId('app-nav-users').click();
  const standing = frank.getByTestId(`app-admin-invitation-${yy}-standing`);
  await expect(standing.locator('.ds-pill')).toHaveText('Can’t be used');
  await expect(standing.locator('.ds-pill')).toHaveAttribute('data-tone', 'danger');
  await expect(standing).toHaveText('Can’t be used Who made it is no longer an admin. Withdraw it, and invite them again.');
  const yyBrowser = await personsBrowser(browser);
  await openLink(yyBrowser, yyLink);
  await expect(yyBrowser.getByTestId('app-invite-refused')).toHaveText('the admin who invited you is no longer an admin: ask an admin for a new invitation');
  await expect(yyBrowser.getByTestId('app-invite-accept')).toHaveCount(0);
  expect(await passkeysOn(yyBrowser)).toBe(0);
  await withdraw(frank, yy);

  // mo's link opened in ada's browser, signed in: it says so, and joins only once ada signs out.
  const moLink = await invite(frank, mo, 'Mo Invited', '');
  await openLink(adaBrowser, moLink);
  await expect(adaBrowser.getByTestId('app-invite-signed-in')).toContainText(`This browser is signed in as ${ada}. To join as ${mo}, sign out first`);
  await expect(adaBrowser.getByTestId('app-invite-accept')).toHaveCount(0);
  await adaBrowser.getByTestId('app-invite-sign-out').click();
  await expect(adaBrowser.getByTestId('app-user-menu')).toHaveCount(0);
  await expect(adaBrowser.getByTestId('app-invite-signed-in')).toHaveCount(0);
  expect(await passkeysOn(adaBrowser)).toBe(1);
  await adaBrowser.getByTestId('app-invite-accept').click();
  await expect(adaBrowser.getByTestId('app-user-menu')).toHaveText(mo);
  expect(await passkeysOn(adaBrowser)).toBe(2);

  // A withdrawal that loses a race with another tab says so, and the focus stays on the page.
  const w = freshEmail('race');
  await invite(frank, w, 'Race Lost', '');
  const tab = await frank.context().newPage();
  await tab.goto(frank.url());
  await expect(tab.getByTestId(`app-admin-invitation-${w}`)).toBeVisible();
  await frank.getByTestId(`app-admin-invitation-${w}-withdraw`).click();
  await expect(frank.getByTestId('app-admin-withdraw-cancel')).toBeFocused();
  await withdraw(tab, w);
  const before = await withdrawButtons(frank);
  const at = before.indexOf(`app-admin-invitation-${w}-withdraw`);
  await frank.getByTestId('app-admin-withdraw-confirm').click();
  await expect(frank.getByTestId('app-admin-users-status')).toHaveText(`The invitation of ${w} was used or withdrawn meanwhile.`);
  await expect(frank.getByTestId(`app-admin-invitation-${w}`)).toHaveCount(0);
  await focusAfterWithdraw(frank, at);
  for (const page of [adaBrowser, yyBrowser, frank]) await page.context().close();
});
