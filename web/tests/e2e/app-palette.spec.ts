// The command palette: Ctrl+K, or the navigation's Search, opens one search
// for targets, runs, the navigation's places and actions.
//
// - By keyboard alone, from home: Ctrl+K, a few letters of a target's name, Enter, and its session
//   opens; the same with a run's task, and the run, ended, opens beside its recording. Escape closes
//   the palette, the focus back where it was.
// - As an admin (frank, on the login server), "invite" and Enter: Users, with Invite a person open.
//   alice, no admin, has no such action.
// - In a terminal that has the keyboard, Ctrl+K is the shell's (the terminal sees it, and the
//   palette doesn't open); the navigation's Search still opens it, and Escape gives the focus back.
// - axe finds nothing with the palette open, in either theme.
// - As a quick switcher between sessions, as alice on the login server: from
//   another page with a session open, Ctrl+K lists the targets she may use by a word of their
//   names (not one no role of hers grants), Escape gives the focus back, and Enter opens the chosen
//   one beside the open session; from the workspace, after the escape chord, Ctrl+K and Enter
//   switch back to the first, with no third tab. axe finds nothing with it open over the
//   workspace, in either theme, the theme switched by the palette itself.
// - A long search with no space in it (a pasted URL) that matches nothing: its status wraps, the
//   field stays inside the dialog, and nothing scrolls sideways, at 1280 px and at a phone's 520.
//
// On the --dev server, the target and the run are the test's own (a unique name, a unique word in
// the task), since the suite runs three times over on several workers against one server. Its one
// person is every worker's, so the recent targets, which are a person's, are read on the login
// server as a person only this worker signs in as.

import { randomBytes } from 'node:crypto';

import { type Page, expect, test } from '@playwright/test';

import { type Theme, appSignedIn, appUrl, axeViolations, focused, headingFocused, openAppShell, openFromHome, panel, panelOpen, screenText, sessionOpen, themed, typeLine } from './app-helpers.ts';
import { type SshTarget, env, sshTargetFor } from './desktop-helpers.ts';
import { type Vendor, providerName, removeProvider, setUpProvider, startVendor } from './app-runs-helpers.ts';
import { loginUrl, salsaUrl } from './helpers.ts';

let host: SshTarget | null = null;
let others: SshTarget[] = [];
let vendor: Vendor | null = null;
let provider: string | null = null;
test.afterEach(async ({ page }) => {
  if (provider !== null) await removeProvider(page, provider);
  vendor?.stop();
  host?.done();
  for (const other of others) other.done();
  host = null;
  others = [];
  vendor = null;
  provider = null;
});

/** The people the Recent step signs in as, one for each worker (`parallelIndex`): each granted ops,
 * and no other test signs in as them, so what one opened last is that test's own target. */
const PEOPLE = ['abe', 'bea', 'cal', 'dot', 'eli', 'fay'] as const;

const palette = (page: Page) => page.getByTestId('app-palette');
const field = (page: Page) => page.getByTestId('app-palette-field');
/** The palette's result whose text is `text`, of `kind`. */
const option = (page: Page, text: string, kind: string) => page.getByRole('option', { name: `${text} ${kind}`, exact: true });

/** Opens the palette with Ctrl+K and types `typed`: the focus is in its field. */
async function search(page: Page, typed: string): Promise<void> {
  await page.keyboard.press('Control+k');
  await expect(palette(page)).toBeVisible();
  await expect(field(page)).toBeFocused();
  await page.keyboard.type(typed);
}

