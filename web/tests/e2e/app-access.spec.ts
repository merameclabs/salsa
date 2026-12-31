// The access sweep, on the login server: a role taken from
// a person or from a target, or a removed target, ends the open session it alone allowed, in
// another browser, and its page says why, with Back to Targets for a Reopen that could only fail. frank is the admin. The test that changes a person's
// roles gives a person of its own (xena, yuri or zoe by `repeatEachIndex`, whom the server grants
// nothing and no other test signs in as) a role of the test's own, on a target of its own; the
// others open a target of their own as alice, with her role ops. The agent's half is
// checks/app/access.sh.

import { type Browser, type Page, expect, test } from '@playwright/test';

import { deleteFromRow, field, save } from './app-admin-helpers.ts';
import { appSignedIn, auditEntries, elementStatus, openFromHome, panelDrawn, screenText, sessionOpen, typeLine } from './app-helpers.ts';
import { desktopRgb } from './desktop-app-helpers.ts';
import { desktopFor, env, salsaCli, sshTargetFor, uniqueName } from './desktop-helpers.ts';

const PEOPLE = ['xena', 'yuri', 'zoe'] as const;
const REVOKED = 'An admin took away your access to this target, which ended this session.';
const REMOVED = 'An admin removed this target, which ended this session.';

/** This repeat's person, given `role` of the test's own: their email. */
function person(index: number, role: string, state: string): string {
  const email = `${PEOPLE[index % PEOPLE.length]}@example.test`;
  const granted = salsaCli(['user', 'grant', email, role], state);
  if (granted.status !== 0) throw new Error(`salsa user grant: ${granted.stderr}`);
  return email;
}

/** Takes `role` from `email` again, whatever the test left (a revoke of none is fine). */
function ungrant(email: string, role: string, state: string): void {
  salsaCli(['user', 'revoke', email, role], state);
}

/** `email` signed in, with `target` open from home: the page, and its session's id. */
async function opened(browser: Browser, email: string, target: string, testId: string): Promise<{ page: Page; session: string }> {
  const page = await appSignedIn(browser, email);
  await openFromHome(page, target);
  await sessionOpen(page, 30_000);
  const session = (await elementStatus(page, testId)).session;
  expect(session).toMatch(/^s-/);
  return { page, session: session! };
}

/** The audit log has the session's `session.closed` with `reason` (`access_revoked` by default). */
function auditedRevoked(state: string, session: string, reason = 'access_revoked'): Promise<void> {
  return expect
    .poll(() => auditEntries(state).some((e) => e.subject === session && e.action === 'session.closed' && (e.detail as { reason?: string }).reason === reason), { timeout: 10_000 })
    .toBe(true);
}

/** Prints a line of its own on `page`'s terminal and waits for it: the line. */
async function printed(page: Page, word: string): Promise<string> {
  await typeLine(page, `printf 'X-%s\\n' ${word}`);
  const line = `X-${word}`;
  await expect.poll(() => screenText(page)).toContain(line);
  return line;
}

/** The ended session's card, whose cause no Reopen can pass:
 * it says `why`, offers Back to Targets in Reopen's place, with the focus, and keeps the terminal's
 * `line` under it; Back to Targets goes to them. */
async function endedForGood(page: Page, why: string, line: string): Promise<void> {
  await expect(page.getByTestId('app-session-error')).toHaveText(why, { timeout: 5_000 });
  const ended = page.getByTestId('app-session-ended');
  await expect(ended.getByTestId('app-session-reconnect')).toHaveCount(0);
  const targets = ended.getByRole('link', { name: 'Back to Targets' });
  await expect(targets).toBeFocused();
  await expect(page.locator('[data-testid="app-session-terminal"]:not([hidden])')).toBeVisible();
  expect(await screenText(page)).toContain(line);
  await targets.press('Enter');
  await expect(page).toHaveURL(/\/app\/?$/);
  await expect(page.getByTestId('app-nav-targets')).toHaveAttribute('aria-current', 'page');
}

