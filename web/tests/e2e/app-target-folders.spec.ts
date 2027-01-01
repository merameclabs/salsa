// Folders in the app, on the login server. frank, the admin, makes a folder in
// Connections (`TOP/east`, its parent made with it), renames it, moves it, puts a connection in it
// from the connection's editor, grants a role on it, and removes it (told first what it holds,
// then removing it all the same); between, the person holding that role finds the folder on home,
// browses into it, searches there and opens its target. The focus after each act that opens,
// closes, removes or refuses something is pinned, and axe runs on the new screens. The longest
// folder path (8 names of 63, 511 characters) wraps at 1280, 1024, 900, 834 and 768 px in
// Connections and on home (in the task box's picker: app-targets-thousands.spec.ts). Each repeat
// is one person of its own (otto, pam or rex, whom the server grants nothing and no other test
// signs in as) and folders and a target of its own, so that no other test's home lists them. Home's
// browsing of 5,000 targets in 200 folders, a page at a time, is app-targets-thousands.spec.ts's.

import { type Page, expect, test } from '@playwright/test';

import { appSignedIn, appUrl, axeViolations, headingFocused, noSidewaysScroll, sessionOpen } from './app-helpers.ts';
import { env, salsaCli, sshTargetFor, uniqueName } from './desktop-helpers.ts';
import { loginUrl } from './helpers.ts';

const PEOPLE = ['otto', 'pam', 'rex'] as const;

// axe's script goes into the page, whose policy (Trusted Types) refuses it otherwise.
test.use({ bypassCSP: true });

/** Removes the folder `path` with what it holds, through the API as the signed-in admin of `page`
 * (whatever the test left: none is fine, 404). Its status: 204 removed. */
async function removeFolder(page: Page, path: string): Promise<number> {
  const removed = await page.request.delete(`${loginUrl()}/api/v1/admin/target-groups/${encodeURIComponent(path)}?contents=true`, {
    headers: { 'sec-fetch-site': 'same-origin', 'if-match': '*' },
  });
  expect([204, 404], await removed.text()).toContain(removed.status());
  return removed.status();
}

/** Opens the folder row `path`'s menu in Connections and picks `item` (roles, rename, move, remove). */
async function folderMenu(page: Page, path: string, item: 'roles' | 'rename' | 'move' | 'remove'): Promise<void> {
  await page.getByTestId(`app-admin-folder-actions-${path}`).click();
  await page.getByTestId(`app-admin-folder-${item}-${path}`).click();
}