test('from home, Ctrl+K and a few letters of a target’s name open its session, and of a run’s task the run @app', async ({ page, browser }, info) => {
  test.setTimeout(120_000);
  host = sshTargetFor(env('SALSA_E2E_STATE'), [], 'palette');
  vendor = await startVendor(['say', 'Done.', 'done']);
  provider = providerName();
  await setUpProvider(page, provider, vendor);
  const word = `pal${randomBytes(3).toString('hex')}`;
  const task = `Read the ${word} logs`;
  const made = await page.request.post(`${salsaUrl()}/api/v1/runs`, {
    headers: { 'sec-fetch-site': 'same-origin' },
    data: { task, target: host.target, provider },
  });
  expect(made.status(), await made.text()).toBe(201);
  const run = ((await made.json()) as { id: string }).id;

  await page.goto(appUrl());
  await headingFocused(page);
  // Escape closes it, the focus back on the heading it was on.
  await search(page, 'zz');
  await page.keyboard.press('Escape');
  await expect(palette(page)).toBeHidden();
  await headingFocused(page);

  // A few letters of the target's name (its unique end): the target is the first result.
  await search(page, host.target.slice(-6));
  await expect(option(page, host.target, 'Terminal')).toHaveAttribute('aria-selected', 'true');
  await expect(field(page)).toHaveAttribute('aria-activedescendant', (await option(page, host.target, 'Terminal').getAttribute('id')) ?? '');
  await expect(page.getByTestId('app-palette-status')).toHaveText(/^\d+ results?$/);
  await page.keyboard.press('Enter');
  await expect(palette(page)).toBeHidden();
  await expect(page).toHaveURL(appUrl(`targets/${host.target}`));
  await sessionOpen(page);

  // With nothing typed, the target a person opened last is first, then the actions, then the
  // pages; Enter opens the target again. As a person of this worker's own on the login server, with
  // a target of the test's own: what the --dev server's one person opened last is any worker's.
  const state = env('SALSA_E2E_LOGIN_STATE');
  const own = sshTargetFor(state, ['--role', 'ops'], 'palette');
  others = [own];
  expect(info.parallelIndex, 'a person for each worker').toBeLessThan(PEOPLE.length);
  const person = await appSignedIn(browser, `${PEOPLE[info.parallelIndex]!}@example.test`);
  try {
    await headingFocused(person);
    await search(person, own.target.slice(-6));
    await expect(option(person, own.target, 'Terminal')).toHaveAttribute('aria-selected', 'true');
    await person.keyboard.press('Enter');
    await expect(person).toHaveURL(appUrl(`targets/${own.target}`, loginUrl()));
    await sessionOpen(person);
    await person.goto(appUrl('', loginUrl()));
    await headingFocused(person);
    await search(person, '');
    await expect(option(person, own.target, 'Terminal')).toHaveAttribute('aria-selected', 'true');
    // Each kind under its name, a group of the list; typing puts the results in one ranked list.
    await expect(person.getByTestId('app-palette-group')).toHaveText(['Recent', 'Actions', 'Pages']);
    await expect(person.getByRole('group', { name: 'Recent' }).getByRole('option').first()).toHaveAccessibleName(`${own.target} Terminal`);
    await expect(person.getByRole('group', { name: 'Actions' }).getByRole('option').first()).toHaveAccessibleName('New task Action');
    await person.keyboard.type('new');
    await expect(option(person, 'New task', 'Action')).toHaveAttribute('aria-selected', 'true');
    await expect(person.getByTestId('app-palette-group')).toHaveCount(0);
    for (let k = 0; k < 3; k += 1) await person.keyboard.press('Backspace');
    await expect(person.getByTestId('app-palette-group')).toHaveCount(3);
    const kinds = await person.getByRole('option').locator('.palette-kind').allTextContents();
    const lastOf = (kind: string) => kinds.lastIndexOf(kind);
    expect(kinds.indexOf('Action'), 'the actions after the recent targets').toBeGreaterThan(Math.max(lastOf('Terminal'), lastOf('Desktop')));
    expect(kinds.indexOf('Page'), 'the pages after the actions').toBeGreaterThan(lastOf('Action'));
    expect(kinds.filter((kind) => kind === 'Terminal' || kind === 'Desktop').length).toBeLessThanOrEqual(5);
    await person.keyboard.press('Enter');
    await expect(palette(person)).toBeHidden();
    await expect(person).toHaveURL(appUrl(`targets/${own.target}`, loginUrl()));
  } finally {
    await person.context().close();
  }

  // From home again, a word of the run's task: the run, which has ended, opens beside its recording.
  await expect
    .poll(async () => ((await (await page.request.get(`${salsaUrl()}/api/v1/runs`)).json()) as { items: { id: string; state: string }[] }).items.find((r) => r.id === run)?.state, { timeout: 30_000 })
    .toBe('done');
  await page.goto(appUrl());
  await headingFocused(page);
  await search(page, word);
  await expect(option(page, task, `Run on ${host.target}`)).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(new RegExp(`/app/recordings/s-[0-9a-f]{24}\\?run=${run}$`));
  const agent = page.getByTestId('app-recording-run');
  await expect(agent).toContainText(task);
  await expect(agent.getByTestId('salsa-agent-status')).toHaveText('Done.', { timeout: 30_000 });
});

