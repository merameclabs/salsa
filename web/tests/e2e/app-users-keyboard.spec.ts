// The people admin's walk from the keyboard alone, in the dark
// theme, at a tablet's 768 × 1024, on the login server as frank: Users from the banner, the search,
// grace's page saved unchanged, and Roles from the sub-navigation, every step `page.keyboard` once
// frank has signed in. Each control the walk stops on shows its focus ring, and no route scrolls
// sideways.

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, focused, headingFocused, noSidewaysScroll, ringed, withTheme } from './app-helpers.ts';

/** Tab (or Shift+Tab) until the focused control's test id passes `want`, at most `limit` times; it
 * shows its ring. */
async function tabTo(page: Page, want: string | ((testId: string | undefined) => boolean), back = false, limit = 40): Promise<string> {
  const ok = typeof want === 'string' ? (id: string | undefined) => id === want : want;
  for (let k = 0; k < limit; k += 1) {
    await page.keyboard.press(back ? 'Shift+Tab' : 'Tab');
    const id = await focused(page);
    if (ok(id)) {
      await ringed(page);
      return id!;
    }
  }
  throw new Error(`${String(want)} never took the focus`);
}

test("an admin finds a user and saves their roles with the keyboard alone, at a tablet's width @app", async ({ browser }) => {
  test.setTimeout(90_000);
  // A user is listed once they have signed in.
  await (await appSignedIn(browser, 'grace@example.test')).context().close();
  const page = await appSignedIn(browser, 'frank@example.test', '', { viewport: { width: 768, height: 1024 } });
  await withTheme(page, 'dark');
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await headingFocused(page);
  const keys = page.keyboard;

  // Users from the banner, by Shift+Tab from home's heading.
  await tabTo(page, 'app-nav-users', true);
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-users')).toBeVisible();
  await headingFocused(page);
  await expect(page.getByTestId('app-nav-users')).toHaveAttribute('aria-current', 'page');
  await expect(page.getByTestId('app-admin-users-table')).toBeVisible();
  await noSidewaysScroll(page);

  // The search, then grace's link.
  await tabTo(page, 'app-admin-users-search');
  await keys.type('grace');
  await expect(page.getByTestId('app-admin-users-count')).toHaveText('1 user shown');
  await tabTo(page, (id) => id?.startsWith('app-admin-user-u-') === true);
  await expect(page.locator(':focus')).toHaveText('grace');
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-user')).toBeVisible();
  await expect(page.locator('main h1')).toHaveText('grace');
  await headingFocused(page);
  await noSidewaysScroll(page);

  // Save, unchanged: Saved.
  await tabTo(page, 'app-admin-user-roles');
  await expect(page.getByTestId('app-admin-user-roles')).toHaveValue('staff');
  await tabTo(page, 'app-admin-user-save');
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-user-status')).toHaveText('Saved');

  // Roles, through Users' sub-navigation.
  await tabTo(page, 'app-nav-users', true);
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-users')).toBeVisible();
  // The route moves the focus to its heading once it has drawn, which can be after Users shows: a
  // Tab before then found Roles, and the move took the focus from it before its Enter (on four
  // workers).
  await headingFocused(page);
  await tabTo(page, 'app-admin-people-roles');
  await keys.press('Enter');
  await expect(page.getByTestId('app-admin-roles')).toBeVisible();
  await headingFocused(page);
  await expect(page.getByTestId('app-admin-people-roles')).toHaveAttribute('aria-current', 'page');
  await expect(page.getByTestId('app-admin-roles-table')).toBeVisible();
  await noSidewaysScroll(page);
  await page.context().close();
});