test('an admin makes, renames, moves and removes a folder in Connections, puts a connection in it and grants a role on it, and its person browses to it on home and opens it @app', async ({ browser }, info) => {
  test.setTimeout(180_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const person = PEOPLE[info.repeatEachIndex % PEOPLE.length]!;
  const email = `${person}@example.test`;
  const top = uniqueName('floor-3');
  const wing = `${top}-wing`;
  const role = uniqueName('folder-role');
  // A connection of the test's own, with no role: only the folder's lets the person open it.
  const target = sshTargetFor(state, [], 'folder');
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/targets');
  try {
    // New folder: the dialog's field has the focus; a path that is no folder's is refused at it.
    const dialog = frank.getByTestId('app-admin-folder-dialog');
    const field = frank.getByTestId('app-admin-folder-field');
    await frank.getByTestId('app-admin-folder-new').click();
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('heading')).toHaveText('New folder in All connections');
    await expect(field).toBeFocused();
    await field.fill('Floor 3/East');
    await frank.getByTestId('app-admin-folder-save').click();
    await expect(frank.getByTestId('app-admin-folder-errors')).toBeFocused();
    await expect(field).toHaveAttribute('aria-invalid', 'true');
    await expect(frank.getByTestId('app-admin-folder-errors')).toContainText('Each folder name is 1 to 63 lowercase letters, digits and hyphens');
    // Escape closes it, with nothing made, and the focus back on New folder.
    await frank.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(frank.getByTestId('app-admin-folder-new')).toBeFocused();
    // TOP/east: its parent is made with it.
    await frank.getByTestId('app-admin-folder-new').click();
    await field.fill(`${top}/east`);
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    const status = frank.getByTestId('app-admin-status');
    await expect(status).toHaveText(`Made the folder ${top}/east.`);
    await expect(frank.getByTestId('app-admin-folder-new')).toBeFocused();
    // The same again is refused at the field: it exists.
    await frank.getByTestId('app-admin-folder-new').click();
    await field.fill(`${top}/east`);
    await field.press('Enter');
    await expect(frank.getByTestId('app-admin-folder-errors')).toContainText(`A folder ${top}/east exists already.`);
    await frank.getByTestId('app-admin-folder-cancel').click();
    await expect(dialog).toBeHidden();

    // Into TOP: its crumb has the focus, and east is its folder.
    await frank.getByTestId(`app-admin-folder-${top}`).click();
    await expect(frank).toHaveURL(appUrl(`admin/targets?folder=${top}`, loginUrl()));
    await expect(frank.getByTestId('app-admin-folder-path-here')).toBeFocused();
    await expect(frank.getByTestId('app-admin-folder-path-here')).toHaveText(top);
    await expect(frank.getByTestId(`app-admin-folder-${top}/east`)).toBeVisible();
    await expect(frank.getByLabel('Search connections in this folder')).toBeVisible();
    expect(await axeViolations(frank)).toEqual([]);

    // Rename: a name with a / is refused (Move does that); east-2 is taken, and its row has the focus.
    await folderMenu(frank, `${top}/east`, 'rename');
    await expect(dialog.getByRole('heading')).toHaveText(`Rename ${top}/east`);
    await expect(field).toBeFocused();
    await expect(field).toHaveValue('east');
    expect(await axeViolations(frank)).toEqual([]);
    await field.fill('a/b');
    await field.press('Enter');
    await expect(frank.getByTestId('app-admin-folder-errors')).toContainText('A name has no /');
    await field.fill('east-2');
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    await expect(status).toHaveText(`Renamed ${top}/east to ${top}/east-2.`);
    await expect(frank.getByTestId(`app-admin-folder-${top}/east-2`)).toBeFocused();
    await expect(frank.getByTestId(`app-admin-folder-${top}/east`)).toHaveCount(0);

    // Move into itself is the server's refusal, said at the field; into WING (made with it), the
    // row goes, and the focus with it to the heading.
    await folderMenu(frank, `${top}/east-2`, 'move');
    await expect(field).toHaveValue(top);
    await field.fill(`${top}/east-2`);
    await field.press('Enter');
    await expect(frank.getByTestId('app-admin-folder-errors')).toContainText("a folder can't be moved into itself");
    await field.fill(wing);
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    await expect(status).toHaveText(`Moved ${top}/east-2 to ${wing}/east-2.`);
    await expect(frank.getByTestId(`app-admin-folder-${top}/east-2`)).toHaveCount(0);
    await headingFocused(frank);
    const folder = `${wing}/east-2`;
    // Up to the top by its crumb: the focus on it.
    await frank.getByTestId('app-admin-folder-path-top').click();
    await expect(frank.getByTestId('app-admin-folder-path-here')).toBeFocused();
    await expect(frank.getByTestId('app-admin-folder-path-here')).toHaveText('All connections');
    await expect(frank.getByTestId(`app-admin-folder-${wing}`)).toBeVisible();

    // A connection put in the folder from its editor: a path that is no folder's is refused at the
    // field before anything is saved.
    await frank.goto(appUrl(`admin/targets/${target.target}`, loginUrl()));
    const group = frank.getByTestId('app-admin-group');
    await expect(group).toHaveValue('');
    await group.fill('No Such/Folder');
    await frank.getByTestId('app-admin-save').click();
    await expect(frank.getByTestId('app-admin-errors')).toBeFocused();
    await expect(group).toHaveAttribute('aria-invalid', 'true');
    await group.fill(folder);
    await frank.getByTestId('app-admin-save').click();
    await expect(status).toHaveText(`Saved ${target.target}`);
    // The list says each connection's folder.
    await frank.getByTestId('app-admin-search').fill(target.target);
    await expect(frank.getByTestId('app-admin-table')).toContainText(folder);
    await frank.goto(appUrl(`admin/targets/${target.target}`, loginUrl()));
    await expect(group).toHaveValue(folder);

    // A role granted on the folder: its row says so, and the focus is back on its menu.
    await frank.goto(appUrl(`admin/targets?folder=${encodeURIComponent(wing)}`, loginUrl()));
    await expect(frank.getByTestId(`app-admin-folder-${folder}`)).toBeVisible();
    await folderMenu(frank, folder, 'roles');
    await expect(dialog.getByRole('heading')).toHaveText(`Roles of ${folder}`);
    await field.fill(role);
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    await expect(status).toHaveText(`The roles of ${folder} are now: ${role}.`);
    await expect(frank.getByTestId(`app-admin-folder-actions-${folder}`)).toBeFocused();
    const row = frank.getByTestId('app-admin-folders').getByRole('row').filter({ has: frank.getByTestId(`app-admin-folder-${folder}`) });
    await expect(row).toContainText(role);
    await expect(row).toContainText('1 connection, 0 folders');
    // The connection's list in the folder: the folder's and those below it.
    await expect(frank.getByTestId(`app-admin-target-${target.target}`)).toBeVisible();

    // The person with that role: home shows the folder, by which they reach the target and open it.
    const granted = salsaCli(['user', 'grant', email, role], state);
    expect(granted.status, granted.stderr).toBe(0);
    const page = await appSignedIn(browser, email);
    try {
      await expect(page.getByTestId(`app-folder-${wing}`)).toBeVisible();
      await expect(page.getByTestId('app-folder-path-here')).toHaveText('All targets');
      expect(await axeViolations(page)).toEqual([]);
      await page.getByTestId(`app-folder-${wing}`).click();
      await expect(page.getByTestId('app-folder-path-here')).toBeFocused();
      await expect(page).toHaveURL(appUrl(`?folder=${wing}`, loginUrl()));
      await page.getByTestId(`app-folder-${folder}`).click();
      await expect(page.getByTestId('app-folder-path-here')).toBeFocused();
      await expect(page.getByTestId('app-folder-path-here')).toHaveText('east-2');
      await expect(page.getByTestId(`salsa-target-${target.target}`)).toBeVisible();
      await expect(page.getByTestId('salsa-targets-count')).toHaveText('1 target shown');
      // Searched in the folder: what matches nothing says so; then the target again.
      const search = page.getByLabel('Search targets in this folder');
      await search.fill('nothing-like-it');
      await expect(page.getByTestId('salsa-targets-none-match')).toBeVisible();
      await search.fill(target.target.slice(0, 10));
      await expect(page.getByTestId(`salsa-target-${target.target}`)).toBeVisible();
      expect(await axeViolations(page)).toEqual([]);
      await search.fill('');
      // Up by its crumb: the focus on the folder it is now in.
      await page.getByTestId(`app-folder-path-${wing}`).click();
      await expect(page.getByTestId('app-folder-path-here')).toBeFocused();
      await expect(page.getByTestId('app-folder-path-here')).toHaveText(wing);
      // To the top and back: the top's crumb is drawn once its folders are read, and has the focus.
      await page.getByTestId('app-folder-path-top').click();
      await expect(page.getByTestId('app-folder-path-here')).toBeFocused();
      await expect(page.getByTestId('app-folder-path-here')).toHaveText('All targets');
      await expect(page).toHaveURL(appUrl('', loginUrl()));
      await page.getByTestId(`app-folder-${wing}`).click();
      await expect(page.getByTestId('app-folder-path-here')).toHaveText(wing);
      await page.getByTestId(`salsa-target-${target.target}`).click();
      await sessionOpen(page, 30_000);
    } finally {
      await page.context().close();
    }

    // Remove: Cancel has the focus; the first Remove is told what the folder holds, and the
    // second removes it all the same: its connection goes up to WING.
    await folderMenu(frank, folder, 'remove');
    const remove = frank.getByTestId('app-admin-folder-remove-dialog');
    await expect(remove).toBeVisible();
    await expect(frank.getByTestId('app-admin-folder-remove-cancel')).toBeFocused();
    await frank.getByTestId('app-admin-folder-remove-confirm').click();
    await expect(frank.getByTestId('app-admin-folder-remove-holds')).toHaveText(
      `${folder} holds 1 connection and 0 folders. Removing it removes its folders too, and puts its connections in ${wing}.`,
    );
    await expect(frank.getByTestId('app-admin-folder-remove-confirm')).toHaveText('Remove it and its folders');
    expect(await axeViolations(frank)).toEqual([]);
    await frank.getByTestId('app-admin-folder-remove-confirm').click();
    await expect(remove).toBeHidden();
    await expect(status).toHaveText(`Removed the folder ${folder}.`);
    await headingFocused(frank);
    await expect(frank.getByTestId(`app-admin-folder-${folder}`)).toHaveCount(0);
    const row2 = frank.getByTestId('app-admin-table').getByRole('row').filter({ has: frank.getByTestId(`app-admin-target-${target.target}`) });
    await expect(row2).toContainText(wing);
    await expect(row2).not.toContainText('east-2');
  } finally {
    salsaCli(['user', 'revoke', email, role], state);
    await removeFolder(frank, top);
    await removeFolder(frank, wing);
    target.done();
    await frank.context().close();
  }
});