test('as an admin, "invite" and Enter open Invite a person; someone who isn’t an admin has no such action @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const frank = await appSignedIn(browser, 'frank@example.test');
  try {
    await headingFocused(frank);
    await search(frank, 'invite');
    await expect(option(frank, 'Invite a person', 'Action')).toHaveAttribute('aria-selected', 'true');
    await frank.keyboard.press('Enter');
    await expect(frank).toHaveURL(appUrl('admin/users', loginUrl()));
    const dialog = frank.getByTestId('app-admin-invite-dialog');
    await expect(dialog).toBeVisible();
    await expect(frank.getByTestId('app-admin-invite-email')).toBeFocused();
    // Closed, the focus is on the page's heading, where the navigation put it.
    await frank.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await headingFocused(frank);
  } finally {
    await frank.context().close();
  }

  const alice = await appSignedIn(browser, 'alice@example.test');
  try {
    await headingFocused(alice);
    await search(alice, 'invite');
    await expect(alice.getByTestId('app-palette-status')).toHaveText('Nothing matches “invite”.');
    await expect(alice.getByRole('option')).toHaveCount(0);
  } finally {
    await alice.context().close();
  }
});

test('as an admin, "providers" and Enter open LLM providers, one of the Agents pages; someone who isn’t an admin has no such page @app', async ({ browser }) => {
  test.setTimeout(90_000);
  const frank = await appSignedIn(browser, 'frank@example.test');
  try {
    await headingFocused(frank);
    await search(frank, 'providers');
    await expect(option(frank, 'Model providers', 'Page')).toHaveAttribute('aria-selected', 'true');
    await frank.keyboard.press('Enter');
    await expect(frank).toHaveURL(appUrl('admin/providers', loginUrl()));
    await headingFocused(frank);
  } finally {
    await frank.context().close();
  }

  const alice = await appSignedIn(browser, 'alice@example.test');
  try {
    await headingFocused(alice);
    await search(alice, 'providers');
    await expect(alice.getByTestId('app-palette-status')).toHaveText('Nothing matches “providers”.');
  } finally {
    await alice.context().close();
  }
});

test('in a terminal, Ctrl+K is the shell’s; the navigation’s Search still opens the palette @app', async ({ page }) => {
  test.setTimeout(90_000);
  await openAppShell(page);
  // The shell reads one line and prints what it got: Ctrl+K reaches it as itself (\v).
  await typeLine(page, `read -r x; printf 'K-%q-%s\\n' "$x" DONE`);
  await page.keyboard.press('Control+k');
  await page.keyboard.press('Enter');
  await expect.poll(() => screenText(page), { timeout: 10_000 }).toContain("K-$'\\v'-DONE");
  await expect(palette(page)).toHaveCount(0);

  // The navigation's Search, collapsed to its icon in a session, opens it; Escape gives the focus back.
  const button = page.getByTestId('app-nav-search');
  await expect(button).toHaveAccessibleName('Search');
  await button.click();
  await expect(palette(page)).toBeVisible();
  await expect(field(page)).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(palette(page)).toBeHidden();
  await expect(button).toBeFocused();
  // Out of the session, Ctrl+K is the palette's again.
  await page.keyboard.press('Control+k');
  await expect(palette(page)).toBeVisible();
  await expect(field(page)).toBeFocused();
});

