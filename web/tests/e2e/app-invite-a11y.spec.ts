// Axe-core's WCAG 2.0, 2.1 and 2.2 A and AA rules and its best-practice rules
// find nothing on the new dialogs and views, in either theme: Invite a person with an error and with
// its link, the invitations with Withdraw's dialog open, Grant a role to an email with an error, and
// the invitation's link ready, opened where someone is signed in, and refused. Each theme's invitation is withdrawn before the end, so
// the shared login server keeps none. As in app-a11y.spec.ts, axe's contexts bypass the CSP.

import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appUrl, axeViolations, idpSignIn, themed } from './app-helpers.ts';
import { addVirtualAuthenticator, loginUrl } from './helpers.ts';

const THEMES = ['light', 'dark'] as const;

test('no axe violation in the invite and grant dialogs, the invitations and the invitation link, in either theme @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const found: string[] = [];
  const check = async (page: Page, what: string, theme: Theme) => {
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await expect(page.locator('[data-testid="app-loading"]:visible')).toHaveCount(0);
    for (const v of await axeViolations(page)) found.push(`${what} (${theme}): ${v}`);
  };

  for (const theme of THEMES) {
    const email = `axe-${randomBytes(4).toString('hex')}@example.test`;
    const frank = await themed(browser, theme);
    await frank.goto(appUrl('admin/users', loginUrl()));
    await frank.getByTestId('app-sign-in-oidc').click();
    await idpSignIn(frank, 'frank@example.test');
    await expect(frank.getByTestId('app-admin-users-table')).toBeVisible();

    // Invite a person: an error, then the link.
    await frank.getByTestId('app-admin-users-invite').click();
    await frank.getByTestId('app-admin-invite-email').fill('not an email');
    await frank.getByTestId('app-admin-invite-name').fill('Axe');
    await frank.getByTestId('app-admin-invite-submit').click();
    await expect(frank.getByTestId('app-admin-invite-errors')).toBeFocused();
    await check(frank, 'the invite dialog with an error', theme);
    await frank.getByTestId('app-admin-invite-email').fill(email);
    await frank.getByTestId('app-admin-invite-submit').click();
    await expect(frank.getByTestId('app-admin-invite-link')).toBeFocused();
    await check(frank, "the invitation's link, shown once", theme);
    const link = await frank.getByTestId('app-admin-invite-link').inputValue();
    await frank.getByTestId('app-admin-invite-done').click();

    // The invitations, and Withdraw's dialog.
    await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toBeVisible();
    await check(frank, 'Users with an invitation', theme);
    await frank.getByTestId(`app-admin-invitation-${email}-withdraw`).click();
    await expect(frank.getByTestId('app-admin-withdraw-cancel')).toBeFocused();
    await check(frank, "withdraw's dialog", theme);
    await frank.getByTestId('app-admin-withdraw-cancel').click();

    // The link, ready, in the person's browser.
    const person = await themed(browser, theme);
    await addVirtualAuthenticator(person);
    await person.goto(link);
    await expect(person.getByTestId('app-invite-accept')).toBeVisible();
    await check(person, "the invitation's link, ready", theme);
    // The link in a browser signed in already: the notice, and Sign out.
    const own = await frank.context().newPage();
    await own.goto(link);
    await expect(own.getByTestId('app-invite-sign-out')).toBeVisible();
    await check(own, "the invitation's link, signed in as someone", theme);
    await own.close();

    // Withdrawn: the link refused.
    await frank.getByTestId(`app-admin-invitation-${email}-withdraw`).click();
    await frank.getByTestId('app-admin-withdraw-confirm').click();
    await expect(frank.getByTestId(`app-admin-invitation-${email}`)).toHaveCount(0);
    await person.goto(link);
    await expect(person.getByTestId('app-invite-refused')).toBeVisible();
    await check(person, "the invitation's link, refused", theme);
    await person.context().close();

    // Grant a role to an email, with an error.
    await frank.goto(appUrl('admin/roles', loginUrl()));
    await frank.getByTestId('app-admin-roles-grant').click();
    await frank.getByTestId('app-admin-grant-email').fill('not an email');
    await frank.getByTestId('app-admin-grant-roles').fill('Not A Role');
    await frank.getByTestId('app-admin-grant-submit').click();
    await expect(frank.getByTestId('app-admin-grant-errors')).toBeFocused();
    await check(frank, 'the grant dialog with errors', theme);
    await frank.context().close();
  }
  expect(found).toEqual([]);
});