test('the longest folder path wraps in Connections and on home, at 1280 to 768 px @app', async ({ browser }, info) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  const person = PEOPLE[info.repeatEachIndex % PEOPLE.length]!;
  const email = `${person}@example.test`;
  const role = uniqueName('folder-role');
  // 8 names of 63, with no space: 511 characters, the most a path may have.
  const first = uniqueName('f');
  const names = [first + 'a'.repeat(63 - first.length), ...Array.from({ length: 7 }, (_, i) => `${i}${'b'.repeat(62)}`)];
  const longest = names.join('/');
  expect(longest).toHaveLength(511);
  const target = sshTargetFor(state, ['--group', longest], 'folder');
  const frank = await appSignedIn(browser, 'frank@example.test', `admin/targets?folder=${encodeURIComponent(longest)}`);
  try {
    const granted = await frank.request.put(`${loginUrl()}/api/v1/admin/target-groups/${encodeURIComponent(names[0]!)}`, {
      headers: { 'sec-fetch-site': 'same-origin', 'if-match': '*' },
      data: { roles: [role] },
    });
    expect(granted.status(), await granted.text()).toBe(200);
    expect(salsaCli(['user', 'grant', email, role], state).status).toBe(0);
    const page = await appSignedIn(browser, email, `?folder=${encodeURIComponent(longest)}`);
    try {
      for (const width of [1280, 1024, 900, 834, 768]) {
        for (const p of [frank, page]) await p.setViewportSize({ width, height: 800 });
        await expect(frank.getByTestId('app-admin-folder-path-here')).toHaveText(names[7]!);
        await expect(frank.getByTestId('app-admin-table')).toContainText(target.target);
        await noSidewaysScroll(frank);
        await expect(page.getByTestId(`salsa-target-${target.target}`)).toBeVisible();
        await noSidewaysScroll(page);
      }
      expect(await axeViolations(frank)).toEqual([]);
      expect(await axeViolations(page)).toEqual([]);
      // Its parent: the folder's row, and its Roles dialog, which names it whole.
      await frank.goto(appUrl(`admin/targets?folder=${encodeURIComponent(names.slice(0, 7).join('/'))}`, loginUrl()));
      await folderMenu(frank, longest, 'roles');
      await expect(frank.getByTestId('app-admin-folder-dialog').getByRole('heading')).toHaveText(`Roles of ${longest}`);
      for (const width of [1280, 1024, 900, 834, 768]) {
        await frank.setViewportSize({ width, height: 800 });
        await noSidewaysScroll(frank);
      }
      expect(await axeViolations(frank)).toEqual([]);
      await frank.keyboard.press('Escape');
      await expect(frank.getByTestId(`app-admin-folder-actions-${longest}`)).toBeFocused();
      for (const width of [1280, 1024, 900, 834, 768]) {
        await frank.setViewportSize({ width, height: 800 });
        await noSidewaysScroll(frank);
      }
    } finally {
      await page.context().close();
    }
  } finally {
    salsaCli(['user', 'revoke', email, role], state);
    await removeFolder(frank, names[0]!);
    target.done();
    await frank.context().close();
  }
});