test('as a quick switcher, from another page and from the workspace, Ctrl+K opens a target she may use beside the open session @app', async ({ browser }) => {
  test.setTimeout(120_000);
  const state = env('SALSA_E2E_LOGIN_STATE');
  // Three targets whose names share a word of the test's own: two of alice's role ops, one no role
  // of hers grants.
  const word = `qs${randomBytes(3).toString('hex')}`;
  const [first, second, theirs] = [sshTargetFor(state, ['--role', 'ops'], word), sshTargetFor(state, ['--role', 'ops'], word), sshTargetFor(state, [], word)];
  others = [first, second, theirs];
  // axe's script needs the page's CSP bypassed.
  const page = await appSignedIn(browser, 'alice@example.test', '', { bypassCSP: true });
  try {
    const tabs = page.getByTestId('app-tabs').getByRole('tab');
    const tab = (name: string) => page.getByTestId(`app-tab-${name}`);
    await openFromHome(page, first.target);
    await panelOpen(panel(page, first.target));

    // Another page, the session still open: the word lists her two targets, not the third.
    await page.getByTestId('app-nav-recordings').click();
    await expect(page).toHaveURL(/\/recordings/);
    await headingFocused(page);
    await search(page, word);
    await expect(page.getByTestId('app-palette-status')).toHaveText('2 results');
    await expect(option(page, first.target, 'Terminal')).toBeVisible();
    await expect(option(page, second.target, 'Terminal')).toBeVisible();
    await expect(option(page, theirs.target, 'Terminal')).toHaveCount(0);
    // Escape: closed, the focus back on the page's heading, still on the page.
    await page.keyboard.press('Escape');
    await expect(palette(page)).toBeHidden();
    await headingFocused(page);
    await expect(page).toHaveURL(/\/recordings/);

    // The second's name, Enter: it opens beside the first, which stays open.
    await search(page, second.target);
    await expect(option(page, second.target, 'Terminal')).toHaveAttribute('aria-selected', 'true');
    await page.keyboard.press('Enter');
    await expect(palette(page)).toBeHidden();
    await expect(page).toHaveURL(appUrl(`targets/${second.target}`, loginUrl()));
    await expect(tabs).toHaveCount(2);
    await expect(tab(second.target)).toHaveAttribute('aria-selected', 'true');
    await panelOpen(panel(page, second.target));
    await expect(tab(first.target)).toHaveAttribute('data-status', 'open');
    await expect.poll(() => focused(page)).toBe('app-session-terminal');

    // In the workspace: the escape chord takes the keyboard out of the terminal, Ctrl+K opens the
    // switcher, and Escape gives the focus back to where the chord put it.
    await page.keyboard.press('Control+Alt+Shift+Enter');
    const fullscreen = panel(page, second.target).getByTestId('app-session-fullscreen');
    await expect(fullscreen).toBeFocused();
    await search(page, '');
    await page.keyboard.press('Escape');
    await expect(palette(page)).toBeHidden();
    await expect(fullscreen).toBeFocused();

    // axe with it open over the workspace, in this theme and then the other, switched by the
    // palette's own action.
    const html = page.locator('html');
    const theme = (await html.getAttribute('data-theme')) as Theme;
    const other: Theme = theme === 'dark' ? 'light' : 'dark';
    await search(page, word);
    await expect(page.getByTestId('app-palette-status')).toHaveText('2 results');
    expect(await axeViolations(page), `${theme}, over the workspace`).toEqual([]);
    await page.keyboard.press('Escape');
    await search(page, `${other} theme`);
    await expect(option(page, `Switch to the ${other} theme`, 'Action')).toHaveAttribute('aria-selected', 'true');
    await page.keyboard.press('Enter');
    await expect(html).toHaveAttribute('data-theme', other);
    await expect(fullscreen).toBeFocused();
    await search(page, word);
    await expect(page.getByTestId('app-palette-status')).toHaveText('2 results');
    expect(await axeViolations(page), `${other}, over the workspace`).toEqual([]);

    // The first's name, Enter: its tab again, with no third.
    await page.keyboard.press('Control+a');
    await page.keyboard.type(first.target);
    await expect(option(page, first.target, 'Terminal')).toHaveAttribute('aria-selected', 'true');
    await page.keyboard.press('Enter');
    await expect(page).toHaveURL(appUrl(`targets/${first.target}`, loginUrl()));
    await expect(tab(first.target)).toHaveAttribute('aria-selected', 'true');
    await expect(tabs).toHaveCount(2);
    await expect(panel(page, first.target)).toBeVisible();
    await expect(panel(page, second.target)).toBeHidden();
  } finally {
    await page.context().close();
  }
});