test('a role taken from a person in Users ends their terminal, says so before Save, and their page says why @app', async ({ browser }, info) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const role = uniqueName('role');
  const ssh = sshTargetFor(state, ['--role', role], 'acc');
  const email = person(info.repeatEachIndex, role, state);
  try {
    const { page, session } = await opened(browser, email, ssh.target, 'app-session-terminal');
    const line = await printed(page, 'KEPT');

    // frank opens their page: taking the role away says, before Save, what it ends.
    const frank = await appSignedIn(browser, 'frank@example.test');
    await frank.getByTestId('app-nav-users').click();
    await frank.getByTestId('app-admin-users-search').fill(email.split('@')[0]!);
    const row = frank.getByTestId('app-admin-users-table').locator('tr', { hasText: email });
    await expect(row).toHaveCount(1);
    await row.getByRole('link').click();
    const roles = frank.getByTestId('app-admin-user-roles');
    await expect(roles).toHaveValue(role);
    const warning = frank.getByTestId('app-admin-user-roles-warning');
    await expect(warning).toBeEmpty();
    await roles.fill('');
    await expect(warning).toHaveText(`Saving this takes away ${role}: the sessions of ${email.split('@')[0]} and of their agents end on connections that no other role of theirs opens. Their account and their other sessions stay.`);
    await roles.fill(role);
    await expect(warning).toBeEmpty();
    await expect(page.getByTestId('app-session-error')).toBeHidden();

    // Saved: their open terminal ends, and says why, with no Reopen that could only fail: Back to
    // Targets, focused, over what the terminal last showed.
    await roles.fill('');
    await frank.getByTestId('app-admin-user-save').click();
    await expect(frank.getByTestId('app-admin-user-status')).toHaveText('Saved');
    await endedForGood(page, REVOKED, line);
    await auditedRevoked(state, session);
    await page.context().close();
    await frank.context().close();
  } finally {
    ungrant(email, role, state);
    ssh.done();
  }
});

test('a role taken from a desktop in Connections ends a person’s desktop there, and their page says why @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const desk = await desktopFor(state, [], ['--role', 'ops']);
  try {
    const { page, session } = await opened(browser, 'alice@example.test', desk.target, 'app-session-desktop');

    // frank takes the role from the desktop in its editor, whose Roles help says what that ends.
    const frank = await appSignedIn(browser, 'frank@example.test', `admin/targets/${desk.target}`);
    await expect(field(frank, 'roles')).toHaveValue('ops');
    await expect(frank.getByText('A role taken away ends the open sessions that only it allowed.')).toBeVisible();
    await panelDrawn(page.locator('[data-testid^="app-panel-"]:not([hidden])'));
    const before = await desktopRgb(page);
    expect(before).not.toBeNull();
    await field(frank, 'roles').fill('');
    await save(frank, desk.target);
    await expect(page.getByTestId('app-session-error')).toHaveText(REVOKED, { timeout: 5_000 });
    // No Reopen that could only fail: Back to Targets, focused, over the desktop's last picture.
    const ended = page.getByTestId('app-session-ended');
    await expect(ended.getByTestId('app-session-reconnect')).toHaveCount(0);
    await expect(ended.getByRole('link', { name: 'Back to Targets' })).toBeFocused();
    await expect(page.getByTestId('app-session-desktop')).toBeVisible();
    expect(await desktopRgb(page)).toEqual(before);
    await auditedRevoked(state, session);
    await page.context().close();
    await frank.context().close();
  } finally {
    await desk.done();
  }
});

test('a connection deleted in Connections ends a person’s terminal on it, and their page says it was removed @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const ssh = sshTargetFor(state, ['--role', 'ops'], 'acc');
  try {
    const { page, session } = await opened(browser, 'alice@example.test', ssh.target, 'app-session-terminal');
    const line = await printed(page, 'GONE');

    const frank = await appSignedIn(browser, 'frank@example.test', 'admin/targets');
    await frank.getByTestId('app-admin-search').fill(ssh.target);
    await deleteFromRow(frank, ssh.target);
    await expect(frank.getByTestId('app-admin-delete-dialog')).toContainText('Sessions open on it end within seconds');
    await frank.getByTestId('app-admin-delete-confirm').click();
    await expect(frank.getByTestId('app-admin-status')).toHaveText(`Deleted ${ssh.target}`);
    await endedForGood(page, REMOVED, line);
    await auditedRevoked(state, session, 'target_removed');
    await page.context().close();
    await frank.context().close();
  } finally {
    ssh.done();
  }
});