/** Puts the folder `path` with `roles` through the API as the signed-in admin of `page`: made
 * (`made`), or the roles of the one there set. */
async function putFolder(page: Page, path: string, roles: string[], made = false): Promise<void> {
  const put = await page.request.put(`${loginUrl()}/api/v1/admin/target-groups/${encodeURIComponent(path)}`, {
    headers: { 'sec-fetch-site': 'same-origin', ...(made ? { 'if-none-match': '*' } : { 'if-match': '*' }) },
    data: { roles },
  });
  expect(put.status(), await put.text()).toBeLessThan(300);
}

test('Connections keeps the folders shown past the first page through each act, the focus on what was acted on, and a refusal closed reads them again @app', async ({ browser }) => {
  test.setTimeout(150_000);
  const many = uniqueName('many');
  const m = (i: number) => `${many}/m-${String(i).padStart(2, '0')}`;
  const frank = await appSignedIn(browser, 'frank@example.test', 'admin/targets');
  try {
    // 55 folders in one: a page of 50, and five more.
    for (let i = 1; i <= 55; i += 1) await putFolder(frank, m(i), [], true);
    await frank.goto(appUrl(`admin/targets?folder=${encodeURIComponent(many)}`, loginUrl()));
    const rows = frank.locator('#app-admin-folders tbody tr');
    const status = frank.getByTestId('app-admin-status');
    const dialog = frank.getByTestId('app-admin-folder-dialog');
    const field = frank.getByTestId('app-admin-folder-field');
    /** The folders' list read again to its end, as an act past the first page reads it. */
    const readToEnd = () => frank.waitForResponse((r) => r.url().includes('/api/v1/admin/target-groups?') && r.url().includes('cursor='));
    await expect(rows).toHaveCount(50);

    // A Show more whose read fails says so, and keeps the fifty and the button for another press.
    const more = (u: URL) => u.pathname === '/api/v1/admin/target-groups' && u.searchParams.has('cursor');
    await frank.route(more, (route) =>
      route.fulfill({ status: 503, contentType: 'application/problem+json', body: JSON.stringify({ type: 'about:blank', title: 'Away', status: 503, code: 'store_away', detail: 'away' }) }),
    );
    await frank.getByTestId('app-admin-folders-more').click();
    await expect(status).toHaveText('The server can’t reach its database right now. Try again in a moment.');
    await expect(rows).toHaveCount(50);
    await expect(frank.getByTestId('app-admin-folders-more')).toBeEnabled();
    await expect(frank.getByTestId('app-admin-folders-more')).not.toHaveAttribute('aria-busy', 'true');
    await frank.unroute(more);

    // Show more by the keyboard: the last five, the button gone, and the focus on the first added.
    await frank.getByTestId('app-admin-folders-more').focus();
    await frank.keyboard.press('Enter');
    await expect(rows).toHaveCount(55);
    await expect(frank.getByTestId('app-admin-folders-more')).toHaveCount(0);
    await expect(frank.getByTestId(`app-admin-folder-${m(51)}`)).toBeFocused();

    // Rename one past the first page: its new row has the focus, and the 55 stay.
    await folderMenu(frank, m(55), 'rename');
    await field.fill('m-99');
    let read = readToEnd();
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    await read;
    await expect(status).toHaveText(`Renamed ${m(55)} to ${m(99)}.`);
    await expect(rows).toHaveCount(55);
    await expect(frank.getByTestId(`app-admin-folder-${m(99)}`)).toBeFocused();

    // Roles on another: the focus back on its menu, the 55 still there.
    await folderMenu(frank, m(52), 'roles');
    await field.fill('ops');
    read = readToEnd();
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    await read;
    await expect(rows).toHaveCount(55);
    await expect(frank.getByTestId(`app-admin-folder-actions-${m(52)}`)).toBeFocused();

    // Changed through the API while its Roles dialog is open: Save is refused; closing it reads the
    // folders again, so the row says the roles as they are now, and the next Save goes through.
    const row52 = rows.filter({ has: frank.getByTestId(`app-admin-folder-${m(52)}`) });
    await folderMenu(frank, m(52), 'roles');
    await putFolder(frank, m(52), ['ops', 'night']);
    await field.fill('day');
    await field.press('Enter');
    await expect(frank.getByTestId('app-admin-folder-errors')).toContainText('This folder changed since the page read it');
    read = readToEnd();
    await frank.getByTestId('app-admin-folder-cancel').click();
    await read;
    await expect(row52).toContainText('night, ops');
    await expect(frank.getByTestId(`app-admin-folder-actions-${m(52)}`)).toBeFocused();
    await folderMenu(frank, m(52), 'roles');
    await expect(field).toHaveValue('night ops');
    await field.fill('day');
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    await expect(row52).toContainText('day');

    // The same for Remove: refused as changed, read again as it closes.
    await folderMenu(frank, m(52), 'remove');
    await putFolder(frank, m(52), ['night']);
    await frank.getByTestId('app-admin-folder-remove-confirm').click();
    await expect(frank.getByTestId('app-admin-folder-remove-error')).toContainText('This folder changed since the page read it');
    read = readToEnd();
    await frank.getByTestId('app-admin-folder-remove-cancel').click();
    await read;
    await expect(row52).toContainText('night');
    await expect(row52).not.toContainText('day');

    // Removed meanwhile: Rename says it is gone, and closing reads the list again: its row goes,
    // and the focus to the heading.
    await folderMenu(frank, m(54), 'rename');
    expect(await removeFolder(frank, m(54))).toBe(204);
    await field.fill('m-97');
    await field.press('Enter');
    await expect(frank.getByTestId('app-admin-folder-errors')).toContainText(`The folder ${m(54)} is gone`);
    read = readToEnd();
    await frank.keyboard.press('Escape');
    await read;
    await expect(frank.getByTestId(`app-admin-folder-${m(54)}`)).toHaveCount(0);
    await expect(rows).toHaveCount(54);
    await headingFocused(frank);

    // With the first page only: a folder made past it is said, the page stays as it was, and Show
    // more lists it in its place.
    await frank.reload();
    await expect(rows).toHaveCount(50);
    await frank.getByTestId('app-admin-folder-new').click();
    await field.fill('zz-new');
    const first = frank.waitForResponse((r) => r.url().includes('/api/v1/admin/target-groups?parent='));
    await field.press('Enter');
    await expect(dialog).toBeHidden();
    await first;
    await expect(status).toHaveText(`Made the folder ${many}/zz-new.`);
    await expect(frank.getByTestId('app-admin-folder-new')).toBeFocused();
    await expect(rows).toHaveCount(50);
    await frank.getByTestId('app-admin-folders-more').click();
    await expect(rows).toHaveCount(55);
    await expect(rows.last()).toContainText('zz-new');
  } finally {
    await removeFolder(frank, many);
    await frank.context().close();
  }
});