test('axe finds nothing with the palette open, in either theme @app', async ({ browser }) => {
  for (const theme of ['light', 'dark'] as const satisfies readonly Theme[]) {
    const page = await themed(browser, theme);
    try {
      await page.goto(appUrl());
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
      await headingFocused(page);
      // Its places and actions, then targets as well.
      await search(page, '');
      await expect(page.getByRole('option').first()).toHaveAttribute('aria-selected', 'true');
      expect(await axeViolations(page), `${theme}, nothing typed`).toEqual([]);
      await page.keyboard.type('dev');
      await expect(option(page, 'dev-ssh', 'Terminal')).toBeVisible();
      await expect(page.getByTestId('app-palette-status')).toHaveText(/^\d+ results$/);
      expect(await axeViolations(page), `${theme}, "dev" typed`).toEqual([]);
    } finally {
      await page.context().close();
    }
  }
});

test('a long search with no space in it wraps, and nothing scrolls sideways @app', async ({ page }) => {
  const typed = 'https://example.com/some/long/path/to/a/log/file/that/someone/pasted.txt'.repeat(3);
  for (const width of [1280, 520]) {
    await page.setViewportSize({ width, height: 800 });
    await page.goto(appUrl());
    await headingFocused(page);
    await page.keyboard.press('Control+k');
    await expect(field(page)).toBeFocused();
    // Pasted at once, as a person would.
    await page.keyboard.insertText(typed);
    await expect(page.getByTestId('app-palette-status')).toHaveText(`Nothing matches “${typed}”.`);
    const sizes = await palette(page).evaluate((dialog) => {
      const box = dialog.getBoundingClientRect();
      const inner = (id: string) => dialog.querySelector(`[data-testid="${id}"]`)?.getBoundingClientRect() ?? null;
      return {
        scroll: dialog.scrollWidth,
        client: dialog.clientWidth,
        right: box.right,
        field: inner('app-palette-field')?.right ?? Infinity,
        status: inner('app-palette-status')?.right ?? Infinity,
        page: document.documentElement.scrollWidth - document.documentElement.clientWidth,
      };
    });
    expect(sizes.scroll, `${width} px: the dialog scrolls sideways`).toBeLessThanOrEqual(sizes.client);
    expect(sizes.field, `${width} px: the field past the dialog's edge`).toBeLessThanOrEqual(sizes.right);
    expect(sizes.status, `${width} px: the status past the dialog's edge`).toBeLessThanOrEqual(sizes.right);
    // The foot names the keys beside the status, inside the dialog; a phone's width has none.
    const keys = page.getByTestId('app-palette-keys');
    if (width >= 640) {
      await expect(keys.locator('span')).toHaveText(['↑↓ Move', 'Enter Open', 'Esc Close']);
      await expect(keys).toHaveAttribute('aria-hidden', 'true');
      const box = await keys.boundingBox();
      expect(box!.x + box!.width, `${width} px: the keys past the dialog's edge`).toBeLessThanOrEqual(sizes.right);
    } else {
      await expect(keys).toBeHidden();
    }
    expect(sizes.page, `${width} px: the page scrolls sideways`).toBeLessThanOrEqual(0);
    await page.keyboard.press('Escape');
    await expect(palette(page)).toBeHidden();
  }
});
